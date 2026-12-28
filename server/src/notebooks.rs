//! `GET /notebooks`: what a program needs to keep a folder of notes up to date. The documents that have a highlight or a note, each
//! with its highlights, and only those that changed since the last time.
//!
//! "Changed" comes from the numbers of the sync (`rev`, see sync.rs), which are times in milliseconds: the client gets the number of
//! the last change as `now`, in the form of a time, and sends it back as `changed_after`. A number becomes visible only after all
//! numbers below it. So nothing is missed, also not a change that was stored while this answer was read, which could happen with
//! `updated_at`. A new, changed or deleted highlight and a new tag give their document a new number, or have one themselves.

use crate::auth::{Caller, UserId};
use crate::error::ApiResult;
use crate::exports::{TAGS, WITH_NOTES};
use crate::filter::{push, Arg};
use crate::highlights::{self, Highlight, HL_ORDER};
use crate::lists::{self, ListParams};
use crate::{db, filter, sync, AppState};
use axum::extract::{Query, State};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{AssertSqlSafe, PgConnection, Row};
use std::collections::HashMap;

/// The most notebooks in one answer, and how many without a `limit`.
const MAX_NOTEBOOKS: i64 = 200;
const NOTEBOOKS: i64 = 50;
/// The most highlights of one notebook in an answer, and the most bytes of them. The rest comes from the route for the highlights of
/// a document.
pub const MAX_HIGHLIGHTS: i64 = 1000;
const MAX_NOTEBOOK: i64 = 4 * 1024 * 1024;
/// An answer has no other notebook after this many bytes. The first one comes always.
pub const MAX_ANSWER: i64 = 8 * 1024 * 1024;
/// The most ids in `removed`. With more, the client has to look at everything.
pub const MAX_REMOVED: i64 = 10_000;
/// About how many bytes a highlight takes in the answer.
const SIZE: &str = "(500 + octet_length(h.text) + octet_length(coalesce(h.note, '')) + octet_length(coalesce(h.image, '')) + octet_length(array_to_string(h.tags, ',')))";

#[derive(Deserialize)]
pub struct Params {
    /// `now` of an earlier answer. Without it: all notebooks.
    changed_after: Option<String>,
    // As in the list of documents.
    location: Option<String>,
    tag: Option<String>,
    filter: Option<String>,
    limit: Option<i64>,
    /// `next` of the page before. There is no `offset`: with one, a notebook would be left out when another one goes away between two pages.
    after: Option<String>,
}

#[derive(Serialize)]
pub struct Answer {
    /// Which library this is, see `library`.
    library: String,
    /// The time of the last change of the library that this answer knows.
    now: String,
    /// False if the server cannot say all that changed: `changed_after` is from before the oldest deletion that it remembers, from
    /// before a backup was restored, or later than `now`, or more was removed than fits in here.
    complete: bool,
    notebooks: Vec<Notebook>,
    /// Asks for the next page, as `after`. Null on the last page.
    next: Option<String>,
    /// The ids of documents that changed and have no notebook now. Only on the first page.
    removed: Vec<String>,
}

#[derive(Serialize)]
struct Notebook {
    id: String,
    url: Option<String>,
    title: String,
    author: Option<String>,
    site_name: Option<String>,
    note: Option<String>,
    tags: Vec<String>,
    published_at: Option<String>,
    saved_at: String,
    updated_at: String,
    highlights: Vec<Highlight>,
    /// There are more highlights than these.
    more_highlights: bool,
}

/// A name for the library of a user that says nothing else: a client that kept `now` can see that its token belongs to another account
/// now, or that the server is a new one. The id of the user itself stays in the server.
fn library(user: &UserId) -> String {
    let hash = Sha256::new().chain_update("margin library\0").chain_update(user.as_str()).finalize();
    hash[..16].iter().map(|b| format!("{b:02x}")).collect()
}

pub async fn list(State(state): State<AppState>, user: Caller, Query(p): Query<Params>) -> ApiResult<Json<Answer>> {
    let since = p.changed_after.as_deref().map(|t| lists::time_param("changed_after", t)).transpose()?.map(|t| t.timestamp_millis());
    let limit = p.limit.unwrap_or(NOTEBOOKS).clamp(1, MAX_NOTEBOOKS);
    let first = p.after.is_none();
    let mut list = ListParams::default();
    (list.location, list.tag, list.filter) = (p.location.map(db::clean), p.tag.map(db::clean), p.filter.map(db::clean));

    // Which notebooks there are, their highlights and `now` belong to the same moment.
    let mut tx = sync::snapshot(&state.db).await?;
    let (rev, forgotten) = sync::state_of(&mut *tx, &user.id).await?;

    let mut args: Vec<Arg> = vec![];
    let mut condition = format!("{} AND {WITH_NOTES}", lists::list_condition(&user.id, &list, &mut args)?);
    if let Some(since) = since {
        let (owner, since) = (push(&mut args, Arg::Text(user.id.as_str().into())), push(&mut args, Arg::Int(since)));
        condition += &format!(
            " AND d.id IN (SELECT c.id FROM documents c WHERE c.user_id = {owner} AND c.rev > {since}
                UNION SELECT c.doc_id FROM highlights c WHERE c.user_id = {owner} AND c.rev > {since})"
        );
    }
    if let Some(after) = p.after {
        condition += &format!(" AND d.id > {}", push(&mut args, Arg::Text(db::clean(after))));
    }
    let (most, owner) = (push(&mut args, Arg::Int(limit + 1)), push(&mut args, Arg::Text(user.id.as_str().into())));
    let sql = format!(
        "WITH page AS (SELECT d.id, octet_length(coalesce(d.note, '')) AS note FROM documents d WHERE {condition} ORDER BY d.id LIMIT {most})
         SELECT p.id, (p.note + (SELECT least(coalesce(sum({SIZE}), 0), {MAX_NOTEBOOK}) FROM highlights h WHERE h.doc_id = p.id AND h.user_id = {owner}))::bigint AS size FROM page p ORDER BY p.id"
    );
    let mut ids: Vec<String> = vec![];
    let mut size = 0;
    let mut more = false;
    for r in filter::query(sql, args).fetch_all(&mut *tx).await? {
        size += r.try_get::<i64, _>("size")?;
        if ids.len() as i64 == limit || (size > MAX_ANSWER && !ids.is_empty()) {
            more = true;
            break;
        }
        ids.push(r.try_get("id")?);
    }

    let notebooks = read(&mut tx, &user.id, &ids).await?;
    let mut removed = match since {
        Some(since) if first => removed(&mut tx, &user.id, since).await?,
        _ => vec![],
    };
    let all_removed = removed.len() as i64 <= MAX_REMOVED;
    removed.truncate(MAX_REMOVED as usize);
    Ok(Json(Answer {
        library: library(&user.id),
        now: db::ts(DateTime::from_timestamp_millis(rev).unwrap_or_default()),
        complete: since.is_none_or(|since| (forgotten..=rev).contains(&since)) && all_removed,
        next: ids.pop().filter(|_| more),
        notebooks,
        removed,
    }))
}

/// The notebooks of these documents, which are in the order of their ids.
async fn read(conn: &mut PgConnection, user: &UserId, ids: &[String]) -> sqlx::Result<Vec<Notebook>> {
    let sql = format!(
        "SELECT h.* FROM (SELECT h.*, row_number() OVER own AS place, sum({SIZE}) OVER own AS size, count(*) OVER (PARTITION BY h.doc_id) AS total
             FROM highlights h WHERE h.doc_id = ANY ($1) AND h.user_id = $2 WINDOW own AS (PARTITION BY h.doc_id ORDER BY {HL_ORDER})) h
         WHERE h.place <= {MAX_HIGHLIGHTS} AND (h.place = 1 OR h.size <= {MAX_NOTEBOOK}) ORDER BY h.doc_id, h.place"
    );
    // The highlights that are here, and how many there are.
    let mut highlights: HashMap<String, (Vec<Highlight>, i64)> = HashMap::new();
    for r in sqlx::query(AssertSqlSafe(sql)).bind(ids).bind(user).fetch_all(&mut *conn).await? {
        let of = highlights.entry(r.try_get("doc_id")?).or_default();
        of.0.push(highlights::row_to_highlight(&r)?);
        of.1 = r.try_get("total")?;
    }
    let sql = format!(
        "SELECT d.id, d.url, d.title, d.author, d.site_name, d.note, {TAGS}, d.published_at, d.saved_at, d.updated_at
         FROM documents d WHERE d.id = ANY ($1) AND d.user_id = $2 ORDER BY d.id"
    );
    let rows = sqlx::query(AssertSqlSafe(sql)).bind(ids).bind(user).fetch_all(conn).await?;
    let notebook = |r: &sqlx::postgres::PgRow| {
        let id: String = r.try_get("id")?;
        let (highlights, total) = highlights.remove(&id).unwrap_or_default();
        Ok(Notebook {
            id,
            url: r.try_get("url")?,
            title: r.try_get("title")?,
            author: r.try_get("author")?,
            site_name: r.try_get("site_name")?,
            note: r.try_get("note")?,
            tags: r.try_get("tags")?,
            published_at: r.try_get("published_at")?,
            // The time itself, as in the export. In the list of documents a feed item has the text of its feed here.
            saved_at: db::ts(r.try_get::<DateTime<Utc>, _>("saved_at")?),
            updated_at: db::ts(r.try_get::<DateTime<Utc>, _>("updated_at")?),
            more_highlights: total > highlights.len() as i64,
            highlights,
        })
    };
    rows.iter().map(notebook).collect()
}

/// The documents that changed after this number and have no notebook now, and those that were deleted for good. Nobody knows any more
/// if one of them had a notebook before, so there are ids in here that a client never saw. One more than the limit says that there are
/// more.
async fn removed(conn: &mut PgConnection, user: &UserId, since: i64) -> sqlx::Result<Vec<String>> {
    let sql = format!(
        "SELECT d.id FROM documents d WHERE d.user_id = $1 AND d.rev > $2 AND NOT ({WITH_NOTES})
         UNION SELECT x.id FROM sync_deleted x WHERE x.user_id = $1 AND x.kind = 'documents' AND x.rev > $2
             AND NOT EXISTS (SELECT 1 FROM documents d WHERE d.id = x.id AND d.user_id = $1)
         ORDER BY 1 LIMIT {MAX_REMOVED} + 1"
    );
    sqlx::query_scalar(AssertSqlSafe(sql)).bind(user).bind(since).fetch_all(conn).await
}
