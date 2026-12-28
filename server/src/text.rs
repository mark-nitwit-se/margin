//! The one way to give a document another text.
//!
//! A text has company: the search index, the number of words, the place of the reader, what a job said about it, and where it came from.
//! `replace` takes all of that along. What a caller wants to be different has a name in `NewText`, so that it cannot be forgotten.
//!
//! The text view of a PDF is the one text that does not come through here. See `store_reflow` in jobs/pdf.rs.

use crate::auth::UserId;
use crate::parser::SafeHtml;
use crate::{db, import};
use sqlx::{AssertSqlSafe, PgConnection};

pub struct NewText {
    pub html: SafeHtml,
    /// The same without HTML, for the search and the number of words.
    pub text: String,
    /// An API token sent this text.
    pub from_token: bool,
    pub read_from: ReadFrom,
    pub progress: Progress,
    pub becomes: Becomes,
    pub metadata: Metadata,
}

/// `read_from` of the document: the address that the text came from, if that is not the address of the document.
pub enum ReadFrom {
    /// The caller has set it for this text.
    Keep,
    /// This text is from the address of the document.
    Clear,
}

/// Both places of the reader. They are fractions of the length of the text.
pub enum Progress {
    /// Only for the first text of a document. A place that is there already came with an import, which has it from another reader.
    Keep,
    /// The places in the old text say nothing about this one.
    Reset,
}

/// What else changes with the text.
pub enum Becomes {
    /// The document waited for this text, and can be read now.
    Ready,
    /// The full page has replaced the text of the feed (`full_text` is `done`). The document was ready before.
    FullArticle,
    /// Nothing. The caller goes on with the document.
    Unchanged,
}

/// What was found together with the text. A column that the user edited stays as it is, whatever is here.
#[derive(Default)]
pub struct Metadata {
    pub title: Found,
    pub author: Found,
    pub site_name: Found,
    pub excerpt: Found,
    pub image_url: Found,
    /// Sets `published_time` too.
    pub published_at: Found,
}

/// What a column of the metadata gets.
#[derive(Default)]
pub enum Found {
    /// The column stays.
    #[default]
    Leave,
    /// This, also if it is nothing.
    Set(Option<String>),
    /// This, but the old value stays if nothing was found.
    OrOld(Option<String>),
    /// This, but only if the column is empty.
    IfEmpty(Option<String>),
}

/// Puts a new text in the place of the text of a document, and everything that belongs to it. The document must be locked, and exist. The
/// images of the new text are left to the caller (`jobs::enqueue_images_of_new_text`), after this.
pub async fn replace(conn: &mut PgConnection, user: &UserId, id: &str, new: NewText) -> sqlx::Result<()> {
    let NewText { html, text, from_token, read_from, progress, becomes, metadata } = new;
    let text = db::clean(text);
    let published_time = match &metadata.published_at {
        Found::Set(at) => Some(at.as_deref().and_then(|at| import::parse_date(&db::clean(at)))),
        _ => None,
    };
    let mut set = vec![];
    let mut values = vec![];
    for (column, found) in [
        ("title", metadata.title),
        ("author", metadata.author),
        ("site_name", metadata.site_name),
        ("excerpt", metadata.excerpt),
        ("image_url", metadata.image_url),
        ("published_at", metadata.published_at),
    ] {
        // The first of these values is $10.
        let n = 10 + values.len();
        let (value, sql) = match found {
            Found::Leave => continue,
            Found::Set(value) => (value, format!("${n}")),
            Found::OrOld(value) => (value, format!("coalesce(${n}, {column})")),
            Found::IfEmpty(value) => (value, format!("coalesce({column}, ${n})")),
        };
        set.push(db::unless_edited(column, &sql));
        values.push(value.map(db::clean));
    }
    set.extend(match progress {
        Progress::Keep => None,
        Progress::Reset => Some("reading_progress = 0, furthest_progress = 0".to_string()),
    });
    set.extend(match becomes {
        Becomes::Ready => Some("status = 'ready', error = NULL".to_string()),
        Becomes::FullArticle => Some("full_text = 'done'".to_string()),
        Becomes::Unchanged => None,
    });
    set.push(
        "content_html = $1, word_count = $2, from_token = $3, updated_at = $4, organized_at = NULL, organize_version = NULL,
            read_from = CASE WHEN $5 THEN read_from END, read_from_key = CASE WHEN $5 THEN read_from_key END,
            published_time = CASE WHEN $6 AND 'published_at' != ALL (edited_fields) THEN $7 ELSE published_time END"
            .to_string(),
    );
    // One statement, so that the document gets one new number for the sync.
    let sql = format!("UPDATE documents SET {} WHERE id = $8 AND user_id = $9 RETURNING title, author", set.join(", "));
    let mut query = sqlx::query_as(AssertSqlSafe(sql))
        .bind(html.as_str())
        .bind(text.split_whitespace().count() as i64)
        .bind(from_token)
        .bind(db::now())
        .bind(matches!(read_from, ReadFrom::Keep))
        .bind(published_time.is_some())
        .bind(published_time.flatten())
        .bind(id)
        .bind(user);
    for value in values {
        query = query.bind(value);
    }
    let (title, author): (String, Option<String>) = query.fetch_one(&mut *conn).await?;
    db::index_doc(conn, id, &title, author.as_deref(), &text).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;
    use crate::testdb::TestDb;

    /// A text with everything reset and nothing found.
    fn new() -> NewText {
        NewText {
            html: parser::sanitize("<p>two\0 words</p>"),
            text: "two\0 words".into(),
            from_token: false,
            read_from: ReadFrom::Clear,
            progress: Progress::Reset,
            becomes: Becomes::Unchanged,
            metadata: Metadata::default(),
        }
    }

    async fn db() -> TestDb {
        let db = TestDb::new().await;
        db.run(
            "INSERT INTO documents (user_id, id, title, author, site_name, excerpt, image_url, content_html, word_count, status, error, full_text, from_token,
                read_from, read_from_key, reading_progress, furthest_progress, organized_at, organize_version, edited_fields, published_at, published_time, saved_at, updated_at)
             VALUES (owner(), 'd', 'Old title', NULL, 'Mine', 'old', 'https://old.example.com/1.png', '<p>old</p>', 9, 'failed', 'why', 'pending', TRUE,
                'https://a.example.com', 'a', 0.5, 0.6, now(), 1, '{site_name}', '2020', '2020-01-01', '2026-01-01', '2026-01-01')",
        )
        .await;
        db
    }

    async fn is(db: &TestDb, sql: &'static str) {
        assert_eq!(db.count(sql).await, 1, "{sql}");
    }

    #[tokio::test]
    async fn a_new_text_takes_its_company_along() {
        let db = db().await;
        replace(&mut db.pool.acquire().await.unwrap(), &db.owner, "d", new()).await.unwrap();
        // The NUL character cannot be stored.
        is(&db, "SELECT count(*) FROM documents WHERE strpos(content_html, 'words</p>') > 0 AND word_count = 2 AND NOT from_token AND updated_at > '2026-01-01'").await;
        is(&db, "SELECT count(*) FROM document_search WHERE doc_id = 'd' AND body = 'two words' AND tsv @@ plainto_tsquery('simple', 'old title')").await;
        is(&db, "SELECT count(*) FROM documents WHERE reading_progress = 0 AND furthest_progress = 0 AND organized_at IS NULL AND organize_version IS NULL AND read_from IS NULL AND read_from_key IS NULL").await;
        // What nobody asked for stays.
        is(&db, "SELECT count(*) FROM documents WHERE title = 'Old title' AND author IS NULL AND site_name = 'Mine' AND excerpt = 'old' AND image_url LIKE '%old%' AND published_at = '2020' AND published_time = '2020-01-01' AND status = 'failed' AND error = 'why' AND full_text = 'pending'").await;
    }

    #[tokio::test]
    async fn what_a_caller_asks_for() {
        let db = db().await;
        let some = |text: &str| Some(text.to_string());
        let text = NewText {
            from_token: true,
            read_from: ReadFrom::Keep,
            progress: Progress::Keep,
            becomes: Becomes::Ready,
            metadata: Metadata {
                title: Found::Set(some("New\0 title")),
                author: Found::IfEmpty(some("Ann")),
                site_name: Found::Set(some("Theirs")),
                excerpt: Found::Set(None),
                image_url: Found::OrOld(None),
                published_at: Found::Set(some("2024-05-06T07:08:09\0Z")),
            },
            ..new()
        };
        replace(&mut db.pool.acquire().await.unwrap(), &db.owner, "d", text).await.unwrap();
        is(&db, "SELECT count(*) FROM documents WHERE from_token AND read_from IS NOT NULL AND read_from_key = 'a' AND reading_progress = 0.5 AND furthest_progress = 0.6 AND status = 'ready' AND error IS NULL AND full_text = 'pending' AND organized_at IS NULL").await;
        // The user edited the name of the site.
        is(&db, "SELECT count(*) FROM documents WHERE title = 'New title' AND author = 'Ann' AND site_name = 'Mine' AND excerpt IS NULL AND image_url LIKE '%old%' AND published_at LIKE '2024%' AND published_time = '2024-05-06T07:08:09Z'").await;
        is(&db, "SELECT count(*) FROM document_search WHERE doc_id = 'd' AND tsv @@ plainto_tsquery('simple', 'new title ann')").await;

        let text = NewText {
            becomes: Becomes::FullArticle,
            metadata: Metadata {
                author: Found::IfEmpty(some("Ben")),
                image_url: Found::OrOld(some("https://new.example.com")),
                ..Default::default()
            },
            ..new()
        };
        replace(&mut db.pool.acquire().await.unwrap(), &db.owner, "d", text).await.unwrap();
        is(
            &db,
            "SELECT count(*) FROM documents WHERE author = 'Ann' AND image_url LIKE '%new%' AND full_text = 'done' AND status = 'ready'",
        )
        .await;
    }
}
