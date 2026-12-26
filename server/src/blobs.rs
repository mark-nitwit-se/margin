//! Files that are stored once for each content.
//!
//! A blob is a row in `blobs` and a file with the SHA-256 of its bytes as the name. The same content is stored once,
//! for all documents and all users. A blob says nothing about who may read it: a table that points to blobs does, and a
//! handler must start from such a row of the user.
//!
//! No request deletes a blob. `sweep` deletes those that nothing points to. A blob must not lose its file while someone
//! stores the same content again, so both sides hold the lock on the row while they work with the file:
//!
//! - `put` inserts or touches the row first, and only then looks at the file, in one transaction.
//! - `sweep` deletes the row, then the file, and then commits. A `put` of the same content waits for that, and writes the
//!   file again. If the server stops in between, the row is back without its file. Nothing points to that row, and the
//!   next `put` or `sweep` puts it right.
//!
//! Between `put` and the commit of the row that points to the blob, the blob is safe because it is new (`KEEP`).

use crate::{db, AppState};
use anyhow::Context;
use chrono::Duration;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

const FOLDER: &str = "blobs";

/// How long a blob stays when nothing points to it. Every job that stores blobs must commit its rows in this time.
const KEEP: Duration = Duration::hours(1);

/// How many blobs the sweep deletes in one transaction.
const BATCH: i64 = 500;

/// Where the file of a blob is. The hash must come from the database, not from a request.
pub fn path(data_dir: &Path, hash: &str) -> PathBuf {
    data_dir.join(FOLDER).join(&hash[..2]).join(hash)
}

/// Stores bytes and returns their hash. Content that is here already is not written again.
pub async fn put(state: &AppState, bytes: Vec<u8>, media_type: &str) -> anyhow::Result<String> {
    // CPU work for a large file. It runs off the async threads.
    let (hash, bytes) = tokio::task::spawn_blocking(move || {
        let hash: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        (hash, bytes)
    })
    .await?;
    let mut tx = state.db.begin().await?;
    // This waits for a sweep that deletes the same content. The new time keeps the next sweep away.
    sqlx::query(
        "INSERT INTO blobs (hash, size, media_type, created_at) VALUES ($1, $2, $3, $4)
         ON CONFLICT (hash) DO UPDATE SET created_at = excluded.created_at",
    )
    .bind(&hash)
    .bind(bytes.len() as i64)
    .bind(media_type)
    .bind(db::now())
    .execute(&mut *tx)
    .await?;
    let file = path(&state.data_dir, &hash);
    let there = tokio::fs::metadata(&file).await.is_ok_and(|m| m.len() == bytes.len() as u64);
    if !there {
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
    let partial = data_dir.join(FOLDER).join(format!("{}.tmp", uuid::Uuid::new_v4()));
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

/// Deletes the blobs that nothing points to. Returns how many.
pub async fn sweep(state: &AppState) -> sqlx::Result<u64> {
    let mut total = 0;
    loop {
        let mut tx = state.db.begin().await?;
        // Every table that points to blobs must be in this query. A row that someone else works with is skipped.
        let hashes: Vec<String> = sqlx::query_scalar(
            "DELETE FROM blobs WHERE hash = ANY (ARRAY (
                SELECT hash FROM blobs b WHERE created_at < $1 AND NOT EXISTS (SELECT 1 FROM document_images i WHERE i.hash = b.hash)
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
/// job worker runs: it would delete a file that is on its way.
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
                sqlx::query("UPDATE blobs SET created_at = now() - interval '2 hours' WHERE hash = $1").bind(ABC).execute(&state.db).await.unwrap();
                swept += sweep(&state).await.unwrap();
            }
            swept
        });
        for _ in 0..200 {
            put(&s.state, b"abc".to_vec(), "text/plain").await.unwrap();
            // Whatever the sweep does now: while a row is there and locked, its file is there too.
            let mut tx = s.db.pool.begin().await.unwrap();
            let row: Option<i32> = sqlx::query_scalar("SELECT 1 FROM blobs WHERE hash = $1 FOR KEY SHARE").bind(ABC).fetch_optional(&mut *tx).await.unwrap();
            assert_eq!(row.is_some(), path(&s.state.data_dir, ABC).exists());
        }
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(sweeper.await.unwrap() > 0, "the sweep never ran, so this test shows nothing");
    }
}
