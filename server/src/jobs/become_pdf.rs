//! How a document becomes a PDF: a link that goes to one, a file from an import, and the job `refetch_pdf` for an article whose text is
//! the bytes of a PDF.

use super::article::fetch_failed;
use super::queue::{complete, enqueue_with, Target};
use super::{change_with_result, imported_pdf_payload, lock_title, title_payload, Job, JobError, JobKind, JobResult, PRIORITY_OLD};
use crate::fetch::classify_fetch_error;
use crate::text::{self, Becomes, Found, Metadata, NewText, Progress, ReadFrom};
use crate::{blobs, db, fetch, parser, AppState};
use chrono::{DateTime, Utc};
use sqlx::{AssertSqlSafe, PgConnection};

/// Downloads a PDF into the store. If no document points to the file in the end, the sweep takes it.
pub(super) async fn download(state: &AppState, pdf: fetch::PdfAnswer) -> anyhow::Result<blobs::Stored> {
    if !fetch::has_space(&state.data_dir) {
        tracing::warn!("a PDF is not downloaded: there is too little free space in {}", state.data_dir.display());
        return Err(fetch::Unusable::NoSpace.into());
    }
    let file = pdf.save(&state.data_dir).await?;
    file.store(state, blobs::PDF).await.map_err(|e| {
        tracing::error!("could not store a PDF: {e:#}");
        fetch::Unusable::Broken.into()
    })
}

/// Makes the document of a link that goes to a PDF a PDF, as an upload does. Returns a note if the document is gone.
pub(super) async fn store_fetched_pdf(state: &AppState, job: &Job, url: &str, file: &blobs::Stored) -> JobResult {
    let mut tx = change_with_result(state, job).await?;
    let Some(title) = lock_title(&mut tx, job.doc()).await? else { return Ok(Some("the document was deleted".into())) };
    become_pdf(&mut tx, job, &title, Some(url), file).await?;
    tx.commit().await?;
    Ok(None)
}

/// Fetches the PDF of a document that has the bytes of one as its text. The document stays as it is if there is no PDF at its address.
/// Only an answer that would be the same the next time leaves a mark (`refetch_tried`). After a failure that can pass, such as a site
/// that is away for a day, the next start tries again.
pub(super) async fn refetch_pdf(state: &AppState, job: &Job) -> JobResult {
    let sql = format!("SELECT url FROM documents d WHERE id = $1 AND user_id = $2 AND {PDF_AS_TEXT}");
    let url: Option<Option<String>> =
        sqlx::query_scalar(AssertSqlSafe(sql)).bind(job.doc()).bind(&job.user_id).fetch_optional(&state.db).await?;
    let Some(Some(url)) = url else {
        refetch_tried(state, job, Only::WithHighlights).await?;
        return Ok(Some("nothing to do any more".into()));
    };
    let found = match fetch::fetch(&state.http, &url).await {
        Ok(fetch::Fetched { body: fetch::Body::Pdf(pdf), .. }) => download(state, pdf).await,
        Ok(_) => {
            refetch_tried(state, job, Only::Always).await?;
            return Err(JobError::Fail("There is no PDF at this address any more.".into()));
        }
        Err(e) => Err(e),
    };
    let file = match found {
        Ok(file) => file,
        Err(e) => {
            let can_pass = classify_fetch_error(&e).1 || e.downcast_ref::<fetch::Unusable>().is_some_and(|u| u.is_of_now());
            if !can_pass {
                refetch_tried(state, job, Only::Always).await?;
            }
            return Err(fetch_failed(&url, &e));
        }
    };
    if replace_text_with_pdf(state, job, &url, &file).await? {
        return Ok(None);
    }
    refetch_tried(state, job, Only::WithHighlights).await?;
    Ok(Some("nothing to do any more".into()))
}

/// Makes the document of `refetch_pdf` a PDF. False if it is not such a document any more.
async fn replace_text_with_pdf(state: &AppState, job: &Job, url: &str, file: &blobs::Stored) -> Result<bool, JobError> {
    let mut tx = change_with_result(state, job).await?;
    let Some(title) = lock_title(&mut tx, job.doc()).await? else { return Ok(false) };
    // A statement of its own, after the lock: it has to see a highlight that was made while this waited for the lock.
    let sql = format!("SELECT EXISTS (SELECT 1 FROM documents d WHERE id = $1 AND user_id = $2 AND {PDF_AS_TEXT})");
    if !sqlx::query_scalar(AssertSqlSafe(sql)).bind(job.doc()).bind(&job.user_id).fetch_one(&mut *tx).await? {
        return Ok(false);
    }
    // No text until the PDF was read, and the place in the bytes says nothing about the PDF.
    let nothing = NewText {
        html: parser::sanitize(""),
        text: String::new(),
        from_token: false,
        read_from: ReadFrom::Clear,
        progress: Progress::Reset,
        becomes: Becomes::Unchanged,
        metadata: Metadata { excerpt: Found::Set(None), ..Default::default() },
    };
    text::replace(&mut tx, &job.user_id, job.doc(), nothing).await?;
    become_pdf(&mut tx, job, &title, Some(url), file).await?;
    tx.commit().await?;
    Ok(true)
}

/// The condition for `documents d` that has the bytes of a PDF as its text, and can be fetched again. The bytes themselves are lost:
/// what was not text was replaced when they were stored. An import left them bare, and the article parser put them in elements. A page
/// from an API token never counts: its text can only look like that, and it must not make the server ask a site later.
const PDF_AS_TEXT: &str = "d.category = 'article' AND d.status = 'ready' AND d.deleted_at IS NULL AND d.pdf_refetched_at IS NULL AND NOT d.from_token AND d.url ~* '^https?://'
    AND left(d.content_html, 200) ~ '^(\\s|<[a-z][^>]*>)*%PDF-[0-9]' AND NOT EXISTS (SELECT 1 FROM highlights h WHERE h.doc_id = d.id)";

/// Adds a job for each document whose text is the bytes of a PDF, for all users. Each start tries those that have no
/// final answer yet (`refetch_tried`). Returns how many.
pub async fn enqueue_pdfs_as_text(state: &AppState, now: DateTime<Utc>) -> sqlx::Result<u64> {
    let sql = format!(
        "INSERT INTO jobs (kind, doc_id, priority, run_after, created_at, user_id)
         SELECT $1, d.id, $2, $3, $3, d.user_id FROM documents d WHERE {PDF_AS_TEXT}
            AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.doc_id = d.id AND j.kind = $1 AND j.status IN ('queued', 'running'))
         ORDER BY d.saved_at DESC, d.id"
    );
    Ok(sqlx::query(AssertSqlSafe(sql))
        .bind(JobKind::RefetchPdf.as_str())
        .bind(PRIORITY_OLD)
        .bind(now)
        .execute(&state.db)
        .await?
        .rows_affected())
}

/// Runs `enqueue_pdfs_as_text`, wakes the worker and says in the log what happened.
pub async fn enqueue_pdfs_as_text_and_log(state: &AppState) {
    match enqueue_pdfs_as_text(state, Utc::now()).await {
        Ok(0) => {}
        Ok(n) => {
            state.jobs.notify_one();
            tracing::info!("jobs: {n} PDFs that were stored as articles are fetched again");
        }
        Err(e) => tracing::warn!("could not look for PDFs that were stored as articles; the next start tries again: {e}"),
    }
}

/// Which documents `refetch_tried` marks.
#[derive(PartialEq)]
enum Only {
    Always,
    /// Not one that is in the Trash or changed in another way: that can come back.
    WithHighlights,
}

/// The document keeps what it has, and no start tries it again.
async fn refetch_tried(state: &AppState, job: &Job, only: Only) -> Result<(), JobError> {
    let mut tx = change_with_result(state, job).await?;
    sqlx::query(
        "UPDATE documents d SET pdf_refetched_at = $1 WHERE id = $2 AND user_id = $3 AND category = 'article'
            AND (NOT $4 OR EXISTS (SELECT 1 FROM highlights h WHERE h.doc_id = d.id))",
    )
    .bind(db::now())
    .bind(job.doc())
    .bind(&job.user_id)
    .bind(only == Only::WithHighlights)
    .execute(&mut *tx)
    .await?;
    Ok(tx.commit().await?)
}

/// Makes a document a PDF with this file. It does not touch the text: a document that waits for its first one has none, and
/// `replace_text_with_pdf` has taken it away. Queues the job that reads its text with the priority of this job, and ends this job. The
/// document is `processing` until its text is there. It must be locked, and `title` is the one that it has.
/// `fetched` is the address that the file came from: if the document has no title but its address, it gets the name of the file.
pub(super) async fn become_pdf(
    conn: &mut PgConnection,
    job: &Job,
    title: &str,
    fetched: Option<&str>,
    file: &blobs::Stored,
) -> sqlx::Result<()> {
    let name = fetched.filter(|url| *url == title).and_then(fetch::file_title);
    let sql = format!(
        "UPDATE documents SET category = 'pdf', from_token = FALSE, read_from = NULL, read_from_key = NULL, file_hash = $1, file_size = $2, {}, status = 'processing', error = NULL, updated_at = $4
         WHERE id = $5 AND user_id = $6 RETURNING url, title, author",
        db::unless_edited("title", "$3")
    );
    let (url, new_title, author): (Option<String>, String, Option<String>) = sqlx::query_as(AssertSqlSafe(sql))
        .bind(&file.hash)
        .bind(file.size as i64)
        .bind(name.as_deref().unwrap_or(title))
        .bind(db::now())
        .bind(job.doc())
        .bind(&job.user_id)
        .fetch_one(&mut *conn)
        .await?;
    // The PDF can have a better title than the name of its file.
    let payload = if new_title != title { title_payload(&new_title) } else { imported_pdf_payload(title, url.as_deref()) };
    if fetched.is_some() {
        db::index_doc(&mut *conn, job.doc(), &new_title, author.as_deref(), "").await?;
    }
    enqueue_with(&mut *conn, &job.user_id, JobKind::ExtractPdf, Target::Doc(job.doc()), Some(&payload), job.priority, Utc::now()).await?;
    complete(conn, job.id, None, Utc::now()).await
}
