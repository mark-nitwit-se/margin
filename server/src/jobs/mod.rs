//! The background job queue.
//!
//! Slow work (fetching a page, reading the text of a PDF) does not run in the request. A handler inserts a
//! row in `jobs` and wakes the worker. One worker runs one job at a time, so the server stays light on a small
//! machine. Jobs run by priority: a link saved by hand runs before the backlog of an import. Users take turns within
//! a priority, so the import of one user does not hold up the import of another. The jobs of one user run oldest first.
//!
//! A job works for the user of its document or feed. The database makes sure that `user_id` is that user, so the
//! queries of a job can use the id of its document or feed alone.
//!
//! A job that fails for a reason that can pass (a network error, HTTP 5xx or 429) goes back to the queue with a
//! growing delay in `run_after`, up to `MAX_ATTEMPTS` attempts.
//!
//! A job is claimed with `FOR UPDATE SKIP LOCKED`, so two workers never take the same job. The queue functions take
//! a connection, so that a handler can add a job in the same transaction as its document. Wake the worker
//! (`state.jobs.notify_one()`) after the commit, not before: it cannot see the job until then.

mod article;
mod become_pdf;
mod feed;
mod import_content;
mod pdf;
mod queue;
mod worker;

pub use article::{read_page, Read};
#[cfg(test)]
pub use become_pdf::enqueue_pdfs_as_text;
pub use become_pdf::enqueue_pdfs_as_text_and_log;
pub use pdf::{enqueue_old_pdfs_and_log, extract_pdf_cli, hurry_pdf_text, TextJob};
#[cfg(test)]
pub use pdf::{store_view_for_test, MAX_PDF_TEXT};
#[cfg(test)]
pub use queue::{claim_next, fail, put_back_job};
pub use queue::{
    complete, count_missing_images, enqueue, enqueue_articles, enqueue_html, enqueue_images, enqueue_images_again,
    enqueue_images_of_new_text, enqueue_many, enqueue_missing_images, enqueue_with, prune, reset_running, Target,
};
pub use worker::{give_up_after_stops, run_worker, until_stopped, Config};

use crate::auth::UserId;
use crate::{db, AppState};
use serde_json::{json, Value};
use sqlx::PgConnection;
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration as StdDuration;

pub const FETCH_ARTICLE: &str = "fetch_article";
/// Reads a page that a client sent as HTML, such as the browser extension. It fetches no page, except a discussion on Hacker News. The
/// HTML waits in `supplied_html` until the job ends.
pub const READ_HTML: &str = "read_html";
pub const EXTRACT_PDF: &str = "extract_pdf";
/// Only makes the text view of a PDF that is ready already, from before there was one. It changes nothing else.
pub const REFLOW_PDF: &str = "reflow_pdf";
/// Fetches one feed and stores its newest entries. Used for subscriptions that come from an import.
pub const REFRESH_FEED: &str = "refresh_feed";
/// Reads one document from the content ZIP of its import, and does not touch the network.
pub const IMPORT_CONTENT: &str = "import_content";
/// Copies the images of an article to the server. The document is ready already, and this job never changes that.
pub const FETCH_IMAGES: &str = "fetch_images";
/// Fetches the page of a feed item, which can replace the text of the feed. The document is ready already, and this job
/// never changes that. See full_text.rs.
pub const FETCH_FULL_TEXT: &str = "fetch_full_text";
/// Fetches a PDF again whose bytes are stored as the text of an article. The document is ready already, and this job changes it only
/// when it has the PDF. See `enqueue_pdfs_as_text`.
pub const REFETCH_PDF: &str = "refetch_pdf";

/// Jobs with a lower number run first.
pub const PRIORITY_NORMAL: i64 = 0;
/// The images of a page that was saved by hand. The next page that is saved goes before them.
pub const PRIORITY_IMAGES: i64 = 2;
/// The first fetch of an imported feed: one request each, so it goes before the links of an import.
pub const PRIORITY_FEED: i64 = 5;
/// Background work that must not hold up what the user does by hand, such as the links of an import.
pub const PRIORITY_LOW: i64 = 10;
/// The images of an import: first all its pages, which can be read without them.
pub const PRIORITY_IMAGES_LOW: i64 = 12;
/// What an update of the server adds to old documents: after everything that a user asked for.
pub const PRIORITY_OLD: i64 = 20;

/// How many times a job runs before a failure that can pass becomes final.
pub const MAX_ATTEMPTS: i64 = 3;

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Job {
    pub id: i64,
    pub kind: String,
    pub user_id: UserId,
    pub priority: i64,
    /// The document of the job. Feed jobs have a feed instead.
    pub doc_id: Option<String>,
    pub feed_id: Option<String>,
    /// Includes the current run.
    pub attempts: i64,
    pub payload: Option<Value>,
    #[sqlx(skip)]
    gave_way: GaveWay,
}

/// Set when a job did not get its turn to change the library: the seconds until it can run again. 0 if it did not give way.
/// It belongs to one run and says nothing about the job.
#[derive(Debug, Clone, Default)]
struct GaveWay(Arc<AtomicI64>);

impl PartialEq for GaveWay {
    fn eq(&self, _: &GaveWay) -> bool {
        true
    }
}

/// How long a job waits for its turn to change the library of its user, and how many seconds later it runs again if it did
/// not get it. There is one worker for all users, so it must not wait long for one of them.
const PATIENCE: (StdDuration, i64) = (StdDuration::from_secs(1), 5);
/// The same for a job that has a result in its hand, such as a page from the web. Without a turn the result is lost and the
/// site is asked again, so it waits longer, and asks a good while later.
#[cfg(not(test))]
const PATIENCE_WITH_RESULT: (StdDuration, i64) = (StdDuration::from_secs(10), 60);
#[cfg(test)]
const PATIENCE_WITH_RESULT: (StdDuration, i64) = (StdDuration::from_secs(2), 1);

/// `db::change` for a job. If the user has a long change now, this is an error and the job goes back to the queue, however
/// it ends: the run does not count, and the worker goes on with the job of another user.
pub async fn change(state: &AppState, job: &Job) -> sqlx::Result<db::Change> {
    change_within(state, job, PATIENCE).await
}

/// The same for a job that would have to do slow work again, or ask a site again.
pub async fn change_with_result(state: &AppState, job: &Job) -> sqlx::Result<db::Change> {
    change_within(state, job, PATIENCE_WITH_RESULT).await
}

async fn change_within(state: &AppState, job: &Job, (patience, later): (StdDuration, i64)) -> sqlx::Result<db::Change> {
    match db::change_within(state, &job.user_id, patience).await? {
        Some(tx) => Ok(tx),
        None => {
            job.gave_way.0.store(later, Relaxed);
            Err(sqlx::Error::Protocol("the library of the user is busy".into()))
        }
    }
}

/// The job that makes the content of a document of this category.
pub fn kind_for(category: &str) -> &'static str {
    if category == "pdf" {
        EXTRACT_PDF
    } else {
        FETCH_ARTICLE
    }
}

/// What a job run gives.
pub enum Outcome {
    Done(Option<String>),
    /// A failure that can pass, such as a network error.
    Retry(String),
    /// A failure that will not pass if the job runs again.
    Fail(String),
}

impl Job {
    /// The document or feed id, for the log.
    fn target(&self) -> &str {
        self.doc_id.as_deref().or(self.feed_id.as_deref()).unwrap_or("?")
    }

    /// The document id. Document jobs always have one.
    pub fn doc(&self) -> &str {
        self.doc_id.as_deref().unwrap_or("")
    }

    /// The priority for the images of the page that this job reads: after the other pages of the same kind.
    pub fn image_priority(&self) -> i64 {
        if self.priority < PRIORITY_FEED {
            PRIORITY_IMAGES
        } else {
            PRIORITY_IMAGES_LOW
        }
    }

    /// If an API token sent the page of this `read_html` job.
    fn sent_by_token(&self) -> bool {
        self.payload.as_ref().is_some_and(|p| p["from_token"] == true)
    }

    /// The location that the save gave the document when it was made, together with this job.
    fn first_location(&self) -> Option<&str> {
        self.payload.as_ref().and_then(|p| p["location"].as_str())
    }

    /// The title in the payload: the title the document had when the job was added.
    fn first_title(&self) -> Option<String> {
        self.payload.as_ref().and_then(|p| p["title"].as_str()).map(String::from)
    }
}

/// The address and title of the document of a job, if it still exists and is not in the Trash.
async fn live_doc(state: &AppState, id: &str) -> sqlx::Result<Option<(Option<String>, String)>> {
    sqlx::query_as("SELECT url, title FROM documents WHERE id = $1 AND deleted_at IS NULL").bind(id).fetch_optional(&state.db).await
}

/// The title of a document, or nothing if it was deleted for good while the job ran. The document stays locked
/// until the transaction ends, so that a title that the user gives at the same time is not lost.
pub async fn lock_title(conn: &mut PgConnection, id: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT title FROM documents WHERE id = $1 FOR NO KEY UPDATE").bind(id).fetch_optional(conn).await
}

/// The payload of a `fetch_article` job for a document with a provisional title, such as an imported one.
pub fn article_payload(title: &str) -> Value {
    json!({ "title": title })
}

/// The payload of a `read_html` job: the provisional title, if there is one, and if the page came with an API token.
pub fn supplied_payload(title: Option<&str>, from_token: bool) -> Value {
    let mut payload = title.map_or_else(|| json!({}), article_payload);
    if from_token {
        payload["from_token"] = json!(true);
    }
    payload
}

/// Marks the payload of a job whose document is made together with it, in this location.
pub fn of_new_document(mut payload: Value, location: &str) -> Value {
    payload["location"] = json!(location);
    payload
}

/// The payload of an `extract_pdf` job: the title the document had when the job was added.
pub fn pdf_payload(title: &str) -> Value {
    json!({ "title": title })
}

/// The same for a PDF from an import. Its title comes from the import file and stays, unless it is only the address.
pub fn imported_pdf_payload(title: &str, url: Option<&str>) -> Value {
    json!({ "title": title, "keep_title": url != Some(title) })
}

/// The payload of an `import_content` job: the name in the ZIP, and the title from the import file.
pub fn content_payload(entry: &str, title: Option<&str>) -> Value {
    json!({ "entry": entry, "title": title })
}
