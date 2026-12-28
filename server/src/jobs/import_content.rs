//! The job `import_content`: the page or the PDF of a document from the content ZIP of its import (content.rs).

use super::become_pdf::become_pdf;
use super::queue::{complete, enqueue_images, enqueue_with, Target};
use super::{article_payload, change, lock_title, Job, Outcome, FETCH_ARTICLE, PRIORITY_LOW};
use crate::auth::UserId;
use crate::{blobs, content, db, parser, AppState};
use chrono::Utc;
use sqlx::AssertSqlSafe;

/// Gives a document its content from the ZIP of its import. What the ZIP cannot give is fetched from the web.
pub(super) async fn import_content(state: &AppState, job: &Job) -> Outcome {
    // The import of the document's own user: the database makes sure of it, and the query asks for it too.
    let row: sqlx::Result<Option<(UserId, Option<String>)>> = sqlx::query_as(
        "SELECT d.user_id, i.content_path FROM documents d LEFT JOIN imports i ON i.id = d.import_id AND i.user_id = d.user_id
         WHERE d.id = $1 AND d.deleted_at IS NULL",
    )
    .bind(job.doc())
    .fetch_optional(&state.db)
    .await;
    let (user, zip) = match row {
        Ok(Some(r)) => r,
        Ok(None) => return Outcome::Done(Some("the document was deleted".into())),
        Err(e) => return Outcome::Retry(format!("Margin could not read its database ({e}).")),
    };
    let entry = job.payload.as_ref().and_then(|p| p["entry"].as_str()).map(String::from);
    let (Some(zip), Some(entry)) = (zip, entry) else { return fetch_instead(state, job, &user, "the ZIP file is gone").await };

    let (zip, data_dir) = (state.data_dir.join(zip), state.data_dir.clone());
    // Files and HTML are blocking work. It runs off the async threads.
    let read = tokio::task::spawn_blocking(move || content::read(&zip, &entry, &data_dir)).await;
    let stored = match read {
        Ok(Ok(content::Content::Page(page))) => store_page(state, job, page).await,
        // If no document points to the file in the end, the sweep takes it.
        Ok(Ok(content::Content::Pdf(file))) => match file.store(state, blobs::PDF).await {
            Ok(file) => store_pdf_file(state, job, &file).await,
            Err(e) => return Outcome::Retry(format!("Margin could not store the file ({e:#}).")),
        },
        Ok(Err(content::ReadError::Entry(why))) => return fetch_instead(state, job, &user, &why).await,
        Ok(Err(content::ReadError::Disk(e))) => return Outcome::Retry(format!("Margin could not store the file ({e}).")),
        Err(e) => {
            tracing::warn!("could not read the imported content of {}: {e}", job.doc());
            return fetch_instead(state, job, &user, "the content could not be read").await;
        }
    };
    match stored {
        Ok(note) => Outcome::Done(note),
        Err(e) => Outcome::Retry(format!("Margin could not store the document ({e}).")),
    }
}

/// Stores a page from the ZIP, and the end of the job in the same transaction. The title from the CSV stays.
/// Returns a note if the document is gone.
async fn store_page(state: &AppState, job: &Job, page: content::Page) -> sqlx::Result<Option<String>> {
    let mut tx = change(state, job).await?;
    let Some(title) = lock_title(&mut tx, job.doc()).await? else { return Ok(Some("the document was deleted".into())) };
    let sql = format!(
        "UPDATE documents SET content_html = $1, from_token = FALSE, read_from = NULL, read_from_key = NULL, word_count = $2, {}, {}, status = 'ready', error = NULL, updated_at = $5,
            organized_at = NULL, organize_version = NULL WHERE id = $6 RETURNING author",
        db::unless_edited("excerpt", "$3"),
        db::unless_edited("image_url", "coalesce($4, image_url)"),
    );
    let author: Option<String> = sqlx::query_scalar(AssertSqlSafe(sql))
        .bind(&page.html)
        .bind(page.text.split_whitespace().count() as i64)
        .bind(parser::excerpt_of(&page.text, 280))
        .bind(&page.image)
        .bind(db::now())
        .bind(job.doc())
        .fetch_one(&mut *tx)
        .await?;
    db::index_doc(&mut tx, job.doc(), &title, author.as_deref(), &page.text).await?;
    enqueue_images(&mut tx, &job.user_id, &[job.doc().to_string()], job.image_priority(), Utc::now()).await?;
    complete(&mut tx, job.id, None, Utc::now()).await?;
    tx.commit().await?;
    Ok(None)
}

/// Makes the document a PDF with this file from an import. Returns a note if the document is gone.
async fn store_pdf_file(state: &AppState, job: &Job, file: &blobs::Stored) -> sqlx::Result<Option<String>> {
    let mut tx = change(state, job).await?;
    let Some(title) = lock_title(&mut tx, job.doc()).await? else { return Ok(Some("the document was deleted".into())) };
    become_pdf(&mut tx, job, &title, None, file).await?;
    tx.commit().await?;
    Ok(None)
}

/// Queues the fetch from the web that the document would have had without the ZIP, and ends this job.
async fn fetch_instead(state: &AppState, job: &Job, user: &UserId, why: &str) -> Outcome {
    let work = async {
        let mut tx = change(state, job).await?;
        if lock_title(&mut tx, job.doc()).await?.is_none() {
            return Ok("the document was deleted".to_string());
        }
        // The title from the CSV, so that a title that the user gave in the meantime stays.
        let payload = job.first_title().map(|t| article_payload(&t));
        enqueue_with(&mut tx, user, FETCH_ARTICLE, Target::Doc(job.doc()), payload.as_ref(), PRIORITY_LOW, Utc::now()).await?;
        let note = format!("{why}: fetched from the web instead");
        complete(&mut tx, job.id, Some(&note), Utc::now()).await?;
        tx.commit().await?;
        Ok::<String, sqlx::Error>(note)
    };
    match work.await {
        Ok(note) => Outcome::Done(Some(note)),
        Err(e) => Outcome::Retry(format!("Margin could not read its database ({e}).")),
    }
}
