//! The jobs `fetch_article` and `read_html`: they find the article in a page from the web, or in one that a client sent, and store it.

use super::become_pdf::{download, store_fetched_pdf};
use super::queue::{complete, enqueue_images_of_new_text};
use super::{change_with_result, live_doc, lock_title, Job, Outcome};
use crate::fetch::classify_fetch_error;
use crate::{address, archive, db, fetch, hackernews, import, net, parser, AppState};
use chrono::Utc;
use sqlx::{AssertSqlSafe, PgConnection, Row};
use std::sync::Arc;

/// An article that was found in a page.
pub struct Article {
    /// The address of the page: the one that answered, or the one that a client sent it under.
    page_url: String,
    pub parsed: parser::Parsed,
    /// The address of the original, if the page is a copy in a web archive.
    original: Option<String>,
}

/// What was at an address.
pub enum Read {
    Page(Article),
    /// Only its first bytes are here.
    Pdf(fetch::PdfAnswer),
}

/// How a job ends after this error of a fetch.
pub(super) fn fetch_failed(url: &str, e: &anyhow::Error) -> Outcome {
    tracing::debug!("fetch {url}: {e:#}");
    let (msg, retry) = classify_fetch_error(e);
    if retry {
        Outcome::Retry(msg)
    } else {
        Outcome::Fail(msg)
    }
}

/// Fetches a page and finds the article in it, or the start of a PDF. The error says how the job ends.
pub async fn read_page(state: &AppState, url: &str) -> Result<Read, Outcome> {
    // A thread is read from its beginning, also if the link goes to its second page.
    let first = hackernews::first_page(url);
    let fetched = fetch::fetch(&state.http, first.as_deref().unwrap_or(url)).await.map_err(|e| fetch_failed(url, &e))?;
    let html = match fetched.body {
        fetch::Body::Pdf(pdf) => return Ok(Read::Pdf(pdf)),
        fetch::Body::Html(html) => html,
    };
    match find_article(Some(&state.http), html, fetched.url).await {
        Ok(article) => Ok(Read::Page(article)),
        Err(NoArticle::ArchiveClosed) => Err(Outcome::Fail(ARCHIVE_CLOSED.into())),
        Err(NoArticle::Broken(e)) => {
            tracing::warn!("could not parse {url}: {e}");
            Err(no_article())
        }
    }
}

fn no_article() -> Outcome {
    Outcome::Fail("Margin could not find an article on this page.".into())
}

/// For a page that the server fetched.
const ARCHIVE_CLOSED: &str =
    "Margin could not get the archived page. The archive may have asked for a captcha. Open the page in your browser and save it from there.";
/// For a page that a client sent.
const SENT_WITHOUT_COPY: &str =
    "This page of the archive has no archived article in it. If it showed a captcha, pass it in your browser and save the page again.";

/// Why there is no article in a page.
enum NoArticle {
    /// A page of archive.today without an archived page in it.
    ArchiveClosed,
    /// Something went wrong. The text is for the log.
    Broken(String),
}

/// Finds the article in a page. `url` is the address of the page, and the base of its relative addresses. With `http` the server fetched
/// the page itself. Then the other pages of a long discussion are fetched too. A page that an archive gives in the place of a copy, such
/// as a captcha, is an error, also if a client sent it: a document that failed is filled in by the next page that is sent, and one with
/// the captcha as its text would keep that.
async fn find_article(http: Option<&net::Fetcher>, html: String, url: String) -> Result<Article, NoArticle> {
    let html = Arc::new(html);
    if let Some(parsed) = hackernews::read(http, &url, html.clone()).await {
        return Ok(Article { page_url: url, parsed, original: None });
    }
    // Article extraction is CPU work. It runs off the async threads.
    let work = tokio::task::spawn_blocking(move || match archive::read(&html, &url) {
        archive::Page::Copy { original, html } => parser::parse_article(&html, &original).map(|mut parsed| {
            // The parser gives the address as the title of a page that has none.
            if parsed.title == original {
                parsed.title.clear();
            }
            Some(Article { page_url: url, parsed, original: Some(original) })
        }),
        archive::Page::Closed => Ok(None),
        archive::Page::Other => parser::parse_article(&html, &url).map(|parsed| Some(Article { page_url: url, parsed, original: None })),
    });
    match work.await {
        Ok(Ok(Some(article))) => Ok(article),
        Ok(Ok(None)) => Err(NoArticle::ArchiveClosed),
        Ok(Err(e)) => Err(NoArticle::Broken(format!("{e:#}"))),
        Err(e) => Err(NoArticle::Broken(format!("the article parser failed: {e}"))),
    }
}

pub(super) async fn fetch_article(state: &AppState, job: &Job) -> Outcome {
    let url = match live_doc(state, job.doc()).await {
        Ok(Some((url, _))) => url,
        Ok(None) => return Outcome::Done(Some("the document was deleted".into())),
        Err(e) => return Outcome::Retry(format!("Margin could not read its database ({e}).")),
    };
    let Some(url) = url else { return Outcome::Fail("This document has no address.".into()) };

    let stored = match read_page(state, &url).await {
        Ok(Read::Page(article)) => store_article(state, job, &url, article, false).await,
        Ok(Read::Pdf(pdf)) => match download(state, pdf).await {
            Ok(file) => store_fetched_pdf(state, job, &url, &file).await,
            Err(e) => return fetch_failed(&url, &e),
        },
        Err(outcome) => return outcome,
    };
    stored_or_retry(stored)
}

/// The whole discussion of an item page of Hacker News, with the address that answered. Nothing if this is the address of another page,
/// or if the site does not give the discussion now, for whatever reason: a page that says to slow down is no discussion either.
async fn fetch_discussion(state: &AppState, job: &Job, url: &str) -> Option<Article> {
    let first = hackernews::first_page(url)?;
    let found = match fetch::fetch(&state.http, &first).await {
        Ok(fetch::Fetched { url, body: fetch::Body::Html(html) }) => {
            hackernews::read(Some(&state.http), &url, Arc::new(html)).await.map(|parsed| Article { page_url: url, parsed, original: None })
        }
        Ok(_) => None,
        // Without the address, as below.
        Err(e) => {
            tracing::warn!("the discussion of {} could not be fetched: {}", job.doc(), classify_fetch_error(&e).0);
            return None;
        }
    };
    if found.is_none() {
        tracing::warn!("the site did not give the discussion of {}", job.doc());
    }
    found
}

/// The same as `fetch_article`, with the HTML that the client sent in the place of a request to the site. Only a discussion on Hacker
/// News comes from the site if it can, because the client has one page of it.
pub(super) async fn read_html(state: &AppState, job: &Job) -> Outcome {
    let work = async {
        let Some((url, _)) = live_doc(state, job.doc()).await? else { return Ok(None) };
        let html: Option<String> =
            sqlx::query_scalar("SELECT s.html FROM supplied_html s JOIN jobs j ON j.id = s.job_id WHERE j.id = $1 AND j.user_id = $2")
                .bind(job.id)
                .bind(&job.user_id)
                .fetch_optional(&state.db)
                .await?;
        Ok::<_, sqlx::Error>(Some((url, html)))
    };
    let (url, html) = match work.await {
        Ok(Some((Some(url), Some(html)))) => (url, html),
        Ok(Some((None, _))) => return Outcome::Fail("This document has no address.".into()),
        Ok(Some((_, None))) => return Outcome::Fail("The page that was sent to Margin is gone.".into()),
        Ok(None) => return Outcome::Done(Some("the document was deleted".into())),
        Err(e) => return Outcome::Retry(format!("Margin could not read its database ({e}).")),
    };
    // The one thing that this job asks a site for. The address has the host and the path of the site and the id of the item, and nothing
    // from the HTML. If the site does not give the discussion, the page that was sent is good enough, so there is no later attempt. Each
    // run of the job asks once: one that has the discussion and cannot store it runs again, and asks again, as `fetch_article` does.
    if let Some(article) = fetch_discussion(state, job, &url).await {
        // This text is from the site, whoever sent the page.
        return stored_or_retry(store_article(state, job, &url, article, false).await);
    }
    // It came as text, so the bytes of the file are lost. "Try again" fetches the address, and that can give a PDF.
    if fetch::is_binary(html.as_bytes()) {
        return Outcome::Fail(
            "What was sent to Margin is a file and not a web page. Try again to let Margin fetch the address itself.".into(),
        );
    }
    // Nothing is fetched from here on, so a discussion that the site did not give has only the page that was sent.
    // `url` is where the page is from, because only a document that failed is read again, and one with `read_from` never fails:
    // `store_article` sets that together with `ready`, and the jobs that can come later do not change the status. Code that changes this must
    // read the page under `coalesce(read_from, url)`, here and in `store_article`. Else the images of a page from a token would be asked
    // for on the site of the original.
    let article = match find_article(None, html, url.clone()).await {
        Ok(article) => article,
        Err(NoArticle::ArchiveClosed) => return Outcome::Fail(SENT_WITHOUT_COPY.into()),
        Err(NoArticle::Broken(e)) => {
            // Without the address: this page can be behind a login, and its address can have a token in it.
            tracing::warn!("could not parse the supplied page of {}: {e}", job.doc());
            return no_article();
        }
    };
    stored_or_retry(store_article(state, job, &url, article, job.sent_by_token()).await)
}

/// How a job ends after its page was stored, or not.
fn stored_or_retry(stored: sqlx::Result<Option<String>>) -> Outcome {
    match stored {
        Ok(note) => Outcome::Done(note),
        Err(e) => Outcome::Retry(format!("Margin could not store the page ({e}).")),
    }
}

/// Stores a page. The job is done in the same transaction, so a page that is stored is never read again. `from_token`: an API token
/// sent this text.
///
/// `url` is the address of the document. If that is one of a web archive, the document gets the address of the original here
/// (`take_original`), and `url` becomes the address that the text was read from. If the original is in the library and failed, that
/// document gets the text (`failed_original`), and the one of the job is deleted.
async fn store_article(state: &AppState, job: &Job, url: &str, article: Article, from_token: bool) -> sqlx::Result<Option<String>> {
    let Article { page_url, parsed, original } = article;
    let mut tx = change_with_result(state, job).await?;
    // Before the document is locked, as a save does it.
    if original.is_some() {
        db::lock(&mut tx, db::Lock::AddLinks, &job.user_id).await?;
    }
    let Some(title) = lock_title(&mut tx, job.doc()).await? else { return Ok(Some("the document was deleted".into())) };
    // The parser gives the address as the title of a page that has none.
    let page_title = if parsed.title == page_url { String::new() } else { db::clean(parsed.title) };
    let original = original.map(|found| db::clean(archive::original_of(url, &found)));
    let filled = match &original {
        Some(original) => failed_original(&mut tx, job, url, original).await?,
        None => None,
    };
    let swapped = match &original {
        Some(original) if filled.is_none() => take_original(&mut tx, job, url, original).await?,
        _ => false,
    };
    // The document that gets the text.
    let doc = filled.as_ref().map_or(job.doc(), |to| &to.id);
    let title = if let Some(to) = &filled {
        fill_original(&mut tx, job, url, to).await?;
        // As if the client had sent the page of the original (`enqueue_supplied` in save.rs). `title` is the one from the client, if any.
        let first = if to.imported { Some(to.title.clone()) } else { job.first_title() };
        let found = article_title(&to.title, &to.url, first.as_deref(), &page_title);
        if found == to.url && title != url {
            title
        } else {
            found
        }
    } else {
        let found = article_title(&title, url, job.first_title().as_deref(), &page_title);
        // A page without a title still has its address there.
        match original {
            Some(original) if swapped && found == url => original,
            _ => found,
        }
    };
    let published = parsed.published_at.map(db::clean);
    let image = parsed.image_url.map(db::clean);
    let metadata = [
        ("title", "$1"),
        ("author", "$2"),
        ("site_name", "$3"),
        ("excerpt", "$4"),
        ("image_url", "coalesce($5, image_url)"),
        ("published_at", "$6"),
    ];
    let metadata = metadata.map(|(column, value)| db::unless_edited(column, value)).join(", ");
    let sql = format!(
        "UPDATE documents SET {metadata}, published_time = CASE WHEN 'published_at' = ANY (edited_fields) THEN published_time ELSE $7 END,
            content_html = $8, from_token = $12, read_from = CASE WHEN $13 THEN read_from END, read_from_key = CASE WHEN $13 THEN read_from_key END,
            word_count = $9, status = 'ready', error = NULL, updated_at = $10,
            organized_at = NULL, organize_version = NULL
         WHERE id = $11 RETURNING title, author"
    );
    let (title, author): (String, Option<String>) = sqlx::query_as(AssertSqlSafe(sql))
        .bind(&title)
        .bind(parsed.author.map(db::clean))
        .bind(parsed.site_name.map(db::clean))
        .bind(parsed.excerpt.map(db::clean))
        .bind(image)
        .bind(&published)
        .bind(published.as_deref().and_then(import::parse_date))
        .bind(db::clean(parsed.content_html))
        .bind(parsed.word_count)
        .bind(db::now())
        .bind(doc)
        .bind(from_token)
        .bind(swapped || filled.is_some())
        .fetch_one(&mut *tx)
        .await?;
    db::index_doc(&mut tx, doc, &title, author.as_deref(), &db::clean(parsed.content_text)).await?;
    // The worker sees the job by itself: it looks at the queue after each job. An earlier job for the images can be there only if the
    // document had another text, and then it does not count. Copies of the images of that text stay in `document_images` and count for
    // `images::MAX_TOTAL`. `full_text::replace` deletes them, because there it happens all the time.
    enqueue_images_of_new_text(&mut tx, &job.user_id, doc, job.image_priority(), Utc::now()).await?;
    if filled.is_some() {
        // This job and its HTML go with the document. The worker then finds no row to end, which is no error (`complete`).
        sqlx::query("DELETE FROM documents WHERE id = $1 AND user_id = $2").bind(job.doc()).bind(&job.user_id).execute(&mut *tx).await?;
    } else {
        complete(&mut tx, job.id, None, Utc::now()).await?;
    }
    tx.commit().await?;
    Ok(None)
}

/// A document that failed, and gets the text of its copy in a web archive.
#[derive(sqlx::FromRow)]
struct FailedOriginal {
    id: String,
    title: String,
    /// As it was saved.
    url: String,
    /// Its title is from an import, so it is provisional.
    imported: bool,
}

/// The document of the original, if the text of the archived copy that this job read under `url` belongs in there: the one that a save
/// of the original would take, if such a save would read it again (`save_page` in save.rs has the same rule). The document of the job is
/// deleted after that, so it must have nothing of the user. The transaction must have the lock `AddLinks`, and the document of the job
/// must be locked. This one is locked here.
async fn failed_original(conn: &mut PgConnection, job: &Job, url: &str, original: &str) -> sqlx::Result<Option<FailedOriginal>> {
    if !archive::is_archive(url) {
        return Ok(None);
    }
    // Its tags and its location go with the text (`fill_original`).
    let empty: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM documents d WHERE d.id = $1 AND d.user_id = $2 AND d.url = $3 AND d.deleted_at IS NULL
            AND d.category = 'article' AND d.feed_id IS NULL AND d.location != 'feed' AND d.file_hash IS NULL AND d.file_path IS NULL
            AND coalesce(d.note, '') = '' AND d.edited_fields = '{}' AND d.reading_progress = 0 AND d.furthest_progress = 0
            AND NOT EXISTS (SELECT 1 FROM highlights h WHERE h.doc_id = d.id) AND NOT EXISTS (SELECT 1 FROM shares s WHERE s.doc_id = d.id))",
    )
    .bind(job.doc())
    .bind(&job.user_id)
    .bind(url)
    .fetch_one(&mut *conn)
    .await?;
    if !empty {
        return Ok(None);
    }
    let sql = format!(
        "SELECT id, title, url, import_id IS NOT NULL AS imported, status = 'failed' AND category != 'pdf' AS reads_again FROM documents d
         WHERE {} AND user_id = $3 AND id != $4 AND deleted_at IS NULL AND location != 'feed'
         ORDER BY url = $1 DESC, saved_at DESC, id LIMIT 1 FOR NO KEY UPDATE",
        address::same("$2", "$1")
    );
    let row = sqlx::query(AssertSqlSafe(sql))
        .bind(original)
        .bind(address::key(original))
        .bind(&job.user_id)
        .bind(job.doc())
        .fetch_optional(conn)
        .await?;
    let Some(row) = row.filter(|row| row.get("reads_again")) else { return Ok(None) };
    sqlx::FromRow::from_row(&row).map(Some)
}

/// What the document of the original gets beside the text: where that is from, the tags of the copy, and the place at the top, as when the
/// user saves the original again. A copy from an import has its own date, which says nothing about this one. It stays in
/// its location, except if the user moved the copy after the save.
async fn fill_original(conn: &mut PgConnection, job: &Job, url: &str, to: &FailedOriginal) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE documents SET read_from = $3, read_from_key = $4,
            location = coalesce((SELECT location FROM documents WHERE id = $5 AND user_id = $2 AND location != $7), location),
            saved_at = CASE WHEN (SELECT import_id IS NOT NULL FROM documents WHERE id = $5 AND user_id = $2) THEN saved_at ELSE $6 END
         WHERE id = $1 AND user_id = $2",
    )
    .bind(&to.id)
    .bind(&job.user_id)
    .bind(url)
    .bind(address::key(url))
    .bind(job.doc())
    .bind(db::now())
    .bind(job.first_location())
    .execute(&mut *conn)
    .await?;
    sqlx::query("INSERT INTO doc_tags (doc_id, name) SELECT $1, name FROM doc_tags WHERE doc_id = $2 ON CONFLICT DO NOTHING")
        .bind(&to.id)
        .bind(job.doc())
        .execute(conn)
        .await?;
    Ok(())
}

/// Gives a document that was saved under the address of an archive (`url`) the address of the original, and keeps the other one in
/// `read_from`. Not if the user has a document with that address already: one page is one document, and this one keeps the address of the
/// archive. An item of a feed keeps the address that the feed knows it by. The transaction must have the lock `AddLinks`, and the
/// document must be locked. True if the document has the new address.
async fn take_original(conn: &mut PgConnection, job: &Job, url: &str, original: &str) -> sqlx::Result<bool> {
    // The address can be one that only leads to an archive. It stays, so that the next save of it finds the document.
    if !archive::is_archive(url) {
        return Ok(false);
    }
    let sql = format!(
        "UPDATE documents o SET url = $4, url_key = $5, read_from = $3, read_from_key = $6
         WHERE o.id = $1 AND o.user_id = $2 AND o.url = $3 AND o.category = 'article' AND o.feed_id IS NULL AND o.location != 'feed'
            AND NOT EXISTS (SELECT 1 FROM documents d WHERE {} AND d.user_id = $2 AND d.id != $1 AND d.deleted_at IS NULL AND d.location != 'feed')",
        address::same("$5", "$4")
    );
    let done = sqlx::query(AssertSqlSafe(sql))
        .bind(job.doc())
        .bind(&job.user_id)
        .bind(url)
        .bind(original)
        .bind(address::key(original))
        .bind(address::key(url))
        .execute(conn)
        .await?;
    Ok(done.rows_affected() == 1)
}

/// The title of a document after its page was read. The title of the page replaces a provisional title: the
/// address, or the title that the job started with (an imported title). A title that the user changed in the
/// meantime stays, and so does the current title when the page has none. (`edited_fields` protects such a title too. This
/// also covers the titles from before there was that column.)
pub fn article_title(current: &str, url: &str, first: Option<&str>, parsed: &str) -> String {
    let provisional = current == url || first.is_some_and(|f| f == current);
    if provisional && !parsed.trim().is_empty() {
        parsed.to_string()
    } else {
        current.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
