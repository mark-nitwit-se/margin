//! The one worker: it takes the next job, runs it, and records how it ended. Also what happens to a job that stops the server.

use super::article::{fetch_article, read_html};
use super::become_pdf::refetch_pdf;
use super::feed::refresh_feed;
use super::import_content::import_content;
use super::pdf::{extract_pdf, not_tried, reflow_pdf, store_reflow};
use super::queue::{claim_next, complete, fail, give_way, next_run_after, put_back_job, FailOutcome};
use super::{
    change_with_result, lock_title, Job, Outcome, EXTRACT_PDF, FETCH_ARTICLE, FETCH_FULL_TEXT, FETCH_IMAGES, IMPORT_CONTENT, MAX_ATTEMPTS,
    PATIENCE, READ_HTML, REFETCH_PDF, REFLOW_PDF, REFRESH_FEED,
};
use crate::{content, db, full_text, images, AppState};
use chrono::{DateTime, Duration, Utc};
use sqlx::{Connection, PgConnection};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration as StdDuration;

/// The pause after the first attempt to record a result that did not work. The next ones are longer.
#[cfg(not(test))]
const RECORD_PAUSE: StdDuration = StdDuration::from_secs(1);
#[cfg(test)]
const RECORD_PAUSE: StdDuration = StdDuration::from_millis(20);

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
pub(super) async fn give_up(conn: &mut PgConnection, job: &Job, msg: &str, now: DateTime<Utc>) -> sqlx::Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::pdf::{enqueue_old_pdfs, OldPdfs};
    use crate::jobs::queue::tests::{db, t0};
    use crate::jobs::queue::{enqueue, reset_running};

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
        let job = claim_next(&mut db.pool.acquire().await.unwrap(), t0(), &[]).await.unwrap().unwrap();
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
}
