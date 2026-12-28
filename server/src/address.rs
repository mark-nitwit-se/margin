//! When two addresses are the same document: `https://example.com/a/?utm_source=x#top` and `https://example.com/a` are.
//!
//! `key` makes the form of an address that is compared, and `documents.url_key` has it for each document. `documents.url`
//! stays as the user gave it. Every query that asks "is this address here already?" uses `same`.

use crate::auth::UserId;
use crate::db;
use sqlx::PgPool;
use url::Url;

/// Parameters that only say where a visitor came from. Others, such as `ref` and `source`, can choose the content.
const TRACKING: [&str; 13] =
    ["fbclid", "gclid", "gclsrc", "dclid", "msclkid", "mc_cid", "mc_eid", "igshid", "ref_src", "_hsenc", "_hsmi", "mkt_tok", "yclid"];

fn is_tracking(parameter: &str) -> bool {
    let name = parameter.split('=').next().unwrap_or_default().to_ascii_lowercase();
    name.starts_with("utm_") || TRACKING.contains(&name.as_str())
}

/// The address that a user typed, which can be without its scheme.
pub(crate) fn with_scheme(typed: &str) -> String {
    let typed = typed.trim();
    let scheme = typed.split("://").next().unwrap_or_default().to_ascii_lowercase();
    if matches!(scheme.as_str(), "http" | "https") {
        typed.to_string()
    } else {
        format!("https://{typed}")
    }
}

/// An http or https address without its fragment, tracking parameters, default port and the slash at the end, and with the
/// scheme and the host in lower case. A fragment such as `#/a` or `#!a` stays: it is the page of a single-page app. Anything else, such as the id of a feed item, is compared as it is.
pub fn key(address: &str) -> String {
    let Some(mut url) = Url::parse(address).ok().filter(|u| matches!(u.scheme(), "http" | "https")) else {
        return address.to_string();
    };
    if !url.fragment().is_some_and(|f| f.starts_with(['/', '!'])) {
        url.set_fragment(None);
    }
    let query = url.query().unwrap_or_default().split('&').filter(|p| !p.is_empty() && !is_tracking(p)).collect::<Vec<_>>().join("&");
    url.set_query(Some(query.as_str()).filter(|q| !q.is_empty()));
    let path = url.path().trim_end_matches('/').to_string();
    // An empty path becomes `/`.
    url.set_path(&path);
    url.into()
}

/// The same for the items of one feed, where the fragment counts: a feed of a changelog can have one page for all its items.
pub fn item_key(address: &str) -> String {
    let fragment = Url::parse(address).ok().and_then(|u| u.fragment().map(str::to_string)).unwrap_or_default();
    format!("{}#{fragment}", key(address))
}

/// The SQL condition that `documents d` has this address, as its own or as the one that its text was read from (`read_from`), such as
/// that of a copy in a web archive. `key` and `url` are the SQL of its key and of the address itself,
/// which finds a document that has no key yet. The query must also have the user.
pub fn same(key: &str, url: &str) -> String {
    format!("((md5(d.url_key) = md5({key}) AND d.url_key = {key}) OR (md5(d.read_from_key) = md5({key}) AND d.read_from_key = {key}) OR d.url = {url})")
}

/// How many documents get their key in one transaction.
const BATCH: i64 = 500;

/// Gives a key to the documents that have none: those from before `url_key`, or from a conversion. It can stop at any time
/// and run again. Returns how many there were. A failure for one user does not stop the others.
pub async fn fill_keys(pool: &PgPool) -> sqlx::Result<usize> {
    let users: Vec<UserId> =
        sqlx::query_scalar("SELECT id FROM users u WHERE EXISTS (SELECT 1 FROM documents d WHERE d.user_id = u.id AND d.url IS NOT NULL AND d.url_key IS NULL) ORDER BY id")
            .fetch_all(pool)
            .await?;
    let mut total = 0;
    for user in users {
        match fill_keys_of(pool, &user).await {
            Ok(n) => total += n,
            Err(e) => tracing::warn!("could not make the keys of the addresses of user {}; the next start tries again: {e}", user.as_str()),
        }
    }
    Ok(total)
}

async fn fill_keys_of(pool: &PgPool, user: &UserId) -> sqlx::Result<usize> {
    let mut total = 0;
    loop {
        let mut tx = pool.begin().await?;
        db::lock(&mut tx, db::Lock::ManyDocuments, user).await?;
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT id, url FROM documents WHERE user_id = $1 AND url IS NOT NULL AND url_key IS NULL ORDER BY id LIMIT $2 FOR NO KEY UPDATE")
                .bind(user)
                .bind(BATCH)
                .fetch_all(&mut *tx)
                .await?;
        if rows.is_empty() {
            return Ok(total);
        }
        let (ids, keys): (Vec<String>, Vec<String>) = rows.into_iter().map(|(id, url)| (id, key(&url))).unzip();
        sqlx::query("UPDATE documents d SET url_key = n.key FROM unnest($1::text[], $2::text[]) AS n (id, key) WHERE d.id = n.id AND d.user_id = $3")
            .bind(&ids)
            .bind(&keys)
            .bind(user)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        total += ids.len();
    }
}

/// Runs `fill_keys` and writes the result to the log.
pub async fn fill_keys_and_log(pool: &PgPool) {
    match fill_keys(pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!("{n} documents have a key for their address now"),
        Err(e) => tracing::warn!("could not make the keys of the addresses; the next start tries again: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        for (address, want) in [
            ("https://example.test/a", "https://example.test/a"),
            ("https://example.test/a/?utm_source=x#top", "https://example.test/a"),
            ("HTTPS://Example.TEST/A/B/", "https://example.test/A/B"),
            // The root keeps its slash.
            ("https://example.test", "https://example.test/"),
            ("https://example.test/", "https://example.test/"),
            ("https://example.test/?utm_medium=x", "https://example.test/"),
            // Default ports.
            ("http://example.test:80/a", "http://example.test/a"),
            ("https://example.test:443/a", "https://example.test/a"),
            ("https://example.test:80/a", "https://example.test:80/a"),
            ("http://example.test:7878/a", "http://example.test:7878/a"),
            // These stay different.
            ("http://example.test/a", "http://example.test/a"),
            ("https://www.example.test/a", "https://www.example.test/a"),
            // Every tracking parameter, also in capitals. An empty query goes away.
            (
                "https://example.test/a?utm_x=1&fbclid=1&gclid=1&gclsrc=1&dclid=1&msclkid=1&mc_cid=1&mc_eid=1&igshid=1&ref_src=1&_hsenc=1&_hsmi=1&mkt_tok=1&yclid=1&UTM_Source=1",
                "https://example.test/a",
            ),
            ("https://example.test/a?", "https://example.test/a"),
            // Empty parts of the query go away.
            ("https://example.test/a?&", "https://example.test/a"),
            ("https://example.test/a?a=1&", "https://example.test/a?a=1"),
            ("https://example.test/a?&a=1&&b=2", "https://example.test/a?a=1&b=2"),
            // The page of a single-page app stays, any other fragment does not.
            ("https://example.test/#/a", "https://example.test/#/a"),
            ("https://example.test/#/b", "https://example.test/#/b"),
            ("https://example.test/app/?utm_source=x#!/a", "https://example.test/app#!/a"),
            ("https://example.test/#!a", "https://example.test/#!a"),
            ("https://example.test/a#a/b", "https://example.test/a"),
            ("https://example.test/a#", "https://example.test/a"),
            // The others stay, in their order, also with an empty value, twice, or without a value.
            ("https://example.test/a?b=2&utm_source=x&a=1", "https://example.test/a?b=2&a=1"),
            ("https://example.test/a?b=&a=1&a=2&c", "https://example.test/a?b=&a=1&a=2&c"),
            ("https://example.test/a?ref=x&source=y&id=3&utmost=1&gclid2=1", "https://example.test/a?ref=x&source=y&id=3&utmost=1&gclid2=1"),
            ("https://example.test/a/?id=3", "https://example.test/a?id=3"),
            // A value that looks like a parameter, and encoded characters, are left alone.
            ("https://example.test/a%2Fb?u=https%3A%2F%2Fx.test%2F%3Futm_source%3Dy", "https://example.test/a%2Fb?u=https%3A%2F%2Fx.test%2F%3Futm_source%3Dy"),
            // An international host has one form.
            ("https://Bücher.example/ü", "https://xn--bcher-kva.example/%C3%BC"),
            ("https://xn--bcher-kva.example/%C3%BC", "https://xn--bcher-kva.example/%C3%BC"),
            // Not a web address.
            ("not an address", "not an address"),
            ("https://", "https://"),
            ("tag:example.test,2026:A/#x", "tag:example.test,2026:A/#x"),
            ("", ""),
        ] {
            assert_eq!(key(address), want, "{address}");
            assert_eq!(key(want), want, "the key of a key: {address}");
        }
    }

    #[test]
    fn items_of_a_feed_can_differ_in_the_fragment() {
        assert_eq!(item_key("https://example.test/log/?utm_source=rss#v1"), item_key("https://example.test/log#v1"));
        assert_ne!(item_key("https://example.test/log#v1"), item_key("https://example.test/log#v2"));
    }
}
