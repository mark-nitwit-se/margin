//! Public links: anyone with the link of a document reads the highlights and the notes of its user, without a sign-in.
//!
//! The page is `/s/<secret>`. It shows what `Shared` has and nothing else: never the text of the article, a file, a name of
//! a user, an id, or when somebody read something. A new field there is a decision, see `docs/DECISIONS.md`.
//!
//! The server makes the page as plain HTML. There is no script on it, and its `Content-Security-Policy` allows none, because
//! it is on the same origin as the app, where the session of a user is. Every text goes through `escape`.
//!
//! The database has only the hash of the secret. Never log a link, a secret, or the path of a request to `/s/`.
//!
//! A link works while its row is there, its document is not in the Trash, and its user can sign in. All of that is checked
//! for each request, so a document that comes back from the Trash has its link again. A link that does not work gets the
//! same answer whatever the reason.
//!
//! The title and the address of a saved page can have a secret in them, such as `?token=…`. `title_of` and `link` decide what
//! of them the page shows, and `preview` tells the user the same before there is a link.

use crate::auth::{self, Client, User, UserId};
use crate::error::{ApiResult, AppError};
use crate::{api, api::HL_ORDER, db, AppState};
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderName, HeaderValue, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{json, Value};
use sqlx::{AssertSqlSafe, FromRow, PgConnection, Row};
use std::fmt::Write;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

// ---------------------------------------------------------------- for the user

/// What the page shows, or would show, as the title and as the address of the original. `link` is null if it is left out.
pub async fn preview(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let sql = "SELECT d.title, d.url, s.created_at AS shared_at FROM documents d LEFT JOIN shares s ON s.doc_id = d.id AND s.user_id = d.user_id WHERE d.id = $1 AND d.user_id = $2";
    let row = sqlx::query(sql).bind(&id).bind(&user.id).fetch_one(&state.db).await?;
    let (title, url): (String, Option<String>) = (row.try_get("title")?, row.try_get("url")?);
    let link = url.as_deref().and_then(link);
    Ok(Json(json!({ "shared_at": api::time(&row, "shared_at")?, "title": title_of(&title, url.as_deref()), "link": link })))
}

/// How many of these documents have a link.
pub async fn among(conn: &mut PgConnection, user: &UserId, ids: &[String]) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM shares WHERE doc_id = ANY ($1) AND user_id = $2").bind(ids).bind(user).fetch_one(conn).await
}

/// Makes the link of a document. One that is there stops. This is the only answer that ever has the secret in it.
pub async fn create(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Response> {
    let mut tx = db::change(&state, &user.id).await?;
    api::lock_doc(&mut tx, &user.id, &id).await?;
    let trashed: bool = sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM documents WHERE id = $1 AND user_id = $2")
        .bind(&id)
        .bind(&user.id)
        .fetch_one(&mut *tx)
        .await?;
    if trashed {
        return Err(AppError::conflict("This document is in the Trash. Restore it first."));
    }
    let secret = auth::new_token();
    sqlx::query(
        "INSERT INTO shares (user_id, doc_id, token_hash, created_at) VALUES ($1, $2, $3, $4)
         ON CONFLICT (doc_id) DO UPDATE SET token_hash = excluded.token_hash, created_at = excluded.created_at",
    )
    .bind(&user.id)
    .bind(&id)
    .bind(auth::hash_token(&secret))
    .bind(db::now())
    .execute(&mut *tx)
    .await?;
    let doc = api::load_doc(&mut tx, &user.id, &id, false).await?;
    tx.commit().await?;
    let answer = Json(json!({ "path": format!("/s/{secret}"), "document": doc }));
    Ok(([(header::CACHE_CONTROL, "no-store")], answer).into_response())
}

/// Turns the link of a document off, also in the Trash. It is no mistake if there is none.
pub async fn delete(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let mut tx = db::change(&state, &user.id).await?;
    api::lock_doc(&mut tx, &user.id, &id).await?;
    sqlx::query("DELETE FROM shares WHERE doc_id = $1 AND user_id = $2").bind(&id).bind(&user.id).execute(&mut *tx).await?;
    let doc = api::load_doc(&mut tx, &user.id, &id, false).await?;
    tx.commit().await?;
    Ok(Json(json!({ "document": doc })))
}

// ---------------------------------------------------------------- for everyone

/// How many pages are read and made at the same time. Strangers ask for them, and the rest of the database connections must
/// stay for the users who are signed in.
const AT_ONCE: usize = 4;
/// How long a request waits for its turn.
const PATIENCE: Duration = Duration::from_secs(3);
/// What one page shows at most.
const MOST_HIGHLIGHTS: i64 = 2000;
/// The same in bytes, for the text, the notes and the tags together.
const MOST_BYTES: i64 = 2 * 1024 * 1024;

/// The turns of `AppState::shared_pages`.
pub fn turns() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(AT_ONCE))
}

/// The routes of the page. They are not under `/api`, so they are not in `api::routes`: no gate, no CORS. Everything under
/// `/s` is here, so that the web app never answers such an address.
pub fn page() -> Router<AppState> {
    Router::new().route("/s", get(show)).route("/s/", get(show)).route("/s/{*secret}", get(show)).layer(middleware::from_fn(headers))
}

/// Every answer under `/s` has these, also an error.
async fn headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (HeaderName::from_static("x-robots-tag"), "noindex, nofollow"),
        // No window and no page of another site gets hold of this one.
        (HeaderName::from_static("cross-origin-opener-policy"), "same-origin"),
        (HeaderName::from_static("cross-origin-resource-policy"), "same-origin"),
    ] {
        res.headers_mut().insert(name, HeaderValue::from_static(value));
    }
    res
}

async fn show(State(state): State<AppState>, client: Client, uri: Uri) -> Response {
    // As it came: a path that cannot be decoded is only one more secret that does not exist.
    let secret = uri.path().strip_prefix("/s/").unwrap_or_default();
    let (status, title, body) = match read(&state, &client, secret).await {
        Ok((title, body)) => (StatusCode::OK, title, body),
        Err(AppError(status, message)) => {
            let (title, message) = match status {
                StatusCode::NOT_FOUND => ("This link does not work", "It was turned off, or the address is not complete."),
                StatusCode::TOO_MANY_REQUESTS => ("Too many attempts", message.as_str()),
                _ => ("This page cannot be shown now", "Try again in a moment."),
            };
            (status, title.to_string(), format!("<h1>{}</h1>\n<p class=\"by\">{}</p>\n", escape(title), escape(message)))
        }
    };
    // The one style of the page is allowed by a number that is new each time, so a style in a text would not count either.
    let nonce = auth::new_token();
    let policy = format!("default-src 'none'; style-src 'nonce-{nonce}'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'");
    let html = format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"robots\" content=\"noindex, nofollow\">\n<meta name=\"color-scheme\" content=\"dark light\">\n<title>{}</title>\n<style nonce=\"{nonce}\">\n{STYLE}</style>\n</head>\n\
         <body>\n<main>\n{body}<footer>Shared with Margin</footer>\n</main>\n</body>\n</html>\n",
        escape(&title)
    );
    (status, [(header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()), (header::CONTENT_SECURITY_POLICY, policy)], html)
        .into_response()
}

/// All that the page can show.
struct Shared {
    title: String,
    author: Option<String>,
    site_name: Option<String>,
    url: Option<String>,
    published: Option<NaiveDate>,
    note: Option<String>,
    tags: Vec<String>,
    highlights: Vec<SharedHighlight>,
    /// There are more highlights than these.
    more: bool,
}

#[derive(FromRow)]
struct SharedHighlight {
    text: String,
    note: Option<String>,
    color: String,
    tags: Vec<String>,
    /// The page of a PDF.
    page: Option<i64>,
    /// A highlight of an image. The page does not show the image, and not its address or its description.
    image: bool,
    /// Over `MOST_BYTES`. Its text is not here.
    over: bool,
}

#[derive(FromRow)]
struct SharedDocument {
    id: String,
    user_id: auth::UserId,
    title: String,
    author: Option<String>,
    site_name: Option<String>,
    url: Option<String>,
    published_at: Option<String>,
    published_time: Option<DateTime<Utc>>,
    note: Option<String>,
    tags: Vec<String>,
}

/// Finds the document of a secret, and gives the title and the body of its page. A link that works always gets its page, however
/// many wrong ones came from the same address: many people can be behind one. So only what was not found counts and is refused.
async fn read(state: &AppState, client: &Client, secret: &str) -> ApiResult<(String, String)> {
    let busy = || AppError(StatusCode::SERVICE_UNAVAILABLE, "busy".into());
    // Until the page is made. It goes back also when the request is dropped.
    let _turn = tokio::time::timeout(PATIENCE, state.shared_pages.acquire()).await.map_err(|_| busy())?.map_err(|_| busy())?;
    let mut conn = state.db.acquire().await?;
    // One way for every secret that does not work: a hash and a look in the index, whatever it looks like.
    let doc: Option<SharedDocument> = sqlx::query_as(
        "SELECT d.id, d.user_id, d.title, d.author, d.site_name, d.url, d.published_at, d.published_time, d.note,
            ARRAY(SELECT name FROM doc_tags t WHERE t.doc_id = d.id ORDER BY name COLLATE \"C\") AS tags
         FROM shares s JOIN documents d ON d.id = s.doc_id AND d.user_id = s.user_id JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = $1 AND d.deleted_at IS NULL AND u.disabled_at IS NULL AND u.email IS NOT NULL",
    )
    .bind(auth::hash_token(secret))
    .fetch_optional(&mut *conn)
    .await?;
    let Some(doc) = doc else {
        state.auth.attempt(&auth::SHARED, &client.0)?;
        return Err(AppError::not_found());
    };
    // The texts after the limit are never read: the database knows their size without them. One row more says that there are more.
    let sql = format!(
        "SELECT CASE WHEN over THEN '' ELSE text END AS text, CASE WHEN NOT over THEN note END AS note, color,
            CASE WHEN over THEN '{{}}' ELSE tags END AS tags, page, image, over
         FROM (SELECT *, sum(size) OVER (ORDER BY n) > $4 AS over
            FROM (SELECT h.text, h.note, h.color, h.tags, coalesce(h.page, h.text_page)::bigint AS page, h.image IS NOT NULL AS image,
                    octet_length(h.text) + coalesce(octet_length(h.note), 0) + octet_length(array_to_string(h.tags, '')) AS size,
                    row_number() OVER (ORDER BY {HL_ORDER}) AS n
                FROM highlights h JOIN documents d ON d.id = h.doc_id WHERE d.id = $1 AND d.user_id = $2 ORDER BY n LIMIT $3) first) counted
         ORDER BY n"
    );
    let mut highlights: Vec<SharedHighlight> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(&doc.id)
        .bind(&doc.user_id)
        .bind(MOST_HIGHLIGHTS + 1)
        .bind(MOST_BYTES)
        .fetch_all(&mut *conn)
        .await?;
    drop(conn);
    let found = highlights.len();
    highlights.truncate(MOST_HIGHLIGHTS as usize);
    highlights.retain(|h| !h.over);
    // The day as the page or the feed wrote it, because the time in UTC can be on the day before.
    let written = doc.published_at.as_deref().and_then(|p| p.get(..10)).and_then(|day| NaiveDate::parse_from_str(day, "%Y-%m-%d").ok());
    let shared = Shared {
        title: title_of(&doc.title, doc.url.as_deref()),
        author: some_text(doc.author),
        site_name: some_text(doc.site_name),
        url: doc.url.as_deref().and_then(link),
        published: written.or(doc.published_time.map(|t| t.date_naive())),
        note: some_text(doc.note),
        tags: doc.tags,
        more: highlights.len() < found,
        highlights,
    };
    let body = shared.html();
    Ok((shared.title, body))
}

fn some_text(text: Option<String>) -> Option<String> {
    text.filter(|t| !t.trim().is_empty())
}

/// The title for the page. A page without a title has its address as the title, and that can have a secret in it: then only the
/// name of its site shows.
fn title_of(title: &str, url: Option<&str>) -> String {
    let title = title.trim();
    let web = |text: &str| url::Url::parse(text).ok().filter(|u| matches!(u.scheme(), "http" | "https"));
    let bare = |text: &str| text.trim().split_once("://").map_or(text.trim(), |(_, rest)| rest).to_string();
    let same = url.is_some_and(|url| bare(url) == bare(title));
    let looks_like_one = ["http://", "https://"].iter().any(|s| title.get(..s.len()).is_some_and(|t| t.eq_ignore_ascii_case(s)));
    if !title.is_empty() && !same && !looks_like_one && web(title).is_none() {
        return title.to_string();
    }
    let host = web(title).or_else(|| url.and_then(|u| web(u.trim())).filter(|_| same));
    host.and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| "Untitled".into())
}

/// The address of the original for a link: only http and https, without a user name or a password in it, and without a fragment
/// that is no page of its own (as in `address::key`). Nothing at all if a part of it has the name of a secret: without that part
/// the address could be of no use, and with it the page would give the secret away.
fn link(url: &str) -> Option<String> {
    let mut url = url::Url::parse(url.trim()).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
    if has_secret(&url[url::Position::BeforePath..], 0) {
        return None;
    }
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    if !url.fragment().is_some_and(|f| f.starts_with(['/', '!'])) {
        url.set_fragment(None);
    }
    Some(url.into())
}

/// If this part of an address has a `name=value` where the name is that of a secret: in the query, in the fragment, in a path
/// such as `/a;jsessionid=1`, or in an address that is itself a value (`?next=https%3A%2F%2F…%3Ftoken%3D…`).
fn has_secret(text: &str, depth: usize) -> bool {
    text.split(['&', ';', '?', '#', '/']).filter(|part| part.contains('=')).any(|part| {
        // This also takes the percent signs away.
        url::form_urlencoded::parse(part.as_bytes()).any(|(name, value)| is_secret(&name) || (depth < 4 && has_secret(&value, depth + 1)))
    })
}

/// The names of parameters that let somebody in. `Expires` is not here, because it is never alone: a signature is with it.
fn is_secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase().replace('-', "_");
    // `user[token]`, `!key`.
    let name = name.trim_matches(|c: char| !c.is_alphanumeric());
    const NAMES: [&str; 14] =
        ["key", "apikey", "sig", "signature", "auth", "authorization", "code", "password", "passwd", "pwd", "pass", "sid", "jwt", "otp"];
    const ENDS: [&str; 7] = ["token", "_key", "_sig", "signature", "password", "sessid", "sessionid"];
    const STARTS: [&str; 3] = ["session", "x_amz_", "x_goog_"];
    NAMES.contains(&name) || ENDS.iter().any(|e| name.ends_with(e)) || STARTS.iter().any(|s| name.starts_with(s)) || name.contains("secret")
}

/// Makes a text safe between tags and in an attribute with double quotes. The only way for a text to get on the page.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// 2000 as `2,000`. A page never shows a million.
fn thousands(n: usize) -> String {
    if n < 1000 {
        return n.to_string();
    }
    format!("{},{:03}", n / 1000, n % 1000)
}

fn tag_list(tags: &[String]) -> String {
    if tags.is_empty() {
        return String::new();
    }
    let tags: String = tags.iter().map(|t| format!("<li dir=\"auto\">{}</li>", escape(t))).collect();
    format!("<ul class=\"tags\" aria-label=\"Tags\">{tags}</ul>\n")
}

impl Shared {
    fn html(&self) -> String {
        let mut out = String::new();
        // Writing to a String does not fail.
        let _ = writeln!(out, "<header>\n<h1 dir=\"auto\">{}</h1>", escape(&self.title));
        let author = self.author.as_deref().map(|a| format!("by {a}"));
        let day = self.published.map(|d| d.format("%-d %B %Y").to_string());
        let by: Vec<String> = [author, self.site_name.clone(), day].iter().flatten().map(|t| escape(t)).collect();
        if !by.is_empty() {
            let _ = writeln!(out, "<p class=\"by\" dir=\"auto\">{}</p>", by.join(" · "));
        }
        if let Some(url) = &self.url {
            let _ = writeln!(out, "<p><a href=\"{}\" rel=\"noopener noreferrer nofollow\">Read the original</a></p>", escape(url));
        }
        out.push_str(&tag_list(&self.tags));
        out.push_str("</header>\n");
        if let Some(note) = &self.note {
            let _ =
                writeln!(out, "<section class=\"about\">\n<h2>Note</h2>\n<p class=\"note\" dir=\"auto\">{}</p>\n</section>", escape(note));
        }
        out.push_str("<section>\n<h2>Highlights</h2>\n");
        if self.highlights.is_empty() && !self.more {
            out.push_str("<p class=\"by\">There are no highlights yet.</p>\n");
        }
        for h in &self.highlights {
            // Anything else, from an old import, is yellow as in the app.
            let color = match h.color.as_str() {
                c @ ("green" | "blue" | "pink") => c,
                _ => "yellow",
            };
            let _ = writeln!(out, "<article class=\"{color}\">");
            let _ = match h.image {
                true => writeln!(out, "<p class=\"image\">Image</p>"),
                false => writeln!(out, "<blockquote dir=\"auto\">{}</blockquote>", escape(&h.text)),
            };
            if let Some(note) = h.note.as_ref().filter(|n| !n.trim().is_empty()) {
                let _ = writeln!(out, "<p class=\"note\" dir=\"auto\">{}</p>", escape(note));
            }
            out.push_str(&tag_list(&h.tags));
            if let Some(page) = h.page {
                let _ = writeln!(out, "<p class=\"page\">p. {page}</p>");
            }
            out.push_str("</article>\n");
        }
        if self.more {
            let text = match self.highlights.len() {
                0 => "The highlights are too long to show here.".to_string(),
                1 => "Only the first highlight is shown.".to_string(),
                n => format!("Only the first {} highlights are shown.", thousands(n)),
            };
            let _ = writeln!(out, "<p class=\"by\">{text}</p>");
        }
        out.push_str("</section>\n");
        out
    }
}

/// The colours are copies of the tokens in `app/src/app.css` (dark, then light): `--bg`, `--strong`, `--quote`, `--text`,
/// `--muted`, `--article-link`, `--border`, `--tint`, `--detail`, and the colours of the highlights. Change both together.
const STYLE: &str = include_str!("shared.css");

#[cfg(test)]
#[path = "shares_tests.rs"]
mod tests;
