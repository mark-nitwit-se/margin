//! The content ZIP of an import: the saved pages and PDFs of a Readwise Reader export.
//!
//! The ZIP can be large, so it goes to the disk as it arrives: `imports/<user id>/<random>.zip` in the data folder. The
//! import row points to it (`content_path`), and one `import_content` job for each document reads its entry. When the
//! last of these jobs is done, the file goes. No name from inside the ZIP is ever used as a path.

use crate::auth::UserId;
use crate::error::AppError;
use crate::{blobs, db, fetch, import, jobs, parser, AppState};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use tokio::io::AsyncWriteExt;

/// The largest page in a ZIP. A larger one is fetched from the web, like one that is missing, and so is a PDF over `blobs::MAX_PDF`.
const MAX_HTML: u64 = 20 * 1024 * 1024;
/// The most bytes that are read to open a ZIP. The list of entries is all in memory, and this limits its size.
const MAX_DIRECTORY: u64 = 32 * 1024 * 1024;

/// The folder for the content ZIPs of a user, in the data folder.
pub fn user_folder(user: &UserId) -> String {
    format!("imports/{}", user.as_str())
}

// ---------------------------------------------------------------- upload

/// A ZIP file that arrives. It is deleted when this value goes away, for whatever reason, unless `keep` is called.
/// So an error, or a client that stops in the middle, leaves nothing behind.
pub struct StoredZip {
    path: PathBuf,
    rel: String,
    file: tokio::fs::File,
    size: u64,
    kept: bool,
}

fn disk_error(e: io::Error) -> AppError {
    AppError::disk("the ZIP file", e)
}

impl StoredZip {
    pub async fn create(data_dir: &Path, user: &UserId) -> Result<StoredZip, AppError> {
        let folder = user_folder(user);
        tokio::fs::create_dir_all(data_dir.join(&folder)).await.map_err(disk_error)?;
        let rel = format!("{folder}/{}.zip", uuid::Uuid::new_v4());
        let path = data_dir.join(&rel);
        let file = tokio::fs::File::create(&path).await.map_err(disk_error)?;
        Ok(StoredZip { path, rel, file, size: 0, kept: false })
    }

    pub async fn write(&mut self, chunk: &[u8]) -> Result<(), AppError> {
        self.size += chunk.len() as u64;
        if self.size > import::MAX_CONTENT {
            return Err(AppError::bad_request(format!(
                "This ZIP file is too large. Margin accepts files with content up to {} GB.",
                import::MAX_CONTENT.div_ceil(1024 * 1024 * 1024)
            )));
        }
        self.file.write_all(chunk).await.map_err(disk_error)
    }

    pub async fn finish(&mut self) -> Result<(), AppError> {
        self.file.flush().await.map_err(disk_error)
    }

    pub fn path(&self) -> PathBuf {
        self.path.clone()
    }

    /// The path in the data folder, for the database.
    pub fn rel(&self) -> &str {
        &self.rel
    }

    /// Leaves the file on the disk. Call this when the first part of an import that points to it is committed.
    pub fn keep(&mut self) {
        self.kept = true;
    }
}

impl Drop for StoredZip {
    fn drop(&mut self) {
        if !self.kept {
            if let Err(e) = std::fs::remove_file(&self.path) {
                if e.kind() != io::ErrorKind::NotFound {
                    tracing::warn!("could not delete the file {}: {e}", self.rel);
                }
            }
        }
    }
}

// ---------------------------------------------------------------- reading (blocking)

/// A file that stops with an error after `left` bytes.
struct Limited {
    file: BufReader<File>,
    left: Rc<Cell<u64>>,
}

impl Read for Limited {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        match self.left.get().checked_sub(n as u64) {
            Some(left) => self.left.set(left),
            None => return Err(io::Error::other("the list of files is too large")),
        }
        Ok(n)
    }
}

impl Seek for Limited {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
    // The default would throw the buffer away.
    fn stream_position(&mut self) -> io::Result<u64> {
        self.file.stream_position()
    }
}

/// Opens a ZIP. This reads only the list of entries at its end.
fn open(path: &Path) -> anyhow::Result<zip::ZipArchive<Limited>> {
    let left = Rc::new(Cell::new(MAX_DIRECTORY));
    let zip = zip::ZipArchive::new(Limited { file: BufReader::new(File::open(path)?), left: left.clone() })?;
    // The entries have limits of their own.
    left.set(u64::MAX);
    Ok(zip)
}

/// The entry name for each document id.
pub fn entries(path: &Path) -> anyhow::Result<HashMap<String, String>> {
    Ok(import::content_entries(open(path)?.file_names().flatten()))
}

/// A page, ready for the database.
pub struct Page {
    pub html: parser::SafeHtml,
    pub text: String,
    pub image: Option<String>,
}

pub enum Content {
    Page(Page),
    /// The PDF, ready for the store.
    Pdf(blobs::Incoming),
}

pub enum ReadError {
    /// The ZIP does not give this document. The reason is for the log.
    Entry(String),
    /// The PDF could not be written.
    Disk(io::Error),
}

/// Reads one entry. A page comes back as sanitized HTML. A PDF is copied to a temporary file.
pub fn read(zip: &Path, entry: &str, data_dir: &Path) -> Result<Content, ReadError> {
    let no = |why: &str| ReadError::Entry(why.to_string());
    let (_, kind) = import::content_entry(entry).ok_or_else(|| no("the entry has an unknown name"))?;
    let mut zip = open(zip).map_err(|e| ReadError::Entry(format!("the ZIP file could not be opened ({e})")))?;
    let mut file = zip.by_name(entry).map_err(|e| ReadError::Entry(format!("the entry could not be opened ({e})")))?;
    match kind {
        import::ContentKind::Html => {
            let mut bytes = vec![];
            (&mut file)
                .take(MAX_HTML + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| ReadError::Entry(format!("the entry could not be read ({e})")))?;
            if bytes.len() as u64 > MAX_HTML {
                return Err(no("the page is too large"));
            }
            if fetch::is_pdf(&bytes) {
                if !is_whole_pdf(&bytes) {
                    return Err(no("the page is a damaged PDF"));
                }
                let mut out = blobs::Incoming::create(data_dir, blobs::MAX_PDF).map_err(ReadError::Disk)?;
                return match out.write(&bytes) {
                    Ok(()) => Ok(Content::Pdf(out)),
                    Err(blobs::WriteError::TooLarge) => Err(no("the PDF is too large")),
                    Err(blobs::WriteError::Disk(e)) => Err(ReadError::Disk(e)),
                };
            }
            if fetch::is_binary(&bytes) {
                return Err(no("the page is not text"));
            }
            page(&String::from_utf8_lossy(&bytes)).map(Content::Page).ok_or_else(|| no("the page has no text"))
        }
        import::ContentKind::Pdf => {
            let mut head = [0; 4];
            if file.read_exact(&mut head).is_err() || &head != b"%PDF" {
                return Err(no("the file is not a PDF"));
            }
            let mut out = blobs::Incoming::create(data_dir, blobs::MAX_PDF).map_err(ReadError::Disk)?;
            let mut from = head.chain(file);
            let mut buf = vec![0; 128 * 1024];
            loop {
                let n = from.read(&mut buf).map_err(|e| ReadError::Entry(format!("the entry could not be read ({e})")))?;
                if n == 0 {
                    return Ok(Content::Pdf(out));
                }
                out.write(&buf[..n]).map_err(|e| match e {
                    blobs::WriteError::TooLarge => no("the PDF is too large"),
                    blobs::WriteError::Disk(e) => ReadError::Disk(e),
                })?;
            }
        }
    }
}

/// Some exports have a PDF under the name of a page. Its bytes are of use only if nobody turned them into text on the way, which
/// replaces most of them, and if the end is there.
fn is_whole_pdf(bytes: &[u8]) -> bool {
    let as_text = std::str::from_utf8(bytes).is_ok_and(|t| t.contains('\u{FFFD}'));
    let end = &bytes[bytes.len().saturating_sub(1024)..];
    !as_text && end.windows(5).any(|w| w == b"%%EOF")
}

/// Nothing if the page has no text.
fn page(raw: &str) -> Option<Page> {
    let html = parser::sanitize(&parser::body_of(raw));
    let text = db::clean(parser::html_to_text(&html));
    let image = parser::first_image(&html).filter(|u| u.starts_with("http")).map(db::clean);
    (!text.is_empty()).then_some(Page { html, text, image })
}

// ---------------------------------------------------------------- clean-up

/// Deletes the ZIP of each import that has no `import_content` job left to run.
pub async fn remove_finished(state: &AppState) {
    // An import is being stored: the jobs of its next part are not there yet. This runs again after the next job, and with the
    // feeds every 15 minutes.
    let Ok(_none) = state.importing.try_write() else { return };
    // The row first: a file that is left by a crash in between is found at the next start.
    let done: sqlx::Result<Vec<Option<String>>> = sqlx::query_scalar(
        "UPDATE imports i SET content_path = NULL FROM (SELECT id, content_path FROM imports WHERE content_path IS NOT NULL) old
         WHERE old.id = i.id AND NOT EXISTS (
            SELECT 1 FROM documents d JOIN jobs j ON j.doc_id = d.id
            WHERE d.import_id = i.id AND d.user_id = i.user_id AND j.kind = $1 AND j.status IN ('queued', 'running'))
         RETURNING old.content_path",
    )
    .bind(jobs::JobKind::ImportContent.as_str())
    .fetch_all(&state.db)
    .await;
    match done {
        Ok(files) => crate::blobs::remove_files(state, files).await,
        Err(e) => tracing::warn!("could not look for imports that are done: {e}"),
    }
}

/// The clean-up when the server starts. It also deletes the files that no import points to, such as an upload that
/// was cut off. Never call this while the server takes requests: an upload in progress has no import yet.
pub async fn clean_up(state: &AppState) {
    remove_finished(state).await;
    let known: Vec<String> =
        match sqlx::query_scalar("SELECT content_path FROM imports WHERE content_path IS NOT NULL").fetch_all(&state.db).await {
            Ok(known) => known,
            Err(e) => return tracing::warn!("could not read the imports: {e}"),
        };
    let known: HashSet<PathBuf> = known.iter().map(|rel| state.data_dir.join(rel)).collect();
    let list = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    for folder in list(&state.data_dir.join("imports")) {
        for file in list(&folder).iter().filter(|f| !known.contains(*f)) {
            match std::fs::remove_file(file) {
                Ok(()) => tracing::info!("deleted {}, which belongs to no import", file.display()),
                Err(e) => tracing::warn!("could not delete the file {}: {e}", file.display()),
            }
        }
        // Works only when the folder is empty.
        let _ = std::fs::remove_dir(&folder);
    }
}
