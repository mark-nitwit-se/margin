//! What adds a document: a link, a page that a client sends as HTML, and the upload of a PDF. A background job reads it later.

use crate::address::with_scheme;
use crate::auth::{self, Caller, User, UserId};
use crate::documents::{enqueue_for, load_doc, set_tags, unknown_location, valid_location, Doc};
use crate::error::{ApiResult, AppError};
use crate::{address, blobs, db, jobs, parser, AppState};
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Request, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{AssertSqlSafe, PgConnection};

/// The largest request with a PDF.
pub(crate) const MAX_UPLOAD: usize = blobs::MAX_PDF as usize;

/// The largest page that a client can send as HTML.
pub const MAX_HTML: usize = 10 * 1024 * 1024;
/// The same with an API token. The address, the title and the tags count too, so that nothing large comes in beside the page.
pub const MAX_TOKEN_HTML: usize = 5 * 1024 * 1024;
/// The largest page inside JSON, where quotes and line breaks take more space.
pub(crate) const MAX_HTML_BODY: usize = 12 * 1024 * 1024;
/// The same with an API token. There is more room for its size, because a phone also escapes each `/`.
const MAX_TOKEN_HTML_BODY: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
pub(crate) struct SaveBody {
    url: String,
    location: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

pub(crate) async fn save_document(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<SaveBody>,
) -> ApiResult<Json<SaveAnswer>> {
    if let Some(token) = &caller.api_token {
        state.auth.attempt(&auth::TOKEN_SAVES, &token.id)?;
        // No feed made such a document, and the Feed is not a place to save to.
        if body.location.as_deref() == Some("feed") {
            return Err(unknown_location());
        }
    }
    let url = with_scheme(&body.url);
    url::Url::parse(&url).map_err(|_| AppError::bad_request("this is not a valid address"))?;
    let again = if caller.api_token.is_some() { Again::Leave } else { Again::Bump };
    let saved = save_page(&state, &caller.id, &url, body.location, &body.tags, None, again).await?;
    Ok(Json(if caller.api_token.is_some() { SaveAnswer::Token { saved: true } } else { SaveAnswer::Doc(saved.doc) }))
}

/// The answer to a save of a link or a page.
#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum SaveAnswer {
    /// For a link.
    Doc(Doc),
    /// For a page that the client sent.
    Page(Saved),
    /// For an API token, in both cases. It is the same for a new address and for one that is in the library already.
    Token { saved: bool },
}

#[derive(Deserialize)]
struct SaveHtmlBody {
    url: String,
    html: String,
    title: Option<String>,
    location: Option<String>,
    /// Only for a new document, as with a link.
    #[serde(default)]
    tags: Vec<String>,
}

/// A page as the client shows it.
struct SuppliedPage {
    html: String,
    title: Option<String>,
    /// An API token sent it, so the server asks no other site because of what is in it.
    from_token: bool,
}

#[derive(Serialize)]
pub(crate) struct Saved {
    #[serde(flatten)]
    doc: Doc,
    /// The address is in the library already, and the page in the request was not used. False for a document that had
    /// failed: it is read again from this page.
    already_saved: bool,
}

/// What a save does with a document that is in the library already.
#[derive(PartialEq)]
enum Again {
    /// It moves to the top of its list, and is read again if it failed.
    Bump,
    /// Nothing at all.
    Leave,
    /// If it failed, it is read from the page that the client sent, and stays in its place. Else nothing at all, and a PDF is never read
    /// from a page.
    Fill,
}

/// Saves a page from its HTML, for pages that the server cannot read by itself: behind a login, or made by a script.
///
/// With an API token it changes nothing that is there, except a document that failed: that one has no text, and a link that the server
/// could not read is what a user sends again from the phone.
pub(crate) async fn save_html(State(state): State<AppState>, caller: Caller, mut req: Request) -> ApiResult<Json<SaveAnswer>> {
    let with_token = caller.api_token.is_some();
    // Before the body is read, so that a request that is refused counts too, and one over the limit costs nothing.
    if let Some(token) = &caller.api_token {
        state.auth.attempt(&auth::TOKEN_SAVES, &token.id)?;
        state.auth.attempt(&auth::TOKEN_PAGES, &token.id)?;
        DefaultBodyLimit::max(MAX_TOKEN_HTML_BODY).apply(&mut req);
    }
    let most = if with_token { MAX_TOKEN_HTML } else { MAX_HTML };
    let too_large = || AppError::bad_request(format!("This page is too large. Margin accepts pages up to {} MB.", most / (1024 * 1024)));
    let Json(body): Json<SaveHtmlBody> = Json::from_request(req, &state).await.map_err(|e: JsonRejection| match e.status() {
        StatusCode::PAYLOAD_TOO_LARGE => too_large(),
        _ => AppError::bad_request("The request must be JSON with a url and html."),
    })?;
    // As in `save_document`.
    if with_token && body.location.as_deref() == Some("feed") {
        return Err(unknown_location());
    }
    let beside = body.url.len() + body.title.as_ref().map_or(0, String::len) + body.tags.iter().map(String::len).sum::<usize>();
    let size = body.html.len() + if with_token { beside } else { 0 };
    let url = db::clean(body.url).trim().to_string();
    if !url::Url::parse(&url).is_ok_and(|u| matches!(u.scheme(), "http" | "https")) {
        return Err(AppError::bad_request("This is not the address of a web page. It must start with http:// or https://."));
    }
    if size > most {
        return Err(too_large());
    }
    let html = db::clean(body.html);
    if html.trim().is_empty() {
        return Err(AppError::bad_request("This page is empty."));
    }
    let title = body.title.and_then(db::clean_or_none);
    let again = if with_token { Again::Fill } else { Again::Bump };
    let saved =
        save_page(&state, &caller.id, &url, body.location, &body.tags, Some(SuppliedPage { html, title, from_token: with_token }), again)
            .await?;
    Ok(Json(if with_token { SaveAnswer::Token { saved: true } } else { SaveAnswer::Page(saved) }))
}

/// Adds a page to the library of the user, and the job that reads it: from the web, or from the HTML that the client sent.
async fn save_page(
    state: &AppState,
    user: &UserId,
    url: &str,
    location: Option<String>,
    tags: &[String],
    page: Option<SuppliedPage>,
    again: Again,
) -> ApiResult<Saved> {
    let location = location.unwrap_or_else(|| "inbox".into());
    if !valid_location(&location) {
        return Err(unknown_location());
    }

    let mut tx = db::change(state, user).await?;
    // Two saves of the same address at the same time must not make two documents.
    db::lock(&mut tx, db::Lock::AddLinks, user).await?;

    let key = address::key(url);
    // An older library can have several documents for one page. The one with exactly this address comes first.
    let existing = format!(
        "SELECT id, status, category, url FROM documents d WHERE {} AND user_id = $2 AND deleted_at IS NULL AND location != 'feed'
         ORDER BY url = $1 DESC, saved_at DESC, id LIMIT 1 FOR NO KEY UPDATE",
        address::same("$3", "$1")
    );
    let existing: Option<(String, String, String, String)> =
        sqlx::query_as(AssertSqlSafe(existing)).bind(url).bind(user).bind(&key).fetch_optional(&mut *tx).await?;
    let now = db::now();
    // A PDF (from an import) is read from its file, never from the HTML around it.
    let already_saved = existing.as_ref().is_some_and(|(_, status, category, _)| status != "failed" || category == "pdf");
    let id = if let Some((id, status, _, stored_url)) = existing {
        if again == Again::Leave || (again == Again::Fill && already_saved) {
            return Ok(Saved { doc: load_doc(&mut tx, user, &id, false).await?, already_saved });
        }
        sqlx::query(
            "UPDATE documents SET saved_at = CASE WHEN $4 THEN $1 ELSE saved_at END, updated_at = $1 WHERE id = $2 AND user_id = $3",
        )
        .bind(now)
        .bind(&id)
        .bind(user)
        .bind(again == Again::Bump)
        .execute(&mut *tx)
        .await?;
        if status == "failed" {
            sqlx::query("UPDATE documents SET status = 'processing', error = NULL WHERE id = $1 AND user_id = $2")
                .bind(&id)
                .bind(user)
                .execute(&mut *tx)
                .await?;
            match page {
                Some(page) if !already_saved => enqueue_supplied(&mut tx, user, &id, &stored_url, page).await?,
                _ => enqueue_for(&mut tx, user, &id).await?,
            }
        }
        id
    } else {
        // A background job reads the page. The placeholder shows the address until then, or the title from the client.
        let id = uuid::Uuid::new_v4().to_string();
        let title = page.as_ref().and_then(|p| p.title.as_deref()).unwrap_or(url);
        sqlx::query(
            "INSERT INTO documents (id, url, title, site_name, category, location, seen, status, saved_at, updated_at, user_id, url_key)
             VALUES ($1, $2, $7, $3, 'article', $4, TRUE, 'processing', $5, $5, $6, $8)",
        )
        .bind(&id)
        .bind(url)
        .bind(parser::host_of(url))
        .bind(&location)
        .bind(now)
        .bind(user)
        .bind(title)
        .bind(&key)
        .execute(&mut *tx)
        .await?;
        set_tags(&mut tx, &id, tags).await?;
        db::index_doc(&mut tx, &id, title, None, "").await?;
        match &page {
            // The title in the payload is provisional: the title that Margin finds in the page replaces it.
            Some(page) => {
                jobs::enqueue_html(
                    &mut tx,
                    user,
                    &id,
                    &page.html,
                    &jobs::of_new_document(jobs::supplied_payload(Some(title), page.from_token), &location),
                    now,
                )
                .await?
            }
            None => {
                jobs::enqueue(&mut tx, user, jobs::FETCH_ARTICLE, &id, Some(&jobs::of_new_document(json!({}), &location)), now).await?;
            }
        }
        id
    };
    let doc = load_doc(&mut tx, user, &id, false).await?;
    tx.commit().await?;
    state.jobs.notify_one();
    Ok(Saved { doc, already_saved })
}

pub(crate) async fn upload_document(State(state): State<AppState>, user: User, mut multipart: Multipart) -> ApiResult<Json<Doc>> {
    while let Some(mut field) = multipart.next_field().await.map_err(|e| AppError::bad_request(e.to_string()))? {
        if field.name() != Some("file") {
            continue;
        }
        let filename = field.file_name().unwrap_or("document.pdf").to_string();
        let broken = |e: axum::extract::multipart::MultipartError| AppError::bad_request(e.to_string());
        // The first bytes say if this is a PDF. A piece can be shorter than that.
        let mut head = vec![];
        while head.len() < 4 {
            let Some(chunk) = field.chunk().await.map_err(broken)? else { break };
            head.extend_from_slice(&chunk);
        }
        if !head.starts_with(b"%PDF") {
            // A client that is still sending would not see the answer.
            while field.chunk().await.map_err(broken)?.is_some() {}
            return Err(AppError::bad_request("only PDF files are supported at this time"));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let not_stored = |e: blobs::WriteError| match e {
            blobs::WriteError::TooLarge => {
                AppError::bad_request(format!("This file is too large. Margin accepts PDFs up to {} MB.", MAX_UPLOAD / (1024 * 1024)))
            }
            blobs::WriteError::Disk(e) => AppError::disk("the file", e),
        };
        // The file goes to the disk as it arrives. If the client stops, it goes away with `file`.
        let mut file = blobs::Incoming::create(&state.data_dir, MAX_UPLOAD as u64).map_err(|e| not_stored(e.into()))?;
        file = file.write_async(head).await.map_err(not_stored)?;
        while let Some(chunk) = field.chunk().await.map_err(broken)? {
            file = file.write_async(chunk).await.map_err(not_stored)?;
        }
        let file = file.store(&state, blobs::PDF).await.map_err(|e| match e.downcast::<std::io::Error>() {
            Ok(e) => not_stored(e.into()),
            Err(e) => e.into(),
        })?;
        let title = blobs::title_of_file(&filename);
        // The text is read by a background job. The PDF can be read in the app before that. If this fails, no document
        // points to the file, and the sweep takes it.
        let mut tx = db::change(&state, &user.id).await?;
        let now = db::now();
        sqlx::query(
            "INSERT INTO documents (id, title, category, location, seen, file_hash, status, saved_at, updated_at, user_id, file_size)
             VALUES ($1, $2, 'pdf', 'inbox', TRUE, $3, 'processing', $4, $4, $5, $6)",
        )
        .bind(&id)
        .bind(&title)
        .bind(&file.hash)
        .bind(now)
        .bind(&user.id)
        .bind(file.size as i64)
        .execute(&mut *tx)
        .await?;
        db::index_doc(&mut tx, &id, &title, None, "").await?;
        jobs::enqueue(&mut tx, &user.id, jobs::EXTRACT_PDF, &id, Some(&jobs::pdf_payload(&title)), now).await?;
        let doc = load_doc(&mut tx, &user.id, &id, false).await?;
        tx.commit().await?;
        state.jobs.notify_one();
        return Ok(Json(doc));
    }
    Err(AppError::bad_request("the request has no file"))
}

/// Adds the job that reads a failed document again from the HTML that the client sent. Wake the worker after the commit.
async fn enqueue_supplied(tx: &mut PgConnection, user: &UserId, id: &str, url: &str, page: SuppliedPage) -> sqlx::Result<()> {
    let (current, imported, edited): (String, bool, bool) =
        sqlx::query_as("SELECT title, import_id IS NOT NULL, 'title' = ANY (edited_fields) FROM documents WHERE id = $1 AND user_id = $2")
            .bind(id)
            .bind(user)
            .fetch_one(&mut *tx)
            .await?;
    // The address is no title, so the one from the client replaces it at once. A title that the user gave stays.
    let title = page.title.filter(|t| !edited && (current == url || *t == current));
    if let Some(title) = title.as_ref().filter(|t| **t != current) {
        sqlx::query("UPDATE documents SET title = $1 WHERE id = $2 AND user_id = $3")
            .bind(title)
            .bind(id)
            .bind(user)
            .execute(&mut *tx)
            .await?;
        db::reindex_doc(tx, id).await?;
    }
    let provisional = title.or_else(|| imported.then_some(current));
    jobs::enqueue_html(tx, user, id, &page.html, &jobs::supplied_payload(provisional.as_deref(), page.from_token), Utc::now()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdb::{futures_all, Api};

    #[tokio::test(flavor = "multi_thread")]
    async fn the_same_link_saved_many_times_at_once_is_one_document() {
        let api = Api::new().await;
        let body = || json!({ "url": "https://x.example.com/a", "tags": ["One", " one ", "two"] });
        let calls = futures_all((0..8).map(|_| api.ok("POST", "/api/documents", body()))).await;
        assert!(calls.iter().all(|d| d["id"] == calls[0]["id"] && d["tags"] == json!(["one", "two"])));
        assert_eq!(api.db.count("SELECT count(*) FROM documents").await, 1);
        assert_eq!(api.db.count("SELECT count(*) FROM jobs").await, 1);
    }

    #[tokio::test]
    async fn a_link_longer_than_an_index_allows() {
        let api = Api::new().await;
        // Not a text that repeats, which PostgreSQL would compress.
        let long: String = (0..400).map(|_| uuid::Uuid::new_v4().simple().to_string()).collect();
        let url = format!("https://x.example.com/{long}");
        let a = api.ok("POST", "/api/documents", json!({ "url": url })).await;
        let b = api.ok("POST", "/api/documents", json!({ "url": url, "tags": [long] })).await;
        assert_eq!(a["id"], b["id"]);
        api.ok("PATCH", &format!("/api/documents/{}", a["id"].as_str().unwrap()), json!({ "tags": [long] })).await;
    }
}
