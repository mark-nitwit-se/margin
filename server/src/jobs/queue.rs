//! The rows of the queue: what adds a job, takes one, and records how it ended. The rules are in the comment of the module `jobs`.

use super::{Job, JobKind, MAX_ATTEMPTS, PRIORITY_IMAGES_LOW, PRIORITY_LOW, PRIORITY_NORMAL};
use crate::auth::UserId;
use crate::images;
use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use sqlx::{AssertSqlSafe, PgConnection};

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
    kind: JobKind,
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
    kind: JobKind,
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
    .bind(kind.as_str())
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
    let job = enqueue(&mut *conn, user, JobKind::ReadHtml, doc_id, Some(payload), now).await?;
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
    enqueue_many(conn, user, JobKind::FetchArticle, ids, payloads, PRIORITY_LOW, now).await
}

/// Adds a job of this kind for each document, in this order.
pub async fn enqueue_many(
    conn: &mut PgConnection,
    user: &UserId,
    kind: JobKind,
    ids: &[String],
    payloads: &[Option<Value>],
    priority: i64,
    now: DateTime<Utc>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO jobs (kind, doc_id, priority, payload, run_after, created_at, user_id)
         SELECT $1, id, $2, payload, $3, $3, $6 FROM unnest($4::text[], $5::jsonb[]) WITH ORDINALITY AS n (id, payload, place) ORDER BY place",
    )
    .bind(kind.as_str())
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
    let done = sqlx::query(AssertSqlSafe(sql))
        .bind(JobKind::FetchImages.as_str())
        .bind(user)
        .bind(priority)
        .bind(now)
        .bind(ids)
        .execute(conn)
        .await?;
    Ok(done.rows_affected())
}

/// The same for a document whose text was replaced. A job that is done was for the images of the old text, so it does not
/// count. One that still waits reads the new text. One that runs does not count either: it has read the old text already, which can
/// happen when a request replaces the text beside the worker (refetch.rs).
pub async fn enqueue_images_of_new_text(
    conn: &mut PgConnection,
    user: &UserId,
    id: &str,
    priority: i64,
    now: DateTime<Utc>,
) -> sqlx::Result<()> {
    let sql = format!(
        "{ADD_IMAGE_JOBS} WHERE d.id = $5 AND d.user_id = $2 AND d.location != 'feed' AND strpos(d.content_html, '<img ') > 0
            AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.doc_id = d.id AND j.kind = $1 AND j.status = 'queued')"
    );
    sqlx::query(AssertSqlSafe(sql)).bind(JobKind::FetchImages.as_str()).bind(user).bind(priority).bind(now).bind(id).execute(conn).await?;
    Ok(())
}

/// The same for the whole library of a user, without the Trash: articles from before images were copied. These can be
/// many, so they go after everything else. Take `Lock::ManyDocuments` first, so that two of these add no job twice.
pub async fn enqueue_missing_images(conn: &mut PgConnection, user: &UserId, now: DateTime<Utc>) -> sqlx::Result<u64> {
    let sql = format!("{ADD_IMAGE_JOBS} WHERE {NEEDS_IMAGES} AND d.deleted_at IS NULL ORDER BY d.saved_at DESC, d.id");
    let done = sqlx::query(AssertSqlSafe(sql))
        .bind(JobKind::FetchImages.as_str())
        .bind(user)
        .bind(PRIORITY_IMAGES_LOW)
        .bind(now)
        .execute(conn)
        .await?;
    Ok(done.rows_affected())
}

/// How many documents `enqueue_missing_images` would add a job for now, and how many `fetch_images` jobs of the user wait
/// or run.
pub async fn count_missing_images(conn: &mut PgConnection, user: &UserId) -> sqlx::Result<(i64, i64)> {
    let sql = format!(
        "SELECT (SELECT count(*) FROM documents d WHERE {NEEDS_IMAGES} AND d.deleted_at IS NULL),
            (SELECT count(*) FROM jobs WHERE user_id = $2 AND kind = $1 AND status IN ('queued', 'running'))"
    );
    sqlx::query_as(AssertSqlSafe(sql)).bind(JobKind::FetchImages.as_str()).bind(user).fetch_one(conn).await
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
        .bind(JobKind::FetchImages.as_str())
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

#[cfg(test)]
#[path = "queue_tests.rs"]
pub(super) mod tests;
