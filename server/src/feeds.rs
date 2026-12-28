//! RSS and Atom subscriptions. New entries become documents in the Feed.

use crate::auth::UserId;
use crate::jobs::{self, Job};
use crate::net::Fetcher;
use crate::{address, db, fetch, import, net, parser, AppState};
use anyhow::{anyhow, Context, Result};
use feed_rs::model::Feed;
use sqlx::{AssertSqlSafe, PgConnection};
use std::collections::HashSet;

/// The address that answered, and what is there, up to `fetch::MAX_FEED`.
async fn read(http: &Fetcher, url: &str) -> Result<(String, Vec<u8>)> {
    let mut resp = http.get(url)?.send().await.context("request failed")?.error_for_status()?;
    let mut bytes = vec![];
    // The size in the header can be wrong, and a compressed answer grows. So this counts what arrives.
    while let Some(chunk) = resp.chunk().await? {
        if bytes.len() + chunk.len() > fetch::MAX_FEED {
            return Err(fetch::Unusable::FeedTooLarge.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((resp.url().to_string(), bytes))
}

/// Fetches a feed. If the URL is an HTML page, tries the feed link that the page declares.
pub async fn fetch_feed(http: &Fetcher, url: &str) -> Result<(String, Feed)> {
    let (final_url, bytes) = read(http, url).await?;
    if let Ok(feed) = feed_rs::parser::parse(&bytes[..]) {
        return Ok((final_url, feed));
    }
    let html = String::from_utf8_lossy(&bytes).to_string();
    let discovered = parser::discover_feed(&html, &final_url).ok_or_else(|| anyhow!("no feed found at this address"))?;
    let (final_url, bytes) = read(http, &discovered).await?;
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
    feed.links.iter().find(|l| l.rel.as_deref() != Some("self")).or(feed.links.first()).map(|l| l.href.clone())
}

struct Entry {
    key: String,
    title: String,
    author: Option<String>,
    excerpt: String,
    image: Option<String>,
    html: parser::SafeHtml,
    text: String,
    published: Option<String>,
}

fn entry_key(entry: &feed_rs::model::Entry) -> String {
    let link =
        entry.links.iter().find(|l| l.rel.as_deref().unwrap_or("alternate") == "alternate").or(entry.links.first()).map(|l| l.href.clone());
    db::clean(link.unwrap_or_else(|| entry.id.clone()))
}

fn read_entry(key: String, entry: &feed_rs::model::Entry) -> Entry {
    let raw = entry
        .content
        .as_ref()
        .and_then(|c| c.body.clone())
        // The bytes of a PDF are no text.
        .filter(|body| !fetch::is_pdf(body.as_bytes()))
        .or_else(|| entry.summary.as_ref().map(|s| s.content.clone()).filter(|s| !fetch::is_pdf(s.as_bytes())))
        .unwrap_or_default();
    let html = parser::sanitize(&raw);
    let text = db::clean(parser::html_to_text(&html));
    let title = entry
        .title
        .as_ref()
        .map(|t| parser::html_to_text(&t.content))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| parser::excerpt_of(&text, 80));
    let image = entry
        .media
        .iter()
        .flat_map(|m| m.thumbnails.iter().map(|t| t.image.uri.clone()))
        .next()
        .or_else(|| parser::first_image(&html))
        .filter(|u| u.starts_with("http"));
    Entry {
        key,
        title: db::clean(title),
        author: entry.authors.first().map(|a| db::clean(a.name.clone())).filter(|a| !a.is_empty()),
        excerpt: parser::excerpt_of(&text, 280),
        image: image.map(db::clean),
        html,
        text,
        published: entry.published.or(entry.updated).map(|d| d.to_rfc3339()),
    }
}

/// The items of a feed that are here already, of those with these addresses. As `address::item_key` gives them.
async fn known_items(conn: &mut PgConnection, user: &UserId, feed_id: &str, addresses: &[String]) -> sqlx::Result<HashSet<String>> {
    let keys: Vec<String> = addresses.iter().map(|a| address::key(a)).collect();
    let known = format!(
        "SELECT d.url FROM unnest($3::text[], $4::text[]) AS a (key, url) JOIN documents d ON {} WHERE d.user_id = $1 AND d.feed_id = $2",
        address::same("a.key", "a.url")
    );
    let known: Vec<String> =
        sqlx::query_scalar(AssertSqlSafe(known)).bind(user).bind(feed_id).bind(keys).bind(addresses).fetch_all(conn).await?;
    Ok(known.iter().map(|url| address::item_key(url)).collect())
}

/// Stores the entries of a feed that are not in the database yet, for the user who has the feed. Returns the number added.
/// `job` is the job of a new subscription, if there is one, and the address that answered. A job does not wait long (see
/// `jobs::change_with_result`), and it does everything in this one change.
pub async fn store_entries(
    state: &AppState,
    job: Option<(&Job, &str)>,
    feed_id: &str,
    feed_name: &str,
    feed: &Feed,
    limit: usize,
) -> Result<usize> {
    let keys: Vec<String> = feed.entries.iter().take(limit).map(entry_key).collect();
    let owner: Option<UserId> =
        sqlx::query_scalar("SELECT user_id FROM feeds WHERE id = $1").bind(feed_id).fetch_optional(&state.db).await?;
    let Some(owner) = owner else { return Ok(0) };
    // An entry can be in the feed twice.
    let mut seen = known_items(&mut *state.db.acquire().await?, &owner, feed_id, &keys).await?;
    let new: Vec<Entry> = feed
        .entries
        .iter()
        .zip(keys)
        .filter(|(_, key)| seen.insert(address::item_key(key)))
        .map(|(entry, key)| read_entry(key, entry))
        .collect();

    let mut tx = match job {
        Some((job, _)) => jobs::change_with_result(state, job).await?,
        None => db::change(state, &owner).await?,
    };
    // The lock on the feed keeps a second refresh of the same feed from adding the same entries.
    let owner: Option<UserId> =
        sqlx::query_scalar("SELECT user_id FROM feeds WHERE id = $1 FOR NO KEY UPDATE").bind(feed_id).fetch_optional(&mut *tx).await?;
    let Some(owner) = owner else { return Ok(0) };
    if let Some((_, url)) = job {
        // The address that answered is kept, unless the user has another subscription to it.
        sqlx::query("UPDATE feeds f SET url = $1 WHERE id = $2 AND user_id = $3 AND NOT EXISTS (SELECT 1 FROM feeds o WHERE o.user_id = f.user_id AND o.url = $1)")
            .bind(url)
            .bind(feed_id)
            .bind(&owner)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE feeds SET site_url = coalesce(site_url, $1) WHERE id = $2 AND user_id = $3")
            .bind(feed_site_url(feed).map(db::clean))
            .bind(feed_id)
            .bind(&owner)
            .execute(&mut *tx)
            .await?;
    }
    let keys: Vec<String> = new.iter().map(|e| e.key.clone()).collect();
    let known = known_items(&mut tx, &owner, feed_id, &keys).await?;
    let mut added = 0;
    for e in new.iter().filter(|e| !known.contains(&address::item_key(&e.key))) {
        let id = uuid::Uuid::new_v4().to_string();
        let now = db::now();
        let published_time = e.published.as_deref().and_then(import::parse_date);
        sqlx::query(
            "INSERT INTO documents (id, url, title, author, site_name, excerpt, image_url, content_html, word_count,
                category, location, feed_id, published_at, published_time, saved_at, updated_at, user_id, url_key)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'rss', 'feed', $10, $11, $12, $13, $14, $15, $16)",
        )
        .bind(&id)
        .bind(&e.key)
        .bind(&e.title)
        .bind(&e.author)
        .bind(feed_name)
        .bind(&e.excerpt)
        .bind(&e.image)
        .bind(e.html.as_str())
        .bind(e.text.split_whitespace().count() as i64)
        .bind(feed_id)
        .bind(&e.published)
        .bind(published_time)
        .bind(published_time.unwrap_or(now))
        .bind(now)
        .bind(&owner)
        .bind(address::key(&e.key))
        .execute(&mut *tx)
        .await?;
        db::index_doc(&mut tx, &id, &e.title, e.author.as_deref(), &e.text).await?;
        added += 1;
    }
    sqlx::query("UPDATE feeds SET last_fetched_at = $1, last_error = NULL WHERE id = $2 AND user_id = $3")
        .bind(db::now())
        .bind(feed_id)
        .bind(&owner)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(added)
}

/// The reason why a feed could not be read, in words for the user.
pub fn error_text(e: &anyhow::Error) -> String {
    match net::refused(e) {
        Some(refused) => refused.to_string(),
        // `refresh` writes the detail to the log.
        None if e.is::<sqlx::Error>() => jobs::DATABASE.into(),
        None => format!("{e:#}"),
    }
}

/// Keeps the reason why a feed could not be fetched, for the user. With `patience` it is left out if the user is busy for
/// longer than that: the job then writes it when it fails for good.
pub async fn set_error(state: &AppState, patience: Option<std::time::Duration>, user: &UserId, feed_id: &str, e: &anyhow::Error) {
    let store = async {
        let mut tx = match patience {
            Some(patience) => match db::change_within(state, user, patience).await? {
                Some(tx) => tx,
                None => return Ok(()),
            },
            None => db::change(state, user).await?,
        };
        sqlx::query("UPDATE feeds SET last_error = $1 WHERE id = $2 AND user_id = $3")
            .bind(db::clean(error_text(e)))
            .bind(feed_id)
            .bind(user)
            .execute(&mut *tx)
            .await?;
        tx.commit().await
    };
    if let Err(e) = store.await {
        tracing::error!("could not store the error of feed {feed_id}: {e}");
    }
}

/// Fetches the feeds of one user, or of all users who can sign in. Each user has their own subscriptions.
pub async fn refresh(state: &AppState, user: Option<&UserId>) -> usize {
    // A feed that waits for its first fetch in the job queue is left to that job.
    let feeds: sqlx::Result<Vec<(String, String, String, UserId)>> = sqlx::query_as(
        "SELECT f.id, f.url, f.title, f.user_id FROM feeds f JOIN users u ON u.id = f.user_id
         WHERE ($1::text IS NULL OR f.user_id = $1) AND u.disabled_at IS NULL
            AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.feed_id = f.id AND j.status IN ('queued', 'running')) ORDER BY f.created_at, f.id",
    )
    .bind(user)
    .fetch_all(&state.db)
    .await;
    let feeds = feeds.unwrap_or_else(|e| {
        tracing::error!("could not read the feeds: {e}");
        vec![]
    });
    let mut total = 0;
    for (id, url, title, owner) in feeds {
        let result = match fetch_feed(&state.http, &url).await {
            Ok((_, feed)) => store_entries(state, None, &id, &title, &feed, 50).await,
            Err(e) => Err(e),
        };
        match result {
            Ok(n) => total += n,
            Err(e) => {
                tracing::warn!("feed {url} failed: {e:#}");
                set_error(state, None, &owner, &id, &e).await;
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, Bytes};
    use axum::routing::get;
    use axum::Router;

    #[test]
    fn the_text_of_a_database_error_is_not_for_the_user() {
        assert_eq!(error_text(&sqlx::Error::PoolTimedOut.into()), "Margin had a problem with its database.");
        assert_eq!(error_text(&anyhow::anyhow!("no feed here")), "no feed here");
    }

    #[tokio::test]
    async fn a_feed_has_a_limit() {
        // Valid, and as long as it says.
        let feed = |size: usize| {
            let (start, end) = ("<rss version=\"2.0\"><channel><title>Long</title><!--", "--></channel></rss>");
            format!("{start}{}{end}", "x".repeat(size - start.len() - end.len()))
        };
        // Without a length and without an end: only a reader that stops gives an answer.
        let endless = || async {
            Body::from_stream(futures_util::stream::repeat_with(|| Ok::<_, std::io::Error>(Bytes::from_static(&[b'x'; 64 * 1024]))))
        };
        let site = Router::new()
            .route("/fits", get(move || async move { feed(fetch::MAX_FEED) }))
            .route("/over", get(move || async move { feed(fetch::MAX_FEED + 1) }))
            .route("/endless", get(endless))
            .route(
                "/page",
                get(|| async { r#"<html><head><link rel="alternate" type="application/rss+xml" href="/endless"></head></html>"# }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, site).await });

        let http = Fetcher::new(true).unwrap();
        assert_eq!(feed_title(&fetch_feed(&http, &format!("{address}/fits")).await.unwrap().1, "x"), "Long");
        for path in ["over", "endless", "page"] {
            let e = fetch_feed(&http, &format!("{address}/{path}")).await.expect_err(path);
            assert_eq!(error_text(&e), "What is at this address is too large for a feed. Margin reads feeds up to 10 MB.", "{path}");
            // A job says the same, and does not try again.
            assert_eq!(fetch::classify_fetch_error(&e), (error_text(&e), false));
        }
    }
}
