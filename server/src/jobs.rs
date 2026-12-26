//! The background job queue.
//!
//! Slow work (fetching a page, reading the text of a PDF) does not run in the request. A handler inserts a
//! row in `jobs` and wakes the worker. One worker runs one job at a time, so the server stays light on a small
//! machine. Jobs run by priority, then oldest first: a link saved by hand runs before the backlog of an import. A job that fails for a reason that can pass (a network error, HTTP 5xx or 429)
//! goes back to the queue with a growing delay in `run_after`, up to `MAX_ATTEMPTS` attempts.
//!
//! The queue functions take a `&Connection` and do no I/O, so that they can be tested on their own.

use crate::{db, feeds, parser, pdf, AppState};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::time::Duration as StdDuration;

pub const FETCH_ARTICLE: &str = "fetch_article";
pub const EXTRACT_PDF: &str = "extract_pdf";
/// Fetches one feed and stores its newest entries. Used for subscriptions that come from an import.
pub const REFRESH_FEED: &str = "refresh_feed";

/// Jobs with a lower number run first.
pub const PRIORITY_NORMAL: i64 = 0;
/// The first fetch of an imported feed: one request each, so it goes before the links of an import.
pub const PRIORITY_FEED: i64 = 5;
/// Background work that must not hold up what the user does by hand, such as the links of an import.
pub const PRIORITY_LOW: i64 = 10;

/// How many times a job runs before a failure that can pass becomes final.
pub const MAX_ATTEMPTS: i64 = 3;

/// The most text that is stored for one PDF.
pub const MAX_PDF_TEXT: usize = 5 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub id: i64,
    pub kind: String,
    /// The document of the job. Feed jobs have a feed instead.
    pub doc_id: Option<String>,
    pub feed_id: Option<String>,
    /// Includes the current run.
    pub attempts: i64,
    pub payload: Option<String>,
}

fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// What a job works on.
#[derive(Debug, Clone, Copy)]
pub enum Target<'a> {
    Doc(&'a str),
    Feed(&'a str),
}

/// Adds a job for a document, with normal priority. It can run at once.
pub fn enqueue(conn: &Connection, kind: &str, doc_id: &str, payload: Option<&Value>, now: DateTime<Utc>) -> rusqlite::Result<i64> {
    enqueue_with(conn, kind, Target::Doc(doc_id), payload, PRIORITY_NORMAL, now)
}

/// Adds a job to the queue. It can run at once.
pub fn enqueue_with(
    conn: &Connection,
    kind: &str,
    target: Target,
    payload: Option<&Value>,
    priority: i64,
    now: DateTime<Utc>,
) -> rusqlite::Result<i64> {
    let (doc_id, feed_id) = match target {
        Target::Doc(d) => (Some(d), None),
        Target::Feed(f) => (None, Some(f)),
    };
    let mut stmt = conn.prepare_cached(
        "INSERT INTO jobs (kind, doc_id, feed_id, priority, status, attempts, payload, run_after, created_at)
         VALUES (?1, ?2, ?3, ?4, 'queued', 0, ?5, ?6, ?6)",
    )?;
    stmt.execute(params![kind, doc_id, feed_id, priority, payload.map(|p| p.to_string()), ts(now)])?;
    Ok(conn.last_insert_rowid())
}

/// Takes the job that can run now with the best priority, oldest first, and marks it `running`.
/// One statement, so a job is never taken twice.
pub fn claim_next(conn: &Connection, now: DateTime<Utc>) -> rusqlite::Result<Option<Job>> {
    let now = ts(now);
    conn.query_row(
        "UPDATE jobs SET status = 'running', attempts = attempts + 1, started_at = ?1, finished_at = NULL
         WHERE id = (SELECT id FROM jobs WHERE status = 'queued' AND run_after <= ?1 ORDER BY priority, id LIMIT 1)
         RETURNING id, kind, doc_id, feed_id, attempts, payload",
        [&now],
        |r| Ok(Job { id: r.get(0)?, kind: r.get(1)?, doc_id: r.get(2)?, feed_id: r.get(3)?, attempts: r.get(4)?, payload: r.get(5)? }),
    )
    .optional()
}

/// Marks a job as done. `note` keeps a remark for the log, such as a PDF that gave no text.
pub fn complete(conn: &Connection, id: i64, note: Option<&str>, now: DateTime<Utc>) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE jobs SET status = 'done', error = ?1, finished_at = ?2 WHERE id = ?3",
        params![note, ts(now), id],
    )?;
    Ok(())
}

#[derive(Debug, PartialEq)]
pub enum FailOutcome {
    /// The job is queued again and runs at this time.
    Retry(String),
    /// The job failed for good.
    Failed,
}

/// The wait before the next attempt: 5 seconds, then 20, then 80.
pub fn backoff(attempts: i64) -> Duration {
    Duration::seconds(5 * 4i64.pow(attempts.clamp(1, 6) as u32 - 1))
}

/// Records a failure. A failure that can pass is retried until the job has run `MAX_ATTEMPTS` times.
pub fn fail(conn: &Connection, id: i64, error: &str, retryable: bool, now: DateTime<Utc>) -> rusqlite::Result<FailOutcome> {
    let attempts: i64 = conn.query_row("SELECT attempts FROM jobs WHERE id = ?1", [id], |r| r.get(0)).optional()?.unwrap_or(MAX_ATTEMPTS);
    if retryable && attempts < MAX_ATTEMPTS {
        let at = ts(now + backoff(attempts));
        conn.execute(
            "UPDATE jobs SET status = 'queued', error = ?1, run_after = ?2, finished_at = NULL WHERE id = ?3",
            params![error, at, id],
        )?;
        Ok(FailOutcome::Retry(at))
    } else {
        conn.execute(
            "UPDATE jobs SET status = 'failed', error = ?1, finished_at = ?2 WHERE id = ?3",
            params![error, ts(now), id],
        )?;
        Ok(FailOutcome::Failed)
    }
}

/// Jobs that were running when the server stopped go back to the queue. Call this before the worker starts.
pub fn reset_running(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute("UPDATE jobs SET status = 'queued', started_at = NULL WHERE status = 'running'", [])
}

/// Removes finished jobs older than `days`.
pub fn prune(conn: &Connection, days: i64, now: DateTime<Utc>) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM jobs WHERE status IN ('done', 'failed') AND finished_at < ?1",
        [ts(now - Duration::days(days))],
    )
}

/// When the next queued job can run, if there is one.
pub fn next_run_after(conn: &Connection) -> rusqlite::Result<Option<DateTime<Utc>>> {
    let at: Option<String> = conn.query_row("SELECT min(run_after) FROM jobs WHERE status = 'queued'", [], |r| r.get(0))?;
    Ok(at.and_then(|a| DateTime::parse_from_rfc3339(&a).ok()).map(|a| a.with_timezone(&Utc)))
}

/// True if the document has a job that is queued or running.
pub fn has_active_job(conn: &Connection, doc_id: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM jobs WHERE doc_id = ?1 AND status IN ('queued', 'running'))",
        [doc_id],
        |r| r.get(0),
    )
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
enum Outcome {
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

/// Runs jobs one at a time, for as long as the server runs.
pub async fn run_worker(state: AppState, config: Config) {
    let config = std::sync::Arc::new(config);
    loop {
        let claimed = {
            let conn = state.db.lock().unwrap();
            claim_next(&conn, Utc::now())
        };
        let job = match claimed {
            Ok(Some(job)) => job,
            Ok(None) => {
                // Sleep until a job is added, the next retry is due, or the slow timer fires.
                let next = {
                    let conn = state.db.lock().unwrap();
                    next_run_after(&conn).ok().flatten()
                };
                let mut wait = StdDuration::from_secs(30);
                if let Some(at) = next {
                    let until = (at - Utc::now()).to_std().unwrap_or(StdDuration::ZERO);
                    wait = wait.min(until.max(StdDuration::from_millis(50)));
                }
                tokio::select! {
                    _ = state.jobs.notified() => {}
                    _ = tokio::time::sleep(wait) => {}
                }
                continue;
            }
            Err(e) => {
                tracing::error!("jobs: could not read the queue: {e}");
                tokio::time::sleep(StdDuration::from_secs(5)).await;
                continue;
            }
        };

        // The job runs in its own task: a panic ends that task, not the worker.
        let started = std::time::Instant::now();
        let (st, cfg, j) = (state.clone(), config.clone(), job.clone());
        let outcome = match tokio::spawn(async move { run_job(&st, &cfg, &j).await }).await {
            Ok(o) => o,
            Err(e) => {
                tracing::error!("jobs: {} for {} stopped unexpectedly: {e}", job.kind, job.target());
                Outcome::Fail("Margin had an internal problem with this document.".into())
            }
        };
        let ms = started.elapsed().as_millis();
        if let Err(e) = record(&state, &job, outcome, ms) {
            tracing::error!("jobs: could not record the result of job {}: {e}", job.id);
        }
    }
}

impl Job {
    /// The document or feed id, for the log.
    fn target(&self) -> &str {
        self.doc_id.as_deref().or(self.feed_id.as_deref()).unwrap_or("?")
    }

    /// The document id. Document jobs always have one.
    fn doc(&self) -> &str {
        self.doc_id.as_deref().unwrap_or("")
    }

    /// The title in the payload: the title the document had when the job was added.
    fn first_title(&self) -> Option<String> {
        self.payload.as_deref().and_then(|p| serde_json::from_str::<Value>(p).ok()).and_then(|v| v["title"].as_str().map(String::from))
    }
}

fn record(state: &AppState, job: &Job, outcome: Outcome, ms: u128) -> rusqlite::Result<()> {
    let conn = state.db.lock().unwrap();
    let now = Utc::now();
    match outcome {
        Outcome::Done(note) => {
            tracing::info!("jobs: {} for {} done in {ms} ms", job.kind, job.target());
            complete(&conn, job.id, note.as_deref(), now)
        }
        Outcome::Retry(msg) => finish_failure(&conn, job, &msg, true, now),
        Outcome::Fail(msg) => finish_failure(&conn, job, &msg, false, now),
    }
}

fn finish_failure(conn: &Connection, job: &Job, msg: &str, retryable: bool, now: DateTime<Utc>) -> rusqlite::Result<()> {
    match fail(conn, job.id, msg, retryable, now)? {
        FailOutcome::Retry(at) => {
            tracing::warn!("jobs: {} for {} failed (attempt {}): {msg} Next attempt at {at}", job.kind, job.target(), job.attempts);
        }
        FailOutcome::Failed => {
            tracing::warn!("jobs: {} for {} failed: {msg}", job.kind, job.target());
            // A feed keeps its row. Its `last_error` was set when the fetch failed.
            if let Some(doc_id) = &job.doc_id {
                conn.execute(
                    "UPDATE documents SET status = 'failed', error = ?1, updated_at = ?2 WHERE id = ?3",
                    params![msg, db::now(), doc_id],
                )?;
            }
        }
    }
    Ok(())
}

async fn run_job(state: &AppState, config: &Config, job: &Job) -> Outcome {
    match job.kind.as_str() {
        FETCH_ARTICLE => fetch_article(state, job).await,
        EXTRACT_PDF => extract_pdf(state, config, job).await,
        REFRESH_FEED => refresh_feed(state, job).await,
        other => Outcome::Fail(format!("Margin does not know the job \"{other}\".")),
    }
}

/// The document of a job, if it still exists and is not in the Trash.
fn live_doc<T>(state: &AppState, id: &str, cols: &str, f: impl FnOnce(&rusqlite::Row) -> rusqlite::Result<T>) -> Option<T> {
    let conn = state.db.lock().unwrap();
    conn.query_row(&format!("SELECT {cols} FROM documents WHERE id = ?1 AND deleted_at IS NULL"), [id], f)
        .optional()
        .ok()
        .flatten()
}

/// Turns a fetch error into a sentence for the user, and says whether a new attempt can help.
fn classify_fetch_error(e: &anyhow::Error) -> (String, bool) {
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

async fn fetch_article(state: &AppState, job: &Job) -> Outcome {
    let Some(url) = live_doc(state, job.doc(), "url", |r| r.get::<_, Option<String>>(0)) else {
        return Outcome::Done(Some("the document was deleted".into()));
    };
    let Some(url) = url else { return Outcome::Fail("This document has no address.".into()) };

    let (final_url, html) = match parser::fetch_html(&state.http, &url).await {
        Ok(r) => r,
        Err(e) => {
            tracing::debug!("fetch {url}: {e:#}");
            let (msg, retry) = classify_fetch_error(&e);
            return if retry { Outcome::Retry(msg) } else { Outcome::Fail(msg) };
        }
    };
    // Article extraction is CPU work. It runs off the async threads.
    let page_url = final_url.clone();
    let parsed = match tokio::task::spawn_blocking(move || parser::parse_article(&html, &final_url)).await {
        Ok(Ok(p)) => p,
        Ok(Err(e)) => {
            tracing::warn!("could not parse {url}: {e:#}");
            return Outcome::Fail("Margin could not find an article on this page.".into());
        }
        Err(e) => {
            tracing::warn!("the article parser failed on {url}: {e}");
            return Outcome::Fail("Margin could not find an article on this page.".into());
        }
    };

    let conn = state.db.lock().unwrap();
    // The document may have been deleted for good while the page was loading.
    let current: Option<String> =
        conn.query_row("SELECT title FROM documents WHERE id = ?1", [job.doc()], |r| r.get(0)).optional().unwrap_or(None);
    let Some(title) = current else { return Outcome::Done(Some("the document was deleted".into())) };
    // The parser gives the address as the title of a page that has none.
    let page_title = if parsed.title == page_url { "" } else { parsed.title.as_str() };
    let title = article_title(&title, &url, job.first_title().as_deref(), page_title);
    let res = conn
        .execute(
            "UPDATE documents SET title = ?1, author = ?2, site_name = ?3, excerpt = ?4, image_url = coalesce(?5, image_url), published_at = ?6,
                content_html = ?7, word_count = ?8, status = 'ready', error = NULL, updated_at = ?9
             WHERE id = ?10",
            params![
                title,
                parsed.author,
                parsed.site_name,
                parsed.excerpt,
                parsed.image_url,
                parsed.published_at,
                parsed.content_html,
                parsed.word_count,
                db::now(),
                job.doc()
            ],
        )
        .and_then(|_| db::index_doc(&conn, job.doc(), &title, parsed.author.as_deref(), &parsed.content_text));
    match res {
        Ok(()) => Outcome::Done(None),
        Err(e) => Outcome::Retry(format!("Margin could not store the page ({e}).")),
    }
}

/// The title of a document after its page was read. The title of the page replaces a provisional title: the
/// address, or the title that the job started with (an imported title). A title that the user changed in the
/// meantime stays, and so does the current title when the page has none.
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
    let row: Option<(String, String)> = {
        let conn = state.db.lock().unwrap();
        conn.query_row("SELECT url, title FROM feeds WHERE id = ?1", [feed_id], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten()
    };
    let Some((url, title)) = row else { return Outcome::Done(Some("the feed was removed".into())) };
    match feeds::fetch_feed(&state.http, &url).await {
        Ok((final_url, feed)) => {
            {
                let conn = state.db.lock().unwrap();
                // The address that answered is kept, unless another subscription has it already.
                let _ = conn.execute("UPDATE OR IGNORE feeds SET url = ?1 WHERE id = ?2", params![final_url, feed_id]);
                let _ = conn.execute(
                    "UPDATE feeds SET site_url = coalesce(site_url, ?1) WHERE id = ?2",
                    params![feeds::feed_site_url(&feed), feed_id],
                );
            }
            // A new subscription starts with its 20 most recent items.
            match feeds::store_entries(state, feed_id, &title, &feed, 20) {
                Ok(n) => Outcome::Done(Some(format!("{n} items"))),
                Err(e) => Outcome::Retry(format!("Margin could not store the feed ({e:#}).")),
            }
        }
        Err(e) => {
            tracing::debug!("feed {url}: {e:#}");
            {
                let conn = state.db.lock().unwrap();
                let _ = conn.execute("UPDATE feeds SET last_error = ?1 WHERE id = ?2", params![format!("{e:#}"), feed_id]);
            }
            let (msg, retry) = classify_fetch_error(&e);
            if retry { Outcome::Retry(msg) } else { Outcome::Fail(format!("{e:#}")) }
        }
    }
}

/// What the `extract-pdf` subcommand prints.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PdfOutput {
    pub title: Option<String>,
    pub text: String,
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
            let out = PdfOutput { title: t.title, text: cap_text(t.text, MAX_PDF_TEXT) };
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
    let Some((rel, title)) = live_doc(state, job.doc(), "file_path, title", |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)))
    else {
        return Outcome::Done(Some("the document was deleted".into()));
    };
    let Some(rel) = rel else { return Outcome::Fail("This document has no file.".into()) };
    let path = state.data_dir.join(&rel);
    if !path.exists() {
        return Outcome::Fail("The file of this document is missing.".into());
    }
    let first_title = job.first_title();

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
            tracing::warn!("the PDF reader took more than {}s on {rel} and was stopped; the document has no search text", config.pdf_timeout.as_secs());
            return pdf_without_text(state, job, "timed out");
        }
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        tracing::warn!("the PDF reader could not read {rel} ({}): {}", out.status, err.trim().lines().last().unwrap_or(""));
        return pdf_without_text(state, job, &format!("no text ({})", out.status));
    }
    let parsed: PdfOutput = match serde_json::from_slice(&out.stdout) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("the PDF reader gave output that is not valid for {rel}: {e}");
            return pdf_without_text(state, job, "output not valid");
        }
    };
    let text = pdf::PdfText { title: parsed.title, text: cap_text(parsed.text, MAX_PDF_TEXT) };

    let conn = state.db.lock().unwrap();
    let current: Option<String> = conn.query_row("SELECT title FROM documents WHERE id = ?1", [job.doc()], |r| r.get(0)).optional().unwrap_or(None);
    let Some(current) = current else { return Outcome::Done(Some("the document was deleted".into())) };
    // The title from the PDF replaces the file name, but not a title that the user changed.
    let unchanged = first_title.as_deref().map_or(current == title, |f| f == current);
    let new_title = match &text.title {
        Some(t) if unchanged => t.clone(),
        _ => current,
    };
    let res = conn
        .execute(
            "UPDATE documents SET title = ?1, excerpt = ?2, word_count = ?3, status = 'ready', error = NULL, updated_at = ?4 WHERE id = ?5",
            params![new_title, text.excerpt(), text.word_count(), db::now(), job.doc()],
        )
        .and_then(|_| db::index_doc(&conn, job.doc(), &new_title, None, &text.text));
    match res {
        Ok(()) => Outcome::Done(None),
        Err(e) => Outcome::Retry(format!("Margin could not store the text ({e}).")),
    }
}

/// A PDF whose text could not be read is still readable. Only its search text is missing.
fn pdf_without_text(state: &AppState, job: &Job, note: &str) -> Outcome {
    let conn = state.db.lock().unwrap();
    let res = conn.execute(
        "UPDATE documents SET status = 'ready', error = NULL, updated_at = ?1 WHERE id = ?2",
        params![db::now(), job.doc()],
    );
    match res {
        Ok(_) => Outcome::Done(Some(note.to_string())),
        Err(e) => Outcome::Retry(format!("Margin could not store the document ({e}).")),
    }
}

/// The payload of an `extract_pdf` job: the title the document had when the job was added.
pub fn pdf_payload(title: &str) -> Value {
    json!({ "title": title })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let dir = std::env::temp_dir().join(format!("margin-test-{}", uuid::Uuid::new_v4()));
        let conn = crate::db::open(&dir).unwrap();
        for id in ["a", "b", "c"] {
            conn.execute(
                "INSERT INTO documents (id, title, status, saved_at, updated_at) VALUES (?1, ?1, 'processing', '2026-01-01', '2026-01-01')",
                [id],
            )
            .unwrap();
        }
        conn
    }

    fn t0() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-06-01T12:00:00Z").unwrap().with_timezone(&Utc)
    }

    fn status(conn: &Connection, id: i64) -> String {
        conn.query_row("SELECT status FROM jobs WHERE id = ?1", [id], |r| r.get(0)).unwrap()
    }

    #[test]
    fn claims_the_oldest_job_first_and_each_job_once() {
        let conn = conn();
        let a = enqueue(&conn, FETCH_ARTICLE, "a", None, t0()).unwrap();
        let b = enqueue(&conn, EXTRACT_PDF, "b", Some(&pdf_payload("B")), t0()).unwrap();
        let c = enqueue(&conn, FETCH_ARTICLE, "c", None, t0()).unwrap();
        let now = t0() + Duration::seconds(1);
        let first = claim_next(&conn, now).unwrap().unwrap();
        assert_eq!((first.id, first.doc_id.as_deref(), first.attempts), (a, Some("a"), 1));
        assert_eq!(status(&conn, a), "running");
        let second = claim_next(&conn, now).unwrap().unwrap();
        assert_eq!((second.id, second.kind.as_str()), (b, EXTRACT_PDF));
        assert_eq!(second.payload.as_deref(), Some(r#"{"title":"B"}"#));
        assert_eq!(claim_next(&conn, now).unwrap().unwrap().id, c);
        // A running job is never taken again.
        assert_eq!(claim_next(&conn, now).unwrap(), None);
        complete(&conn, a, None, now).unwrap();
        assert_eq!(status(&conn, a), "done");
        assert_eq!(claim_next(&conn, now).unwrap(), None);
    }

    #[test]
    fn a_job_waits_for_run_after() {
        let conn = conn();
        let id = enqueue(&conn, FETCH_ARTICLE, "a", None, t0()).unwrap();
        conn.execute("UPDATE jobs SET run_after = ?1 WHERE id = ?2", params![ts(t0() + Duration::seconds(30)), id]).unwrap();
        assert_eq!(claim_next(&conn, t0()).unwrap(), None);
        assert_eq!(next_run_after(&conn).unwrap(), Some(t0() + Duration::seconds(30)));
        assert_eq!(claim_next(&conn, t0() + Duration::seconds(30)).unwrap().unwrap().id, id);
        assert_eq!(next_run_after(&conn).unwrap(), None);
    }

    #[test]
    fn retries_with_a_growing_delay_then_fails() {
        let conn = conn();
        let id = enqueue(&conn, FETCH_ARTICLE, "a", None, t0()).unwrap();
        let mut now = t0();
        let mut delays = vec![];
        for attempt in 1..=MAX_ATTEMPTS {
            let job = claim_next(&conn, now).unwrap().expect("the job runs again");
            assert_eq!(job.attempts, attempt);
            match fail(&conn, id, "no network", true, now).unwrap() {
                FailOutcome::Retry(at) => {
                    let at = DateTime::parse_from_rfc3339(&at).unwrap().with_timezone(&Utc);
                    delays.push((at - now).num_seconds());
                    // Not before its time.
                    assert_eq!(claim_next(&conn, at - Duration::milliseconds(1)).unwrap(), None);
                    now = at;
                }
                FailOutcome::Failed => assert_eq!(attempt, MAX_ATTEMPTS),
            }
        }
        assert_eq!(delays, vec![5, 20]);
        assert_eq!(status(&conn, id), "failed");
        let err: String = conn.query_row("SELECT error FROM jobs WHERE id = ?1", [id], |r| r.get(0)).unwrap();
        assert_eq!(err, "no network");
        assert_eq!(claim_next(&conn, now + Duration::days(1)).unwrap(), None);
    }

    #[test]
    fn a_failure_that_cannot_pass_is_final_at_once() {
        let conn = conn();
        let id = enqueue(&conn, FETCH_ARTICLE, "a", None, t0()).unwrap();
        claim_next(&conn, t0()).unwrap().unwrap();
        assert_eq!(fail(&conn, id, "not found", false, t0()).unwrap(), FailOutcome::Failed);
        assert_eq!(status(&conn, id), "failed");
    }

    #[test]
    fn running_jobs_go_back_to_the_queue_after_a_restart() {
        let conn = conn();
        let a = enqueue(&conn, FETCH_ARTICLE, "a", None, t0()).unwrap();
        let b = enqueue(&conn, FETCH_ARTICLE, "b", None, t0()).unwrap();
        claim_next(&conn, t0()).unwrap().unwrap();
        assert_eq!(reset_running(&conn).unwrap(), 1);
        assert_eq!(status(&conn, a), "queued");
        assert!(has_active_job(&conn, "a").unwrap());
        // The interrupted job keeps its place at the front.
        let job = claim_next(&conn, t0()).unwrap().unwrap();
        assert_eq!((job.id, job.attempts), (a, 2));
        assert_eq!(status(&conn, b), "queued");
    }

    #[test]
    fn jobs_go_away_with_their_document() {
        let conn = conn();
        enqueue(&conn, FETCH_ARTICLE, "a", None, t0()).unwrap();
        enqueue(&conn, FETCH_ARTICLE, "b", None, t0()).unwrap();
        conn.execute("DELETE FROM documents WHERE id = 'a'", []).unwrap();
        let n: i64 = conn.query_row("SELECT count(*) FROM jobs", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        assert!(!has_active_job(&conn, "a").unwrap());
        assert_eq!(claim_next(&conn, t0()).unwrap().unwrap().doc_id.as_deref(), Some("b"));
    }

    #[test]
    fn old_finished_jobs_are_pruned() {
        let conn = conn();
        let a = enqueue(&conn, FETCH_ARTICLE, "a", None, t0()).unwrap();
        enqueue(&conn, FETCH_ARTICLE, "b", None, t0()).unwrap();
        claim_next(&conn, t0()).unwrap();
        complete(&conn, a, None, t0()).unwrap();
        assert_eq!(prune(&conn, 30, t0() + Duration::days(31)).unwrap(), 1);
        let n: i64 = conn.query_row("SELECT count(*) FROM jobs", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn a_normal_job_runs_before_older_low_priority_jobs() {
        let conn = conn();
        let low1 = enqueue_with(&conn, FETCH_ARTICLE, Target::Doc("a"), None, PRIORITY_LOW, t0()).unwrap();
        let low2 = enqueue_with(&conn, FETCH_ARTICLE, Target::Doc("b"), None, PRIORITY_LOW, t0()).unwrap();
        let normal = enqueue(&conn, FETCH_ARTICLE, "c", None, t0() + Duration::seconds(5)).unwrap();
        let now = t0() + Duration::seconds(10);
        assert_eq!(claim_next(&conn, now).unwrap().unwrap().id, normal);
        assert_eq!(claim_next(&conn, now).unwrap().unwrap().id, low1);
        // A normal job that waits for a retry does not block the low ones.
        let id = enqueue(&conn, FETCH_ARTICLE, "c", None, now).unwrap();
        conn.execute("UPDATE jobs SET run_after = ?1 WHERE id = ?2", params![ts(now + Duration::seconds(60)), id]).unwrap();
        assert_eq!(claim_next(&conn, now).unwrap().unwrap().id, low2);
        assert_eq!(claim_next(&conn, now + Duration::seconds(60)).unwrap().unwrap().id, id);
    }

    #[test]
    fn feed_jobs_belong_to_a_feed_and_go_away_with_it() {
        let conn = conn();
        conn.execute("INSERT INTO feeds (id, url, title, created_at) VALUES ('f', 'https://f.example.com/rss', 'F', '2026-01-01')", []).unwrap();
        let link = enqueue_with(&conn, FETCH_ARTICLE, Target::Doc("a"), None, PRIORITY_LOW, t0()).unwrap();
        let id = enqueue_with(&conn, REFRESH_FEED, Target::Feed("f"), None, PRIORITY_FEED, t0()).unwrap();
        // An imported feed goes before the older links of an import.
        let job = claim_next(&conn, t0()).unwrap().unwrap();
        assert_eq!((job.id, job.doc_id, job.feed_id.as_deref()), (id, None, Some("f")));
        conn.execute("DELETE FROM feeds WHERE id = 'f'", []).unwrap();
        let n: i64 = conn.query_row("SELECT count(*) FROM jobs WHERE feed_id IS NOT NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        assert_eq!(claim_next(&conn, t0()).unwrap().unwrap().id, link);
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

    #[test]
    fn text_is_capped_at_a_character_boundary() {
        assert_eq!(cap_text("abc".into(), 10), "abc");
        assert_eq!(cap_text("abcdef".into(), 3), "abc");
        assert_eq!(cap_text("aé".into(), 2), "a");
    }
}
