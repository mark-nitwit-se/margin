//! "Fetch again": a new version of an article that is saved already.
//!
//! A saved document is never parsed again, because highlights are offsets into its text. This is an exception that the user asks for and
//! confirms. The page is read as for a first save, but the result waits in `refetches` and changes nothing. The user looks at it, and
//! keeps it or stays with the old text. The client finds the new place of each highlight by its words (`movemarks.ts`), because only a
//! browser counts the offsets of an article, and `keep` stores the text and the places in one transaction.
//!
//! The document is `ready` all the time. A fetch that fails is an `error` of the new version, never of the document.

use crate::auth::{User, UserId};
use crate::documents::{load_doc, lock_doc, Doc};
use crate::error::{ApiResult, AppError};
use crate::full_text::is_text;
use crate::highlights::check_range;
use crate::jobs::{self, Job, JobError, JobKind, JobResult};
use crate::text::{self, Becomes, Found, Metadata, NewText, Progress, ReadFrom};
use crate::{db, images, parser, AppState};
use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use std::collections::HashMap;

/// Asks for a new version. One that is there already, or that failed, goes away.
pub(crate) async fn start(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Doc>> {
    let mut tx = db::change(&state, &user.id).await?;
    let status = lock_doc(&mut tx, &user.id, &id).await?;
    let (category, web, deleted, now): (String, bool, bool, Option<String>) = sqlx::query_as(
        "SELECT category, coalesce(url ~* '^https?://', FALSE), deleted_at IS NOT NULL,
            (SELECT r.state FROM refetches r WHERE r.doc_id = d.id AND r.user_id = d.user_id)
         FROM documents d WHERE id = $1 AND user_id = $2",
    )
    .bind(&id)
    .bind(&user.id)
    .fetch_one(&mut *tx)
    .await?;
    let refused = if deleted {
        Some("This article is in the Trash. Restore it first.")
    } else if category != "article" {
        Some("Only an article can be fetched again.")
    } else if status != "ready" {
        Some("This article has no text yet, so there is nothing to fetch again.")
    } else if !web {
        Some("This article has no web address to fetch again.")
    } else if now.as_deref() == Some("pending") {
        Some("Margin is fetching this page already.")
    } else {
        None
    };
    if let Some(why) = refused {
        return Err(AppError::bad_request(why));
    }
    let version = uuid::Uuid::new_v4().to_string();
    delete(&mut tx, &user.id, &id).await?;
    sqlx::query("INSERT INTO refetches (doc_id, user_id, id, state, asked_at) VALUES ($1, $2, $3, 'pending', $4)")
        .bind(&id)
        .bind(&user.id)
        .bind(&version)
        .bind(db::now())
        .execute(&mut *tx)
        .await?;
    jobs::enqueue(&mut tx, &user.id, JobKind::FetchAgain, &id, Some(&jobs::version_payload(&version)), Utc::now()).await?;
    let doc = load_doc(&mut tx, &user.id, &id, false).await?;
    tx.commit().await?;
    state.jobs.notify_one();
    Ok(Json(doc))
}

async fn delete(conn: &mut PgConnection, user: &UserId, doc: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM refetches WHERE doc_id = $1 AND user_id = $2").bind(doc).bind(user).execute(conn).await?;
    Ok(())
}

/// The new version as a client sees it.
#[derive(Serialize)]
pub(crate) struct Version {
    /// `keep` wants it back.
    id: String,
    /// pending | ready | failed
    state: String,
    error: Option<String>,
    /// Exactly the HTML that `keep` stores, so offsets into it are right. Only of a version that is ready.
    content_html: Option<String>,
    word_count: i64,
    title: Option<String>,
    author: Option<String>,
    site_name: Option<String>,
    fetched_at: Option<String>,
}

/// The HTML of a version, sanitised again. That gives the type that `text::replace` takes without a second way to make one, and the
/// answer to a client goes through the same function, so both have the same text.
async fn safe(html: String) -> ApiResult<parser::SafeHtml> {
    let work = tokio::task::spawn_blocking(move || parser::sanitize(&html));
    Ok(work.await.map_err(|e| anyhow::anyhow!("a new version could not be read: {e}"))?)
}

pub(crate) async fn read(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Version>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: String,
        state: String,
        error: Option<String>,
        html: Option<String>,
        word_count: i64,
        title: Option<String>,
        author: Option<String>,
        site_name: Option<String>,
        fetched_at: Option<DateTime<Utc>>,
    }
    let row: Row = sqlx::query_as(
        "SELECT id, state, error, html, word_count, title, author, site_name, fetched_at FROM refetches WHERE doc_id = $1 AND user_id = $2",
    )
    .bind(&id)
    .bind(&user.id)
    .fetch_one(&state.db)
    .await?;
    let content_html = match row.html {
        Some(html) => Some(safe(html).await?.to_string()),
        None => None,
    };
    Ok(Json(Version {
        id: row.id,
        state: row.state,
        error: row.error,
        content_html,
        word_count: row.word_count,
        title: row.title,
        author: row.author,
        site_name: row.site_name,
        fetched_at: row.fetched_at.map(db::ts),
    }))
}

#[derive(Deserialize)]
pub(crate) struct DiscardParams {
    /// The `id` of the version that the client showed. If there is another one now, it stays: the user never saw it. Without this, what is
    /// there goes away, such as a fetch that still runs or that failed.
    version: Option<String>,
}

/// Stays with the old text. This also takes away a version that failed, and one that is still being fetched: its job then finds nothing
/// to do. Without a version there is nothing to change, and that is no error, because another device can have been first.
pub(crate) async fn discard(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Query(p): Query<DiscardParams>,
) -> ApiResult<Json<Doc>> {
    let mut tx = db::change(&state, &user.id).await?;
    lock_doc(&mut tx, &user.id, &id).await?;
    if let Some(shown) = p.version {
        let other: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM refetches WHERE doc_id = $1 AND user_id = $2 AND id != $3)")
            .bind(&id)
            .bind(&user.id)
            .bind(db::clean(shown))
            .fetch_one(&mut *tx)
            .await?;
        if other {
            return Err(other_version());
        }
    }
    delete(&mut tx, &user.id, &id).await?;
    let doc = load_doc(&mut tx, &user.id, &id, false).await?;
    tx.commit().await?;
    Ok(Json(doc))
}

#[derive(Deserialize)]
pub(crate) struct KeepBody {
    /// The `id` of the version that the client showed.
    version: String,
    /// Every highlight of the document, with its place in the new text.
    highlights: Vec<Place>,
}

#[derive(Deserialize)]
struct Place {
    id: String,
    /// The range in the old text that the client started from.
    from_start: i64,
    from_end: i64,
    start_offset: i64,
    end_offset: i64,
    /// The words at the new place. White space can differ from the old ones. The description of an image stays as it is.
    text: String,
}

fn other_version() -> AppError {
    AppError::bad_request("This new version is not there any more. Look at the article again.")
}

/// Puts the new version in the place of the text, with the highlights at their new places.
pub(crate) async fn keep(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<KeepBody>,
) -> ApiResult<Json<Doc>> {
    // A version never changes under its id, so the slow work can come before the turn of the user. The transaction looks again.
    let html: Option<Option<String>> = sqlx::query_scalar(
        "SELECT r.html FROM documents d LEFT JOIN refetches r ON r.doc_id = d.id AND r.user_id = d.user_id AND r.id = $3 AND r.state = 'ready'
         WHERE d.id = $1 AND d.user_id = $2",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(db::clean(body.version.as_str()))
    .fetch_optional(&state.db)
    .await?;
    let html = html.ok_or_else(AppError::not_found)?.ok_or_else(other_version)?;
    let html = safe(html).await?;
    let work = tokio::task::spawn_blocking(move || (parser::html_to_text(&html), images::addresses(&html), html));
    let (words, addresses, html) = work.await.map_err(|e| anyhow::anyhow!("a new version could not be read: {e}"))?;

    let mut tx = db::change(&state, &user.id).await?;
    let status = lock_doc(&mut tx, &user.id, &id).await?;
    let allowed: bool =
        sqlx::query_scalar("SELECT category = 'article' AND deleted_at IS NULL FROM documents WHERE id = $1 AND user_id = $2")
            .bind(&id)
            .bind(&user.id)
            .fetch_one(&mut *tx)
            .await?;
    if !allowed || status != "ready" {
        return Err(AppError::bad_request("This document cannot get a new version now."));
    }
    type Row = (Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>);
    let found: Option<Row> = sqlx::query_as(
        "SELECT title, author, site_name, excerpt, image_url, published_at FROM refetches
         WHERE doc_id = $1 AND user_id = $2 AND id = $3 AND state = 'ready'",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(db::clean(body.version.as_str()))
    .fetch_optional(&mut *tx)
    .await?;
    let (title, author, site_name, excerpt, image_url, published_at) = found.ok_or_else(other_version)?;
    move_highlights(&mut tx, &user.id, &id, body.highlights).await?;
    let new = NewText {
        html,
        text: words,
        from_token: false,
        // It was read from the address of the document, also if the old text was from a web archive.
        read_from: ReadFrom::Clear,
        progress: Progress::Reset,
        becomes: Becomes::Unchanged,
        metadata: Metadata {
            title: Found::OrOld(title),
            author: Found::OrOld(author),
            site_name: Found::OrOld(site_name),
            excerpt: Found::OrOld(excerpt),
            image_url: Found::OrOld(image_url),
            // `OrOld` would leave `published_time` as it was.
            published_at: published_at.map_or(Found::Leave, |at| Found::Set(Some(at))),
        },
    };
    text::replace(&mut tx, &user.id, &id, new).await?;
    delete(&mut tx, &user.id, &id).await?;
    images::forget_others(&mut tx, &user.id, &id, addresses).await?;
    // After everything that gives the content a number. All of them get the same one in this transaction.
    sqlx::query("UPDATE documents SET replaced_rev = content_rev WHERE id = $1 AND user_id = $2")
        .bind(&id)
        .bind(&user.id)
        .execute(&mut *tx)
        .await?;
    jobs::enqueue_images_of_new_text(&mut tx, &user.id, &id, jobs::PRIORITY_IMAGES, Utc::now()).await?;
    let doc = load_doc(&mut tx, &user.id, &id, true).await?;
    tx.commit().await?;
    state.jobs.notify_one();
    Ok(Json(doc))
}

/// Stores the new places. The list must have exactly the highlights that the document has now, each with the range that it has now: one that
/// is missing would stay at a wrong place, and another device can have made, deleted or extended one since the client looked. A note or a
/// colour says nothing about the place. The document must be locked.
async fn move_highlights(conn: &mut PgConnection, user: &UserId, doc: &str, places: Vec<Place>) -> ApiResult<()> {
    let now: Vec<(String, bool, i64, i64)> = sqlx::query_as(
        "SELECT h.id, h.image IS NOT NULL, h.start_offset, h.end_offset FROM highlights h JOIN documents d ON d.id = h.doc_id WHERE h.doc_id = $1 AND d.user_id = $2",
    )
    .bind(doc)
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    let sent = places.len();
    let mut places: HashMap<String, Place> = places.into_iter().map(|p| (p.id.clone(), p)).collect();
    let is_known =
        |(id, _, start, end): &(String, bool, i64, i64)| places.get(id).is_some_and(|p| (p.from_start, p.from_end) == (*start, *end));
    if sent != now.len() || places.len() != now.len() || !now.iter().all(is_known) {
        return Err(AppError::bad_request("The highlights of this article have changed in the meantime. Try again."));
    }
    for (id, image, ..) in now {
        let Some(place) = places.remove(&id) else { continue };
        if !image {
            check_range(place.start_offset, place.end_offset, &place.text)?;
        } else if place.start_offset < 0 || place.start_offset != place.end_offset {
            return Err(AppError::bad_request("a highlight of an image has no text"));
        }
        sqlx::query(
            "UPDATE highlights h SET start_offset = $1, end_offset = $2, text = CASE WHEN h.image IS NULL THEN $3 ELSE h.text END, updated_at = $4
             FROM documents d WHERE h.id = $5 AND h.doc_id = $6 AND d.id = h.doc_id AND d.user_id = $7
                AND (h.start_offset != $1 OR h.end_offset != $2 OR (h.image IS NULL AND h.text != $3))",
        )
        .bind(place.start_offset)
        .bind(place.end_offset)
        .bind(db::clean(place.text))
        .bind(db::now())
        .bind(&id)
        .bind(doc)
        .bind(user)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// If a new version has taken the place of the text since a client loaded it: `content_rev` is the one that the document had there. A
/// client that does not say it gets no protection, as before there were new versions. The document must be locked.
pub async fn is_replaced(conn: &mut PgConnection, user: &UserId, doc: &str, content_rev: Option<i64>) -> sqlx::Result<bool> {
    let Some(content_rev) = content_rev else { return Ok(false) };
    sqlx::query_scalar("SELECT coalesce($3 < replaced_rev, FALSE) FROM documents WHERE id = $1 AND user_id = $2")
        .bind(doc)
        .bind(user)
        .bind(content_rev)
        .fetch_one(conn)
        .await
}

/// The note of a job whose version is gone.
const NOT_WANTED: &str = "nobody waits for this version any more";

/// The `fetch_again` job.
pub async fn run(state: &AppState, job: &Job) -> JobResult {
    let version = job.version();
    let wanted: Option<(Option<String>, bool)> = sqlx::query_as(
        "SELECT d.url, d.deleted_at IS NOT NULL FROM refetches r JOIN documents d ON d.id = r.doc_id AND d.user_id = r.user_id
         WHERE r.doc_id = $1 AND r.user_id = $2 AND r.id = $3 AND r.state = 'pending'",
    )
    .bind(job.doc())
    .bind(&job.user_id)
    .bind(&version)
    .fetch_optional(&state.db)
    .await?;
    let Some((url, deleted)) = wanted else { return Ok(Some(NOT_WANTED.into())) };
    let page = if deleted {
        None
    } else {
        let url = url.ok_or_else(|| JobError::Fail("This document has no address.".into()))?;
        match jobs::read_page(state, &url).await? {
            jobs::Read::Page(article) => Some(article),
            jobs::Read::Pdf(_) => return Err(JobError::Fail("This address gives a PDF now, and not a web page.".into())),
        }
    };
    if page.as_ref().is_some_and(|p| {
        let empty = p.parsed.content_text.trim().is_empty() && parser::first_image(&p.parsed.content_html).is_none();
        empty || !is_text(&p.parsed)
    }) {
        return Err(JobError::Fail("Margin could not find an article on this page.".into()));
    }
    let mut tx = jobs::change_with_result(state, job).await?;
    let deleted: Option<bool> =
        sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM documents WHERE id = $1 AND user_id = $2 FOR NO KEY UPDATE")
            .bind(job.doc())
            .bind(&job.user_id)
            .fetch_optional(&mut *tx)
            .await?;
    let note = match page {
        Some(page) if deleted == Some(false) => {
            let title = page.title();
            let p = page.parsed;
            let done = sqlx::query(
                "UPDATE refetches SET state = 'ready', html = $4, word_count = $5, title = $6, author = $7, site_name = $8, excerpt = $9,
                    image_url = $10, published_at = $11, fetched_at = $12
                 WHERE doc_id = $1 AND user_id = $2 AND id = $3 AND state = 'pending'",
            )
            .bind(job.doc())
            .bind(&job.user_id)
            .bind(&version)
            .bind(p.content_html.as_str())
            .bind(p.word_count)
            .bind(title.and_then(db::clean_or_none))
            .bind(p.author.and_then(db::clean_or_none))
            .bind(p.site_name.and_then(db::clean_or_none))
            .bind(p.excerpt.and_then(db::clean_or_none))
            .bind(p.image_url.and_then(db::clean_or_none))
            .bind(p.published_at.and_then(db::clean_or_none))
            .bind(db::now())
            .execute(&mut *tx)
            .await?;
            if done.rows_affected() == 0 {
                NOT_WANTED.to_string()
            } else {
                format!("{} words", p.word_count)
            }
        }
        // In the Trash nobody can look at it. After a restore the user can ask again.
        _ => {
            sqlx::query("DELETE FROM refetches WHERE doc_id = $1 AND user_id = $2 AND id = $3")
                .bind(job.doc())
                .bind(&job.user_id)
                .bind(&version)
                .execute(&mut *tx)
                .await?;
            "the document was deleted".to_string()
        }
    };
    jobs::complete(&mut tx, job.id, Some(&note), Utc::now()).await?;
    tx.commit().await?;
    Ok(Some(note))
}

/// The job failed for good. Only the new version says so. The document must be locked.
pub async fn give_up(conn: &mut PgConnection, job: &Job, why: &str) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE refetches SET state = 'failed', error = $4, fetched_at = $5 WHERE doc_id = $1 AND user_id = $2 AND id = $3 AND state = 'pending'",
    )
    .bind(job.doc())
    .bind(&job.user_id)
    .bind(job.version())
    .bind(why)
    .bind(db::now())
    .execute(conn)
    .await?;
    Ok(())
}

/// Versions that wait for a job that is not there fail, so that the user can ask again. Call this when the server starts, after
/// `jobs::reset_running` and before the worker.
pub async fn settle_lost(conn: &mut PgConnection) -> sqlx::Result<u64> {
    let done = sqlx::query(
        "UPDATE refetches r SET state = 'failed', error = 'Margin lost track of this fetch. Fetch the page again.', fetched_at = $2
         WHERE r.state = 'pending' AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.doc_id = r.doc_id AND j.user_id = r.user_id AND j.kind = $1 AND j.status IN ('queued', 'running'))",
    )
    .bind(JobKind::FetchAgain.as_str())
    .bind(db::now())
    .execute(conn)
    .await?;
    Ok(done.rows_affected())
}
