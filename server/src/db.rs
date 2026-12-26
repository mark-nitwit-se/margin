use anyhow::Result;
use rusqlite::Connection;
use std::path::Path;

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS feeds (
    id TEXT PRIMARY KEY,
    url TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    site_url TEXT,
    folder TEXT,
    last_fetched_at TEXT,
    last_error TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS documents (
    id TEXT PRIMARY KEY,
    url TEXT,
    title TEXT NOT NULL,
    author TEXT,
    site_name TEXT,
    excerpt TEXT,
    image_url TEXT,
    content_html TEXT NOT NULL DEFAULT '',
    word_count INTEGER NOT NULL DEFAULT 0,
    category TEXT NOT NULL DEFAULT 'article',
    location TEXT NOT NULL DEFAULT 'inbox',
    seen INTEGER NOT NULL DEFAULT 0,
    reading_progress REAL NOT NULL DEFAULT 0,
    note TEXT,
    feed_id TEXT REFERENCES feeds(id) ON DELETE SET NULL,
    file_path TEXT,
    published_at TEXT,
    saved_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    last_opened_at TEXT,
    deleted_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_documents_location ON documents(location, saved_at);
CREATE INDEX IF NOT EXISTS idx_documents_url ON documents(url);

CREATE TABLE IF NOT EXISTS doc_tags (
    doc_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    PRIMARY KEY (doc_id, name)
);

CREATE TABLE IF NOT EXISTS highlights (
    id TEXT PRIMARY KEY,
    doc_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    text TEXT NOT NULL,
    note TEXT,
    color TEXT NOT NULL DEFAULT 'yellow',
    tags TEXT NOT NULL DEFAULT '[]',
    start_offset INTEGER NOT NULL,
    end_offset INTEGER NOT NULL,
    page INTEGER,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_highlights_doc ON highlights(doc_id, start_offset);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS views (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    query TEXT NOT NULL,
    icon TEXT,
    pinned INTEGER NOT NULL DEFAULT 1,
    on_home INTEGER NOT NULL DEFAULT 0,
    show_count INTEGER NOT NULL DEFAULT 0,
    split TEXT NOT NULL DEFAULT 'none',
    sort TEXT NOT NULL DEFAULT 'saved',
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);

CREATE VIRTUAL TABLE IF NOT EXISTS docs_fts USING fts5(doc_id UNINDEXED, title, author, body);
"#;

pub fn open(data_dir: &Path) -> Result<Connection> {
    std::fs::create_dir_all(data_dir.join("files"))?;
    let conn = Connection::open(data_dir.join("margin.db"))?;
    conn.execute_batch(SCHEMA)?;
    migrate(&conn)?;
    seed_views(&conn)?;
    Ok(conn)
}

/// Brings databases made by older versions up to the current schema.
fn migrate(conn: &Connection) -> Result<()> {
    if !has_column(conn, "highlights", "page")? {
        conn.execute("ALTER TABLE highlights ADD COLUMN page INTEGER", [])?;
    }
    Ok(())
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = stmt.query_map([], |r| r.get::<_, String>(1))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(names.iter().any(|n| n == column))
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn index_doc(conn: &Connection, id: &str, title: &str, author: Option<&str>, body: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM docs_fts WHERE doc_id = ?1", [id])?;
    conn.execute(
        "INSERT INTO docs_fts (doc_id, title, author, body) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![id, title, author.unwrap_or(""), body],
    )?;
    Ok(())
}

/// The built-in views are ordinary filtered views. A new database starts with them.
fn seed_views(conn: &Connection) -> Result<()> {
    let seeded: bool = conn
        .query_row("SELECT 1 FROM settings WHERE key = 'views_seeded'", [], |_| Ok(true))
        .unwrap_or(false);
    if seeded {
        return Ok(());
    }
    // name, icon, query, sort, pinned
    let views = [
        ("Quick reads", "☕", "feed:false AND words__gt:0 AND words__lt:1200", "saved", 1),
        ("Long reads", "📚", "feed:false AND words__gt:4000", "saved", 1),
        ("Continue reading", "📖", "feed:false AND progress__gt:0 AND progress__lt:98", "opened", 0),
        ("Recently highlighted", "🖍️", "highlights__gt:0", "updated", 0),
    ];
    for (i, (name, icon, query, sort, pinned)) in views.iter().enumerate() {
        conn.execute(
            "INSERT INTO views (id, name, query, icon, pinned, sort, position, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![uuid::Uuid::new_v4().to_string(), name, query, icon, pinned, sort, i as i64, now()],
        )?;
    }
    conn.execute("INSERT INTO settings (key, value) VALUES ('views_seeded', '1')", [])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_adds_page_to_an_old_highlights_table() {
        let dir = std::env::temp_dir().join(format!("margin-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        {
            // The highlights table as older versions made it, without `page`.
            let conn = Connection::open(dir.join("margin.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE highlights (id TEXT PRIMARY KEY, doc_id TEXT NOT NULL, text TEXT NOT NULL, note TEXT,
                    color TEXT NOT NULL DEFAULT 'yellow', tags TEXT NOT NULL DEFAULT '[]', start_offset INTEGER NOT NULL,
                    end_offset INTEGER NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);",
            )
            .unwrap();
        }
        let conn = open(&dir).unwrap();
        assert!(has_column(&conn, "highlights", "page").unwrap());
        // Opening again must not try to add the column a second time.
        drop(conn);
        let conn = open(&dir).unwrap();
        assert!(has_column(&conn, "highlights", "page").unwrap());
        std::fs::remove_dir_all(&dir).ok();
    }
}
