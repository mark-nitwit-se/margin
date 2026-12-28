//! The full article for items of feeds that carry only a summary.
//!
//! A saved document is never parsed again, because highlights are offsets into its text. This is an exception: the
//! text of a feed item can be replaced by its page, once, and only while the document has no highlights. `full_text` of
//! the document says how far that is (see `0007_full_text.sql`). The state changes only while the document is locked, and
//! a new highlight locks the document too, so one of the two always comes first.
//!
//! The document can be read all the time. Its `status` and `error` are not part of this.

use crate::auth::UserId;
use crate::jobs::{self, Job, Outcome};
use crate::parser::Parsed;
use crate::{db, images, AppState};
use chrono::{DateTime, Utc};
use sqlx::{AssertSqlSafe, PgConnection};

/// The page replaces the text of the feed only if it has this many times the words, and this many words more. A feed
/// with the full text keeps it, and so does a summary when the page is only a notice about cookies or a subscription.
const BETTER_TIMES: f64 = 1.5;
const BETTER_WORDS: i64 = 150;

/// The note of a job that found its document in the Trash. A restore looks for it.
const DELETED: &str = images::DELETED;

fn is_better(page_words: i64, feed_words: i64) -> bool {
    page_words as f64 >= feed_words as f64 * BETTER_TIMES && page_words - feed_words >= BETTER_WORDS
}

/// The link of an item can go to a PDF or a sound file, and a page can have a wrong character set. Such text is full of
/// replacement characters. It must not take the place of a good summary.
fn is_text(page: &Parsed) -> bool {
    page.content_text.matches('\u{FFFD}').count() as i64 * 100 <= page.word_count
}

/// Asks for the page of each of these documents that is in the state `from` (`None`: never asked) and can have one: an
/// item of a feed with a web address, without highlights, and not in the Trash. The documents must be locked. Wake the
/// worker after the commit.
pub async fn ask(
    conn: &mut PgConnection,
    user: &UserId,
    ids: &[String],
    from: Option<&str>,
    priority: i64,
    now: DateTime<Utc>,
) -> sqlx::Result<u64> {
    let done = sqlx::query(
        "WITH asked AS (
            UPDATE documents d SET full_text = 'pending'
            WHERE d.user_id = $1 AND d.id = ANY ($2) AND d.full_text IS NOT DISTINCT FROM $3 AND d.category = 'rss' AND d.url ~* '^https?://'
                AND d.deleted_at IS NULL AND NOT EXISTS (SELECT 1 FROM highlights h WHERE h.doc_id = d.id)
            RETURNING d.id, d.saved_at)
         INSERT INTO jobs (kind, doc_id, priority, run_after, created_at, user_id) SELECT $4, id, $5, $6, $6, $1 FROM asked ORDER BY saved_at DESC, id",
    )
    .bind(user)
    .bind(ids)
    .bind(from)
    .bind(jobs::FETCH_FULL_TEXT)
    .bind(priority)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(done.rows_affected())
}

/// What documents get when they move from the Feed to the library: the full page, and copies of their images. The images
/// of a document that waits for its page are queued when that job ends, because they come from the text. `many` is for a
/// move of many documents, which must not go before what a user does by hand.
pub async fn enter_library(conn: &mut PgConnection, user: &UserId, ids: &[String], many: bool, now: DateTime<Utc>) -> sqlx::Result<()> {
    let (text, images) =
        if many { (jobs::PRIORITY_LOW, jobs::PRIORITY_IMAGES_LOW) } else { (jobs::PRIORITY_NORMAL, jobs::PRIORITY_IMAGES) };
    ask(&mut *conn, user, ids, None, text, now).await?;
    jobs::enqueue_images(conn, user, ids, images, now).await?;
    Ok(())
}

/// Asks again after a restore from the Trash, for each of these documents whose job came by while it was there and did
/// nothing. An item that is still in the Feed waits until someone opens it. For `many`, see `enter_library`.
pub async fn ask_after_restore(conn: &mut PgConnection, user: &UserId, ids: &[String], many: bool, now: DateTime<Utc>) -> sqlx::Result<()> {
    let missed: Vec<String> = sqlx::query_scalar(
        "SELECT d.id FROM documents d WHERE d.id = ANY ($1) AND d.user_id = $2 AND d.location != 'feed'
            AND (SELECT j.error FROM jobs j WHERE j.doc_id = d.id AND j.kind = $3 ORDER BY j.id DESC LIMIT 1) = $4",
    )
    .bind(ids)
    .bind(user)
    .bind(jobs::FETCH_FULL_TEXT)
    .bind(DELETED)
    .fetch_all(&mut *conn)
    .await?;
    if !missed.is_empty() {
        enter_library(conn, user, &missed, many, now).await?;
    }
    Ok(())
}

/// A page that was read, and the addresses of its images.
struct Page {
    parsed: Parsed,
    images: Vec<String>,
}

/// The `fetch_full_text` job.
pub async fn run(state: &AppState, job: &Job) -> Outcome {
    let row: sqlx::Result<Option<(Option<String>, bool)>> = sqlx::query_as(
        "SELECT url, deleted_at IS NULL AND NOT EXISTS (SELECT 1 FROM highlights h WHERE h.doc_id = d.id) FROM documents d
         WHERE id = $1 AND user_id = $2 AND full_text = 'pending'",
    )
    .bind(job.doc())
    .bind(&job.user_id)
    .fetch_optional(&state.db)
    .await;
    let (url, wanted) = match row {
        Ok(Some(r)) => r,
        Ok(None) => return Outcome::Done(Some("nothing waits for this page".into())),
        Err(e) => return Outcome::Retry(format!("Margin could not read its database ({e}).")),
    };
    // `store` looks at the highlights and the Trash again. This only saves a request that has no use.
    let page = if wanted {
        let Some(url) = url else { return Outcome::Fail("This document has no address.".into()) };
        let parsed = match jobs::read_page(state, &url).await {
            Ok(jobs::Read::Page(article)) => Some(article.parsed),
            // The item keeps the text of the feed. It is what the user reads now, and nobody asked for a file of any size.
            Ok(jobs::Read::Pdf(_)) => None,
            Err(outcome) => return outcome,
        };
        // Parsing is CPU work, and it runs off the async threads.
        let read =
            tokio::task::spawn_blocking(move || parsed.map(|parsed| Page { images: images::addresses(&parsed.content_html), parsed }))
                .await;
        match read {
            Ok(page) => page,
            Err(_) => return Outcome::Fail("Margin could not find an article on this page.".into()),
        }
    } else {
        None
    };
    match store(state, job, page).await {
        Ok(note) => Outcome::Done(Some(note)),
        Err(e) => Outcome::Retry(format!("Margin could not store the page ({e}).")),
    }
}

/// Decides between the page and the text of the feed, and ends the job in the same transaction. Returns the note of the job.
async fn store(state: &AppState, job: &Job, page: Option<Page>) -> sqlx::Result<String> {
    let mut tx = jobs::change_with_result(state, job).await?;
    let row: Option<(String, i64, bool)> = sqlx::query_as(
        "SELECT title, word_count, deleted_at IS NOT NULL FROM documents WHERE id = $1 AND user_id = $2 AND full_text = 'pending' FOR NO KEY UPDATE",
    )
    .bind(job.doc())
    .bind(&job.user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((title, feed_words, deleted)) = row else { return Ok(DELETED.into()) };
    // A statement of its own, after the lock: it has to see a highlight that was made while this waited for the lock.
    let highlighted: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM highlights WHERE doc_id = $1)").bind(job.doc()).fetch_one(&mut *tx).await?;
    let now = Utc::now();
    let ids = [job.doc().to_string()];
    let note = if deleted {
        // Not asked, so that it can be asked again after a restore.
        set_state(&mut tx, job, None).await?;
        DELETED.to_string()
    } else if highlighted {
        set_state(&mut tx, job, Some("kept")).await?;
        jobs::enqueue_images(&mut tx, &job.user_id, &ids, job.image_priority(), now).await?;
        "the document has highlights".to_string()
    } else {
        let words = page.as_ref().map_or(0, |p| p.parsed.word_count);
        let note = format!("{words} words on the page, {feed_words} in the feed");
        match page.filter(|p| is_better(words, feed_words) && is_text(&p.parsed)) {
            Some(page) => replace(&mut tx, job, &title, page, now).await?,
            None => {
                set_state(&mut tx, job, Some("kept")).await?;
                jobs::enqueue_images(&mut tx, &job.user_id, &ids, job.image_priority(), now).await?;
            }
        }
        note
    };
    jobs::complete(&mut tx, job.id, Some(&note), now).await?;
    tx.commit().await?;
    Ok(note)
}

async fn set_state(conn: &mut PgConnection, job: &Job, to: Option<&str>) -> sqlx::Result<()> {
    sqlx::query("UPDATE documents SET full_text = $1 WHERE id = $2 AND user_id = $3")
        .bind(to)
        .bind(job.doc())
        .bind(&job.user_id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Puts the page in the place of the text of the feed. The title of the feed stays.
async fn replace(conn: &mut PgConnection, job: &Job, title: &str, page: Page, now: DateTime<Utc>) -> sqlx::Result<()> {
    let Page { parsed, images } = page;
    // The progress is a fraction of the length of the text, and the length is a different one now.
    let sql = format!(
        "UPDATE documents SET content_html = $1, from_token = FALSE, read_from = NULL, read_from_key = NULL, word_count = $2, {}, {}, {}, full_text = 'done', reading_progress = 0, furthest_progress = 0, updated_at = $6,
            organized_at = NULL, organize_version = NULL
         WHERE id = $7 AND user_id = $8 RETURNING author",
        db::unless_edited("excerpt", "$3"),
        db::unless_edited("image_url", "coalesce(image_url, $4)"),
        db::unless_edited("author", "coalesce(author, $5)"),
    );
    let author: Option<String> = sqlx::query_scalar(AssertSqlSafe(sql))
        .bind(db::clean(parsed.content_html))
        .bind(parsed.word_count)
        .bind(parsed.excerpt.map(db::clean))
        .bind(parsed.image_url.map(db::clean))
        .bind(parsed.author.map(db::clean))
        .bind(db::now())
        .bind(job.doc())
        .bind(&job.user_id)
        .fetch_one(&mut *conn)
        .await?;
    db::index_doc(&mut *conn, job.doc(), title, author.as_deref(), &db::clean(parsed.content_text)).await?;
    // The summary can have copies of its images already. Those that are not in the page are of no use any more.
    let images: Vec<String> = images.into_iter().map(db::clean).collect();
    sqlx::query("DELETE FROM document_images WHERE doc_id = $1 AND user_id = $2 AND url != ALL ($3)")
        .bind(job.doc())
        .bind(&job.user_id)
        .bind(&images)
        .execute(&mut *conn)
        .await?;
    jobs::enqueue_images_of_new_text(conn, &job.user_id, job.doc(), job.image_priority(), now).await
}

/// The job failed for good. The document keeps the text of the feed. The document must be locked.
pub async fn give_up(conn: &mut PgConnection, job: &Job, now: DateTime<Utc>) -> sqlx::Result<()> {
    set_state(&mut *conn, job, Some("failed")).await?;
    jobs::enqueue_images(conn, &job.user_id, &[job.doc().to_string()], job.image_priority(), now).await?;
    Ok(())
}

/// Documents that wait for a job that is not there get the state `failed`, so that the user can ask again. A job that was
/// running when the server stopped is not lost: it runs again. Call this when the server starts, before the worker.
pub async fn settle_lost(conn: &mut PgConnection) -> sqlx::Result<usize> {
    let lost: Vec<(String, UserId)> = sqlx::query_as(
        "UPDATE documents d SET full_text = 'failed' WHERE d.full_text = 'pending'
            AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.doc_id = d.id AND j.kind = $1 AND j.status IN ('queued', 'running'))
         RETURNING d.id, d.user_id",
    )
    .bind(jobs::FETCH_FULL_TEXT)
    .fetch_all(&mut *conn)
    .await?;
    for (id, user) in &lost {
        jobs::enqueue_images(&mut *conn, user, std::slice::from_ref(id), jobs::PRIORITY_IMAGES_LOW, Utc::now()).await?;
    }
    Ok(lost.len())
}
