//! The lists of documents and the search, with the condition that a bulk action shares with them, and the numbers beside the lists.

use crate::auth::{Caller, User, UserId};
use crate::documents::{row_to_doc, Doc, SELECT_DOC};
use crate::error::{ApiResult, AppError};
use crate::filter::{push, Arg};
use crate::{db, filter, AppState};
use axum::extract::{Query, State};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// What a list of documents shows. A bulk action takes the same parameters.
#[derive(Serialize, Deserialize, Default)]
pub struct ListParams {
    /// inbox | later | shortlist | archive | feed | library (all except feed) | trash
    pub location: Option<String>,
    category: Option<String>,
    pub tag: Option<String>,
    feed_id: Option<String>,
    /// Documents of all feeds in this folder. It does not limit the location: items that moved to the library are in it too.
    folder: Option<String>,
    seen: Option<bool>,
    /// The start of an id, for people who type one. The app never sends it, so `lists.ts` does not have it.
    id_prefix: Option<String>,
    pub q: Option<String>,
    /// A query in the language of filtered views.
    pub filter: Option<String>,
    /// saved | oldest | updated | opened | highlighted | longest | shortest | continue | relevance. Without one, a search gives
    /// the best matches first (see `RANKED`), and another list the newest.
    sort: Option<String>,
    /// At most 1,000 documents, and 200 without a value. A client that wants to know if there are more asks for one more than it shows.
    limit: Option<i64>,
    offset: Option<i64>,
}

/// The shortest start of an id that somebody can ask for. It has to mean one document in most cases.
const SHORTEST_ID: usize = 6;

/// Checks the start of an id. Ids have small letters.
fn id_start(typed: &str) -> ApiResult<String> {
    let good = (SHORTEST_ID..=36).contains(&typed.len()) && typed.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    if !good {
        return Err(AppError::bad_request(format!("The start of an id has {SHORTEST_ID} to 36 characters: 0 to 9, a to f, and dashes.")));
    }
    Ok(typed.to_ascii_lowercase())
}

/// The pattern for LIKE that finds what starts with this text, whatever signs are in it.
fn like_start(text: &str) -> String {
    text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_") + "%"
}

/// A time in a parameter, such as `2026-12-26T09:30:00.000Z`.
pub fn time_param(name: &str, text: &str) -> ApiResult<DateTime<Utc>> {
    let time = DateTime::parse_from_rfc3339(text).map(|t| t.with_timezone(&Utc));
    time.map_err(|_| AppError::bad_request(format!("{name} must be a time such as 2026-12-26T09:30:00.000Z.")))
}

/// The SQL condition on `documents d` for the documents of a list, without its limit and offset. `GET /api/documents` and
/// `POST /api/documents/bulk` both use it, so a bulk action changes exactly what the list shows. Every parameter that
/// leaves documents out must be in here.
pub fn list_condition(user: &UserId, p: &ListParams, args: &mut Vec<Arg>) -> ApiResult<String> {
    let mut wheres: Vec<String> = vec![filter::owned_by(user, args)];
    match &p.location {
        Some(l) if l == "trash" => wheres.push("d.deleted_at IS NOT NULL".into()),
        Some(l) if l == "library" => wheres.push("d.deleted_at IS NULL AND d.location != 'feed'".into()),
        Some(loc) => wheres.push(format!("d.deleted_at IS NULL AND d.location = {}", push(args, Arg::Text(loc.clone())))),
        None => wheres.push("d.deleted_at IS NULL".into()),
    }
    if let Some(c) = &p.category {
        wheres.push(format!("d.category = {}", push(args, Arg::Text(c.clone()))));
    }
    if let Some(t) = &p.tag {
        let t = push(args, Arg::Text(t.clone()));
        wheres.push(format!("EXISTS (SELECT 1 FROM doc_tags t WHERE t.doc_id = d.id AND t.name = {t})"));
    }
    if let Some(f) = &p.feed_id {
        wheres.push(format!("d.feed_id = {}", push(args, Arg::Text(f.clone()))));
    }
    if let Some(f) = &p.folder {
        let owner = push(args, Arg::Text(user.as_str().into()));
        let folder = push(args, Arg::Text(f.clone()));
        wheres.push(format!("d.feed_id IN (SELECT f.id FROM feeds f WHERE f.user_id = {owner} AND f.folder = {folder})"));
    }
    if let Some(s) = p.seen {
        wheres.push(format!("d.seen = {}", push(args, Arg::Bool(s))));
    }
    if let Some(start) = &p.id_prefix {
        let start = push(args, Arg::Text(like_start(&id_start(start)?)));
        wheres.push(format!("d.id LIKE {start}"));
    }
    if let Some(q) = p.q.as_deref().and_then(db::search_query) {
        let config = push(args, Arg::Text(db::search_config().into()));
        let exact = push(args, Arg::Text(q.exact));
        let mut cond = format!("s.tsv @@ to_tsquery({config}::text::regconfig, {exact})");
        if let Some(loose) = q.loose {
            let loose = push(args, Arg::Text(loose));
            cond = format!("({cond} OR (s.partial_positions AND s.tsv @@ to_tsquery({config}::text::regconfig, {loose})))");
        }
        wheres.push(format!("d.id IN (SELECT s.doc_id FROM document_search s WHERE {cond})"));
    }
    if let Some(f) = p.filter.as_deref().filter(|f| !f.trim().is_empty()) {
        wheres.push(filter::compile(user, f, args).map_err(AppError::bad_request)?);
    }
    // This order is about documents that somebody is reading, so it leaves out the others.
    if p.sort.as_deref() == Some("continue") {
        wheres.push("d.last_opened_at IS NOT NULL AND d.reading_progress > 0 AND d.reading_progress < 0.98".into());
    }
    Ok(wheres.join(" AND "))
}

pub(crate) async fn list_documents(State(state): State<AppState>, user: Caller, Query(p): Query<ListParams>) -> ApiResult<Json<Vec<Doc>>> {
    let (limit, offset) = (p.limit.unwrap_or(200).clamp(1, 1000), p.offset.unwrap_or(0).max(0));
    if matches!(p.sort.as_deref(), None | Some("relevance")) {
        if let Some(query) = p.q.as_deref().and_then(db::search_query) {
            return Ok(Json(best_matches(&state.db, &user.id, &p, query, (limit, offset), RANKED).await?));
        }
    }
    let mut args: Vec<Arg> = vec![];
    let condition = list_condition(&user.id, &p, &mut args)?;
    let order = match p.sort.as_deref() {
        Some("updated") => "d.updated_at DESC",
        Some("highlighted") => "(SELECT max(h.created_at) FROM highlights h WHERE h.doc_id = d.id) DESC NULLS LAST",
        Some("oldest") => "d.saved_at ASC",
        Some("opened") => "d.last_opened_at IS NULL, d.last_opened_at DESC, d.saved_at DESC",
        Some("longest") => "d.word_count DESC",
        Some("shortest") => "d.word_count = 0, d.word_count ASC",
        Some("continue") => "d.last_opened_at DESC",
        _ => "d.saved_at DESC",
    };
    let (limit, offset) = (push(&mut args, Arg::Int(limit)), push(&mut args, Arg::Int(offset)));
    // The id gives documents with the same value a fixed order, so that pages do not overlap.
    let sql = format!("{SELECT_DOC} WHERE {condition} ORDER BY {order}, d.id DESC LIMIT {limit} OFFSET {offset}");
    let rows = filter::query(sql, args).fetch_all(&state.db).await?;
    Ok(Json(rows.iter().map(row_to_doc).collect::<sqlx::Result<_>>()?))
}

/// How many matches of a search get a rank. The rank reads the search entry of each one, so with a word like "the" in a large
/// library it would take seconds.
pub const RANKED: i64 = 2000;

/// `limit` matches of a search from `offset` on: the newest `ranked` ones with the best first, and after them the older ones
/// with the newest first. The first group is also the start of the list by date, so the second one goes on in that list.
pub async fn best_matches(
    pool: &sqlx::PgPool,
    user: &UserId,
    p: &ListParams,
    query: db::SearchQuery,
    (limit, offset): (i64, i64),
    ranked: i64,
) -> ApiResult<Vec<Doc>> {
    let mut docs: Vec<Doc> = vec![];
    if offset < ranked {
        let mut args: Vec<Arg> = vec![];
        let condition = list_condition(user, p, &mut args)?;
        let rank = db::relevance(&push(&mut args, Arg::Text(db::search_config().into())), &push(&mut args, Arg::Text(query.exact)));
        let (newest, owner) = (push(&mut args, Arg::Int(ranked)), filter::owned_by(user, &mut args));
        let (limit, offset) = (push(&mut args, Arg::Int(limit.min(ranked - offset))), push(&mut args, Arg::Int(offset)));
        let sql = format!(
            "{SELECT_DOC} WHERE {owner} AND d.id IN (SELECT d.id FROM documents d WHERE {condition} ORDER BY d.saved_at DESC, d.id DESC LIMIT {newest})
             ORDER BY {rank} DESC NULLS LAST, d.saved_at DESC, d.id DESC LIMIT {limit} OFFSET {offset}"
        );
        docs = filter::query(sql, args).fetch_all(pool).await?.iter().map(row_to_doc).collect::<sqlx::Result<_>>()?;
    }
    if offset + limit > ranked {
        let offset_by_date = offset.max(ranked);
        let mut args: Vec<Arg> = vec![];
        let condition = list_condition(user, p, &mut args)?;
        let (limit, offset) = (push(&mut args, Arg::Int(offset + limit - offset_by_date)), push(&mut args, Arg::Int(offset_by_date)));
        let sql = format!("{SELECT_DOC} WHERE {condition} ORDER BY d.saved_at DESC, d.id DESC LIMIT {limit} OFFSET {offset}");
        for row in filter::query(sql, args).fetch_all(pool).await? {
            docs.push(row_to_doc(&row)?);
        }
    }
    Ok(docs)
}

pub(crate) async fn counts(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let mut conn = state.db.acquire().await?;
    let mut out = serde_json::Map::new();
    let rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT location, count(*) FROM documents WHERE user_id = $1 AND deleted_at IS NULL GROUP BY location")
            .bind(&user.id)
            .fetch_all(&mut *conn)
            .await?;
    for (loc, n) in rows {
        out.insert(loc, json!(n));
    }
    // `feeds_pending`: feeds that wait for their first fetch in the job queue, such as those of an OPML import.
    let (unseen, processing, trash, feeds_pending): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE deleted_at IS NULL AND location = 'feed' AND NOT seen),
            count(*) FILTER (WHERE deleted_at IS NULL AND status = 'processing'),
            count(*) FILTER (WHERE deleted_at IS NOT NULL),
            (SELECT count(*) FROM jobs WHERE user_id = $1 AND feed_id IS NOT NULL AND status IN ('queued', 'running'))
         FROM documents WHERE user_id = $1",
    )
    .bind(&user.id)
    .fetch_one(&mut *conn)
    .await?;
    out.insert("feeds_pending".into(), json!(feeds_pending));
    out.insert("feed_unseen".into(), json!(unseen));
    out.insert("processing".into(), json!(processing));
    out.insert("trash".into(), json!(trash));
    Ok(Json(Value::Object(out)))
}

pub(crate) async fn list_tags(State(state): State<AppState>, user: Caller) -> ApiResult<Json<Vec<Value>>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT t.name, count(*) FROM doc_tags t JOIN documents d ON d.id = t.doc_id
         WHERE d.user_id = $1 AND d.deleted_at IS NULL GROUP BY t.name ORDER BY t.name COLLATE \"C\"",
    )
    .bind(&user.id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows.into_iter().map(|(name, count)| json!({ "name": name, "count": count })).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs;
    use crate::testdb::Api;

    #[tokio::test]
    async fn the_highlighted_sort_follows_the_newest_highlight() {
        let api = Api::new().await;
        for id in ["a", "b", "c"] {
            api.doc(id, id, "").await;
        }
        // Explicit times: two highlights made through the API can have the same millisecond. A has the oldest and the second newest.
        api.db.run("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at)
            SELECT id, doc_id, 'x', 0, 1, at::timestamptz, at::timestamptz FROM (VALUES
                ('1', 'a', '2026-01-01T10:00:00Z'), ('2', 'a', '2026-01-02T10:00:00Z'), ('3', 'b', '2026-01-03T10:00:00Z')) v (id, doc_id, at)").await;
        // Saving the reading progress changes `updated_at`, and must not move the document.
        api.db.run("UPDATE documents SET updated_at = '2026-01-04T10:00:00Z'").await;
        api.ok("PATCH", "/api/documents/a", json!({ "reading_progress": 0.5 })).await;
        assert_eq!(api.db.count("SELECT count(*) FROM documents WHERE updated_at > '2026-01-04T10:00:00Z'").await, 1);
        let docs = api.ok("GET", "/api/documents?sort=highlighted", json!(null)).await;
        let ids: Vec<&str> = docs.as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["b", "a", "c"]);
    }

    #[tokio::test]
    async fn search() {
        let api = Api::new().await;
        api.doc("a", "Über die Brücke", "It's a read-later app at docs.example.com/guide/start, version 2.5").await;
        api.doc("b", "Later", "you read this. a later page; the example of a com").await;
        api.doc("c", "https://www.example.org/2026/rust_async", "").await;
        for (q, want) in [
            ("read", "ab"),
            ("READ later", "ab"),
            // Words that are typed as one stand next to each other in the text.
            ("read-later", "a"),
            ("example.com", "a"),
            ("it's", "a"),
            ("2.5", "a"),
            // The last word can be the start of a word. The others cannot.
            ("brid", ""),
            ("bru", "a"),
            ("exam", "abc"),
            ("exam read", ""),
            // Accents and case do not matter.
            ("uber brucke", "a"),
            ("ÜBER", "a"),
            ("rust", "c"),
            ("guide", "a"),
            // Text with no words does not limit the list, as before.
            ("&", "abc"),
            ("' : !", "abc"),
            // Anything else is only words.
            ("read & later", "ab"),
            ("read | nothing", ""),
            ("read:*", "ab"),
            ("'read' <-> \"later", "ab"),
            ("\\ read \\' (", "ab"),
            ("!read", "ab"),
            ("read\0", "ab"),
            ("日本", ""),
        ] {
            assert_eq!(api.search(q).await, want, "{q}");
        }
        // A new title replaces the old one in the index, and the text stays.
        api.ok("PATCH", "/api/documents/a", json!({ "title": "Tunnel", "author": "Zoë" })).await;
        assert_eq!(api.search("brucke").await, "");
        assert_eq!(api.search("tunnel zoe guide").await, "a");
    }

    #[tokio::test]
    async fn a_very_large_text_can_be_stored_and_searched() {
        let api = Api::new().await;
        // More different words than a search vector can hold.
        let mut body = String::from("firstword ");
        let mut n = 0u64;
        while body.len() < jobs::MAX_PDF_TEXT - 100 {
            n += 1;
            body.push_str(&format!("w{:x} ", n.wrapping_mul(0x9E37_79B9_7F4A_7C15)));
        }
        body.push_str("firstword-again");
        api.doc("a", "Numbers", &body).await;
        assert_eq!(api.search("firstword").await, "a");
        assert_eq!(api.search("numbers").await, "a");
        // Many words, but not many different ones: all are found, and so is a phrase at the end.
        api.doc("b", "Long", &format!("{} the very-end", "some words again and again ".repeat(100_000))).await;
        assert_eq!(api.search("very-end").await, "b");
        assert_eq!(api.search("end").await, "b");
        // One "word" of 5 MB.
        api.doc("c", "Blob", &"x".repeat(jobs::MAX_PDF_TEXT)).await;
        assert_eq!(api.search("blob").await, "c");
    }
}
