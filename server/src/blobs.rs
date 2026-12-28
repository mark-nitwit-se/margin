//! Files that are stored once for each content.
//!
//! A blob is a row in `blobs` and a file with the SHA-256 of its bytes as the name. The same content is stored once,
//! for all documents and all users. A blob says nothing about who may read it: a table that points to blobs does, and a
//! handler must start from such a row of the user.
//!
//! No request deletes a blob. `sweep` deletes those that nothing points to. A blob must not lose its file while someone
//! stores the same content again, so both sides hold the lock on the row while they work with the file:
//!
//! - `put` and `Incoming::store` insert or touch the row first, and only then look at the file, in one transaction.
//! - `sweep` deletes the row, then the file, and then commits. Storing the same content waits for that, and puts the
//!   file there again. If the server stops in between, the row is back without its file. Nothing points to that row, and
//!   the next `put`, `store` or `sweep` puts it right.
//!
//! Between that and the commit of the row that points to the blob, the blob is safe because it is new (`KEEP`).
//!
//! `put` is for small content that is in memory. `Incoming` is for a file of any size: it goes to a temporary file in
//! the same folder while its hash is computed, and gets its name at the end.

use crate::auth::UserId;
use crate::{db, AppState};
use anyhow::Context;
use chrono::Duration;
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const FOLDER: &str = "blobs";

pub const PDF: &str = "application/pdf";

/// The largest PDF, however it comes in.
pub const MAX_PDF: u64 = 500 * 1024 * 1024;

/// The first title of a PDF: the name of its file.
pub fn title_of_file(name: &str) -> String {
    db::clean(name.trim_end_matches(".pdf").trim_end_matches(".PDF").replace(['_', '-'], " ")).trim().to_string()
}

/// How long a blob stays when nothing points to it. Everything that stores blobs must commit its rows in this time. It
/// counts from the moment when the content is complete, so the time that an upload takes does not matter.
const KEEP: Duration = Duration::hours(1);

/// How many blobs the sweep deletes in one transaction.
const BATCH: i64 = 500;

/// Where the file of a blob is. The hash must come from the database, not from a request.
pub fn path(data_dir: &Path, hash: &str) -> PathBuf {
    data_dir.join(FOLDER).join(&hash[..2]).join(hash)
}

fn hex(hash: impl AsRef<[u8]>) -> String {
    hash.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// A name for a file that is not complete. `clean_up` knows it by its end.
fn temporary(data_dir: &Path) -> PathBuf {
    data_dir.join(FOLDER).join(format!("{}.tmp", uuid::Uuid::new_v4()))
}

/// Inserts the row of a blob, or makes it new again. This waits for a sweep that deletes the same content, and the new
/// time keeps the next sweep away. Returns whether the right file is there. If not, put it there before the commit.
async fn touch(tx: &mut PgConnection, file: &Path, hash: &str, size: u64, media_type: &str) -> sqlx::Result<bool> {
    sqlx::query(
        "INSERT INTO blobs (hash, size, media_type, created_at) VALUES ($1, $2, $3, $4)
         ON CONFLICT (hash) DO UPDATE SET created_at = excluded.created_at",
    )
    .bind(hash)
    .bind(size as i64)
    .bind(media_type)
    .bind(db::now())
    .execute(tx)
    .await?;
    Ok(tokio::fs::metadata(file).await.is_ok_and(|m| m.len() == size))
}

/// Stores bytes and returns their hash. Content that is here already is not written again.
pub async fn put(state: &AppState, bytes: Vec<u8>, media_type: &str) -> anyhow::Result<String> {
    // CPU work for a large file. It runs off the async threads.
    let (hash, bytes) = tokio::task::spawn_blocking(move || (hex(Sha256::digest(&bytes)), bytes)).await?;
    let file = path(&state.data_dir, &hash);
    let mut tx = state.db.begin().await?;
    if !touch(&mut tx, &file, &hash, bytes.len() as u64, media_type).await? {
        write(&state.data_dir, &file, &bytes).await.context("the file could not be written")?;
    }
    tx.commit().await?;
    Ok(hash)
}

/// Writes a file under another name first, so that a file with the right name is always complete.
async fn write(data_dir: &Path, file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        tokio::fs::create_dir_all(folder).await?;
    }
    let partial = temporary(data_dir);
    let written = async {
        let mut out = tokio::fs::File::create(&partial).await?;
        out.write_all(bytes).await?;
        out.sync_all().await?;
        drop(out);
        tokio::fs::rename(&partial, file).await
    };
    let written = written.await;
    if written.is_err() {
        let _ = tokio::fs::remove_file(&partial).await;
    }
    written
}

// ---------------------------------------------------------------- content of any size

/// Content on its way into the store. Its temporary file goes away with this value, for whatever reason: an error, or a
/// client that stops in the middle. Only `store` turns it into a blob.
pub struct Incoming {
    temporary: PathBuf,
    /// Empty for a file that was linked, and does not have to be written.
    file: Option<File>,
    hasher: Sha256,
    size: u64,
    max: u64,
}

#[derive(Debug)]
pub enum WriteError {
    TooLarge,
    Disk(io::Error),
}

impl From<io::Error> for WriteError {
    fn from(e: io::Error) -> Self {
        WriteError::Disk(e)
    }
}

/// A blob that is in the store.
#[derive(Debug, PartialEq)]
pub struct Stored {
    pub hash: String,
    pub size: u64,
}

impl Incoming {
    /// Starts with nothing. `max` is the largest size that is accepted.
    pub fn create(data_dir: &Path, max: u64) -> io::Result<Incoming> {
        std::fs::create_dir_all(data_dir.join(FOLDER))?;
        let temporary = temporary(data_dir);
        let file = File::create(&temporary)?;
        Ok(Incoming { temporary, file: Some(file), hasher: Sha256::new(), size: 0, max })
    }

    /// Takes a file that is on this server already. The file itself stays where it is, and costs no space until it is
    /// deleted there: this makes a second name for it (a hard link). Where the disk cannot do that, it makes a copy.
    /// This reads the whole file. Call it off the async threads.
    pub fn from_file(data_dir: &Path, source: &Path) -> Result<Incoming, WriteError> {
        // A second name for a symbolic link would not be the file.
        let plain = std::fs::symlink_metadata(source)?.is_file();
        let mut from = File::open(source)?;
        std::fs::create_dir_all(data_dir.join(FOLDER))?;
        let linked = temporary(data_dir);
        let mut new = if plain && std::fs::hard_link(source, &linked).is_ok() {
            Incoming { temporary: linked, file: None, hasher: Sha256::new(), size: 0, max: u64::MAX }
        } else {
            Incoming::create(data_dir, u64::MAX)?
        };
        let mut buf = vec![0; 128 * 1024];
        loop {
            match from.read(&mut buf)? {
                0 => return Ok(new),
                n => new.write(&buf[..n])?,
            }
        }
    }

    /// Adds a piece. This is blocking work, see `write_async`.
    pub fn write(&mut self, bytes: &[u8]) -> Result<(), WriteError> {
        self.size += bytes.len() as u64;
        if self.size > self.max {
            return Err(WriteError::TooLarge);
        }
        self.hasher.update(bytes);
        if let Some(file) = &mut self.file {
            file.write_all(bytes)?;
        }
        Ok(())
    }

    /// Adds a piece off the async threads. After an error the temporary file is gone.
    pub async fn write_async(mut self, bytes: impl AsRef<[u8]> + Send + 'static) -> Result<Incoming, WriteError> {
        let work = tokio::task::spawn_blocking(move || self.write(bytes.as_ref()).map(|_| self));
        work.await.map_err(io::Error::other)?
    }

    /// Makes a blob of the content. Nothing here says whether the same content was in the store before.
    pub async fn store(self, state: &AppState, media_type: &'static str) -> anyhow::Result<Stored> {
        let state = state.clone();
        // A task of its own, so that a client that stops now cannot leave a file without its row.
        tokio::spawn(async move { self.finish(&state, media_type).await }).await?
    }

    async fn finish(mut self, state: &AppState, media_type: &str) -> anyhow::Result<Stored> {
        // This can take a while for a large file, so it is not in the transaction.
        if let Some(file) = self.file.take() {
            tokio::task::spawn_blocking(move || file.sync_all()).await?.context("the file could not be written")?;
        }
        let stored = Stored { hash: hex(std::mem::take(&mut self.hasher).finalize()), size: self.size };
        let file = path(&state.data_dir, &stored.hash);
        let mut tx = state.db.begin().await?;
        if !touch(&mut tx, &file, &stored.hash, stored.size, media_type).await? {
            self.place(&file).await.context("the file could not be written")?;
        }
        tx.commit().await?;
        Ok(stored)
    }

    async fn place(&self, file: &Path) -> io::Result<()> {
        let Some(folder) = file.parent() else { return Ok(()) };
        tokio::fs::create_dir_all(folder).await?;
        tokio::fs::rename(&self.temporary, file).await?;
        // The new name must survive a power cut too: the old name of a moved file goes away soon. Not every system can
        // do this for a folder.
        if let Ok(folder) = tokio::fs::File::open(folder).await {
            let _ = folder.sync_all().await;
        }
        Ok(())
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        // Closed first: not every system can delete a file that is open.
        self.file = None;
        if let Err(e) = std::fs::remove_file(&self.temporary) {
            // It is not there after `store`.
            if e.kind() != io::ErrorKind::NotFound {
                tracing::warn!("could not delete the file {}: {e}", self.temporary.display());
            }
        }
    }
}

// ---------------------------------------------------------------- the file of a document

/// Where the file of a document of this user is, or nothing if it has none. The file is in the store, or still where an
/// older version put it. In that case `move_old_files` can take it away at any moment, but only after the row says where
/// it is now. So a caller that does not find the file must ask here once more.
pub async fn document_file(state: &AppState, user: &UserId, doc: &str) -> sqlx::Result<Option<PathBuf>> {
    let row: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT file_hash, file_path FROM documents WHERE id = $1 AND user_id = $2")
            .bind(doc)
            .bind(user)
            .fetch_optional(&state.db)
            .await?;
    Ok(row.and_then(|(hash, old)| hash.map(|h| path(&state.data_dir, &h)).or_else(|| old.map(|rel| state.data_dir.join(rel)))))
}

/// Opens a file and gives its size. Some systems also open a folder, and only fail when it is read.
pub async fn open(path: &Path) -> io::Result<(tokio::fs::File, u64)> {
    let file = tokio::fs::File::open(path).await?;
    let about = file.metadata().await?;
    if about.is_file() {
        Ok((file, about.len()))
    } else {
        Err(io::Error::other("not a file"))
    }
}

/// The first `size` bytes of a file as the body of an answer, read in pieces while the client takes them.
pub fn stream(file: tokio::fs::File, size: u64) -> axum::body::Body {
    const PIECE: usize = 64 * 1024;
    axum::body::Body::from_stream(futures_util::stream::try_unfold(file.take(size), |mut file| async move {
        let mut piece = Vec::with_capacity(PIECE);
        // It reads into the room that is there and does not make more.
        let n = file.read_buf(&mut piece).await?;
        Ok::<_, io::Error>((n > 0).then_some((piece, file)))
    }))
}

/// Moves the files that older versions put in `files` to the store, one at a time. Runs in the background after the
/// server starts, and can stop at any point: a document points to its old file until the new one is safe. A file that
/// cannot be moved stays as it is, and the next start tries again. Returns how many were moved.
pub async fn move_old_files(state: &AppState) -> sqlx::Result<usize> {
    let old: Vec<(String, UserId, String)> =
        sqlx::query_as("SELECT id, user_id, file_path FROM documents WHERE file_path IS NOT NULL AND file_hash IS NULL ORDER BY id")
            .fetch_all(&state.db)
            .await?;
    if old.is_empty() {
        return Ok(0);
    }
    let mut moved = 0;
    for (doc, user, rel) in &old {
        match move_old_file(state, user, doc, rel).await {
            Ok(done) => moved += done as usize,
            Err(e) => tracing::warn!("could not move the file {rel} to the store: {e:#}"),
        }
    }
    tracing::info!("blobs: moved {moved} of {} uploaded files to the store", old.len());
    Ok(moved)
}

/// Returns `false` if there was nothing to move: the document is gone, or its file is missing.
async fn move_old_file(state: &AppState, user: &UserId, doc: &str, rel: &str) -> anyhow::Result<bool> {
    // No lock and no transaction while the file is read. That is safe because a file never changes, and because its old
    // name works until the end.
    let (data_dir, source) = (state.data_dir.clone(), state.data_dir.join(rel));
    let from = source.clone();
    let new = match tokio::task::spawn_blocking(move || Incoming::from_file(&data_dir, &from)).await? {
        Ok(new) => new,
        Err(WriteError::Disk(e)) if e.kind() == io::ErrorKind::NotFound => {
            let wanted: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1 AND user_id = $2 AND file_path = $3)")
                    .bind(doc)
                    .bind(user)
                    .bind(rel)
                    .fetch_one(&state.db)
                    .await?;
            if wanted {
                tracing::warn!("the file {rel} of a document is missing");
            }
            return Ok(false);
        }
        Err(WriteError::Disk(e)) => return Err(e.into()),
        Err(WriteError::TooLarge) => anyhow::bail!("the file is too large"),
    };
    let stored = new.store(state, PDF).await?;

    // Not `db::change`, although this writes a document: no client hears of it, so nothing locks the counter of the user. The triggers of
    // `0018_pdf_text.sql` leave out a new `file_hash` while the document has a `file_path`, but not a `file_size` that was empty, and
    // `db::measure_files` has filled that in before the server took requests. The one exception is a file that was missing then and is here
    // now. That document gets a new number, and the client has to hear of its size. It locks the document before the counter, so at worst the
    // database ends this transaction or a request that waits for it (a deadlock), and the next start moves the file.
    let mut tx = state.db.begin().await?;
    // The document can be gone by now. Then the sweep takes the blob.
    let now: Option<Option<String>> =
        sqlx::query_scalar("SELECT file_path FROM documents WHERE id = $1 AND user_id = $2 FOR NO KEY UPDATE")
            .bind(doc)
            .bind(user)
            .fetch_optional(&mut *tx)
            .await?;
    if now.flatten().as_deref() != Some(rel) {
        return Ok(false);
    }
    sqlx::query("UPDATE documents SET file_hash = $1, file_size = $2, file_path = NULL WHERE id = $3 AND user_id = $4")
        .bind(&stored.hash)
        .bind(stored.size as i64)
        .bind(doc)
        .bind(user)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    if let Err(e) = tokio::fs::remove_file(&source).await {
        tracing::warn!("could not delete the file {rel}, which is in the store now: {e}");
    }
    // The folder of the user, `files/<user>`. This works only when it is empty.
    if let Some(folder) = Path::new(rel).parent().filter(|f| f.parent() == Some(Path::new("files"))) {
        let _ = tokio::fs::remove_dir(state.data_dir.join(folder)).await;
    }
    Ok(true)
}

/// Runs `move_old_files` and writes a failure to the log.
pub async fn move_old_files_and_log(state: &AppState) {
    if let Err(e) = move_old_files(state).await {
        tracing::warn!("could not look for uploaded files to move to the store: {e}");
    }
}

// ---------------------------------------------------------------- clean-up

/// Deletes the blobs that nothing points to. Returns how many.
pub async fn sweep(state: &AppState) -> sqlx::Result<u64> {
    let mut total = 0;
    loop {
        let mut tx = state.db.begin().await?;
        // Every table that points to blobs must be in this query. A row that someone else works with is skipped.
        let hashes: Vec<String> = sqlx::query_scalar(
            "DELETE FROM blobs WHERE hash = ANY (ARRAY (
                SELECT hash FROM blobs b WHERE created_at < $1 AND NOT EXISTS (SELECT 1 FROM document_images i WHERE i.hash = b.hash)
                    AND NOT EXISTS (SELECT 1 FROM documents d WHERE d.file_hash = b.hash)
                LIMIT $2 FOR UPDATE SKIP LOCKED))
             RETURNING hash",
        )
        .bind(db::now() - KEEP)
        .bind(BATCH)
        .fetch_all(&mut *tx)
        .await?;
        for hash in &hashes {
            if let Err(e) = tokio::fs::remove_file(path(&state.data_dir, hash)).await {
                if e.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("could not delete the file of blob {hash}: {e}");
                }
            }
        }
        // After the files, see the top of this file.
        tx.commit().await?;
        total += hashes.len() as u64;
        if (hashes.len() as i64) < BATCH {
            return Ok(total);
        }
    }
}

/// Runs the sweep and writes the result to the log.
pub async fn sweep_and_log(state: &AppState) {
    match sweep(state).await {
        Ok(0) => {}
        Ok(n) => tracing::info!("blobs: deleted {n} files that nothing uses"),
        Err(e) => tracing::warn!("could not delete the files that nothing uses: {e}"),
    }
}

/// The clean-up when the server starts. It also deletes files that were only written in part. Never call this while the
/// server takes requests or the job worker runs: it would delete a file that is on its way.
pub async fn clean_up(state: &AppState) {
    for entry in std::fs::read_dir(state.data_dir.join(FOLDER)).into_iter().flatten().flatten() {
        let file = entry.path();
        if file.extension().is_some_and(|e| e == "tmp") {
            if let Err(e) = std::fs::remove_file(&file) {
                tracing::warn!("could not delete the file {}: {e}", file.display());
            }
        }
    }
    sweep_and_log(state).await;
}

/// The folder where older versions put the uploaded files of a user, in the data folder. The oldest files are in `files`
/// itself. New files go to the store, and the server moves these there.
pub fn user_folder(user: &UserId) -> String {
    format!("files/{}", user.as_str())
}

/// Deletes files of rows that are gone from the database: old uploads that are not in the store yet, and the ZIP files of
/// imports. A file in the store can belong to other documents too, and only the sweep deletes it.
pub async fn remove_files(state: &AppState, files: impl IntoIterator<Item = Option<String>>) {
    for rel in files.into_iter().flatten() {
        if let Err(e) = tokio::fs::remove_file(state.data_dir.join(&rel)).await {
            tracing::warn!("could not delete the file {rel}: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdb::{TestDb, TestServer};

    /// The SHA-256 of "abc".
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    async fn age(s: &TestServer) {
        s.db.run("UPDATE blobs SET created_at = now() - interval '61 minutes'").await;
    }

    #[tokio::test]
    async fn the_same_content_is_stored_once() {
        let s = TestServer::new(TestDb::new().await);
        assert_eq!(put(&s.state, b"abc".to_vec(), "text/plain").await.unwrap(), ABC);
        let file = s.state.data_dir.join("blobs/ba").join(ABC);
        assert_eq!(path(&s.state.data_dir, ABC), file);
        assert_eq!(std::fs::read(&file).unwrap(), b"abc");
        age(&s).await;
        assert_eq!(put(&s.state, b"abc".to_vec(), "text/plain").await.unwrap(), ABC);
        assert_eq!(s.db.count("SELECT count(*) FROM blobs WHERE size = 3 AND media_type = 'text/plain'").await, 1);
        // Storing it again makes it new, so the sweep leaves it alone.
        assert_eq!(sweep(&s.state).await.unwrap(), 0);
        // A file that is missing or cut off is written again.
        std::fs::remove_file(&file).unwrap();
        put(&s.state, b"abc".to_vec(), "text/plain").await.unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"abc");
        std::fs::write(&file, "a").unwrap();
        put(&s.state, b"abc".to_vec(), "text/plain").await.unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"abc");
        // No temporary file stays.
        assert_eq!(std::fs::read_dir(s.state.data_dir.join("blobs")).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn the_clean_up_at_the_start() {
        let s = TestServer::new(TestDb::new().await);
        // Without the folder.
        clean_up(&s.state).await;
        put(&s.state, b"abc".to_vec(), "text/plain").await.unwrap();
        let partial = s.state.data_dir.join("blobs/x.tmp");
        std::fs::write(&partial, "x").unwrap();
        clean_up(&s.state).await;
        assert!(!partial.exists() && path(&s.state.data_dir, ABC).exists());
        age(&s).await;
        // A file that is gone already does not stop the sweep.
        std::fs::remove_file(path(&s.state.data_dir, ABC)).unwrap();
        clean_up(&s.state).await;
        assert_eq!(s.db.count("SELECT count(*) FROM blobs").await, 0);
    }

    /// One side makes the blob old and sweeps, the other stores the same content, many times at once.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_sweep_never_takes_the_file_of_content_that_is_stored_again() {
        let s = TestServer::new(TestDb::new().await);
        let (state, stop) = (s.state.clone(), std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let done = stop.clone();
        let sweeper = tokio::spawn(async move {
            let mut swept = 0;
            while !done.load(std::sync::atomic::Ordering::SeqCst) {
                sqlx::query("UPDATE blobs SET created_at = now() - interval '2 hours' WHERE hash = $1")
                    .bind(ABC)
                    .execute(&state.db)
                    .await
                    .unwrap();
                swept += sweep(&state).await.unwrap();
            }
            swept
        });
        for _ in 0..200 {
            put(&s.state, b"abc".to_vec(), "text/plain").await.unwrap();
            // Whatever the sweep does now: while a row is there and locked, its file is there too.
            let mut tx = s.db.pool.begin().await.unwrap();
            let row: Option<i32> =
                sqlx::query_scalar("SELECT 1 FROM blobs WHERE hash = $1 FOR KEY SHARE").bind(ABC).fetch_optional(&mut *tx).await.unwrap();
            assert_eq!(row.is_some(), path(&s.state.data_dir, ABC).exists());
        }
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(sweeper.await.unwrap() > 0, "the sweep never ran, so this test shows nothing");
    }
}
