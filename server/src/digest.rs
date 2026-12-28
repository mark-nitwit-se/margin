//! The Daily Digest: a few new items of the Feed and a few documents from Later. The selection is made once for each user
//! and day, and stored, so that it stays the same while the user works through it.

use crate::auth::{User, UserId};
use crate::documents::{self, Doc};
use crate::error::{ApiResult, AppError};
use crate::{db, AppState};
use axum::extract::{Query, State};
use axum::Json;
use chrono::{NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;

/// The most documents of each part.
const PART: i64 = 3;

#[derive(Deserialize)]
pub struct DigestParams {
    /// The date where the user is, such as 2026-01-31. The server does not know the time zone of the user.
    day: Option<String>,
}

#[derive(Serialize)]
pub struct Digest {
    day: NaiveDate,
    items: Vec<Item>,
}

#[derive(Serialize)]
struct Item {
    /// The part that chose the document: feed | later. Its location can be another one by now.
    from: &'static str,
    #[serde(flatten)]
    doc: Doc,
}

/// Reads the date of the client. It can differ from the UTC date by one day, and not by more.
pub fn read_day(day: Option<&str>, today: NaiveDate) -> ApiResult<NaiveDate> {
    let day = day
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
        .ok_or_else(|| AppError::bad_request("The day must be a date such as 2026-01-31."))?;
    if (day - today).num_days().abs() > 1 {
        return Err(AppError::bad_request("The date of this device is not right. Check its clock."));
    }
    Ok(day)
}

pub async fn get_digest(State(state): State<AppState>, user: User, Query(p): Query<DigestParams>) -> ApiResult<Json<Digest>> {
    let day = read_day(p.day.as_deref(), Utc::now().date_naive())?;
    let mut tx = state.db.begin().await?;
    // Two requests at once, such as from two tabs, must not make two selections.
    db::lock(&mut tx, db::Lock::Digest, &user.id).await?;
    let stored: Option<(Vec<String>, Vec<String>)> =
        sqlx::query_as("SELECT feed_ids, later_ids FROM digests WHERE user_id = $1 AND day = $2")
            .bind(&user.id)
            .bind(day)
            .fetch_optional(&mut *tx)
            .await?;
    let (feed, later) = match stored {
        Some(ids) => ids,
        None => select(&mut tx, &user.id, day).await?,
    };
    let mut items = vec![];
    for (from, ids) in [("feed", &feed), ("later", &later)] {
        items.extend(documents::load_docs(&mut tx, &user.id, ids).await?.into_iter().map(|doc| Item { from, doc }));
    }
    tx.commit().await?;
    Ok(Json(Digest { day, items }))
}

/// Chooses the documents of a day and stores them. Needs the lock, and that the day has no row yet. An empty selection is not stored: a user who then subscribes to a feed
/// or moves something to Later does not have to wait for the next day.
async fn select(tx: &mut PgConnection, user: &UserId, day: NaiveDate) -> sqlx::Result<(Vec<String>, Vec<String>)> {
    // The newest unseen item of each feed, and of those the newest. Documents in the Feed without a feed count as one feed.
    let feed: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM (
            SELECT DISTINCT ON (feed_id) id, saved_at FROM documents
            WHERE user_id = $1 AND deleted_at IS NULL AND location = 'feed' AND NOT seen
            ORDER BY feed_id, saved_at DESC, id DESC
         ) newest ORDER BY saved_at DESC, id DESC LIMIT $2",
    )
    .bind(user)
    .bind(PART)
    .fetch_all(&mut *tx)
    .await?;
    // The hash gives each day another order, in which an old document is as likely to be first as a new one.
    let later: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM documents
         WHERE user_id = $1 AND deleted_at IS NULL AND location = 'later' AND status = 'ready' AND reading_progress < 0.98
         ORDER BY md5($2 || id), id LIMIT $3",
    )
    .bind(user)
    .bind(day.to_string())
    .bind(PART)
    .fetch_all(&mut *tx)
    .await?;
    if !feed.is_empty() || !later.is_empty() {
        // The day before can still be today on another device.
        sqlx::query("DELETE FROM digests WHERE user_id = $1 AND day < $2::date - 1").bind(user).bind(day).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO digests (user_id, day, feed_ids, later_ids) VALUES ($1, $2, $3, $4)")
            .bind(user)
            .bind(day)
            .bind(&feed)
            .bind(&later)
            .execute(tx)
            .await?;
    }
    Ok((feed, later))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdb::{TestDb, TestServer};
    use chrono::Days;
    use serde_json::{json, Value};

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

        async fn feed(&self, user: &str, feed: &str) {
            sqlx::query(
                "INSERT INTO feeds (user_id, id, url, title, created_at) VALUES ($1, $2, 'https://x.example.com/' || $2, $2, now())",
            )
            .bind(user)
            .bind(feed)
            .execute(&self.s.db.pool)
            .await
            .unwrap();
        }

        /// Adds a document that was saved some hours ago. One with a feed is in the Feed, one without is in Later.
        async fn doc(&self, user: &str, id: &str, feed: Option<&str>, hours: i32) {
            sqlx::query(
                "INSERT INTO documents (user_id, id, title, feed_id, location, saved_at, updated_at)
                 VALUES ($1, $2, $2, $3, CASE WHEN $3 IS NULL THEN 'later' ELSE 'feed' END, now() - make_interval(hours => $4), now())",
            )
            .bind(user)
            .bind(id)
            .bind(feed)
            .bind(hours)
            .execute(&self.s.db.pool)
            .await
            .unwrap();
        }

        async fn later(&self, user: &str, n: i32) {
            for i in 0..n {
                self.doc(user, &format!("{user}-later-{i}"), None, i).await;
            }
        }

        async fn get(&self, day: &str) -> (u16, Value) {
            self.s.json(Some(&self.token), "GET", &format!("/api/digest?day={day}"), json!(null)).await
        }

        /// The ids of both parts of the digest, for today or for a day after or before it.
        async fn ids(&self, day: NaiveDate) -> (Vec<String>, Vec<String>) {
            let (status, v) = self.get(&day.to_string()).await;
            assert_eq!((status, &v["day"]), (200, &json!(day.to_string())), "{v}");
            let of = |from: &str| {
                v["items"].as_array().unwrap().iter().filter(|d| d["from"] == from).map(|d| d["id"].as_str().unwrap().to_string()).collect()
            };
            (of("feed"), of("later"))
        }
    }

    fn today() -> NaiveDate {
        Utc::now().date_naive()
    }

    #[tokio::test]
    async fn the_newest_unseen_item_of_three_feeds() {
        let t = Setup::new().await;
        for feed in ["old", "new", "busy", "middle", "read", "gone"] {
            t.feed("a", feed).await;
        }
        for (id, feed, hours) in [
            ("old-1", "old", 50),
            ("new-1", "new", 1),
            ("busy-1", "busy", 2),
            ("busy-2", "busy", 3),
            ("busy-3", "busy", 4),
            ("middle-seen", "middle", 0),
            ("middle-1", "middle", 20),
            ("middle-2", "middle", 21),
            ("read-1", "read", 0),
            ("gone-1", "gone", 0),
        ] {
            t.doc("a", id, Some(feed), hours).await;
        }
        t.s.db.run("UPDATE documents SET seen = TRUE WHERE id IN ('middle-seen', 'read-1')").await;
        t.s.db.run("UPDATE documents SET deleted_at = now() WHERE id = 'gone-1'").await;
        assert_eq!(t.ids(today()).await, (vec!["new-1".into(), "busy-1".into(), "middle-1".into()], vec![]));
    }

    #[tokio::test]
    async fn equal_times_are_decided_by_the_id() {
        let t = Setup::new().await;
        for feed in ["f", "g"] {
            t.feed("a", feed).await;
            for id in ["1", "3", "2"] {
                t.doc("a", &format!("{feed}{id}"), Some(feed), 0).await;
            }
        }
        t.s.db.run("UPDATE documents SET saved_at = '2026-01-01'").await;
        assert_eq!(t.ids(today()).await.0, ["g3", "f3"]);
    }

    #[tokio::test]
    async fn only_documents_of_later_that_can_be_read() {
        let t = Setup::new().await;
        t.later("a", 7).await;
        t.s.db.run("UPDATE documents SET reading_progress = 0.98 WHERE id = 'a-later-0'").await;
        t.s.db.run("UPDATE documents SET status = 'failed' WHERE id = 'a-later-1'").await;
        t.s.db.run("UPDATE documents SET status = 'processing' WHERE id = 'a-later-2'").await;
        t.s.db.run("UPDATE documents SET deleted_at = now() WHERE id = 'a-later-3'").await;
        t.s.db.run("UPDATE documents SET location = 'inbox' WHERE id = 'a-later-4'").await;
        t.s.db.run("UPDATE documents SET reading_progress = 0.97 WHERE id = 'a-later-5'").await;
        let (feed, mut later) = t.ids(today()).await;
        later.sort();
        assert_eq!((feed, later), (vec![], vec!["a-later-5".into(), "a-later-6".into()]));
    }

    #[tokio::test]
    async fn the_same_all_day_and_another_one_the_next_day() {
        let t = Setup::new().await;
        t.later("a", 40).await;
        t.feed("a", "f").await;
        t.doc("a", "item", Some("f"), 5).await;
        let first = t.ids(today()).await;
        assert_eq!((first.0.len(), first.1.len()), (1, 3));
        // What arrives later in the day waits for the next one.
        t.doc("a", "newer", Some("f"), 0).await;
        t.s.db.run("INSERT INTO documents (user_id, id, title, location, saved_at, updated_at) SELECT 'a', 'more-' || n, 'M', 'later', now(), now() FROM generate_series(1, 40) n").await;
        assert_eq!(t.ids(today()).await, first);
        let next = t.ids(today() + Days::new(1)).await;
        assert_eq!(next.0, ["newer"]);
        assert_ne!(next.1, first.1);
        assert_eq!(t.s.db.count("SELECT count(*) FROM digests").await, 2);
    }

    #[tokio::test]
    async fn two_dates_keep_their_own_selection() {
        let t = Setup::new().await;
        t.later("a", 40).await;
        t.feed("a", "f").await;
        t.doc("a", "item", Some("f"), 5).await;
        t.s.db.run("INSERT INTO digests SELECT 'a', current_date - n, '{}', '{a-later-0}' FROM generate_series(3, 5) n").await;
        t.s.db.run("INSERT INTO digests VALUES ('b', current_date - 5, '{}', '{}')").await;
        let (here, there) = (today(), today() + Days::new(1));
        let first = t.ids(here).await;
        assert_eq!(t.s.db.count("SELECT count(*) FROM digests WHERE user_id = 'a'").await, 1, "the old rows are gone");
        assert_eq!(t.s.db.count("SELECT count(*) FROM digests WHERE user_id = 'b'").await, 1, "those of others stay");
        // Everything of the first date is done before the other device asks.
        t.s.db.run("UPDATE documents SET seen = TRUE WHERE id = 'item'").await;
        sqlx::query("UPDATE documents SET reading_progress = 1 WHERE id = ANY($1)").bind(&first.1).execute(&t.s.db.pool).await.unwrap();
        let second = t.ids(there).await;
        assert!(second.0.is_empty() && second.1.len() == 3 && second.1.iter().all(|id| !first.1.contains(id)), "{second:?}");
        for _ in 0..2 {
            assert_eq!(t.ids(here).await, first);
            assert_eq!(t.ids(there).await, second);
        }
    }

    #[tokio::test]
    async fn done_documents_stay_and_deleted_ones_go() {
        let t = Setup::new().await;
        t.later("a", 3).await;
        for feed in ["f", "g"] {
            t.feed("a", feed).await;
            t.doc("a", &format!("{feed}-item"), Some(feed), 1).await;
        }
        let first = t.ids(today()).await;
        assert_eq!((first.0.len(), first.1.len()), (2, 3));
        let call = |method: &'static str, path: String, body: Value| {
            let t = &t;
            async move { assert_eq!(t.s.json(Some(&t.token), method, &path, body).await.0, 200, "{method} {path}") }
        };
        call("POST", "/api/feed/mark-seen".into(), json!({})).await;
        call("PATCH", "/api/documents/f-item".into(), json!({ "location": "later" })).await;
        call("PATCH", "/api/documents/a-later-0".into(), json!({ "location": "archive" })).await;
        call("PATCH", "/api/documents/a-later-1".into(), json!({ "reading_progress": 1.0 })).await;
        call("PATCH", "/api/documents/a-later-2".into(), json!({ "location": "feed" })).await;
        // Each one stays in the part that chose it, in the same order, with its state of now.
        assert_eq!(t.ids(today()).await, first);
        let v = t.get(&today().to_string()).await.1;
        let find = |id: &str| v["items"].as_array().unwrap().iter().find(|d| d["id"] == id).unwrap().clone();
        assert_eq!(
            (&find("g-item")["seen"], &find("f-item")["location"], &find("a-later-0")["location"]),
            (&json!(true), &json!("later"), &json!("archive"))
        );

        // In the Trash, back again, and then deleted for good.
        let without = (first.0.clone(), first.1.iter().filter(|id| *id != "a-later-0").cloned().collect::<Vec<_>>());
        call("DELETE", "/api/documents/a-later-0".into(), json!(null)).await;
        assert_eq!(t.ids(today()).await, without);
        call("POST", "/api/documents/a-later-0/restore".into(), json!(null)).await;
        assert_eq!(t.ids(today()).await, first);
        call("DELETE", "/api/documents/a-later-0".into(), json!(null)).await;
        call("POST", "/api/trash/empty".into(), json!(null)).await;
        assert_eq!(t.ids(today()).await, without);
    }

    #[tokio::test]
    async fn an_empty_digest_is_tried_again() {
        let t = Setup::new().await;
        assert_eq!(t.get(&today().to_string()).await, (200, json!({ "day": today().to_string(), "items": [] })));
        t.later("a", 1).await;
        assert_eq!(t.ids(today()).await.1, ["a-later-0"]);
    }

    #[tokio::test]
    async fn never_a_document_of_another_user() {
        let t = Setup::new().await;
        t.later("b", 5).await;
        t.feed("b", "theirs").await;
        t.doc("b", "their-item", Some("theirs"), 0).await;
        assert_eq!(t.ids(today()).await, (vec![], vec![]));
        t.later("a", 1).await;
        assert_eq!(t.ids(today()).await, (vec![], vec!["a-later-0".into()]));
        // Also not if their ids were in the row by a mistake.
        t.s.db.run("UPDATE digests SET feed_ids = '{their-item}', later_ids = '{b-later-0,a-later-0}'").await;
        assert_eq!(t.ids(today()).await, (vec![], vec!["a-later-0".into()]));
        // The row goes with its user.
        t.s.db.run("DELETE FROM documents WHERE user_id = 'a'").await;
        t.s.db.run("DELETE FROM users WHERE id = 'a'").await;
        assert_eq!(t.s.db.count("SELECT count(*) FROM digests").await, 0);
    }

    #[tokio::test]
    async fn a_day_that_cannot_be_today_is_refused() {
        let t = Setup::new().await;
        for day in ["", "today", "2026-02-30", "2026-01-01T00:00:00Z", "%00"] {
            assert_eq!(t.get(day).await, (400, json!({ "error": "The day must be a date such as 2026-01-31." })), "{day}");
        }
        assert_eq!(t.s.json(Some(&t.token), "GET", "/api/digest", json!(null)).await.0, 400);
        assert_eq!(t.get("2020-01-01").await, (400, json!({ "error": "The date of this device is not right. Check its clock." })));
    }

    #[test]
    fn the_day_is_at_most_one_day_from_the_date_of_the_server() {
        let today: NaiveDate = "2026-03-01".parse().unwrap();
        let ok = |day: &str| read_day(Some(day), today).is_ok();
        assert!(["2026-02-28", "2026-03-01", "2026-03-02"].into_iter().all(ok));
        assert!(!["2026-02-27", "2026-03-03", "2027-03-01", "+262142-12-31", "-262143-01-01"].into_iter().any(ok));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn many_requests_at_once_make_one_selection() {
        let t = std::sync::Arc::new(Setup::new().await);
        t.later("a", 40).await;
        let ask = || {
            let calls: Vec<_> = (0..8)
                .map(|_| {
                    tokio::spawn({
                        let t = t.clone();
                        async move { t.ids(today()).await }
                    })
                })
                .collect();
            async move {
                let mut answers = vec![];
                for call in calls {
                    answers.push(call.await.unwrap());
                }
                answers
            }
        };
        // Without the lock this part can pass too, by luck. The second one tests the lock.
        let answers = ask().await;
        assert!(answers.iter().all(|a| *a == answers[0] && a.1.len() == 3), "{answers:?}");

        // A request that is in the middle of its selection. The others wait for it, and give the same answer.
        t.s.db.run("DELETE FROM digests").await;
        let mut first = t.s.db.pool.begin().await.unwrap();
        db::lock(&mut first, db::Lock::Digest, &UserId::from("a")).await.unwrap();
        let waiting = ask();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        sqlx::query("INSERT INTO digests VALUES ('a', $1, '{}', '{a-later-7}')").bind(today()).execute(&mut *first).await.unwrap();
        first.commit().await.unwrap();
        assert_eq!(waiting.await, vec![(vec![], vec!["a-later-7".to_string()]); 8]);
    }
}
