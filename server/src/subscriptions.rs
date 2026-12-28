//! The feeds that a user follows, and their folders: the handlers. What fetches a feed and stores its items is in feeds.rs.

use crate::address::with_scheme;
use crate::auth::{Caller, User, UserId};
use crate::db::time;
use crate::error::{found, ApiResult, AppError};
use crate::{db, feeds, AppState};
use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};

pub const SELECT_FEED: &str = "SELECT f.id, f.url, f.title, f.site_url, f.folder, f.last_fetched_at, f.last_error, f.created_at, f.rev
    FROM feeds f";

/// A feed without the number of its unseen items.
pub fn feed_json(r: &PgRow) -> sqlx::Result<Value> {
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "url": r.try_get::<String, _>("url")?,
        "title": r.try_get::<String, _>("title")?,
        "site_url": r.try_get::<Option<String>, _>("site_url")?,
        "folder": r.try_get::<Option<String>, _>("folder")?,
        "last_fetched_at": time(r, "last_fetched_at")?,
        "last_error": r.try_get::<Option<String>, _>("last_error")?,
    }))
}

async fn feeds_json(state: &AppState, user: &UserId) -> sqlx::Result<Vec<Value>> {
    let sql = "SELECT f.*, (SELECT count(*) FROM documents d WHERE d.feed_id = f.id AND d.location = 'feed' AND NOT d.seen AND d.deleted_at IS NULL) AS unseen
        FROM feeds f WHERE f.user_id = $1 ORDER BY lower(f.title) COLLATE \"C\", f.created_at, f.id";
    let rows = sqlx::query(sql).bind(user).fetch_all(&state.db).await?;
    rows.iter()
        .map(|r| {
            let mut feed = feed_json(r)?;
            feed["unseen"] = json!(r.try_get::<i64, _>("unseen")?);
            Ok(feed)
        })
        .collect()
}

pub(crate) async fn list_feeds(State(state): State<AppState>, user: Caller) -> ApiResult<Json<Vec<Value>>> {
    Ok(Json(feeds_json(&state, &user.id).await?))
}

/// The longest name of a feed folder, in characters.
pub(crate) const MAX_FOLDER: usize = 100;

/// The name of a feed folder as it is stored. A name with nothing in it means no folder.
pub(crate) fn clean_folder(name: &str) -> Option<String> {
    db::clean_or_none(name)
}

/// The same for a name that the user typed, which can be too long.
fn typed_folder(name: String) -> ApiResult<Option<String>> {
    let name = clean_folder(&name);
    if name.as_ref().is_some_and(|n| n.chars().count() > MAX_FOLDER) {
        return Err(AppError::bad_request(format!("The name of a folder can have at most {MAX_FOLDER} characters.")));
    }
    Ok(name)
}

#[derive(Deserialize)]
pub(crate) struct FeedBody {
    url: String,
    folder: Option<String>,
}

pub(crate) async fn add_feed(State(state): State<AppState>, user: User, Json(body): Json<FeedBody>) -> ApiResult<Json<Vec<Value>>> {
    let folder = body.folder.map(typed_folder).transpose()?.flatten();
    let url = with_scheme(&body.url);
    let (final_url, feed) = feeds::fetch_feed(&state.http, &url).await.map_err(|e| AppError::bad_request(feeds::error_text(&e)))?;
    let title = db::clean(feeds::feed_title(&feed, &final_url));
    // Nothing happens if the user has a subscription to this address already.
    let mut tx = db::change(&state, &user.id).await?;
    sqlx::query("INSERT INTO feeds (id, url, title, site_url, folder, created_at, user_id) VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING")
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&final_url)
        .bind(&title)
        .bind(feeds::feed_site_url(&feed).map(db::clean))
        .bind(folder)
        .bind(db::now())
        .bind(&user.id)
        .execute(&mut *tx)
        .await?;
    let id: String = sqlx::query_scalar("SELECT id FROM feeds WHERE url = $1 AND user_id = $2")
        .bind(&final_url)
        .bind(&user.id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    // A new subscription starts with its 20 most recent items.
    feeds::store_entries(&state, None, &id, &title, &feed, 20).await?;
    Ok(Json(feeds_json(&state, &user.id).await?))
}

#[derive(Deserialize)]
pub(crate) struct FeedPatch {
    title: Option<String>,
    folder: Option<String>,
}

/// Locks a feed of this user until the transaction ends. A refresh that runs at this time locks the feed too.
async fn lock_feed(tx: &mut PgConnection, user: &UserId, id: &str) -> sqlx::Result<()> {
    sqlx::query("SELECT 1 FROM feeds WHERE id = $1 AND user_id = $2 FOR UPDATE").bind(id).bind(user).fetch_one(tx).await?;
    Ok(())
}

pub(crate) async fn update_feed(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<FeedPatch>,
) -> ApiResult<Json<Vec<Value>>> {
    let folder = body.folder.map(typed_folder).transpose()?;
    let mut tx = db::change(&state, &user.id).await?;
    db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
    lock_feed(&mut tx, &user.id, &id).await?;
    if let Some(t) = body.title.and_then(db::clean_or_none) {
        sqlx::query("UPDATE feeds SET title = $1 WHERE id = $2 AND user_id = $3")
            .bind(&t)
            .bind(&id)
            .bind(&user.id)
            .execute(&mut *tx)
            .await?;
        // An item whose source the user edited keeps it.
        sqlx::query("UPDATE documents SET site_name = $1 WHERE feed_id = $2 AND user_id = $3 AND NOT 'site_name' = ANY (edited_fields)")
            .bind(&t)
            .bind(&id)
            .bind(&user.id)
            .execute(&mut *tx)
            .await?;
    }
    if let Some(f) = folder {
        sqlx::query("UPDATE feeds SET folder = $1 WHERE id = $2 AND user_id = $3")
            .bind(f)
            .bind(&id)
            .bind(&user.id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Json(feeds_json(&state, &user.id).await?))
}

#[derive(Deserialize)]
pub(crate) struct RenameFolderBody {
    from: String,
    to: String,
}

/// A folder is only a name on its feeds. The new name can be that of another folder, and then the two become one.
pub(crate) async fn rename_folder(
    State(state): State<AppState>,
    user: User,
    Json(body): Json<RenameFolderBody>,
) -> ApiResult<Json<Vec<Value>>> {
    let to = typed_folder(body.to)?.ok_or_else(|| AppError::bad_request("The folder needs a name."))?;
    let mut tx = db::change(&state, &user.id).await?;
    // The other changes to feeds take this lock too, so two of them never wait for each other.
    db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
    let done = sqlx::query("UPDATE feeds SET folder = $1 WHERE folder = $2 AND user_id = $3")
        .bind(to)
        .bind(body.from)
        .bind(&user.id)
        .execute(&mut *tx)
        .await?;
    found(done)?;
    tx.commit().await?;
    Ok(Json(feeds_json(&state, &user.id).await?))
}

pub(crate) async fn delete_feed(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Vec<Value>>> {
    let mut tx = db::change(&state, &user.id).await?;
    db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
    // A refresh must not add items between the two deletes.
    lock_feed(&mut tx, &user.id, &id).await?;
    // Items that are still in the Feed go away with the subscription. Items moved to the Library stay.
    sqlx::query("DELETE FROM documents WHERE feed_id = $1 AND user_id = $2 AND location = 'feed'")
        .bind(&id)
        .bind(&user.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM feeds WHERE id = $1 AND user_id = $2").bind(&id).bind(&user.id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(feeds_json(&state, &user.id).await?))
}

pub(crate) async fn refresh_feeds(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let added = feeds::refresh(&state, Some(&user.id)).await;
    Ok(Json(json!({ "added": added })))
}

#[derive(Deserialize)]
pub(crate) struct MarkSeenBody {
    feed_id: Option<String>,
    /// Only the items of the feeds in this folder.
    folder: Option<String>,
}

pub(crate) async fn mark_feed_seen(State(state): State<AppState>, user: User, Json(body): Json<MarkSeenBody>) -> ApiResult<Json<Value>> {
    let mut tx = db::change(&state, &user.id).await?;
    db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
    if let Some(feed) = &body.feed_id {
        lock_feed(&mut tx, &user.id, feed).await?;
    }
    let done = sqlx::query(
        "UPDATE documents SET seen = TRUE WHERE user_id = $2 AND location = 'feed' AND ($1::text IS NULL OR feed_id = $1)
            AND ($3::text IS NULL OR feed_id IN (SELECT id FROM feeds WHERE user_id = $2 AND folder = $3))",
    )
    .bind(body.feed_id)
    .bind(&user.id)
    .bind(body.folder)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "updated": done.rows_affected() })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdb::Api;
    use axum::http::StatusCode;

    /// The ids of the documents that a list gives.
    fn ids(docs: &Value) -> Vec<&str> {
        let mut ids: Vec<&str> = docs.as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap()).collect();
        ids.sort();
        ids
    }

    #[tokio::test]
    async fn feed_folders() {
        let api = Api::new().await;
        // Another user has a folder with the same name.
        api.db.user("other").await;
        for (user, id, folder) in [
            (api.db.owner.as_str(), "a", Some("News")),
            (api.db.owner.as_str(), "b", Some("News")),
            (api.db.owner.as_str(), "c", Some("Tech & more")),
            (api.db.owner.as_str(), "d", None),
            ("other", "x", Some("News")),
        ] {
            sqlx::query("INSERT INTO feeds (user_id, id, url, title, folder, created_at) VALUES ($1, $2, 'https://' || $2 || '.example.com', $2, $3, now())")
                .bind(user)
                .bind(id)
                .bind(folder)
                .execute(&api.db.pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO documents (user_id, id, title, category, location, feed_id, saved_at, updated_at) VALUES ($1, $2 || '1', $2, 'rss', 'feed', $2, now(), now())")
                .bind(user)
                .bind(id)
                .execute(&api.db.pool)
                .await
                .unwrap();
        }
        let get = |path: &'static str| api.ok("GET", path, json!(null));
        let folder_of = |feeds: &Value, id: &str| feeds.as_array().unwrap().iter().find(|f| f["id"] == id).unwrap()["folder"].clone();
        assert_eq!(ids(&get("/api/documents?location=feed&folder=News").await), ["a1", "b1"]);
        assert_eq!(ids(&get("/api/documents?location=feed&folder=Tech%20%26%20more").await), ["c1"]);
        assert_eq!(ids(&get("/api/documents?folder=News&feed_id=b").await), ["b1"]);
        assert_eq!(get("/api/documents?folder=Nothing").await, json!([]));

        // "Mark all seen" of a folder leaves the other feeds alone.
        assert_eq!(api.ok("POST", "/api/feed/mark-seen", json!({ "folder": "News" })).await["updated"], 2);
        assert_eq!(ids(&get("/api/documents?location=feed&seen=false").await), ["c1", "d1"]);
        assert_eq!(api.db.count("SELECT count(*) FROM documents WHERE user_id = 'other' AND seen").await, 0);

        // A name is trimmed, and an empty one means no folder.
        let feeds = api.ok("PATCH", "/api/feeds/d", json!({ "folder": "  New\0s " })).await;
        assert_eq!(folder_of(&feeds, "d"), "News");
        for empty in ["", " \t ", "\0"] {
            api.ok("PATCH", "/api/feeds/d", json!({ "folder": "News" })).await;
            assert_eq!(folder_of(&api.ok("PATCH", "/api/feeds/d", json!({ "folder": empty })).await, "d"), Value::Null);
        }
        // The limit counts characters, not bytes. A name that is too long changes nothing, also not the title.
        api.ok("PATCH", "/api/feeds/d", json!({ "folder": "å".repeat(100) })).await;
        let (status, v) = api.call("PATCH", "/api/feeds/d", json!({ "title": "T", "folder": "å".repeat(101) })).await;
        assert_eq!((status, &v["error"]), (StatusCode::BAD_REQUEST, &json!("The name of a folder can have at most 100 characters.")));
        let feeds = get("/api/feeds").await;
        assert_eq!(folder_of(&feeds, "d"), "å".repeat(100));
        assert!(feeds.as_array().unwrap().iter().all(|f| f["title"] != "T"));

        // A new name goes to all feeds of the folder, and to no other feed.
        let rename = |from: &str, to: &str| api.call("POST", "/api/feeds/rename-folder", json!({ "from": from, "to": to }));
        let (status, feeds) = rename("News", " Daily ").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(["a", "b", "c"].map(|id| folder_of(&feeds, id)), ["Daily", "Daily", "Tech & more"]);
        assert_eq!(api.db.count("SELECT count(*) FROM feeds WHERE id = 'x' AND folder = 'News'").await, 1);
        for (from, to, expected) in [
            ("Daily", " ", StatusCode::BAD_REQUEST),
            ("Daily", &*"x".repeat(101), StatusCode::BAD_REQUEST),
            ("News", "Mine", StatusCode::NOT_FOUND),
        ] {
            assert_eq!(rename(from, to).await.0, expected);
        }
        assert_eq!(get("/api/feeds").await, feeds);
        // The name of another folder puts the two together.
        let (_, feeds) = rename("Daily", "Tech & more").await;
        assert!(["a", "b", "c"].iter().all(|id| folder_of(&feeds, id) == "Tech & more"));
    }
}
