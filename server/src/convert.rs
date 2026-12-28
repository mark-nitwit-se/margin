//! `margin-server import-sqlite <path> [--user <email>]`: copies the library of an older Margin (a SQLite file) into the
//! empty library of one user. The file is only read, never changed.

use crate::auth::UserId;
use crate::{address, db, import, jobs};
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use sqlx::PgConnection;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: margin-server import-sqlite <path-to-margin.db> [--user <email>]";

/// Reads the path and the user from the command line.
pub fn arguments(args: &[String]) -> Result<(PathBuf, Option<String>)> {
    let (mut path, mut user) = (None, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--user" {
            user = Some(args.next().context(USAGE)?.clone());
        } else if arg.starts_with("--") || path.is_some() {
            bail!(USAGE);
        } else {
            path = Some(PathBuf::from(arg));
        }
    }
    Ok((path.context(USAGE)?, user))
}

/// The user who gets the library: the one with this email address, or the only one. Before the setup of the server,
/// that is the owner without an email address, whom the first account takes over.
async fn find_user(tx: &mut PgConnection, email: Option<&str>) -> Result<UserId> {
    if let Some(email) = email {
        let id = sqlx::query_scalar("SELECT id FROM users WHERE email = lower($1)").bind(email.trim()).fetch_optional(tx).await?;
        return id.with_context(|| format!("There is no user with the email address {email}. Nothing was changed."));
    }
    let mut ids: Vec<UserId> = sqlx::query_scalar("SELECT id FROM users LIMIT 2").fetch_all(tx).await?;
    if ids.len() != 1 {
        bail!("This server has more than one user. Say whose library this is: --user <email>. Nothing was changed.");
    }
    Ok(ids.remove(0))
}

pub async fn run(path: &Path, email: Option<&str>, data_dir: &Path) -> Result<()> {
    let pool = crate::open_database().await?;
    db::prepare(&pool).await?;
    let old = open(path)?;
    let mut tx = pool.begin().await?;
    let user = find_user(&mut tx, email).await?;
    db::lock_counter(&mut tx, &user).await?;
    let done = convert(&old.conn, &mut tx, &user).await?;
    tx.commit().await?;
    tracing::info!(
        "copied {} documents, {} tags, {} highlights, {} feeds, {} views, {} imports and {} waiting jobs from {}",
        done.documents,
        done.tags,
        done.highlights,
        done.feeds,
        done.views,
        done.imports,
        done.jobs,
        path.display()
    );
    let missing = done.files.iter().filter(|f| !data_dir.join(f).exists()).count();
    if missing > 0 {
        tracing::warn!(
            "{missing} of {} uploaded files are not in {}. Copy the \"files\" folder of the old library there.",
            done.files.len(),
            data_dir.display()
        );
    }
    Ok(())
}

struct OldLibrary {
    conn: Connection,
    /// A copy that is used when SQLite cannot read the original in its place.
    copy: Option<PathBuf>,
}

impl Drop for OldLibrary {
    fn drop(&mut self) {
        if let Some(dir) = &self.copy {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn wal_of(path: &Path) -> PathBuf {
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    PathBuf::from(wal)
}

/// Opens the file read-only. If a server is still running on it, the copy is the state at this moment.
fn open(path: &Path) -> Result<OldLibrary> {
    if !path.is_file() {
        bail!("There is no file at {}", path.display());
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let wal = wal_of(path);
    let has_wal = std::fs::metadata(&wal).is_ok_and(|m| m.len() > 0);
    let full = path.canonicalize()?;
    let mut uri = url::Url::from_file_path(&full).map_err(|_| anyhow::anyhow!("{} is not a usable path", path.display()))?;
    // Without a write-ahead log nobody has the file open. `immutable` then keeps SQLite from making files beside it.
    uri.set_query(Some(if has_wal { "mode=ro" } else { "immutable=1" }));
    let read = |conn: Connection| -> rusqlite::Result<Connection> {
        // One transaction, so that all tables are from the same moment.
        conn.execute_batch("BEGIN")?;
        conn.query_row("SELECT count(*) FROM documents", [], |r| r.get::<_, i64>(0))?;
        Ok(conn)
    };
    match Connection::open_with_flags(uri.as_str(), flags).and_then(read) {
        Ok(conn) => return Ok(OldLibrary { conn, copy: None }),
        Err(e) if !has_wal => return Err(e).with_context(|| format!("{} is not a Margin library", path.display())),
        Err(e) => tracing::debug!("reading a copy of the library, because of: {e}"),
    }
    // SQLite cannot use a write-ahead log in a folder that is read-only, such as a read-only Docker mount.
    let dir = std::env::temp_dir().join(format!("margin-import-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir)?;
    let copy = dir.join("margin.db");
    let opened = (|| -> Result<Connection> {
        std::fs::copy(path, &copy)?;
        std::fs::copy(&wal, wal_of(&copy))?;
        Ok(Connection::open(&copy).and_then(read)?)
    })();
    match opened {
        Ok(conn) => Ok(OldLibrary { conn, copy: Some(dir) }),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(e).with_context(|| format!("{} is not a Margin library", path.display()))
        }
    }
}

#[derive(Default, Debug)]
struct Copied {
    documents: usize,
    tags: usize,
    highlights: usize,
    feeds: usize,
    views: usize,
    imports: usize,
    jobs: usize,
    files: Vec<String>,
}

/// One row of the old database, read by column name. Older versions did not have all columns.
struct Old<'a> {
    row: &'a rusqlite::Row<'a>,
}

impl Old<'_> {
    fn text(&self, col: &str) -> Option<String> {
        self.row.get::<_, Option<String>>(col).ok().flatten().map(db::clean)
    }
    fn int(&self, col: &str) -> Option<i64> {
        self.row.get::<_, Option<i64>>(col).ok().flatten()
    }
    fn num(&self, col: &str) -> f64 {
        self.row.get::<_, Option<f64>>(col).ok().flatten().unwrap_or(0.0)
    }
    fn time(&self, col: &str) -> Option<DateTime<Utc>> {
        self.text(col).as_deref().and_then(import::parse_date)
    }
    /// A time that must be there. A value that is not a time becomes the time of the conversion.
    fn time_or_now(&self, col: &str) -> DateTime<Utc> {
        self.time(col).unwrap_or_else(db::now)
    }
    fn need(&self, col: &str) -> String {
        self.text(col).unwrap_or_default()
    }
}

/// Reads all rows of a table. A table that an older version did not have is empty.
fn rows<T>(old: &Connection, table: &str, rest: &str, f: impl Fn(Old) -> T) -> Result<Vec<T>> {
    let there: bool = old.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = ?1)", [table], |r| r.get(0))?;
    if !there {
        return Ok(vec![]);
    }
    let mut stmt = old.prepare(&format!("SELECT * FROM {table} {rest}"))?;
    let rows = stmt.query_map([], |row| Ok(f(Old { row })))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Stops if the library of the user has anything in it that the user made. The built-in views and the settings of the
/// UI are there as soon as the user has an account and has run the app once, so they do not count.
async fn check_empty(tx: &mut PgConnection, user: &UserId) -> Result<()> {
    let used: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM documents WHERE user_id = $1) OR EXISTS (SELECT 1 FROM feeds WHERE user_id = $1)
            OR EXISTS (SELECT 1 FROM imports WHERE user_id = $1)",
    )
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    let views: Vec<(String, String)> = sqlx::query_as("SELECT name, query FROM views WHERE user_id = $1").bind(user).fetch_all(tx).await?;
    let own_view = views.iter().any(|(name, query)| !db::BUILT_IN_VIEWS.iter().any(|v| v.0 == name && v.2 == query));
    if used || own_view {
        bail!("This user already has a library. An import from SQLite needs an empty one. Nothing was changed.");
    }
    Ok(())
}

/// Copies everything for one user. The ids of documents, feeds, highlights and views stay as they are, so the same
/// library cannot go to two users. The numbers of imports and jobs move up if other users have some already.
async fn convert(old: &Connection, tx: &mut PgConnection, user: &UserId) -> Result<Copied> {
    copy(old, tx, user).await.map_err(|e| {
        let taken = e
            .chain()
            .filter_map(|c| c.downcast_ref::<sqlx::Error>())
            .any(|c| c.as_database_error().is_some_and(|d| d.is_unique_violation()));
        if taken {
            e.context("This library is in Margin already, for a different user. Nothing was changed.")
        } else {
            e
        }
    })
}

async fn copy(old: &Connection, tx: &mut PgConnection, user: &UserId) -> Result<Copied> {
    // Nothing else must write while the library is copied.
    sqlx::query("LOCK TABLE documents, feeds, views, highlights, imports, jobs, user_settings IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    check_empty(tx, user).await?;
    let (first_import, first_job): (i64, i64) =
        sqlx::query_as("SELECT (SELECT coalesce(max(id), 0) FROM imports), (SELECT coalesce(max(id), 0) FROM jobs)")
            .fetch_one(&mut *tx)
            .await?;
    let mut done = Copied::default();

    for q in rows(old, "imports", "ORDER BY id", |o| {
        sqlx::query("INSERT INTO imports (id, format, filename, created_at, links, feeds, existing, invalid, duplicates, user_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)")
            .bind(o.int("id").map(|id| id + first_import))
            .bind(o.need("format"))
            .bind(o.text("filename"))
            .bind(o.time_or_now("created_at"))
            .bind(o.int("links").unwrap_or(0))
            .bind(o.int("feeds").unwrap_or(0))
            .bind(o.int("existing").unwrap_or(0))
            .bind(o.int("invalid").unwrap_or(0))
            .bind(o.int("duplicates").unwrap_or(0))
            .bind(user)
    })? {
        q.execute(&mut *tx).await.context("imports")?;
        done.imports += 1;
    }

    for q in rows(old, "feeds", "ORDER BY rowid", |o| {
        sqlx::query("INSERT INTO feeds (id, url, title, site_url, folder, last_fetched_at, last_error, created_at, user_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)")
            .bind(o.need("id"))
            .bind(o.need("url"))
            .bind(o.need("title"))
            .bind(o.text("site_url"))
            .bind(o.text("folder"))
            .bind(o.time("last_fetched_at"))
            .bind(o.text("last_error"))
            .bind(o.time_or_now("created_at"))
            .bind(user)
    })? {
        q.execute(&mut *tx).await.context("feeds")?;
        done.feeds += 1;
    }

    // Documents are read one at a time: a large library does not fit in memory.
    // The search text of a PDF is only in the old search index, which cannot find a document by its id quickly.
    let search_rows: HashMap<String, i64> = match rows(old, "docs_fts", "LIMIT 1", |_| ())?.is_empty() {
        true => HashMap::new(),
        false => {
            let mut stmt = old.prepare("SELECT doc_id, rowid FROM docs_fts")?;
            let all = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            all.collect::<rusqlite::Result<_>>()?
        }
    };
    for id in rows(old, "documents", "ORDER BY rowid", |o| o.need("id"))? {
        let mut stmt = old.prepare_cached("SELECT * FROM documents WHERE id = ?1")?;
        let (title, author, file, q) = stmt.query_row([&id], |row| {
            let o = Old { row };
            let (title, author, file) = (o.need("title"), o.text("author"), o.text("file_path"));
            let published = o.text("published_at");
            let q = sqlx::query(
                "INSERT INTO documents (id, url, title, author, site_name, excerpt, image_url, content_html, word_count, category, location,
                    seen, reading_progress, note, feed_id, file_path, published_at, published_time, saved_at, updated_at, last_opened_at,
                    deleted_at, status, error, import_id, user_id, url_key, furthest_progress)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, (SELECT id FROM feeds WHERE id = $15 AND user_id = $26), $16, $17, $18,
                    $19, $20, $21, $22, $23, $24, (SELECT id FROM imports WHERE id = $25 AND user_id = $26), $26, $27, $13)",
            )
            .bind(o.need("id"))
            .bind(o.text("url"))
            .bind(title.clone())
            .bind(author.clone())
            .bind(o.text("site_name"))
            .bind(o.text("excerpt"))
            .bind(o.text("image_url"))
            .bind(o.need("content_html"))
            .bind(o.int("word_count").unwrap_or(0))
            .bind(o.need("category"))
            .bind(o.need("location"))
            .bind(o.int("seen").unwrap_or(0) != 0)
            .bind(o.num("reading_progress"))
            .bind(o.text("note"))
            .bind(o.text("feed_id"))
            .bind(file.clone())
            .bind(published.clone())
            .bind(published.as_deref().and_then(import::parse_date))
            .bind(o.time_or_now("saved_at"))
            .bind(o.time_or_now("updated_at"))
            .bind(o.time("last_opened_at"))
            .bind(o.time("deleted_at"))
            .bind(o.text("status").unwrap_or_else(|| "ready".into()))
            .bind(o.text("error"))
            .bind(o.int("import_id").map(|id| id + first_import))
            .bind(user)
            .bind(o.text("url").map(|url| address::key(&url)));
            Ok((title, author, file, q))
        })?;
        q.execute(&mut *tx).await.with_context(|| format!("document {id}"))?;
        let body = match search_rows.get(&id) {
            Some(rowid) => old.query_row("SELECT body FROM docs_fts WHERE rowid = ?1", [rowid], |row| Ok(Old { row }.need("body")))?,
            None => String::new(),
        };
        db::index_doc(tx, &id, &title, author.as_deref(), &body).await.with_context(|| format!("search text of document {id}"))?;
        done.files.extend(file);
        done.documents += 1;
    }

    for q in rows(old, "doc_tags", "", |o| {
        sqlx::query(
            "INSERT INTO doc_tags (doc_id, name) SELECT id, $2 FROM documents WHERE id = $1 AND user_id = $3 ON CONFLICT DO NOTHING",
        )
        .bind(o.need("doc_id"))
        .bind(db::clean_tag(&o.need("name")))
        .bind(user)
    })? {
        done.tags += q.execute(&mut *tx).await.context("tags")?.rows_affected() as usize;
    }

    for q in rows(old, "highlights", "ORDER BY rowid", |o| {
        let tags: Vec<String> = o.text("tags").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        sqlx::query(
            "INSERT INTO highlights (id, doc_id, text, note, color, tags, start_offset, end_offset, page, created_at, updated_at)
             SELECT $1, id, $3, $4, $5, $6, $7, $8, $9, $10, $11 FROM documents WHERE id = $2 AND user_id = $12",
        )
        .bind(o.need("id"))
        .bind(o.need("doc_id"))
        .bind(o.need("text"))
        .bind(o.text("note"))
        .bind(o.text("color").unwrap_or_else(|| "yellow".into()))
        .bind(tags.into_iter().map(db::clean).collect::<Vec<_>>())
        .bind(o.int("start_offset").unwrap_or(0))
        .bind(o.int("end_offset").unwrap_or(0))
        .bind(o.int("page"))
        .bind(o.time_or_now("created_at"))
        .bind(o.time_or_now("updated_at"))
        .bind(user)
    })? {
        done.highlights += q.execute(&mut *tx).await.context("highlights")?.rows_affected() as usize;
    }

    // The views of the old library take the place of the built-in ones. An old library with no views keeps none,
    // unless it is from before there were views.
    let settings = rows(old, "settings", "", |o| (o.need("key"), o.need("value")))?;
    if settings.iter().any(|(key, _)| key == "views_seeded") {
        sqlx::query("DELETE FROM views WHERE user_id = $1").bind(user).execute(&mut *tx).await?;
        for q in rows(old, "views", "ORDER BY position, created_at", |o| {
            // Home of the old library had a card for some built-in views without this mark.
            let built_in = db::BUILT_IN_VIEWS.iter().any(|v| v.5 && v.0 == o.need("name") && v.2 == o.need("query"));
            sqlx::query(
                "INSERT INTO views (id, name, query, icon, pinned, on_home, show_count, split, sort, position, created_at, user_id)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
            )
            .bind(o.need("id"))
            .bind(o.need("name"))
            .bind(o.need("query"))
            .bind(o.text("icon"))
            .bind(o.int("pinned").unwrap_or(1) != 0)
            .bind(built_in || o.int("on_home").unwrap_or(0) != 0)
            .bind(o.int("show_count").unwrap_or(0) != 0)
            .bind(o.text("split").unwrap_or_else(|| "none".into()))
            .bind(o.text("sort").unwrap_or_else(|| "saved".into()))
            .bind(o.int("position").unwrap_or(0))
            .bind(o.time_or_now("created_at"))
            .bind(user)
        })? {
            q.execute(&mut *tx).await.context("views")?;
            done.views += 1;
        }
    }
    if let Some(client) = settings.iter().find(|(key, _)| key == "client").and_then(|(_, v)| serde_json::from_str::<Value>(v).ok()) {
        db::set_user_setting(tx, user, "client", &client).await.context("settings")?;
    }

    // Jobs that still have to run. The history of finished jobs stays behind.
    for (doc_id, q) in rows(old, "jobs", "WHERE status IN ('queued', 'running') ORDER BY id", |o| {
        let payload: Option<Value> = o.text("payload").and_then(|p| serde_json::from_str(&p).ok());
        let q = sqlx::query(
            "INSERT INTO jobs (id, kind, doc_id, feed_id, priority, status, attempts, error, payload, run_after, created_at, user_id)
             VALUES ($1, $2, $3, $4, $5, 'queued', $6, $7, $8, $9, $10, $11)",
        )
        .bind(o.int("id").map(|id| id + first_job))
        .bind(o.need("kind"))
        .bind(o.text("doc_id"))
        .bind(o.text("feed_id"))
        .bind(o.int("priority").unwrap_or(0))
        .bind(o.int("attempts").unwrap_or(0))
        .bind(o.text("error"))
        .bind(payload)
        .bind(o.time_or_now("run_after"))
        .bind(o.time_or_now("created_at"))
        .bind(user);
        (o.text("doc_id"), q)
    })? {
        q.execute(&mut *tx).await.with_context(|| format!("job for {doc_id:?}"))?;
        done.jobs += 1;
    }
    // The numbers continue after the ones that were copied. This comes before new jobs are added.
    for (table, sql) in [
        ("imports", "SELECT setval(pg_get_serial_sequence('imports', 'id'), max(id)) FROM imports HAVING max(id) IS NOT NULL"),
        ("jobs", "SELECT setval(pg_get_serial_sequence('jobs', 'id'), max(id)) FROM jobs HAVING max(id) IS NOT NULL"),
    ] {
        sqlx::query(sql).execute(&mut *tx).await.with_context(|| format!("numbers of {table}"))?;
    }
    // A document that waits but has no job would wait forever.
    let waiting: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT id, category, title FROM documents d WHERE user_id = $1 AND status = 'processing' AND deleted_at IS NULL
            AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.doc_id = d.id) ORDER BY saved_at, id",
    )
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    for (id, category, title) in waiting {
        let payload = jobs::title_payload(&title);
        jobs::enqueue(tx, user, jobs::JobKind::for_category(&category), &id, Some(&payload), Utc::now()).await?;
        done.jobs += 1;
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdb::TestDb;

    /// A library as the last SQLite version made it (the columns that matter), with a write-ahead log.
    fn old_library(dir: &Path) -> (PathBuf, Connection) {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join("margin.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE imports (id INTEGER PRIMARY KEY AUTOINCREMENT, format TEXT NOT NULL, filename TEXT, created_at TEXT NOT NULL,
                links INTEGER NOT NULL DEFAULT 0, feeds INTEGER NOT NULL DEFAULT 0, existing INTEGER NOT NULL DEFAULT 0,
                invalid INTEGER NOT NULL DEFAULT 0, duplicates INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE feeds (id TEXT PRIMARY KEY, url TEXT NOT NULL UNIQUE, title TEXT NOT NULL, site_url TEXT, folder TEXT,
                last_fetched_at TEXT, last_error TEXT, created_at TEXT NOT NULL);
             CREATE TABLE documents (id TEXT PRIMARY KEY, url TEXT, title TEXT NOT NULL, author TEXT, site_name TEXT, excerpt TEXT,
                image_url TEXT, content_html TEXT NOT NULL DEFAULT '', word_count INTEGER NOT NULL DEFAULT 0,
                category TEXT NOT NULL DEFAULT 'article', location TEXT NOT NULL DEFAULT 'inbox', seen INTEGER NOT NULL DEFAULT 0,
                reading_progress REAL NOT NULL DEFAULT 0, note TEXT, feed_id TEXT, file_path TEXT, published_at TEXT,
                saved_at TEXT NOT NULL, updated_at TEXT NOT NULL, last_opened_at TEXT, deleted_at TEXT,
                status TEXT NOT NULL DEFAULT 'ready', error TEXT, import_id INTEGER);
             CREATE TABLE doc_tags (doc_id TEXT NOT NULL, name TEXT NOT NULL, PRIMARY KEY (doc_id, name));
             CREATE TABLE highlights (id TEXT PRIMARY KEY, doc_id TEXT NOT NULL, text TEXT NOT NULL, note TEXT,
                color TEXT NOT NULL DEFAULT 'yellow', tags TEXT NOT NULL DEFAULT '[]', start_offset INTEGER NOT NULL,
                end_offset INTEGER NOT NULL, page INTEGER, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE views (id TEXT PRIMARY KEY, name TEXT NOT NULL, query TEXT NOT NULL, icon TEXT, pinned INTEGER NOT NULL DEFAULT 1,
                on_home INTEGER NOT NULL DEFAULT 0, show_count INTEGER NOT NULL DEFAULT 0, split TEXT NOT NULL DEFAULT 'none',
                sort TEXT NOT NULL DEFAULT 'saved', position INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL);
             CREATE TABLE jobs (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, doc_id TEXT, feed_id TEXT,
                priority INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL DEFAULT 'queued', attempts INTEGER NOT NULL DEFAULT 0, error TEXT,
                payload TEXT, run_after TEXT NOT NULL, created_at TEXT NOT NULL, started_at TEXT, finished_at TEXT);
             CREATE VIRTUAL TABLE docs_fts USING fts5(doc_id UNINDEXED, title, author, body);

             INSERT INTO imports VALUES (3, 'csv', 'a.csv', '2026-12-21T15:06:01.313Z', 2, 0, 0, 0, 0);
             INSERT INTO feeds VALUES ('f', 'https://f.example.com', 'F', NULL, 'News', '2026-12-22T08:44:20.416Z', NULL, '2026-12-01T00:00:00.000Z');
             INSERT INTO documents (id, url, title, content_html, saved_at, updated_at, published_at, feed_id, seen, category, location)
                VALUES ('item', 'https://f.example.com/1', 'Item', '<p>x</p>', '2026-11-27T00:00:00+00:00', '2026-12-21T13:17:57.372Z',
                    '2026-11-27T00:00:00+00:00', 'f', 1, 'rss', 'feed');
             INSERT INTO documents (id, title, category, file_path, saved_at, updated_at, reading_progress, deleted_at)
                VALUES ('pdf', 'Paper', 'pdf', 'files/pdf.pdf', '2026-12-21T13:43:04.790Z', '2026-12-21T13:57:05.432Z', 0.25, '2026-12-22T00:00:00.001Z');
             INSERT INTO documents (id, url, title, status, saved_at, updated_at, import_id)
                VALUES ('w1', 'https://x.example.com/1', 'Waits', 'processing', '2026-12-21T13:43:04.790Z', '2026-12-21T13:43:04.790Z', 3),
                       ('w2', 'https://x.example.com/2', 'Lost', 'processing', '2026-12-21T13:43:04.790Z', '2026-12-21T13:43:04.790Z', 3);
             INSERT INTO doc_tags VALUES ('pdf', 'science');
             INSERT INTO highlights VALUES ('h', 'pdf', 'words', 'note', 'blue', '[\"x\",\"y\"]', 12, 34, 2, '2026-12-21T13:27:36.439Z', '2026-12-21T13:27:36.439Z');
             INSERT INTO settings VALUES ('views_seeded', '1'), ('client', '{\"fontSize\":19}');
             INSERT INTO views VALUES ('v', 'Mine', 'tag:science', NULL, 0, 1, 1, 'seen', 'oldest', 4, '2026-12-21T13:35:53.447Z');
             INSERT INTO views (id, name, query, created_at) VALUES
                ('q', 'Quick reads', 'feed:false AND words__gt:0 AND words__lt:1200', '2026-12-21T13:35:53.447Z'),
                ('l', 'Long reads', 'words__gt:9000', '2026-12-21T13:35:53.447Z');
             INSERT INTO jobs (id, kind, doc_id, status, priority, attempts, payload, run_after, created_at)
                VALUES (8, 'fetch_article', 'item', 'done', 0, 1, NULL, '2026-12-21T14:13:04.761Z', '2026-12-21T14:13:04.761Z'),
                       (9, 'fetch_article', 'w1', 'running', 10, 1, '{\"title\":\"Waits\"}', '2026-12-21T14:13:04.761Z', '2026-12-21T14:13:04.761Z');
             INSERT INTO docs_fts VALUES ('item', 'Item', '', 'x'), ('pdf', 'Paper', '', 'only' || char(0) || ' in the pdf');",
        )
        .unwrap();
        (path, conn)
    }

    #[tokio::test]
    async fn a_sqlite_library_is_copied_and_not_changed() {
        let dir = std::env::temp_dir().join(format!("margin-test-{}", uuid::Uuid::new_v4()));
        // The old connection stays open, as when the old server still runs.
        let (path, writer) = old_library(&dir);
        let before = (std::fs::read(&path).unwrap(), std::fs::read(wal_of(&path)).unwrap());
        assert!(!before.1.is_empty());
        let db = TestDb::new().await;
        db::prepare(&db.pool).await.unwrap();

        let old = open(&path).unwrap();
        let mut tx = db.pool.begin().await.unwrap();
        let owner = find_user(&mut tx, None).await.unwrap();
        assert_eq!(owner, db.owner);
        let done = convert(&old.conn, &mut tx, &owner).await.unwrap();
        tx.commit().await.unwrap();
        drop(old);
        assert_eq!((done.documents, done.tags, done.highlights, done.feeds, done.views, done.imports, done.jobs), (4, 1, 1, 1, 3, 1, 2));
        assert_eq!(done.files, ["files/pdf.pdf"]);
        assert!((std::fs::read(&path).unwrap(), std::fs::read(wal_of(&path)).unwrap()) == before, "the old file must not change");

        for check in [
            "SELECT count(*) FROM documents WHERE id = 'item' AND saved_at = published_time AND published_at = '2026-11-27T00:00:00+00:00' AND seen AND feed_id = 'f'",
            "SELECT count(*) FROM documents WHERE id = 'pdf' AND file_path = 'files/pdf.pdf' AND reading_progress = 0.25 AND furthest_progress = 0.25 AND deleted_at = '2026-12-22T00:00:00.001Z' AND NOT seen",
            "SELECT count(*) FROM highlights WHERE id = 'h' AND start_offset = 12 AND end_offset = 34 AND page = 2 AND tags = ARRAY['x', 'y'] AND color = 'blue'",
            "SELECT count(*) FROM views WHERE id = 'v' AND NOT pinned AND on_home AND show_count AND split = 'seen' AND sort = 'oldest' AND position = 4",
            // Quick reads was a card of its own on Home. The other view has a query of the user.
            "SELECT count(*) FROM views WHERE id = 'q' AND on_home",
            "SELECT count(*) FROM views WHERE id = 'l' AND NOT on_home",
            "SELECT count(*) FROM user_settings WHERE user_id = owner() AND key = 'client' AND value = '{\"fontSize\": 19}'",
            // The search text of a PDF comes from the old search index.
            "SELECT count(*) FROM document_search WHERE doc_id = 'pdf' AND tsv @@ to_tsquery('simple', 'paper & only & pdf')",
            "SELECT count(*) FROM jobs WHERE id = 9 AND doc_id = 'w1' AND status = 'queued' AND priority = 10 AND attempts = 1",
            // The document that waited with no job has one now, with a number that is free.
            "SELECT count(*) FROM jobs WHERE id = 10 AND doc_id = 'w2' AND status = 'queued'",
        ] {
            let n: i64 = sqlx::query_scalar(check).fetch_one(&db.pool).await.unwrap();
            assert_eq!(n, 1, "{check}");
        }
        db.run("INSERT INTO imports (user_id, format, created_at) VALUES (owner(), 'csv', now())").await;
        assert_eq!(db.count("SELECT max(id) FROM imports").await, 4);

        // A second time the library is not empty.
        let old = open(&path).unwrap();
        let mut tx = db.pool.begin().await.unwrap();
        let err = convert(&old.conn, &mut tx, &db.owner).await.unwrap_err().to_string();
        assert!(err.contains("already has a library"), "{err}");
        drop(tx);
        // Another user has an empty library, but these documents belong to the owner.
        let other = db.user("other").await;
        let mut tx = db.pool.begin().await.unwrap();
        assert!(find_user(&mut tx, None).await.unwrap_err().to_string().contains("--user"));
        assert!(find_user(&mut tx, Some("nobody@example.com")).await.is_err());
        assert_eq!(find_user(&mut tx, Some(" Other@example.com")).await.unwrap(), other);
        let err = convert(&old.conn, &mut tx, &other).await.unwrap_err().to_string();
        assert!(err.contains("different user"), "{err}");
        drop((tx, old));
        // A different library goes beside the one of the owner. Its numbers of imports and jobs are new.
        for table in ["documents", "feeds", "highlights", "views"] {
            writer.execute_batch(&format!("UPDATE {table} SET id = 'o-' || id")).unwrap();
        }
        writer.execute_batch("UPDATE documents SET feed_id = 'o-' || feed_id; UPDATE highlights SET doc_id = 'o-' || doc_id; UPDATE doc_tags SET doc_id = 'o-' || doc_id;
            UPDATE jobs SET doc_id = 'o-' || doc_id; DELETE FROM docs_fts;").unwrap();
        let old = open(&path).unwrap();
        let mut tx = db.pool.begin().await.unwrap();
        let done = convert(&old.conn, &mut tx, &other).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!((done.documents, done.tags, done.highlights, done.feeds, done.views, done.imports, done.jobs), (4, 1, 1, 1, 3, 1, 2));
        assert_eq!(db.count("SELECT count(*) FROM documents d JOIN imports i ON i.id = d.import_id WHERE d.user_id = 'other' AND i.user_id = 'other' AND i.id = 7").await, 2);
        for table in ["documents", "feeds", "views", "jobs"] {
            let n: Vec<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table} GROUP BY user_id")))
                .fetch_all(&db.pool)
                .await
                .unwrap();
            assert!(n.len() == 2 && n[0] == n[1], "{table}");
        }
        drop((old, writer));

        // Without a write-ahead log no file is made beside the original.
        assert!(!wal_of(&path).exists());
        let old = open(&path).unwrap();
        assert!(old.copy.is_none());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        drop(old);
        std::fs::write(dir.join("other.db"), "not a database").unwrap();
        assert!(open(&dir.join("other.db")).is_err());
        assert!(open(&dir.join("nothing.db")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A read-only folder, such as a Docker mount, with a write-ahead log in it.
    #[cfg(unix)]
    #[test]
    fn a_library_in_a_read_only_folder_is_read_from_a_copy() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("margin-test-{}", uuid::Uuid::new_v4()));
        let (path, writer) = old_library(&dir);
        let ro = dir.join("ro");
        std::fs::create_dir(&ro).unwrap();
        std::fs::copy(&path, ro.join("margin.db")).unwrap();
        std::fs::copy(wal_of(&path), ro.join("margin.db-wal")).unwrap();
        drop(writer);
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
        let old = open(&ro.join("margin.db")).unwrap();
        let copy = old.copy.clone();
        assert_eq!(old.conn.query_row("SELECT count(*) FROM documents", [], |r| r.get::<_, i64>(0)).unwrap(), 4);
        drop(old);
        if let Some(copy) = copy {
            assert!(!copy.exists());
        }
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_command_line() {
        let args = |a: &[&str]| arguments(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>()).ok();
        assert_eq!(args(&["a.db"]), Some(("a.db".into(), None)));
        assert_eq!(args(&["a.db", "--user", "me@x"]), Some(("a.db".into(), Some("me@x".into()))));
        assert_eq!(args(&["--user", "me@x", "a.db"]), Some(("a.db".into(), Some("me@x".into()))));
        for bad in [&[][..], &["--user", "me@x"], &["a.db", "--user"], &["a.db", "b.db"], &["a.db", "--force"]] {
            assert_eq!(args(bad), None, "{bad:?}");
        }
    }
}
