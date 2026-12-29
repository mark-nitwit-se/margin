//! The documents of a library: one document with its text and its files, changes of it, the Trash, and a new attempt to read it. The lists
//! are in lists.rs, and what adds a document is in save.rs.

use crate::auth::{Caller, User, UserId};
use crate::blobs::remove_files;
use crate::db::time;
use crate::error::{found, ApiResult, AppError};
use crate::{blobs, db, full_text, import, jobs, organize, refetch, shares, AppState};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::postgres::PgRow;
use sqlx::{AssertSqlSafe, PgConnection, Row};
use std::time::Duration;

#[derive(Serialize)]
pub struct Doc {
    id: String,
    url: Option<String>,
    /// Where the text was read from, if that is another address than `url`: a copy in a web archive.
    read_from: Option<String>,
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
    /// How far the user read. It is less than `reading_progress` when the user only looked something up further on.
    furthest_progress: f64,
    note: Option<String>,
    feed_id: Option<String>,
    published_at: Option<String>,
    /// The fields that the user changed, by the names that they have here. Jobs do not change these. A title from an `organize` token is
    /// in here too, for the same reason.
    edited_fields: Vec<String>,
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
    /// Of a feed item: if its page replaced the text of the feed. pending | done | kept | failed, or null if nobody asked.
    full_text: Option<String>,
    /// Of a PDF: if `content_html` has its text. done | truncated | none | failed, or null while the server has not made it yet.
    pdf_text: Option<String>,
    /// The size of that text in bytes, so that a client can choose which ones to keep. Null for all others.
    text_size: Option<i64>,
    /// When its public link was made, or null if it has none. See shares.rs.
    shared_at: Option<String>,
    /// How far a new version of an article is that the user asked for: pending | ready | failed, or null if there is none. See refetch.rs.
    refetch: Option<String>,
    /// These five are from a job outside the server, or from the user. See organize.rs. The summary is plain text, never HTML.
    summary: Option<String>,
    kind: Option<String>,
    language: Option<String>,
    problem: Option<String>,
    topics: Vec<String>,
    /// The title from before a token changed it. Null if the title of now is not from a token.
    found_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    content_html: Option<String>,
    /// The images of the article that are stored here. Only together with the content.
    #[serde(skip_serializing_if = "Option::is_none")]
    images: Option<Vec<DocImage>>,
    /// The number of the last change, and of the last change of the content. See sync.rs.
    rev: i64,
    content_rev: i64,
    /// The `content_rev` that a new version of the article got when it took the place of the text (refetch.rs), or null. A client that has
    /// something from before it, such as a highlight, has offsets into another text. `content_rev` alone does not say that: copies of
    /// images raise it too.
    replaced_rev: Option<i64>,
}

/// The copy of an image. `url` is the address in the `src` of the stored HTML.
#[derive(Serialize, sqlx::FromRow)]
pub struct DocImage {
    pub url: String,
    pub hash: String,
    /// In bytes. A client that keeps copies plans its space with it.
    pub size: i64,
}

pub const SELECT_DOC: &str = "SELECT d.id, d.url, d.read_from, d.title, d.author, d.site_name, d.excerpt, d.image_url, d.word_count,
    d.category, d.location, d.seen, d.reading_progress, d.furthest_progress, d.note, d.feed_id, d.published_at, d.published_time, d.edited_fields,
    d.saved_at, d.updated_at, d.last_opened_at, d.deleted_at,
    ARRAY(SELECT name FROM doc_tags t WHERE t.doc_id = d.id ORDER BY name COLLATE \"C\") AS tags,
    (SELECT count(*) FROM highlights h WHERE h.doc_id = d.id) AS highlight_count,
    d.status, d.error, d.full_text, d.pdf_text,
    CASE WHEN d.category = 'pdf' THEN octet_length(d.content_html)::bigint END AS text_size,
    (SELECT s.created_at FROM shares s WHERE s.doc_id = d.id AND s.user_id = d.user_id) AS shared_at,
    (SELECT r.state FROM refetches r WHERE r.doc_id = d.id AND r.user_id = d.user_id) AS refetch,
    d.summary, d.kind, d.language, d.problem, ARRAY(SELECT name FROM doc_topics t WHERE t.doc_id = d.id AND t.user_id = d.user_id ORDER BY name COLLATE \"C\") AS topics,
    d.found_title, d.rev, d.content_rev, d.replaced_rev
    FROM documents d";

pub fn row_to_doc(r: &PgRow) -> sqlx::Result<Doc> {
    let published_at: Option<String> = r.try_get("published_at")?;
    let published_time: Option<DateTime<Utc>> = r.try_get("published_time")?;
    let saved_at: DateTime<Utc> = r.try_get("saved_at")?;
    Ok(Doc {
        id: r.try_get("id")?,
        url: r.try_get("url")?,
        read_from: r.try_get("read_from")?,
        title: r.try_get("title")?,
        author: r.try_get("author")?,
        site_name: r.try_get("site_name")?,
        excerpt: r.try_get("excerpt")?,
        image_url: r.try_get("image_url")?,
        word_count: r.try_get("word_count")?,
        category: r.try_get("category")?,
        location: r.try_get("location")?,
        seen: r.try_get("seen")?,
        reading_progress: r.try_get("reading_progress")?,
        furthest_progress: r.try_get("furthest_progress")?,
        note: r.try_get("note")?,
        feed_id: r.try_get("feed_id")?,
        // A feed item is saved at its publication date, and the API gives both in the same form.
        saved_at: published_at.clone().filter(|_| published_time == Some(saved_at)).unwrap_or_else(|| db::ts(saved_at)),
        published_at,
        edited_fields: r.try_get("edited_fields")?,
        updated_at: db::ts(r.try_get("updated_at")?),
        last_opened_at: time(r, "last_opened_at")?,
        deleted_at: time(r, "deleted_at")?,
        tags: r.try_get("tags")?,
        highlight_count: r.try_get("highlight_count")?,
        status: r.try_get("status")?,
        error: r.try_get("error")?,
        full_text: r.try_get("full_text")?,
        pdf_text: r.try_get("pdf_text")?,
        text_size: r.try_get("text_size")?,
        shared_at: time(r, "shared_at")?,
        refetch: r.try_get("refetch")?,
        summary: r.try_get("summary")?,
        kind: r.try_get("kind")?,
        language: r.try_get("language")?,
        problem: r.try_get("problem")?,
        topics: r.try_get("topics")?,
        found_title: r.try_get("found_title")?,
        content_html: None,
        images: None,
        rev: r.try_get("rev")?,
        content_rev: r.try_get("content_rev")?,
        replaced_rev: r.try_get("replaced_rev")?,
    })
}

pub async fn load_doc(conn: &mut PgConnection, user: &UserId, id: &str, with_content: bool) -> sqlx::Result<Doc> {
    let sql = format!("{SELECT_DOC} WHERE d.id = $1 AND d.user_id = $2");
    let row = sqlx::query(AssertSqlSafe(sql)).bind(id).bind(user).fetch_one(&mut *conn).await?;
    let mut doc = row_to_doc(&row)?;
    if with_content {
        let content = sqlx::query_scalar("SELECT content_html FROM documents WHERE id = $1 AND user_id = $2").bind(id).bind(user);
        doc.content_html = Some(content.fetch_one(&mut *conn).await?);
        let images = sqlx::query_as("SELECT i.url, i.hash, b.size FROM document_images i JOIN blobs b ON b.hash = i.hash WHERE i.doc_id = $1 AND i.user_id = $2 ORDER BY i.url")
            .bind(id)
            .bind(user);
        doc.images = Some(images.fetch_all(conn).await?);
    }
    Ok(doc)
}

/// The documents of this user with these ids, in the order of the ids. Those that are deleted or not found are left out.
pub async fn load_docs(conn: &mut PgConnection, user: &UserId, ids: &[String]) -> sqlx::Result<Vec<Doc>> {
    let sql = format!("{SELECT_DOC} WHERE d.id = ANY($1) AND d.user_id = $2 AND d.deleted_at IS NULL ORDER BY array_position($1, d.id)");
    let rows = sqlx::query(AssertSqlSafe(sql)).bind(ids).bind(user).fetch_all(conn).await?;
    rows.iter().map(row_to_doc).collect()
}

/// The status of a document of this user. The document stays locked until the transaction ends, so that
/// two requests for the same document run one after the other. A document of another user is not found.
pub async fn lock_doc(tx: &mut PgConnection, user: &UserId, id: &str) -> sqlx::Result<String> {
    sqlx::query_scalar("SELECT status FROM documents WHERE id = $1 AND user_id = $2 FOR NO KEY UPDATE")
        .bind(id)
        .bind(user)
        .fetch_one(tx)
        .await
}

/// Replaces the tags of a document. Lock the document first (`lock_doc`): that checks its user, and two changes do not mix.
pub(crate) async fn set_tags(tx: &mut PgConnection, doc_id: &str, tags: &[String]) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM doc_tags WHERE doc_id = $1").bind(doc_id).execute(&mut *tx).await?;
    let tags: Vec<String> = tags.iter().filter_map(|t| db::clean_tag(t)).collect();
    sqlx::query("INSERT INTO doc_tags (doc_id, name) SELECT $1, unnest($2::text[]) ON CONFLICT DO NOTHING")
        .bind(doc_id)
        .bind(tags)
        .execute(tx)
        .await?;
    Ok(())
}

/// Takes tags away from a document and adds others. Its other tags stay, also those that the client does not know of. Lock the
/// document first (`lock_doc`).
async fn change_tags(tx: &mut PgConnection, doc_id: &str, add: &[String], remove: &[String]) -> sqlx::Result<()> {
    let (add, remove) = (db::clean_tags(add), db::clean_tags(remove));
    if !remove.is_empty() {
        sqlx::query("DELETE FROM doc_tags WHERE doc_id = $1 AND name = ANY ($2)").bind(doc_id).bind(remove).execute(&mut *tx).await?;
    }
    if !add.is_empty() {
        sqlx::query("INSERT INTO doc_tags (doc_id, name) SELECT $1, unnest($2::text[]) ON CONFLICT DO NOTHING")
            .bind(doc_id)
            .bind(add)
            .execute(tx)
            .await?;
    }
    Ok(())
}

pub fn valid_location(loc: &str) -> bool {
    matches!(loc, "inbox" | "later" | "shortlist" | "archive" | "feed")
}

pub fn unknown_location() -> AppError {
    AppError::bad_request("unknown location")
}

pub(crate) async fn document_file(State(state): State<AppState>, user: Caller, Path(id): Path<String>) -> ApiResult<Response> {
    let mut opened = None;
    // Twice, because an old file can move to the store in between.
    for _ in 0..2 {
        let path = blobs::document_file(&state, &user.id, &id).await?.ok_or_else(AppError::not_found)?;
        opened = blobs::open(&path).await.ok();
        if opened.is_some() {
            break;
        }
    }
    let (file, size) = opened.ok_or_else(AppError::not_found)?;
    // A PDF can have hundreds of MB, so it goes out in pieces. An error on the way breaks the connection: the client sees that less
    // came than the length says.
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "application/pdf")
        .header(header::CONTENT_LENGTH, size)
        .body(blobs::stream(file, size))
        .unwrap())
}

/// The stored copy of an image of an article. The hash alone gives nothing: the document of this user must have the image.
pub(crate) async fn document_image(
    State(state): State<AppState>,
    user: Caller,
    Path((id, hash)): Path<(String, String)>,
) -> ApiResult<Response> {
    let (hash, media_type): (String, String) = sqlx::query_as(
        "SELECT b.hash, b.media_type FROM document_images i JOIN documents d ON d.id = i.doc_id AND d.user_id = i.user_id JOIN blobs b ON b.hash = i.hash
         WHERE i.doc_id = $1 AND i.hash = $2 AND i.user_id = $3 LIMIT 1",
    )
    .bind(&id)
    .bind(&hash)
    .bind(&user.id)
    .fetch_one(&state.db)
    .await?;
    let bytes = tokio::fs::read(blobs::path(&state.data_dir, &hash)).await.map_err(|_| AppError::not_found())?;
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, media_type)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        // An SVG can have scripts. They must not run when someone opens the image by itself.
        .header(header::CONTENT_SECURITY_POLICY, "default-src 'none'; style-src 'unsafe-inline'; sandbox")
        // The content of a hash never changes.
        .header(header::CACHE_CONTROL, "private, max-age=31536000, immutable")
        .body(Body::from(bytes))
        .unwrap())
}

/// Opens a document, which marks it as seen. If a long change of the library is going on, such as a bulk action, the answer does
/// not wait for it: it shows the document as opened, and the mark is stored when it is the turn of this user.
///
/// For an API token it only reads: nobody opened the document.
pub(crate) async fn get_document(State(state): State<AppState>, user: Caller, Path(id): Path<String>) -> ApiResult<Json<Doc>> {
    if user.api_token.is_some() {
        return Ok(Json(load_doc(&mut *state.db.acquire().await?, &user.id, &id, true).await?));
    }
    let now = db::now();
    match db::change_within(&state, &user.id, Duration::ZERO).await {
        Ok(Some(mut tx)) => {
            mark_opened(&mut tx, &user.id, &id, now).await?;
            let doc = load_doc(&mut tx, &user.id, &id, true).await?;
            tx.commit().await?;
            return Ok(Json(doc));
        }
        Ok(None) => {}
        // Another server on the same database has the library.
        Err(e) if db::waited_too_long(&e) => {}
        Err(e) => return Err(e.into()),
    }
    let mut doc = load_doc(&mut *state.db.acquire().await?, &user.id, &id, true).await?;
    (doc.seen, doc.last_opened_at) = (true, Some(db::ts(now)));
    if state.opened.add(&user.id, id, now) {
        tokio::spawn(async move {
            let turn = db::change(&state, &user.id).await;
            // Also when there was no turn, or the next mark of the user would wait for a task that is gone.
            let marks = state.opened.take(&user.id);
            let store = async {
                let mut tx = turn?;
                db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
                for (id, at) in &marks {
                    mark_opened(&mut tx, &user.id, id, *at).await?;
                }
                tx.commit().await
            };
            if let Err(e) = store.await {
                tracing::warn!("could not mark {} documents as opened: {e}", marks.len());
            }
        });
    }
    Ok(Json(doc))
}

async fn mark_opened(conn: &mut PgConnection, user: &UserId, id: &str, now: DateTime<Utc>) -> sqlx::Result<()> {
    sqlx::query("UPDATE documents SET last_opened_at = greatest(last_opened_at, $1), seen = TRUE WHERE id = $2 AND user_id = $3")
        .bind(now)
        .bind(id)
        .bind(user)
        .execute(conn)
        .await?;
    Ok(())
}

#[derive(Deserialize, Default)]
pub(crate) struct UpdateBody {
    location: Option<String>,
    reading_progress: Option<f64>,
    /// How far the user read. The server keeps the highest value that it hears of, so this only moves the furthest place forward.
    /// Without it, `reading_progress` counts as read. With it, also with a low one, `reading_progress` is only the place of now.
    furthest_progress: Option<f64>,
    /// Makes the place of now the furthest one, also when that is less than before. `reading_progress` of the same request goes first.
    #[serde(default)]
    furthest_here: bool,
    // The metadata. An empty text removes the value, except the title. A missing one leaves it as it is.
    title: Option<String>,
    author: Option<String>,
    site_name: Option<String>,
    excerpt: Option<String>,
    image_url: Option<String>,
    /// `2026-01-31`, or a time in RFC 3339.
    published_at: Option<String>,
    /// The metadata in this request that goes back to what Margin found, for the undo of an edit. These fields do not count
    /// as edited any more. What a page or a feed gave can be long (up to `FOUND_MAX`), and its date can be any text.
    #[serde(default)]
    as_found: Vec<String>,
    note: Option<String>,
    seen: Option<bool>,
    /// All tags that the document has from now on.
    tags: Option<Vec<String>>,
    /// Only what changes, after `tags`. A client that was offline does not know the tags of now.
    #[serde(default)]
    add_tags: Vec<String>,
    #[serde(default)]
    remove_tags: Vec<String>,
    /// Moves the document to the top of its list.
    bump: Option<bool>,
    /// The client shows the text of the feed. If the full page has replaced that text, `reading_progress` and
    /// `furthest_progress` are about a different text, and are left out.
    #[serde(default)]
    feed_text: bool,
    /// The `content_rev` of the text that the client shows. If a new version has replaced that text, the two places are left out too.
    content_rev: Option<i64>,
}

/// A change of one metadata column. `value` is clean.
struct Edit {
    column: &'static str,
    value: Option<String>,
    /// False for a value that Margin found itself.
    by_user: bool,
}

/// The most characters of a value in `as_found`. The address of the cover image keeps its own limit.
const FOUND_MAX: usize = 20_000;

/// The metadata in a request, or what is wrong with it.
fn metadata_edits(body: &mut UpdateBody) -> ApiResult<Vec<Edit>> {
    // The column, the value, and the name and the limit for the user.
    let fields = [
        ("title", body.title.take(), "The title", 500),
        ("author", body.author.take(), "The author", 200),
        ("site_name", body.site_name.take(), "The source", 200),
        ("excerpt", body.excerpt.take(), "The summary from the page", 2000),
        ("image_url", body.image_url.take(), "The address of the cover image", 2000),
        ("published_at", body.published_at.take(), "The date", 100),
    ];
    let mut edits = vec![];
    for (column, value, name, max) in fields {
        let Some(value) = value else { continue };
        let value = db::clean_or_none(value);
        let by_user = !body.as_found.iter().any(|f| f == column);
        match value.as_deref() {
            None if column == "title" => return Err(AppError::bad_request("The title cannot be empty.")),
            Some(v) => {
                let max = if by_user || column == "image_url" { max } else { FOUND_MAX };
                if v.chars().count() > max {
                    let max = if max < 1000 { max.to_string() } else { format!("{},{:03}", max / 1000, max % 1000) };
                    return Err(AppError::bad_request(format!("{name} is too long. It can have {max} characters.")));
                }
                if column == "image_url" && !is_web_address(v) {
                    return Err(AppError::bad_request("The address of the cover image must start with http:// or https://."));
                }
                if column == "published_at" && by_user && !is_date(v) {
                    return Err(AppError::bad_request("This is not a date. Write it as 2026-01-31."));
                }
            }
            _ => {}
        }
        edits.push(Edit { column, value, by_user });
    }
    Ok(edits)
}

/// A title as it is stored, or what is wrong with it. The rules are those of an edit by the user.
pub fn checked_title(title: &str) -> ApiResult<String> {
    let edits = metadata_edits(&mut UpdateBody { title: Some(title.into()), ..Default::default() })?;
    Ok(edits.into_iter().find_map(|e| e.value).unwrap_or_default())
}

/// What is wrong with the metadata in the body of a request.
#[cfg(test)]
pub fn metadata_problem(body: Value) -> Option<String> {
    metadata_edits(&mut serde_json::from_value(body).unwrap()).err().map(|e| e.1)
}

fn is_web_address(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://")) && url::Url::parse(s).is_ok()
}

/// A day (`2026-01-31`) or a time in RFC 3339.
fn is_date(s: &str) -> bool {
    (s.len() == 10 && NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()) || DateTime::parse_from_rfc3339(s).is_ok()
}

/// Stores changed metadata, and remembers what the user edited: jobs leave that alone. Lock the document first.
async fn store_edits(tx: &mut PgConnection, user: &UserId, id: &str, edits: &[Edit]) -> sqlx::Result<()> {
    for e in edits {
        let sql = format!(
            "UPDATE documents SET {} = $1, edited_fields = array_remove(edited_fields, $2) || CASE WHEN $3 THEN ARRAY[$2] ELSE '{{}}' END
             WHERE id = $4 AND user_id = $5",
            e.column
        );
        sqlx::query(AssertSqlSafe(sql)).bind(&e.value).bind(e.column).bind(e.by_user).bind(id).bind(user).execute(&mut *tx).await?;
        if e.column == "title" {
            // The title belongs to the user from now on, or it is the one that Margin found. Only a title that a token gave and that comes
            // back, such as with the undo of an edit, belongs to the token again.
            let found = match &e.value {
                Some(title) if e.by_user => organize::found_before(tx, user, id, title).await?,
                _ => None,
            };
            sqlx::query("UPDATE documents SET found_title = $1 WHERE id = $2 AND user_id = $3")
                .bind(found)
                .bind(id)
                .bind(user)
                .execute(&mut *tx)
                .await?;
        }
        if e.column == "published_at" {
            let time = e.value.as_deref().and_then(import::parse_date);
            sqlx::query("UPDATE documents SET published_time = $1 WHERE id = $2 AND user_id = $3")
                .bind(time)
                .bind(id)
                .bind(user)
                .execute(&mut *tx)
                .await?;
        }
    }
    if edits.iter().any(|e| matches!(e.column, "title" | "author")) {
        db::reindex_doc(tx, id).await?;
    }
    Ok(())
}

pub(crate) async fn update_document(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Json(mut body): Json<UpdateBody>,
) -> ApiResult<Json<Doc>> {
    if body.location.as_deref().is_some_and(|l| !valid_location(l)) {
        return Err(unknown_location());
    }
    let edits = metadata_edits(&mut body)?;
    // An empty note removes it. A missing one leaves it as it is.
    let note = body.note.map(db::clean_or_none);
    let now = db::now();
    let mut tx = db::change(&state, &user.id).await?;
    lock_doc(&mut tx, &user.id, &id).await?;
    let other_text = refetch::is_replaced(&mut tx, &user.id, &id, body.content_rev).await?;
    let before: String = sqlx::query_scalar("SELECT location FROM documents WHERE id = $1 AND user_id = $2")
        .bind(&id)
        .bind(&user.id)
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE documents SET
            location = coalesce($2, location),
            seen = coalesce($3, seen OR $2 IS NOT NULL),
            reading_progress = CASE WHEN $13 OR ($10 AND full_text = 'done') THEN reading_progress ELSE coalesce($4, reading_progress) END,
            furthest_progress = CASE WHEN $13 OR ($10 AND full_text = 'done') THEN furthest_progress
                WHEN $12 THEN coalesce($4, reading_progress)
                ELSE greatest(furthest_progress, coalesce($11, $4)) END,
            note = CASE WHEN $5 THEN $6 ELSE note END,
            saved_at = CASE WHEN $7 THEN $8 ELSE saved_at END,
            updated_at = $8
         WHERE id = $1 AND user_id = $9",
    )
    .bind(&id)
    .bind(&body.location)
    .bind(body.seen)
    .bind(body.reading_progress.map(|p| p.clamp(0.0, 1.0)))
    .bind(note.is_some())
    .bind(note.flatten())
    .bind(body.bump == Some(true))
    .bind(now)
    .bind(&user.id)
    .bind(body.feed_text)
    .bind(body.furthest_progress.map(|p| p.clamp(0.0, 1.0)))
    .bind(body.furthest_here)
    .bind(other_text)
    .execute(&mut *tx)
    .await?;
    store_edits(&mut tx, &user.id, &id, &edits).await?;
    if let Some(tags) = &body.tags {
        set_tags(&mut tx, &id, tags).await?;
    }
    change_tags(&mut tx, &id, &body.add_tags, &body.remove_tags).await?;
    // A feed item gets its full page and copies of its images when it moves to the library.
    let kept = before == "feed" && body.location.as_deref().is_some_and(|l| l != "feed");
    if kept {
        full_text::enter_library(&mut tx, &user.id, std::slice::from_ref(&id), false, now).await?;
    }
    let doc = load_doc(&mut tx, &user.id, &id, false).await?;
    tx.commit().await?;
    if kept {
        state.jobs.notify_one();
    }
    Ok(Json(doc))
}

#[derive(Deserialize)]
pub(crate) struct BulkMoveBody {
    from: String,
    to: String,
}

/// Moves each document in one location to a different location.
pub(crate) async fn bulk_move(State(state): State<AppState>, user: User, Json(body): Json<BulkMoveBody>) -> ApiResult<Json<Value>> {
    if !valid_location(&body.from) || !valid_location(&body.to) {
        return Err(unknown_location());
    }
    let mut tx = db::change(&state, &user.id).await?;
    db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
    let now = db::now();
    let moved: Vec<String> = sqlx::query_scalar(
        "UPDATE documents SET location = $1, updated_at = $2 WHERE location = $3 AND user_id = $4 AND deleted_at IS NULL RETURNING id",
    )
    .bind(&body.to)
    .bind(now)
    .bind(&body.from)
    .bind(&user.id)
    .fetch_all(&mut *tx)
    .await?;
    // The same as for one feed item. These can be many, so they do not go before an import.
    if body.from == "feed" && body.to != "feed" {
        full_text::enter_library(&mut tx, &user.id, &moved, true, now).await?;
    }
    tx.commit().await?;
    state.jobs.notify_one();
    Ok(Json(json!({ "moved": moved.len() })))
}

/// How many articles in the library have images without copies, and how many articles wait for their copies already.
pub(crate) async fn count_missing_images(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let (documents, running) = jobs::count_missing_images(&mut *state.db.acquire().await?, &user.id).await?;
    Ok(Json(json!({ "documents": documents, "running": running })))
}

/// Copies the images of the articles that were saved before the server did that. Each user starts this for their own
/// library, because it asks many sites for files.
pub(crate) async fn copy_missing_images(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    // This changes no document, but it waits for those who do.
    let mut tx = db::change(&state, &user.id).await?;
    db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
    let queued = jobs::enqueue_missing_images(&mut tx, &user.id, Utc::now()).await?;
    tx.commit().await?;
    state.jobs.notify_one();
    Ok(Json(json!({ "queued": queued })))
}

#[derive(Deserialize)]
pub(crate) struct DeleteParams {
    permanent: Option<bool>,
}

pub(crate) async fn delete_document(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Query(p): Query<DeleteParams>,
) -> ApiResult<Json<Value>> {
    let mut tx = db::change(&state, &user.id).await?;
    if p.permanent == Some(true) {
        let file: Option<String> = sqlx::query_scalar("DELETE FROM documents WHERE id = $1 AND user_id = $2 RETURNING file_path")
            .bind(&id)
            .bind(&user.id)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        remove_files(&state, [file]).await;
    } else {
        let done =
            sqlx::query("UPDATE documents SET deleted_at = $1 WHERE id = $2 AND user_id = $3").bind(db::now()).bind(&id).bind(&user.id);
        found(done.execute(&mut *tx).await?)?;
        // The client says that the link does not work in the Trash.
        let shared = shares::among(&mut tx, &user.id, std::slice::from_ref(&id)).await? > 0;
        tx.commit().await?;
        return Ok(Json(json!({ "ok": true, "shared": shared })));
    }
    Ok(Json(json!({ "ok": true })))
}

pub(crate) async fn restore_document(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Doc>> {
    let mut tx = db::change(&state, &user.id).await?;
    lock_doc(&mut tx, &user.id, &id).await?;
    restore(&mut tx, &user.id, std::slice::from_ref(&id), false).await?;
    let doc = load_doc(&mut tx, &user.id, &id, false).await?;
    tx.commit().await?;
    state.jobs.notify_one();
    Ok(Json(doc))
}

/// Takes documents out of the Trash. The worker skips documents there, so those whose jobs came by in the meantime get new
/// ones. Lock the documents first, and wake the worker after the commit. `many` is for a restore of many documents, which
/// must not go before what a user does by hand.
pub async fn restore(tx: &mut PgConnection, user: &UserId, ids: &[String], many: bool) -> sqlx::Result<()> {
    sqlx::query("UPDATE documents SET deleted_at = NULL WHERE id = ANY ($1) AND user_id = $2")
        .bind(ids)
        .bind(user)
        .execute(&mut *tx)
        .await?;
    let (reading, images) =
        if many { (jobs::PRIORITY_LOW, jobs::PRIORITY_IMAGES_LOW) } else { (jobs::PRIORITY_NORMAL, jobs::PRIORITY_IMAGES) };
    let waiting: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM documents d WHERE id = ANY ($1) AND user_id = $2 AND status = 'processing'
            AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.doc_id = d.id AND j.status IN ('queued', 'running'))",
    )
    .bind(ids)
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    read_again(&mut *tx, user, &waiting, reading).await?;
    full_text::ask_after_restore(&mut *tx, user, ids, many, Utc::now()).await?;
    jobs::enqueue_images_again(tx, user, ids, images, Utc::now()).await
}

/// Adds the job that reads a document again. Wake the worker after the commit.
pub(crate) async fn enqueue_for(tx: &mut PgConnection, user: &UserId, id: &str) -> sqlx::Result<()> {
    read_again(tx, user, &[id.to_string()], jobs::PRIORITY_NORMAL).await
}

/// Adds the job that reads each of these documents again: the PDFs, then the articles, and the oldest first in each group.
async fn read_again(tx: &mut PgConnection, user: &UserId, ids: &[String], priority: i64) -> sqlx::Result<()> {
    let docs: Vec<(String, String, String, Option<String>, bool)> = sqlx::query_as(
        "SELECT id, category, title, url, import_id IS NOT NULL FROM documents WHERE id = ANY ($1) AND user_id = $2 ORDER BY saved_at, id",
    )
    .bind(ids)
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    let (pdfs, articles): (Vec<_>, Vec<_>) = docs.into_iter().partition(|(_, category, ..)| category == "pdf");
    let (ids, payloads): (Vec<String>, Vec<Option<Value>>) = pdfs
        .into_iter()
        .map(|(id, _, title, url, imported)| {
            let payload = if imported { jobs::imported_pdf_payload(&title, url.as_deref()) } else { jobs::title_payload(&title) };
            (id, Some(payload))
        })
        .unzip();
    jobs::enqueue_many(&mut *tx, user, jobs::JobKind::ExtractPdf, &ids, &payloads, priority, Utc::now()).await?;
    // The title from an import file is still provisional: the title of the page replaces it.
    let (ids, payloads): (Vec<String>, Vec<Option<Value>>) =
        articles.into_iter().map(|(id, _, title, _, imported)| (id, imported.then(|| jobs::title_payload(&title)))).unzip();
    jobs::enqueue_many(&mut *tx, user, jobs::JobKind::FetchArticle, &ids, &payloads, priority, Utc::now()).await
}

/// Runs the processing of a failed document again.
pub(crate) async fn retry_document(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Doc>> {
    let mut tx = db::change(&state, &user.id).await?;
    let status = lock_doc(&mut tx, &user.id, &id).await?;
    if status != "failed" {
        return Err(AppError::bad_request(if status == "processing" {
            "Margin is still reading this document"
        } else {
            "only a document that failed can be tried again"
        }));
    }
    sqlx::query("UPDATE documents SET status = 'processing', error = NULL, updated_at = $1 WHERE id = $2 AND user_id = $3")
        .bind(db::now())
        .bind(&id)
        .bind(&user.id)
        .execute(&mut *tx)
        .await?;
    enqueue_for(&mut tx, &user.id, &id).await?;
    let doc = load_doc(&mut tx, &user.id, &id, false).await?;
    tx.commit().await?;
    state.jobs.notify_one();
    Ok(Json(doc))
}

#[derive(Deserialize)]
pub(crate) struct FullTextParams {
    /// Asks again after a failure.
    retry: Option<bool>,
}

/// Asks for the full page of a feed item, if nobody did yet, and says how far that is. The reader calls this when it opens
/// an item, and again until the state is final. A document that cannot have a full page has the state null.
pub(crate) async fn ask_full_text(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Query(p): Query<FullTextParams>,
) -> ApiResult<Json<Value>> {
    let retry = p.retry == Some(true);
    // Only the first question for an item, and a new attempt, change something. The others do not wait for a turn.
    let known: (String, Option<String>) = sqlx::query_as("SELECT category, full_text FROM documents WHERE id = $1 AND user_id = $2")
        .bind(&id)
        .bind(&user.id)
        .fetch_one(&state.db)
        .await?;
    if known.0 != "rss" || known.1.as_deref().is_some_and(|s| !(retry && s == "failed")) {
        return Ok(Json(json!({ "full_text": known.1 })));
    }
    let mut tx = db::change(&state, &user.id).await?;
    lock_doc(&mut tx, &user.id, &id).await?;
    let ids = std::slice::from_ref(&id);
    let mut asked = full_text::ask(&mut tx, &user.id, ids, None, jobs::PRIORITY_NORMAL, Utc::now()).await?;
    if retry {
        asked += full_text::ask(&mut tx, &user.id, ids, Some("failed"), jobs::PRIORITY_NORMAL, Utc::now()).await?;
    }
    let now: Option<String> = sqlx::query_scalar("SELECT full_text FROM documents WHERE id = $1 AND user_id = $2")
        .bind(&id)
        .bind(&user.id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    if asked > 0 {
        state.jobs.notify_one();
    }
    Ok(Json(json!({ "full_text": now })))
}

/// The reader shows a PDF whose text view is not made yet, and somebody waits for it. The text comes with the sync, like all other
/// changes, so this does not mark the document as opened. `job` says if there is something to wait for (`jobs::TextJob`).
pub(crate) async fn hurry_pdf_text(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    // This changes only `jobs`, so it needs no turn.
    let mut tx = db::begin(&state.db).await?;
    lock_doc(&mut tx, &user.id, &id).await?;
    let now: Option<String> = sqlx::query_scalar("SELECT pdf_text FROM documents WHERE id = $1 AND user_id = $2")
        .bind(&id)
        .bind(&user.id)
        .fetch_one(&mut *tx)
        .await?;
    let job = jobs::hurry_pdf_text(&state, &mut tx, &user.id, &id, Utc::now()).await?;
    tx.commit().await?;
    if job == jobs::TextJob::Waits {
        state.jobs.notify_one();
    }
    Ok(Json(json!({ "pdf_text": now, "job": job })))
}

pub(crate) async fn empty_trash(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    // One statement: a document that is restored at the same time is either gone or safe, never half deleted.
    let mut tx = db::change(&state, &user.id).await?;
    db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
    let files: Vec<Option<String>> =
        sqlx::query_scalar("DELETE FROM documents WHERE user_id = $1 AND deleted_at IS NOT NULL RETURNING file_path")
            .bind(&user.id)
            .fetch_all(&mut *tx)
            .await?;
    tx.commit().await?;
    let n = files.len();
    remove_files(&state, files).await;
    Ok(Json(json!({ "deleted": n })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdb::{futures_all, Api};
    use axum::http::StatusCode;

    #[tokio::test(flavor = "multi_thread")]
    async fn changes_to_one_document_at_once_do_not_mix() {
        let api = Api::new().await;
        api.doc("a", "A", "").await;
        futures_all((0..12).map(|i| {
            let body = if i % 3 == 0 { json!({ "note": format!("n{i}") }) } else { json!({ "tags": [format!("t{i}"), format!("u{i}")] }) };
            api.ok("PATCH", "/api/documents/a", body)
        }))
        .await;
        let doc = api.ok("GET", "/api/documents/a", json!(null)).await;
        // The tags are those of one request, not a mix of several, and the note is still there.
        let tags = doc["tags"].as_array().unwrap();
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].as_str().unwrap()[1..], tags[1].as_str().unwrap()[1..]);
        assert!(doc["note"].is_string());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_document_that_is_retried_twice_at_once_gets_one_job() {
        let api = Api::new().await;
        api.doc("a", "A", "").await;
        api.db.run("UPDATE documents SET status = 'failed', error = 'x', url = 'https://x.example.com'").await;
        let answers = futures_all((0..4).map(|_| api.call("POST", "/api/documents/a/retry", json!(null)))).await;
        assert_eq!(answers.iter().filter(|(s, _)| *s == StatusCode::OK).count(), 1);
        assert_eq!(api.db.count("SELECT count(*) FROM jobs").await, 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn bulk_changes_at_once_do_not_block_each_other() {
        let api = Api::new().await;
        api.db.run("INSERT INTO documents (user_id, id, title, location, saved_at, updated_at)
            SELECT owner(), i::text, 'T', CASE WHEN i % 2 = 0 THEN 'later' ELSE 'shortlist' END, now(), now() FROM generate_series(1, 400) i").await;
        for _ in 0..5 {
            futures_all((0..18).map(|i| {
                let one = format!("/api/documents/{}", i + 1);
                let api = &api;
                async move {
                    match i % 6 {
                        4 => {
                            api.ok(
                                "POST",
                                "/api/documents/bulk",
                                json!({ "select": { "list": { "location": "later" } }, "action": { "add_tag": "b" } }),
                            )
                            .await
                        }
                        5 => {
                            api.ok(
                                "POST",
                                "/api/documents/bulk",
                                json!({ "select": { "list": { "location": "feed" } }, "action": { "move": "later" } }),
                            )
                            .await
                        }
                        0 => api.ok("POST", "/api/documents/bulk-move", json!({ "from": "later", "to": "shortlist" })).await,
                        1 => api.ok("POST", "/api/documents/bulk-move", json!({ "from": "shortlist", "to": "later" })).await,
                        2 => api.ok("PATCH", &one, json!({ "location": "feed", "tags": ["a"] })).await,
                        _ => api.ok("POST", "/api/feed/mark-seen", json!({})).await,
                    }
                }
            }))
            .await;
        }
    }

    #[tokio::test]
    async fn times_keep_their_form() {
        let api = Api::new().await;
        api.db
            .run(
                "INSERT INTO documents (user_id, id, title, published_at, published_time, saved_at, updated_at) VALUES
            (owner(), 'a', 'A', '2026-11-27T00:00:00+00:00', '2026-11-27T00:00:00Z', '2026-11-27T00:00:00Z', '2026-12-21T13:17:57.3Z')",
            )
            .await;
        let doc = &api.ok("GET", "/api/documents", json!(null)).await[0];
        assert_eq!(doc["saved_at"], "2026-11-27T00:00:00+00:00");
        assert_eq!(doc["published_at"], "2026-11-27T00:00:00+00:00");
        assert_eq!(doc["updated_at"], "2026-12-21T13:17:57.300Z");
        assert_eq!(doc["last_opened_at"], Value::Null);
        let doc = api.ok("PATCH", "/api/documents/a", json!({ "bump": true })).await;
        assert!(doc["saved_at"].as_str().unwrap().ends_with('Z'));
    }

    #[tokio::test]
    async fn trash() {
        let api = Api::new().await;
        for id in ["a", "b", "c"] {
            api.doc(id, id, "text").await;
        }
        let file = api.state.data_dir.join("files/a.pdf");
        std::fs::write(&file, "x").unwrap();
        api.db.run("UPDATE documents SET file_path = 'files/a.pdf' WHERE id = 'a'").await;
        api.ok("POST", "/api/documents/a/highlights", json!({ "text": "t\0", "start_offset": 0, "end_offset": 1 })).await;
        api.ok("DELETE", "/api/documents/a", json!(null)).await;
        api.ok("DELETE", "/api/documents/b", json!(null)).await;
        api.ok("POST", "/api/documents/b/restore", json!(null)).await;
        assert_eq!(api.ok("GET", "/api/counts", json!(null)).await["trash"], 1);
        assert_eq!(api.ok("POST", "/api/trash/empty", json!(null)).await["deleted"], 1);
        assert!(!file.exists());
        assert_eq!(api.search("text").await, "bc");
        assert_eq!(api.db.count("SELECT count(*) FROM highlights").await, 0);
        api.ok("DELETE", "/api/documents/c?permanent=true", json!(null)).await;
        assert_eq!(api.db.count("SELECT count(*) FROM document_search").await, 1);
        for (method, path) in [
            ("GET", "/api/documents/x"),
            ("PATCH", "/api/documents/x"),
            ("DELETE", "/api/documents/x?permanent=true"),
            ("POST", "/api/documents/x/restore"),
        ] {
            assert_eq!(api.call(method, path, json!({})).await.0, StatusCode::NOT_FOUND, "{method} {path}");
        }
        let highlight = json!({ "text": "t", "start_offset": 0, "end_offset": 1 });
        assert_eq!(api.call("POST", "/api/documents/x/highlights", highlight).await.0, StatusCode::NOT_FOUND);
    }
}
