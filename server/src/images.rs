//! Copies of the images in saved articles, so that they stay when the original site removes them.
//!
//! The stored HTML does not change: highlights are offsets into it. `document_images` says which copy belongs to which
//! address in the HTML, and the reader shows the copy. An image that cannot be copied loads from its site, as before.
//!
//! The page is always the one that the text was read from: for a copy in a web archive that of the archive (`read_from`), where its
//! images are, and not that of the original.

use crate::auth::UserId;
use crate::jobs::{self, Job};
use crate::net::Fetcher;
use crate::{blobs, db, AppState};
use anyhow::{anyhow, ensure};
use chrono::Utc;
use dom_smoothie::dom_query::Document;
use futures_util::{stream, StreamExt};
use sqlx::PgConnection;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use url::Url;

/// The largest image, in bytes.
pub const MAX_IMAGE: usize = 10 * 1024 * 1024;
/// How many images of one document are copied: the first ones.
pub const MAX_IMAGES: usize = 60;
/// How many bytes the images of one document can have together.
pub const MAX_TOTAL: usize = 60 * 1024 * 1024;
/// How many images are fetched at the same time.
const PARALLEL: usize = 4;
/// The time for one image.
const TIMEOUT: Duration = Duration::from_secs(20);
/// After this time the job starts no other fetch. There is one worker, and a slow site must not hold it up for long.
const MAX_TIME: Duration = Duration::from_secs(120);

/// The note of a job whose document is gone or in the Trash. A restore looks for it.
pub const DELETED: &str = "the document was deleted";

/// The addresses of the images in stored HTML, exactly as they stand in `src`, in order and each one once. Only http and
/// https.
pub fn addresses(html: &str) -> Vec<String> {
    let doc = Document::from(html);
    let mut seen = HashSet::new();
    let all = doc.select("img").nodes().iter().filter_map(|img| img.attr("src")).map(|src| src.to_string()).collect::<Vec<_>>();
    all.into_iter()
        .filter(|src| Url::parse(src).is_ok_and(|u| matches!(u.scheme(), "http" | "https")) && seen.insert(src.clone()))
        .collect()
}

/// Lets go of the copies that are not for one of these addresses, because the document has another text now (`addresses`). They are of no
/// use any more, and would count for `MAX_TOTAL`.
pub async fn forget_others(conn: &mut PgConnection, user: &UserId, doc: &str, addresses: Vec<String>) -> sqlx::Result<()> {
    let addresses: Vec<String> = addresses.into_iter().map(db::clean).collect();
    sqlx::query("DELETE FROM document_images WHERE doc_id = $1 AND user_id = $2 AND url != ALL ($3)")
        .bind(doc)
        .bind(user)
        .bind(&addresses)
        .execute(conn)
        .await?;
    Ok(())
}

/// The type of an image, from its first bytes. What the site says does not count. Nothing if it is not an image that
/// browsers show.
pub fn media_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else if is_avif(bytes) {
        Some("image/avif")
    } else if is_svg(bytes) {
        Some("image/svg+xml")
    } else {
        None
    }
}

/// The file starts with a box of type `ftyp`: its size, the type, the main brand, a version, and more brands.
fn is_avif(bytes: &[u8]) -> bool {
    if bytes.get(4..8) != Some(b"ftyp") {
        return false;
    }
    let size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let brands = &bytes[8..size.clamp(8, 256).min(bytes.len())];
    brands.as_chunks::<4>().0.iter().enumerate().any(|(i, brand)| i != 1 && (brand == b"avif" || brand == b"avis"))
}

/// Text whose first element is `<svg`, after a byte order mark, the XML declaration, comments and a document type.
fn is_svg(bytes: &[u8]) -> bool {
    let after = |text: &[u8], end: &[u8]| text.windows(end.len()).position(|w| w == end).map(|i| i + end.len());
    let mut rest = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    loop {
        rest = rest.trim_ascii_start();
        let skip = if rest.starts_with(b"<?xml") {
            after(rest, b"?>")
        } else if rest.starts_with(b"<!--") {
            after(&rest[4..], b"-->").map(|n| n + 4)
        } else if rest.starts_with(b"<!DOCTYPE svg") {
            // Some drawing programs put declarations in brackets here, which have a `>` of their own.
            let inner = rest.iter().position(|b| matches!(b, b'[' | b'>')).filter(|i| rest[*i] == b'[');
            let start = inner.map_or(Some(0), |i| after(&rest[i..], b"]").map(|n| i + n));
            start.and_then(|start| after(&rest[start..], b">").map(|n| start + n))
        } else {
            return rest.starts_with(b"<svg") && rest.get(4).is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'));
        };
        match skip {
            Some(n) => rest = &rest[n..],
            None => return false,
        }
    }
}

/// The `Referer` header for an image of this page, as a browser gives it without a rule of the site (`strict-origin-when-cross-origin`).
/// The site of the page gets the whole address, without a user name, a password and a fragment. Every other site gets only the origin,
/// such as `https://example.com/`: the address can have something in it that only the user knows. An address that came over https is
/// not sent without it.
fn referer(page: &Url, image: &Url) -> Option<String> {
    if !matches!(page.scheme(), "http" | "https") || (page.scheme() == "https" && image.scheme() != "https") {
        return None;
    }
    if page.origin() != image.origin() {
        return Some(format!("{}/", page.origin().ascii_serialization()));
    }
    let mut url = page.clone();
    url.set_fragment(None);
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    Some(url.into())
}

async fn fetch(http: &Fetcher, address: &str, page: Option<&Url>) -> anyhow::Result<(Vec<u8>, &'static str)> {
    let mut req = http.get(address)?.timeout(TIMEOUT).header("Accept", "image/avif,image/webp,image/svg+xml,image/*;q=0.9,*/*;q=0.5");
    // Some sites give an image only to their own pages.
    let image = Url::parse(address)?;
    if let Some(referer) = page.and_then(|page| referer(page, &image)) {
        req = req.header("Referer", referer);
    }
    let mut res = req.send().await?.error_for_status()?;
    let mut bytes = Vec::new();
    // The size in the header can be wrong, and a compressed answer grows. So this counts what arrives.
    while let Some(chunk) = res.chunk().await? {
        ensure!(bytes.len() + chunk.len() <= MAX_IMAGE, "the image is too large");
        bytes.extend_from_slice(&chunk);
    }
    let media_type = media_type(&bytes).ok_or_else(|| anyhow!("this is not an image"))?;
    Ok((bytes, media_type))
}

/// The `fetch_images` job. Copies the images of a document that have no copy yet, and ends the job. Returns its note. An
/// error means that the database or the disk did not work.
pub async fn store_images(state: &AppState, job: &Job) -> anyhow::Result<String> {
    let started = Instant::now();
    let row: Option<(Option<String>, String)> = sqlx::query_as(
        "SELECT coalesce(read_from, url), content_html FROM documents WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL",
    )
    .bind(job.doc())
    .bind(&job.user_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((page, html)) = row else { return Ok(DELETED.into()) };
    let page = page.and_then(|page| Url::parse(&page).ok());
    // A page can be large. Parsing is CPU work, and it runs off the async threads.
    let (mut all, html) = tokio::task::spawn_blocking(move || (addresses(&html), html)).await?;

    let known: Vec<(String, i64)> = sqlx::query_as(
        "SELECT i.url, b.size FROM document_images i JOIN blobs b ON b.hash = i.hash WHERE i.doc_id = $1 AND i.user_id = $2",
    )
    .bind(job.doc())
    .bind(&job.user_id)
    .fetch_all(&state.db)
    .await?;
    let known: HashMap<String, i64> = known.into_iter().collect();
    let mut total = known.values().sum::<i64>() as usize;

    let missing: Vec<String> = all.iter().take(MAX_IMAGES).filter(|a| !known.contains_key(*a)).cloned().collect();
    let mut fetches = stream::iter(missing)
        .map(|address| {
            let (http, page) = (state.http.clone(), page.clone());
            async move {
                let result = if started.elapsed() < MAX_TIME {
                    fetch(&http, &address, page.as_ref()).await
                } else {
                    Err(anyhow!("there was no time left"))
                };
                (address, result)
            }
        })
        .buffered(PARALLEL);
    let (mut urls, mut hashes) = (vec![], vec![]);
    while let Some((address, result)) = fetches.next().await {
        match result {
            // The images are in their order in the article, so the first ones are kept.
            Ok((bytes, _)) if total + bytes.len() > MAX_TOTAL => {
                tracing::debug!("the images of {} are too large together", job.doc());
                break;
            }
            Ok((bytes, media_type)) => {
                total += bytes.len();
                hashes.push(blobs::put(state, bytes, media_type).await?);
                urls.push(address);
            }
            Err(e) => tracing::debug!("image {address}: {e:#}"),
        }
    }
    drop(fetches);

    let mut tx = jobs::change_with_result(state, job).await?;
    if jobs::lock_title(&mut tx, job.doc()).await?.is_none() {
        return Ok(DELETED.into());
    }
    // The user can have kept a new version of the article since this began. A copy for an address of the old text has no use.
    let now: String = sqlx::query_scalar("SELECT content_html FROM documents WHERE id = $1 AND user_id = $2")
        .bind(job.doc())
        .bind(&job.user_id)
        .fetch_one(&mut *tx)
        .await?;
    if now != html {
        all = tokio::task::spawn_blocking(move || addresses(&now)).await?;
        (urls, hashes) = urls.into_iter().zip(hashes).filter(|(url, _)| all.contains(url)).unzip();
    }
    sqlx::query("INSERT INTO document_images (doc_id, user_id, url, hash) SELECT $1, $2, * FROM unnest($3::text[], $4::text[]) ON CONFLICT DO NOTHING")
        .bind(job.doc())
        .bind(&job.user_id)
        .bind(&urls)
        .bind(&hashes)
        .execute(&mut *tx)
        .await?;
    let stored = all.iter().filter(|a| known.contains_key(*a) || urls.contains(a)).count();
    let note = format!("{stored} of {} images stored", all.len());
    jobs::complete(&mut tx, job.id, Some(&note), Utc::now()).await?;
    tx.commit().await?;
    Ok(note)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_site_learns_of_the_page() {
        let page = "https://user:pw@x.example.com/a?mc_eid=1#top";
        for (page, image, sent) in [
            (page, "https://x.example.com/1.png", Some("https://x.example.com/a?mc_eid=1")),
            (page, "https://x.example.com:443/1.png", Some("https://x.example.com/a?mc_eid=1")),
            (page, "https://y.example.com/1.png", Some("https://x.example.com/")),
            (page, "https://example.com/1.png", Some("https://x.example.com/")),
            (page, "https://x.example.com:8443/1.png", Some("https://x.example.com/")),
            (page, "http://x.example.com/1.png", None),
            (page, "http://y.example.com/1.png", None),
            ("http://x.example.com:81/a?b=1", "http://x.example.com:81/1.png", Some("http://x.example.com:81/a?b=1")),
            ("http://x.example.com:81/a?b=1", "http://x.example.com/1.png", Some("http://x.example.com:81/")),
            // Another scheme is another origin, and this way it is allowed.
            ("http://x.example.com/a?b=1", "https://x.example.com/1.png", Some("http://x.example.com/")),
            ("file:///etc/hosts", "https://x.example.com/1.png", None),
        ] {
            assert_eq!(referer(&Url::parse(page).unwrap(), &Url::parse(image).unwrap()).as_deref(), sent, "{page} {image}");
        }
    }
}
