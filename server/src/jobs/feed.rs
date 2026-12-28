//! The job `refresh_feed`: the first fetch of a feed that came with an import.

use super::{Job, Outcome, PATIENCE};
use crate::fetch::classify_fetch_error;
use crate::{feeds, AppState};

/// Fetches one feed and stores its newest entries. A failure is kept in `last_error`, as the periodic refresh does.
pub(super) async fn refresh_feed(state: &AppState, job: &Job) -> Outcome {
    let Some(feed_id) = job.feed_id.as_deref() else { return Outcome::Fail("This job has no feed.".into()) };
    let row: sqlx::Result<Option<(String, String)>> =
        sqlx::query_as("SELECT url, title FROM feeds WHERE id = $1").bind(feed_id).fetch_optional(&state.db).await;
    let (url, title) = match row {
        Ok(Some(r)) => r,
        Ok(None) => return Outcome::Done(Some("the feed was removed".into())),
        Err(e) => return Outcome::Retry(format!("Margin could not read its database ({e}).")),
    };
    match feeds::fetch_feed(&state.http, &url).await {
        Ok((final_url, feed)) => {
            // A new subscription starts with its 20 most recent items.
            match feeds::store_entries(state, Some((job, &final_url)), feed_id, &title, &feed, 20).await {
                Ok(n) => Outcome::Done(Some(format!("{n} items"))),
                Err(e) => Outcome::Retry(format!("Margin could not store the feed ({e:#}).")),
            }
        }
        Err(e) => {
            tracing::debug!("feed {url}: {e:#}");
            feeds::set_error(state, Some(PATIENCE.0), &job.user_id, feed_id, &e).await;
            let (msg, retry) = classify_fetch_error(&e);
            if retry {
                Outcome::Retry(msg)
            } else {
                Outcome::Fail(feeds::error_text(&e))
            }
        }
    }
}
