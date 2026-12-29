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
mod error;
mod feed;
mod import_content;
mod kind;
mod pdf;
mod queue;
mod worker;

pub use article::{read_page, Read};
#[cfg(test)]
pub use become_pdf::enqueue_pdfs_as_text;
pub use become_pdf::enqueue_pdfs_as_text_and_log;
pub use error::{JobError, JobResult, DATABASE};
pub use kind::{content_payload, imported_pdf_payload, new_link_payload, supplied_payload, title_payload, version_payload, JobKind};
use kind::{AfterStops, ContentPayload, OnFailure, ReadPayload};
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
use serde_json::Value;
use sqlx::PgConnection;
use std::time::Duration as StdDuration;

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
    /// As it is stored. It can be a name that this version does not know, so ask `kind()`.
    #[sqlx(rename = "kind")]
    kind_name: String,
    pub user_id: UserId,
    pub priority: i64,
    /// The document of the job. Feed jobs have a feed instead.
    pub doc_id: Option<String>,
    pub feed_id: Option<String>,
    /// Includes the current run.
    pub attempts: i64,
    pub payload: Option<Value>,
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

/// `db::change` for a job. If the user has a long change now, this is `JobError::GaveWay`. Hand it on: the job goes back to the queue, the
/// run does not count, and the worker goes on with the job of another user.
pub async fn change(state: &AppState, job: &Job) -> Result<db::Change, JobError> {
    change_within(state, job, PATIENCE).await
}

/// The same for a job that would have to do slow work again, or ask a site again.
pub async fn change_with_result(state: &AppState, job: &Job) -> Result<db::Change, JobError> {
    change_within(state, job, PATIENCE_WITH_RESULT).await
}

async fn change_within(state: &AppState, job: &Job, (patience, later): (StdDuration, i64)) -> Result<db::Change, JobError> {
    db::change_within(state, &job.user_id, patience).await?.ok_or(JobError::GaveWay(later))
}

impl Job {
    pub fn kind(&self) -> Option<JobKind> {
        JobKind::from_name(&self.kind_name)
    }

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

    /// The title in the payload: the title the document had when the job was added.
    fn first_title(&self) -> Option<String> {
        self.payload::<ReadPayload>().title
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
