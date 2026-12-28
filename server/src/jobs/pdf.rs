//! The jobs `extract_pdf` and `reflow_pdf`: the search text and the text view of a PDF, which a child process reads (`extract_pdf_cli`), and
//! the search for old PDFs that have no text view yet.

use super::queue::{complete, enqueue, enqueue_many};
use super::worker::Config;
use super::{change_with_result, live_doc, lock_title, Job, Outcome, EXTRACT_PDF, PRIORITY_NORMAL, PRIORITY_OLD, REFLOW_PDF};
use crate::auth::UserId;
use crate::{blobs, db, parser, pdf, reflow, AppState};
use chrono::{DateTime, Utc};
use sqlx::{AssertSqlSafe, PgConnection};
use std::time::Duration as StdDuration;

/// The most text that is stored for one PDF, for the search, and the most HTML for its text view.
pub const MAX_PDF_TEXT: usize = 5 * 1024 * 1024;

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

pub(super) async fn extract_pdf(state: &AppState, config: &Config, job: &Job) -> Outcome {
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
pub(super) async fn reflow_pdf(state: &AppState, config: &Config, job: &Job) -> Outcome {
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
pub(super) enum Stored {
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
pub(super) async fn store_reflow(
    conn: &mut PgConnection,
    user: &UserId,
    id: &str,
    html: Option<&str>,
    state: &str,
) -> sqlx::Result<Stored> {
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
pub(super) async fn not_tried(conn: &mut PgConnection, user: &UserId, id: &str) -> sqlx::Result<()> {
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

#[cfg(test)]
#[path = "pdf_tests.rs"]
mod tests;
