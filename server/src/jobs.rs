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

use crate::auth::UserId;
use crate::{
    address, archive, blobs, content, db, feeds, fetch, full_text, hackernews, images, import, net, parser, pdf, reflow, AppState,
};
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};
use sqlx::{AssertSqlSafe, Connection, PgConnection, Row};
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

/// The most text that is stored for one PDF, for the search, and the most HTML for its text view.
pub const MAX_PDF_TEXT: usize = 5 * 1024 * 1024;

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

/// The pause after the first attempt to record a result that did not work. The next ones are longer.
#[cfg(not(test))]
const RECORD_PAUSE: StdDuration = StdDuration::from_secs(1);
#[cfg(test)]
const RECORD_PAUSE: StdDuration = StdDuration::from_millis(20);

async fn change_within(state: &AppState, job: &Job, (patience, later): (StdDuration, i64)) -> sqlx::Result<db::Change> {
    match db::change_within(state, &job.user_id, patience).await? {
        Some(tx) => Ok(tx),
        None => {
            job.gave_way.0.store(later, Relaxed);
            Err(sqlx::Error::Protocol("the library of the user is busy".into()))
        }
    }
}

/// What a job works on.
#[derive(Debug, Clone, Copy)]
pub enum Target<'a> {
    Doc(&'a str),
    Feed(&'a str),
}

/// Adds a job for a document, with normal priority. It can run at once.
pub async fn enqueue(
    conn: &mut PgConnection,
    user: &UserId,
    kind: &str,
    doc_id: &str,
    payload: Option<&Value>,
    now: DateTime<Utc>,
) -> sqlx::Result<i64> {
    enqueue_with(conn, user, kind, Target::Doc(doc_id), payload, PRIORITY_NORMAL, now).await
}

/// Adds a job to the queue. It can run at once.
pub async fn enqueue_with(
    conn: &mut PgConnection,
    user: &UserId,
    kind: &str,
    target: Target<'_>,
    payload: Option<&Value>,
    priority: i64,
    now: DateTime<Utc>,
) -> sqlx::Result<i64> {
    let (doc_id, feed_id) = match target {
        Target::Doc(d) => (Some(d), None),
        Target::Feed(f) => (None, Some(f)),
    };
    sqlx::query_scalar(
        "INSERT INTO jobs (kind, doc_id, feed_id, priority, status, attempts, payload, run_after, created_at, user_id)
         VALUES ($1, $2, $3, $4, 'queued', 0, $5, $6, $6, $7) RETURNING id",
    )
    .bind(kind)
    .bind(doc_id)
    .bind(feed_id)
    .bind(priority)
    .bind(payload)
    .bind(now)
    .bind(user)
    .fetch_one(conn)
    .await
}

/// Adds a `read_html` job for a document, with the HTML that it reads. The job deletes the HTML when it ends.
pub async fn enqueue_html(
    conn: &mut PgConnection,
    user: &UserId,
    doc_id: &str,
    html: &str,
    payload: &Value,
    now: DateTime<Utc>,
) -> sqlx::Result<()> {
    let job = enqueue(&mut *conn, user, READ_HTML, doc_id, Some(payload), now).await?;
    sqlx::query("INSERT INTO supplied_html (job_id, html) VALUES ($1, $2)").bind(job).bind(html).execute(conn).await?;
    Ok(())
}

/// Deletes the HTML of a `read_html` job that has ended. Other jobs have none.
async fn drop_html(conn: &mut PgConnection, job: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM supplied_html WHERE job_id = $1").bind(job).execute(conn).await?;
    Ok(())
}

/// Adds a `fetch_article` job with low priority for each document, in this order.
pub async fn enqueue_articles(
    conn: &mut PgConnection,
    user: &UserId,
    ids: &[String],
    payloads: &[Option<Value>],
    now: DateTime<Utc>,
) -> sqlx::Result<()> {
    enqueue_many(conn, user, FETCH_ARTICLE, ids, payloads, PRIORITY_LOW, now).await
}

/// Adds a job of this kind for each document, in this order.
pub async fn enqueue_many(
    conn: &mut PgConnection,
    user: &UserId,
    kind: &str,
    ids: &[String],
    payloads: &[Option<Value>],
    priority: i64,
    now: DateTime<Utc>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO jobs (kind, doc_id, priority, payload, run_after, created_at, user_id)
         SELECT $1, id, $2, payload, $3, $3, $6 FROM unnest($4::text[], $5::jsonb[]) WITH ORDINALITY AS n (id, payload, place) ORDER BY place",
    )
    .bind(kind)
    .bind(priority)
    .bind(now)
    .bind(ids)
    .bind(payloads)
    .bind(user)
    .execute(conn)
    .await?;
    Ok(())
}

/// The start of a statement that adds `fetch_images` jobs. Its parameters are those of `NEEDS_IMAGES`, the priority ($3)
/// and the time ($4).
const ADD_IMAGE_JOBS: &str = "INSERT INTO jobs (kind, doc_id, priority, run_after, created_at, user_id)
    SELECT $1, d.id, $3, $4, $4, d.user_id FROM documents d";

/// The documents of a user ($2) that can have images to copy: articles in the library that are ready and have an image.
/// One that had such a job ($1 is its kind) or has stored images is not one of them, and neither is a feed item that waits
/// for its full page: its images are queued when its text is settled.
const NEEDS_IMAGES: &str = "d.user_id = $2 AND d.status = 'ready' AND d.location != 'feed' AND d.category != 'pdf'
    AND strpos(d.content_html, '<img ') > 0 AND d.full_text IS DISTINCT FROM 'pending'
    AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.doc_id = d.id AND j.kind = $1)
    AND NOT EXISTS (SELECT 1 FROM document_images i WHERE i.doc_id = d.id)";

/// Adds a `fetch_images` job for each of these documents that needs one (see `NEEDS_IMAGES`). Wake the worker after the
/// commit.
pub async fn enqueue_images(
    conn: &mut PgConnection,
    user: &UserId,
    ids: &[String],
    priority: i64,
    now: DateTime<Utc>,
) -> sqlx::Result<u64> {
    let sql = format!("{ADD_IMAGE_JOBS} WHERE {NEEDS_IMAGES} AND d.id = ANY ($5) ORDER BY d.saved_at DESC, d.id");
    let done = sqlx::query(AssertSqlSafe(sql)).bind(FETCH_IMAGES).bind(user).bind(priority).bind(now).bind(ids).execute(conn).await?;
    Ok(done.rows_affected())
}

/// The same for a document whose text was replaced. A job that is done was for the images of the old text, so it does not
/// count. One that still waits reads the new text.
pub async fn enqueue_images_of_new_text(
    conn: &mut PgConnection,
    user: &UserId,
    id: &str,
    priority: i64,
    now: DateTime<Utc>,
) -> sqlx::Result<()> {
    let sql = format!(
        "{ADD_IMAGE_JOBS} WHERE d.id = $5 AND d.user_id = $2 AND d.location != 'feed' AND strpos(d.content_html, '<img ') > 0
            AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.doc_id = d.id AND j.kind = $1 AND j.status IN ('queued', 'running'))"
    );
    sqlx::query(AssertSqlSafe(sql)).bind(FETCH_IMAGES).bind(user).bind(priority).bind(now).bind(id).execute(conn).await?;
    Ok(())
}

/// The same for the whole library of a user, without the Trash: articles from before images were copied. These can be
/// many, so they go after everything else. Take `Lock::ManyDocuments` first, so that two of these add no job twice.
pub async fn enqueue_missing_images(conn: &mut PgConnection, user: &UserId, now: DateTime<Utc>) -> sqlx::Result<u64> {
    let sql = format!("{ADD_IMAGE_JOBS} WHERE {NEEDS_IMAGES} AND d.deleted_at IS NULL ORDER BY d.saved_at DESC, d.id");
    let done = sqlx::query(AssertSqlSafe(sql)).bind(FETCH_IMAGES).bind(user).bind(PRIORITY_IMAGES_LOW).bind(now).execute(conn).await?;
    Ok(done.rows_affected())
}

/// How many documents `enqueue_missing_images` would add a job for now, and how many `fetch_images` jobs of the user wait
/// or run.
pub async fn count_missing_images(conn: &mut PgConnection, user: &UserId) -> sqlx::Result<(i64, i64)> {
    let sql = format!(
        "SELECT (SELECT count(*) FROM documents d WHERE {NEEDS_IMAGES} AND d.deleted_at IS NULL),
            (SELECT count(*) FROM jobs WHERE user_id = $2 AND kind = $1 AND status IN ('queued', 'running'))"
    );
    sqlx::query_as(AssertSqlSafe(sql)).bind(FETCH_IMAGES).bind(user).fetch_one(conn).await
}

/// Adds the job of each of these documents again after a restore from the Trash, if the job came by while the document was
/// there and did nothing.
pub async fn enqueue_images_again(
    conn: &mut PgConnection,
    user: &UserId,
    ids: &[String],
    priority: i64,
    now: DateTime<Utc>,
) -> sqlx::Result<()> {
    let sql = format!(
        "{ADD_IMAGE_JOBS} WHERE d.user_id = $2 AND d.id = ANY ($5)
            AND (SELECT j.error FROM jobs j WHERE j.doc_id = d.id AND j.kind = $1 ORDER BY j.id DESC LIMIT 1) = $6
         ORDER BY d.saved_at DESC, d.id"
    );
    sqlx::query(AssertSqlSafe(sql))
        .bind(FETCH_IMAGES)
        .bind(user)
        .bind(priority)
        .bind(now)
        .bind(ids)
        .bind(images::DELETED)
        .execute(conn)
        .await?;
    Ok(())
}

/// Takes the job that can run now with the best priority, and marks it `running`. Among jobs with the same priority,
/// it is the turn of the user whose last job started longest ago. Then the oldest job of that user runs.
/// One statement, and a job that another worker is taking is skipped, so a job is never taken twice. The users in `busy`
/// have to wait: their libraries are being changed, and a job could not store its result.
pub async fn claim_next(conn: &mut PgConnection, now: DateTime<Utc>, busy: &[String]) -> sqlx::Result<Option<Job>> {
    sqlx::query_as(
        "UPDATE jobs SET status = 'running', attempts = attempts + 1, started_at = $1, finished_at = NULL
         WHERE id = (SELECT j.id FROM users u
                     CROSS JOIN LATERAL (SELECT id, priority FROM jobs WHERE user_id = u.id AND status = 'queued' AND run_after <= $1
                                         ORDER BY priority, id LIMIT 1 FOR UPDATE SKIP LOCKED) j
                     WHERE u.id != ALL ($2)
                     ORDER BY j.priority, (SELECT max(started_at) FROM jobs r WHERE r.user_id = u.id) NULLS FIRST, j.id LIMIT 1)
         RETURNING id, kind, user_id, priority, doc_id, feed_id, attempts, payload",
    )
    .bind(now)
    .bind(busy)
    .fetch_optional(conn)
    .await
}

/// Marks a job as done. `note` keeps a remark for the log, such as a PDF that gave no text.
pub async fn complete(conn: &mut PgConnection, id: i64, note: Option<&str>, now: DateTime<Utc>) -> sqlx::Result<()> {
    sqlx::query("UPDATE jobs SET status = 'done', error = $1, finished_at = $2 WHERE id = $3")
        .bind(note)
        .bind(now)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    drop_html(conn, id).await
}

/// Puts a job back in the queue because the server stops. The run does not count as an attempt.
/// A job that finished in the meantime stays as it is.
pub async fn put_back_job(conn: &mut PgConnection, id: i64) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE jobs SET status = 'queued', started_at = NULL, attempts = greatest(attempts - 1, 0) WHERE id = $1 AND status = 'running'",
    )
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}

/// Puts a job back in the queue because the library of its user is busy, or because its result could not be recorded. It can
/// run again at `at`. The run does not count as an attempt, but the user had their turn: `started_at` stays.
pub async fn give_way(conn: &mut PgConnection, id: i64, at: DateTime<Utc>) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE jobs SET status = 'queued', attempts = greatest(attempts - 1, 0), run_after = $1 WHERE id = $2 AND status = 'running'",
    )
    .bind(at)
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}

#[derive(Debug, PartialEq)]
pub enum FailOutcome {
    /// The job is queued again and runs at this time.
    Retry(DateTime<Utc>),
    /// The job failed for good.
    Failed,
}

/// The wait before the next attempt: 5 seconds, then 20, then 80.
pub fn backoff(attempts: i64) -> Duration {
    Duration::seconds(5 * 4i64.pow(attempts.clamp(1, 6) as u32 - 1))
}

/// Records a failure. A failure that can pass is retried until the job has run `MAX_ATTEMPTS` times.
pub async fn fail(conn: &mut PgConnection, id: i64, error: &str, retryable: bool, now: DateTime<Utc>) -> sqlx::Result<FailOutcome> {
    let attempts: Option<i64> = sqlx::query_scalar("SELECT attempts FROM jobs WHERE id = $1").bind(id).fetch_optional(&mut *conn).await?;
    let attempts = attempts.unwrap_or(MAX_ATTEMPTS);
    if retryable && attempts < MAX_ATTEMPTS {
        let at = now + backoff(attempts);
        sqlx::query("UPDATE jobs SET status = 'queued', error = $1, run_after = $2, finished_at = NULL WHERE id = $3")
            .bind(error)
            .bind(at)
            .bind(id)
            .execute(conn)
            .await?;
        Ok(FailOutcome::Retry(at))
    } else {
        sqlx::query("UPDATE jobs SET status = 'failed', error = $1, finished_at = $2 WHERE id = $3")
            .bind(error)
            .bind(now)
            .bind(id)
            .execute(&mut *conn)
            .await?;
        drop_html(conn, id).await?;
        Ok(FailOutcome::Failed)
    }
}

/// Jobs that were running when the server stopped go back to the queue. A server that stops as it should puts its job back itself, so
/// each of these counts as a hard stop (`stops`). Call this before the worker starts, and `give_up_after_stops` before this.
/// This assumes that no other server uses the database: it would take the running jobs of that server too.
pub async fn reset_running(conn: &mut PgConnection) -> sqlx::Result<u64> {
    let done = sqlx::query("UPDATE jobs SET status = 'queued', started_at = NULL, stops = stops + 1 WHERE status = 'running'")
        .execute(conn)
        .await?;
    Ok(done.rows_affected())
}

/// So many hard stops of the server during one job are no chance.
const MOST_STOPS: i64 = 3;

/// The kinds of jobs that work on what comes from outside, and can take all the memory with it.
const CAN_STOP_US: [&str; 5] = [EXTRACT_PDF, REFLOW_PDF, FETCH_ARTICLE, READ_HTML, FETCH_FULL_TEXT];

/// A PDF or a page that was being read each time that the server stopped without warning, `MOST_STOPS` times, is likely the reason,
/// such as one that takes all the memory. Without this it would end the server at each start, for all users. A PDF stays readable, a
/// feed item keeps its text, and the document of a page fails. Call this before `reset_running`, when nothing else runs yet. The jobs
/// of other kinds always run again.
pub async fn give_up_after_stops(conn: &mut PgConnection, now: DateTime<Utc>) -> sqlx::Result<u64> {
    let mut tx = conn.begin().await?;
    let stuck: Vec<Job> = sqlx::query_as(
        "SELECT id, kind, user_id, priority, doc_id, feed_id, attempts, payload FROM jobs
         WHERE status = 'running' AND kind = ANY ($1) AND stops + 1 >= $2 AND doc_id IS NOT NULL ORDER BY user_id, id",
    )
    .bind(&CAN_STOP_US[..])
    .bind(MOST_STOPS)
    .fetch_all(&mut *tx)
    .await?;
    for job in &stuck {
        let pdf = matches!(job.kind.as_str(), EXTRACT_PDF | REFLOW_PDF);
        let why = if pdf { "Margin stopped each time it read this PDF." } else { "Margin stopped each time it read this page." };
        fail(&mut tx, job.id, why, false, now).await?;
        if !pdf {
            give_up(&mut tx, job, why, now).await?;
            continue;
        }
        sqlx::query(
            "UPDATE documents SET status = 'ready', error = NULL, updated_at = $1 WHERE id = $2 AND user_id = $3 AND status = 'processing'",
        )
        .bind(db::now())
        .bind(job.doc())
        .bind(&job.user_id)
        .execute(&mut *tx)
        .await?;
        store_reflow(&mut tx, &job.user_id, job.doc(), None, "failed").await?;
    }
    tx.commit().await?;
    Ok(stuck.len() as u64)
}

/// Removes finished jobs older than `days`.
pub async fn prune(conn: &mut PgConnection, days: i64, now: DateTime<Utc>) -> sqlx::Result<u64> {
    let done = sqlx::query("DELETE FROM jobs WHERE status IN ('done', 'failed') AND finished_at < $1")
        .bind(now - Duration::days(days))
        .execute(conn)
        .await?;
    Ok(done.rows_affected())
}

/// When the next queued job can run, if there is one.
pub async fn next_run_after(conn: &mut PgConnection) -> sqlx::Result<Option<DateTime<Utc>>> {
    sqlx::query_scalar("SELECT min(run_after) FROM jobs WHERE status = 'queued'").fetch_one(conn).await
}

/// True if the document has a job that is queued or running.
#[cfg(test)]
pub async fn has_active_job(conn: &mut PgConnection, doc_id: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM jobs WHERE doc_id = $1 AND status IN ('queued', 'running'))")
        .bind(doc_id)
        .fetch_one(conn)
        .await
}

/// The job that makes the content of a document of this category.
pub fn kind_for(category: &str) -> &'static str {
    if category == "pdf" {
        EXTRACT_PDF
    } else {
        FETCH_ARTICLE
    }
}

// ---------------------------------------------------------------- worker

/// What a job run gives.
pub enum Outcome {
    Done(Option<String>),
    /// A failure that can pass, such as a network error.
    Retry(String),
    /// A failure that will not pass if the job runs again.
    Fail(String),
}

pub struct Config {
    pub pdf_timeout: StdDuration,
}

impl Config {
    pub fn from_env() -> Self {
        let secs = std::env::var("MARGIN_PDF_TIMEOUT_SECS").ok().and_then(|v| v.parse::<u64>().ok()).filter(|s| *s > 0).unwrap_or(60);
        Config { pdf_timeout: StdDuration::from_secs(secs) }
    }
}

/// Runs jobs one at a time, until `stop` becomes true. A job that runs at that time goes back to the queue.
pub async fn run_worker(state: AppState, config: Config, mut stop: tokio::sync::watch::Receiver<bool>) {
    let config = std::sync::Arc::new(config);
    while !*stop.borrow() {
        let job = match next_job(&state).await {
            Ok(Ok(job)) => job,
            Ok(Err(wait)) => {
                // Sleep until a job is added, the next retry is due, or the slow timer fires.
                tokio::select! {
                    _ = state.jobs.notified() => {}
                    _ = tokio::time::sleep(wait) => {}
                    _ = stop.changed() => {}
                }
                continue;
            }
            Err(e) => {
                tracing::error!("jobs: could not read the queue: {e}");
                tokio::select! {
                    _ = tokio::time::sleep(StdDuration::from_secs(5)) => {}
                    _ = stop.changed() => {}
                }
                continue;
            }
        };

        // The job runs in its own task: a panic ends that task, not the worker.
        let started = std::time::Instant::now();
        let (st, cfg, j) = (state.clone(), config.clone(), job.clone());
        let mut task = tokio::spawn(async move { run_job(&st, &cfg, &j).await });
        let result = tokio::select! {
            r = &mut task => r,
            _ = until_stopped(&mut stop) => {
                // The end of the task drops its transaction, which is then rolled back, and its PDF reader, which is stopped.
                task.abort();
                let _ = task.await;
                let done = async { put_back_job(&mut *state.db.acquire().await?, job.id).await };
                match done.await {
                    Ok(()) => tracing::info!("jobs: {} for {} goes back to the queue", job.kind, job.target()),
                    // The next start does the same.
                    Err(e) => tracing::warn!("jobs: could not put job {} back: {e}", job.id),
                }
                return;
            }
        };
        let outcome = match result {
            Ok(o) => o,
            Err(e) => {
                tracing::error!("jobs: {} for {} stopped unexpectedly: {e}", job.kind, job.target());
                Outcome::Fail("Margin had an internal problem with this document.".into())
            }
        };
        let ms = started.elapsed().as_millis();
        // The database can be away for a moment.
        let mut recorded = false;
        for attempt in 1..=5 {
            if gave_way(&job) != 0 {
                break;
            }
            let result = tokio::select! {
                r = record(&state, &job, &outcome, ms) => r,
                // A last failure can wait for its turn, and the server must not wait for that. The next start runs the job again.
                _ = until_stopped(&mut stop), if !matches!(outcome, Outcome::Done(_)) => break,
            };
            match result {
                Ok(()) => recorded = true,
                // Recording a last failure needs a turn too.
                Err(_) if gave_way(&job) != 0 => {}
                Err(e) => {
                    tracing::error!("jobs: could not record the result of job {} (attempt {attempt}): {e}", job.id);
                    tokio::time::sleep(RECORD_PAUSE * attempt).await;
                    continue;
                }
            }
            break;
        }
        // Without this the job would stay on `running` until a restart. If this fails too, it does.
        if !recorded {
            let at = Utc::now() + Duration::seconds(gave_way(&job).max(PATIENCE.1));
            let done = async { give_way(&mut *state.db.acquire().await?, job.id, at).await };
            match done.await {
                Ok(()) => tracing::info!("jobs: {} for {} goes back to the queue until {}", job.kind, job.target(), db::ts(at)),
                Err(e) => tracing::error!("jobs: could not put job {} back: {e}", job.id),
            }
        }
        if job.kind == IMPORT_CONTENT {
            content::remove_finished(&state).await;
        }
    }
}

fn gave_way(job: &Job) -> i64 {
    job.gave_way.0.load(Relaxed)
}

/// Waits until the server has to stop.
pub async fn until_stopped(stop: &mut tokio::sync::watch::Receiver<bool>) {
    let _ = stop.wait_for(|s| *s).await;
}

/// The next job, or how long to wait for one.
async fn next_job(state: &AppState) -> sqlx::Result<Result<Job, StdDuration>> {
    let busy = state.turns.busy();
    let mut conn = state.db.acquire().await?;
    if let Some(job) = claim_next(&mut conn, Utc::now(), &busy).await? {
        return Ok(Ok(job));
    }
    // Nothing says when a busy user is ready, so look again soon.
    let mut wait = StdDuration::from_millis(if busy.is_empty() { 30_000 } else { 200 });
    if let Some(at) = next_run_after(&mut conn).await? {
        let until = (at - Utc::now()).to_std().unwrap_or(StdDuration::ZERO);
        wait = wait.min(until.max(StdDuration::from_millis(if busy.is_empty() { 50 } else { 200 })));
    }
    Ok(Err(wait))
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
    fn from_token(&self) -> bool {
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

async fn record(state: &AppState, job: &Job, outcome: &Outcome, ms: u128) -> sqlx::Result<()> {
    let now = Utc::now();
    let msg = match outcome {
        // The result is in the library already, so this changes only the job. It needs no turn and no lock of the document.
        Outcome::Done(note) => {
            let mut tx = db::begin(&state.db).await?;
            complete(&mut tx, job.id, note.as_deref(), now).await?;
            tx.commit().await?;
            tracing::info!("jobs: {} for {} done in {ms} ms", job.kind, job.target());
            return Ok(());
        }
        // The same. The document stays as it is until the last attempt.
        Outcome::Retry(msg) if job.attempts < MAX_ATTEMPTS => {
            let msg = db::clean(msg);
            let mut tx = db::begin(&state.db).await?;
            let next = fail(&mut tx, job.id, &msg, true, now).await?;
            tx.commit().await?;
            if let FailOutcome::Retry(at) = next {
                tracing::warn!(
                    "jobs: {} for {} failed (attempt {}): {msg} Next attempt at {}",
                    job.kind,
                    job.target(),
                    job.attempts,
                    db::ts(at)
                );
            }
            return Ok(());
        }
        Outcome::Retry(msg) | Outcome::Fail(msg) => db::clean(msg),
    };
    let mut tx = change_with_result(state, job).await?;
    // The document before the job, as when a document is deleted together with its jobs. The other order could
    // make the two wait for each other.
    if let Some(doc_id) = &job.doc_id {
        lock_title(&mut tx, doc_id).await?;
    }
    fail(&mut tx, job.id, &msg, false, now).await?;
    give_up(&mut tx, job, &msg, now).await?;
    tx.commit().await?;
    tracing::warn!("jobs: {} for {} failed: {msg}", job.kind, job.target());
    Ok(())
}

/// Shows in the library that a job failed for good.
async fn give_up(conn: &mut PgConnection, job: &Job, msg: &str, now: DateTime<Utc>) -> sqlx::Result<()> {
    if job.kind == FETCH_FULL_TEXT {
        return full_text::give_up(conn, job, now).await;
    }
    // A feed keeps its row. Its `last_error` was set when the fetch failed, if the user was not busy then.
    if let Some(feed_id) = &job.feed_id {
        sqlx::query("UPDATE feeds SET last_error = coalesce(last_error, $1) WHERE id = $2 AND user_id = $3")
            .bind(msg)
            .bind(feed_id)
            .bind(&job.user_id)
            .execute(&mut *conn)
            .await?;
    }
    if let Some(doc_id) = job.doc_id.as_ref().filter(|_| job.kind == REFLOW_PDF) {
        // Nobody could read the file, so this says nothing about the PDF.
        return not_tried(conn, &job.user_id, doc_id).await;
    }
    // An article is good without its images, and one that has the bytes of a PDF stays as it is (`refetch_pdf`).
    if let Some(doc_id) = job.doc_id.as_ref().filter(|_| !matches!(job.kind.as_str(), FETCH_IMAGES | REFETCH_PDF)) {
        sqlx::query("UPDATE documents SET status = 'failed', error = $1, updated_at = $2 WHERE id = $3")
            .bind(msg)
            .bind(db::now())
            .bind(doc_id)
            .execute(conn)
            .await?;
    }
    Ok(())
}

async fn run_job(state: &AppState, config: &Config, job: &Job) -> Outcome {
    match job.kind.as_str() {
        FETCH_ARTICLE => fetch_article(state, job).await,
        READ_HTML => read_html(state, job).await,
        EXTRACT_PDF => extract_pdf(state, config, job).await,
        REFLOW_PDF => reflow_pdf(state, config, job).await,
        REFRESH_FEED => refresh_feed(state, job).await,
        IMPORT_CONTENT => import_content(state, job).await,
        FETCH_IMAGES => match images::store_images(state, job).await {
            Ok(note) => Outcome::Done(Some(note)),
            // The database or the disk. An image that cannot be fetched is only left out.
            Err(e) => Outcome::Retry(format!("Margin could not store the images ({e:#}).")),
        },
        FETCH_FULL_TEXT => full_text::run(state, job).await,
        REFETCH_PDF => refetch_pdf(state, job).await,
        other => Outcome::Fail(format!("Margin does not know the job \"{other}\".")),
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

/// Turns a fetch error into a sentence for the user, and says whether a new attempt can help.
pub fn classify_fetch_error(e: &anyhow::Error) -> (String, bool) {
    if let Some(refused) = net::refused(e) {
        return (refused.to_string(), false);
    }
    if let Some(unusable) = e.downcast_ref::<fetch::Unusable>() {
        return (unusable.to_string(), unusable.can_pass());
    }
    if let Some(re) = e.downcast_ref::<reqwest::Error>() {
        if let Some(status) = re.status() {
            let code = status.as_u16();
            return match code {
                429 => ("The site asked Margin to slow down (429). Try again later.".into(), true),
                500..=599 => (format!("The site had a problem ({code}). Try again later."), true),
                404 | 410 => (format!("The page was not found ({code})."), false),
                401 | 403 => (format!("The site did not let Margin read this page ({code})."), false),
                _ => (format!("The site returned an error ({code})."), false),
            };
        }
        if re.is_timeout() {
            return ("The site took too long to answer.".into(), true);
        }
        if re.is_connect() {
            return ("Margin could not connect to the site.".into(), true);
        }
        return ("Margin could not download the page.".into(), true);
    }
    ("Margin could not download the page.".into(), false)
}

/// An article that was found in a page.
pub struct Article {
    /// The address of the page: the one that answered, or the one that a client sent it under.
    page_url: String,
    pub parsed: parser::Parsed,
    /// The address of the original, if the page is a copy in a web archive.
    original: Option<String>,
}

/// What was at an address.
pub enum Read {
    Page(Article),
    /// Only its first bytes are here.
    Pdf(fetch::PdfAnswer),
}

/// How a job ends after this error of a fetch.
fn fetch_failed(url: &str, e: &anyhow::Error) -> Outcome {
    tracing::debug!("fetch {url}: {e:#}");
    let (msg, retry) = classify_fetch_error(e);
    if retry {
        Outcome::Retry(msg)
    } else {
        Outcome::Fail(msg)
    }
}

/// Fetches a page and finds the article in it, or the start of a PDF. The error says how the job ends.
pub async fn read_page(state: &AppState, url: &str) -> Result<Read, Outcome> {
    // A thread is read from its beginning, also if the link goes to its second page.
    let first = hackernews::first_page(url);
    let fetched = fetch::fetch(&state.http, first.as_deref().unwrap_or(url)).await.map_err(|e| fetch_failed(url, &e))?;
    let html = match fetched.body {
        fetch::Body::Pdf(pdf) => return Ok(Read::Pdf(pdf)),
        fetch::Body::Html(html) => html,
    };
    match find_article(Some(&state.http), html, fetched.url).await {
        Ok(article) => Ok(Read::Page(article)),
        Err(NoArticle::ArchiveClosed) => Err(Outcome::Fail(ARCHIVE_CLOSED.into())),
        Err(NoArticle::Broken(e)) => {
            tracing::warn!("could not parse {url}: {e}");
            Err(no_article())
        }
    }
}

fn no_article() -> Outcome {
    Outcome::Fail("Margin could not find an article on this page.".into())
}

/// For a page that the server fetched.
const ARCHIVE_CLOSED: &str =
    "Margin could not get the archived page. The archive may have asked for a captcha. Open the page in your browser and save it from there.";
/// For a page that a client sent.
const SENT_WITHOUT_COPY: &str =
    "This page of the archive has no archived article in it. If it showed a captcha, pass it in your browser and save the page again.";

/// Why there is no article in a page.
enum NoArticle {
    /// A page of archive.today without an archived page in it.
    ArchiveClosed,
    /// Something went wrong. The text is for the log.
    Broken(String),
}

/// Finds the article in a page. `url` is the address of the page, and the base of its relative addresses. With `http` the server fetched
/// the page itself. Then the other pages of a long discussion are fetched too. A page that an archive gives in the place of a copy, such
/// as a captcha, is an error, also if a client sent it: a document that failed is filled in by the next page that is sent, and one with
/// the captcha as its text would keep that.
async fn find_article(http: Option<&net::Fetcher>, html: String, url: String) -> Result<Article, NoArticle> {
    let html = Arc::new(html);
    if let Some(parsed) = hackernews::read(http, &url, html.clone()).await {
        return Ok(Article { page_url: url, parsed, original: None });
    }
    // Article extraction is CPU work. It runs off the async threads.
    let work = tokio::task::spawn_blocking(move || match archive::read(&html, &url) {
        archive::Page::Copy { original, html } => parser::parse_article(&html, &original).map(|mut parsed| {
            // The parser gives the address as the title of a page that has none.
            if parsed.title == original {
                parsed.title.clear();
            }
            Some(Article { page_url: url, parsed, original: Some(original) })
        }),
        archive::Page::Closed => Ok(None),
        archive::Page::Other => parser::parse_article(&html, &url).map(|parsed| Some(Article { page_url: url, parsed, original: None })),
    });
    match work.await {
        Ok(Ok(Some(article))) => Ok(article),
        Ok(Ok(None)) => Err(NoArticle::ArchiveClosed),
        Ok(Err(e)) => Err(NoArticle::Broken(format!("{e:#}"))),
        Err(e) => Err(NoArticle::Broken(format!("the article parser failed: {e}"))),
    }
}

async fn fetch_article(state: &AppState, job: &Job) -> Outcome {
    let url = match live_doc(state, job.doc()).await {
        Ok(Some((url, _))) => url,
        Ok(None) => return Outcome::Done(Some("the document was deleted".into())),
        Err(e) => return Outcome::Retry(format!("Margin could not read its database ({e}).")),
    };
    let Some(url) = url else { return Outcome::Fail("This document has no address.".into()) };

    let stored = match read_page(state, &url).await {
        Ok(Read::Page(article)) => store_article(state, job, &url, article, false).await,
        Ok(Read::Pdf(pdf)) => match download(state, pdf).await {
            Ok(file) => store_fetched_pdf(state, job, &url, &file).await,
            Err(e) => return fetch_failed(&url, &e),
        },
        Err(outcome) => return outcome,
    };
    stored_or_retry(stored)
}

/// Downloads a PDF into the store. If no document points to the file in the end, the sweep takes it.
async fn download(state: &AppState, pdf: fetch::PdfAnswer) -> anyhow::Result<blobs::Stored> {
    if !fetch::has_space(&state.data_dir) {
        tracing::warn!("a PDF is not downloaded: there is too little free space in {}", state.data_dir.display());
        return Err(fetch::Unusable::NoSpace.into());
    }
    let file = pdf.save(&state.data_dir).await?;
    file.store(state, blobs::PDF).await.map_err(|e| {
        tracing::error!("could not store a PDF: {e:#}");
        fetch::Unusable::Broken.into()
    })
}

/// Makes the document of a link that goes to a PDF a PDF, as an upload does. Returns a note if the document is gone.
async fn store_fetched_pdf(state: &AppState, job: &Job, url: &str, file: &blobs::Stored) -> sqlx::Result<Option<String>> {
    let mut tx = change_with_result(state, job).await?;
    let Some(title) = lock_title(&mut tx, job.doc()).await? else { return Ok(Some("the document was deleted".into())) };
    become_pdf(&mut tx, job, &title, Some(url), file).await?;
    tx.commit().await?;
    Ok(None)
}

/// Fetches the PDF of a document that has the bytes of one as its text. The document stays as it is if there is no PDF at its address.
/// Only an answer that would be the same the next time leaves a mark (`refetch_tried`). After a failure that can pass, such as a site
/// that is away for a day, the next start tries again.
async fn refetch_pdf(state: &AppState, job: &Job) -> Outcome {
    let work = async {
        let sql = format!("SELECT url FROM documents d WHERE id = $1 AND user_id = $2 AND {PDF_AS_TEXT}");
        let url: Option<Option<String>> =
            sqlx::query_scalar(AssertSqlSafe(sql)).bind(job.doc()).bind(&job.user_id).fetch_optional(&state.db).await?;
        let Some(Some(url)) = url else {
            refetch_tried(state, job, Only::WithHighlights).await?;
            return Ok(Outcome::Done(Some("nothing to do any more".into())));
        };
        let found = match fetch::fetch(&state.http, &url).await {
            Ok(fetch::Fetched { body: fetch::Body::Pdf(pdf), .. }) => download(state, pdf).await,
            Ok(_) => {
                refetch_tried(state, job, Only::Always).await?;
                return Ok(Outcome::Fail("There is no PDF at this address any more.".into()));
            }
            Err(e) => Err(e),
        };
        let file = match found {
            Ok(file) => file,
            Err(e) => {
                let can_pass = classify_fetch_error(&e).1 || e.downcast_ref::<fetch::Unusable>().is_some_and(|u| u.is_of_now());
                if !can_pass {
                    refetch_tried(state, job, Only::Always).await?;
                }
                return Ok(fetch_failed(&url, &e));
            }
        };
        if replace_text_with_pdf(state, job, &url, &file).await? {
            return Ok(Outcome::Done(None));
        }
        refetch_tried(state, job, Only::WithHighlights).await?;
        Ok::<_, sqlx::Error>(Outcome::Done(Some("nothing to do any more".into())))
    };
    work.await.unwrap_or_else(|e| Outcome::Retry(format!("Margin could not store the document ({e}).")))
}

/// Makes the document of `refetch_pdf` a PDF. False if it is not such a document any more.
async fn replace_text_with_pdf(state: &AppState, job: &Job, url: &str, file: &blobs::Stored) -> sqlx::Result<bool> {
    let mut tx = change_with_result(state, job).await?;
    let Some(title) = lock_title(&mut tx, job.doc()).await? else { return Ok(false) };
    // A statement of its own, after the lock: it has to see a highlight that was made while this waited for the lock. The place in
    // the bytes says nothing about the PDF.
    let sql = format!(
        "UPDATE documents d SET content_html = '', from_token = FALSE, word_count = 0, {}, reading_progress = 0, furthest_progress = 0, organized_at = NULL, organize_version = NULL
         WHERE id = $1 AND user_id = $2 AND {PDF_AS_TEXT}",
        db::unless_edited("excerpt", "NULL")
    );
    if sqlx::query(AssertSqlSafe(sql)).bind(job.doc()).bind(&job.user_id).execute(&mut *tx).await?.rows_affected() == 0 {
        return Ok(false);
    }
    become_pdf(&mut tx, job, &title, Some(url), file).await?;
    tx.commit().await?;
    Ok(true)
}

/// The condition for `documents d` that has the bytes of a PDF as its text, and can be fetched again. The bytes themselves are lost:
/// what was not text was replaced when they were stored. An import left them bare, and the article parser put them in elements. A page
/// from an API token never counts: its text can only look like that, and it must not make the server ask a site later.
const PDF_AS_TEXT: &str = "d.category = 'article' AND d.status = 'ready' AND d.deleted_at IS NULL AND d.pdf_refetched_at IS NULL AND NOT d.from_token AND d.url ~* '^https?://'
    AND left(d.content_html, 200) ~ '^(\\s|<[a-z][^>]*>)*%PDF-[0-9]' AND NOT EXISTS (SELECT 1 FROM highlights h WHERE h.doc_id = d.id)";

/// Adds a job for each document whose text is the bytes of a PDF, for all users. Each start tries those that have no
/// final answer yet (`refetch_tried`). Returns how many.
pub async fn enqueue_pdfs_as_text(state: &AppState, now: DateTime<Utc>) -> sqlx::Result<u64> {
    let sql = format!(
        "INSERT INTO jobs (kind, doc_id, priority, run_after, created_at, user_id)
         SELECT $1, d.id, $2, $3, $3, d.user_id FROM documents d WHERE {PDF_AS_TEXT}
            AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.doc_id = d.id AND j.kind = $1 AND j.status IN ('queued', 'running'))
         ORDER BY d.saved_at DESC, d.id"
    );
    Ok(sqlx::query(AssertSqlSafe(sql)).bind(REFETCH_PDF).bind(PRIORITY_OLD).bind(now).execute(&state.db).await?.rows_affected())
}

/// Runs `enqueue_pdfs_as_text`, wakes the worker and says in the log what happened.
pub async fn enqueue_pdfs_as_text_and_log(state: &AppState) {
    match enqueue_pdfs_as_text(state, Utc::now()).await {
        Ok(0) => {}
        Ok(n) => {
            state.jobs.notify_one();
            tracing::info!("jobs: {n} PDFs that were stored as articles are fetched again");
        }
        Err(e) => tracing::warn!("could not look for PDFs that were stored as articles; the next start tries again: {e}"),
    }
}

/// Which documents `refetch_tried` marks.
#[derive(PartialEq)]
enum Only {
    Always,
    /// Not one that is in the Trash or changed in another way: that can come back.
    WithHighlights,
}

/// The document keeps what it has, and no start tries it again.
async fn refetch_tried(state: &AppState, job: &Job, only: Only) -> sqlx::Result<()> {
    let mut tx = change_with_result(state, job).await?;
    sqlx::query(
        "UPDATE documents d SET pdf_refetched_at = $1 WHERE id = $2 AND user_id = $3 AND category = 'article'
            AND (NOT $4 OR EXISTS (SELECT 1 FROM highlights h WHERE h.doc_id = d.id))",
    )
    .bind(db::now())
    .bind(job.doc())
    .bind(&job.user_id)
    .bind(only == Only::WithHighlights)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// The whole discussion of an item page of Hacker News, with the address that answered. Nothing if this is the address of another page,
/// or if the site does not give the discussion now, for whatever reason: a page that says to slow down is no discussion either.
async fn fetch_discussion(state: &AppState, job: &Job, url: &str) -> Option<Article> {
    let first = hackernews::first_page(url)?;
    let found = match fetch::fetch(&state.http, &first).await {
        Ok(fetch::Fetched { url, body: fetch::Body::Html(html) }) => {
            hackernews::read(Some(&state.http), &url, Arc::new(html)).await.map(|parsed| Article { page_url: url, parsed, original: None })
        }
        Ok(_) => None,
        // Without the address, as below.
        Err(e) => {
            tracing::warn!("the discussion of {} could not be fetched: {}", job.doc(), classify_fetch_error(&e).0);
            return None;
        }
    };
    if found.is_none() {
        tracing::warn!("the site did not give the discussion of {}", job.doc());
    }
    found
}

/// The same as `fetch_article`, with the HTML that the client sent in the place of a request to the site. Only a discussion on Hacker
/// News comes from the site if it can, because the client has one page of it.
async fn read_html(state: &AppState, job: &Job) -> Outcome {
    let work = async {
        let Some((url, _)) = live_doc(state, job.doc()).await? else { return Ok(None) };
        let html: Option<String> =
            sqlx::query_scalar("SELECT s.html FROM supplied_html s JOIN jobs j ON j.id = s.job_id WHERE j.id = $1 AND j.user_id = $2")
                .bind(job.id)
                .bind(&job.user_id)
                .fetch_optional(&state.db)
                .await?;
        Ok::<_, sqlx::Error>(Some((url, html)))
    };
    let (url, html) = match work.await {
        Ok(Some((Some(url), Some(html)))) => (url, html),
        Ok(Some((None, _))) => return Outcome::Fail("This document has no address.".into()),
        Ok(Some((_, None))) => return Outcome::Fail("The page that was sent to Margin is gone.".into()),
        Ok(None) => return Outcome::Done(Some("the document was deleted".into())),
        Err(e) => return Outcome::Retry(format!("Margin could not read its database ({e}).")),
    };
    // The one thing that this job asks a site for. The address has the host and the path of the site and the id of the item, and nothing
    // from the HTML. If the site does not give the discussion, the page that was sent is good enough, so there is no later attempt. Each
    // run of the job asks once: one that has the discussion and cannot store it runs again, and asks again, as `fetch_article` does.
    if let Some(article) = fetch_discussion(state, job, &url).await {
        // This text is from the site, whoever sent the page.
        return stored_or_retry(store_article(state, job, &url, article, false).await);
    }
    // It came as text, so the bytes of the file are lost. "Try again" fetches the address, and that can give a PDF.
    if fetch::is_binary(html.as_bytes()) {
        return Outcome::Fail(
            "What was sent to Margin is a file and not a web page. Try again to let Margin fetch the address itself.".into(),
        );
    }
    // Nothing is fetched from here on, so a discussion that the site did not give has only the page that was sent.
    // `url` is where the page is from, because only a document that failed is read again, and one with `read_from` never fails:
    // `store_article` sets that together with `ready`, and the jobs that can come later do not change the status. Code that changes this must
    // read the page under `coalesce(read_from, url)`, here and in `store_article`. Else the images of a page from a token would be asked
    // for on the site of the original.
    let article = match find_article(None, html, url.clone()).await {
        Ok(article) => article,
        Err(NoArticle::ArchiveClosed) => return Outcome::Fail(SENT_WITHOUT_COPY.into()),
        Err(NoArticle::Broken(e)) => {
            // Without the address: this page can be behind a login, and its address can have a token in it.
            tracing::warn!("could not parse the supplied page of {}: {e}", job.doc());
            return no_article();
        }
    };
    stored_or_retry(store_article(state, job, &url, article, job.from_token()).await)
}

/// How a job ends after its page was stored, or not.
fn stored_or_retry(stored: sqlx::Result<Option<String>>) -> Outcome {
    match stored {
        Ok(note) => Outcome::Done(note),
        Err(e) => Outcome::Retry(format!("Margin could not store the page ({e}).")),
    }
}

/// Stores a page. The job is done in the same transaction, so a page that is stored is never read again. `from_token`: an API token
/// sent this text.
///
/// `url` is the address of the document. If that is one of a web archive, the document gets the address of the original here
/// (`take_original`), and `url` becomes the address that the text was read from. If the original is in the library and failed, that
/// document gets the text (`failed_original`), and the one of the job is deleted.
async fn store_article(state: &AppState, job: &Job, url: &str, article: Article, from_token: bool) -> sqlx::Result<Option<String>> {
    let Article { page_url, parsed, original } = article;
    let mut tx = change_with_result(state, job).await?;
    // Before the document is locked, as a save does it.
    if original.is_some() {
        db::lock(&mut tx, db::Lock::AddLinks, &job.user_id).await?;
    }
    let Some(title) = lock_title(&mut tx, job.doc()).await? else { return Ok(Some("the document was deleted".into())) };
    // The parser gives the address as the title of a page that has none.
    let page_title = if parsed.title == page_url { String::new() } else { db::clean(parsed.title) };
    let original = original.map(|found| db::clean(archive::original_of(url, &found)));
    let filled = match &original {
        Some(original) => failed_original(&mut tx, job, url, original).await?,
        None => None,
    };
    let swapped = match &original {
        Some(original) if filled.is_none() => take_original(&mut tx, job, url, original).await?,
        _ => false,
    };
    // The document that gets the text.
    let doc = filled.as_ref().map_or(job.doc(), |to| &to.id);
    let title = if let Some(to) = &filled {
        fill_original(&mut tx, job, url, to).await?;
        // As if the client had sent the page of the original (`enqueue_supplied` in api.rs). `title` is the one from the client, if any.
        let first = if to.imported { Some(to.title.clone()) } else { job.first_title() };
        let found = article_title(&to.title, &to.url, first.as_deref(), &page_title);
        if found == to.url && title != url {
            title
        } else {
            found
        }
    } else {
        let found = article_title(&title, url, job.first_title().as_deref(), &page_title);
        // A page without a title still has its address there.
        match original {
            Some(original) if swapped && found == url => original,
            _ => found,
        }
    };
    let published = parsed.published_at.map(db::clean);
    let image = parsed.image_url.map(db::clean);
    let metadata = [
        ("title", "$1"),
        ("author", "$2"),
        ("site_name", "$3"),
        ("excerpt", "$4"),
        ("image_url", "coalesce($5, image_url)"),
        ("published_at", "$6"),
    ];
    let metadata = metadata.map(|(column, value)| db::unless_edited(column, value)).join(", ");
    let sql = format!(
        "UPDATE documents SET {metadata}, published_time = CASE WHEN 'published_at' = ANY (edited_fields) THEN published_time ELSE $7 END,
            content_html = $8, from_token = $12, read_from = CASE WHEN $13 THEN read_from END, read_from_key = CASE WHEN $13 THEN read_from_key END,
            word_count = $9, status = 'ready', error = NULL, updated_at = $10,
            organized_at = NULL, organize_version = NULL
         WHERE id = $11 RETURNING title, author"
    );
    let (title, author): (String, Option<String>) = sqlx::query_as(AssertSqlSafe(sql))
        .bind(&title)
        .bind(parsed.author.map(db::clean))
        .bind(parsed.site_name.map(db::clean))
        .bind(parsed.excerpt.map(db::clean))
        .bind(image)
        .bind(&published)
        .bind(published.as_deref().and_then(import::parse_date))
        .bind(db::clean(parsed.content_html))
        .bind(parsed.word_count)
        .bind(db::now())
        .bind(doc)
        .bind(from_token)
        .bind(swapped || filled.is_some())
        .fetch_one(&mut *tx)
        .await?;
    db::index_doc(&mut tx, doc, &title, author.as_deref(), &db::clean(parsed.content_text)).await?;
    // The worker sees the job by itself: it looks at the queue after each job. An earlier job for the images can be there only if the
    // document had another text, and then it does not count. Copies of the images of that text stay in `document_images` and count for
    // `images::MAX_TOTAL`. `full_text::replace` deletes them, because there it happens all the time.
    enqueue_images_of_new_text(&mut tx, &job.user_id, doc, job.image_priority(), Utc::now()).await?;
    if filled.is_some() {
        // This job and its HTML go with the document. The worker then finds no row to end, which is no error (`complete`).
        sqlx::query("DELETE FROM documents WHERE id = $1 AND user_id = $2").bind(job.doc()).bind(&job.user_id).execute(&mut *tx).await?;
    } else {
        complete(&mut tx, job.id, None, Utc::now()).await?;
    }
    tx.commit().await?;
    Ok(None)
}

/// A document that failed, and gets the text of its copy in a web archive.
#[derive(sqlx::FromRow)]
struct FailedOriginal {
    id: String,
    title: String,
    /// As it was saved.
    url: String,
    /// Its title is from an import, so it is provisional.
    imported: bool,
}

/// The document of the original, if the text of the archived copy that this job read under `url` belongs in there: the one that a save
/// of the original would take, if such a save would read it again (`save_page` in api.rs has the same rule). The document of the job is
/// deleted after that, so it must have nothing of the user. The transaction must have the lock `AddLinks`, and the document of the job
/// must be locked. This one is locked here.
async fn failed_original(conn: &mut PgConnection, job: &Job, url: &str, original: &str) -> sqlx::Result<Option<FailedOriginal>> {
    if !archive::is_archive(url) {
        return Ok(None);
    }
    // Its tags and its location go with the text (`fill_original`).
    let empty: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM documents d WHERE d.id = $1 AND d.user_id = $2 AND d.url = $3 AND d.deleted_at IS NULL
            AND d.category = 'article' AND d.feed_id IS NULL AND d.location != 'feed' AND d.file_hash IS NULL AND d.file_path IS NULL
            AND coalesce(d.note, '') = '' AND d.edited_fields = '{}' AND d.reading_progress = 0 AND d.furthest_progress = 0
            AND NOT EXISTS (SELECT 1 FROM highlights h WHERE h.doc_id = d.id) AND NOT EXISTS (SELECT 1 FROM shares s WHERE s.doc_id = d.id))",
    )
    .bind(job.doc())
    .bind(&job.user_id)
    .bind(url)
    .fetch_one(&mut *conn)
    .await?;
    if !empty {
        return Ok(None);
    }
    let sql = format!(
        "SELECT id, title, url, import_id IS NOT NULL AS imported, status = 'failed' AND category != 'pdf' AS reads_again FROM documents d
         WHERE {} AND user_id = $3 AND id != $4 AND deleted_at IS NULL AND location != 'feed'
         ORDER BY url = $1 DESC, saved_at DESC, id LIMIT 1 FOR NO KEY UPDATE",
        address::same("$2", "$1")
    );
    let row = sqlx::query(AssertSqlSafe(sql))
        .bind(original)
        .bind(address::key(original))
        .bind(&job.user_id)
        .bind(job.doc())
        .fetch_optional(conn)
        .await?;
    let Some(row) = row.filter(|row| row.get("reads_again")) else { return Ok(None) };
    sqlx::FromRow::from_row(&row).map(Some)
}

/// What the document of the original gets beside the text: where that is from, the tags of the copy, and the place at the top, as when the
/// user saves the original again. A copy from an import has its own date, which says nothing about this one. It stays in
/// its location, except if the user moved the copy after the save.
async fn fill_original(conn: &mut PgConnection, job: &Job, url: &str, to: &FailedOriginal) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE documents SET read_from = $3, read_from_key = $4,
            location = coalesce((SELECT location FROM documents WHERE id = $5 AND user_id = $2 AND location != $7), location),
            saved_at = CASE WHEN (SELECT import_id IS NOT NULL FROM documents WHERE id = $5 AND user_id = $2) THEN saved_at ELSE $6 END
         WHERE id = $1 AND user_id = $2",
    )
    .bind(&to.id)
    .bind(&job.user_id)
    .bind(url)
    .bind(address::key(url))
    .bind(job.doc())
    .bind(db::now())
    .bind(job.first_location())
    .execute(&mut *conn)
    .await?;
    sqlx::query("INSERT INTO doc_tags (doc_id, name) SELECT $1, name FROM doc_tags WHERE doc_id = $2 ON CONFLICT DO NOTHING")
        .bind(&to.id)
        .bind(job.doc())
        .execute(conn)
        .await?;
    Ok(())
}

/// Gives a document that was saved under the address of an archive (`url`) the address of the original, and keeps the other one in
/// `read_from`. Not if the user has a document with that address already: one page is one document, and this one keeps the address of the
/// archive. An item of a feed keeps the address that the feed knows it by. The transaction must have the lock `AddLinks`, and the
/// document must be locked. True if the document has the new address.
async fn take_original(conn: &mut PgConnection, job: &Job, url: &str, original: &str) -> sqlx::Result<bool> {
    // The address can be one that only leads to an archive. It stays, so that the next save of it finds the document.
    if !archive::is_archive(url) {
        return Ok(false);
    }
    let sql = format!(
        "UPDATE documents o SET url = $4, url_key = $5, read_from = $3, read_from_key = $6
         WHERE o.id = $1 AND o.user_id = $2 AND o.url = $3 AND o.category = 'article' AND o.feed_id IS NULL AND o.location != 'feed'
            AND NOT EXISTS (SELECT 1 FROM documents d WHERE {} AND d.user_id = $2 AND d.id != $1 AND d.deleted_at IS NULL AND d.location != 'feed')",
        address::same("$5", "$4")
    );
    let done = sqlx::query(AssertSqlSafe(sql))
        .bind(job.doc())
        .bind(&job.user_id)
        .bind(url)
        .bind(original)
        .bind(address::key(original))
        .bind(address::key(url))
        .execute(conn)
        .await?;
    Ok(done.rows_affected() == 1)
}

/// The title of a document after its page was read. The title of the page replaces a provisional title: the
/// address, or the title that the job started with (an imported title). A title that the user changed in the
/// meantime stays, and so does the current title when the page has none. (`edited_fields` protects such a title too. This
/// also covers the titles from before there was that column.)
pub fn article_title(current: &str, url: &str, first: Option<&str>, parsed: &str) -> String {
    let provisional = current == url || first.is_some_and(|f| f == current);
    if provisional && !parsed.trim().is_empty() {
        parsed.to_string()
    } else {
        current.to_string()
    }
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

/// Fetches one feed and stores its newest entries. A failure is kept in `last_error`, as the periodic refresh does.
async fn refresh_feed(state: &AppState, job: &Job) -> Outcome {
    let Some(feed_id) = job.feed_id.as_deref() else { return Outcome::Fail("This job has no feed.".into()) };
    let row: sqlx::Result<Option<(String, String)>> =
        sqlx::query_as("SELECT url, title FROM feeds WHERE id = $1").bind(feed_id).fetch_optional(&state.db).await;
    let (url, title) = match row {
        Ok(Some(r)) => r,
        Ok(None) => return Outcome::Done(Some("the feed was removed".into())),
        Err(e) => return Outcome::Retry(format!("Margin could not read its database ({e}).")),
    };
    match feeds::fetch_feed(&state.http, &url).await {
        Ok((final_url, feed)) => {
            // A new subscription starts with its 20 most recent items.
            match feeds::store_entries(state, Some((job, &final_url)), feed_id, &title, &feed, 20).await {
                Ok(n) => Outcome::Done(Some(format!("{n} items"))),
                Err(e) => Outcome::Retry(format!("Margin could not store the feed ({e:#}).")),
            }
        }
        Err(e) => {
            tracing::debug!("feed {url}: {e:#}");
            feeds::set_error(state, Some(PATIENCE.0), &job.user_id, feed_id, &e).await;
            let (msg, retry) = classify_fetch_error(&e);
            if retry {
                Outcome::Retry(msg)
            } else {
                Outcome::Fail(feeds::error_text(&e))
            }
        }
    }
}

/// Gives a document its content from the ZIP of its import. What the ZIP cannot give is fetched from the web.
async fn import_content(state: &AppState, job: &Job) -> Outcome {
    // The import of the document's own user: the database makes sure of it, and the query asks for it too.
    let row: sqlx::Result<Option<(UserId, Option<String>)>> = sqlx::query_as(
        "SELECT d.user_id, i.content_path FROM documents d LEFT JOIN imports i ON i.id = d.import_id AND i.user_id = d.user_id
         WHERE d.id = $1 AND d.deleted_at IS NULL",
    )
    .bind(job.doc())
    .fetch_optional(&state.db)
    .await;
    let (user, zip) = match row {
        Ok(Some(r)) => r,
        Ok(None) => return Outcome::Done(Some("the document was deleted".into())),
        Err(e) => return Outcome::Retry(format!("Margin could not read its database ({e}).")),
    };
    let entry = job.payload.as_ref().and_then(|p| p["entry"].as_str()).map(String::from);
    let (Some(zip), Some(entry)) = (zip, entry) else { return fetch_instead(state, job, &user, "the ZIP file is gone").await };

    let (zip, data_dir) = (state.data_dir.join(zip), state.data_dir.clone());
    // Files and HTML are blocking work. It runs off the async threads.
    let read = tokio::task::spawn_blocking(move || content::read(&zip, &entry, &data_dir)).await;
    let stored = match read {
        Ok(Ok(content::Content::Page(page))) => store_page(state, job, page).await,
        // If no document points to the file in the end, the sweep takes it.
        Ok(Ok(content::Content::Pdf(file))) => match file.store(state, blobs::PDF).await {
            Ok(file) => store_pdf_file(state, job, &file).await,
            Err(e) => return Outcome::Retry(format!("Margin could not store the file ({e:#}).")),
        },
        Ok(Err(content::ReadError::Entry(why))) => return fetch_instead(state, job, &user, &why).await,
        Ok(Err(content::ReadError::Disk(e))) => return Outcome::Retry(format!("Margin could not store the file ({e}).")),
        Err(e) => {
            tracing::warn!("could not read the imported content of {}: {e}", job.doc());
            return fetch_instead(state, job, &user, "the content could not be read").await;
        }
    };
    match stored {
        Ok(note) => Outcome::Done(note),
        Err(e) => Outcome::Retry(format!("Margin could not store the document ({e}).")),
    }
}

/// Stores a page from the ZIP, and the end of the job in the same transaction. The title from the CSV stays.
/// Returns a note if the document is gone.
async fn store_page(state: &AppState, job: &Job, page: content::Page) -> sqlx::Result<Option<String>> {
    let mut tx = change(state, job).await?;
    let Some(title) = lock_title(&mut tx, job.doc()).await? else { return Ok(Some("the document was deleted".into())) };
    let sql = format!(
        "UPDATE documents SET content_html = $1, from_token = FALSE, read_from = NULL, read_from_key = NULL, word_count = $2, {}, {}, status = 'ready', error = NULL, updated_at = $5,
            organized_at = NULL, organize_version = NULL WHERE id = $6 RETURNING author",
        db::unless_edited("excerpt", "$3"),
        db::unless_edited("image_url", "coalesce($4, image_url)"),
    );
    let author: Option<String> = sqlx::query_scalar(AssertSqlSafe(sql))
        .bind(&page.html)
        .bind(page.text.split_whitespace().count() as i64)
        .bind(parser::excerpt_of(&page.text, 280))
        .bind(&page.image)
        .bind(db::now())
        .bind(job.doc())
        .fetch_one(&mut *tx)
        .await?;
    db::index_doc(&mut tx, job.doc(), &title, author.as_deref(), &page.text).await?;
    enqueue_images(&mut tx, &job.user_id, &[job.doc().to_string()], job.image_priority(), Utc::now()).await?;
    complete(&mut tx, job.id, None, Utc::now()).await?;
    tx.commit().await?;
    Ok(None)
}

/// Makes the document a PDF with this file from an import. Returns a note if the document is gone.
async fn store_pdf_file(state: &AppState, job: &Job, file: &blobs::Stored) -> sqlx::Result<Option<String>> {
    let mut tx = change(state, job).await?;
    let Some(title) = lock_title(&mut tx, job.doc()).await? else { return Ok(Some("the document was deleted".into())) };
    become_pdf(&mut tx, job, &title, None, file).await?;
    tx.commit().await?;
    Ok(None)
}

/// Makes a document a PDF with this file, queues the job that reads its text with the priority of this job, and ends this job. The
/// document is `processing` until its text is there. It must be locked, and `title` is the one that it has.
/// `fetched` is the address that the file came from: if the document has no title but its address, it gets the name of the file.
async fn become_pdf(conn: &mut PgConnection, job: &Job, title: &str, fetched: Option<&str>, file: &blobs::Stored) -> sqlx::Result<()> {
    let name = fetched.filter(|url| *url == title).and_then(fetch::file_title);
    let sql = format!(
        "UPDATE documents SET category = 'pdf', from_token = FALSE, read_from = NULL, read_from_key = NULL, file_hash = $1, file_size = $2, {}, status = 'processing', error = NULL, updated_at = $4
         WHERE id = $5 AND user_id = $6 RETURNING url, title, author",
        db::unless_edited("title", "$3")
    );
    let (url, new_title, author): (Option<String>, String, Option<String>) = sqlx::query_as(AssertSqlSafe(sql))
        .bind(&file.hash)
        .bind(file.size as i64)
        .bind(name.as_deref().unwrap_or(title))
        .bind(db::now())
        .bind(job.doc())
        .bind(&job.user_id)
        .fetch_one(&mut *conn)
        .await?;
    // The PDF can have a better title than the name of its file.
    let payload = if new_title != title { pdf_payload(&new_title) } else { imported_pdf_payload(title, url.as_deref()) };
    if fetched.is_some() {
        db::index_doc(&mut *conn, job.doc(), &new_title, author.as_deref(), "").await?;
    }
    enqueue_with(&mut *conn, &job.user_id, EXTRACT_PDF, Target::Doc(job.doc()), Some(&payload), job.priority, Utc::now()).await?;
    complete(conn, job.id, None, Utc::now()).await
}

/// Queues the fetch from the web that the document would have had without the ZIP, and ends this job.
async fn fetch_instead(state: &AppState, job: &Job, user: &UserId, why: &str) -> Outcome {
    let work = async {
        let mut tx = change(state, job).await?;
        if lock_title(&mut tx, job.doc()).await?.is_none() {
            return Ok("the document was deleted".to_string());
        }
        // The title from the CSV, so that a title that the user gave in the meantime stays.
        let payload = job.first_title().map(|t| article_payload(&t));
        enqueue_with(&mut tx, user, FETCH_ARTICLE, Target::Doc(job.doc()), payload.as_ref(), PRIORITY_LOW, Utc::now()).await?;
        let note = format!("{why}: fetched from the web instead");
        complete(&mut tx, job.id, Some(&note), Utc::now()).await?;
        tx.commit().await?;
        Ok::<String, sqlx::Error>(note)
    };
    match work.await {
        Ok(note) => Outcome::Done(Some(note)),
        Err(e) => Outcome::Retry(format!("Margin could not read its database ({e}).")),
    }
}

/// What the `extract-pdf` subcommand prints first, on one line. The text view comes after it, as `PdfView` on a line of its own, so
/// that a PDF with a difficult layout does not lose its search text.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PdfOutput {
    pub title: Option<String>,
    pub text: String,
    #[serde(default)]
    pub pages: usize,
    /// The pages that could not be read, or only in part.
    #[serde(default)]
    pub failed_pages: usize,
    #[serde(skip)]
    pub view: PdfView,
}

/// The text view of a PDF, and its state (`pdf_text` of the document).
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PdfView {
    pub html: Option<String>,
    pub state: String,
}

impl Default for PdfView {
    /// The reader did not come so far.
    fn default() -> Self {
        PdfView { html: None, state: "failed".into() }
    }
}

/// How long the layout of a PDF may take. The reader has `Config::pdf_timeout` for everything.
const LAYOUT_TIME: StdDuration = StdDuration::from_secs(20);

impl PdfOutput {
    /// The note for the job when some pages could not be read.
    fn note(&self) -> Option<String> {
        (self.failed_pages > 0).then(|| format!("{} of {} pages gave no text or only a part of it", self.failed_pages, self.pages))
    }
}

/// The `extract-pdf <path>` subcommand: reads the text of a PDF and prints it as JSON, in two lines.
/// It runs in a child process, so that a parser that panics, loops or uses a lot of memory cannot harm the server.
pub fn extract_pdf_cli(path: &str) -> i32 {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("could not read {path}: {e}");
            return 2;
        }
    };
    match pdf::extract(&bytes) {
        Ok(t) => {
            let found = PdfOutput {
                title: t.title,
                text: cap_text(t.text, MAX_PDF_TEXT),
                pages: t.pages,
                failed_pages: t.failed_pages,
                view: PdfView::default(),
            };
            print_line(&found);
            let whole = t.failed_pages == 0;
            print_line(&layout(LAYOUT_TIME, whole, move || reflow::reflow(t.pieces, &t.heights, t.cut, MAX_PDF_TEXT)));
            0
        }
        Err(e) => {
            eprintln!("could not read the text: {e:#}");
            1
        }
    }
}

fn print_line(value: &impl serde::Serialize) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    // The server is gone if this fails.
    let _ = writeln!(out, "{}", serde_json::to_string(value).unwrap()).and_then(|()| out.flush());
}

/// Runs `make` for at most `time`. After that its thread runs until the process ends. `whole`: all pages were read, so a PDF without
/// text has none.
fn layout(time: StdDuration, whole: bool, make: impl FnOnce() -> Option<reflow::Reflowed> + Send + 'static) -> PdfView {
    let (send, made) = std::sync::mpsc::channel();
    let thread = std::thread::Builder::new().stack_size(16 * 1024 * 1024).spawn(move || send.send(make()));
    // An error is a panic, or the end of the time.
    match thread.ok().and_then(|_| made.recv_timeout(time).ok()) {
        Some(Some(r)) => PdfView { html: Some(r.html), state: if r.truncated { "truncated" } else { "done" }.into() },
        Some(None) if whole => PdfView { html: None, state: "none".into() },
        _ => PdfView::default(),
    }
}

/// Cuts text to at most `max` bytes, at a character boundary.
pub fn cap_text(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut i = max;
        while !text.is_char_boundary(i) {
            i -= 1;
        }
        text.truncate(i);
    }
    text
}

/// Why there is no answer of the PDF reader.
enum NoOutput {
    /// The job ends with this.
    End(Outcome),
    /// The reader could not read the file. The note is for the job.
    Unreadable(String),
}

/// Reads the file of a document in a child process.
async fn read_pdf(state: &AppState, config: &Config, job: &Job) -> Result<PdfOutput, NoOutput> {
    let retry = |msg: String| Err(NoOutput::End(Outcome::Retry(msg)));
    let mut found = None;
    // Twice, because an old file can move to the store in between.
    for _ in 0..2 {
        match blobs::document_file(state, &job.user_id, job.doc()).await {
            Ok(Some(path)) if path.exists() => {
                found = Some(path);
                break;
            }
            Ok(Some(_)) => {}
            Ok(None) => return Err(NoOutput::End(Outcome::Fail("This document has no file.".into()))),
            Err(e) => return retry(format!("Margin could not read its database ({e}).")),
        }
    }
    let Some(path) = found else { return Err(NoOutput::End(Outcome::Fail("The file of this document is missing.".into()))) };
    let doc = job.doc();

    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return retry(format!("Margin could not start the PDF reader ({e}).")),
    };
    let child = tokio::process::Command::new(exe)
        .arg("extract-pdf")
        .arg(&path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let child = match child {
        Ok(c) => c,
        Err(e) => return retry(format!("Margin could not start the PDF reader ({e}).")),
    };
    let out = match read_output(child, config.pdf_timeout).await {
        Ok(out) => out,
        Err(e) => return retry(format!("The PDF reader failed ({e}).")),
    };
    let parsed = tokio::task::spawn_blocking(move || {
        let parsed = parse_output(&out.stdout);
        (out, parsed)
    });
    let (out, parsed) = match parsed.await {
        Ok(p) => p,
        Err(e) => return retry(format!("The PDF reader failed ({e}).")),
    };
    let why = match out.status {
        None => format!("took more than {}s and was stopped", config.pdf_timeout.as_secs()),
        Some(status) if !status.success() => {
            format!("failed ({status}): {}", String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or(""))
        }
        Some(_) => "gave output that is not valid".into(),
    };
    let Some(parsed) = parsed else {
        // An old file that moved to the store before the reader opened it. The next attempt finds it there.
        if !path.exists() {
            return retry("The file of this document is missing.".into());
        }
        tracing::warn!("the PDF reader could not read document {doc}: it {why}");
        return Err(NoOutput::Unreadable(match out.status {
            None => "timed out".into(),
            Some(status) if !status.success() => format!("no text ({status})"),
            Some(_) => "output not valid".into(),
        }));
    };
    if !out.status.is_some_and(|s| s.success()) {
        tracing::warn!("the PDF reader made no text view of document {doc}, only its search text: it {why}");
    }
    if let Some(note) = parsed.note() {
        tracing::warn!("the PDF reader could not read all of document {doc}: {note}");
    }
    Ok(parsed)
}

/// What a child process printed, also if it was stopped.
struct Output {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    /// Nothing if the time was up.
    status: Option<std::process::ExitStatus>,
}

/// Reads all that a child prints. When the time is up it is stopped, and what it printed until then counts.
async fn read_output(mut child: tokio::process::Child, time: StdDuration) -> std::io::Result<Output> {
    use tokio::io::AsyncReadExt;
    async fn all(pipe: Option<impl tokio::io::AsyncRead + Unpin>, to: &mut Vec<u8>) -> std::io::Result<()> {
        let Some(mut pipe) = pipe else { return Ok(()) };
        while pipe.read_buf(to).await? > 0 {}
        Ok(())
    }
    let (mut stdout, mut stderr) = (vec![], vec![]);
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let ended = tokio::time::timeout(time, async {
        tokio::try_join!(all(out, &mut stdout), all(err, &mut stderr))?;
        child.wait().await
    })
    .await;
    let status = match ended {
        Ok(status) => Some(status?),
        Err(_) => {
            child.kill().await?;
            None
        }
    };
    Ok(Output { stdout, stderr, status })
}

/// The two lines of `extract_pdf_cli`. Only the first one has to be there. A line without its end is not complete.
fn parse_output(stdout: &[u8]) -> Option<PdfOutput> {
    let mut lines = stdout.split_inclusive(|b| *b == b'\n').filter_map(|line| line.strip_suffix(b"\n"));
    let mut parsed: PdfOutput = serde_json::from_slice(lines.next()?).ok()?;
    parsed.view = lines.next().and_then(|line| serde_json::from_slice(line).ok()).unwrap_or_default();
    parsed.view.html = parsed.view.html.map(|html| db::clean(parser::sanitize_pdf_text(&html)));
    Some(parsed)
}

async fn extract_pdf(state: &AppState, config: &Config, job: &Job) -> Outcome {
    let title = match live_doc(state, job.doc()).await {
        Ok(Some((_, title))) => title,
        Ok(None) => return Outcome::Done(Some("the document was deleted".into())),
        Err(e) => return Outcome::Retry(format!("Margin could not read its database ({e}).")),
    };
    let parsed = match read_pdf(state, config, job).await {
        Ok(p) => p,
        Err(NoOutput::End(outcome)) => return outcome,
        Err(NoOutput::Unreadable(note)) => return pdf_without_text(state, job, &note).await,
    };
    let parsed = PdfOutput {
        title: parsed.title.map(db::clean).filter(|t| !t.is_empty()),
        text: cap_text(db::clean(parsed.text), MAX_PDF_TEXT),
        ..parsed
    };
    match store_pdf_text(state, job, &title, parsed).await {
        Ok(note) => Outcome::Done(note),
        Err(e) => Outcome::Retry(format!("Margin could not store the text ({e}).")),
    }
}

/// Makes the text view of a PDF that is ready, and its search text again. Also in the Trash, so that it is there after a restore.
async fn reflow_pdf(state: &AppState, config: &Config, job: &Job) -> Outcome {
    let (view, search, note) = match read_pdf(state, config, job).await {
        Ok(p) => {
            let note = p.note();
            // A text with holes is not better than the one that is there.
            let search = (p.failed_pages == 0).then(|| cap_text(db::clean(p.text), MAX_PDF_TEXT));
            (p.view, search, note)
        }
        Err(NoOutput::End(outcome)) => return outcome,
        Err(NoOutput::Unreadable(note)) => (PdfView::default(), None, Some(note)),
    };
    let store = async {
        let mut tx = change_with_result(state, job).await?;
        if lock_title(&mut tx, job.doc()).await?.is_none() {
            return Ok(());
        }
        let stored = store_reflow(&mut tx, &job.user_id, job.doc(), view.html.as_deref(), &view.state).await?;
        if let Some(text) = search.filter(|_| stored != Stored::TooShort) {
            store_search_text(&mut tx, &job.user_id, job.doc(), &text).await?;
        }
        complete(&mut tx, job.id, note.as_deref(), Utc::now()).await?;
        tx.commit().await
    };
    match store.await {
        Ok(()) => Outcome::Done(note),
        Err(e) => Outcome::Retry(format!("Margin could not store the text ({e}).")),
    }
}

/// What `store_reflow` did.
#[derive(Debug, PartialEq)]
enum Stored {
    /// The document has the new text, or what there is instead of one.
    New,
    /// The old text stays: there is no new one, a highlight holds it, or this version made it.
    Old,
    /// The old text stays, because the new one has clearly less.
    TooShort,
}

/// How many letters and digits a text or its HTML has.
fn letters(html: &str) -> usize {
    let mut tag = false;
    let text = html.chars().filter(|c| {
        tag = *c == '<' || (tag && *c != '>');
        !tag
    });
    text.filter(|c| c.is_alphanumeric()).count()
}

/// The new text of a PDF has less than 80 % of the letters of the old one. Then the reader lost something, whatever it says.
fn much_shorter(new: &str, old: &str) -> bool {
    letters(new) * 5 < letters(old) * 4
}

/// Stores the text view of a PDF, if it has none, or if its text is of an older version of reflow.rs and no highlight is in it. The
/// offsets of such a highlight are into the text, so then it stays as it is. The places of the user stay too: they are places in the
/// pages. The document must be locked, as `create_highlight` does it, so that no highlight comes in between.
/// A failure or a much shorter text never takes a text away, but it counts as the attempt of this version.
async fn store_reflow(conn: &mut PgConnection, user: &UserId, id: &str, html: Option<&str>, state: &str) -> sqlx::Result<Stored> {
    let state = if matches!(state, "done" | "truncated" | "none") { state } else { "failed" };
    let has_text = |state: &str| matches!(state, "done" | "truncated");
    let html = html.unwrap_or("");
    // Also for a document whose text stays: its search text was tried.
    sqlx::query("UPDATE documents SET pdf_search_version = $1 WHERE id = $2 AND user_id = $3 AND category = 'pdf'")
        .bind(reflow::REFLOW_VERSION)
        .bind(id)
        .bind(user)
        .execute(&mut *conn)
        .await?;
    let sql = format!("SELECT pdf_text, content_html FROM documents WHERE id = $2 AND user_id = $3 AND category = 'pdf' AND (pdf_text IS NULL OR pdf_text = 'failed' OR {OLD_TEXT})");
    let old: Option<(Option<String>, String)> =
        sqlx::query_as(AssertSqlSafe(sql)).bind(reflow::REFLOW_VERSION).bind(id).bind(user).fetch_optional(&mut *conn).await?;
    let Some((old_state, old)) = old else { return Ok(Stored::Old) };
    let stored = match old_state.as_deref().is_some_and(has_text) {
        true if !has_text(state) => Stored::Old,
        true if much_shorter(html, &old) => Stored::TooShort,
        _ => Stored::New,
    };
    if stored == Stored::New {
        // What a job said about another text is old. A new version of the reader that makes the same text again is no reason.
        sqlx::query(
            "UPDATE documents SET content_html = $1, from_token = FALSE, pdf_text = $2, pdf_text_version = $3, organized_at = CASE WHEN content_html = $1 THEN organized_at END,
                organize_version = CASE WHEN content_html = $1 THEN organize_version END WHERE id = $4 AND user_id = $5",
        )
            .bind(html)
            .bind(state)
            .bind(reflow::REFLOW_VERSION)
            .bind(id)
            .bind(user)
            .execute(conn)
            .await?;
    } else {
        sqlx::query("UPDATE documents SET pdf_text_version = $1 WHERE id = $2 AND user_id = $3")
            .bind(reflow::REFLOW_VERSION)
            .bind(id)
            .bind(user)
            .execute(conn)
            .await?;
    }
    Ok(stored)
}

/// Replaces the search text of a PDF that is ready, and what is made from it: the number of words, and the excerpt if it is the start
/// of the old search text. The title stays. A text with clearly less than the old one changes nothing. The document must be locked.
async fn store_search_text(conn: &mut PgConnection, user: &UserId, id: &str, text: &str) -> sqlx::Result<()> {
    let old: Option<String> =
        sqlx::query_scalar("SELECT s.body FROM document_search s JOIN documents d ON d.id = s.doc_id WHERE d.id = $1 AND d.user_id = $2")
            .bind(id)
            .bind(user)
            .fetch_optional(&mut *conn)
            .await?
            .flatten();
    let old = old.unwrap_or_default();
    if text.trim().is_empty() || text == old || much_shorter(text, &old) {
        return Ok(());
    }
    let sql = format!(
        "UPDATE documents SET {}, word_count = $3 WHERE id = $4 AND user_id = $5 AND category = 'pdf' RETURNING title, author",
        db::unless_edited("excerpt", "CASE WHEN excerpt = $1 THEN $2 ELSE excerpt END"),
    );
    let found: Option<(String, Option<String>)> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(pdf::excerpt(&old, 280))
        .bind(pdf::excerpt(text, 280))
        .bind(text.split_whitespace().count() as i64)
        .bind(id)
        .bind(user)
        .fetch_optional(&mut *conn)
        .await?;
    if let Some((title, author)) = found {
        db::index_doc(conn, id, &title, author.as_deref(), text).await?;
    }
    Ok(())
}

/// There is no text view, but not because of the PDF: its file is missing, or the reader could not start. Without a version, this is
/// no attempt of this version: the next start looks again, and `hurry_pdf_text` does when somebody asks. A text that is there stays.
async fn not_tried(conn: &mut PgConnection, user: &UserId, id: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE documents SET pdf_text = 'failed' WHERE id = $1 AND user_id = $2 AND category = 'pdf' AND pdf_text IS NULL")
        .bind(id)
        .bind(user)
        .execute(conn)
        .await?;
    Ok(())
}

/// What a `reflow_pdf` job does with its result.
#[cfg(test)]
pub async fn store_view_for_test(state: &AppState, user: &str, id: &str, html: &str) {
    let user = UserId::from(user);
    let mut tx = db::change(state, &user).await.unwrap();
    lock_title(&mut tx, id).await.unwrap();
    store_reflow(&mut tx, &user, id, Some(html), "done").await.unwrap();
    tx.commit().await.unwrap();
}

/// The text view of a PDF is of a version before $1, and can be made again.
const OLD_TEXT: &str = "(coalesce(pdf_text_version, 0) < $1
    AND (pdf_text NOT IN ('done', 'truncated') OR NOT EXISTS (SELECT 1 FROM highlights h WHERE h.doc_id = documents.id AND h.page IS NULL)))";

/// What `enqueue_old_pdfs` did.
#[derive(Debug, Default, PartialEq)]
pub struct OldPdfs {
    pub queued: usize,
    /// Their file is not there.
    pub no_file: usize,
    /// These are many, and no file is there at all. More likely the data folder is not the right one.
    pub no_folder: bool,
}

/// If at least so many PDFs should have a file and none has, it is not the PDFs.
const MANY_FILES: usize = 5;

/// A PDF that `enqueue_old_pdfs` looks at.
#[derive(sqlx::FromRow)]
struct OldPdf {
    id: String,
    user_id: UserId,
    file_hash: Option<String>,
    file_path: Option<String>,
    /// It was looked at before, or an older version failed.
    failed: bool,
    /// It has a job already.
    waits: bool,
}

/// The PDFs that have no text view, or one that this version of reflow.rs can make again, for all users. Also those whose view must
/// stay because of a highlight, once for each version: their job makes only the search text again.
async fn old_pdfs(state: &AppState) -> sqlx::Result<Vec<OldPdf>> {
    let sql = format!(
        "SELECT id, user_id, file_hash, file_path, pdf_text IS NOT NULL AS failed,
            EXISTS (SELECT 1 FROM jobs j WHERE j.doc_id = documents.id AND j.kind IN ($2, $3) AND j.status IN ('queued', 'running')) AS waits FROM documents
         WHERE category = 'pdf' AND status = 'ready'
            AND (pdf_text IS NULL OR {OLD_TEXT} OR (coalesce(pdf_text_version, 0) < $1 AND coalesce(pdf_search_version, 0) < $1)) ORDER BY last_opened_at DESC NULLS LAST, saved_at DESC, id"
    );
    sqlx::query_as(AssertSqlSafe(sql)).bind(reflow::REFLOW_VERSION).bind(REFLOW_PDF).bind(EXTRACT_PDF).fetch_all(&state.db).await
}

/// Those of `pdfs` whose file is there. A disk can be slow, so this does not run on the threads that answer requests.
async fn with_files(state: &AppState, pdfs: &[OldPdf]) -> std::collections::HashSet<String> {
    let files: Vec<_> =
        pdfs.iter().filter_map(|p| Some((p.id.clone(), file_of(state, p.file_hash.as_deref(), p.file_path.as_deref())?))).collect();
    let look = tokio::task::spawn_blocking(move || files.into_iter().filter(|(_, path)| path.exists()).map(|(id, _)| id).collect());
    look.await.unwrap_or_default()
}

fn file_of(state: &AppState, hash: Option<&str>, old: Option<&str>) -> Option<std::path::PathBuf> {
    hash.map(|h| blobs::path(&state.data_dir, h)).or_else(|| old.map(|p| state.data_dir.join(p)))
}

/// Adds a job for each of `old_pdfs` whose file is there. The server does this after each start, while it answers requests and the
/// worker runs. A job that did not come to its end is found again by the next start, and so is a PDF without its file.
pub async fn enqueue_old_pdfs(state: &AppState, now: DateTime<Utc>) -> sqlx::Result<OldPdfs> {
    let mut there = with_files(state, &old_pdfs(state).await?).await;
    // Once more, because in the meantime somebody can have asked for one, and an old file can have moved to the store.
    let old = old_pdfs(state).await?;
    let (seen, again): (Vec<OldPdf>, Vec<OldPdf>) = old.into_iter().partition(|p| there.contains(&p.id));
    there.extend(with_files(state, &again).await);
    let old: Vec<OldPdf> = seen.into_iter().chain(again).collect();
    let should = old.iter().filter(|p| p.file_hash.is_some() || p.file_path.is_some()).count();
    let mut done = OldPdfs { no_folder: should >= MANY_FILES && !old.iter().any(|p| there.contains(&p.id)), ..Default::default() };
    let mut users: std::collections::BTreeMap<String, (UserId, Vec<String>, Vec<String>)> = Default::default();
    for p in old {
        let (_, with, without) = users.entry(p.user_id.as_str().to_string()).or_insert_with(|| (p.user_id.clone(), vec![], vec![]));
        if there.contains(&p.id) {
            if !p.waits {
                with.push(p.id);
            }
        } else {
            done.no_file += 1;
            if !p.failed {
                without.push(p.id);
            }
        }
    }
    for (user, with, without) in users.into_values() {
        if !with.is_empty() {
            enqueue_many(&mut *state.db.acquire().await?, &user, REFLOW_PDF, &with, &vec![None; with.len()], PRIORITY_OLD, now).await?;
            done.queued += with.len();
        }
        if !without.is_empty() {
            let mut tx = db::change(state, &user).await?;
            for id in &without {
                not_tried(&mut tx, &user, id).await?;
            }
            tx.commit().await?;
        }
    }
    Ok(done)
}

/// Runs `enqueue_old_pdfs`, wakes the worker and says in the log what happened.
pub async fn enqueue_old_pdfs_and_log(state: &AppState) {
    match enqueue_old_pdfs(state, Utc::now()).await {
        Ok(OldPdfs { queued, no_file, no_folder }) => {
            if queued > 0 {
                state.jobs.notify_one();
                tracing::info!("jobs: {queued} PDFs get a text view");
            }
            if no_folder {
                tracing::warn!("none of the {no_file} PDFs without a text view has its file in {}. Is the data folder there? The next start looks again", state.data_dir.display());
            } else if no_file > 0 {
                tracing::warn!("{no_file} PDFs get no text view, because their file is missing. The next start looks again");
            }
        }
        Err(e) => tracing::warn!("could not look for PDFs without a text view; the next start tries again: {e}"),
    }
}

/// What somebody who waits for the text view of a PDF can expect.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TextJob {
    /// A job makes it, now or soon.
    Waits,
    /// Its file is missing, so there is no job.
    NoFile,
    /// It is made already, or this version of Margin cannot make it.
    Nothing,
}

/// A user waits for the text view of this PDF: its job runs before everything that nobody waits for. If the job is not there any more
/// it is added, but only for a file that is there. The document must be locked. Wake the worker after this.
pub async fn hurry_pdf_text(
    state: &AppState,
    conn: &mut PgConnection,
    user: &UserId,
    id: &str,
    now: DateTime<Utc>,
) -> sqlx::Result<TextJob> {
    type Row = (String, String, Option<String>, Option<i32>, Option<String>, Option<String>);
    let row: Option<Row> = sqlx::query_as(
        "SELECT category, status, pdf_text, pdf_text_version, file_hash, file_path FROM documents WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((category, status, text, version, hash, old)) = row else { return Ok(TextJob::Nothing) };
    // As in `old_pdfs`, but only for a PDF without a text.
    let open = match text.as_deref() {
        None => true,
        Some("failed") => version.unwrap_or(0) < reflow::REFLOW_VERSION,
        Some(_) => false,
    };
    if category != "pdf" || !open {
        return Ok(TextJob::Nothing);
    }
    let waits = sqlx::query("UPDATE jobs SET priority = least(priority, $1) WHERE doc_id = $2 AND user_id = $3 AND kind IN ($4, $5) AND status IN ('queued', 'running')")
        .bind(PRIORITY_NORMAL)
        .bind(id)
        .bind(user)
        .bind(REFLOW_PDF)
        .bind(EXTRACT_PDF)
        .execute(&mut *conn)
        .await?;
    if waits.rows_affected() > 0 {
        return Ok(TextJob::Waits);
    }
    if status != "ready" {
        return Ok(TextJob::Nothing);
    }
    let there = match file_of(state, hash.as_deref(), old.as_deref()) {
        Some(file) => tokio::fs::try_exists(file).await.unwrap_or(false),
        None => false,
    };
    if !there {
        return Ok(TextJob::NoFile);
    }
    enqueue(conn, user, REFLOW_PDF, id, None, now).await?;
    Ok(TextJob::Waits)
}

/// Stores the text of a PDF, and the end of the job in the same transaction. Returns the note of the job.
async fn store_pdf_text(state: &AppState, job: &Job, title: &str, text: PdfOutput) -> sqlx::Result<Option<String>> {
    let note = text.note();
    let mut tx = change_with_result(state, job).await?;
    let Some(current) = lock_title(&mut tx, job.doc()).await? else { return Ok(Some("the document was deleted".into())) };
    // The title from the PDF replaces the file name, but not a title that the user changed.
    let keep = job.payload.as_ref().is_some_and(|p| p["keep_title"] == true);
    let unchanged = !keep && job.first_title().map_or(current == title, |f| f == current);
    let new_title = match &text.title {
        Some(t) if unchanged => t.clone(),
        _ => current,
    };
    let sql = format!(
        "UPDATE documents SET {}, {}, word_count = $3, status = 'ready', error = NULL, updated_at = $4 WHERE id = $5 RETURNING title, author",
        db::unless_edited("title", "$1"),
        db::unless_edited("excerpt", "$2"),
    );
    let (title, author): (String, Option<String>) = sqlx::query_as(AssertSqlSafe(sql))
        .bind(&new_title)
        .bind(pdf::excerpt(&text.text, 280))
        .bind(text.text.split_whitespace().count() as i64)
        .bind(db::now())
        .bind(job.doc())
        .fetch_one(&mut *tx)
        .await?;
    db::index_doc(&mut tx, job.doc(), &title, author.as_deref(), &text.text).await?;
    store_reflow(&mut tx, &job.user_id, job.doc(), text.view.html.as_deref(), &text.view.state).await?;
    complete(&mut tx, job.id, note.as_deref(), Utc::now()).await?;
    tx.commit().await?;
    Ok(note)
}

/// A PDF whose text could not be read is still readable. Only its search text is missing.
async fn pdf_without_text(state: &AppState, job: &Job, note: &str) -> Outcome {
    let store = async {
        let mut tx = change_with_result(state, job).await?;
        sqlx::query("UPDATE documents SET status = 'ready', error = NULL, updated_at = $1 WHERE id = $2")
            .bind(db::now())
            .bind(job.doc())
            .execute(&mut *tx)
            .await?;
        store_reflow(&mut tx, &job.user_id, job.doc(), None, "failed").await?;
        tx.commit().await
    };
    match store.await {
        Ok(()) => Outcome::Done(Some(note.to_string())),
        Err(e) => Outcome::Retry(format!("Margin could not store the document ({e}).")),
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdb::TestDb;

    async fn db() -> TestDb {
        let db = TestDb::new().await;
        db.run("INSERT INTO documents (user_id, id, title, status, saved_at, updated_at) SELECT owner(), i, i, 'processing', '2026-01-01', '2026-01-01' FROM unnest(ARRAY['a', 'b', 'c']) i").await;
        db
    }

    fn t0() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-06-01T12:00:00Z").unwrap().with_timezone(&Utc)
    }

    async fn status(conn: &mut PgConnection, id: i64) -> String {
        sqlx::query_scalar("SELECT status FROM jobs WHERE id = $1").bind(id).fetch_one(conn).await.unwrap()
    }

    async fn run_at(conn: &mut PgConnection, id: i64, at: DateTime<Utc>) {
        sqlx::query("UPDATE jobs SET run_after = $1 WHERE id = $2").bind(at).bind(id).execute(conn).await.unwrap();
    }

    #[tokio::test]
    async fn claims_the_oldest_job_first_and_each_job_once() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        let a = enqueue(conn, &db.owner, FETCH_ARTICLE, "a", None, t0()).await.unwrap();
        let b = enqueue(conn, &db.owner, EXTRACT_PDF, "b", Some(&pdf_payload("B")), t0()).await.unwrap();
        let c = enqueue(conn, &db.owner, FETCH_ARTICLE, "c", None, t0()).await.unwrap();
        let now = t0() + Duration::seconds(1);
        let first = claim_next(conn, now, &[]).await.unwrap().unwrap();
        assert_eq!((first.id, first.doc_id.as_deref(), first.attempts), (a, Some("a"), 1));
        assert_eq!(status(conn, a).await, "running");
        let second = claim_next(conn, now, &[]).await.unwrap().unwrap();
        assert_eq!((second.id, second.kind.as_str()), (b, EXTRACT_PDF));
        assert_eq!(second.payload, Some(pdf_payload("B")));
        assert_eq!(claim_next(conn, now, &[]).await.unwrap().unwrap().id, c);
        // A running job is never taken again.
        assert_eq!(claim_next(conn, now, &[]).await.unwrap(), None);
        complete(conn, a, None, now).await.unwrap();
        assert_eq!(status(conn, a).await, "done");
        assert_eq!(claim_next(conn, now, &[]).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_job_waits_for_run_after() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        let id = enqueue(conn, &db.owner, FETCH_ARTICLE, "a", None, t0()).await.unwrap();
        run_at(conn, id, t0() + Duration::seconds(30)).await;
        assert_eq!(claim_next(conn, t0(), &[]).await.unwrap(), None);
        assert_eq!(next_run_after(conn).await.unwrap(), Some(t0() + Duration::seconds(30)));
        assert_eq!(claim_next(conn, t0() + Duration::seconds(30), &[]).await.unwrap().unwrap().id, id);
        assert_eq!(next_run_after(conn).await.unwrap(), None);
    }

    #[tokio::test]
    async fn retries_with_a_growing_delay_then_fails() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        let id = enqueue(conn, &db.owner, FETCH_ARTICLE, "a", None, t0()).await.unwrap();
        let mut now = t0();
        let mut delays = vec![];
        for attempt in 1..=MAX_ATTEMPTS {
            let job = claim_next(conn, now, &[]).await.unwrap().expect("the job runs again");
            assert_eq!(job.attempts, attempt);
            match fail(conn, id, "no network", true, now).await.unwrap() {
                FailOutcome::Retry(at) => {
                    delays.push((at - now).num_seconds());
                    // Not before its time.
                    assert_eq!(claim_next(conn, at - Duration::milliseconds(1), &[]).await.unwrap(), None);
                    now = at;
                }
                FailOutcome::Failed => assert_eq!(attempt, MAX_ATTEMPTS),
            }
        }
        assert_eq!(delays, vec![5, 20]);
        assert_eq!(status(conn, id).await, "failed");
        let err: String = sqlx::query_scalar("SELECT error FROM jobs WHERE id = $1").bind(id).fetch_one(&mut *conn).await.unwrap();
        assert_eq!(err, "no network");
        assert_eq!(claim_next(conn, now + Duration::days(1), &[]).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_failure_that_cannot_pass_is_final_at_once() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        let id = enqueue(conn, &db.owner, FETCH_ARTICLE, "a", None, t0()).await.unwrap();
        claim_next(conn, t0(), &[]).await.unwrap().unwrap();
        assert_eq!(fail(conn, id, "not found", false, t0()).await.unwrap(), FailOutcome::Failed);
        assert_eq!(status(conn, id).await, "failed");
    }

    #[tokio::test]
    async fn running_jobs_go_back_to_the_queue_after_a_restart() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        let a = enqueue(conn, &db.owner, FETCH_ARTICLE, "a", None, t0()).await.unwrap();
        let b = enqueue(conn, &db.owner, FETCH_ARTICLE, "b", None, t0()).await.unwrap();
        claim_next(conn, t0(), &[]).await.unwrap().unwrap();
        assert_eq!(reset_running(conn).await.unwrap(), 1);
        assert_eq!(status(conn, a).await, "queued");
        assert!(has_active_job(conn, "a").await.unwrap());
        // The interrupted job keeps its place at the front.
        let job = claim_next(conn, t0(), &[]).await.unwrap().unwrap();
        assert_eq!((job.id, job.attempts), (a, 2));
        assert_eq!(status(conn, b).await, "queued");
    }

    #[tokio::test]
    async fn jobs_go_away_with_their_document() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        enqueue(conn, &db.owner, FETCH_ARTICLE, "a", None, t0()).await.unwrap();
        enqueue(conn, &db.owner, FETCH_ARTICLE, "b", None, t0()).await.unwrap();
        db.run("DELETE FROM documents WHERE id = 'a'").await;
        let n = db.count("SELECT count(*) FROM jobs").await;
        assert_eq!(n, 1);
        assert!(!has_active_job(conn, "a").await.unwrap());
        assert_eq!(claim_next(conn, t0(), &[]).await.unwrap().unwrap().doc_id.as_deref(), Some("b"));
    }

    #[tokio::test]
    async fn old_finished_jobs_are_pruned() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        let a = enqueue(conn, &db.owner, FETCH_ARTICLE, "a", None, t0()).await.unwrap();
        enqueue(conn, &db.owner, FETCH_ARTICLE, "b", None, t0()).await.unwrap();
        claim_next(conn, t0(), &[]).await.unwrap();
        complete(conn, a, None, t0()).await.unwrap();
        assert_eq!(prune(conn, 30, t0() + Duration::days(31)).await.unwrap(), 1);
        let n = db.count("SELECT count(*) FROM jobs").await;
        assert_eq!(n, 1);
    }

    #[tokio::test]
    async fn a_normal_job_runs_before_older_low_priority_jobs() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        let low1 = enqueue_with(conn, &db.owner, FETCH_ARTICLE, Target::Doc("a"), None, PRIORITY_LOW, t0()).await.unwrap();
        let low2 = enqueue_with(conn, &db.owner, FETCH_ARTICLE, Target::Doc("b"), None, PRIORITY_LOW, t0()).await.unwrap();
        let normal = enqueue(conn, &db.owner, FETCH_ARTICLE, "c", None, t0() + Duration::seconds(5)).await.unwrap();
        let now = t0() + Duration::seconds(10);
        assert_eq!(claim_next(conn, now, &[]).await.unwrap().unwrap().id, normal);
        assert_eq!(claim_next(conn, now, &[]).await.unwrap().unwrap().id, low1);
        // A normal job that waits for a retry does not block the low ones.
        let id = enqueue(conn, &db.owner, FETCH_ARTICLE, "c", None, now).await.unwrap();
        run_at(conn, id, now + Duration::seconds(60)).await;
        assert_eq!(claim_next(conn, now, &[]).await.unwrap().unwrap().id, low2);
        assert_eq!(claim_next(conn, now + Duration::seconds(60), &[]).await.unwrap().unwrap().id, id);
    }

    #[tokio::test]
    async fn feed_jobs_belong_to_a_feed_and_go_away_with_it() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        db.run(
            "INSERT INTO feeds (user_id, id, url, title, created_at) VALUES (owner(), 'f', 'https://f.example.com/rss', 'F', '2026-01-01')",
        )
        .await;
        let link = enqueue_with(conn, &db.owner, FETCH_ARTICLE, Target::Doc("a"), None, PRIORITY_LOW, t0()).await.unwrap();
        let id = enqueue_with(conn, &db.owner, REFRESH_FEED, Target::Feed("f"), None, PRIORITY_FEED, t0()).await.unwrap();
        // An imported feed goes before the older links of an import.
        let job = claim_next(conn, t0(), &[]).await.unwrap().unwrap();
        assert_eq!((job.id, job.doc_id, job.feed_id.as_deref()), (id, None, Some("f")));
        db.run("DELETE FROM feeds WHERE id = 'f'").await;
        let n = db.count("SELECT count(*) FROM jobs WHERE feed_id IS NOT NULL").await;
        assert_eq!(n, 0);
        assert_eq!(claim_next(conn, t0(), &[]).await.unwrap().unwrap().id, link);
    }

    #[test]
    fn the_page_title_replaces_only_a_provisional_title() {
        let url = "https://x.example.com/a";
        // A normal save: the title is the address until the page is read.
        assert_eq!(article_title(url, url, None, "Page"), "Page");
        // The user renamed the document while it loaded.
        assert_eq!(article_title("Mine", url, None, "Page"), "Mine");
        // An import: the title from the file is provisional.
        assert_eq!(article_title("From file", url, Some("From file"), "Page"), "Page");
        assert_eq!(article_title("Renamed", url, Some("From file"), "Page"), "Renamed");
        // A page with no title keeps what the document has.
        assert_eq!(article_title("From file", url, Some("From file"), "  "), "From file");
    }

    fn output(text: &str, pages: usize, failed_pages: usize) -> PdfOutput {
        PdfOutput {
            title: Some("From the PDF".into()),
            text: text.into(),
            pages,
            failed_pages,
            view: PdfView { html: Some(format!("<p>{text}</p>")), state: "done".into() },
        }
    }

    /// The title of a PDF after its text was read. The PDF itself says "From the PDF".
    #[tokio::test]
    async fn the_title_of_a_pdf_replaces_a_file_name_but_not_an_imported_title() {
        let db = db().await;
        let state = crate::testdb::state(&db);
        let url = "https://x.example.com/a.pdf";
        for (title, payload, expected) in [
            ("file name", pdf_payload("file name"), "From the PDF"),
            ("Renamed", pdf_payload("file name"), "Renamed"),
            ("From the CSV", imported_pdf_payload("From the CSV", Some(url)), "From the CSV"),
            (url, imported_pdf_payload(url, Some(url)), "From the PDF"),
        ] {
            sqlx::query("UPDATE documents SET title = $1 WHERE id = 'a'").bind(title).execute(&db.pool).await.unwrap();
            let job = {
                let conn = &mut *db.pool.acquire().await.unwrap();
                enqueue(conn, &db.owner, EXTRACT_PDF, "a", Some(&payload), t0()).await.unwrap();
                claim_next(conn, t0(), &[]).await.unwrap().unwrap()
            };
            let text = output("words", 2, 1);
            let note = text.note();
            assert!(note.is_some());
            assert_eq!(store_pdf_text(&state, &job, title, text).await.unwrap(), note);
            let stored: Option<String> = sqlx::query_scalar("SELECT error FROM jobs WHERE id = $1 AND status = 'done'")
                .bind(job.id)
                .fetch_one(&db.pool)
                .await
                .unwrap();
            assert_eq!(stored, note);
            let now: String = sqlx::query_scalar("SELECT title FROM documents WHERE id = 'a'").fetch_one(&db.pool).await.unwrap();
            assert_eq!(now, expected);
        }
        let _ = std::fs::remove_dir_all(&state.data_dir);
    }

    /// The user can edit a PDF while its text is read, and a PDF from an import can be read again later.
    #[tokio::test]
    async fn the_text_of_a_pdf_leaves_what_the_user_edited() {
        let db = db().await;
        let state = crate::testdb::state(&db);
        // The title is the one that the job started with, so only `edited_fields` can protect it.
        db.run("UPDATE documents SET title = 'file name', excerpt = 'Mine', author = 'Quokka', edited_fields = '{title,excerpt,author}' WHERE id = 'a'").await;
        for (doc, expected) in [("a", ("file name", Some("Mine"), Some("Quokka"))), ("b", ("From the PDF", Some("words"), None))] {
            let job = {
                let conn = &mut *db.pool.acquire().await.unwrap();
                enqueue(conn, &db.owner, EXTRACT_PDF, doc, Some(&pdf_payload(if doc == "a" { "file name" } else { "b" })), t0())
                    .await
                    .unwrap();
                claim_next(conn, t0(), &[]).await.unwrap().unwrap()
            };
            store_pdf_text(&state, &job, if doc == "a" { "file name" } else { "b" }, output("words", 1, 0)).await.unwrap();
            let row: (String, Option<String>, Option<String>) =
                sqlx::query_as("SELECT title, excerpt, author FROM documents WHERE id = $1 AND status = 'ready'")
                    .bind(doc)
                    .fetch_one(&db.pool)
                    .await
                    .unwrap();
            assert_eq!((row.0.as_str(), row.1.as_deref(), row.2.as_deref()), expected);
        }
        // The search keeps the author.
        assert_eq!(
            db.count("SELECT count(*) FROM document_search WHERE doc_id = 'a' AND tsv @@ to_tsquery('simple', 'quokka & words')").await,
            1
        );
        let _ = std::fs::remove_dir_all(&state.data_dir);
    }

    /// One version makes the text view of a PDF once. A job that comes later changes nothing of the document.
    #[tokio::test]
    async fn a_text_view_is_made_again_only_by_a_newer_version_and_without_highlights() {
        let db = db().await;
        let state = crate::testdb::state(&db);
        db.run("UPDATE documents SET category = 'pdf', title = 'a', excerpt = 'Old', word_count = 7, reading_progress = 0.4, furthest_progress = 0.6, updated_at = '2020-01-01' WHERE id = 'a'").await;
        type Row = (String, Option<String>, Option<i32>, i64);
        let row = || async {
            sqlx::query_as::<_, Row>("SELECT content_html, pdf_text, pdf_text_version, content_rev FROM documents WHERE id = 'a'")
                .fetch_one(&db.pool)
                .await
                .unwrap()
        };
        let store = |html: Option<&'static str>, state: &'static str| {
            let db = &db;
            async move {
                store_reflow(&mut *db.pool.acquire().await.unwrap(), &db.owner, "a", html, state).await.unwrap();
            }
        };
        let older = || db.run("UPDATE documents SET pdf_text_version = 0 WHERE id = 'a'");
        let before = row().await;
        assert_eq!((before.1, before.2), (None, None));
        // A failure can still become a text, because nobody can have a highlight in it.
        store(None, "failed").await;
        assert_eq!(row().await.1.as_deref(), Some("failed"));
        store(Some("<p>one</p>"), "truncated").await;
        let first = row().await;
        assert_eq!((first.0.as_str(), first.1.as_deref(), first.2), ("<p>one</p>", Some("truncated"), Some(reflow::REFLOW_VERSION)));
        assert!(first.3 > before.3);
        // The same version never does it again.
        for (html, state) in [(Some("<p>two</p>"), "done"), (None, "failed"), (None, "none")] {
            store(html, state).await;
        }
        assert_eq!(row().await, first);
        // A newer one does, and a highlight on a page does not matter.
        db.run("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, page, created_at, updated_at) VALUES ('p', 'a', 'x', 0, 1, 1, now(), now())").await;
        older().await;
        store(Some("<p>two</p>"), "done").await;
        let second = row().await;
        assert_eq!((second.0.as_str(), second.1.as_deref(), second.2), ("<p>two</p>", Some("done"), Some(reflow::REFLOW_VERSION)));
        assert!(second.3 > first.3);
        // If it fails, the old text stays, and this version does not try again.
        older().await;
        store(None, "failed").await;
        assert_eq!(row().await, second);
        // A highlight in the text holds it.
        db.run("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) VALUES ('t', 'a', 'two', 0, 3, now(), now())").await;
        older().await;
        store(Some("<p>three</p>"), "done").await;
        assert_eq!((row().await.0.as_str(), row().await.3), ("<p>two</p>", second.3));
        // Only the text view.
        assert_eq!(db.count("SELECT count(*) FROM documents WHERE id = 'a' AND title = 'a' AND excerpt = 'Old' AND word_count = 7 AND updated_at = '2020-01-01' AND reading_progress = 0.4 AND furthest_progress = 0.6").await, 1);
        // The search text can be read again, for a document that failed.
        let job = {
            let conn = &mut *db.pool.acquire().await.unwrap();
            enqueue(conn, &db.owner, EXTRACT_PDF, "a", None, t0()).await.unwrap();
            claim_next(conn, t0(), &[]).await.unwrap().unwrap()
        };
        store_pdf_text(&state, &job, "a", output("words", 1, 0)).await.unwrap();
        assert_eq!(row().await.0, "<p>two</p>");
        // An article has none.
        store_reflow(&mut *db.pool.acquire().await.unwrap(), &db.owner, "b", Some("<p>x</p>"), "done").await.unwrap();
        assert_eq!(db.count("SELECT count(*) FROM documents WHERE id = 'b' AND pdf_text IS NULL AND content_html = ''").await, 1);
        let _ = std::fs::remove_dir_all(&state.data_dir);
    }

    /// A new version that finds clearly less has lost something.
    #[tokio::test]
    async fn a_much_shorter_text_does_not_replace_the_old_one() {
        assert_eq!(letters("<p title=\"no\">a b, 1</p>\n<span data-page=\"3\"></span>é"), 4);
        let db = db().await;
        let store = |html: &'static str| {
            let db = &db;
            async move {
                db.run("UPDATE documents SET category = 'pdf', content_html = '<p>0123456789</p>', pdf_text = 'done', pdf_text_version = 1, pdf_search_version = 1 WHERE id = 'a'").await;
                let stored = store_reflow(&mut *db.pool.acquire().await.unwrap(), &db.owner, "a", Some(html), "done").await.unwrap();
                let row: (String, i32, i32) =
                    sqlx::query_as("SELECT content_html, pdf_text_version, pdf_search_version FROM documents WHERE id = 'a'")
                        .fetch_one(&db.pool)
                        .await
                        .unwrap();
                // It counts as the attempt of this version.
                assert_eq!((row.1, row.2), (reflow::REFLOW_VERSION, reflow::REFLOW_VERSION));
                (stored, row.0)
            }
        };
        assert_eq!(store("<p class=\"long\">0123456</p>").await, (Stored::TooShort, "<p>0123456789</p>".into()));
        assert_eq!(store("<p>01234567</p>").await, (Stored::New, "<p>01234567</p>".into()));
    }

    /// The new search text of an old PDF, whatever becomes of its view.
    #[tokio::test]
    async fn the_search_text_of_an_old_pdf_is_made_again() {
        let db = db().await;
        let state = crate::testdb::state(&db);
        std::fs::create_dir_all(&state.data_dir).unwrap();
        std::fs::write(state.data_dir.join("x"), "x").unwrap();
        let old = "a seer of wals and more words";
        let new = "a seller of walls and more words";
        let reset = |excerpt: &'static str, edited: &'static str| {
            let db = &db;
            async move {
                sqlx::query("UPDATE documents SET category = 'pdf', status = 'ready', file_path = 'x', title = 'Mine', author = 'Quokka', excerpt = $1, edited_fields = string_to_array($2, ','), word_count = 1, content_html = '<p>x</p>', pdf_text = 'done', pdf_text_version = 1, pdf_search_version = NULL WHERE id = 'a'")
                    .bind(excerpt).bind(edited).execute(&db.pool).await.unwrap();
                db::index_doc(&mut *db.pool.acquire().await.unwrap(), "a", "Mine", Some("Quokka"), old).await.unwrap();
            }
        };
        let store = |text: &'static str| {
            let db = &db;
            async move { store_search_text(&mut *db.pool.acquire().await.unwrap(), &db.owner, "a", text).await.unwrap() }
        };
        let row = || async {
            sqlx::query_as::<_, (String, Option<String>, i64)>("SELECT title, excerpt, word_count FROM documents WHERE id = 'a'")
                .fetch_one(&db.pool)
                .await
                .unwrap()
        };
        let found =
            "SELECT count(*) FROM document_search WHERE doc_id = 'a' AND tsv @@ to_tsquery('simple', 'quokka & mine & seller & walls')";
        // The excerpt goes along if the server made it from the old text and the user did not edit it.
        for (excerpt, edited, after) in [(old, "", new), (old, "excerpt", old), ("Of an import", "", "Of an import")] {
            reset(excerpt, edited).await;
            store(new).await;
            assert_eq!(row().await, ("Mine".into(), Some(after.into()), 7));
            assert_eq!(db.count(found).await, 1);
        }
        // Nothing new, nothing at all, or much less.
        let rev = db.count("SELECT rev FROM documents WHERE id = 'a'").await;
        for text in [new, "", " ", "a seller"] {
            store(text).await;
        }
        assert_eq!((db.count(found).await, db.count("SELECT rev FROM documents WHERE id = 'a'").await), (1, rev));
        // Not the document of another user.
        store_search_text(&mut *db.pool.acquire().await.unwrap(), &UserId::from("nobody"), "a", "other words that are long enough")
            .await
            .unwrap();
        assert_eq!(db.count(found).await, 1);

        // A highlight holds the view. The search text is made again once for each version, and the view when the highlight is gone.
        reset(old, "").await;
        db.run("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) VALUES ('t', 'a', 'x', 0, 1, now(), now())").await;
        assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap().queued, 1);
        db.run("DELETE FROM jobs").await;
        assert_eq!(
            store_reflow(&mut *db.pool.acquire().await.unwrap(), &db.owner, "a", Some("<p>new</p>"), "done").await.unwrap(),
            Stored::Old
        );
        assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap().queued, 0);
        assert_eq!(
            db.count("SELECT count(*) FROM documents WHERE id = 'a' AND content_html = '<p>x</p>' AND pdf_text_version = 1").await,
            1
        );
        db.run("DELETE FROM highlights").await;
        assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap().queued, 1);
        let _ = std::fs::remove_dir_all(&state.data_dir);
    }

    #[tokio::test]
    async fn old_pdfs_get_their_text_view_after_everything_else() {
        let db = db().await;
        let state = crate::testdb::state(&db);
        std::fs::create_dir_all(&state.data_dir).unwrap();
        std::fs::write(state.data_dir.join("x"), "x").unwrap();
        db.run("INSERT INTO documents (user_id, id, title, category, file_path, status, pdf_text, pdf_text_version, deleted_at, saved_at, updated_at)
                SELECT (SELECT user_id FROM documents WHERE id = 'a'), id, id, category, path, status, pdf_text, version, deleted, now(), now() FROM (VALUES
                    ('old', 'pdf', 'x', 'ready', NULL, NULL::int, NULL::timestamptz), ('trash', 'pdf', 'x', 'ready', NULL, NULL, now()),
                    ('scan', 'pdf', 'x', 'ready', 'none', 2, NULL), ('has', 'pdf', 'x', 'ready', 'done', 2, NULL), ('bad', 'pdf', 'x', 'ready', 'failed', 2, NULL),
                    ('has0', 'pdf', 'x', 'ready', 'done', 1, NULL), ('bad0', 'pdf', 'x', 'ready', 'failed', 1, NULL), ('marked0', 'pdf', 'x', 'ready', 'done', 1, NULL),
                    ('new', 'pdf', 'x', 'processing', NULL, NULL, NULL), ('nofile', 'pdf', NULL, 'ready', NULL, NULL, NULL), ('lost', 'pdf', 'y', 'ready', NULL, NULL, NULL),
                    ('text', 'article', NULL, 'ready', NULL, NULL, NULL)) AS n (id, category, path, status, pdf_text, version, deleted)").await;
        db.run("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) VALUES ('t', 'marked0', 'x', 0, 1, now(), now())").await;
        assert_eq!(reflow::REFLOW_VERSION, 2, "change the versions above");
        // The view of `marked0` stays, but its search text is made again.
        assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap(), OldPdfs { queued: 5, no_file: 2, no_folder: false });
        assert_eq!(db.count("SELECT count(*) FROM documents WHERE id IN ('nofile', 'lost') AND pdf_text = 'failed' AND pdf_text_version IS NULL AND status = 'ready'").await, 2);
        // The next start finds the same jobs.
        assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap(), OldPdfs { queued: 0, no_file: 2, no_folder: false });
        assert_eq!(db.count("SELECT count(*) FROM jobs").await, 5);
        let conn = &mut *db.pool.acquire().await.unwrap();
        enqueue_with(conn, &db.owner, FETCH_IMAGES, Target::Doc("b"), None, PRIORITY_IMAGES_LOW, t0()).await.unwrap();
        // Somebody opened this one.
        for (doc, job) in [
            ("trash", TextJob::Waits),
            ("trash", TextJob::Waits),
            ("lost", TextJob::NoFile),
            ("nofile", TextJob::NoFile),
            ("bad", TextJob::Nothing),
            ("has0", TextJob::Nothing),
            ("scan", TextJob::Nothing),
            ("text", TextJob::Nothing),
        ] {
            assert_eq!(hurry_pdf_text(&state, conn, &db.owner, doc, t0()).await.unwrap(), job, "{doc}");
        }
        let mut order = vec![];
        while let Some(job) = claim_next(conn, t0(), &[]).await.unwrap() {
            order.push(job);
        }
        assert_eq!((order[0].doc(), order[1].kind.as_str()), ("trash", FETCH_IMAGES));
        let mut rest: Vec<&str> = order[2..].iter().map(|j| j.doc()).collect();
        rest.sort();
        assert_eq!(rest, ["bad0", "has0", "marked0", "old"]);
        // After the last attempt the document is still ready.
        let old = order.iter().find(|j| j.doc() == "old").unwrap();
        give_up(conn, old, "no", t0()).await.unwrap();
        assert_eq!(db.count("SELECT count(*) FROM documents WHERE id = 'old' AND status = 'ready' AND error IS NULL AND pdf_text = 'failed' AND pdf_text_version IS NULL").await, 1);
        let _ = std::fs::remove_dir_all(&state.data_dir);
    }

    /// A missing file says nothing about the PDF: the next start looks again.
    #[tokio::test]
    async fn a_pdf_without_its_file_is_tried_when_the_file_is_back() {
        for (count, no_folder) in [(3, false), (5, true)] {
            let db = db().await;
            let state = crate::testdb::state(&db);
            std::fs::create_dir_all(&state.data_dir).unwrap();
            sqlx::query("INSERT INTO documents (user_id, id, title, category, file_path, saved_at, updated_at) SELECT owner(), 'p' || i, '', 'pdf', 'f' || i, now(), now() FROM generate_series(1, $1) i")
                .bind(count as i32)
                .execute(&db.pool)
                .await
                .unwrap();
            db.run("UPDATE documents SET pdf_text = 'done', content_html = '<p>x</p>', pdf_text_version = 0 WHERE id = 'p2'").await;
            let missing = OldPdfs { queued: 0, no_file: count, no_folder };
            assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap(), missing);
            let revs = db.count("SELECT sum(rev)::bigint FROM documents").await;
            assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap(), missing);
            assert_eq!(db.count("SELECT sum(rev)::bigint FROM documents").await, revs, "a start that finds nothing new changes no row");
            assert_eq!(db.count("SELECT count(*) FROM jobs").await, 0);
            assert_eq!(
                db.count("SELECT count(*) FROM documents WHERE category = 'pdf' AND pdf_text = 'failed' AND pdf_text_version IS NULL")
                    .await,
                count as i64 - 1
            );
            assert_eq!(db.count("SELECT count(*) FROM documents WHERE id = 'p2' AND pdf_text = 'done' AND pdf_text_version = 0").await, 1);
            for i in 1..=count {
                std::fs::write(state.data_dir.join(format!("f{i}")), "x").unwrap();
            }
            // Somebody asks before the next start.
            assert_eq!(
                hurry_pdf_text(&state, &mut *db.pool.acquire().await.unwrap(), &db.owner, "p1", t0()).await.unwrap(),
                TextJob::Waits
            );
            assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap(), OldPdfs { queued: count - 1, ..Default::default() });
            store_reflow(&mut *db.pool.acquire().await.unwrap(), &db.owner, "p1", Some("<p>y</p>"), "done").await.unwrap();
            assert_eq!(db.count("SELECT count(*) FROM documents WHERE id = 'p1' AND pdf_text = 'done' AND pdf_text_version = 2").await, 1);
            let _ = std::fs::remove_dir_all(&state.data_dir);
        }
    }

    /// The data folder goes away after the jobs were added.
    #[tokio::test]
    async fn a_file_that_goes_away_before_its_job_runs() {
        let db = db().await;
        let state = crate::testdb::state(&db);
        std::fs::create_dir_all(&state.data_dir).unwrap();
        std::fs::write(state.data_dir.join("f"), "x").unwrap();
        db.run("INSERT INTO documents (user_id, id, title, category, file_path, saved_at, updated_at) VALUES (owner(), 'p', '', 'pdf', 'f', now(), now())").await;
        assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap().queued, 1);
        std::fs::remove_file(state.data_dir.join("f")).unwrap();
        let job = claim_next(&mut *db.pool.acquire().await.unwrap(), t0(), &[]).await.unwrap().unwrap();
        let outcome = run_job(&state, &Config::from_env(), &job).await;
        assert!(matches!(&outcome, Outcome::Fail(why) if why.contains("missing")));
        record(&state, &job, &outcome, 0).await.unwrap();
        assert_eq!(
            db.count(
                "SELECT count(*) FROM documents WHERE id = 'p' AND status = 'ready' AND pdf_text = 'failed' AND pdf_text_version IS NULL"
            )
            .await,
            1
        );
        std::fs::write(state.data_dir.join("f"), "x").unwrap();
        assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap(), OldPdfs { queued: 1, ..Default::default() });
        let _ = std::fs::remove_dir_all(&state.data_dir);
    }

    #[tokio::test]
    async fn a_pdf_that_ends_the_server_is_given_up() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        db.run("UPDATE documents SET category = 'pdf', status = 'processing' WHERE id = 'a'").await;
        db.run("UPDATE documents SET category = 'pdf', pdf_text = 'done', content_html = '<p>x</p>', pdf_text_version = 0 WHERE id = 'b'")
            .await;
        for (kind, doc) in [(EXTRACT_PDF, "a"), (REFLOW_PDF, "b"), (FETCH_IMAGES, "c")] {
            enqueue(conn, &db.owner, kind, doc, None, t0()).await.unwrap();
        }
        for start in 1..=3 {
            for _ in 0..3 {
                claim_next(conn, t0(), &[]).await.unwrap().unwrap();
            }
            assert_eq!(give_up_after_stops(conn, t0()).await.unwrap(), if start < 3 { 0 } else { 2 });
            assert_eq!(reset_running(conn).await.unwrap(), if start < 3 { 3 } else { 1 });
        }
        assert_eq!(claim_next(conn, t0(), &[]).await.unwrap().unwrap().doc(), "c");
        assert_eq!(db.count("SELECT count(*) FROM jobs WHERE status = 'failed'").await, 2);
        assert_eq!(db.count("SELECT count(*) FROM documents WHERE id = 'a' AND status = 'ready' AND pdf_text = 'failed'").await, 1);
        assert_eq!(db.count("SELECT count(*) FROM documents WHERE id = 'b' AND pdf_text = 'done' AND pdf_text_version = 2").await, 1);
    }

    /// The same for a page. The user sees it, and can try again.
    #[tokio::test]
    async fn a_page_that_ends_the_server_is_given_up() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        db.run("UPDATE documents SET status = 'processing' WHERE id IN ('a', 'b')").await;
        db.run(
            "UPDATE documents SET status = 'ready', category = 'rss', content_html = '<p>feed</p>', full_text = 'pending' WHERE id = 'c'",
        )
        .await;
        for (kind, doc) in [(FETCH_ARTICLE, "a"), (READ_HTML, "b"), (FETCH_FULL_TEXT, "c")] {
            let id = enqueue(conn, &db.owner, kind, doc, None, t0()).await.unwrap();
            if kind == READ_HTML {
                sqlx::query("INSERT INTO supplied_html (job_id, html) VALUES ($1, '<table>')").bind(id).execute(&db.pool).await.unwrap();
            }
        }
        for start in 1..=3 {
            for _ in 0..3 {
                claim_next(conn, t0(), &[]).await.unwrap().unwrap();
            }
            assert_eq!(db.count("SELECT count(*) FROM documents WHERE status = 'failed'").await, 0);
            assert_eq!(give_up_after_stops(conn, t0()).await.unwrap(), if start < 3 { 0 } else { 3 });
            assert_eq!(reset_running(conn).await.unwrap(), if start < 3 { 3 } else { 0 });
        }
        assert!(claim_next(conn, t0(), &[]).await.unwrap().is_none());
        assert_eq!(db.count("SELECT count(*) FROM documents WHERE id IN ('a', 'b') AND status = 'failed' AND error = 'Margin stopped each time it read this page.'").await, 2);
        assert_eq!(db.count("SELECT count(*) FROM documents WHERE id = 'c' AND status = 'ready' AND full_text = 'failed' AND content_html = '<p>feed</p>'").await, 1);
        assert_eq!(db.count("SELECT count(*) FROM supplied_html").await, 0);
    }

    /// Failures that pass and a server that stops as it should are no hard stops.
    #[tokio::test]
    async fn only_hard_stops_give_up_a_pdf() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        db.run("UPDATE documents SET category = 'pdf' WHERE id = 'a'").await;
        let id = enqueue(conn, &db.owner, REFLOW_PDF, "a", None, t0()).await.unwrap();
        for _ in 0..4 {
            claim_next(conn, t0(), &[]).await.unwrap().unwrap();
            put_back_job(conn, id).await.unwrap();
        }
        let mut now = t0();
        for _ in 0..2 {
            claim_next(conn, now, &[]).await.unwrap().unwrap();
            let FailOutcome::Retry(at) = fail(conn, id, "passes", true, now).await.unwrap() else { panic!("no retry") };
            now = at;
        }
        assert_eq!(claim_next(conn, now, &[]).await.unwrap().unwrap().attempts, 3);
        assert_eq!(give_up_after_stops(conn, now).await.unwrap(), 0);
        assert_eq!(reset_running(conn).await.unwrap(), 1);
        assert_eq!(db.count("SELECT stops FROM jobs").await, 1);
    }

    #[test]
    fn a_layout_that_takes_too_long_costs_only_the_text_view() {
        let made = |html: &str, truncated| Some(reflow::Reflowed { html: html.into(), truncated });
        let quick = |whole, r| layout(StdDuration::from_secs(5), whole, move || r);
        assert_eq!(quick(true, made("x", false)), PdfView { html: Some("x".into()), state: "done".into() });
        assert_eq!(quick(true, made("x", true)).state, "truncated");
        assert_eq!((quick(true, None).state.as_str(), quick(false, None).state.as_str()), ("none", "failed"));
        let start = std::time::Instant::now();
        let slow = layout(StdDuration::from_millis(50), true, || {
            std::thread::sleep(StdDuration::from_secs(3));
            None
        });
        assert_eq!(slow, PdfView::default());
        assert!(start.elapsed() < StdDuration::from_secs(2));
        assert_eq!(layout(StdDuration::from_secs(5), true, || panic!("a mistake")), PdfView::default());
    }

    #[tokio::test]
    async fn the_search_text_of_a_reader_that_is_stopped_counts() {
        let run = |script: &'static str, ms| async move {
            let child = tokio::process::Command::new("sh")
                .args(["-c", script])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let out = read_output(child, StdDuration::from_millis(ms)).await.unwrap();
            (out.status.map(|s| s.success()), parse_output(&out.stdout).map(|p| (p.text, p.view.state, p.view.html)))
        };
        let words = |state: &str, html: Option<&str>| Some(("words".to_string(), state.to_string(), html.map(String::from)));
        let both = r#"echo '{"title":null,"text":"words"}'; echo '{"html":"<p onclick=\"x\">y</p>","state":"done"}'"#;
        assert_eq!(run(both, 10_000).await, (Some(true), words("done", Some("<p>y</p>"))));
        // Too slow, killed from outside, and cut in the middle of the second line.
        assert_eq!(run(r#"echo '{"title":null,"text":"words"}'; exec sleep 20"#, 700).await, (None, words("failed", None)));
        assert_eq!(run(r#"echo '{"title":null,"text":"words"}'; kill -9 $$"#, 10_000).await, (Some(false), words("failed", None)));
        assert_eq!(run(r#"echo '{"title":null,"text":"words"}'; printf '{"html":"<p>'"#, 10_000).await.1, words("failed", None));
        assert_eq!(run(r#"printf '{"title":null'; exit 1"#, 10_000).await, (Some(false), None));
        assert_eq!(run("exec sleep 20", 200).await, (None, None));
    }

    #[test]
    fn the_note_of_a_pdf_with_bad_pages() {
        let note = |json: &str| serde_json::from_str::<PdfOutput>(json).unwrap().note();
        assert_eq!(
            note(r#"{"title":null,"text":"a","pages":58,"failed_pages":2}"#).as_deref(),
            Some("2 of 58 pages gave no text or only a part of it")
        );
        assert_eq!(note(r#"{"title":null,"text":"a","pages":58,"failed_pages":0}"#), None);
        assert_eq!(note(r#"{"title":null,"text":"a"}"#), None);
    }

    #[test]
    fn text_is_capped_at_a_character_boundary() {
        assert_eq!(cap_text("abc".into(), 10), "abc");
        assert_eq!(cap_text("abcdef".into(), 3), "abc");
        assert_eq!(cap_text("aé".into(), 2), "a");
    }

    #[tokio::test]
    async fn workers_at_the_same_time_never_take_the_same_job() {
        let db = db().await;
        {
            let conn = &mut *db.pool.acquire().await.unwrap();
            for _ in 0..40 {
                enqueue(conn, &db.owner, FETCH_ARTICLE, "a", None, t0()).await.unwrap();
            }
        }
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let pool = db.pool.clone();
                tokio::spawn(async move {
                    let mut mine = vec![];
                    while let Some(job) = claim_next(&mut *pool.acquire().await.unwrap(), t0(), &[]).await.unwrap() {
                        mine.push(job.id);
                    }
                    mine
                })
            })
            .collect();
        let mut all = vec![];
        for w in workers {
            all.extend(w.await.unwrap());
        }
        all.sort();
        let n = all.len();
        all.dedup();
        assert_eq!((n, all.len()), (40, 40));
    }

    #[tokio::test]
    async fn a_claim_does_not_wait_for_a_job_that_is_locked() {
        let db = db().await;
        let mut one = db.pool.begin().await.unwrap();
        let a = enqueue(&mut *db.pool.acquire().await.unwrap(), &db.owner, FETCH_ARTICLE, "a", None, t0()).await.unwrap();
        let b = enqueue(&mut *db.pool.acquire().await.unwrap(), &db.owner, FETCH_ARTICLE, "b", None, t0()).await.unwrap();
        assert_eq!(claim_next(&mut one, t0(), &[]).await.unwrap().unwrap().id, a);
        // The first claim is not committed yet.
        let mut two = db.pool.acquire().await.unwrap();
        assert_eq!(claim_next(&mut two, t0(), &[]).await.unwrap().unwrap().id, b);
        assert_eq!(claim_next(&mut two, t0(), &[]).await.unwrap(), None);
        one.rollback().await.unwrap();
        assert_eq!(claim_next(&mut two, t0(), &[]).await.unwrap().unwrap().id, a);
    }

    #[tokio::test]
    async fn a_job_that_gives_way_waits_and_had_its_turn() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        let id = enqueue(conn, &db.owner, FETCH_ARTICLE, "a", None, t0()).await.unwrap();
        claim_next(conn, t0(), &[]).await.unwrap().unwrap();
        give_way(conn, id, t0() + Duration::seconds(5)).await.unwrap();
        assert_eq!(claim_next(conn, t0() + Duration::seconds(4), &[]).await.unwrap(), None);
        let started: Option<DateTime<Utc>> = sqlx::query_scalar("SELECT started_at FROM jobs").fetch_one(&mut *conn).await.unwrap();
        assert_eq!(started, Some(t0()));
        assert_eq!(claim_next(conn, t0() + Duration::seconds(5), &[]).await.unwrap().unwrap().attempts, 1);
    }

    #[tokio::test]
    async fn a_job_that_is_put_back_does_not_lose_an_attempt() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        let id = enqueue(conn, &db.owner, FETCH_ARTICLE, "a", None, t0()).await.unwrap();
        claim_next(conn, t0(), &[]).await.unwrap().unwrap();
        put_back_job(conn, id).await.unwrap();
        let job = claim_next(conn, t0(), &[]).await.unwrap().unwrap();
        assert_eq!((job.id, job.attempts), (id, 1));
        // A job that is done stays done.
        complete(conn, id, None, t0()).await.unwrap();
        put_back_job(conn, id).await.unwrap();
        assert_eq!(status(conn, id).await, "done");
    }

    #[tokio::test]
    async fn many_jobs_keep_their_order() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        let ids = ["c", "a", "b"].map(String::from);
        enqueue_articles(conn, &db.owner, &ids, &[Some(article_payload("C")), None, None], t0()).await.unwrap();
        let first = claim_next(conn, t0(), &[]).await.unwrap().unwrap();
        assert_eq!((first.doc_id.as_deref(), first.first_title().as_deref()), (Some("c"), Some("C")));
        assert_eq!(claim_next(conn, t0(), &[]).await.unwrap().unwrap().doc_id.as_deref(), Some("a"));
        // The payload of a job without one is empty, not a JSON null.
        assert_eq!(db.count("SELECT count(*) FROM jobs WHERE payload IS NULL").await, 2);
    }

    #[tokio::test]
    async fn users_take_turns() {
        let db = db().await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        let (big, small) = (db.owner.clone(), db.user("small").await);
        db.run("INSERT INTO documents (user_id, id, title, saved_at, updated_at) SELECT owner(), 'big' || i, '', now(), now() FROM generate_series(1, 50) i").await;
        db.run("INSERT INTO documents (user_id, id, title, saved_at, updated_at) SELECT 'small', 'small' || i, '', now(), now() FROM generate_series(1, 3) i").await;
        let ids = |name: &str, n: usize| (1..=n).map(|i| format!("{name}{i}")).collect::<Vec<_>>();
        enqueue_articles(conn, &big, &ids("big", 50), &vec![None; 50], t0()).await.unwrap();
        let mut now = t0();
        let mut order = vec![];
        for step in 0..9 {
            // The second import starts when the first is on its way.
            if step == 2 {
                enqueue_articles(conn, &small, &ids("small", 3), &vec![None; 3], t0()).await.unwrap();
            }
            // What is saved by hand still runs before both, also for the user with the long import.
            if step == 5 {
                enqueue(conn, &big, FETCH_ARTICLE, "a", None, t0()).await.unwrap();
            }
            now += Duration::seconds(1);
            let job = claim_next(conn, now, &[]).await.unwrap().unwrap();
            complete(conn, job.id, None, now).await.unwrap();
            order.push(job.doc_id.unwrap());
        }
        assert_eq!(order, ["big1", "big2", "small1", "big3", "small2", "a", "small3", "big4", "big5"]);
    }

    #[tokio::test]
    async fn a_job_cannot_have_the_document_of_another_user() {
        let db = db().await;
        let other = db.user("other").await;
        let conn = &mut *db.pool.acquire().await.unwrap();
        let e = enqueue(conn, &other, FETCH_ARTICLE, "a", None, t0()).await.unwrap_err();
        assert!(e.as_database_error().unwrap().is_foreign_key_violation());
    }
}
