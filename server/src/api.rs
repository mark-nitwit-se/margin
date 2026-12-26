use crate::error::{ApiResult, AppError};
use crate::{db, feeds, filter, import, jobs, parser, AppState};
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::header;
use axum::response::Response;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use rusqlite::types::ToSql;
use rusqlite::{params, Connection, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/counts", get(counts))
        .route("/api/documents", get(list_documents).post(save_document))
        .route("/api/documents/upload", post(upload_document))
        .route("/api/documents/bulk-move", post(bulk_move))
        .route("/api/documents/{id}", get(get_document).patch(update_document).delete(delete_document))
        .route("/api/documents/{id}/restore", post(restore_document))
        .route("/api/documents/{id}/retry", post(retry_document))
        .route("/api/documents/{id}/file", get(document_file))
        .route("/api/documents/{id}/highlights", get(list_doc_highlights).post(create_highlight))
        .route("/api/highlights", get(list_highlights))
        .route("/api/highlights/{id}", patch(update_highlight).delete(delete_highlight))
        .route("/api/tags", get(list_tags))
        .route("/api/views", get(list_views).post(create_view))
        .route("/api/views/{id}", patch(update_view).delete(delete_view))
        .route("/api/feeds", get(list_feeds).post(add_feed))
        .route("/api/feeds/refresh", post(refresh_feeds))
        .route("/api/feeds/{id}", patch(update_feed).delete(delete_feed))
        .route("/api/feed/mark-seen", post(mark_feed_seen))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/trash/empty", post(empty_trash))
        .route("/api/import", post(import_file))
        .route("/api/imports", get(list_imports))
        .route("/api/imports/{id}/retry-failed", post(retry_import_failed))
        .route("/api/imports/{id}/failed", axum::routing::delete(delete_import_failed))
        .layer(DefaultBodyLimit::max(500 * 1024 * 1024))
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    Json(json!({ "name": "margin-server", "version": env!("CARGO_PKG_VERSION"), "auth_required": state.token.is_some() }))
}

// ---------------------------------------------------------------- documents

#[derive(Serialize)]
pub struct Doc {
    id: String,
    url: Option<String>,
    title: String,
    author: Option<String>,
    site_name: Option<String>,
    excerpt: Option<String>,
    image_url: Option<String>,
    word_count: i64,
    category: String,
    location: String,
    seen: bool,
    reading_progress: f64,
    note: Option<String>,
    feed_id: Option<String>,
    published_at: Option<String>,
    saved_at: String,
    updated_at: String,
    last_opened_at: Option<String>,
    deleted_at: Option<String>,
    tags: Vec<String>,
    highlight_count: i64,
    /// processing | ready | failed
    status: String,
    /// Why the processing failed, in words for the user.
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    content_html: Option<String>,
}

const SELECT_DOC: &str = "SELECT d.id, d.url, d.title, d.author, d.site_name, d.excerpt, d.image_url, d.word_count,
    d.category, d.location, d.seen, d.reading_progress, d.note, d.feed_id, d.published_at, d.saved_at, d.updated_at,
    d.last_opened_at, d.deleted_at,
    (SELECT group_concat(name, char(31)) FROM doc_tags t WHERE t.doc_id = d.id),
    (SELECT count(*) FROM highlights h WHERE h.doc_id = d.id),
    d.status, d.error
    FROM documents d";

fn row_to_doc(r: &Row) -> rusqlite::Result<Doc> {
    let tags: Option<String> = r.get(19)?;
    let mut tags: Vec<String> = tags.map(|t| t.split('\u{1f}').map(String::from).collect()).unwrap_or_default();
    tags.sort();
    Ok(Doc {
        id: r.get(0)?,
        url: r.get(1)?,
        title: r.get(2)?,
        author: r.get(3)?,
        site_name: r.get(4)?,
        excerpt: r.get(5)?,
        image_url: r.get(6)?,
        word_count: r.get(7)?,
        category: r.get(8)?,
        location: r.get(9)?,
        seen: r.get::<_, i64>(10)? != 0,
        reading_progress: r.get(11)?,
        note: r.get(12)?,
        feed_id: r.get(13)?,
        published_at: r.get(14)?,
        saved_at: r.get(15)?,
        updated_at: r.get(16)?,
        last_opened_at: r.get(17)?,
        deleted_at: r.get(18)?,
        tags,
        highlight_count: r.get(20)?,
        status: r.get(21)?,
        error: r.get(22)?,
        content_html: None,
    })
}

fn load_doc(conn: &Connection, id: &str, with_content: bool) -> rusqlite::Result<Doc> {
    let mut doc = conn.query_row(&format!("{SELECT_DOC} WHERE d.id = ?1"), [id], row_to_doc)?;
    if with_content {
        doc.content_html = Some(conn.query_row("SELECT content_html FROM documents WHERE id = ?1", [id], |r| r.get(0))?);
    }
    Ok(doc)
}

/// Turns free text into a safe FTS5 query with prefix matching on the last word.
fn fts_query(q: &str) -> Option<String> {
    let words: Vec<String> = q
        .split_whitespace()
        .map(|w| w.chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '\'').collect::<String>())
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return None;
    }
    let n = words.len();
    Some(
        words
            .iter()
            .enumerate()
            .map(|(i, w)| if i == n - 1 { format!("\"{w}\"*") } else { format!("\"{w}\"") })
            .collect::<Vec<_>>()
            .join(" "),
    )
}

#[derive(Deserialize, Default)]
struct ListParams {
    /// inbox | later | shortlist | archive | feed | library (all except feed) | trash
    location: Option<String>,
    category: Option<String>,
    tag: Option<String>,
    feed_id: Option<String>,
    seen: Option<bool>,
    q: Option<String>,
    /// A query in the language of filtered views.
    filter: Option<String>,
    /// saved | oldest | updated | opened | longest | shortest | continue | short | long
    sort: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

async fn list_documents(State(state): State<AppState>, Query(p): Query<ListParams>) -> ApiResult<Json<Vec<Doc>>> {
    let mut wheres: Vec<String> = vec![];
    let mut args: Vec<Box<dyn ToSql>> = vec![];
    match p.location.as_deref() {
        Some("trash") => wheres.push("d.deleted_at IS NOT NULL".into()),
        Some("library") => wheres.push("d.deleted_at IS NULL AND d.location != 'feed'".into()),
        Some(loc) => {
            wheres.push("d.deleted_at IS NULL AND d.location = ?".into());
            args.push(Box::new(loc.to_string()));
        }
        None => wheres.push("d.deleted_at IS NULL".into()),
    }
    if let Some(c) = p.category {
        wheres.push("d.category = ?".into());
        args.push(Box::new(c));
    }
    if let Some(t) = p.tag {
        wheres.push("EXISTS (SELECT 1 FROM doc_tags t WHERE t.doc_id = d.id AND t.name = ?)".into());
        args.push(Box::new(t));
    }
    if let Some(f) = p.feed_id {
        wheres.push("d.feed_id = ?".into());
        args.push(Box::new(f));
    }
    if let Some(s) = p.seen {
        wheres.push("d.seen = ?".into());
        args.push(Box::new(s as i64));
    }
    if let Some(q) = p.q.as_deref().and_then(fts_query) {
        wheres.push("d.id IN (SELECT doc_id FROM docs_fts WHERE docs_fts MATCH ?)".into());
        args.push(Box::new(q));
    }
    if let Some(f) = p.filter.as_deref().filter(|f| !f.trim().is_empty()) {
        let sql = filter::compile(f).map_err(AppError::bad_request)?;
        wheres.push(sql.clause);
        args.extend(sql.args);
    }
    let order = match p.sort.as_deref() {
        Some("updated") => "d.updated_at DESC",
        Some("oldest") => "d.saved_at ASC",
        Some("opened") => "d.last_opened_at IS NULL, d.last_opened_at DESC, d.saved_at DESC",
        Some("longest") => "d.word_count DESC",
        Some("shortest") => "d.word_count = 0, d.word_count ASC",
        Some("continue") => {
            wheres.push("d.last_opened_at IS NOT NULL AND d.reading_progress > 0 AND d.reading_progress < 0.98".into());
            "d.last_opened_at DESC"
        }
        Some("short") => {
            wheres.push("d.word_count > 0 AND d.word_count <= 1200".into());
            "d.saved_at DESC"
        }
        Some("long") => {
            wheres.push("d.word_count >= 4000".into());
            "d.saved_at DESC"
        }
        _ => "d.saved_at DESC",
    };
    let sql = format!(
        "{SELECT_DOC} WHERE {} ORDER BY {order} LIMIT ? OFFSET ?",
        wheres.join(" AND ")
    );
    args.push(Box::new(p.limit.unwrap_or(200).clamp(1, 1000)));
    args.push(Box::new(p.offset.unwrap_or(0).max(0)));
    let conn = state.db.lock().unwrap();
    let mut stmt = conn.prepare(&sql)?;
    let refs: Vec<&dyn ToSql> = args.iter().map(|a| a.as_ref()).collect();
    let docs = stmt.query_map(&refs[..], row_to_doc)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Json(docs))
}

async fn counts(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = state.db.lock().unwrap();
    let mut out = serde_json::Map::new();
    let mut stmt = conn.prepare("SELECT location, count(*) FROM documents WHERE deleted_at IS NULL GROUP BY location")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
    for row in rows {
        let (loc, n) = row?;
        out.insert(loc, json!(n));
    }
    let unseen: i64 = conn.query_row(
        "SELECT count(*) FROM documents WHERE deleted_at IS NULL AND location = 'feed' AND seen = 0",
        [],
        |r| r.get(0),
    )?;
    let trash: i64 = conn.query_row("SELECT count(*) FROM documents WHERE deleted_at IS NOT NULL", [], |r| r.get(0))?;
    let processing: i64 = conn.query_row(
        "SELECT count(*) FROM documents WHERE deleted_at IS NULL AND status = 'processing'",
        [],
        |r| r.get(0),
    )?;
    // Feeds that wait for their first fetch in the job queue, such as those of an OPML import.
    let feeds_pending: i64 = conn.query_row(
        "SELECT count(*) FROM jobs WHERE feed_id IS NOT NULL AND status IN ('queued', 'running')",
        [],
        |r| r.get(0),
    )?;
    out.insert("feeds_pending".into(), json!(feeds_pending));
    out.insert("feed_unseen".into(), json!(unseen));
    out.insert("processing".into(), json!(processing));
    out.insert("trash".into(), json!(trash));
    Ok(Json(Value::Object(out)))
}

fn set_tags(conn: &Connection, doc_id: &str, tags: &[String]) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM doc_tags WHERE doc_id = ?1", [doc_id])?;
    for tag in tags {
        let tag = tag.trim().to_lowercase();
        if !tag.is_empty() {
            conn.execute("INSERT OR IGNORE INTO doc_tags (doc_id, name) VALUES (?1, ?2)", params![doc_id, tag])?;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct SaveBody {
    url: String,
    location: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

fn valid_location(loc: &str) -> bool {
    matches!(loc, "inbox" | "later" | "shortlist" | "archive" | "feed")
}

async fn save_document(State(state): State<AppState>, Json(body): Json<SaveBody>) -> ApiResult<Json<Doc>> {
    let mut url = body.url.trim().to_string();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        url = format!("https://{url}");
    }
    url::Url::parse(&url).map_err(|_| AppError::bad_request("this is not a valid address"))?;
    let location = body.location.unwrap_or_else(|| "inbox".into());
    if !valid_location(&location) {
        return Err(AppError::bad_request("unknown location"));
    }

    // A document that is saved again moves to the top of its list. If it failed before, Margin tries it again.
    {
        let conn = state.db.lock().unwrap();
        let existing: Option<(String, String, String)> = conn
            .query_row(
                "SELECT id, status, category FROM documents WHERE url = ?1 AND deleted_at IS NULL AND location != 'feed'",
                [&url],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok();
        if let Some((id, status, category)) = existing {
            let now = db::now();
            conn.execute("UPDATE documents SET saved_at = ?1, updated_at = ?1 WHERE id = ?2", params![now, id])?;
            if status == "failed" {
                conn.execute("UPDATE documents SET status = 'processing', error = NULL WHERE id = ?1", [&id])?;
                enqueue_for(&state, &conn, &id, &category)?;
            }
            return Ok(Json(load_doc(&conn, &id, false)?));
        }
    }

    // The page is fetched and read by a background job. The placeholder shows the address until then.
    let id = uuid::Uuid::new_v4().to_string();
    let now = db::now();
    let conn = state.db.lock().unwrap();
    conn.execute(
        "INSERT INTO documents (id, url, title, site_name, category, location, seen, status, saved_at, updated_at)
         VALUES (?1, ?2, ?2, ?3, 'article', ?4, 1, 'processing', ?5, ?5)",
        params![id, url, parser::host_of(&url), location, now],
    )?;
    set_tags(&conn, &id, &body.tags)?;
    db::index_doc(&conn, &id, &url, None, "")?;
    state.enqueue(&conn, jobs::FETCH_ARTICLE, &id, None)?;
    Ok(Json(load_doc(&conn, &id, false)?))
}

async fn upload_document(State(state): State<AppState>, mut multipart: Multipart) -> ApiResult<Json<Doc>> {
    while let Some(field) = multipart.next_field().await.map_err(|e| AppError::bad_request(e.to_string()))? {
        if field.name() != Some("file") {
            continue;
        }
        let filename = field.file_name().unwrap_or("document.pdf").to_string();
        let bytes = field.bytes().await.map_err(|e| AppError::bad_request(e.to_string()))?;
        if !bytes.starts_with(b"%PDF") {
            return Err(AppError::bad_request("only PDF files are supported at this time"));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let rel = format!("files/{id}.pdf");
        tokio::fs::write(state.data_dir.join(&rel), &bytes).await.map_err(|e| anyhow::anyhow!(e))?;
        let title = filename.trim_end_matches(".pdf").trim_end_matches(".PDF").replace(['_', '-'], " ");
        // The text is read by a background job. The PDF can be read in the app before that.
        let now = db::now();
        let conn = state.db.lock().unwrap();
        conn.execute(
            "INSERT INTO documents (id, title, category, location, seen, file_path, status, saved_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'inbox', 1, ?3, 'processing', ?4, ?4)",
            params![id, title, rel, now],
        )?;
        db::index_doc(&conn, &id, &title, None, "")?;
        state.enqueue(&conn, jobs::EXTRACT_PDF, &id, Some(&jobs::pdf_payload(&title)))?;
        return Ok(Json(load_doc(&conn, &id, false)?));
    }
    Err(AppError::bad_request("the request has no file"))
}

async fn document_file(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let rel: Option<String> = {
        let conn = state.db.lock().unwrap();
        conn.query_row("SELECT file_path FROM documents WHERE id = ?1", [&id], |r| r.get(0))?
    };
    let rel = rel.ok_or_else(AppError::not_found)?;
    let bytes = tokio::fs::read(state.data_dir.join(rel)).await.map_err(|_| AppError::not_found())?;
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "application/pdf")
        .body(Body::from(bytes))
        .unwrap())
}

async fn get_document(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Doc>> {
    let conn = state.db.lock().unwrap();
    conn.execute(
        "UPDATE documents SET last_opened_at = ?1, seen = 1 WHERE id = ?2",
        params![db::now(), id],
    )?;
    Ok(Json(load_doc(&conn, &id, true)?))
}

#[derive(Deserialize)]
struct UpdateBody {
    location: Option<String>,
    reading_progress: Option<f64>,
    title: Option<String>,
    author: Option<String>,
    note: Option<String>,
    seen: Option<bool>,
    tags: Option<Vec<String>>,
    /// Moves the document to the top of its list.
    bump: Option<bool>,
}

async fn update_document(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateBody>,
) -> ApiResult<Json<Doc>> {
    let conn = state.db.lock().unwrap();
    let now = db::now();
    if let Some(loc) = &body.location {
        if !valid_location(loc) {
            return Err(AppError::bad_request("unknown location"));
        }
        conn.execute("UPDATE documents SET location = ?1, seen = 1 WHERE id = ?2", params![loc, id])?;
    }
    if let Some(p) = body.reading_progress {
        conn.execute("UPDATE documents SET reading_progress = ?1 WHERE id = ?2", params![p.clamp(0.0, 1.0), id])?;
    }
    if let Some(t) = body.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        conn.execute("UPDATE documents SET title = ?1 WHERE id = ?2", params![t, id])?;
        conn.execute("UPDATE docs_fts SET title = ?1 WHERE doc_id = ?2", params![t, id])?;
    }
    if let Some(a) = &body.author {
        let a = Some(a.trim()).filter(|a| !a.is_empty());
        conn.execute("UPDATE documents SET author = ?1 WHERE id = ?2", params![a, id])?;
        conn.execute("UPDATE docs_fts SET author = ?1 WHERE doc_id = ?2", params![a.unwrap_or(""), id])?;
    }
    if let Some(n) = &body.note {
        let n = Some(n.trim()).filter(|n| !n.is_empty());
        conn.execute("UPDATE documents SET note = ?1 WHERE id = ?2", params![n, id])?;
    }
    if let Some(s) = body.seen {
        conn.execute("UPDATE documents SET seen = ?1 WHERE id = ?2", params![s as i64, id])?;
    }
    if let Some(tags) = &body.tags {
        set_tags(&conn, &id, tags)?;
    }
    if body.bump == Some(true) {
        conn.execute("UPDATE documents SET saved_at = ?1 WHERE id = ?2", params![now, id])?;
    }
    conn.execute("UPDATE documents SET updated_at = ?1 WHERE id = ?2", params![now, id])?;
    Ok(Json(load_doc(&conn, &id, false)?))
}

#[derive(Deserialize)]
struct BulkMoveBody {
    from: String,
    to: String,
}

/// Moves each document in one location to a different location.
async fn bulk_move(State(state): State<AppState>, Json(body): Json<BulkMoveBody>) -> ApiResult<Json<Value>> {
    if !valid_location(&body.from) || !valid_location(&body.to) {
        return Err(AppError::bad_request("unknown location"));
    }
    let conn = state.db.lock().unwrap();
    let n = conn.execute(
        "UPDATE documents SET location = ?1, updated_at = ?2 WHERE location = ?3 AND deleted_at IS NULL",
        params![body.to, db::now(), body.from],
    )?;
    Ok(Json(json!({ "moved": n })))
}

#[derive(Deserialize)]
struct DeleteParams {
    permanent: Option<bool>,
}

fn purge(state: &AppState, conn: &Connection, id: &str) -> rusqlite::Result<()> {
    let file: Option<String> = conn.query_row("SELECT file_path FROM documents WHERE id = ?1", [id], |r| r.get(0))?;
    if let Some(rel) = file {
        let _ = std::fs::remove_file(state.data_dir.join(rel));
    }
    conn.execute("DELETE FROM docs_fts WHERE doc_id = ?1", [id])?;
    conn.execute("DELETE FROM documents WHERE id = ?1", [id])?;
    Ok(())
}

async fn delete_document(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(p): Query<DeleteParams>,
) -> ApiResult<Json<Value>> {
    let conn = state.db.lock().unwrap();
    if p.permanent == Some(true) {
        purge(&state, &conn, &id)?;
    } else {
        conn.execute("UPDATE documents SET deleted_at = ?1 WHERE id = ?2", params![db::now(), id])?;
    }
    Ok(Json(json!({ "ok": true })))
}

async fn restore_document(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Doc>> {
    let conn = state.db.lock().unwrap();
    conn.execute("UPDATE documents SET deleted_at = NULL WHERE id = ?1", [&id])?;
    // The worker skips documents in the Trash. A restored document that was still waiting gets a new job.
    let (status, category): (String, String) =
        conn.query_row("SELECT status, category FROM documents WHERE id = ?1", [&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    if status == "processing" && !jobs::has_active_job(&conn, &id)? {
        enqueue_for(&state, &conn, &id, &category)?;
    }
    Ok(Json(load_doc(&conn, &id, false)?))
}

fn enqueue_for(state: &AppState, conn: &Connection, id: &str, category: &str) -> rusqlite::Result<()> {
    let kind = jobs::kind_for(category);
    let (title, imported): (String, bool) =
        conn.query_row("SELECT title, import_id IS NOT NULL FROM documents WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let payload = if kind == jobs::EXTRACT_PDF {
        Some(jobs::pdf_payload(&title))
    } else if imported {
        // The title from the import file is still provisional: the title of the page replaces it.
        Some(jobs::article_payload(&title))
    } else {
        None
    };
    state.enqueue(conn, kind, id, payload.as_ref())
}

/// Runs the processing of a failed document again.
async fn retry_document(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Doc>> {
    let conn = state.db.lock().unwrap();
    let (status, category): (String, String) =
        conn.query_row("SELECT status, category FROM documents WHERE id = ?1", [&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    if status != "failed" {
        return Err(AppError::bad_request(if status == "processing" {
            "Margin is still reading this document"
        } else {
            "only a document that failed can be tried again"
        }));
    }
    conn.execute(
        "UPDATE documents SET status = 'processing', error = NULL, updated_at = ?1 WHERE id = ?2",
        params![db::now(), id],
    )?;
    enqueue_for(&state, &conn, &id, &category)?;
    Ok(Json(load_doc(&conn, &id, false)?))
}

async fn empty_trash(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = state.db.lock().unwrap();
    let ids: Vec<String> = {
        let mut stmt = conn.prepare("SELECT id FROM documents WHERE deleted_at IS NOT NULL")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for id in &ids {
        purge(&state, &conn, id)?;
    }
    Ok(Json(json!({ "deleted": ids.len() })))
}

// ---------------------------------------------------------------- highlights

#[derive(Serialize)]
struct Highlight {
    id: String,
    doc_id: String,
    text: String,
    note: Option<String>,
    color: String,
    tags: Vec<String>,
    start_offset: i64,
    end_offset: i64,
    /// 1-based page number for PDF highlights, null for articles.
    page: Option<i64>,
    created_at: String,
    updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    doc_title: Option<String>,
}

const SELECT_HL: &str = "SELECT h.id, h.doc_id, h.text, h.note, h.color, h.tags, h.start_offset, h.end_offset,
    h.created_at, h.updated_at, h.page FROM highlights h";

fn row_to_highlight(r: &Row) -> rusqlite::Result<Highlight> {
    let tags: String = r.get(5)?;
    Ok(Highlight {
        id: r.get(0)?,
        doc_id: r.get(1)?,
        text: r.get(2)?,
        note: r.get(3)?,
        color: r.get(4)?,
        tags: serde_json::from_str(&tags).unwrap_or_default(),
        start_offset: r.get(6)?,
        end_offset: r.get(7)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
        page: r.get(10)?,
        doc_title: None,
    })
}

async fn list_doc_highlights(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Vec<Highlight>>> {
    let conn = state.db.lock().unwrap();
    let mut stmt = conn.prepare(&format!("{SELECT_HL} WHERE h.doc_id = ?1 ORDER BY coalesce(h.page, 0), h.start_offset"))?;
    let rows = stmt.query_map([id], row_to_highlight)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Json(rows))
}

async fn list_highlights(State(state): State<AppState>) -> ApiResult<Json<Vec<Highlight>>> {
    let conn = state.db.lock().unwrap();
    let mut stmt = conn.prepare(
        "SELECT h.id, h.doc_id, h.text, h.note, h.color, h.tags, h.start_offset, h.end_offset, h.created_at,
            h.updated_at, h.page, d.title
         FROM highlights h JOIN documents d ON d.id = h.doc_id
         WHERE d.deleted_at IS NULL ORDER BY h.created_at DESC LIMIT 500",
    )?;
    let rows = stmt
        .query_map([], |r| {
            let mut h = row_to_highlight(r)?;
            h.doc_title = r.get(11)?;
            Ok(h)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
struct HighlightBody {
    text: String,
    start_offset: i64,
    end_offset: i64,
    #[serde(default)]
    page: Option<i64>,
    note: Option<String>,
    color: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

async fn create_highlight(
    State(state): State<AppState>,
    Path(doc_id): Path<String>,
    Json(body): Json<HighlightBody>,
) -> ApiResult<Json<Highlight>> {
    if body.end_offset <= body.start_offset {
        return Err(AppError::bad_request("the highlight is empty"));
    }
    if body.page.is_some_and(|p| p < 1) {
        return Err(AppError::bad_request("the page number must be 1 or more"));
    }
    let conn = state.db.lock().unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let now = db::now();
    conn.execute(
        "INSERT INTO highlights (id, doc_id, text, note, color, tags, start_offset, end_offset, page, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
        params![
            id,
            doc_id,
            body.text,
            body.note,
            body.color.unwrap_or_else(|| "yellow".into()),
            serde_json::to_string(&body.tags).unwrap(),
            body.start_offset,
            body.end_offset,
            body.page,
            now
        ],
    )?;
    conn.execute("UPDATE documents SET updated_at = ?1 WHERE id = ?2", params![now, doc_id])?;
    Ok(Json(conn.query_row(&format!("{SELECT_HL} WHERE h.id = ?1"), [&id], row_to_highlight)?))
}

#[derive(Deserialize)]
struct HighlightPatch {
    note: Option<String>,
    color: Option<String>,
    tags: Option<Vec<String>>,
}

async fn update_highlight(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<HighlightPatch>,
) -> ApiResult<Json<Highlight>> {
    let conn = state.db.lock().unwrap();
    if let Some(n) = &body.note {
        let n = Some(n.trim()).filter(|n| !n.is_empty());
        conn.execute("UPDATE highlights SET note = ?1 WHERE id = ?2", params![n, id])?;
    }
    if let Some(c) = &body.color {
        conn.execute("UPDATE highlights SET color = ?1 WHERE id = ?2", params![c, id])?;
    }
    if let Some(t) = &body.tags {
        conn.execute("UPDATE highlights SET tags = ?1 WHERE id = ?2", params![serde_json::to_string(t).unwrap(), id])?;
    }
    conn.execute("UPDATE highlights SET updated_at = ?1 WHERE id = ?2", params![db::now(), id])?;
    Ok(Json(conn.query_row(&format!("{SELECT_HL} WHERE h.id = ?1"), [&id], row_to_highlight)?))
}

async fn delete_highlight(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let conn = state.db.lock().unwrap();
    conn.execute("DELETE FROM highlights WHERE id = ?1", [id])?;
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------- tags

async fn list_tags(State(state): State<AppState>) -> ApiResult<Json<Vec<Value>>> {
    let conn = state.db.lock().unwrap();
    let mut stmt = conn.prepare(
        "SELECT t.name, count(*) FROM doc_tags t JOIN documents d ON d.id = t.doc_id
         WHERE d.deleted_at IS NULL GROUP BY t.name ORDER BY t.name",
    )?;
    let rows = stmt
        .query_map([], |r| Ok(json!({ "name": r.get::<_, String>(0)?, "count": r.get::<_, i64>(1)? })))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Json(rows))
}

// ---------------------------------------------------------------- filtered views

fn views_json(conn: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, query, icon, pinned, on_home, show_count, split, sort FROM views ORDER BY position, created_at",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, i64>(4)? != 0,
            r.get::<_, i64>(5)? != 0,
            r.get::<_, i64>(6)? != 0,
            r.get::<_, String>(7)?,
            r.get::<_, String>(8)?,
        ))
    })?;
    let mut out = vec![];
    for row in rows {
        let (id, name, query, icon, pinned, on_home, show_count, split, sort) = row?;
        let count = if show_count {
            filter::compile(&query).ok().and_then(|sql| {
                let refs: Vec<&dyn ToSql> = sql.args.iter().map(|a| a.as_ref()).collect();
                conn.query_row(
                    &format!("SELECT count(*) FROM documents d WHERE d.deleted_at IS NULL AND {}", sql.clause),
                    &refs[..],
                    |r| r.get::<_, i64>(0),
                )
                .ok()
            })
        } else {
            None
        };
        out.push(json!({
            "id": id, "name": name, "query": query, "icon": icon, "pinned": pinned, "on_home": on_home,
            "show_count": show_count, "split": split, "sort": sort, "count": count,
        }));
    }
    Ok(out)
}

async fn list_views(State(state): State<AppState>) -> ApiResult<Json<Vec<Value>>> {
    let conn = state.db.lock().unwrap();
    Ok(Json(views_json(&conn)?))
}

#[derive(Deserialize)]
struct ViewBody {
    name: Option<String>,
    query: Option<String>,
    icon: Option<String>,
    pinned: Option<bool>,
    on_home: Option<bool>,
    show_count: Option<bool>,
    split: Option<String>,
    sort: Option<String>,
}

fn apply_view(conn: &Connection, id: &str, body: &ViewBody) -> ApiResult<()> {
    if let Some(name) = body.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        conn.execute("UPDATE views SET name = ?1 WHERE id = ?2", params![name, id])?;
    }
    if let Some(query) = body.query.as_deref().map(str::trim) {
        filter::compile(query).map_err(AppError::bad_request)?;
        conn.execute("UPDATE views SET query = ?1 WHERE id = ?2", params![query, id])?;
    }
    if let Some(icon) = &body.icon {
        let icon = Some(icon.trim()).filter(|i| !i.is_empty());
        conn.execute("UPDATE views SET icon = ?1 WHERE id = ?2", params![icon, id])?;
    }
    if let Some(v) = body.pinned {
        conn.execute("UPDATE views SET pinned = ?1 WHERE id = ?2", params![v as i64, id])?;
    }
    if let Some(v) = body.on_home {
        conn.execute("UPDATE views SET on_home = ?1 WHERE id = ?2", params![v as i64, id])?;
    }
    if let Some(v) = body.show_count {
        conn.execute("UPDATE views SET show_count = ?1 WHERE id = ?2", params![v as i64, id])?;
    }
    if let Some(split) = body.split.as_deref() {
        if !matches!(split, "none" | "location" | "seen") {
            return Err(AppError::bad_request("unknown split"));
        }
        conn.execute("UPDATE views SET split = ?1 WHERE id = ?2", params![split, id])?;
    }
    if let Some(sort) = body.sort.as_deref() {
        conn.execute("UPDATE views SET sort = ?1 WHERE id = ?2", params![sort, id])?;
    }
    Ok(())
}

async fn create_view(State(state): State<AppState>, Json(body): Json<ViewBody>) -> ApiResult<Json<Value>> {
    let name = body.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| AppError::bad_request("the view needs a name"))?;
    let query = body.query.as_deref().map(str::trim).unwrap_or("");
    filter::compile(query).map_err(AppError::bad_request)?;
    let conn = state.db.lock().unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let position: i64 = conn.query_row("SELECT coalesce(max(position), 0) + 1 FROM views", [], |r| r.get(0))?;
    conn.execute(
        "INSERT INTO views (id, name, query, position, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, name, query, position, db::now()],
    )?;
    apply_view(&conn, &id, &body)?;
    Ok(Json(json!({ "id": id, "views": views_json(&conn)? })))
}

async fn update_view(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ViewBody>,
) -> ApiResult<Json<Vec<Value>>> {
    let conn = state.db.lock().unwrap();
    apply_view(&conn, &id, &body)?;
    Ok(Json(views_json(&conn)?))
}

async fn delete_view(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Vec<Value>>> {
    let conn = state.db.lock().unwrap();
    conn.execute("DELETE FROM views WHERE id = ?1", [id])?;
    Ok(Json(views_json(&conn)?))
}

// ---------------------------------------------------------------- feeds

fn feeds_json(conn: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT f.id, f.url, f.title, f.site_url, f.folder, f.last_fetched_at, f.last_error,
            (SELECT count(*) FROM documents d WHERE d.feed_id = f.id AND d.location = 'feed' AND d.seen = 0 AND d.deleted_at IS NULL)
         FROM feeds f ORDER BY f.title COLLATE NOCASE",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(json!({
            "id": r.get::<_, String>(0)?,
            "url": r.get::<_, String>(1)?,
            "title": r.get::<_, String>(2)?,
            "site_url": r.get::<_, Option<String>>(3)?,
            "folder": r.get::<_, Option<String>>(4)?,
            "last_fetched_at": r.get::<_, Option<String>>(5)?,
            "last_error": r.get::<_, Option<String>>(6)?,
            "unseen": r.get::<_, i64>(7)?,
        }))
    })?;
    rows.collect()
}

async fn list_feeds(State(state): State<AppState>) -> ApiResult<Json<Vec<Value>>> {
    let conn = state.db.lock().unwrap();
    Ok(Json(feeds_json(&conn)?))
}

#[derive(Deserialize)]
struct FeedBody {
    url: String,
    folder: Option<String>,
}

async fn add_feed(State(state): State<AppState>, Json(body): Json<FeedBody>) -> ApiResult<Json<Vec<Value>>> {
    let mut url = body.url.trim().to_string();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        url = format!("https://{url}");
    }
    let (final_url, feed) = feeds::fetch_feed(&state.http, &url)
        .await
        .map_err(|e| AppError::bad_request(format!("{e:#}")))?;
    let title = feeds::feed_title(&feed, &final_url);
    let id = {
        let conn = state.db.lock().unwrap();
        let existing: Option<String> = conn.query_row("SELECT id FROM feeds WHERE url = ?1", [&final_url], |r| r.get(0)).ok();
        match existing {
            Some(id) => id,
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                conn.execute(
                    "INSERT INTO feeds (id, url, title, site_url, folder, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![id, final_url, title, feeds::feed_site_url(&feed), body.folder, db::now()],
                )?;
                id
            }
        }
    };
    // A new subscription starts with its 20 most recent items.
    feeds::store_entries(&state, &id, &title, &feed, 20)?;
    let conn = state.db.lock().unwrap();
    Ok(Json(feeds_json(&conn)?))
}

#[derive(Deserialize)]
struct FeedPatch {
    title: Option<String>,
    folder: Option<String>,
}

async fn update_feed(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<FeedPatch>,
) -> ApiResult<Json<Vec<Value>>> {
    let conn = state.db.lock().unwrap();
    if let Some(t) = body.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        conn.execute("UPDATE feeds SET title = ?1 WHERE id = ?2", params![t, id])?;
        conn.execute("UPDATE documents SET site_name = ?1 WHERE feed_id = ?2", params![t, id])?;
    }
    if let Some(f) = &body.folder {
        let f = Some(f.trim()).filter(|f| !f.is_empty());
        conn.execute("UPDATE feeds SET folder = ?1 WHERE id = ?2", params![f, id])?;
    }
    Ok(Json(feeds_json(&conn)?))
}

async fn delete_feed(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Vec<Value>>> {
    let conn = state.db.lock().unwrap();
    // Items that are still in the Feed go away with the subscription. Items moved to the Library stay.
    conn.execute(
        "DELETE FROM docs_fts WHERE doc_id IN (SELECT id FROM documents WHERE feed_id = ?1 AND location = 'feed')",
        [&id],
    )?;
    conn.execute("DELETE FROM documents WHERE feed_id = ?1 AND location = 'feed'", [&id])?;
    conn.execute("DELETE FROM feeds WHERE id = ?1", [&id])?;
    Ok(Json(feeds_json(&conn)?))
}

async fn refresh_feeds(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let added = feeds::refresh_all(&state).await;
    Ok(Json(json!({ "added": added })))
}

#[derive(Deserialize)]
struct MarkSeenBody {
    feed_id: Option<String>,
}

async fn mark_feed_seen(State(state): State<AppState>, Json(body): Json<MarkSeenBody>) -> ApiResult<Json<Value>> {
    let conn = state.db.lock().unwrap();
    let n = match body.feed_id {
        Some(f) => conn.execute("UPDATE documents SET seen = 1 WHERE location = 'feed' AND feed_id = ?1", [f])?,
        None => conn.execute("UPDATE documents SET seen = 1 WHERE location = 'feed'", [])?,
    };
    Ok(Json(json!({ "updated": n })))
}

// ---------------------------------------------------------------- settings

async fn get_settings(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = state.db.lock().unwrap();
    let raw: Option<String> = conn.query_row("SELECT value FROM settings WHERE key = 'client'", [], |r| r.get(0)).ok();
    Ok(Json(raw.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_else(|| json!({}))))
}

async fn put_settings(State(state): State<AppState>, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let conn = state.db.lock().unwrap();
    conn.execute(
        "INSERT INTO settings (key, value) VALUES ('client', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [body.to_string()],
    )?;
    Ok(Json(body))
}

// ---------------------------------------------------------------- imports

/// The links and feeds of a parsed file that are not in Margin yet.
struct ImportPlan {
    parsed: import::Parsed,
    /// Indexes into `parsed.items` of the links to add.
    new_items: Vec<usize>,
    new_feeds: Vec<usize>,
    existing_links: usize,
    existing_feeds: usize,
}

fn plan_import(conn: &Connection, parsed: import::Parsed) -> rusqlite::Result<ImportPlan> {
    let mut new_items = vec![];
    let mut existing_links = 0;
    {
        let mut stmt = conn.prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM documents WHERE url = ?1 AND deleted_at IS NULL AND location != 'feed')",
        )?;
        for (i, item) in parsed.items.iter().enumerate() {
            if stmt.query_row([&item.url], |r| r.get::<_, bool>(0))? {
                existing_links += 1;
            } else {
                new_items.push(i);
            }
        }
    }
    let mut new_feeds = vec![];
    let mut existing_feeds = 0;
    {
        let mut stmt = conn.prepare_cached("SELECT EXISTS (SELECT 1 FROM feeds WHERE url = ?1)")?;
        for (i, feed) in parsed.feeds.iter().enumerate() {
            if stmt.query_row([&feed.url], |r| r.get::<_, bool>(0))? {
                existing_feeds += 1;
            } else {
                new_feeds.push(i);
            }
        }
    }
    Ok(ImportPlan { parsed, new_items, new_feeds, existing_links, existing_feeds })
}

/// Where a link goes: the place from the file if the user's library has it, otherwise the chosen location.
fn import_location<'a>(place: import::Place, unread: &'a str, allowed: &[String]) -> &'a str {
    match place.location() {
        Some(loc) if allowed.is_empty() || allowed.iter().any(|a| a == loc) => loc,
        _ => unread,
    }
}

fn plan_summary(plan: &ImportPlan, filename: &str, unread: &str, allowed: &[String]) -> Value {
    let p = &plan.parsed;
    let format = p.format.unwrap_or(import::Format::Csv);
    let sample: Vec<Value> = plan
        .new_items
        .iter()
        .take(5)
        .map(|&i| {
            let it = &p.items[i];
            json!({
                "url": it.url, "title": it.title, "tags": it.tags,
                "location": import_location(it.place, unread, allowed),
                "saved_at": it.saved_at.map(|d| d.to_rfc3339()),
            })
        })
        .collect();
    let sample_feeds: Vec<Value> = plan
        .new_feeds
        .iter()
        .take(5)
        .map(|&i| json!({ "url": p.feeds[i].url, "title": p.feeds[i].title, "folder": p.feeds[i].folder }))
        .collect();
    let archived = plan.new_items.iter().filter(|&&i| import_location(p.items[i].place, unread, allowed) == "archive").count();
    json!({
        "format": format.id(),
        "label": format.label(),
        "filename": filename,
        "links": plan.new_items.len(),
        "archived": archived,
        "feeds": plan.new_feeds.len(),
        "existing_links": plan.existing_links,
        "existing_feeds": plan.existing_feeds,
        "invalid": p.invalid,
        "duplicates": p.duplicates,
        "ignored": p.ignored,
        "sample": sample,
        "sample_feeds": sample_feeds,
    })
}

/// Reads an export of another app. With `dry_run=true` it only says what an import would add. Otherwise it
/// adds the links as placeholders and the feeds as subscriptions, in one transaction, and the job queue
/// fetches them afterwards with low priority.
async fn import_file(State(state): State<AppState>, mut multipart: Multipart) -> ApiResult<Json<Value>> {
    let mut file: Option<(String, Vec<u8>)> = None;
    let mut unread = "inbox".to_string();
    let mut allowed: Vec<String> = vec![];
    let mut dry_run = false;
    while let Some(mut field) = multipart.next_field().await.map_err(|e| AppError::bad_request(e.to_string()))? {
        match field.name() {
            Some("file") => {
                let name = field.file_name().unwrap_or("import").to_string();
                let mut bytes = Vec::new();
                while let Some(chunk) = field.chunk().await.map_err(|e| AppError::bad_request(e.to_string()))? {
                    bytes.extend_from_slice(&chunk);
                    if bytes.len() > import::MAX_FILE {
                        return Err(AppError::bad_request(format!(
                            "This file is too large. Margin imports files up to {} MB.",
                            import::MAX_FILE / (1024 * 1024)
                        )));
                    }
                }
                file = Some((name, bytes));
            }
            Some("location") => unread = field.text().await.unwrap_or_default().trim().to_string(),
            Some("locations") => {
                allowed = field.text().await.unwrap_or_default().split(',').map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
            }
            Some("dry_run") => dry_run = matches!(field.text().await.unwrap_or_default().trim(), "true" | "1"),
            _ => {}
        }
    }
    let Some((filename, bytes)) = file else { return Err(AppError::bad_request("the request has no file")) };
    if !valid_location(&unread) || unread == "feed" {
        return Err(AppError::bad_request("unknown location"));
    }
    if allowed.iter().any(|l| !valid_location(l)) {
        return Err(AppError::bad_request("unknown location"));
    }
    if bytes.is_empty() {
        return Err(AppError::bad_request("The file is empty."));
    }

    // Parsing is CPU work. It runs off the async threads.
    let name = filename.clone();
    let parsed = tokio::task::spawn_blocking(move || import::parse(&bytes, &name))
        .await
        .map_err(|e| anyhow::anyhow!("the import parser failed: {e}"))?
        .map_err(AppError::bad_request)?;
    if parsed.items.is_empty() && parsed.feeds.is_empty() && parsed.invalid == 0 && parsed.duplicates == 0 && parsed.ignored == 0 {
        return Err(AppError::bad_request("Margin found no links or feeds in this file."));
    }

    let mut conn = state.db.lock().unwrap();
    let plan = plan_import(&conn, parsed)?;
    let mut summary = plan_summary(&plan, &filename, &unread, &allowed);
    // A file with nothing new leaves no import behind.
    if dry_run || (plan.new_items.is_empty() && plan.new_feeds.is_empty()) {
        return Ok(Json(summary));
    }

    let tx = conn.transaction()?;
    let format = plan.parsed.format.unwrap_or(import::Format::Csv);
    tx.execute(
        "INSERT INTO imports (format, filename, created_at, links, feeds, existing, invalid, duplicates) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            format.id(),
            filename,
            db::now(),
            plan.new_items.len() as i64,
            plan.new_feeds.len() as i64,
            (plan.existing_links + plan.existing_feeds) as i64,
            plan.parsed.invalid as i64,
            plan.parsed.duplicates as i64
        ],
    )?;
    let import_id = tx.last_insert_rowid();
    let now = chrono::Utc::now();
    {
        let mut insert_doc = tx.prepare_cached(
            "INSERT INTO documents (id, url, title, site_name, image_url, note, category, location, seen, status, saved_at, updated_at, import_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'article', ?7, 1, 'processing', ?8, ?9, ?10)",
        )?;
        let mut insert_tag = tx.prepare_cached("INSERT OR IGNORE INTO doc_tags (doc_id, name) VALUES (?1, ?2)")?;
        // A new document has no row in the index yet, so there is nothing to delete first.
        let mut insert_fts = tx.prepare_cached("INSERT INTO docs_fts (doc_id, title, author, body) VALUES (?1, ?2, '', '')")?;
        let updated = db::now();
        for (n, &i) in plan.new_items.iter().enumerate() {
            let it = &plan.parsed.items[i];
            let id = uuid::Uuid::new_v4().to_string();
            let title = it.title.clone().unwrap_or_else(|| it.url.clone());
            // A link with no date keeps its place in the file: the first line is the newest.
            let saved = it.saved_at.unwrap_or_else(|| now - chrono::Duration::milliseconds(n as i64));
            let saved = saved.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            let location = import_location(it.place, &unread, &allowed);
            insert_doc.execute(params![
                id,
                it.url,
                title,
                parser::host_of(&it.url),
                it.image,
                it.note,
                location,
                saved,
                updated,
                import_id
            ])?;
            for tag in &it.tags {
                insert_tag.execute(params![id, tag])?;
            }
            insert_fts.execute(params![id, title])?;
            let payload = it.title.as_deref().map(jobs::article_payload);
            jobs::enqueue_with(&tx, jobs::FETCH_ARTICLE, jobs::Target::Doc(&id), payload.as_ref(), jobs::PRIORITY_LOW, now)?;
        }
        let mut insert_feed =
            tx.prepare_cached("INSERT OR IGNORE INTO feeds (id, url, title, folder, created_at) VALUES (?1, ?2, ?3, ?4, ?5)")?;
        for &i in &plan.new_feeds {
            let f = &plan.parsed.feeds[i];
            let id = uuid::Uuid::new_v4().to_string();
            let title = f.title.clone().or_else(|| parser::host_of(&f.url)).unwrap_or_else(|| f.url.clone());
            if insert_feed.execute(params![id, f.url, title, f.folder, updated])? == 1 {
                jobs::enqueue_with(&tx, jobs::REFRESH_FEED, jobs::Target::Feed(&id), None, jobs::PRIORITY_FEED, now)?;
            }
        }
    }
    tx.commit()?;
    drop(conn);
    state.jobs.notify_one();
    summary["import_id"] = json!(import_id);
    Ok(Json(summary))
}

async fn list_imports(State(state): State<AppState>) -> ApiResult<Json<Vec<Value>>> {
    let conn = state.db.lock().unwrap();
    let mut live: std::collections::HashMap<i64, (i64, i64, i64)> = std::collections::HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT import_id, status, count(*) FROM documents WHERE import_id IS NOT NULL AND deleted_at IS NULL GROUP BY import_id, status",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?;
        for row in rows {
            let (id, status, n) = row?;
            let e = live.entry(id).or_default();
            match status.as_str() {
                "ready" => e.0 += n,
                "processing" => e.1 += n,
                _ => e.2 += n,
            }
        }
    }
    let mut stmt = conn.prepare(
        "SELECT id, format, filename, created_at, links, feeds, existing, invalid, duplicates FROM imports ORDER BY id DESC LIMIT 50",
    )?;
    let rows = stmt
        .query_map([], |r| {
            let id: i64 = r.get(0)?;
            let format: String = r.get(1)?;
            let (ready, processing, failed) = live.get(&id).copied().unwrap_or_default();
            let label = match format.as_str() {
                "opml" => "OPML",
                "pocket" => "Pocket",
                "instapaper" => "Instapaper",
                "raindrop" => "Raindrop.io",
                "readwise" => "Readwise Reader",
                "bookmarks" => "Browser bookmarks",
                "text" => "List of links",
                _ => "CSV",
            };
            Ok(json!({
                "id": id, "format": format, "label": label, "filename": r.get::<_, Option<String>>(2)?,
                "created_at": r.get::<_, String>(3)?, "links": r.get::<_, i64>(4)?, "feeds": r.get::<_, i64>(5)?,
                "existing": r.get::<_, i64>(6)?, "invalid": r.get::<_, i64>(7)?, "duplicates": r.get::<_, i64>(8)?,
                "ready": ready, "processing": processing, "failed": failed,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Json(rows))
}

/// Queues the failed documents of an import again, with low priority.
async fn retry_import_failed(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let mut conn = state.db.lock().unwrap();
    let tx = conn.transaction()?;
    let docs: Vec<(String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT id, title FROM documents WHERE import_id = ?1 AND status = 'failed' AND deleted_at IS NULL AND category = 'article'",
        )?;
        let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let now = chrono::Utc::now();
    let updated = db::now();
    for (doc_id, title) in &docs {
        tx.execute("UPDATE documents SET status = 'processing', error = NULL, updated_at = ?1 WHERE id = ?2", params![updated, doc_id])?;
        let payload = jobs::article_payload(title);
        jobs::enqueue_with(&tx, jobs::FETCH_ARTICLE, jobs::Target::Doc(doc_id), Some(&payload), jobs::PRIORITY_LOW, now)?;
    }
    tx.commit()?;
    drop(conn);
    state.jobs.notify_one();
    Ok(Json(json!({ "retried": docs.len() })))
}

/// Deletes the failed documents of an import for good. Dead links are common in an old library.
async fn delete_import_failed(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let mut conn = state.db.lock().unwrap();
    let tx = conn.transaction()?;
    tx.execute(
        "DELETE FROM docs_fts WHERE doc_id IN (SELECT id FROM documents WHERE import_id = ?1 AND status = 'failed' AND file_path IS NULL)",
        [id],
    )?;
    let n = tx.execute("DELETE FROM documents WHERE import_id = ?1 AND status = 'failed' AND file_path IS NULL", [id])?;
    tx.commit()?;
    Ok(Json(json!({ "deleted": n })))
}
