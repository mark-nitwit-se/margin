//! The routes and the handlers of the library.
//!
//! Each user sees only their own library. A handler gets the user as an argument (`user: User`), and each query has
//! `user_id = ...` in it, or starts from a row that was found that way. The id of something that belongs to another user
//! is the same as an id that does not exist: the answer is 404.

use crate::auth::{self, Caller, Scope, User, UserId};
use crate::error::{ApiResult, AppError};
use crate::filter::{push, Arg};
use crate::{
    accounts, address, blobs, bulk, content, db, digest, events, exports, feeds, filter, full_text, import, jobs, notebooks, organize,
    parser, review, shares, sync, AppState,
};
use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Path, Query, Request, State};
use axum::handler::Handler;
use axum::http::{header, Method, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::response::Response;
use axum::routing::{on, MethodFilter};
use axum::{Json, Router};
use chrono::{DateTime, NaiveDate, Utc};
use margin_notebook::template;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::postgres::{PgQueryResult, PgRow};
use sqlx::{AssertSqlSafe, PgConnection, Row};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

/// Who can use a route.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Access {
    /// Anyone, without a session. The handler must check a token or a password itself, or say nothing private.
    Public,
    /// A user who is signed in. An API token does not open these routes.
    User,
    /// A user who is signed in, or any API token of a user. The handler takes a `Caller`, and shows nothing of the library.
    UserOrAnyToken,
    /// A user who is signed in, or an API token of a user with this scope or one that covers it (`Scope::covers`). The handler takes a
    /// `Caller`. For a token, a route with `Scope::Add` must show nothing of the library and change nothing that is there. A route with
    /// `Scope::Read` can show the library, and must change nothing at all. One with `Scope::Organize` changes only what organize.rs allows.
    UserOrToken(Scope),
    Admin,
}

/// What the tests need to know about a route.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone)]
pub struct Route {
    pub access: Access,
    pub method: Method,
    /// Without the start of the address, which is one of `PREFIXES`.
    pub path: &'static str,
}

/// Where the API is. Every route is at both, with the same handler, gate and limits. The first one is the address that
/// `docs/API.md` describes. The other one is from before there were versions: phone Shortcuts and older clients call it.
pub const PREFIXES: [&str; 2] = ["/api/v1", "/api"];

/// Collects the routes. Each route says who can use it, and `add` puts the gate for that in front of the handler.
/// The list of the routes lets the tests check that they cover all of them.
struct Routes<'a> {
    state: &'a AppState,
    router: Router<AppState>,
    list: Vec<Route>,
}

impl Routes<'_> {
    fn add<H, T>(self, access: Access, method: Method, path: &'static str, handler: H) -> Self
    where
        H: Handler<T, AppState>,
        T: 'static,
    {
        // The default limit of the framework is 2 MB, which is enough for JSON.
        self.add_with_limit(access, method, path, handler, if access == Access::Public { 64 * 1024 } else { 2 * 1024 * 1024 })
    }

    fn add_with_limit<H, T>(mut self, access: Access, method: Method, path: &'static str, handler: H, max_body: usize) -> Self
    where
        H: Handler<T, AppState>,
        T: 'static,
    {
        let filter = MethodFilter::try_from(method.clone()).expect("a method that routes can have");
        let route = on(filter, handler).route_layer(DefaultBodyLimit::max(max_body));
        let route = match access {
            Access::Public => route,
            Access::User => route.route_layer(from_fn_with_state(self.state.clone(), auth::require_user)),
            Access::UserOrToken(scope) => {
                route.route_layer(from_fn_with_state((self.state.clone(), Some(scope)), auth::require_user_or_token))
            }
            Access::UserOrAnyToken => route.route_layer(from_fn_with_state((self.state.clone(), None), auth::require_user_or_token)),
            Access::Admin => route.route_layer(from_fn_with_state(self.state.clone(), auth::require_admin)),
        };
        for prefix in PREFIXES {
            self.router = self.router.route(&format!("{prefix}{path}"), route.clone());
        }
        self.list.push(Route { access, method, path });
        self
    }
}

/// The largest request with a PDF.
const MAX_UPLOAD: usize = blobs::MAX_PDF as usize;

/// The largest page that a client can send as HTML.
pub const MAX_HTML: usize = 10 * 1024 * 1024;
/// The same with an API token. The address, the title and the tags count too, so that nothing large comes in beside the page.
pub const MAX_TOKEN_HTML: usize = 5 * 1024 * 1024;
/// The largest page inside JSON, where quotes and line breaks take more space.
const MAX_HTML_BODY: usize = 12 * 1024 * 1024;
/// The same with an API token. There is more room for its size, because a phone also escapes each `/`.
const MAX_TOKEN_HTML_BODY: usize = 8 * 1024 * 1024;

/// The API, and the list of its routes. Add a route here only, with `add`: it is then at both `PREFIXES`.
pub fn routes(state: &AppState) -> (Router<AppState>, Vec<Route>) {
    use Access::{Admin, Public, User, UserOrAnyToken, UserOrToken};
    use Scope::{Add, Organize, Read};
    const GET: Method = Method::GET;
    const POST: Method = Method::POST;
    const PUT: Method = Method::PUT;
    const PATCH: Method = Method::PATCH;
    const DELETE: Method = Method::DELETE;
    // The two files and the small fields. `import_file` has the limit of each file, and says it in plain words.
    const MAX_IMPORT: usize = import::MAX_CONTENT as usize + import::MAX_FILE + 1024 * 1024;
    let all = Routes { state, router: Router::new(), list: vec![] }
        .add(Public, GET, "", about)
        .add(Public, GET, "/health", health)
        .add(Public, GET, "/status", accounts::status)
        .add(Public, POST, "/setup", accounts::setup)
        .add(Public, POST, "/auth/sign-in", accounts::sign_in)
        .add(Public, POST, "/auth/register", accounts::register)
        .add(Public, POST, "/auth/link", accounts::read_link)
        .add(Public, POST, "/auth/accept-invite", accounts::accept_invite)
        .add(Public, POST, "/auth/reset-password", accounts::reset_password)
        .add(User, POST, "/auth/sign-out", accounts::sign_out)
        .add(User, GET, "/me", accounts::me)
        .add(User, PATCH, "/me", accounts::update_me)
        .add(User, POST, "/me/password", accounts::change_password)
        .add(User, POST, "/me/delete", accounts::delete_me)
        .add(User, GET, "/me/sessions", accounts::list_sessions)
        .add(User, POST, "/me/sessions/end-others", accounts::end_other_sessions)
        .add(User, DELETE, "/me/sessions/{id}", accounts::end_session)
        .add(User, GET, "/account/tokens", accounts::list_tokens)
        .add(User, POST, "/account/tokens", accounts::create_token)
        .add(User, DELETE, "/account/tokens/{id}", accounts::revoke_token)
        .add(UserOrAnyToken, GET, "/token", accounts::read_token)
        .add(Admin, GET, "/admin/users", accounts::list_users)
        .add(Admin, PATCH, "/admin/users/{id}", accounts::update_user)
        .add(Admin, DELETE, "/admin/users/{id}", accounts::delete_user)
        .add(Admin, POST, "/admin/users/{id}/reset-link", accounts::create_reset_link)
        .add(Admin, GET, "/admin/invites", accounts::list_invites)
        .add(Admin, POST, "/admin/invites", accounts::create_invite)
        .add(Admin, DELETE, "/admin/invites/{id}", accounts::delete_invite)
        .add(Admin, GET, "/admin/settings", accounts::get_server_settings)
        .add(Admin, PATCH, "/admin/settings", accounts::update_server_settings)
        .add(User, GET, "/counts", counts)
        .add(User, GET, "/digest", digest::get_digest)
        .add(User, GET, "/review", review::get_review)
        .add(User, POST, "/review/{id}", review::mark)
        .add(UserOrToken(Read), GET, "/documents", list_documents)
        .add(UserOrToken(Add), POST, "/documents", save_document)
        .add_with_limit(UserOrToken(Add), POST, "/documents/html", save_html, MAX_HTML_BODY)
        .add_with_limit(User, POST, "/documents/upload", upload_document, MAX_UPLOAD)
        .add_with_limit(User, POST, "/documents/bulk", bulk::bulk, bulk::MAX_BODY)
        .add(User, POST, "/documents/bulk-move", bulk_move)
        .add(UserOrToken(Read), GET, "/documents/{id}", get_document)
        .add(User, PATCH, "/documents/{id}", update_document)
        .add(User, DELETE, "/documents/{id}", delete_document)
        .add(User, POST, "/documents/{id}/restore", restore_document)
        .add(User, POST, "/documents/{id}/retry", retry_document)
        .add(User, POST, "/documents/{id}/full-text", ask_full_text)
        .add(User, POST, "/documents/{id}/pdf-text", hurry_pdf_text)
        .add(UserOrToken(Organize), PUT, "/documents/{id}/organize", organize::write)
        .add(User, GET, "/documents/{id}/organize-log", organize::log)
        .add(User, POST, "/organize/undo", organize::undo)
        .add(User, DELETE, "/organize", organize::remove_all)
        .add(UserOrToken(Read), GET, "/topics", organize::list_topics)
        .add(UserOrToken(Organize), POST, "/topics", organize::add_topic)
        // A name can have a `/` in it. This takes it as it is and as `%2F`.
        .add(User, PATCH, "/topics/{*name}", organize::update_topic)
        .add(User, DELETE, "/topics/{*name}", organize::delete_topic)
        .add(User, GET, "/documents/{id}/share", shares::preview)
        .add(User, POST, "/documents/{id}/share", shares::create)
        .add(User, DELETE, "/documents/{id}/share", shares::delete)
        .add(UserOrToken(Read), GET, "/documents/{id}/file", document_file)
        .add(UserOrToken(Read), GET, "/documents/{id}/images/{hash}", document_image)
        .add(UserOrToken(Read), GET, "/documents/{id}/highlights", list_doc_highlights)
        .add(User, POST, "/documents/{id}/highlights", create_highlight)
        .add(UserOrToken(Read), GET, "/highlights", list_highlights)
        .add(UserOrToken(Read), GET, "/highlights/tags", list_highlight_tags)
        .add(User, PATCH, "/highlights/{id}", update_highlight)
        .add(User, DELETE, "/highlights/{id}", delete_highlight)
        .add(UserOrToken(Read), GET, "/notebooks", notebooks::list)
        .add(UserOrToken(Read), GET, "/tags", list_tags)
        .add(UserOrToken(Read), GET, "/views", list_views)
        .add(User, POST, "/views", create_view)
        .add(User, POST, "/views/order", order_views)
        .add(User, PATCH, "/views/{id}", update_view)
        .add(User, DELETE, "/views/{id}", delete_view)
        .add(UserOrToken(Read), GET, "/feeds", list_feeds)
        .add(User, POST, "/feeds", add_feed)
        .add(User, POST, "/feeds/refresh", refresh_feeds)
        .add(User, POST, "/feeds/rename-folder", rename_folder)
        .add(User, PATCH, "/feeds/{id}", update_feed)
        .add(User, DELETE, "/feeds/{id}", delete_feed)
        .add(User, POST, "/feed/mark-seen", mark_feed_seen)
        .add(User, GET, "/images/missing", count_missing_images)
        .add(User, POST, "/images/missing", copy_missing_images)
        .add(User, GET, "/sync", sync::sync)
        .add(User, GET, "/events", events::events)
        .add(User, POST, "/sync/content", sync::content)
        .add(User, GET, "/settings", get_settings)
        .add(User, PUT, "/settings", put_settings)
        .add(User, POST, "/trash/empty", empty_trash)
        .add_with_limit(User, POST, "/import", import_file, MAX_IMPORT)
        .add(User, GET, "/imports", list_imports)
        .add(User, POST, "/imports/{id}/retry-failed", retry_import_failed)
        .add(User, DELETE, "/imports/{id}/failed", delete_import_failed)
        .add(User, GET, "/exports", exports::counts)
        .add(User, POST, "/exports", exports::create)
        // The ticket in the address says whose export it is.
        .add(Public, GET, "/exports/download", exports::download);
    (all.router, all.list)
}

/// Says what this is, for a program that wants to know what it talks to. `api` is the number in the address.
async fn about() -> Json<Value> {
    Json(json!({ "name": "Margin", "api": 1, "version": env!("CARGO_PKG_VERSION") }))
}

/// Says that the server runs. The health check of the Docker image uses it.
async fn health() -> Json<Value> {
    Json(json!({ "name": "margin-server", "version": env!("CARGO_PKG_VERSION") }))
}

// ---------------------------------------------------------------- documents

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
    d.summary, d.kind, d.language, d.problem, ARRAY(SELECT name FROM doc_topics t WHERE t.doc_id = d.id AND t.user_id = d.user_id ORDER BY name COLLATE \"C\") AS topics,
    d.found_title, d.rev, d.content_rev
    FROM documents d";

pub fn time(r: &PgRow, col: &str) -> sqlx::Result<Option<String>> {
    Ok(r.try_get::<Option<DateTime<Utc>>, _>(col)?.map(db::ts))
}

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

/// The answer for a change that found nothing to change: there is no such thing, or it belongs to another user.
fn found(done: PgQueryResult) -> ApiResult<()> {
    if done.rows_affected() == 0 {
        Err(AppError::not_found())
    } else {
        Ok(())
    }
}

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

async fn list_documents(State(state): State<AppState>, user: Caller, Query(p): Query<ListParams>) -> ApiResult<Json<Vec<Doc>>> {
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

async fn counts(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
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

/// Replaces the tags of a document. Lock the document first (`lock_doc`): that checks its user, and two changes do not mix.
async fn set_tags(tx: &mut PgConnection, doc_id: &str, tags: &[String]) -> sqlx::Result<()> {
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

#[derive(Deserialize)]
struct SaveBody {
    url: String,
    location: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

pub fn valid_location(loc: &str) -> bool {
    matches!(loc, "inbox" | "later" | "shortlist" | "archive" | "feed")
}

/// The address that a user typed, which can be without its scheme.
fn with_scheme(typed: &str) -> String {
    let typed = typed.trim();
    let scheme = typed.split("://").next().unwrap_or_default().to_ascii_lowercase();
    if matches!(scheme.as_str(), "http" | "https") {
        typed.to_string()
    } else {
        format!("https://{typed}")
    }
}

async fn save_document(State(state): State<AppState>, caller: Caller, Json(body): Json<SaveBody>) -> ApiResult<Json<SaveAnswer>> {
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
enum SaveAnswer {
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
struct Saved {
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

pub fn unknown_location() -> AppError {
    AppError::bad_request("unknown location")
}

/// Saves a page from its HTML, for pages that the server cannot read by itself: behind a login, or made by a script.
///
/// With an API token it changes nothing that is there, except a document that failed: that one has no text, and a link that the server
/// could not read is what a user sends again from the phone.
async fn save_html(State(state): State<AppState>, caller: Caller, mut req: Request) -> ApiResult<Json<SaveAnswer>> {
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

/// The folder where older versions put the uploaded files of a user, in the data folder. The oldest files are in `files`
/// itself. New files go to the store, and the server moves these there. See blobs.rs.
pub fn user_folder(user: &UserId) -> String {
    format!("files/{}", user.as_str())
}

async fn upload_document(State(state): State<AppState>, user: User, mut multipart: Multipart) -> ApiResult<Json<Doc>> {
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

async fn document_file(State(state): State<AppState>, user: Caller, Path(id): Path<String>) -> ApiResult<Response> {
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
async fn document_image(State(state): State<AppState>, user: Caller, Path((id, hash)): Path<(String, String)>) -> ApiResult<Response> {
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
async fn get_document(State(state): State<AppState>, user: Caller, Path(id): Path<String>) -> ApiResult<Json<Doc>> {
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
struct UpdateBody {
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

async fn update_document(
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
    let before: String = sqlx::query_scalar("SELECT location FROM documents WHERE id = $1 AND user_id = $2")
        .bind(&id)
        .bind(&user.id)
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE documents SET
            location = coalesce($2, location),
            seen = coalesce($3, seen OR $2 IS NOT NULL),
            reading_progress = CASE WHEN $10 AND full_text = 'done' THEN reading_progress ELSE coalesce($4, reading_progress) END,
            furthest_progress = CASE WHEN $10 AND full_text = 'done' THEN furthest_progress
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
struct BulkMoveBody {
    from: String,
    to: String,
}

/// Moves each document in one location to a different location.
async fn bulk_move(State(state): State<AppState>, user: User, Json(body): Json<BulkMoveBody>) -> ApiResult<Json<Value>> {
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
async fn count_missing_images(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let (documents, running) = jobs::count_missing_images(&mut *state.db.acquire().await?, &user.id).await?;
    Ok(Json(json!({ "documents": documents, "running": running })))
}

/// Copies the images of the articles that were saved before the server did that. Each user starts this for their own
/// library, because it asks many sites for files.
async fn copy_missing_images(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    // This changes no document, but it waits for those who do.
    let mut tx = db::change(&state, &user.id).await?;
    db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
    let queued = jobs::enqueue_missing_images(&mut tx, &user.id, Utc::now()).await?;
    tx.commit().await?;
    state.jobs.notify_one();
    Ok(Json(json!({ "queued": queued })))
}

#[derive(Deserialize)]
struct DeleteParams {
    permanent: Option<bool>,
}

/// Deletes files of rows that are gone from the database: old uploads that are not in the store yet, and the ZIP files of
/// imports. A file in the store can belong to other documents too, and only the sweep deletes it.
pub async fn remove_files(state: &AppState, files: impl IntoIterator<Item = Option<String>>) {
    for rel in files.into_iter().flatten() {
        if let Err(e) = tokio::fs::remove_file(state.data_dir.join(&rel)).await {
            tracing::warn!("could not delete the file {rel}: {e}");
        }
    }
}

async fn delete_document(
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

async fn restore_document(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Doc>> {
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
async fn enqueue_for(tx: &mut PgConnection, user: &UserId, id: &str) -> sqlx::Result<()> {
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
    // By the kind of the job. There are two kinds at most.
    let mut jobs_of: BTreeMap<&str, (Vec<String>, Vec<Option<Value>>)> = BTreeMap::new();
    for (id, category, title, url, imported) in docs {
        let kind = jobs::kind_for(&category);
        let payload = if kind == jobs::EXTRACT_PDF && imported {
            Some(jobs::imported_pdf_payload(&title, url.as_deref()))
        } else if kind == jobs::EXTRACT_PDF {
            Some(jobs::pdf_payload(&title))
        } else if imported {
            // The title from the import file is still provisional: the title of the page replaces it.
            Some(jobs::article_payload(&title))
        } else {
            None
        };
        let (ids, payloads) = jobs_of.entry(kind).or_default();
        ids.push(id);
        payloads.push(payload);
    }
    for (kind, (ids, payloads)) in jobs_of {
        jobs::enqueue_many(&mut *tx, user, kind, &ids, &payloads, priority, Utc::now()).await?;
    }
    Ok(())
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

/// Runs the processing of a failed document again.
async fn retry_document(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Doc>> {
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
struct FullTextParams {
    /// Asks again after a failure.
    retry: Option<bool>,
}

/// Asks for the full page of a feed item, if nobody did yet, and says how far that is. The reader calls this when it opens
/// an item, and again until the state is final. A document that cannot have a full page has the state null.
async fn ask_full_text(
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
async fn hurry_pdf_text(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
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

async fn empty_trash(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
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

// ---------------------------------------------------------------- highlights

#[derive(Serialize)]
pub struct Highlight {
    id: String,
    doc_id: String,
    text: String,
    note: Option<String>,
    color: String,
    tags: Vec<String>,
    start_offset: i64,
    end_offset: i64,
    /// The page of a highlight in the pages of a PDF, from 1. The offsets are into the text of that page. Null for a highlight in the
    /// text of an article or of a PDF.
    page: Option<i64>,
    /// The page where a highlight in the text of a PDF begins, if the client said so. For the order and for people.
    text_page: Option<i64>,
    /// The address of a highlighted image, as it stands in the stored HTML. Then both offsets are the place of the image in the text,
    /// and `text` is its description. Null for a highlight of text.
    image: Option<String>,
    /// How often the daily review shows it: often | rarely | never. Null is normal.
    review: Option<String>,
    created_at: String,
    updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    doc_title: Option<String>,
    /// The stored copy of the image, or null if there is none. Only in the list of all highlights, and only for an image: the reader
    /// knows the copies of its document.
    #[serde(skip_serializing_if = "Option::is_none")]
    image_hash: Option<Option<String>>,
}

pub const SELECT_HL: &str = "SELECT h.id, h.doc_id, h.text, h.note, h.color, h.tags, h.start_offset, h.end_offset,
    h.created_at, h.updated_at, h.page, h.text_page, h.image, h.review, h.rev FROM highlights h";

/// A highlight with its document and the stored copy of its image, for `row_to_highlight_with_doc`.
pub const SELECT_HL_WITH_DOC: &str = "SELECT h.id, h.doc_id, h.text, h.note, h.color, h.tags, h.start_offset, h.end_offset,
    h.created_at, h.updated_at, h.page, h.text_page, h.image, h.review, d.title AS doc_title, d.author AS doc_author,
    (SELECT i.hash FROM document_images i WHERE i.doc_id = h.doc_id AND i.user_id = d.user_id AND md5(i.url) = md5(h.image) AND i.url = h.image) AS image_hash
    FROM highlights h JOIN documents d ON d.id = h.doc_id";

/// The order of the highlights of a document. The offsets of the pages of a PDF and of its text cannot be compared, so on each page
/// those of the page come first. The same order is in `lists.ts` and in `highlight.ts`.
pub const HL_ORDER: &str = "coalesce(h.page, h.text_page, 0), h.page IS NULL, h.start_offset, h.created_at, h.id";

pub fn row_to_highlight(r: &PgRow) -> sqlx::Result<Highlight> {
    Ok(Highlight {
        id: r.try_get("id")?,
        doc_id: r.try_get("doc_id")?,
        text: r.try_get("text")?,
        note: r.try_get("note")?,
        color: r.try_get("color")?,
        tags: r.try_get("tags")?,
        start_offset: r.try_get("start_offset")?,
        end_offset: r.try_get("end_offset")?,
        created_at: db::ts(r.try_get("created_at")?),
        updated_at: db::ts(r.try_get("updated_at")?),
        page: r.try_get("page")?,
        text_page: r.try_get("text_page")?,
        image: r.try_get("image")?,
        review: r.try_get("review")?,
        doc_title: None,
        image_hash: None,
    })
}

/// A row of `SELECT_HL_WITH_DOC`.
pub fn row_to_highlight_with_doc(r: &PgRow) -> sqlx::Result<Highlight> {
    let highlight = row_to_highlight(r)?;
    let image_hash = if highlight.image.is_some() { Some(r.try_get("image_hash")?) } else { None };
    Ok(Highlight { doc_title: r.try_get("doc_title")?, image_hash, ..highlight })
}

/// A highlight belongs to the user of its document.
async fn load_highlight(conn: &mut PgConnection, user: &UserId, id: &str) -> sqlx::Result<Highlight> {
    let sql = format!("{SELECT_HL} JOIN documents d ON d.id = h.doc_id WHERE h.id = $1 AND d.user_id = $2");
    row_to_highlight(&sqlx::query(AssertSqlSafe(sql)).bind(id).bind(user).fetch_one(conn).await?)
}

async fn list_doc_highlights(State(state): State<AppState>, user: Caller, Path(id): Path<String>) -> ApiResult<Json<Vec<Highlight>>> {
    let mut conn = state.db.acquire().await?;
    sqlx::query("SELECT 1 FROM documents WHERE id = $1 AND user_id = $2").bind(&id).bind(&user.id).fetch_one(&mut *conn).await?;
    let sql = format!(
        "{SELECT_HL} JOIN documents d ON d.id = h.doc_id WHERE h.doc_id = $1 AND d.user_id = $2
         ORDER BY {HL_ORDER}"
    );
    let rows = sqlx::query(AssertSqlSafe(sql)).bind(&id).bind(&user.id).fetch_all(&mut *conn).await?;
    Ok(Json(rows.iter().map(row_to_highlight).collect::<sqlx::Result<_>>()?))
}

#[derive(Deserialize)]
struct HighlightParams {
    /// Only highlights with this tag, exactly as it is stored.
    tag: Option<String>,
    /// `never`: only those that the daily review does not show any more, so that the user can find them again.
    review: Option<String>,
    /// Only highlights that are new or changed after this time.
    updated_after: Option<String>,
    /// At most 1,000, and 500 without a value. As in the list of documents, one more than needed says if there are more.
    limit: Option<i64>,
    offset: Option<i64>,
}

async fn list_highlights(State(state): State<AppState>, user: Caller, Query(p): Query<HighlightParams>) -> ApiResult<Json<Vec<Highlight>>> {
    let after = p.updated_after.as_deref().map(|t| time_param("updated_after", t)).transpose()?;
    let sql = format!(
        "{SELECT_HL_WITH_DOC} WHERE d.user_id = $1 AND d.deleted_at IS NULL AND ($2::text IS NULL OR $2 = ANY (h.tags))
           AND ($3::text IS NULL OR h.review = $3) AND ($4::timestamptz IS NULL OR h.updated_at > $4)
         ORDER BY h.created_at DESC, h.id LIMIT $5 OFFSET $6"
    );
    let rows = sqlx::query(AssertSqlSafe(sql))
        .bind(&user.id)
        .bind(p.tag.map(db::clean))
        .bind(p.review.map(db::clean))
        .bind(after)
        .bind(p.limit.unwrap_or(500).clamp(1, 1000))
        .bind(p.offset.unwrap_or(0).max(0))
        .fetch_all(&state.db)
        .await?;
    Ok(Json(rows.iter().map(row_to_highlight_with_doc).collect::<sqlx::Result<_>>()?))
}

/// The tags in use on highlights, each with the number of highlights. The Trash does not count, as in the list.
async fn list_highlight_tags(State(state): State<AppState>, user: Caller) -> ApiResult<Json<Vec<Value>>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT t.name, count(DISTINCT h.id) FROM highlights h JOIN documents d ON d.id = h.doc_id CROSS JOIN unnest(h.tags) AS t (name)
         WHERE d.user_id = $1 AND d.deleted_at IS NULL GROUP BY t.name ORDER BY t.name COLLATE \"C\"",
    )
    .bind(&user.id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows.into_iter().map(|(name, count)| json!({ "name": name, "count": count })).collect()))
}

#[derive(Deserialize)]
struct HighlightBody {
    /// A UUID that the client made, so that it can send the same highlight again when it got no answer.
    id: Option<String>,
    text: String,
    start_offset: i64,
    end_offset: i64,
    #[serde(default)]
    page: Option<i64>,
    #[serde(default)]
    text_page: Option<i64>,
    /// For a highlight of an image: its address in the stored HTML. The range is empty then.
    #[serde(default)]
    image: Option<String>,
    note: Option<String>,
    color: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    /// See `review_of`. A highlight that takes the place of another one keeps it, and one that waited on a device can have got it there.
    review: Option<String>,
    /// The client shows the text of the feed. If the full page has replaced that text, the offsets are wrong.
    #[serde(default)]
    feed_text: bool,
}

/// The longest address of an image that can be highlighted, in bytes.
const MAX_IMAGE_ADDRESS: usize = 4000;

/// The address of a highlighted image as it is stored. It must be the one of the stored HTML, so nothing is made shorter.
fn image_address(address: String) -> ApiResult<String> {
    let address = db::clean(address);
    let web = |scheme: &str| address.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme));
    if address.len() > MAX_IMAGE_ADDRESS || !(web("http://") || web("https://")) || address.contains(char::is_control) {
        return Err(AppError::bad_request("The address of this image is not valid, so it cannot be highlighted."));
    }
    Ok(address)
}

/// The frequency in the daily review as it is stored: nothing for `normal`.
fn review_of(review: &str) -> ApiResult<Option<&str>> {
    match review {
        "normal" => Ok(None),
        "often" | "rarely" | "never" => Ok(Some(review)),
        _ => Err(AppError::bad_request("review must be often, normal, rarely or never")),
    }
}

async fn create_highlight(
    State(state): State<AppState>,
    user: User,
    Path(doc_id): Path<String>,
    Json(body): Json<HighlightBody>,
) -> ApiResult<Json<Highlight>> {
    let image = body.image.clone().map(image_address).transpose()?;
    if image.is_none() {
        check_range(body.start_offset, body.end_offset, &body.text)?;
    }
    if image.is_some() && (body.end_offset != body.start_offset || body.start_offset < 0) {
        return Err(AppError::bad_request("a highlight of an image has no text"));
    }
    if image.is_some() && (body.page.is_some() || body.text_page.is_some()) {
        return Err(AppError::bad_request(NO_PDF_IMAGES));
    }
    if body.page.or(body.text_page).is_some_and(|p| p < 1) {
        return Err(AppError::bad_request("the page number must be 1 or more"));
    }
    if body.page.is_some() && body.text_page.is_some() {
        return Err(AppError::bad_request("a highlight is on a page or in the text, not both"));
    }
    let review = body.review.as_deref().map(review_of).transpose()?.flatten();
    // One answer for an id that is no UUID and for one that belongs to something else, so it says nothing about the other highlight.
    let not_valid = || AppError::bad_request("The id of the highlight is not valid.");
    let id = match &body.id {
        Some(id) => uuid::Uuid::parse_str(id).map_err(|_| not_valid())?,
        None => uuid::Uuid::new_v4(),
    }
    .to_string();
    let now = db::now();
    let mut tx = db::change(&state, &user.id).await?;
    lock_doc(&mut tx, &user.id, &doc_id).await?;
    if body.id.is_some() {
        match load_highlight(&mut tx, &user.id, &id).await {
            // It came before, and only the answer was lost. What changed since then stays.
            Ok(highlight) if highlight.doc_id == doc_id => return Ok(Json(highlight)),
            Ok(_) => return Err(not_valid()),
            Err(sqlx::Error::RowNotFound) => {}
            Err(e) => return Err(e.into()),
        }
    }
    if body.feed_text {
        let replaced: bool =
            sqlx::query_scalar("SELECT full_text IS NOT DISTINCT FROM 'done' FROM documents WHERE id = $1 AND user_id = $2")
                .bind(&doc_id)
                .bind(&user.id)
                .fetch_one(&mut *tx)
                .await?;
        if replaced {
            return Err(AppError::conflict("The full article has replaced this text. Select the text again."));
        }
    }
    if body.page.is_none() {
        let range = TextRange {
            start: body.start_offset,
            end: body.end_offset,
            text: &body.text,
            text_page: body.text_page,
            image: image.is_some(),
        };
        check_text_offsets(&mut tx, &user.id, &doc_id, range).await?;
    }
    let made = sqlx::query(
        "INSERT INTO highlights (id, doc_id, text, note, color, tags, start_offset, end_offset, page, text_page, image, review, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $13) ON CONFLICT (id) DO NOTHING",
    )
    .bind(&id)
    .bind(&doc_id)
    .bind(db::clean(body.text))
    .bind(body.note.and_then(db::clean_or_none))
    .bind(body.color.unwrap_or_else(|| "yellow".into()))
    .bind(db::clean_tags(&body.tags))
    .bind(body.start_offset)
    .bind(body.end_offset)
    .bind(body.page)
    .bind(body.text_page)
    .bind(image)
    .bind(review)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    // Another user has it. The transaction ends here, so nothing changed.
    if made.rows_affected() == 0 {
        return Err(not_valid());
    }
    sqlx::query("UPDATE documents SET updated_at = $1 WHERE id = $2 AND user_id = $3")
        .bind(now)
        .bind(&doc_id)
        .bind(&user.id)
        .execute(&mut *tx)
        .await?;
    let highlight = load_highlight(&mut tx, &user.id, &id).await?;
    tx.commit().await?;
    Ok(Json(highlight))
}

const NO_PDF_IMAGES: &str = "An image in a PDF cannot be highlighted.";

/// What every highlight of text needs, before anything is looked up.
fn check_range(start: i64, end: i64, text: &str) -> ApiResult<()> {
    if start < 0 {
        return Err(AppError::bad_request("start_offset must be 0 or more"));
    }
    if end <= start || db::clean(text.to_string()).trim().is_empty() {
        return Err(AppError::bad_request("the highlight is empty"));
    }
    Ok(())
}

/// Where a highlight is in the text of an article or of a PDF.
struct TextRange<'a> {
    start: i64,
    end: i64,
    text: &'a str,
    text_page: Option<i64>,
    image: bool,
}

/// A highlight in the text view of a PDF must fit the text. The offsets of a client can be into a text that a newer version of Margin
/// has replaced (see `store_reflow` in jobs.rs), so the words are compared too. The document is locked, and the text cannot change
/// between this and the write. An article has no such check.
async fn check_text_offsets(tx: &mut PgConnection, user: &UserId, id: &str, range: TextRange<'_>) -> ApiResult<()> {
    let (category, state, html): (String, Option<String>, String) = sqlx::query_as(
        "SELECT category, pdf_text, CASE WHEN category = 'pdf' THEN content_html ELSE '' END FROM documents WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(user)
    .fetch_one(tx)
    .await?;
    if category != "pdf" {
        return if range.text_page.is_some() { Err(AppError::bad_request("Only a PDF has pages.")) } else { Ok(()) };
    }
    if range.image {
        return Err(AppError::bad_request(NO_PDF_IMAGES));
    }
    if !matches!(state.as_deref(), Some("done" | "truncated")) {
        return Err(AppError::bad_request("This PDF has no text view yet."));
    }
    let text: Vec<u16> = parser::pdf_text_content(&html).encode_utf16().collect();
    let place = usize::try_from(range.start).ok().zip(usize::try_from(range.end).ok());
    let there = place.and_then(|(start, end)| text.get(start..end)).map(String::from_utf16_lossy);
    // White space can differ: the client writes one space for a new paragraph.
    let words = |s: &str| s.chars().filter(|c| !c.is_whitespace() && !matches!(c, '\0' | '\u{feff}')).collect::<String>();
    // The new text can be shorter than the old one, so a place outside of it means the same as other words.
    if there.is_none_or(|t| words(&t) != words(range.text)) {
        return Err(AppError::conflict(
            "Margin has made the text of this PDF again, and it is a little different now. Select the text again.",
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
struct HighlightPatch {
    note: Option<String>,
    color: Option<String>,
    /// All tags that the highlight has from now on.
    tags: Option<Vec<String>>,
    /// Only what changes, after `tags`. The other tags stay.
    #[serde(default)]
    add_tags: Vec<String>,
    #[serde(default)]
    remove_tags: Vec<String>,
    /// Another range for a highlight of text: these three together.
    start_offset: Option<i64>,
    end_offset: Option<i64>,
    text: Option<String>,
    /// Goes with the range: the page where it begins now, for the text view of a PDF. Without it, that page is not known any more.
    text_page: Option<i64>,
    /// How often the daily review shows it: often | normal | rarely | never.
    review: Option<String>,
}

async fn update_highlight(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<HighlightPatch>,
) -> ApiResult<Json<Highlight>> {
    let note = body.note.map(db::clean_or_none);
    let range = match (body.start_offset, body.end_offset, body.text) {
        (Some(start), Some(end), Some(text)) => Some((start, end, text)),
        (None, None, None) if body.text_page.is_none() => None,
        _ => return Err(AppError::bad_request("a new range needs start_offset, end_offset and text")),
    };
    if let Some((start, end, text)) = &range {
        check_range(*start, *end, text)?;
    }
    if body.text_page.is_some_and(|p| p < 1) {
        return Err(AppError::bad_request("the page number must be 1 or more"));
    }
    let review = body.review.as_deref().map(review_of).transpose()?;
    let mut tx = db::change(&state, &user.id).await?;
    if let Some((start, end, text)) = &range {
        // The document first, as in `create_highlight`, so that nothing replaces its text in the meantime.
        let highlight = load_highlight(&mut tx, &user.id, &id).await?;
        lock_doc(&mut tx, &user.id, &highlight.doc_id).await?;
        if highlight.page.is_some() {
            return Err(AppError::bad_request("The range of a highlight on a page of a PDF cannot be changed."));
        }
        if highlight.image.is_some() {
            return Err(AppError::bad_request("a highlight of an image has no text"));
        }
        let range = TextRange { start: *start, end: *end, text, text_page: body.text_page, image: false };
        check_text_offsets(&mut tx, &user.id, &highlight.doc_id, range).await?;
    }
    // The answer has the row as it is now, so nothing changes it between the statements.
    sqlx::query("SELECT 1 FROM highlights h JOIN documents d ON d.id = h.doc_id WHERE h.id = $1 AND d.user_id = $2 FOR NO KEY UPDATE OF h")
        .bind(&id)
        .bind(&user.id)
        .fetch_one(&mut *tx)
        .await?;
    let tags = if body.tags.is_none() && body.add_tags.is_empty() && body.remove_tags.is_empty() {
        None
    } else {
        let mut tags = match body.tags {
            Some(tags) => db::clean_tags(&tags),
            None => load_highlight(&mut tx, &user.id, &id).await?.tags,
        };
        let remove = db::clean_tags(&body.remove_tags);
        tags.retain(|t| !remove.contains(t));
        tags.extend(body.add_tags);
        Some(db::clean_tags(&tags))
    };
    let new_range = range.is_some();
    let (start, end, text) = range.map_or((None, None, None), |(start, end, text)| (Some(start), Some(end), Some(db::clean(text))));
    sqlx::query(
        "UPDATE highlights SET note = CASE WHEN $2 THEN $3 ELSE note END, color = coalesce($4, color), tags = coalesce($5, tags), updated_at = $6,
            start_offset = coalesce($8, start_offset), end_offset = coalesce($9, end_offset), text = coalesce($10, text),
            text_page = CASE WHEN $11 THEN $12 ELSE text_page END, review = CASE WHEN $13 THEN $14 ELSE review END
         WHERE id = $1 AND EXISTS (SELECT 1 FROM documents d WHERE d.id = doc_id AND d.user_id = $7)",
    )
    .bind(&id)
    .bind(note.is_some())
    .bind(note.flatten())
    .bind(body.color)
    .bind(tags)
    .bind(db::now())
    .bind(&user.id)
    .bind(start)
    .bind(end)
    .bind(text)
    .bind(new_range)
    .bind(body.text_page)
    .bind(review.is_some())
    .bind(review.flatten())
    .execute(&mut *tx)
    .await?;
    let highlight = load_highlight(&mut tx, &user.id, &id).await?;
    tx.commit().await?;
    Ok(Json(highlight))
}

async fn delete_highlight(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let done = sqlx::query("DELETE FROM highlights h USING documents d WHERE h.id = $1 AND d.id = h.doc_id AND d.user_id = $2")
        .bind(id)
        .bind(&user.id);
    let mut tx = db::change(&state, &user.id).await?;
    found(done.execute(&mut *tx).await?)?;
    tx.commit().await?;
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------- tags

async fn list_tags(State(state): State<AppState>, user: Caller) -> ApiResult<Json<Vec<Value>>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT t.name, count(*) FROM doc_tags t JOIN documents d ON d.id = t.doc_id
         WHERE d.user_id = $1 AND d.deleted_at IS NULL GROUP BY t.name ORDER BY t.name COLLATE \"C\"",
    )
    .bind(&user.id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows.into_iter().map(|(name, count)| json!({ "name": name, "count": count })).collect()))
}

// ---------------------------------------------------------------- filtered views

pub const SELECT_VIEW: &str = "SELECT v.id, v.name, v.query, v.icon, v.pinned, v.on_home, v.show_count, v.split, v.sort, v.position, v.created_at, v.rev FROM views v";

/// A view without its count.
pub fn view_json(r: &PgRow) -> sqlx::Result<Value> {
    Ok(json!({
        "id": r.try_get::<String, _>("id")?, "name": r.try_get::<String, _>("name")?, "query": r.try_get::<String, _>("query")?,
        "icon": r.try_get::<Option<String>, _>("icon")?, "pinned": r.try_get::<bool, _>("pinned")?, "on_home": r.try_get::<bool, _>("on_home")?,
        "show_count": r.try_get::<bool, _>("show_count")?, "split": r.try_get::<String, _>("split")?, "sort": r.try_get::<String, _>("sort")?,
    }))
}

async fn count_view(state: &AppState, user: &UserId, query: &str) -> Option<i64> {
    let mut args = vec![];
    let clause = filter::compile(user, query, &mut args).ok()?;
    let sql = format!("SELECT count(*) FROM documents d WHERE d.deleted_at IS NULL AND {clause}");
    filter::query(sql, args).fetch_one(&state.db).await.ok()?.try_get(0).ok()
}

/// All views with their counts. Call this after the commit of a change: a count that fails must not undo it.
async fn views_json(state: &AppState, user: &UserId) -> sqlx::Result<Vec<Value>> {
    let sql = format!("{SELECT_VIEW} WHERE v.user_id = $1 ORDER BY v.position, v.created_at, v.id");
    let rows = sqlx::query(AssertSqlSafe(sql)).bind(user).fetch_all(&state.db).await?;
    let mut out = vec![];
    for r in rows {
        let mut view = view_json(&r)?;
        let count = if r.try_get("show_count")? { count_view(state, user, r.try_get("query")?).await } else { None };
        view["count"] = json!(count);
        out.push(view);
    }
    Ok(out)
}

async fn list_views(State(state): State<AppState>, user: Caller) -> ApiResult<Json<Vec<Value>>> {
    Ok(Json(views_json(&state, &user.id).await?))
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

async fn apply_view(conn: &mut PgConnection, user: &UserId, id: &str, body: ViewBody) -> ApiResult<()> {
    let name = body.name.and_then(db::clean_or_none);
    let query = body.query.map(|q| q.trim().to_string());
    if let Some(query) = &query {
        filter::check(query).map_err(AppError::bad_request)?;
    }
    if body.split.as_deref().is_some_and(|s| !matches!(s, "none" | "location" | "seen")) {
        return Err(AppError::bad_request("unknown split"));
    }
    // An empty icon removes it.
    let icon = body.icon.map(db::clean_or_none);
    let done = sqlx::query(
        "UPDATE views SET name = coalesce($2, name), query = coalesce($3, query), icon = CASE WHEN $4 THEN $5 ELSE icon END,
            pinned = coalesce($6, pinned), on_home = coalesce($7, on_home), show_count = coalesce($8, show_count),
            split = coalesce($9, split), sort = coalesce($10, sort)
         WHERE id = $1 AND user_id = $11",
    )
    .bind(id)
    .bind(name)
    .bind(query)
    .bind(icon.is_some())
    .bind(icon.flatten())
    .bind(body.pinned)
    .bind(body.on_home)
    .bind(body.show_count)
    .bind(body.split)
    .bind(body.sort)
    .bind(user)
    .execute(conn)
    .await?;
    found(done)
}

async fn create_view(State(state): State<AppState>, user: User, Json(body): Json<ViewBody>) -> ApiResult<Json<Value>> {
    let name =
        body.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| AppError::bad_request("the view needs a name"))?;
    let query = body.query.as_deref().map(str::trim).unwrap_or("");
    filter::check(query).map_err(AppError::bad_request)?;
    let id = uuid::Uuid::new_v4().to_string();
    let mut tx = db::change(&state, &user.id).await?;
    db::lock(&mut tx, db::Lock::ViewOrder, &user.id).await?;
    sqlx::query(
        "INSERT INTO views (id, name, query, position, created_at, user_id)
         SELECT $1, $2, $3, coalesce(max(position), 0) + 1, $4, $5 FROM views WHERE user_id = $5",
    )
    .bind(&id)
    .bind(name)
    .bind(query)
    .bind(db::now())
    .bind(&user.id)
    .execute(&mut *tx)
    .await?;
    apply_view(&mut tx, &user.id, &id, body).await?;
    tx.commit().await?;
    Ok(Json(json!({ "id": id, "views": views_json(&state, &user.id).await? })))
}

async fn update_view(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<ViewBody>,
) -> ApiResult<Json<Vec<Value>>> {
    let mut tx = db::change(&state, &user.id).await?;
    apply_view(&mut tx, &user.id, &id, body).await?;
    tx.commit().await?;
    Ok(Json(views_json(&state, &user.id).await?))
}

#[derive(Deserialize)]
struct OrderBody {
    ids: Vec<String>,
}

/// Puts the listed views first, in the order of the list. The others keep their order and come after them: a client
/// does not have to know a view that was just made on another device. An id that is not a view of this user is skipped:
/// the view can be deleted a moment ago.
async fn order_views(State(state): State<AppState>, user: User, Json(body): Json<OrderBody>) -> ApiResult<Json<Vec<Value>>> {
    let mut seen = std::collections::HashSet::new();
    if !body.ids.iter().all(|id| seen.insert(id)) {
        return Err(AppError::bad_request("A view is in the list twice."));
    }
    let mut tx = db::change(&state, &user.id).await?;
    db::lock(&mut tx, db::Lock::ViewOrder, &user.id).await?;
    let mut others: Vec<String> =
        sqlx::query_scalar("SELECT id FROM views WHERE user_id = $1 ORDER BY position, created_at, id FOR NO KEY UPDATE")
            .bind(&user.id)
            .fetch_all(&mut *tx)
            .await?;
    let mut order = vec![];
    for id in &body.ids {
        if let Some(i) = others.iter().position(|o| o == id) {
            order.push(others.remove(i));
        }
    }
    order.append(&mut others);
    sqlx::query("UPDATE views v SET position = o.position FROM unnest($1::text[]) WITH ORDINALITY o (id, position) WHERE v.id = o.id AND v.user_id = $2")
        .bind(&order)
        .bind(&user.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(views_json(&state, &user.id).await?))
}

async fn delete_view(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Vec<Value>>> {
    let mut tx = db::change(&state, &user.id).await?;
    found(sqlx::query("DELETE FROM views WHERE id = $1 AND user_id = $2").bind(id).bind(&user.id).execute(&mut *tx).await?)?;
    tx.commit().await?;
    Ok(Json(views_json(&state, &user.id).await?))
}

// ---------------------------------------------------------------- feeds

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
    let sql = format!("SELECT f.*, (SELECT count(*) FROM documents d WHERE d.feed_id = f.id AND d.location = 'feed' AND NOT d.seen AND d.deleted_at IS NULL) AS unseen
        FROM feeds f WHERE f.user_id = $1 ORDER BY lower(f.title) COLLATE \"C\", f.created_at, f.id");
    let rows = sqlx::query(AssertSqlSafe(sql)).bind(user).fetch_all(&state.db).await?;
    rows.iter()
        .map(|r| {
            let mut feed = feed_json(r)?;
            feed["unseen"] = json!(r.try_get::<i64, _>("unseen")?);
            Ok(feed)
        })
        .collect()
}

async fn list_feeds(State(state): State<AppState>, user: Caller) -> ApiResult<Json<Vec<Value>>> {
    Ok(Json(feeds_json(&state, &user.id).await?))
}

/// The longest name of a feed folder, in characters.
const MAX_FOLDER: usize = 100;

/// The name of a feed folder as it is stored. A name with nothing in it means no folder.
fn clean_folder(name: &str) -> Option<String> {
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
struct FeedBody {
    url: String,
    folder: Option<String>,
}

async fn add_feed(State(state): State<AppState>, user: User, Json(body): Json<FeedBody>) -> ApiResult<Json<Vec<Value>>> {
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
struct FeedPatch {
    title: Option<String>,
    folder: Option<String>,
}

/// Locks a feed of this user until the transaction ends. A refresh that runs at this time locks the feed too.
async fn lock_feed(tx: &mut PgConnection, user: &UserId, id: &str) -> sqlx::Result<()> {
    sqlx::query("SELECT 1 FROM feeds WHERE id = $1 AND user_id = $2 FOR UPDATE").bind(id).bind(user).fetch_one(tx).await?;
    Ok(())
}

async fn update_feed(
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
struct RenameFolderBody {
    from: String,
    to: String,
}

/// A folder is only a name on its feeds. The new name can be that of another folder, and then the two become one.
async fn rename_folder(State(state): State<AppState>, user: User, Json(body): Json<RenameFolderBody>) -> ApiResult<Json<Vec<Value>>> {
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

async fn delete_feed(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Vec<Value>>> {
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

async fn refresh_feeds(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let added = feeds::refresh(&state, Some(&user.id)).await;
    Ok(Json(json!({ "added": added })))
}

#[derive(Deserialize)]
struct MarkSeenBody {
    feed_id: Option<String>,
    /// Only the items of the feeds in this folder.
    folder: Option<String>,
}

async fn mark_feed_seen(State(state): State<AppState>, user: User, Json(body): Json<MarkSeenBody>) -> ApiResult<Json<Value>> {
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

// ---------------------------------------------------------------- settings

async fn get_settings(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let value: Option<Value> = sqlx::query_scalar("SELECT value FROM user_settings WHERE user_id = $1 AND key = 'client'")
        .bind(&user.id)
        .fetch_optional(&state.db)
        .await?;
    Ok(Json(value.unwrap_or_else(|| json!({}))))
}

async fn put_settings(State(state): State<AppState>, user: User, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    // A mistake in the template is fine here: Settings shows it.
    if body["notebookTemplate"].as_str().is_some_and(template::is_too_long) {
        return Err(AppError::bad_request(format!("The template for a notebook is longer than {} characters.", template::MAX_LENGTH)));
    }
    let mut tx = db::change(&state, &user.id).await?;
    db::set_user_setting(&mut tx, &user.id, "client", &body).await?;
    tx.commit().await?;
    Ok(Json(body))
}

// ---------------------------------------------------------------- imports

/// The links and feeds of a parsed file that are not in Margin yet.
struct ImportPlan {
    /// The number of the last change of the library before the links were compared with it.
    rev: i64,
    parsed: import::Parsed,
    /// Indexes into `parsed.items` of the links to add.
    new_items: Vec<usize>,
    new_feeds: Vec<usize>,
    existing_links: usize,
    existing_feeds: usize,
}

async fn plan_import(conn: &mut PgConnection, user: &UserId, parsed: import::Parsed) -> sqlx::Result<ImportPlan> {
    let urls: Vec<&str> = parsed.items.iter().map(|i| i.url.as_str()).collect();
    let keys: Vec<String> = urls.iter().map(|url| address::key(url)).collect();
    // Before the links are read, so that nothing is missed in between. See `store_links`.
    let rev: Option<i64> =
        sqlx::query_scalar("SELECT rev FROM sync_state WHERE user_id = $1").bind(user).fetch_optional(&mut *conn).await?;
    let known = format!(
        "SELECT u.url FROM unnest($1::text[], $3::text[]) AS u (url, key)
         WHERE EXISTS (SELECT 1 FROM documents d WHERE {} AND d.user_id = $2 AND d.deleted_at IS NULL AND d.location != 'feed')",
        address::same("u.key", "u.url")
    );
    let known: Vec<String> = sqlx::query_scalar(AssertSqlSafe(known)).bind(&urls).bind(user).bind(&keys).fetch_all(&mut *conn).await?;
    let known: HashSet<String> = known.into_iter().collect();
    let new_items: Vec<usize> = (0..parsed.items.len()).filter(|&i| !known.contains(&parsed.items[i].url)).collect();

    let urls: Vec<&str> = parsed.feeds.iter().map(|f| f.url.as_str()).collect();
    let known: Vec<String> =
        sqlx::query_scalar("SELECT url FROM feeds WHERE url = ANY($1) AND user_id = $2").bind(&urls).bind(user).fetch_all(conn).await?;
    let known: HashSet<String> = known.into_iter().collect();
    let new_feeds: Vec<usize> = (0..parsed.feeds.len()).filter(|&i| !known.contains(&parsed.feeds[i].url)).collect();

    let (existing_links, existing_feeds) = (parsed.items.len() - new_items.len(), parsed.feeds.len() - new_feeds.len());
    Ok(ImportPlan { rev: rev.unwrap_or(0), parsed, new_items, new_feeds, existing_links, existing_feeds })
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
/// adds the links as placeholders and the feeds as subscriptions, in parts (see `store_import`), and the job queue
/// fetches them with low priority.
///
/// A Readwise Reader export has a second file, `content`: a ZIP with the saved pages and PDFs. It goes to the disk as
/// it arrives, and the jobs of the documents read it later. It is deleted here unless the import keeps it.
async fn import_file(State(state): State<AppState>, user: User, mut multipart: Multipart) -> ApiResult<Json<Value>> {
    let mut file: Option<(String, Vec<u8>)> = None;
    let mut stored: Option<content::StoredZip> = None;
    let mut unread = "inbox".to_string();
    let mut allowed: Vec<String> = vec![];
    let mut dry_run = false;
    // Also for the short fields: a `dry_run` that did not arrive must not become a real import.
    let broken = |e: axum::extract::multipart::MultipartError| AppError::bad_request(e.to_string());
    while let Some(mut field) = multipart.next_field().await.map_err(broken)? {
        match field.name() {
            Some("file") => {
                let name = field.file_name().unwrap_or("import").to_string();
                let mut bytes = Vec::new();
                while let Some(chunk) = field.chunk().await.map_err(broken)? {
                    bytes.extend_from_slice(&chunk);
                    if bytes.len() > import::MAX_FILE {
                        if import::starts_like_content(&bytes) {
                            return Err(AppError::bad_request(import::CONTENT_ALONE));
                        }
                        return Err(AppError::bad_request(format!(
                            "This file is too large. Margin imports files up to {} MB.",
                            import::MAX_FILE / (1024 * 1024)
                        )));
                    }
                }
                file = Some((name, bytes));
            }
            // The preview is made from the CSV alone.
            Some("content") if dry_run => while field.chunk().await.map_err(broken)?.is_some() {},
            Some("content") => {
                let mut zip = content::StoredZip::create(&state.data_dir, &user.id).await?;
                while let Some(chunk) = field.chunk().await.map_err(broken)? {
                    zip.write(&chunk).await?;
                }
                zip.finish().await?;
                stored = Some(zip);
            }
            Some("location") => unread = field.text().await.map_err(broken)?.trim().to_string(),
            Some("locations") => {
                allowed = field.text().await.map_err(broken)?.split(',').map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
            }
            Some("dry_run") => dry_run = matches!(field.text().await.map_err(broken)?.trim(), "true" | "1"),
            _ => {}
        }
    }
    let Some((filename, bytes)) = file else { return Err(AppError::bad_request("the request has no file")) };
    if !valid_location(&unread) || unread == "feed" {
        return Err(unknown_location());
    }
    if allowed.iter().any(|l| !valid_location(l)) {
        return Err(unknown_location());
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
    let stored = stored.filter(|_| !dry_run);
    let entries = match &stored {
        Some(_) if parsed.format != Some(import::Format::Readwise) => {
            return Err(AppError::bad_request("A ZIP file with content only goes together with the CSV export of Readwise Reader."))
        }
        Some(zip) => {
            let path = zip.path();
            tokio::task::spawn_blocking(move || content::entries(&path))
                .await
                .map_err(|e| anyhow::anyhow!("the ZIP reader failed: {e}"))?
                .map_err(|_| AppError::bad_request("Margin could not open this ZIP file."))?
        }
        None => HashMap::new(),
    };
    if parsed.items.is_empty() && parsed.feeds.is_empty() && parsed.invalid == 0 && parsed.duplicates == 0 && parsed.ignored == 0 {
        return Err(AppError::bad_request("Margin found no links or feeds in this file."));
    }

    // Two at once would both count, and store, the same links. The mark goes away with the guard, however the import ends.
    let alone = match dry_run {
        true => None,
        false => Some(
            state.imports.try_take(&user.id).ok_or_else(|| AppError::bad_request("An import is still running. Wait until it is done."))?,
        ),
    };
    let plan = plan_import(&mut *state.db.acquire().await?, &user.id, parsed).await?;
    let mut summary = plan_summary(&plan, &filename, &unread, &allowed);
    let entry_of = |it: &import::Item| it.source_id.as_ref().and_then(|id| entries.get(id));
    let with_content = plan.new_items.iter().filter(|&&i| entry_of(&plan.parsed.items[i]).is_some()).count();
    if stored.is_some() {
        summary["with_content"] = json!(with_content);
    }
    // A file with nothing new leaves no import behind.
    if dry_run || (plan.new_items.is_empty() && plan.new_feeds.is_empty()) {
        return Ok(Json(summary));
    }
    let has_zip = stored.is_some();
    // A ZIP with nothing for the new links is not kept.
    let zip = stored.filter(|_| with_content > 0);
    let import = NewImport { user: user.id, plan, filename, unread, allowed, entries, zip };
    // In a task of its own: a client that goes away does not stop it halfway.
    let done = tokio::spawn(async move {
        let _alone = alone;
        store_import(state, import).await
    })
    .await
    .map_err(|e| anyhow::anyhow!("the import stopped: {e}"))??;
    summary["import_id"] = json!(done.id);
    summary["links"] = json!(done.links);
    summary["feeds"] = json!(done.feeds);
    if has_zip {
        summary["with_content"] = json!(done.with_content);
    }
    // Saved by somebody else after the plan was made.
    summary["existing_links"] = json!(summary["existing_links"].as_u64().unwrap_or(0) + done.late_links);
    summary["existing_feeds"] = json!(summary["existing_feeds"].as_u64().unwrap_or(0) + done.late_feeds);
    Ok(Json(summary))
}

/// How many links of an import go to the database in one statement.
const IMPORT_BATCH: usize = 500;

struct NewImport {
    user: UserId,
    plan: ImportPlan,
    filename: String,
    unread: String,
    allowed: Vec<String>,
    /// The names in the content ZIP, by the id of the document.
    entries: HashMap<String, String>,
    zip: Option<content::StoredZip>,
}

/// What of an import is stored.
#[derive(Default)]
struct StoredImport {
    id: i64,
    links: u64,
    feeds: u64,
    /// Links and feeds that were new in the plan, and were there when it was their turn.
    late_links: u64,
    late_feeds: u64,
    /// The links whose content is in the ZIP.
    with_content: u64,
    /// The number of the last change that this import knows, and the keys of the addresses that others added after the plan.
    rev: i64,
    added: HashSet<String>,
}

/// Stores an import in parts, each in a transaction of its own. The other changes of the user get their turn in between. The
/// row of the import always counts what is stored. If this stops halfway, what is there stays, and the same file again adds
/// the rest.
async fn store_import(state: AppState, mut import: NewImport) -> ApiResult<StoredImport> {
    // The jobs of the first part must not delete the ZIP when they are done.
    let _importing = state.importing.clone().read_owned().await;
    let mut done = StoredImport { rev: import.plan.rev, ..Default::default() };
    match store_parts(&state, &mut import, &mut done).await {
        Ok(()) => Ok(done),
        Err(e) if done.id == 0 => Err(e.into()),
        Err(e) => {
            let count = |n: u64, what: &str| if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") };
            let stored: Vec<String> =
                [(done.feeds, "feed"), (done.links, "link")].iter().filter(|(n, _)| *n > 0).map(|(n, what)| count(*n, what)).collect();
            // Everything in the first part was there already.
            let stored = if stored.is_empty() { count(0, "link") } else { stored.join(" and ") };
            tracing::error!("import {} stopped after {stored}: {e}", done.id);
            Err(AppError(StatusCode::INTERNAL_SERVER_ERROR, format!("The server had a problem with its database after {stored}. What was added is in your library. Import the file again to add the rest.")))
        }
    }
}

/// The row of an import, made with its first part.
async fn import_row(tx: &mut PgConnection, import: &NewImport, done: &StoredImport) -> sqlx::Result<i64> {
    if done.id != 0 {
        return Ok(done.id);
    }
    let plan = &import.plan;
    sqlx::query_scalar(
        "INSERT INTO imports (format, filename, created_at, existing, invalid, duplicates, user_id, content_path)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id",
    )
    .bind(plan.parsed.format.unwrap_or(import::Format::Csv).id())
    .bind(db::clean(&import.filename))
    .bind(db::now())
    .bind((plan.existing_links + plan.existing_feeds) as i64)
    .bind(plan.parsed.invalid as i64)
    .bind(plan.parsed.duplicates as i64)
    .bind(&import.user)
    .bind(import.zip.as_ref().map(|z| z.rel()))
    .fetch_one(tx)
    .await
}

async fn store_parts(state: &AppState, import: &mut NewImport, done: &mut StoredImport) -> sqlx::Result<()> {
    let now = db::now();
    // The feeds first: their jobs go before those of the links.
    for feeds in import.plan.new_feeds.chunks(IMPORT_BATCH) {
        let mut tx = db::change(state, &import.user).await?;
        let id = import_row(&mut tx, import, done).await?;
        let added = store_feeds(&mut tx, import, feeds, now).await?;
        let late = feeds.len() as u64 - added;
        sqlx::query("UPDATE imports SET feeds = feeds + $1, existing = existing + $2 WHERE id = $3")
            .bind(added as i64)
            .bind(late as i64)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        (done.id, done.feeds, done.late_feeds) = (id, done.feeds + added, done.late_feeds + late);
        // The row that was just stored points to the ZIP.
        if let Some(zip) = &mut import.zip {
            zip.keep();
        }
        state.jobs.notify_one();
    }
    for batch in 0..import.plan.new_items.len().div_ceil(IMPORT_BATCH) {
        let mut tx = db::change(state, &import.user).await?;
        // The check for links that are here already and the inserts belong together.
        db::lock(&mut tx, db::Lock::AddLinks, &import.user).await?;
        let id = import_row(&mut tx, import, done).await?;
        let indexes = import.plan.new_items.iter().copied().enumerate().skip(batch * IMPORT_BATCH).take(IMPORT_BATCH).collect();
        let part = store_links(&mut tx, import, done, id, indexes, now).await?;
        sqlx::query("UPDATE imports SET links = links + $1, existing = existing + $2 WHERE id = $3")
            .bind(part.links as i64)
            .bind(part.late as i64)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        (done.id, done.links, done.late_links, done.with_content) =
            (id, done.links + part.links, done.late_links + part.late, done.with_content + part.with_content);
        if let Some(zip) = &mut import.zip {
            zip.keep();
        }
        state.jobs.notify_one();
    }
    Ok(())
}

/// How many links of one part were stored, how many were there already, and how many of the stored ones are in the ZIP.
struct Part {
    links: u64,
    late: u64,
    with_content: u64,
}

/// Stores these links, each with its place in the import.
async fn store_links(
    tx: &mut PgConnection,
    import: &NewImport,
    done: &mut StoredImport,
    import_id: i64,
    mut links: Vec<(usize, usize)>,
    now: DateTime<Utc>,
) -> sqlx::Result<Part> {
    let NewImport { user, plan, unread, allowed, entries, .. } = import;
    // What came to the library since the last part has a higher number. That is little, and the links of the import itself
    // are not in it. To compare each part with the whole library again takes seconds in a large one. Both addresses of a document
    // count, as in `address::same`.
    let added: Vec<String> =
        sqlx::query_scalar("SELECT a FROM documents, unnest(ARRAY[url, read_from]) AS a WHERE user_id = $1 AND rev > $2 AND a IS NOT NULL AND deleted_at IS NULL AND location != 'feed'")
            .bind(user)
            .bind(done.rev)
            .fetch_all(&mut *tx)
            .await?;
    done.added.extend(added.iter().map(|url| address::key(url)));
    done.rev = sqlx::query_scalar("SELECT sync_next($1)").bind(user).fetch_one(&mut *tx).await?;
    let all = links.len();
    links.retain(|&(_, i)| !done.added.contains(&address::key(&plan.parsed.items[i].url)));
    let (mut ids, mut urls, mut keys, mut titles, mut sites) = (vec![], vec![], vec![], vec![], vec![]);
    let (mut images, mut notes, mut locations, mut saved) = (vec![], vec![], vec![], vec![]);
    let (mut progress, mut seen) = (vec![], vec![]);
    // The documents whose content is in the ZIP, and those to fetch from the web.
    let (mut from_zip, mut zip_payloads, mut from_web, mut web_payloads) = (vec![], vec![], vec![], vec![]);
    let (mut tag_docs, mut tag_names) = (vec![], vec![]);
    for &(place, i) in &links {
        let it = &plan.parsed.items[i];
        let id = uuid::Uuid::new_v4().to_string();
        let title = it.title.clone().map(db::clean);
        match it.source_id.as_ref().and_then(|id| entries.get(id)) {
            Some(entry) => {
                from_zip.push(id.clone());
                zip_payloads.push(Some(jobs::content_payload(entry, title.as_deref())));
            }
            None => {
                from_web.push(id.clone());
                web_payloads.push(title.as_deref().map(jobs::article_payload));
            }
        }
        titles.push(title.unwrap_or_else(|| it.url.clone()));
        urls.push(it.url.clone());
        keys.push(address::key(&it.url));
        sites.push(parser::host_of(&it.url));
        images.push(it.image.clone().map(db::clean));
        notes.push(it.note.clone().and_then(db::clean_or_none));
        locations.push(import_location(it.place, unread, allowed).to_string());
        progress.push(it.progress.unwrap_or(0.0));
        seen.push(it.seen.unwrap_or(true));
        // A link with no date keeps its place in the file: the first line is the newest.
        saved.push(it.saved_at.unwrap_or_else(|| now - chrono::Duration::milliseconds(place as i64)));
        for tag in it.tags.iter().filter_map(|t| db::clean_tag(t)) {
            tag_docs.push(id.clone());
            tag_names.push(tag);
        }
        ids.push(id);
    }
    sqlx::query(
        "INSERT INTO documents (id, url, title, site_name, image_url, note, location, saved_at, reading_progress, seen, url_key, category, status, updated_at, import_id, user_id, furthest_progress)
         SELECT n.*, 'article', 'processing', $1, $2, $13, n.progress
         FROM unnest($3::text[], $4::text[], $5::text[], $6::text[], $7::text[], $8::text[], $9::text[], $10::timestamptz[], $11::float8[], $12::bool[], $14::text[])
            AS n (id, url, title, site_name, image_url, note, location, saved_at, progress, seen, url_key)",
    )
    .bind(now)
    .bind(import_id)
    .bind(&ids)
    .bind(&urls)
    .bind(&titles)
    .bind(&sites)
    .bind(&images)
    .bind(&notes)
    .bind(&locations)
    .bind(&saved)
    .bind(&progress)
    .bind(&seen)
    .bind(user)
    .bind(&keys)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO doc_tags (doc_id, name) SELECT * FROM unnest($1::text[], $2::text[]) ON CONFLICT DO NOTHING")
        .bind(&tag_docs)
        .bind(&tag_names)
        .execute(&mut *tx)
        .await?;
    db::index_titles(tx, &ids, &titles).await?;
    jobs::enqueue_many(tx, user, jobs::IMPORT_CONTENT, &from_zip, &zip_payloads, jobs::PRIORITY_LOW, now).await?;
    jobs::enqueue_articles(tx, user, &from_web, &web_payloads, now).await?;
    Ok(Part { links: links.len() as u64, late: (all - links.len()) as u64, with_content: from_zip.len() as u64 })
}

/// Subscribes to these feeds. Returns how many are new.
async fn store_feeds(tx: &mut PgConnection, import: &NewImport, feeds: &[usize], now: DateTime<Utc>) -> sqlx::Result<u64> {
    let NewImport { user, plan, .. } = import;
    let mut added = 0;
    for &i in feeds {
        let f = &plan.parsed.feeds[i];
        let id = uuid::Uuid::new_v4().to_string();
        let title = f.title.clone().or_else(|| parser::host_of(&f.url)).unwrap_or_else(|| f.url.clone());
        // A name that is too long is cut. It must not stop the import.
        let folder = f.folder.as_deref().and_then(|n| clean_folder(&n.trim().chars().take(MAX_FOLDER).collect::<String>()));
        let done = sqlx::query(
            "INSERT INTO feeds (id, url, title, folder, created_at, user_id) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
        )
        .bind(&id)
        .bind(&f.url)
        .bind(db::clean(title))
        .bind(folder)
        .bind(now)
        .bind(user)
        .execute(&mut *tx)
        .await?;
        if done.rows_affected() == 1 {
            added += 1;
            jobs::enqueue_with(tx, user, jobs::REFRESH_FEED, jobs::Target::Feed(&id), None, jobs::PRIORITY_FEED, now).await?;
        }
    }
    Ok(added)
}

async fn list_imports(State(state): State<AppState>, user: User) -> ApiResult<Json<Vec<Value>>> {
    let counts: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT import_id, status, count(*) FROM documents WHERE user_id = $1 AND import_id IS NOT NULL AND deleted_at IS NULL GROUP BY import_id, status",
    )
    .bind(&user.id)
    .fetch_all(&state.db)
    .await?;
    let mut live: HashMap<i64, (i64, i64, i64)> = HashMap::new();
    for (id, status, n) in counts {
        let e = live.entry(id).or_default();
        match status.as_str() {
            "ready" => e.0 += n,
            "processing" => e.1 += n,
            _ => e.2 += n,
        }
    }
    let rows = sqlx::query(
        "SELECT id, format, filename, created_at, links, feeds, existing, invalid, duplicates FROM imports WHERE user_id = $1 ORDER BY id DESC LIMIT 50",
    )
    .bind(&user.id)
    .fetch_all(&state.db)
    .await?;
    let row = |r: &PgRow| {
        let id: i64 = r.try_get("id")?;
        let format: String = r.try_get("format")?;
        let (ready, processing, failed) = live.get(&id).copied().unwrap_or_default();
        let label = import::Format::of(&format).unwrap_or(import::Format::Csv).label();
        let n = |col: &str| r.try_get::<i64, _>(col);
        Ok(json!({
            "id": id, "format": format, "label": label, "filename": r.try_get::<Option<String>, _>("filename")?,
            "created_at": time(r, "created_at")?, "links": n("links")?, "feeds": n("feeds")?,
            "existing": n("existing")?, "invalid": n("invalid")?, "duplicates": n("duplicates")?,
            "ready": ready, "processing": processing, "failed": failed,
        }))
    };
    Ok(Json(rows.iter().map(row).collect::<sqlx::Result<_>>()?))
}

async fn check_import(conn: &mut PgConnection, user: &UserId, id: i64) -> sqlx::Result<()> {
    sqlx::query("SELECT 1 FROM imports WHERE id = $1 AND user_id = $2").bind(id).bind(user).fetch_one(conn).await?;
    Ok(())
}

/// Queues the failed documents of an import again, with low priority. One that has its file, a PDF from the content ZIP, is
/// read from the file. The others are fetched from the web.
async fn retry_import_failed(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let mut tx = db::change(&state, &user.id).await?;
    check_import(&mut tx, &user.id, id).await?;
    db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
    let docs: Vec<(String, String, Option<String>, bool)> = sqlx::query_as(
        "UPDATE documents SET status = 'processing', error = NULL, updated_at = $1
         WHERE import_id = $2 AND user_id = $3 AND status = 'failed' AND deleted_at IS NULL
         RETURNING id, title, url, file_hash IS NOT NULL OR file_path IS NOT NULL",
    )
    .bind(db::now())
    .bind(id)
    .bind(&user.id)
    .fetch_all(&mut *tx)
    .await?;
    let retried = docs.len();
    let (files, pages): (Vec<_>, Vec<_>) = docs.into_iter().partition(|(.., has_file)| *has_file);
    let now = Utc::now();
    let (ids, payloads): (Vec<String>, Vec<Option<Value>>) =
        files.into_iter().map(|(id, title, url, _)| (id, Some(jobs::imported_pdf_payload(&title, url.as_deref())))).unzip();
    jobs::enqueue_many(&mut tx, &user.id, jobs::EXTRACT_PDF, &ids, &payloads, jobs::PRIORITY_LOW, now).await?;
    let (ids, payloads): (Vec<String>, Vec<Option<Value>>) =
        pages.into_iter().map(|(id, title, ..)| (id, Some(jobs::article_payload(&title)))).unzip();
    jobs::enqueue_articles(&mut tx, &user.id, &ids, &payloads, now).await?;
    tx.commit().await?;
    state.jobs.notify_one();
    Ok(Json(json!({ "retried": retried })))
}

/// Deletes the failed documents of an import for good, with their files. Dead links are common in an old library.
/// These are the documents that `list_imports` counts as failed, so one in the Trash stays there.
async fn delete_import_failed(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let mut tx = db::change(&state, &user.id).await?;
    check_import(&mut tx, &user.id, id).await?;
    db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
    let files: Vec<Option<String>> = sqlx::query_scalar(
        "DELETE FROM documents WHERE import_id = $1 AND user_id = $2 AND status = 'failed' AND deleted_at IS NULL RETURNING file_path",
    )
    .bind(id)
    .bind(&user.id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let deleted = files.len();
    remove_files(&state, files).await;
    Ok(Json(json!({ "deleted": deleted })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdb::TestDb;
    use axum::http::Request;
    use tower::ServiceExt;

    struct Api {
        db: TestDb,
        state: AppState,
        token: String,
    }

    impl Api {
        /// A server whose owner is signed in.
        async fn new() -> Api {
            let db = TestDb::new().await;
            let state = crate::testdb::state(&db);
            db.run("UPDATE users SET email = 'owner@example.com', password_hash = '', name = 'Owner'").await;
            let token = auth::start_session(&mut *db.pool.acquire().await.unwrap(), &db.owner, "test").await.unwrap();
            Api { db, state, token }
        }

        async fn call(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
            let req = Request::builder().method(method).uri(path).header("content-type", "application/json");
            let req = req.header("authorization", format!("Bearer {}", self.token)).body(Body::from(body.to_string())).unwrap();
            let res = routes(&self.state).0.with_state(self.state.clone()).oneshot(req).await.unwrap();
            let status = res.status();
            let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
            (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
        }

        async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
            let (status, v) = self.call(method, path, body).await;
            assert_eq!(status, StatusCode::OK, "{method} {path}: {v}");
            v
        }

        async fn doc(&self, id: &str, title: &str, body: &str) {
            sqlx::query("INSERT INTO documents (user_id, id, title, saved_at, updated_at) VALUES (owner(), $1, $2, now(), now())")
                .bind(id)
                .bind(title)
                .execute(&self.db.pool)
                .await
                .unwrap();
            db::index_doc(&mut *self.db.pool.acquire().await.unwrap(), id, title, None, body).await.unwrap();
        }

        async fn search(&self, q: &str) -> String {
            let q: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
            let docs = self.ok("GET", &format!("/api/documents?q={q}"), json!(null)).await;
            let mut ids: Vec<&str> = docs.as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap()).collect();
            ids.sort();
            ids.join("")
        }
    }

    /// No format of today has feeds and links in one file, so this makes the plan by hand.
    #[tokio::test]
    async fn an_import_stores_its_feeds_first() {
        let t = Api::new().await;
        let mut parsed = import::parse(b"https://x.example.com/1\nhttps://x.example.com/2", "links.txt").unwrap();
        parsed.feeds.push(import::FeedItem { url: "https://x.example.com/feed".into(), title: None, folder: None });
        let plan = plan_import(&mut *t.db.pool.acquire().await.unwrap(), &t.db.owner, parsed).await.unwrap();
        let import = NewImport {
            user: t.db.owner.clone(),
            plan,
            filename: "f".into(),
            unread: "inbox".into(),
            allowed: vec![],
            entries: HashMap::new(),
            zip: None,
        };
        let done = store_import(t.state.clone(), import).await.unwrap();
        assert_eq!((done.feeds, done.links), (1, 2));
        let kinds: Vec<String> = sqlx::query_scalar("SELECT kind FROM jobs ORDER BY id").fetch_all(&t.db.pool).await.unwrap();
        assert_eq!(kinds, ["refresh_feed", "fetch_article", "fetch_article"]);
        assert_eq!(t.db.count("SELECT count(*) FROM imports WHERE feeds = 1 AND links = 2").await, 1);
    }

    /// A document that got the address of its original after the links of an import were compared with the library.
    #[tokio::test]
    async fn an_import_finds_both_addresses_of_a_late_document() {
        let t = Api::new().await;
        let parsed = import::parse(b"https://archive.ph/kEUja\nhttps://x.example.com/1\nhttps://x.example.com/2", "links.txt").unwrap();
        let plan = plan_import(&mut *t.db.pool.acquire().await.unwrap(), &t.db.owner, parsed).await.unwrap();
        t.doc("late", "Late", "").await;
        t.db.run("UPDATE documents SET url = 'https://x.example.com/1', url_key = url, read_from = 'https://archive.ph/kEUja'").await;
        let import = NewImport {
            user: t.db.owner.clone(),
            plan,
            filename: "f".into(),
            unread: "inbox".into(),
            allowed: vec![],
            entries: HashMap::new(),
            zip: None,
        };
        let done = store_import(t.state.clone(), import).await.unwrap();
        assert_eq!((done.links, done.late_links), (1, 2));
    }

    impl Drop for Api {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.state.data_dir);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_same_link_saved_many_times_at_once_is_one_document() {
        let api = Api::new().await;
        let body = || json!({ "url": "https://x.example.com/a", "tags": ["One", " one ", "two"] });
        let calls = futures_all((0..8).map(|_| api.ok("POST", "/api/documents", body()))).await;
        assert!(calls.iter().all(|d| d["id"] == calls[0]["id"] && d["tags"] == json!(["one", "two"])));
        assert_eq!(api.db.count("SELECT count(*) FROM documents").await, 1);
        assert_eq!(api.db.count("SELECT count(*) FROM jobs").await, 1);
    }

    /// Runs futures at the same time, without a new dependency.
    async fn futures_all<F: std::future::Future>(futures: impl Iterator<Item = F>) -> Vec<F::Output> {
        let mut futures: Vec<_> = futures.map(|f| (Box::pin(f), None)).collect();
        std::future::poll_fn(|cx| {
            let mut wait = false;
            for (f, out) in futures.iter_mut().filter(|(_, out)| out.is_none()) {
                match f.as_mut().poll(cx) {
                    std::task::Poll::Ready(v) => *out = Some(v),
                    std::task::Poll::Pending => wait = true,
                }
            }
            if wait {
                std::task::Poll::Pending
            } else {
                std::task::Poll::Ready(())
            }
        })
        .await;
        futures.into_iter().map(|(_, out)| out.unwrap()).collect()
    }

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

    #[tokio::test]
    async fn tags_of_a_highlight_follow_the_rules_for_tags_of_a_document() {
        let api = Api::new().await;
        api.doc("a", "a", "text").await;
        let sent = json!([" Two Words ", "two words", "b,c", "#c", "\u{1f600}", "", "  ", "n\0ul", "Ä", "x".repeat(600)]);
        let stored = json!(["#c", "b,c", "nul", "two words", "x".repeat(500), "ä", "\u{1f600}"]);
        let made =
            api.ok("POST", "/api/documents/a/highlights", json!({ "text": "t", "start_offset": 0, "end_offset": 1, "tags": sent })).await;
        assert_eq!(made["tags"], stored);
        let path = format!("/api/highlights/{}", made["id"].as_str().unwrap());
        // Another change leaves the tags as they are.
        assert_eq!(api.ok("PATCH", &path, json!({ "note": "n" })).await["tags"], stored);
        assert_eq!(api.ok("PATCH", &path, json!({ "tags": [] })).await["tags"], json!([]));
        let changed = api.ok("PATCH", &path, json!({ "tags": sent })).await;
        assert_eq!((&changed["tags"], &changed["note"]), (&stored, &json!("n")));
        // A document stores the same tags in the same way.
        assert_eq!(api.ok("PATCH", "/api/documents/a", json!({ "tags": sent })).await["tags"], stored);
    }

    #[tokio::test]
    async fn highlights_by_tag_and_the_tags_in_use() {
        let api = Api::new().await;
        for id in ["a", "b", "gone"] {
            api.doc(id, id, "text").await;
        }
        let mut ids = vec![];
        for (doc, text, tags) in [
            ("a", "1", json!(["idea", "x & y"])),
            ("b", "2", json!(["idea"])),
            ("b", "3", json!([])),
            ("gone", "4", json!(["idea", "lost"])),
        ] {
            let made = api
                .ok(
                    "POST",
                    &format!("/api/documents/{doc}/highlights"),
                    json!({ "text": text, "start_offset": 0, "end_offset": 1, "tags": tags }),
                )
                .await;
            ids.push(made["id"].as_str().unwrap().to_string());
        }
        api.ok("DELETE", "/api/documents/gone", json!(null)).await;
        let api = &api;
        let texts = async |query: &str| {
            let found = api.ok("GET", &format!("/api/highlights{query}"), json!(null)).await;
            let mut texts: Vec<String> = found.as_array().unwrap().iter().map(|h| h["text"].as_str().unwrap().to_string()).collect();
            texts.sort();
            texts.concat()
        };
        let tags = async || api.ok("GET", "/api/highlights/tags", json!(null)).await;
        assert_eq!(tags().await, json!([{ "name": "idea", "count": 2 }, { "name": "x & y", "count": 1 }]));
        for (query, expected) in
            [("", "123"), ("?tag=idea", "12"), ("?tag=x%20%26%20y", "1"), ("?tag=ide", ""), ("?tag=lost", ""), ("?tag=%00", "")]
        {
            assert_eq!(texts(query).await, expected, "{query}");
        }

        // The filter comes before the limit of the list: this highlight is older than 500 others.
        api.db
            .run(
                "INSERT INTO highlights (id, doc_id, text, tags, start_offset, end_offset, created_at, updated_at)
            SELECT 'n' || n, 'a', 'n', '{}', 0, 1, now() + interval '1 minute', now() FROM generate_series(1, 500) n",
            )
            .await;
        assert_eq!((texts("").await, texts("?tag=x%20%26%20y").await), ("n".repeat(500), "1".into()));

        // The tag is gone with its last highlight.
        api.ok("PATCH", &format!("/api/highlights/{}", ids[0]), json!({ "tags": ["idea"] })).await;
        assert_eq!((tags().await, texts("?tag=x%20%26%20y").await), (json!([{ "name": "idea", "count": 2 }]), String::new()));
    }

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

    #[tokio::test]
    async fn an_import_cuts_the_long_name_of_a_folder() {
        let s = crate::testdb::TestServer::new(TestDb::new().await);
        let token = s.session(&s.db.user("a").await).await;
        let opml = format!(
            r#"<opml version="2.0"><body><outline text="{}"><outline type="rss" text="F" xmlUrl="https://x.example.com/rss"/></outline></body></opml>"#,
            "x".repeat(150)
        );
        let form = crate::testdb::Send::Form(vec![("file", Some("f.opml"), opml)]);
        assert_eq!(s.send(Some(&token), "POST", "/api/import", form).await.0, 200);
        assert_eq!(s.db.count("SELECT count(*) FROM feeds WHERE length(folder) = 100").await, 1);
    }

    #[tokio::test]
    async fn views_and_settings() {
        let api = Api::new().await;
        db::prepare(&api.db.pool).await.unwrap();
        // A second start does not add the built-in views again.
        db::prepare(&api.db.pool).await.unwrap();
        api.doc("a", "Rust", "").await;
        let made = api.ok("POST", "/api/views", json!({ "name": "R", "query": "rust", "show_count": true, "icon": "" })).await;
        let views = made["views"].as_array().unwrap();
        assert_eq!(views.len(), 5);
        assert_eq!((&views[4]["name"], &views[4]["count"], &views[4]["icon"]), (&json!("R"), &json!(1), &Value::Null));
        let path = format!("/api/views/{}", made["id"].as_str().unwrap());
        // A change that is not valid changes nothing.
        let (status, _) = api.call("PATCH", &path, json!({ "name": "S", "split": "nowhere" })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(api.ok("PATCH", &path, json!({ "pinned": false })).await[4]["name"], "R");
        assert_eq!(api.ok("GET", "/api/settings", json!(null)).await, json!({}));
        let settings = json!({ "font": "serif", "lineHeight": 1.7, "nested": { "a": [1, null] } });
        api.ok("PUT", "/api/settings", settings.clone()).await;
        assert_eq!(api.ok("GET", "/api/settings", json!(null)).await, settings);
        assert_eq!(api.call("PUT", "/api/settings", json!({ "a": "\0" })).await.0, StatusCode::BAD_REQUEST);
        // As JavaScript counts, and each line end is one character. A mistake in the template is no reason to refuse it.
        for (template, status) in [
            ("a\r\n".repeat(4000), StatusCode::OK),
            ("\u{1f600}".repeat(4000), StatusCode::OK),
            ("{{".into(), StatusCode::OK),
            ("a".repeat(8001), StatusCode::BAD_REQUEST),
            ("\u{1f600}".repeat(4001), StatusCode::BAD_REQUEST),
        ] {
            let (got, answer) = api.call("PUT", "/api/settings", json!({ "notebookTemplate": template })).await;
            assert_eq!(got, status, "{answer}");
            if status != StatusCode::OK {
                assert_eq!(answer["error"], "The template for a notebook is longer than 8000 characters.");
            }
        }
        for other in [json!([1]), json!("text"), json!({ "notebookTemplate": 5 })] {
            api.ok("PUT", "/api/settings", other).await;
        }
    }

    #[tokio::test]
    async fn the_order_of_views() {
        let api = Api::new().await;
        // Two views in the same place, and a gap, as an import of an old library can leave them.
        api.db.run("DELETE FROM views").await;
        api.db
            .run(
                "INSERT INTO views (id, name, query, position, created_at, user_id)
                 SELECT v.id, v.id, '', v.position, '2026-01-01', owner() FROM (VALUES ('a', 1), ('b', 1), ('c', 5), ('d', 9)) v (id, position)",
            )
            .await;
        api.db.user("other").await;
        api.db.run("INSERT INTO views (id, name, query, position, created_at, user_id) VALUES ('x', 'x', '', 7, now(), 'other')").await;
        let names = |views: &Value| views.as_array().unwrap().iter().map(|v| v["name"].as_str().unwrap()).collect::<String>();
        let order = |ids: Value| api.call("POST", "/api/views/order", json!({ "ids": ids }));

        let (status, views) = order(json!(["d", "b", "a", "c"])).await;
        assert_eq!((status, names(&views).as_str()), (StatusCode::OK, "dbac"));
        assert_eq!(api.ok("GET", "/api/views", json!(null)).await, views);
        assert_eq!(api.db.count("SELECT count(*) FROM views WHERE user_id = owner() AND position = strpos('dbac', id)").await, 4);
        // Views that are not listed keep their order and come after the others.
        assert_eq!(names(&order(json!(["c", "b"])).await.1), "cbda");
        // An empty list changes nothing.
        let (status, views) = order(json!([])).await;
        assert_eq!((status, names(&views).as_str()), (StatusCode::OK, "cbda"));

        // A repeated id changes nothing, also when it is not a view.
        for ids in [json!(["a", "b", "a"]), json!(["a", "nothing", "nothing"])] {
            assert_eq!(order(ids).await, (StatusCode::BAD_REQUEST, json!({ "error": "A view is in the list twice." })));
        }
        assert_eq!(api.ok("GET", "/api/views", json!(null)).await, views);
        // The view of another user and one that is gone are skipped, and the rest of the list counts.
        assert_eq!(order(json!(["x", "nothing"])).await, (StatusCode::OK, views));
        assert_eq!(api.db.count("SELECT count(*) FROM views WHERE user_id = owner() AND position = strpos('cbda', id)").await, 4);
        assert_eq!(names(&order(json!(["nothing", "a", "x", "c"])).await.1), "acbd");
        assert_eq!(names(&order(json!(["c", "b", "d", "a"])).await.1), "cbda");
        assert_eq!(api.db.count("SELECT count(*) FROM views WHERE id = 'x' AND position = 7 AND user_id = 'other'").await, 1);

        // A new view goes to the end, and a view that is not pinned keeps its place.
        assert_eq!(names(&api.ok("POST", "/api/views", json!({ "name": "e", "query": "tag:x" })).await["views"]), "cbdae");
        assert_eq!(names(&api.ok("PATCH", "/api/views/b", json!({ "pinned": false })).await), "cbdae");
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
