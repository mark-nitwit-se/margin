//! The job `import_content`: the page or the PDF of a document from the content ZIP of its import (content.rs).

use super::become_pdf::become_pdf;
use super::queue::{complete, enqueue_images, enqueue_with, Target};
use super::{change, lock_title, title_payload, ContentPayload, Job, JobError, JobKind, JobResult, PRIORITY_LOW};
use crate::auth::UserId;
use crate::text::{self, Becomes, Found, Metadata, NewText, Progress, ReadFrom};
use crate::{blobs, content, parser, AppState};
use chrono::Utc;

/// Gives a document its content from the ZIP of its import. What the ZIP cannot give is fetched from the web.
pub(super) async fn import_content(state: &AppState, job: &Job) -> JobResult {
    // The import of the document's own user: the database makes sure of it, and the query asks for it too.
    let row: Option<(UserId, Option<String>)> = sqlx::query_as(
        "SELECT d.user_id, i.content_path FROM documents d LEFT JOIN imports i ON i.id = d.import_id AND i.user_id = d.user_id
         WHERE d.id = $1 AND d.deleted_at IS NULL",
    )
    .bind(job.doc())
    .fetch_optional(&state.db)
    .await?;
    let Some((user, zip)) = row else { return Ok(Some("the document was deleted".into())) };
    let entry = job.payload::<ContentPayload>().entry;
    let (Some(zip), Some(entry)) = (zip, entry) else { return fetch_instead(state, job, &user, "the ZIP file is gone").await };

    let (zip, data_dir) = (state.data_dir.join(zip), state.data_dir.clone());
    // Files and HTML are blocking work. It runs off the async threads.
    let read = tokio::task::spawn_blocking(move || content::read(&zip, &entry, &data_dir)).await;
    match read {
        Ok(Ok(content::Content::Page(page))) => store_page(state, job, page).await,
        // If no document points to the file in the end, the sweep takes it.
        Ok(Ok(content::Content::Pdf(file))) => {
            let file = file.store(state, blobs::PDF).await.map_err(|e| JobError::storing("the file", e))?;
            store_pdf_file(state, job, &file).await
        }
        Ok(Err(content::ReadError::Entry(why))) => fetch_instead(state, job, &user, &why).await,
        Ok(Err(content::ReadError::Disk(e))) => Err(JobError::storing("the file", e.into())),
        Err(e) => {
            tracing::warn!("could not read the imported content of {}: {e}", job.doc());
            fetch_instead(state, job, &user, "the content could not be read").await
        }
    }
}

/// Stores a page from the ZIP, and the end of the job in the same transaction. The title from the CSV stays.
/// Returns a note if the document is gone.
async fn store_page(state: &AppState, job: &Job, page: content::Page) -> JobResult {
    let mut tx = change(state, job).await?;
    if lock_title(&mut tx, job.doc()).await?.is_none() {
        return Ok(Some("the document was deleted".into()));
    }
    let new = NewText {
        read_from: ReadFrom::Clear,
        progress: Progress::Keep,
        from_token: false,
        becomes: Becomes::Ready,
        metadata: Metadata {
            excerpt: Found::Set(Some(parser::excerpt_of(&page.text, 280))),
            image_url: Found::OrOld(page.image),
            ..Default::default()
        },
        html: page.html,
        text: page.text,
    };
    text::replace(&mut tx, &job.user_id, job.doc(), new).await?;
    enqueue_images(&mut tx, &job.user_id, &[job.doc().to_string()], job.image_priority(), Utc::now()).await?;
    complete(&mut tx, job.id, None, Utc::now()).await?;
    tx.commit().await?;
    Ok(None)
}

/// Makes the document a PDF with this file from an import. Returns a note if the document is gone.
async fn store_pdf_file(state: &AppState, job: &Job, file: &blobs::Stored) -> JobResult {
    let mut tx = change(state, job).await?;
    let Some(title) = lock_title(&mut tx, job.doc()).await? else { return Ok(Some("the document was deleted".into())) };
    become_pdf(&mut tx, job, &title, None, file).await?;
    tx.commit().await?;
    Ok(None)
}

/// Queues the fetch from the web that the document would have had without the ZIP, and ends this job.
async fn fetch_instead(state: &AppState, job: &Job, user: &UserId, why: &str) -> JobResult {
    let mut tx = change(state, job).await?;
    if lock_title(&mut tx, job.doc()).await?.is_none() {
        return Ok(Some("the document was deleted".into()));
    }
    // The title from the CSV, so that a title that the user gave in the meantime stays.
    let payload = job.first_title().map(|t| title_payload(&t));
    enqueue_with(&mut tx, user, JobKind::FetchArticle, Target::Doc(job.doc()), payload.as_ref(), PRIORITY_LOW, Utc::now()).await?;
    let note = format!("{why}: fetched from the web instead");
    complete(&mut tx, job.id, Some(&note), Utc::now()).await?;
    tx.commit().await?;
    Ok(Some(note))
}
