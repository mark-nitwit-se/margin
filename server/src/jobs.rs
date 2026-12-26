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
use crate::{blobs, content, db, feeds, full_text, images, import, net, parser, pdf, AppState};
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};
use sqlx::{AssertSqlSafe, PgConnection};
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration as StdDuration;

pub const FETCH_ARTICLE: &str = "fetch_article";
/// Reads a page that a client sent as HTML, such as the browser extension. It never fetches the page. The HTML waits in
/// `supplied_html` until the job ends.
pub const READ_HTML: &str = "read_html";
pub const EXTRACT_PDF: &str = "extract_pdf";
/// Fetches one feed and stores its newest entries. Used for subscriptions that come from an import.
pub const REFRESH_FEED: &str = "refresh_feed";
/// Reads one document from the content ZIP of its import, and does not touch the network.
pub const IMPORT_CONTENT: &str = "import_content";
/// Copies the images of an article to the server. The document is ready already, and this job never changes that.
pub const FETCH_IMAGES: &str = "fetch_images";
/// Fetches the page of a feed item, which can replace the text of the feed. The document is ready already, and this job
/// never changes that. See full_text.rs.
pub const FETCH_FULL_TEXT: &str = "fetch_full_text";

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

/// How many times a job runs before a failure that can pass becomes final.
pub const MAX_ATTEMPTS: i64 = 3;

/// The most text that is stored for one PDF.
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
pub async fn enqueue(conn: &mut PgConnection, user: &UserId, kind: &str, doc_id: &str, payload: Option<&Value>, now: DateTime<Utc>) -> sqlx::Result<i64> {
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
pub async fn enqueue_html(conn: &mut PgConnection, user: &UserId, doc_id: &str, html: &str, payload: Option<&Value>, now: DateTime<Utc>) -> sqlx::Result<()> {
    let job = enqueue(&mut *conn, user, READ_HTML, doc_id, payload, now).await?;
    sqlx::query("INSERT INTO supplied_html (job_id, html) VALUES ($1, $2)").bind(job).bind(html).execute(conn).await?;
    Ok(())
}

/// Deletes the HTML of a `read_html` job that has ended. Other jobs have none.
async fn drop_html(conn: &mut PgConnection, job: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM supplied_html WHERE job_id = $1").bind(job).execute(conn).await?;
    Ok(())
}

/// Adds a `fetch_article` job with low priority for each document, in this order.
pub async fn enqueue_articles(conn: &mut PgConnection, user: &UserId, ids: &[String], payloads: &[Option<Value>], now: DateTime<Utc>) -> sqlx::Result<()> {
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
pub async fn enqueue_images(conn: &mut PgConnection, user: &UserId, ids: &[String], priority: i64, now: DateTime<Utc>) -> sqlx::Result<u64> {
    let sql = format!("{ADD_IMAGE_JOBS} WHERE {NEEDS_IMAGES} AND d.id = ANY ($5) ORDER BY d.saved_at DESC, d.id");
    let done = sqlx::query(AssertSqlSafe(sql)).bind(FETCH_IMAGES).bind(user).bind(priority).bind(now).bind(ids).execute(conn).await?;
    Ok(done.rows_affected())
}

/// The same for a document whose text was replaced. A job that is done was for the images of the old text, so it does not
/// count. One that still waits reads the new text.
pub async fn enqueue_images_of_new_text(conn: &mut PgConnection, user: &UserId, id: &str, priority: i64, now: DateTime<Utc>) -> sqlx::Result<()> {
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
pub async fn enqueue_images_again(conn: &mut PgConnection, user: &UserId, ids: &[String], priority: i64, now: DateTime<Utc>) -> sqlx::Result<()> {
    let sql = format!(
        "{ADD_IMAGE_JOBS} WHERE d.user_id = $2 AND d.id = ANY ($5)
            AND (SELECT j.error FROM jobs j WHERE j.doc_id = d.id AND j.kind = $1 ORDER BY j.id DESC LIMIT 1) = $6
         ORDER BY d.saved_at DESC, d.id"
    );
    sqlx::query(AssertSqlSafe(sql)).bind(FETCH_IMAGES).bind(user).bind(priority).bind(now).bind(ids).bind(images::DELETED).execute(conn).await?;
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
    sqlx::query("UPDATE jobs SET status = 'queued', started_at = NULL, attempts = greatest(attempts - 1, 0) WHERE id = $1 AND status = 'running'")
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Puts a job back in the queue because the library of its user is busy, or because its result could not be recorded. It can
/// run again at `at`. The run does not count as an attempt, but the user had their turn: `started_at` stays.
pub async fn give_way(conn: &mut PgConnection, id: i64, at: DateTime<Utc>) -> sqlx::Result<()> {
    sqlx::query("UPDATE jobs SET status = 'queued', attempts = greatest(attempts - 1, 0), run_after = $1 WHERE id = $2 AND status = 'running'")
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

/// Jobs that were running when the server stopped go back to the queue. Call this before the worker starts.
/// This assumes that no other server uses the database: it would take the running jobs of that server too.
pub async fn reset_running(conn: &mut PgConnection) -> sqlx::Result<u64> {
    let done = sqlx::query("UPDATE jobs SET status = 'queued', started_at = NULL WHERE status = 'running'").execute(conn).await?;
    Ok(done.rows_affected())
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
        if self.priority < PRIORITY_FEED { PRIORITY_IMAGES } else { PRIORITY_IMAGES_LOW }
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
                tracing::warn!("jobs: {} for {} failed (attempt {}): {msg} Next attempt at {}", job.kind, job.target(), job.attempts, db::ts(at));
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
        sqlx::query("UPDATE feeds SET last_error = coalesce(last_error, $1) WHERE id = $2 AND user_id = $3").bind(msg).bind(feed_id).bind(&job.user_id).execute(&mut *conn).await?;
    }
    // An article is good without its images.
    if let Some(doc_id) = job.doc_id.as_ref().filter(|_| job.kind != FETCH_IMAGES) {
        sqlx::query("UPDATE documents SET status = 'failed', error = $1, updated_at = $2 WHERE id = $3").bind(msg).bind(db::now()).bind(doc_id).execute(conn).await?;
    }
    Ok(())
}

async fn run_job(state: &AppState, config: &Config, job: &Job) -> Outcome {
    match job.kind.as_str() {
        FETCH_ARTICLE => fetch_article(state, job).await,
        READ_HTML => read_html(state, job).await,
        EXTRACT_PDF => extract_pdf(state, config, job).await,
        REFRESH_FEED => refresh_feed(state, job).await,
        IMPORT_CONTENT => import_content(state, job).await,
        FETCH_IMAGES => match images::store_images(state, job).await {
            Ok(note) => Outcome::Done(Some(note)),
            // The database or the disk. An image that cannot be fetched is only left out.
            Err(e) => Outcome::Retry(format!("Margin could not store the images ({e:#}).")),
        },
        FETCH_FULL_TEXT => full_text::run(state, job).await,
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
fn classify_fetch_error(e: &anyhow::Error) -> (String, bool) {
    if let Some(refused) = net::refused(e) {
        return (refused.to_string(), false);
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

/// Fetches a page and finds the article in it. Returns the address that answered and the article, or how the job ends.
pub async fn read_page(state: &AppState, url: &str) -> Result<(String, parser::Parsed), Outcome> {
    let (final_url, html) = parser::fetch_html(&state.http, url).await.map_err(|e| {
        tracing::debug!("fetch {url}: {e:#}");
        let (msg, retry) = classify_fetch_error(&e);
        if retry { Outcome::Retry(msg) } else { Outcome::Fail(msg) }
    })?;
    let page_url = final_url.clone();
    match find_article(html, final_url).await {
        Ok(parsed) => Ok((page_url, parsed)),
        Err(e) => {
            tracing::warn!("could not parse {url}: {e}");
            Err(no_article())
        }
    }
}

fn no_article() -> Outcome {
    Outcome::Fail("Margin could not find an article on this page.".into())
}

/// Finds the article in a page. `url` is the base of its relative addresses. The error is for the log.
async fn find_article(html: String, url: String) -> Result<parser::Parsed, String> {
    // Article extraction is CPU work. It runs off the async threads.
    match tokio::task::spawn_blocking(move || parser::parse_article(&html, &url)).await {
        Ok(Ok(parsed)) => Ok(parsed),
        Ok(Err(e)) => Err(format!("{e:#}")),
        Err(e) => Err(format!("the article parser failed: {e}")),
    }
}

async fn fetch_article(state: &AppState, job: &Job) -> Outcome {
    let url = match live_doc(state, job.doc()).await {
        Ok(Some((url, _))) => url,
        Ok(None) => return Outcome::Done(Some("the document was deleted".into())),
        Err(e) => return Outcome::Retry(format!("Margin could not read its database ({e}).")),
    };
    let Some(url) = url else { return Outcome::Fail("This document has no address.".into()) };

    let (page_url, parsed) = match read_page(state, &url).await {
        Ok(r) => r,
        Err(outcome) => return outcome,
    };
    match store_article(state, job, &url, &page_url, parsed).await {
        Ok(note) => Outcome::Done(note),
        Err(e) => Outcome::Retry(format!("Margin could not store the page ({e}).")),
    }
}

/// The same as `fetch_article`, with the HTML that the client sent in the place of a request to the site.
async fn read_html(state: &AppState, job: &Job) -> Outcome {
    let work = async {
        let Some((url, _)) = live_doc(state, job.doc()).await? else { return Ok(None) };
        let html: Option<String> = sqlx::query_scalar("SELECT s.html FROM supplied_html s JOIN jobs j ON j.id = s.job_id WHERE j.id = $1 AND j.user_id = $2")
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
    let parsed = match find_article(html, url.clone()).await {
        Ok(parsed) => parsed,
        Err(e) => {
            // Without the address: this page can be behind a login, and its address can have a token in it.
            tracing::warn!("could not parse the supplied page of {}: {e}", job.doc());
            return no_article();
        }
    };
    match store_article(state, job, &url, &url, parsed).await {
        Ok(note) => Outcome::Done(note),
        Err(e) => Outcome::Retry(format!("Margin could not store the page ({e}).")),
    }
}

/// Stores a page. The job is done in the same transaction, so a page that is stored is never read again.
async fn store_article(state: &AppState, job: &Job, url: &str, page_url: &str, parsed: parser::Parsed) -> sqlx::Result<Option<String>> {
    let mut tx = change_with_result(state, job).await?;
    let Some(title) = lock_title(&mut tx, job.doc()).await? else { return Ok(Some("the document was deleted".into())) };
    // The parser gives the address as the title of a page that has none.
    let page_title = if parsed.title == page_url { String::new() } else { db::clean(parsed.title) };
    let title = article_title(&title, url, job.first_title().as_deref(), &page_title);
    let published = parsed.published_at.map(db::clean);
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
            content_html = $8, word_count = $9, status = 'ready', error = NULL, updated_at = $10
         WHERE id = $11 RETURNING title, author"
    );
    let (title, author): (String, Option<String>) = sqlx::query_as(AssertSqlSafe(sql))
        .bind(&title)
        .bind(parsed.author.map(db::clean))
        .bind(parsed.site_name.map(db::clean))
        .bind(parsed.excerpt.map(db::clean))
        .bind(parsed.image_url.map(db::clean))
        .bind(&published)
        .bind(published.as_deref().and_then(import::parse_date))
        .bind(db::clean(parsed.content_html))
        .bind(parsed.word_count)
        .bind(db::now())
        .bind(job.doc())
        .fetch_one(&mut *tx)
        .await?;
    db::index_doc(&mut tx, job.doc(), &title, author.as_deref(), &db::clean(parsed.content_text)).await?;
    // The worker sees the job by itself: it looks at the queue after each job.
    enqueue_images(&mut tx, &job.user_id, &[job.doc().to_string()], job.image_priority(), Utc::now()).await?;
    complete(&mut tx, job.id, None, Utc::now()).await?;
    tx.commit().await?;
    Ok(None)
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
            if retry { Outcome::Retry(msg) } else { Outcome::Fail(feeds::error_text(&e)) }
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
            Ok(file) => store_pdf_file(state, job, &user, &file).await,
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
        "UPDATE documents SET content_html = $1, word_count = $2, {}, {}, status = 'ready', error = NULL, updated_at = $5 WHERE id = $6 RETURNING author",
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

/// Makes the document a PDF with this file, and queues the job that reads its text. The document stays `processing`.
/// Returns a note if the document is gone.
async fn store_pdf_file(state: &AppState, job: &Job, user: &UserId, file: &blobs::Stored) -> sqlx::Result<Option<String>> {
    let mut tx = change(state, job).await?;
    let Some(title) = lock_title(&mut tx, job.doc()).await? else { return Ok(Some("the document was deleted".into())) };
    let url: Option<String> = sqlx::query_scalar("UPDATE documents SET category = 'pdf', file_hash = $1, file_size = $2, updated_at = $3 WHERE id = $4 RETURNING url")
        .bind(&file.hash)
        .bind(file.size as i64)
        .bind(db::now())
        .bind(job.doc())
        .fetch_one(&mut *tx)
        .await?;
    let payload = imported_pdf_payload(&title, url.as_deref());
    enqueue_with(&mut tx, user, EXTRACT_PDF, Target::Doc(job.doc()), Some(&payload), PRIORITY_LOW, Utc::now()).await?;
    complete(&mut tx, job.id, None, Utc::now()).await?;
    tx.commit().await?;
    Ok(None)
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

/// What the `extract-pdf` subcommand prints.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PdfOutput {
    pub title: Option<String>,
    pub text: String,
    #[serde(default)]
    pub pages: usize,
    /// The pages that could not be read, or only in part.
    #[serde(default)]
    pub failed_pages: usize,
}

impl PdfOutput {
    /// The note for the job when some pages could not be read.
    fn note(&self) -> Option<String> {
        (self.failed_pages > 0).then(|| format!("{} of {} pages gave no text or only a part of it", self.failed_pages, self.pages))
    }
}

/// The `extract-pdf <path>` subcommand: reads the text of a PDF and prints it as JSON.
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
            let out = PdfOutput { title: t.title, text: cap_text(t.text, MAX_PDF_TEXT), pages: t.pages, failed_pages: t.failed_pages };
            println!("{}", serde_json::to_string(&out).unwrap());
            0
        }
        Err(e) => {
            eprintln!("could not read the text: {e:#}");
            1
        }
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

async fn extract_pdf(state: &AppState, config: &Config, job: &Job) -> Outcome {
    let title = match live_doc(state, job.doc()).await {
        Ok(Some((_, title))) => title,
        Ok(None) => return Outcome::Done(Some("the document was deleted".into())),
        Err(e) => return Outcome::Retry(format!("Margin could not read its database ({e}).")),
    };
    let mut found = None;
    // Twice, because an old file can move to the store in between.
    for _ in 0..2 {
        match blobs::document_file(state, &job.user_id, job.doc()).await {
            Ok(Some(path)) if path.exists() => {
                found = Some(path);
                break;
            }
            Ok(Some(_)) => {}
            Ok(None) => return Outcome::Fail("This document has no file.".into()),
            Err(e) => return Outcome::Retry(format!("Margin could not read its database ({e}).")),
        }
    }
    let Some(path) = found else { return Outcome::Fail("The file of this document is missing.".into()) };
    let doc = job.doc();

    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return Outcome::Retry(format!("Margin could not start the PDF reader ({e}).")),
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
        Err(e) => return Outcome::Retry(format!("Margin could not start the PDF reader ({e}).")),
    };
    // When the time is up, the future is dropped with the child, and `kill_on_drop` stops it.
    let out = match tokio::time::timeout(config.pdf_timeout, child.wait_with_output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => return Outcome::Retry(format!("The PDF reader failed ({e}).")),
        Err(_) => {
            tracing::warn!("the PDF reader took more than {}s on document {doc} and was stopped; the document has no search text", config.pdf_timeout.as_secs());
            return pdf_without_text(state, job, "timed out").await;
        }
    };
    if !out.status.success() {
        // An old file that moved to the store before the reader opened it. The next attempt finds it there.
        if !path.exists() {
            return Outcome::Retry("The file of this document is missing.".into());
        }
        let err = String::from_utf8_lossy(&out.stderr);
        tracing::warn!("the PDF reader could not read document {doc} ({}): {}", out.status, err.trim().lines().last().unwrap_or(""));
        return pdf_without_text(state, job, &format!("no text ({})", out.status)).await;
    }
    let parsed: PdfOutput = match serde_json::from_slice(&out.stdout) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("the PDF reader gave output that is not valid for document {doc}: {e}");
            return pdf_without_text(state, job, "output not valid").await;
        }
    };
    let note = parsed.note();
    if let Some(note) = &note {
        tracing::warn!("the PDF reader could not read all of document {doc}: {note}");
    }
    let text = pdf::PdfText {
        title: parsed.title.map(db::clean).filter(|t| !t.is_empty()),
        text: cap_text(db::clean(parsed.text), MAX_PDF_TEXT),
        pages: parsed.pages,
        failed_pages: parsed.failed_pages,
    };
    match store_pdf_text(state, job, &title, text, note).await {
        Ok(note) => Outcome::Done(note),
        Err(e) => Outcome::Retry(format!("Margin could not store the text ({e}).")),
    }
}

/// Stores the text of a PDF, and the end of the job in the same transaction. Returns the note of the job.
async fn store_pdf_text(state: &AppState, job: &Job, title: &str, text: pdf::PdfText, note: Option<String>) -> sqlx::Result<Option<String>> {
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
        .bind(text.excerpt())
        .bind(text.word_count())
        .bind(db::now())
        .bind(job.doc())
        .fetch_one(&mut *tx)
        .await?;
    db::index_doc(&mut tx, job.doc(), &title, author.as_deref(), &text.text).await?;
    complete(&mut tx, job.id, note.as_deref(), Utc::now()).await?;
    tx.commit().await?;
    Ok(note)
}

/// A PDF whose text could not be read is still readable. Only its search text is missing.
async fn pdf_without_text(state: &AppState, job: &Job, note: &str) -> Outcome {
    let store = async {
        let mut tx = change_with_result(state, job).await?;
        sqlx::query("UPDATE documents SET status = 'ready', error = NULL, updated_at = $1 WHERE id = $2").bind(db::now()).bind(job.doc()).execute(&mut *tx).await?;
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
        db.run("INSERT INTO feeds (user_id, id, url, title, created_at) VALUES (owner(), 'f', 'https://f.example.com/rss', 'F', '2026-01-01')").await;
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
            let text = pdf::PdfText { title: Some("From the PDF".into()), text: "words".into(), pages: 2, failed_pages: 1 };
            let note = Some("a note".to_string());
            assert_eq!(store_pdf_text(&state, &job, title, text, note.clone()).await.unwrap(), note);
            let stored: Option<String> = sqlx::query_scalar("SELECT error FROM jobs WHERE id = $1 AND status = 'done'").bind(job.id).fetch_one(&db.pool).await.unwrap();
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
                enqueue(conn, &db.owner, EXTRACT_PDF, doc, Some(&pdf_payload(if doc == "a" { "file name" } else { "b" })), t0()).await.unwrap();
                claim_next(conn, t0(), &[]).await.unwrap().unwrap()
            };
            let text = pdf::PdfText { title: Some("From the PDF".into()), text: "words".into(), pages: 1, failed_pages: 0 };
            store_pdf_text(&state, &job, if doc == "a" { "file name" } else { "b" }, text, None).await.unwrap();
            let row: (String, Option<String>, Option<String>) =
                sqlx::query_as("SELECT title, excerpt, author FROM documents WHERE id = $1 AND status = 'ready'").bind(doc).fetch_one(&db.pool).await.unwrap();
            assert_eq!((row.0.as_str(), row.1.as_deref(), row.2.as_deref()), expected);
        }
        // The search keeps the author.
        assert_eq!(db.count("SELECT count(*) FROM document_search WHERE doc_id = 'a' AND tsv @@ to_tsquery('simple', 'quokka & words')").await, 1);
        let _ = std::fs::remove_dir_all(&state.data_dir);
    }

    #[test]
    fn the_note_of_a_pdf_with_bad_pages() {
        let note = |json: &str| serde_json::from_str::<PdfOutput>(json).unwrap().note();
        assert_eq!(note(r#"{"title":null,"text":"a","pages":58,"failed_pages":2}"#).as_deref(), Some("2 of 58 pages gave no text or only a part of it"));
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
