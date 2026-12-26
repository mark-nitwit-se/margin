//! RSS and Atom subscriptions. New entries become documents in the Feed.

use crate::{db, parser, AppState};
use anyhow::{anyhow, Context, Result};
use feed_rs::model::Feed;
use rusqlite::params;

/// Fetches a feed. If the URL is an HTML page, tries the feed link that the page declares.
pub async fn fetch_feed(http: &reqwest::Client, url: &str) -> Result<(String, Feed)> {
    let resp = http.get(url).send().await.context("request failed")?.error_for_status()?;
    let final_url = resp.url().to_string();
    let bytes = resp.bytes().await?;
    if let Ok(feed) = feed_rs::parser::parse(&bytes[..]) {
        return Ok((final_url, feed));
    }
    let html = String::from_utf8_lossy(&bytes).to_string();
    let discovered = parser::discover_feed(&html, &final_url).ok_or_else(|| anyhow!("no feed found at this address"))?;
    let resp = http.get(&discovered).send().await?.error_for_status()?;
    let final_url = resp.url().to_string();
    let bytes = resp.bytes().await?;
    let feed = feed_rs::parser::parse(&bytes[..]).map_err(|e| anyhow!("could not parse the feed: {e}"))?;
    Ok((final_url, feed))
}

pub fn feed_title(feed: &Feed, url: &str) -> String {
    feed.title
        .as_ref()
        .map(|t| t.content.trim().to_string())
        .filter(|t| !t.is_empty())
        .or_else(|| parser::host_of(url))
        .unwrap_or_else(|| url.to_string())
}

pub fn feed_site_url(feed: &Feed) -> Option<String> {
    feed.links
        .iter()
        .find(|l| l.rel.as_deref() != Some("self"))
        .or(feed.links.first())
        .map(|l| l.href.clone())
}

/// Stores the entries of a feed that are not in the database yet. Returns the number added.
pub fn store_entries(state: &AppState, feed_id: &str, feed_name: &str, feed: &Feed, limit: usize) -> Result<usize> {
    let conn = state.db.lock().unwrap();
    let mut added = 0;
    for entry in feed.entries.iter().take(limit) {
        let link = entry
            .links
            .iter()
            .find(|l| l.rel.as_deref().unwrap_or("alternate") == "alternate")
            .or(entry.links.first())
            .map(|l| l.href.clone());
        let key = link.clone().unwrap_or_else(|| entry.id.clone());
        let exists: bool = conn
            .query_row("SELECT 1 FROM documents WHERE feed_id = ?1 AND url = ?2", params![feed_id, key], |_| Ok(true))
            .unwrap_or(false);
        if exists {
            continue;
        }
        let raw = entry
            .content
            .as_ref()
            .and_then(|c| c.body.clone())
            .or_else(|| entry.summary.as_ref().map(|s| s.content.clone()))
            .unwrap_or_default();
        let html = parser::sanitize(&raw);
        let text = parser::html_to_text(&html);
        let title = entry
            .title
            .as_ref()
            .map(|t| parser::html_to_text(&t.content))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| parser::excerpt_of(&text, 80));
        let author = entry.authors.first().map(|a| a.name.clone()).filter(|a| !a.is_empty());
        let image = entry
            .media
            .iter()
            .flat_map(|m| m.thumbnails.iter().map(|t| t.image.uri.clone()))
            .next()
            .or_else(|| parser::first_image(&html))
            .filter(|u| u.starts_with("http"));
        let published = entry.published.or(entry.updated).map(|d| d.to_rfc3339());
        let id = uuid::Uuid::new_v4().to_string();
        let now = db::now();
        let saved_at = published.clone().unwrap_or_else(|| now.clone());
        conn.execute(
            "INSERT INTO documents (id, url, title, author, site_name, excerpt, image_url, content_html, word_count,
                category, location, feed_id, published_at, saved_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'rss', 'feed', ?10, ?11, ?12, ?13)",
            params![
                id,
                key,
                title,
                author,
                feed_name,
                parser::excerpt_of(&text, 280),
                image,
                html,
                text.split_whitespace().count() as i64,
                feed_id,
                published,
                saved_at,
                now
            ],
        )?;
        db::index_doc(&conn, &id, &title, author.as_deref(), &text)?;
        added += 1;
    }
    conn.execute("UPDATE feeds SET last_fetched_at = ?1, last_error = NULL WHERE id = ?2", params![db::now(), feed_id])?;
    Ok(added)
}

pub async fn refresh_all(state: &AppState) -> usize {
    let feeds: Vec<(String, String, String)> = {
        let conn = state.db.lock().unwrap();
        // A feed that waits for its first fetch in the job queue is left to that job.
        let mut stmt = conn
            .prepare(
                "SELECT id, url, title FROM feeds f
                 WHERE NOT EXISTS (SELECT 1 FROM jobs j WHERE j.feed_id = f.id AND j.status IN ('queued', 'running'))",
            )
            .unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        rows.filter_map(|r| r.ok()).collect()
    };
    let mut total = 0;
    for (id, url, title) in feeds {
        let result = match fetch_feed(&state.http, &url).await {
            Ok((_, feed)) => store_entries(state, &id, &title, &feed, 50),
            Err(e) => Err(e),
        };
        match result {
            Ok(n) => total += n,
            Err(e) => {
                tracing::warn!("feed {url} failed: {e:#}");
                let conn = state.db.lock().unwrap();
                let _ = conn.execute("UPDATE feeds SET last_error = ?1 WHERE id = ?2", params![format!("{e:#}"), id]);
            }
        }
    }
    total
}
