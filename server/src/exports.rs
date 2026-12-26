//! Exports: what a user takes out of Margin, as files that other apps read. Documents as CSV, feeds as OPML, highlights as
//! Markdown files in a ZIP, and the uploaded files as a ZIP.
//!
//! A download is a plain link, so that the browser writes it to the disk as it arrives. A link cannot carry the session.
//! So the client asks for a ticket first (`create`), and the link has the ticket in it (`download`). A ticket works once,
//! and only for a minute. Never log it, and never log the address of a request to `/api/exports/download`.
//!
//! No export holds a library or a file in memory. It holds the ids of what it exports, and for a ZIP the names of the
//! files in it. The rest comes in batches, and goes out before the next one is read. Between two batches it holds no
//! connection to the database, because a slow client can take hours.

use crate::auth::{self, User, UserId};
use crate::error::{ApiResult, AppError};
use crate::template::{self, Template};
use crate::{api::HL_ORDER, blobs, db, AppState};
use anyhow::anyhow;
use axum::body::Body;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Datelike, Duration, Timelike, Utc};
use futures_util::stream;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::AssertSqlSafe;
use std::collections::HashSet;
use std::future::Future;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::task::{ready, Poll};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use unicode_normalization::UnicodeNormalization;
use zip::write::{SimpleFileOptions, StreamWriter};
use zip::{CompressionMethod, ZipWriter};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum What {
    Documents,
    Feeds,
    Highlights,
    Files,
}

impl What {
    pub const ALL: [What; 4] = [What::Documents, What::Feeds, What::Highlights, What::Files];

    /// The name in the API and in the database.
    pub fn id(self) -> &'static str {
        match self {
            What::Documents => "documents",
            What::Feeds => "feeds",
            What::Highlights => "highlights",
            What::Files => "files",
        }
    }

    fn from_id(id: &str) -> Option<What> {
        What::ALL.into_iter().find(|w| w.id() == id)
    }

    fn file_name(self) -> &'static str {
        match self {
            What::Documents => "margin-documents.csv",
            What::Feeds => "margin-feeds.opml",
            What::Highlights => "margin-highlights.zip",
            What::Files => "margin-files.zip",
        }
    }

    fn media_type(self) -> &'static str {
        match self {
            What::Documents => "text/csv; charset=utf-8",
            What::Feeds => "text/x-opml; charset=utf-8",
            What::Highlights | What::Files => "application/zip",
        }
    }

    /// The query for the ids of what is in the export, in its order.
    fn ids(self) -> String {
        match self {
            What::Documents => format!("SELECT d.id FROM documents d WHERE d.user_id = $1 AND {IN_LIBRARY} ORDER BY d.saved_at DESC, d.id DESC"),
            What::Feeds => "SELECT f.id FROM feeds f WHERE f.user_id = $1
                ORDER BY f.folder IS NOT NULL, lower(f.folder) COLLATE \"C\", f.folder COLLATE \"C\", lower(f.title) COLLATE \"C\", f.created_at, f.id"
                .into(),
            // The oldest first: a new document with the same title as an older one does not take its file name.
            What::Highlights => format!("SELECT d.id FROM documents d WHERE d.user_id = $1 AND {WITH_NOTES} ORDER BY d.saved_at, d.id"),
            What::Files => format!("SELECT d.id FROM documents d WHERE d.user_id = $1 AND {WITH_FILE} ORDER BY d.saved_at, d.id"),
        }
    }
}

// What is in each export. The numbers in Settings use the same conditions.
const IN_LIBRARY: &str = "d.deleted_at IS NULL AND d.location != 'feed'";
const WITH_NOTES: &str = "d.deleted_at IS NULL AND (coalesce(d.note, '') != '' OR EXISTS (SELECT 1 FROM highlights h WHERE h.doc_id = d.id))";
const WITH_FILE: &str = "d.deleted_at IS NULL AND (d.file_hash IS NOT NULL OR d.file_path IS NOT NULL)";

// ---------------------------------------------------------------- routes

/// What each export has in it, for Settings.
#[derive(Serialize, sqlx::FromRow)]
pub struct Counts {
    documents: i64,
    feeds: i64,
    highlights: i64,
    /// The documents that get a Markdown file: they have a highlight or a note.
    highlight_documents: i64,
    files: i64,
    /// In bytes. The ZIP has a file twice if two documents have it.
    files_size: i64,
}

pub async fn counts(State(state): State<AppState>, user: User) -> ApiResult<Json<Counts>> {
    let sql = format!(
        "SELECT (SELECT count(*) FROM documents d WHERE d.user_id = $1 AND {IN_LIBRARY}) AS documents,
            (SELECT count(*) FROM feeds WHERE user_id = $1) AS feeds,
            (SELECT count(*) FROM highlights h JOIN documents d ON d.id = h.doc_id WHERE d.user_id = $1 AND d.deleted_at IS NULL) AS highlights,
            (SELECT count(*) FROM documents d WHERE d.user_id = $1 AND {WITH_NOTES}) AS highlight_documents,
            f.files, f.files_size
         FROM (SELECT count(*) AS files, coalesce(sum(d.file_size), 0)::bigint AS files_size FROM documents d WHERE d.user_id = $1 AND {WITH_FILE}) f"
    );
    Ok(Json(sqlx::query_as(AssertSqlSafe(sql)).bind(&user.id).fetch_one(&state.db).await?))
}

/// The time in which a download must start.
const TICKET_SECONDS: i64 = 60;
/// How many tickets a user can have that are not used and not over.
const MAX_TICKETS: i64 = 10;

#[derive(Deserialize)]
pub struct CreateBody {
    what: String,
}

/// Makes a ticket for one download. The answer is the only place that ever has it.
pub async fn create(State(state): State<AppState>, user: User, Json(body): Json<CreateBody>) -> ApiResult<Response> {
    let what = What::from_id(&body.what).ok_or_else(|| AppError::bad_request("unknown export"))?;
    let now = db::now();
    let mut tx = state.db.begin().await?;
    // One request at a time for each user, so that the count is right. An admin can turn the user off at the same moment.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 AND disabled_at IS NULL FOR NO KEY UPDATE").bind(&user.id).fetch_one(&mut *tx).await?;
    // The session can end while this waits. `end_sessions` in accounts.rs waits for this lock, and then deletes the ticket.
    let session = sqlx::query("SELECT 1 FROM sessions WHERE id = $1 AND user_id = $2 FOR KEY SHARE").bind(&user.session).bind(&user.id).fetch_optional(&mut *tx).await?;
    session.ok_or_else(auth::signed_out)?;
    sqlx::query("DELETE FROM export_tickets WHERE user_id = $1 AND expires_at <= $2").bind(&user.id).bind(now).execute(&mut *tx).await?;
    let open: i64 = sqlx::query_scalar("SELECT count(*) FROM export_tickets WHERE user_id = $1 AND used_at IS NULL").bind(&user.id).fetch_one(&mut *tx).await?;
    if open >= MAX_TICKETS {
        return Err(AppError(StatusCode::TOO_MANY_REQUESTS, "You asked for many downloads at once. Wait a minute and try again.".into()));
    }
    let ticket = auth::new_token();
    sqlx::query("INSERT INTO export_tickets (token_hash, user_id, what, expires_at) VALUES ($1, $2, $3, $4)")
        .bind(auth::hash_token(&ticket))
        .bind(&user.id)
        .bind(what.id())
        .bind(now + Duration::seconds(TICKET_SECONDS))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let answer = Json(json!({ "url": format!("/api/exports/download?ticket={ticket}") }));
    Ok(([(header::CACHE_CONTROL, "no-store")], answer).into_response())
}

#[derive(Deserialize)]
pub struct Ticket {
    ticket: String,
}

/// Gives the file of a ticket. Every ticket that does not work gets the same answer, whatever the reason.
pub async fn download(State(state): State<AppState>, method: Method, ticket: Result<Query<Ticket>, QueryRejection>) -> ApiResult<Response> {
    let no_ticket = || AppError(StatusCode::NOT_FOUND, "This download link does not work any more. Start the download again in Settings.".into());
    // A program that only looks at the link (HEAD, which the framework sends here too) must not use up the ticket.
    let ticket = ticket.ok().filter(|_| method == Method::GET).ok_or_else(no_ticket)?;
    // One statement: of two requests at the same time, the second one waits for the first and then finds `used_at` set.
    let claimed: Option<(UserId, String)> = sqlx::query_as(
        "UPDATE export_tickets t SET used_at = $2 FROM users u
         WHERE t.token_hash = $1 AND t.used_at IS NULL AND t.expires_at > $2 AND u.id = t.user_id AND u.disabled_at IS NULL AND u.email IS NOT NULL
         RETURNING t.user_id, t.what",
    )
    .bind(auth::hash_token(&ticket.0.ticket))
    .bind(db::now())
    .fetch_optional(&state.db)
    .await?;
    let (user, what) = claimed.and_then(|(user, what)| Some((user, What::from_id(&what)?))).ok_or_else(no_ticket)?;

    // Before the answer starts, so that a database that does not answer still gives an error.
    let ids: Vec<String> = sqlx::query_scalar(AssertSqlSafe(what.ids())).bind(&user).fetch_all(&state.db).await?;
    let export = Export { state, user, ids };
    let body = match what {
        What::Documents => stream_of(|out| export.documents(out)),
        What::Feeds => stream_of(|out| export.feeds(out)),
        What::Highlights => stream_of(|out| export.highlights(out)),
        What::Files => stream_of(|out| export.files(out)),
    };
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, what.media_type())
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{}\"", what.file_name()))
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "no-store")
        .body(body)
        .unwrap())
}

// ---------------------------------------------------------------- the stream

/// Where an export writes to. `send` waits until the client has taken what came before.
struct Output(mpsc::Sender<Vec<u8>>);

impl Output {
    async fn send(&self, bytes: Vec<u8>) -> anyhow::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.0.send(bytes).await.map_err(|_| anyhow!("the client is gone"))
    }
}

/// The body of an answer that `work` writes. The work is a task of its own: a query must come to its end and give its
/// connection back, also when the client does not take any bytes for a while. When the client goes away, the body is
/// dropped, and the task with it.
fn stream_of<F>(work: impl FnOnce(Output) -> F) -> Body
where
    F: Future<Output = anyhow::Result<()>> + Send + 'static,
{
    let (sender, mut pieces) = mpsc::channel(1);
    let mut task = JoinSet::new();
    task.spawn(work(Output(sender)));
    Body::from_stream(stream::poll_fn(move |cx| {
        if let Some(bytes) = ready!(pieces.poll_recv(cx)) {
            return Poll::Ready(Some(Ok(bytes)));
        }
        // No more pieces. An export that failed must not look complete: an error here breaks the connection, and the
        // browser says that the download failed.
        let failed = match ready!(task.poll_join_next(cx)) {
            None | Some(Ok(Ok(()))) => return Poll::Ready(None),
            Some(Ok(Err(e))) => format!("{e:#}"),
            Some(Err(e)) => e.to_string(),
        };
        tracing::error!("an export stopped: {failed}");
        Poll::Ready(Some(Err(io::Error::other("the export stopped"))))
    }))
}

/// A ZIP that goes out while it is written. The size and the checksum of each entry come after its content, so nothing
/// has to be written twice, and there is no temporary file.
struct ZipOutput {
    zip: ZipWriter<StreamWriter<Buffer>>,
    buffer: Buffer,
    out: Output,
}

/// What the ZIP writer has written and `ZipOutput` has not sent yet.
#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl ZipOutput {
    fn new(out: Output) -> ZipOutput {
        let buffer = Buffer::default();
        ZipOutput { zip: ZipWriter::new_stream(buffer.clone()), buffer, out }
    }

    fn start(&mut self, name: &str, method: CompressionMethod, time: DateTime<Utc>) -> anyhow::Result<()> {
        // A ZIP cannot have times before 1980.
        let t = u16::try_from(time.year())
            .ok()
            .and_then(|year| zip::DateTime::from_date_and_time(year, time.month() as u8, time.day() as u8, time.hour() as u8, time.minute() as u8, time.second() as u8).ok());
        let options = SimpleFileOptions::default().compression_method(method).last_modified_time(t.unwrap_or_default());
        Ok(self.zip.start_file(name, options)?)
    }

    async fn write(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        self.zip.write_all(bytes)?;
        // Many small files go out together.
        if self.buffer.0.lock().unwrap().len() < PIECE {
            return Ok(());
        }
        self.send().await
    }

    async fn send(&mut self) -> anyhow::Result<()> {
        let bytes = std::mem::take(&mut *self.buffer.0.lock().unwrap());
        self.out.send(bytes).await
    }

    async fn finish(self) -> anyhow::Result<()> {
        let ZipOutput { zip, buffer, out } = self;
        zip.finish()?;
        let rest = std::mem::take(&mut *buffer.0.lock().unwrap());
        out.send(rest).await
    }
}

/// How much is read from a file at once, and about how much goes out at once.
const PIECE: usize = 128 * 1024;

// ---------------------------------------------------------------- the exports

/// One export of one user. Each query has the user in it, also when it asks for ids.
struct Export {
    state: AppState,
    user: UserId,
    ids: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct DocumentRow {
    id: String,
    url: Option<String>,
    title: String,
    author: Option<String>,
    site_name: Option<String>,
    category: String,
    location: String,
    tags: Vec<String>,
    seen: bool,
    reading_progress: f64,
    furthest_progress: f64,
    word_count: i64,
    saved_at: DateTime<Utc>,
    published_at: Option<String>,
    note: Option<String>,
}

/// The columns of the CSV. The import knows the file by them (`is_margin` in import.rs), and reads those that it can use.
pub const COLUMNS: [&str; 15] = [
    "url", "title", "author", "site_name", "category", "location", "tags", "seen", "reading_progress", "furthest_progress", "word_count", "saved_at", "published_at", "note",
    "id",
];

#[derive(sqlx::FromRow)]
struct FeedRow {
    url: String,
    title: String,
    site_url: Option<String>,
    folder: Option<String>,
}

#[derive(Default, sqlx::FromRow)]
struct NotebookRow {
    id: String,
    url: Option<String>,
    title: String,
    author: Option<String>,
    site_name: Option<String>,
    note: Option<String>,
    tags: Vec<String>,
    published_at: Option<String>,
    saved_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Default, sqlx::FromRow)]
struct HighlightRow {
    doc_id: String,
    text: String,
    note: Option<String>,
    /// Of a highlight in the text of a PDF too.
    page: Option<i64>,
    tags: Vec<String>,
    color: String,
    /// The address of a highlighted image.
    image: Option<String>,
    created_at: DateTime<Utc>,
}

const TAGS: &str = "ARRAY(SELECT name FROM doc_tags t WHERE t.doc_id = d.id ORDER BY name COLLATE \"C\") AS tags";

impl Export {
    async fn documents(self, out: Output) -> anyhow::Result<()> {
        // With this mark, spreadsheets read the file as UTF-8. The import takes it away.
        let mut piece = b"\xEF\xBB\xBF".to_vec();
        csv::Writer::from_writer(&mut piece).write_record(COLUMNS)?;
        let sql = format!(
            "SELECT d.id, d.url, d.title, d.author, d.site_name, d.category, d.location, {TAGS}, d.seen, d.reading_progress, d.furthest_progress, d.word_count, d.saved_at, d.published_at, d.note
             FROM documents d WHERE d.id = ANY($1) AND d.user_id = $2 AND {IN_LIBRARY} ORDER BY array_position($1, d.id)"
        );
        for ids in self.ids.chunks(500) {
            let rows: Vec<DocumentRow> = sqlx::query_as(AssertSqlSafe(sql.clone())).bind(ids).bind(&self.user).fetch_all(&self.state.db).await?;
            let mut csv = csv::Writer::from_writer(&mut piece);
            for d in rows {
                csv.write_record([
                    text_cell(d.url.as_deref().unwrap_or("")),
                    text_cell(&d.title),
                    text_cell(d.author.as_deref().unwrap_or("")),
                    text_cell(d.site_name.as_deref().unwrap_or("")),
                    d.category,
                    d.location,
                    text_cell(&tags_cell(&d.tags)),
                    d.seen.to_string(),
                    d.reading_progress.to_string(),
                    d.furthest_progress.to_string(),
                    d.word_count.to_string(),
                    db::ts(d.saved_at),
                    text_cell(d.published_at.as_deref().unwrap_or("")),
                    text_cell(d.note.as_deref().unwrap_or("")),
                    d.id,
                ])?;
            }
            csv.flush()?;
            drop(csv);
            out.send(std::mem::take(&mut piece)).await?;
        }
        out.send(piece).await
    }

    async fn feeds(self, out: Output) -> anyhow::Result<()> {
        let mut piece = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n  <head>\n    <title>Margin feeds</title>\n  </head>\n  <body>\n");
        // The folder whose outline is open.
        let mut open: Option<String> = None;
        for ids in self.ids.chunks(500) {
            let rows: Vec<FeedRow> = sqlx::query_as("SELECT url, title, site_url, folder FROM feeds WHERE id = ANY($1) AND user_id = $2 ORDER BY array_position($1, id)")
                .bind(ids)
                .bind(&self.user)
                .fetch_all(&self.state.db)
                .await?;
            for f in rows {
                if f.folder != open {
                    if open.is_some() {
                        piece.push_str("    </outline>\n");
                    }
                    if let Some(name) = &f.folder {
                        piece.push_str(&format!("    <outline text=\"{0}\" title=\"{0}\">\n", xml(name)));
                    }
                    open = f.folder;
                }
                let indent = if open.is_some() { "      " } else { "    " };
                let site = f.site_url.map(|s| format!(" htmlUrl=\"{}\"", xml(&s))).unwrap_or_default();
                piece.push_str(&format!("{indent}<outline type=\"rss\" text=\"{0}\" title=\"{0}\" xmlUrl=\"{1}\"{site}/>\n", xml(&f.title), xml(&f.url)));
            }
            out.send(std::mem::take(&mut piece).into_bytes()).await?;
        }
        if open.is_some() {
            piece.push_str("    </outline>\n");
        }
        piece.push_str("  </body>\n</opml>\n");
        out.send(piece.into_bytes()).await
    }

    async fn highlights(self, out: Output) -> anyhow::Result<()> {
        let mut zip = ZipOutput::new(out);
        let mut names = Names::new("md");
        let settings: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT value FROM user_settings WHERE user_id = $1 AND key = 'client'").bind(&self.user).fetch_optional(&self.state.db).await?;
        // Settings shows what is wrong with a template. An export never fails because of it.
        let template = settings.as_ref().and_then(|s| s["notebookTemplate"].as_str()).and_then(own_format);
        let sql = format!(
            "SELECT d.id, d.url, d.title, d.author, d.site_name, d.note, {TAGS}, d.published_at, d.saved_at, d.updated_at
             FROM documents d WHERE d.id = ANY($1) AND d.user_id = $2 AND {WITH_NOTES} ORDER BY array_position($1, d.id)"
        );
        for ids in self.ids.chunks(50) {
            let docs: Vec<NotebookRow> = sqlx::query_as(AssertSqlSafe(sql.clone())).bind(ids).bind(&self.user).fetch_all(&self.state.db).await?;
            // In the order of the Notebook. The ids are there twice: with one, PostgreSQL reads all documents of the user
            // for each batch.
            let sql = format!(
                "SELECT h.doc_id, h.text, h.note, coalesce(h.page, h.text_page) AS page, h.tags, h.color, h.image, h.created_at FROM highlights h JOIN documents d ON d.id = h.doc_id
                 WHERE h.doc_id = ANY($1) AND d.id = ANY($1) AND d.user_id = $2 AND d.deleted_at IS NULL
                 ORDER BY array_position($1, h.doc_id), {HL_ORDER}"
            );
            let mut highlights: Vec<HighlightRow> = sqlx::query_as(AssertSqlSafe(sql)).bind(ids).bind(&self.user).fetch_all(&self.state.db).await?;
            for d in docs {
                let own: Vec<HighlightRow> = highlights.extract_if(.., |h| h.doc_id == d.id).collect();
                zip.start(&names.next(&d.title, &d.id), CompressionMethod::Deflated, d.updated_at)?;
                let own_format = template.as_ref().and_then(|(properties, t)| Some((*properties, from_template(t, &d, &own, template::MAX_OUTPUT)?)));
                let text = match own_format {
                    // The template has its own properties at the top.
                    Some((true, text)) => text,
                    Some((false, text)) => front_matter(&d) + "\n" + &text,
                    None => front_matter(&d) + "\n" + &notebook_markdown(&d.title, d.url.as_deref(), d.note.as_deref(), &own),
                };
                zip.write(text.as_bytes()).await?;
            }
        }
        zip.finish().await
    }

    async fn files(self, out: Output) -> anyhow::Result<()> {
        let mut zip = ZipOutput::new(out);
        let mut names = Names::new("pdf");
        let mut missing = String::new();
        let sql = format!("SELECT d.id, d.title, d.saved_at FROM documents d WHERE d.id = ANY($1) AND d.user_id = $2 AND {WITH_FILE} ORDER BY array_position($1, d.id)");
        let mut piece = vec![0; PIECE];
        for ids in self.ids.chunks(500) {
            let docs: Vec<(String, String, DateTime<Utc>)> = sqlx::query_as(AssertSqlSafe(sql.clone())).bind(ids).bind(&self.user).fetch_all(&self.state.db).await?;
            for (id, title, saved_at) in docs {
                let name = names.next(&title, &id);
                let Some(mut file) = self.open(&id).await? else {
                    missing.push_str(&format!("{name}\n"));
                    continue;
                };
                // A PDF is compressed already.
                zip.start(&name, CompressionMethod::Stored, saved_at)?;
                loop {
                    match file.read(&mut piece).await? {
                        0 => break,
                        n => zip.write(&piece[..n]).await?,
                    }
                }
            }
        }
        if !missing.is_empty() {
            zip.start("missing.txt", CompressionMethod::Deflated, db::now())?;
            zip.write(format!("These files could not be read:\n\n{missing}").as_bytes()).await?;
        }
        zip.finish().await
    }

    /// The file of a document, or nothing if it cannot be opened, or if the document is gone for good. One bad file must
    /// not stop the others.
    async fn open(&self, id: &str) -> anyhow::Result<Option<tokio::fs::File>> {
        // Twice, because an old file can move to the store in between.
        let mut failed = None;
        for _ in 0..2 {
            let Some(path) = blobs::document_file(&self.state, &self.user, id).await? else { return Ok(None) };
            match open_file(&path).await {
                Ok(file) => return Ok(Some(file)),
                Err(e) => failed = Some(e),
            }
        }
        if let Some(e) = failed {
            tracing::warn!("the file of document {id} is not in the export: {e}");
        }
        Ok(None)
    }
}

/// Opens a file. Some systems also open a folder, and only fail when it is read.
async fn open_file(path: &std::path::Path) -> io::Result<tokio::fs::File> {
    let file = tokio::fs::File::open(path).await?;
    if file.metadata().await?.is_file() { Ok(file) } else { Err(io::Error::other("not a file")) }
}

// ---------------------------------------------------------------- CSV

/// Where a spreadsheet can start a new cell in the middle of a text. In many countries it splits a CSV file at `;`, and
/// then our quotes are not at the start of a cell, so they do not keep a line break in it either.
const CELL_ENDS: [char; 4] = [';', '\t', '\n', '\r'];

/// True for a text that a spreadsheet would read as a formula, or that has had a `'` put before it for that reason.
fn like_a_formula(text: &str) -> bool {
    text.trim_start_matches(|c: char| matches!(c, '\'' | '"') || c.is_whitespace()).starts_with(['=', '+', '-', '@'])
}

/// A cell with text that anyone can have written, such as the title of a page. A spreadsheet must not run any part of it
/// as a formula, so each part that looks like one gets a `'` before it. `read_text_cell` takes exactly that away.
pub fn text_cell(text: &str) -> String {
    text.split_inclusive(CELL_ENDS).flat_map(|part| [if like_a_formula(part) { "'" } else { "" }, part]).collect()
}

/// The text of a cell that `text_cell` made.
pub fn read_text_cell(cell: &str) -> String {
    cell.split_inclusive(CELL_ENDS).map(|part| part.strip_prefix('\'').filter(|text| like_a_formula(text)).unwrap_or(part)).collect()
}

/// The tags in one cell, such as `rust, long read`. If a tag has a character that would break this, it is a JSON list.
fn tags_cell(tags: &[String]) -> String {
    if tags.iter().any(|t| t.contains([',', ';', '|', '"', '\'', '[', ']'])) { json!(tags).to_string() } else { tags.join(", ") }
}

/// The tags of a cell that `tags_cell` made.
pub fn read_tags_cell(cell: &str) -> Vec<String> {
    serde_json::from_str(cell).unwrap_or_else(|_| cell.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect())
}

// ---------------------------------------------------------------- OPML

/// Text for an attribute of XML, which cannot have most control characters in any form.
fn xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' | '\r' | '\t' => out.push(' '),
            '\0'..='\x1f' | '\u{fffe}' | '\u{ffff}' => {}
            _ => out.push(c),
        }
    }
    out
}

// ---------------------------------------------------------------- Markdown

/// The Notebook of a document as Markdown. The web app has the same rule for one document: `notebookMarkdown` in
/// `app/src/lib/highlight.ts`. Change both together.
fn notebook_markdown(title: &str, url: Option<&str>, note: Option<&str>, highlights: &[HighlightRow]) -> String {
    let some = |text: Option<&str>| text.filter(|t| !t.is_empty()).map(str::to_string);
    let mut out = format!("# {title}\n\n");
    if let Some(url) = some(url) {
        out += &format!("Source: {url}\n\n");
    }
    if let Some(note) = some(note) {
        out += &format!("{note}\n\n");
    }
    for h in highlights {
        out += &format!("{}\n\n", markdown_quote(h));
        if let Some(note) = some(h.note.as_deref()) {
            out += &format!("{note}\n\n");
        }
        let tags = markdown_tags(&h.tags);
        if !tags.is_empty() {
            out += &format!("{tags}\n\n");
        }
    }
    out
}

/// The page of a highlight, such as `p. 3`. Empty if it has none.
fn page_label(h: &HighlightRow) -> String {
    h.page.filter(|p| *p != 0).map(|p| format!("p. {p}")).unwrap_or_default()
}

/// The words of a highlight, or its image, as a quote with the page.
fn markdown_quote(h: &HighlightRow) -> String {
    let mut text = h.image.as_deref().map_or_else(|| h.text.clone(), |address| markdown_image(&h.text, address));
    let page = page_label(h);
    if !page.is_empty() {
        text += &format!(" ({page})");
    }
    // The mark goes before every line, or the quote ends at the first line break.
    let lines = text.replace("\r\n", "\n").replace('\r', "\n");
    lines.split('\n').map(|line| if line.is_empty() { ">".to_string() } else { format!("> {line}") }).collect::<Vec<_>>().join("\n")
}

/// Tags in one line, such as `#rust #long-read`.
fn markdown_tags(tags: &[String]) -> String {
    let mut seen = HashSet::new();
    tags.iter().filter_map(|t| markdown_tag(t)).filter(|t| seen.insert(t.clone())).collect::<Vec<_>>().join(" ")
}

/// The template of a user, and if it has its own properties at the top. Nothing if there is none, or one with a mistake.
fn own_format(source: &str) -> Option<(bool, Template)> {
    let source = template::unix_lines(source);
    if template::is_blank(&source) {
        return None;
    }
    let properties = source.lines().next().is_some_and(|line| line.trim_end() == "---");
    Some((properties, Template::parse(&source).ok()?))
}

/// The Notebook in the format of the user, or nothing if it is longer than `limit`. `notebookFromTemplate` in
/// `app/src/lib/template.ts` gives the same values.
fn from_template(template: &Template, d: &NotebookRow, highlights: &[HighlightRow], limit: usize) -> Option<String> {
    let text = |value: &Option<String>| value.clone().unwrap_or_default();
    let day = |time: DateTime<Utc>| time.format("%Y-%m-%d").to_string();
    // A page or a feed can give anything as its date. Only the day of a date that looks like one.
    let published = text(&d.published_at);
    let is_day = |s: &str| s.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
    let published = published.get(..10).filter(|s| is_day(s)).unwrap_or(&published).to_string();
    let document = [
        d.title.clone(),
        text(&d.author),
        text(&d.url),
        text(&d.site_name),
        day(d.saved_at),
        published,
        markdown_tags(&d.tags),
        text(&d.note),
        highlights.len().to_string(),
    ];
    let marks: Vec<template::HighlightValues> =
        highlights.iter().map(|h| [h.text.clone(), markdown_quote(h), text(&h.note), markdown_tags(&h.tags), h.color.clone(), page_label(h), day(h.created_at)]).collect();
    template.render(&document, &marks, limit)
}

/// An image in Markdown, with the address of the original site. Its description is on one line, and nothing in it or in the address ends the
/// image too early. U+FEFF is white space here, because it is in JavaScript. `markdownImage` in `app/src/lib/highlight.ts` has the same rule, and `markdown_images.json` the cases for the tests of
/// both.
pub(crate) fn markdown_image(text: &str, address: &str) -> String {
    let mut caption = String::new();
    for c in text.split(|c: char| c.is_whitespace() || c == '\u{feff}').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ").chars() {
        if matches!(c, '\\' | '[' | ']') {
            caption.push('\\');
        }
        caption.push(c);
    }
    let mut out = format!("![{caption}](");
    for c in address.chars() {
        match c {
            ' ' => out += "%20",
            '(' => out += "%28",
            ')' => out += "%29",
            '<' => out += "%3C",
            '>' => out += "%3E",
            '\\' => out += "%5C",
            _ => out.push(c),
        }
    }
    out + ")"
}

/// A tag as one word with a `#`, which Obsidian reads: spaces and signs that end a tag there become a `-`, one for several
/// of them. None if only signs are left: `#` alone would be a heading. `markdownTag` in `app/src/lib/highlight.ts` has the
/// same rule, and `markdown_tags.json` the cases for the tests of both.
pub(crate) fn markdown_tag(tag: &str) -> Option<String> {
    let ends = |c: char| {
        c.is_whitespace()
            || (c.is_ascii_punctuation() && !matches!(c, '-' | '_' | '/'))
            || matches!(c, '\u{feff}' | '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{205e}')
    };
    let word = tag.split(ends).filter(|part| !part.is_empty()).collect::<Vec<_>>().join("-");
    word.contains(|c| !matches!(c, '-' | '_' | '/')).then(|| format!("#{word}"))
}

/// The properties at the top of a Markdown file, in YAML. Obsidian shows them.
fn front_matter(d: &NotebookRow) -> String {
    let mut out = format!("---\ntitle: {}\n", yaml(&d.title));
    for (name, value) in [("url", &d.url), ("author", &d.author)] {
        if let Some(value) = value.as_deref().filter(|v| !v.is_empty()) {
            out += &format!("{name}: {}\n", yaml(value));
        }
    }
    out += &format!("saved: {}\n", d.saved_at.format("%Y-%m-%d"));
    if !d.tags.is_empty() {
        out += &format!("tags: [{}]\n", d.tags.iter().map(|t| yaml(t)).collect::<Vec<_>>().join(", "));
    }
    out + "---\n"
}

/// Text in double quotes for YAML. That is JSON, with the characters escaped too that YAML does not allow or reads as the
/// end of a line.
fn yaml(text: &str) -> String {
    let mut out = String::new();
    for c in json!(text).to_string().chars() {
        match c {
            '\u{7f}'..='\u{9f}' | '\u{2028}' | '\u{2029}' | '\u{feff}' | '\u{fffe}' | '\u{ffff}' => out += &format!("\\u{:04x}", c as u32),
            _ => out.push(c),
        }
    }
    out
}

// ---------------------------------------------------------------- file names

/// The longest name of a file, without its ending. File systems count bytes (255 on most), and a character can have 4.
const MAX_NAME: usize = 100;
const MAX_NAME_BYTES: usize = 200;

/// A title as the name of a file, without the ending. It works on Windows, macOS and Linux.
fn file_name(title: &str) -> String {
    let clean = |c: char| match c {
        '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
        // Marks for the direction of the text can make a name look like another one.
        '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}' => ' ',
        c if c.is_control() => ' ',
        c => c,
    };
    let text: String = title.nfc().map(clean).collect();
    let mut name = String::new();
    for c in text.split_whitespace().collect::<Vec<_>>().join(" ").trim_start_matches(['.', ' ']).chars().take(MAX_NAME) {
        if name.len() + c.len_utf8() > MAX_NAME_BYTES {
            break;
        }
        name.push(c);
    }
    // The end can be the first half of a joined emoji.
    let name = name.trim_end_matches(['.', ' ', '\u{200d}']);
    if name.is_empty() {
        return "Untitled".into();
    }
    // Windows has devices with these names, also with something after a dot.
    let stem = name.split('.').next().unwrap_or("").trim_end().to_lowercase();
    let port = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| matches!(c, '0'..='9' | '¹' | '²' | '³')));
    if matches!(stem.as_str(), "con" | "prn" | "aux" | "nul" | "conin$" | "conout$") || port("com") || port("lpt") {
        return format!("_{name}");
    }
    name.to_string()
}

/// Equal for two names that are one file on macOS or Windows, where capitals do not count. First to capitals, because some
/// small letters have the same capital, such as `σ` and `ς`.
fn same_file(name: &str) -> String {
    name.to_uppercase().to_lowercase()
}

/// Gives each file of a ZIP a name of its own.
struct Names {
    ending: &'static str,
    /// See `same_file`.
    taken: HashSet<String>,
}

impl Names {
    fn new(ending: &'static str) -> Names {
        Names { ending, taken: HashSet::new() }
    }

    /// The name for a document. The second one with a title gets a part of its id, which stays the same in the next export.
    fn next(&mut self, title: &str, id: &str) -> String {
        let name = file_name(title);
        let short: String = id.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
        let candidates = [name.clone(), format!("{name} ({short})")].into_iter().chain((2..).map(|n| format!("{name} ({short} {n})")));
        for candidate in candidates {
            if self.taken.insert(same_file(&candidate)) {
                return format!("{candidate}.{}", self.ending);
            }
        }
        unreachable!("the numbers do not end")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn text(v: &Value) -> Option<String> {
        v.as_str().map(str::to_string)
    }

    fn time(v: &Value) -> DateTime<Utc> {
        v.as_str().unwrap_or("2026-01-05T23:30:00.000Z").parse().unwrap()
    }

    fn list(v: &Value) -> Vec<String> {
        v.as_array().into_iter().flatten().filter_map(text).collect()
    }

    fn document(v: &Value) -> NotebookRow {
        NotebookRow {
            title: text(&v["title"]).unwrap_or_else(|| "T".into()),
            url: text(&v["url"]),
            author: text(&v["author"]),
            site_name: text(&v["site_name"]),
            note: text(&v["note"]),
            tags: list(&v["tags"]),
            published_at: text(&v["published_at"]),
            saved_at: time(&v["saved_at"]),
            ..NotebookRow::default()
        }
    }

    fn highlight(v: &Value) -> HighlightRow {
        HighlightRow {
            text: text(&v["text"]).unwrap(),
            note: text(&v["note"]),
            page: v["page"].as_i64().or(v["text_page"].as_i64()),
            tags: list(&v["tags"]),
            color: text(&v["color"]).unwrap_or_else(|| "yellow".into()),
            image: text(&v["image"]),
            created_at: time(&v["created_at"]),
            ..HighlightRow::default()
        }
    }

    #[test]
    fn templates() {
        let cases: Vec<Value> = serde_json::from_str(include_str!("template_cases.json")).unwrap();
        assert!(cases.len() >= 25);
        for case in cases {
            let name = &case["name"];
            let source = case["template"].as_str().unwrap();
            let expected_problem = &case["problem"];
            let blank = case["blank"] == true;
            assert_eq!(template::is_blank(source), blank, "{name}");
            assert_eq!(own_format(source).is_some(), !blank && expected_problem.is_null(), "{name}");
            let template = match Template::parse(source) {
                Ok(template) => template,
                Err(p) => {
                    assert_eq!(&json!([p.line, p.position, p.message]), expected_problem, "{name}");
                    continue;
                }
            };
            assert!(expected_problem.is_null(), "{name}: no problem was found");
            let d = document(&case["document"]);
            let highlights: Vec<HighlightRow> = case["highlights"].as_array().into_iter().flatten().map(highlight).collect();
            let limit = case["limit"].as_u64().map_or(template::MAX_OUTPUT, |n| n as usize);
            assert_eq!(from_template(&template, &d, &highlights, limit), text(&case["output"]), "{name}");
            if case["built_in"] == true {
                assert_eq!(notebook_markdown(&d.title, d.url.as_deref(), d.note.as_deref(), &highlights), case["output"], "{name}");
            }
        }
    }

    #[test]
    fn the_line_ends_do_not_matter() {
        for (source, properties) in [("---\ra: 1\r---\r", true), ("---\r\na: 1", true), ("--- \n", true), ("a\r---\r", false), ("----\n", false)] {
            assert_eq!(own_format(source).unwrap().0, properties, "{source:?}");
        }
        // Each line end is one character of the length.
        assert!(own_format(&"a\r\n".repeat(template::MAX_LENGTH / 2)).is_some());
        assert!(own_format(&"a\r\n".repeat(template::MAX_LENGTH / 2 + 1)).is_none());
    }

    #[test]
    fn a_template_has_a_limit() {
        assert!(Template::parse(&"a".repeat(template::MAX_LENGTH)).is_ok());
        // Two units each in JavaScript.
        assert!(Template::parse(&"\u{1f600}".repeat(template::MAX_LENGTH / 2)).is_ok());
        assert_eq!(Template::parse(&("\u{1f600}".repeat(template::MAX_LENGTH / 2) + "a")).err().unwrap().message, "The template is longer than 8000 characters.");
    }

    /// The most sections that fit, and a document with many highlights: the time must not explode.
    #[test]
    fn a_heavy_template_ends_soon() {
        let started = std::time::Instant::now();
        let loops = Template::parse(&"{{#highlights}}{{/highlights}}".repeat(266)).unwrap();
        let marks: Vec<HighlightRow> = (0..10_000).map(|i| HighlightRow { text: format!("words {i}"), ..Default::default() }).collect();
        assert_eq!(from_template(&loops, &NotebookRow::default(), &marks, template::MAX_OUTPUT).as_deref(), Some(""));
        let all = Template::parse(&format!("{{{{#highlights}}}}{}{{{{/highlights}}}}", "{{quote}}".repeat(880))).unwrap();
        assert_eq!(from_template(&all, &NotebookRow::default(), &marks, template::MAX_OUTPUT), None);
        let deep = Template::parse(&format!("{}x{}", "{{^url}}".repeat(490), "{{/url}}".repeat(490))).unwrap();
        assert_eq!(from_template(&deep, &NotebookRow::default(), &[], template::MAX_OUTPUT).as_deref(), Some("x"));
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    }
}
