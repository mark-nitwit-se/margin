//! The job `refresh_feed`: the first fetch of a feed that came with an import.

use super::{Job, JobError, JobResult, PATIENCE};
use crate::fetch::classify_fetch_error;
use crate::{feeds, AppState};

/// Fetches one feed and stores its newest entries. A failure is kept in `last_error`, as the periodic refresh does.
pub(super) async fn refresh_feed(state: &AppState, job: &Job) -> JobResult {
    let Some(feed_id) = job.feed_id.as_deref() else { return Err(JobError::Fail("This job has no feed.".into())) };
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT url, title FROM feeds WHERE id = $1").bind(feed_id).fetch_optional(&state.db).await?;
    let Some((url, title)) = row else { return Ok(Some("the feed was removed".into())) };
    match feeds::fetch_feed(&state.http, &url).await {
        Ok((final_url, feed)) => {
            // A new subscription starts with its 20 most recent items.
            let stored = feeds::store_entries(state, Some((job, &final_url)), feed_id, &title, &feed, 20).await;
            stored.map(|n| Some(format!("{n} items"))).map_err(|e| JobError::storing("the feed", e))
        }
        Err(e) => {
            tracing::debug!("feed {url}: {e:#}");
            feeds::set_error(state, Some(PATIENCE.0), &job.user_id, feed_id, &e).await;
            let (msg, retry) = classify_fetch_error(&e);
            Err(if retry { JobError::Retry(msg) } else { JobError::Fail(feeds::error_text(&e)) })
        }
    }
}
