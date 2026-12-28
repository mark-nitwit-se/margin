//! The daily review: a few old highlights each day. The selection is made once for each user and day, and stored, so that it stays the
//! same on every device, as in digest.rs.
//!
//! The rule: each highlight has a time, which is that of its last review (or when it was made) and 7, 30 or 120 days, by its frequency.
//! The earliest times come first. Equal ones are in the order of a hash of the id and the day. If too few times have come, highlights
//! whose time is still to come fill the day up, but not one that was reviewed in the last 3, 7 or 30 days. So the review of a small
//! library can be shorter, or empty.

use crate::auth::{User, UserId};
use crate::digest::read_day;
use crate::error::{ApiResult, AppError};
use crate::highlights::{self, Highlight};
use crate::{db, AppState};
use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{AssertSqlSafe, PgConnection, Row};

/// How many highlights a day has if the user has not chosen (`reviewCount` in the settings), and the most that they can choose.
const COUNT: i64 = 5;
const MOST: i64 = 20;

#[derive(Deserialize)]
pub struct ReviewParams {
    /// The date where the user is, such as 2026-01-31. The server does not know the time zone of the user.
    day: Option<String>,
}

#[derive(Serialize)]
pub struct Review {
    day: NaiveDate,
    items: Vec<Item>,
}

#[derive(Serialize)]
struct Item {
    #[serde(flatten)]
    highlight: Highlight,
    doc_author: Option<String>,
    /// The user has seen it today, or does not want to see it again.
    done: bool,
}

pub async fn get_review(State(state): State<AppState>, user: User, Query(p): Query<ReviewParams>) -> ApiResult<Json<Review>> {
    let day = read_day(p.day.as_deref(), Utc::now().date_naive())?;
    let mut tx = state.db.begin().await?;
    // Two requests at once, such as from two tabs, must not make two selections.
    db::lock(&mut tx, db::Lock::Review, &user.id).await?;
    let stored: Option<(Vec<String>, Vec<String>)> =
        sqlx::query_as("SELECT highlight_ids, done_ids FROM reviews WHERE user_id = $1 AND day = $2")
            .bind(&user.id)
            .bind(day)
            .fetch_optional(&mut *tx)
            .await?;
    let (ids, done) = match stored {
        Some(stored) => stored,
        None => (select(&mut tx, &user.id, day).await?, vec![]),
    };
    let sql = format!(
        "{} WHERE h.id = ANY($1) AND d.user_id = $2 AND d.deleted_at IS NULL ORDER BY array_position($1, h.id)",
        highlights::SELECT_HL_WITH_DOC
    );
    let rows = sqlx::query(AssertSqlSafe(sql)).bind(&ids).bind(&user.id).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    let mut items = vec![];
    for r in &rows {
        let never = r.try_get::<Option<String>, _>("review")?.as_deref() == Some("never");
        let done = never || done.contains(&r.try_get("id")?);
        items.push(Item { highlight: highlights::row_to_highlight_with_doc(r)?, doc_author: r.try_get("doc_author")?, done });
    }
    Ok(Json(Review { day, items }))
}

/// Chooses the highlights of a day and stores them. Needs the lock, and that the day has no row yet. An empty selection is not stored, so
/// a user does not have to wait for the next day after their first highlights.
async fn select(tx: &mut PgConnection, user: &UserId, day: NaiveDate) -> sqlx::Result<Vec<String>> {
    let settings: Option<Value> = sqlx::query_scalar("SELECT value FROM user_settings WHERE user_id = $1 AND key = 'client'")
        .bind(user)
        .fetch_optional(&mut *tx)
        .await?;
    let count = settings.and_then(|s| s["reviewCount"].as_f64()).map_or(COUNT, |n| (n as i64).clamp(1, MOST));
    // An image without a description says nothing here: it has no text, or the word that the client puts there (`imageText` in highlight.ts).
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM (
            SELECT id, due, luck, row_number() OVER (PARTITION BY doc_id ORDER BY due, luck, id) AS of_document FROM (
                SELECT h.id, h.doc_id, md5($2 || h.id) AS luck,
                    coalesce(h.reviewed_at, h.created_at) + make_interval(days => CASE h.review WHEN 'often' THEN 7 WHEN 'rarely' THEN 120 ELSE 30 END) AS due
                FROM highlights h JOIN documents d ON d.id = h.doc_id
                WHERE d.user_id = $1 AND d.deleted_at IS NULL AND h.review IS DISTINCT FROM 'never' AND h.created_at < now() - interval '2 days'
                    AND (h.reviewed_at IS NULL OR h.reviewed_at < now() - make_interval(days => CASE h.review WHEN 'often' THEN 3 WHEN 'rarely' THEN 30 ELSE 7 END))
                    AND (h.image IS NULL OR btrim(h.text) NOT IN ('', 'Image'))
            ) times
         ) ranked WHERE of_document <= 2 ORDER BY due, luck, id LIMIT $3",
    )
    .bind(user)
    .bind(day.to_string())
    .bind(count)
    .fetch_all(&mut *tx)
    .await?;
    if !ids.is_empty() {
        // The day before can still be today on another device.
        sqlx::query("DELETE FROM reviews WHERE user_id = $1 AND day < $2::date - 1").bind(user).bind(day).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO reviews (user_id, day, highlight_ids) VALUES ($1, $2, $3)")
            .bind(user)
            .bind(day)
            .bind(&ids)
            .execute(tx)
            .await?;
    }
    Ok(ids)
}

#[derive(Deserialize)]
pub struct MarkBody {
    day: Option<String>,
    action: String,
}

/// Marks a highlight of the review of a day as done. It is safe to send twice.
pub async fn mark(State(state): State<AppState>, user: User, Path(id): Path<String>, Json(body): Json<MarkBody>) -> ApiResult<Json<Value>> {
    let day = read_day(body.day.as_deref(), Utc::now().date_naive())?;
    if body.action != "done" {
        return Err(AppError::bad_request("the action must be done"));
    }
    let mut tx = db::change(&state, &user.id).await?;
    db::lock(&mut tx, db::Lock::Review, &user.id).await?;
    // Not found: a highlight of another user, one that is deleted, and one that is not in the review of this day.
    let done: bool = sqlx::query_scalar(
        "SELECT h.id = ANY (r.done_ids) FROM reviews r JOIN highlights h ON h.id = ANY (r.highlight_ids) JOIN documents d ON d.id = h.doc_id AND d.user_id = r.user_id
         WHERE r.user_id = $1 AND r.day = $2 AND h.id = $3",
    )
    .bind(&user.id)
    .bind(day)
    .bind(&id)
    .fetch_one(&mut *tx)
    .await?;
    if !done {
        sqlx::query("UPDATE reviews SET done_ids = array_append(done_ids, $3) WHERE user_id = $1 AND day = $2")
            .bind(&user.id)
            .bind(day)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE highlights h SET reviewed_at = $3 FROM documents d WHERE h.id = $1 AND d.id = h.doc_id AND d.user_id = $2")
            .bind(&id)
            .bind(&user.id)
            .bind(db::now())
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdb::{TestDb, TestServer};
    use chrono::Days;
    use std::collections::HashSet;

    struct Setup {
        s: TestServer,
        token: String,
    }

    impl Setup {
        /// A server with the users `a`, who is signed in, and `b`.
        async fn new() -> Setup {
            let s = TestServer::new(TestDb::new().await);
            let token = s.session(&s.db.user("a").await).await;
            s.db.user("b").await;
            Setup { s, token }
        }

        /// A document with highlights that were made this many days ago: `doc-0`, `doc-1` and so on.
        async fn doc(&self, user: &str, doc: &str, days: &[i32]) {
            sqlx::query("INSERT INTO documents (user_id, id, title, author, saved_at, updated_at) VALUES ($1, $2, 'T ' || $2, 'A ' || $2, now(), now())").bind(user).bind(doc).execute(&self.s.db.pool).await.unwrap();
            sqlx::query(
                "INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at)
                 SELECT $1 || '-' || (n - 1), $1, 'text ' || n, n, n + 1, now() - make_interval(days => d), now() FROM unnest($2::int[]) WITH ORDINALITY AS t (d, n)",
            )
            .bind(doc)
            .bind(days)
            .execute(&self.s.db.pool)
            .await
            .unwrap();
        }

        async fn settings(&self, settings: Value) {
            assert_eq!(self.s.json(Some(&self.token), "PUT", "/api/settings", settings).await.0, 200);
        }

        async fn get(&self, day: &str) -> (u16, Value) {
            self.s.json(Some(&self.token), "GET", &format!("/api/review?day={day}"), json!(null)).await
        }

        async fn items(&self, day: NaiveDate) -> Vec<Value> {
            let (status, v) = self.get(&day.to_string()).await;
            assert_eq!((status, &v["day"]), (200, &json!(day.to_string())), "{v}");
            v["items"].as_array().unwrap().clone()
        }

        async fn ids(&self, day: NaiveDate) -> Vec<String> {
            self.items(day).await.iter().map(|h| h["id"].as_str().unwrap().to_string()).collect()
        }

        async fn done(&self, day: NaiveDate, id: &str) -> (u16, Value) {
            self.s.json(Some(&self.token), "POST", &format!("/api/review/{id}"), json!({ "day": day.to_string(), "action": "done" })).await
        }
    }

    fn today() -> NaiveDate {
        Utc::now().date_naive()
    }

    #[tokio::test]
    async fn the_longest_wait_comes_first() {
        let t = Setup::new().await;
        for (doc, days) in [("new", 3), ("old", 50), ("often", 20), ("rarely", 100), ("seen", 400)] {
            t.doc("a", doc, &[days]).await;
        }
        // The times: old -20, often -13, rarely 20, seen 22, new 27.
        t.s.db.run("UPDATE highlights SET review = doc_id WHERE doc_id IN ('often', 'rarely')").await;
        t.s.db.run("UPDATE highlights SET reviewed_at = now() - interval '8 days' WHERE doc_id = 'seen'").await;
        let items = t.items(today()).await;
        assert_eq!(t.ids(today()).await, ["old-0", "often-0", "rarely-0", "seen-0", "new-0"]);
        assert_eq!(
            (&items[1]["review"], &items[1]["doc_title"], &items[1]["doc_author"], &items[1]["done"], &items[1]["tags"]),
            (&json!("often"), &json!("T often"), &json!("A often"), &json!(false), &json!([]))
        );
        assert_eq!(items[0]["review"], json!(null));
    }

    #[tokio::test]
    async fn what_is_left_out() {
        let t = Setup::new().await;
        t.doc("a", "d", &[3]).await;
        for doc in ["young", "never", "trash", "bare", "word", "image"] {
            t.doc("a", doc, &[if doc == "young" { 1 } else { 9 }]).await;
        }
        t.doc("b", "theirs", &[90]).await;
        for sql in [
            "UPDATE highlights SET review = 'never' WHERE doc_id = 'never'",
            "UPDATE documents SET deleted_at = now() WHERE id = 'trash'",
            "UPDATE highlights SET image = 'https://a.test/' || doc_id, end_offset = start_offset WHERE doc_id IN ('bare', 'word', 'image')",
            "UPDATE highlights SET text = ' ' WHERE doc_id = 'bare'",
            "UPDATE highlights SET text = 'Image' WHERE doc_id = 'word'",
        ] {
            t.s.db.run(sql).await;
        }
        let items = t.items(today()).await;
        assert_eq!(items.iter().map(|h| h["id"].as_str().unwrap()).collect::<Vec<_>>(), ["image-0", "d-0"]);
        // An image says if it has a stored copy, and a text does not.
        assert_eq!((items[0].get("image_hash"), items[1].get("image_hash")), (Some(&json!(null)), None));
    }

    #[tokio::test]
    async fn at_most_two_of_one_document() {
        let t = Setup::new().await;
        t.doc("a", "big", &[90, 80, 100, 70, 95]).await;
        t.doc("a", "small", &[10]).await;
        assert_eq!(t.ids(today()).await, ["big-2", "big-4", "small-0"]);
    }

    #[tokio::test]
    async fn as_many_as_the_user_wants() {
        let t = Setup::new().await;
        for n in 0..25 {
            t.doc("a", &format!("d{n:02}"), &[30 + n]).await;
        }
        for (count, expected) in [
            (json!(null), 5),
            (json!(1), 1),
            (json!(12), 12),
            (json!(20), 20),
            (json!(500), 20),
            (json!(0), 1),
            (json!(-3), 1),
            (json!(2.9), 2),
            (json!("x"), 5),
            (json!(1e300), 20),
        ] {
            t.settings(json!({ "reviewCount": count })).await;
            t.s.db.run("DELETE FROM reviews").await;
            assert_eq!(t.ids(today()).await.len(), expected, "{count}");
        }
        // Another number counts from the next day.
        t.settings(json!({ "reviewCount": 3 })).await;
        assert_eq!((t.ids(today()).await.len(), t.ids(today() + Days::new(1)).await.len()), (20, 3));
    }

    #[tokio::test]
    async fn the_same_all_day_and_others_the_next_day() {
        let t = Setup::new().await;
        for n in 0..20 {
            t.doc("a", &format!("d{n:02}"), &[0, 40, 40]).await;
        }
        t.s.db.run("UPDATE highlights SET created_at = '2026-01-01' WHERE created_at < now() - interval '2 days'").await;
        let first = t.ids(today()).await;
        assert_eq!(first.len(), 5);
        // The order of equal times is not that of the ids, and it is another one on each day.
        assert_ne!(first, ["d00-1", "d00-2", "d01-1", "d01-2", "d02-1"]);
        t.doc("a", "older", &[500]).await;
        assert_eq!(t.ids(today()).await, first);
        t.s.db.run("DELETE FROM documents WHERE id = 'older'").await;
        for id in &first {
            assert_eq!(t.done(today(), id).await, (200, json!({ "ok": true })));
        }
        assert_eq!(t.ids(today()).await, first);
        assert!(t.items(today()).await.iter().all(|h| h["done"] == true));
        let next = t.ids(today() + Days::new(1)).await;
        assert!(next.len() == 5 && next.iter().all(|id| !first.contains(id)), "{next:?}");
        // If the selection is lost, a retry makes the same one.
        t.s.db.run("DELETE FROM reviews").await;
        assert_eq!(t.ids(today() + Days::new(1)).await, next);
        assert_eq!(first.iter().collect::<HashSet<_>>().len(), 5);
    }

    #[tokio::test]
    async fn a_reviewed_highlight_does_not_come_back_at_once() {
        let t = Setup::new().await;
        // The days since the last review, for each frequency: too few, and enough.
        for (review, days) in [("often", [2, 4]), ("normal", [6, 8]), ("rarely", [29, 31])] {
            for (n, days) in days.into_iter().enumerate() {
                t.doc("a", &format!("{review}-{n}"), &[300]).await;
                sqlx::query("UPDATE highlights SET review = nullif($1, 'normal'), reviewed_at = now() - make_interval(days => $2) WHERE doc_id = $1 || '-' || $3")
                    .bind(review)
                    .bind(days)
                    .bind(n.to_string())
                    .execute(&t.s.state.db)
                    .await
                    .unwrap();
            }
        }
        // None of them has its time yet, and those with enough days fill the day up.
        assert_eq!(t.ids(today()).await, ["often-1-0", "normal-1-0", "rarely-1-0"]);
        // One that was never reviewed fills it up from its third day on.
        t.doc("a", "new", &[3]).await;
        t.s.db.run("DELETE FROM reviews").await;
        assert_eq!(t.ids(today()).await, ["often-1-0", "normal-1-0", "new-0", "rarely-1-0"]);
    }

    #[tokio::test]
    async fn a_small_library_has_days_without_a_review() {
        let t = Setup::new().await;
        t.doc("a", "d", &[10, 20]).await;
        for id in t.ids(today()).await {
            assert_eq!(t.done(today(), &id).await.0, 200);
        }
        assert_eq!(t.ids(today()).await.len(), 2, "the review of today stays");
        let next = today() + Days::new(1);
        assert_eq!(t.ids(next).await, Vec::<String>::new());
        // Nothing is stored, so what can be reviewed later on that day shows.
        assert_eq!(t.s.db.count("SELECT count(*) FROM reviews").await, 1);
        t.doc("a", "e", &[30]).await;
        assert_eq!(t.ids(next).await, ["e-0"]);
        t.s.db.run("DELETE FROM reviews").await;
        // More than 7: `reviewed_at` is from the clock of this server and `now()` from that of the database, and they can differ a little.
        t.s.db.run("UPDATE highlights SET reviewed_at = reviewed_at - interval '8 days' WHERE doc_id = 'd'").await;
        assert_eq!(t.ids(next).await.len(), 3);
    }

    #[tokio::test]
    async fn done_is_kept() {
        let t = Setup::new().await;
        t.doc("a", "d", &[10, 20]).await;
        t.doc("a", "e", &[30]).await;
        t.doc("a", "young", &[1]).await;
        t.doc("b", "theirs", &[30]).await;
        // Nothing is in a review that was never asked for.
        assert_eq!(t.done(today(), "e-0").await, (404, json!({ "error": "not found" })));
        assert_eq!(t.ids(today()).await, ["e-0", "d-1", "d-0"]);
        let rev = || t.s.db.count("SELECT rev FROM sync_state WHERE user_id = 'a'");
        let before = rev().await;
        for _ in 0..2 {
            assert_eq!(t.done(today(), "d-1").await.0, 200);
        }
        assert_eq!(t.s.db.count("SELECT cardinality(done_ids)::bigint FROM reviews").await, 1);
        assert_eq!(t.items(today()).await.iter().map(|h| h["done"] == true).collect::<Vec<_>>(), [false, true, false]);
        assert_eq!(rev().await, before, "no other device has to load anything");
        assert_eq!(t.s.db.count("SELECT count(*) FROM highlights WHERE reviewed_at IS NOT NULL").await, 1);
        // The second time does not move the time of the first.
        t.s.db.run("UPDATE highlights SET reviewed_at = '2026-01-01' WHERE id = 'd-1'").await;
        t.done(today(), "d-1").await;
        assert_eq!(t.s.db.count("SELECT count(*) FROM highlights WHERE reviewed_at = '2026-01-01'").await, 1);
        for id in ["young-0", "theirs-0", "nothing"] {
            assert_eq!(t.done(today(), id).await, (404, json!({ "error": "not found" })), "{id}");
        }
        assert_eq!(t.done(today() + Days::new(1), "e-0").await.0, 404, "that day has no review yet");
        for (body, error) in [
            (json!({ "day": today().to_string(), "action": "undo" }), "the action must be done"),
            (json!({ "day": "2020-01-01", "action": "done" }), "The date of this device is not right. Check its clock."),
            (json!({ "action": "done" }), "The day must be a date such as 2026-01-31."),
        ] {
            assert_eq!(t.s.json(Some(&t.token), "POST", "/api/review/e-0", body).await, (400, json!({ "error": error })));
        }
    }

    #[tokio::test]
    async fn never_is_done_until_the_undo() {
        let t = Setup::new().await;
        t.doc("a", "d", &[10]).await;
        assert_eq!(t.items(today()).await[0]["done"], json!(false));
        for (review, done) in [("never", true), ("normal", false)] {
            assert_eq!(t.s.json(Some(&t.token), "PATCH", "/api/highlights/d-0", json!({ "review": review })).await.0, 200);
            assert_eq!(t.items(today()).await[0]["done"], json!(done), "{review}");
        }
        t.s.db.run("UPDATE highlights SET review = 'never'").await;
        assert_eq!(t.ids(today() + Days::new(1)).await, Vec::<String>::new());
    }

    #[tokio::test]
    async fn deleted_highlights_go_and_an_empty_review_is_tried_again() {
        let t = Setup::new().await;
        assert_eq!(t.get(&today().to_string()).await, (200, json!({ "day": today().to_string(), "items": [] })));
        t.doc("a", "d", &[10, 20]).await;
        t.doc("a", "e", &[30]).await;
        assert_eq!(t.ids(today()).await, ["e-0", "d-1", "d-0"]);
        assert_eq!(t.s.json(Some(&t.token), "DELETE", "/api/highlights/d-1", json!(null)).await.0, 200);
        assert_eq!(t.ids(today()).await, ["e-0", "d-0"]);
        assert_eq!(t.done(today(), "d-1").await.0, 404);
        for (sql, expected) in [
            ("UPDATE documents SET deleted_at = now() WHERE id = 'e'", vec!["d-0"]),
            ("UPDATE documents SET deleted_at = NULL", vec!["e-0", "d-0"]),
        ] {
            t.s.db.run(sql).await;
            assert_eq!(t.ids(today()).await, expected);
        }
        // Never one of another user, also not if its id were in the row by a mistake.
        t.doc("b", "theirs", &[30]).await;
        t.s.db.run("UPDATE reviews SET highlight_ids = '{theirs-0,d-0}'").await;
        assert_eq!(t.ids(today()).await, ["d-0"]);
        assert_eq!(t.done(today(), "theirs-0").await.0, 404);
        // The rows of old days go.
        t.s.db.run("INSERT INTO reviews SELECT 'a', current_date - n, '{d-0}' FROM generate_series(3, 5) n").await;
        t.s.db.run("INSERT INTO reviews VALUES ('b', current_date - 5, '{theirs-0}')").await;
        t.ids(today() + Days::new(1)).await;
        assert_eq!(
            (
                t.s.db.count("SELECT count(*) FROM reviews WHERE user_id = 'a'").await,
                t.s.db.count("SELECT count(*) FROM reviews WHERE user_id = 'b'").await
            ),
            (2, 1)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn many_requests_at_once() {
        let t = std::sync::Arc::new(Setup::new().await);
        for n in 0..10 {
            t.doc("a", &format!("d{n}"), &[40, 41]).await;
        }
        let calls: Vec<_> = (0..12)
            .map(|_| {
                tokio::spawn({
                    let t = t.clone();
                    async move { t.ids(today()).await }
                })
            })
            .collect();
        let first = t.ids(today()).await;
        assert_eq!(first.len(), 5);
        for call in calls {
            assert_eq!(call.await.unwrap(), first);
        }
        // All are done at once, while others read, and none is lost.
        let calls: Vec<_> = first
            .iter()
            .cloned()
            .map(|id| {
                tokio::spawn({
                    let t = t.clone();
                    async move { (t.done(today(), &id).await.0, t.ids(today()).await.len()) }
                })
            })
            .collect();
        for call in calls {
            assert_eq!(call.await.unwrap(), (200, 5));
        }
        assert_eq!(t.s.db.count("SELECT cardinality(done_ids)::bigint FROM reviews").await, 5);
    }
}
