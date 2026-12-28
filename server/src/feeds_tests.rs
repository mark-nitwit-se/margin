//! Feeds as sites write them: what an entry becomes, and how a feed is found.

use super::*;
use crate::testdb::{TestDb, TestServer};
use axum::body::{Body, Bytes};
use axum::routing::get;
use axum::Router;
use serde_json::json;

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
        .route("/page", get(|| async { r#"<html><head><link rel="alternate" type="application/rss+xml" href="/endless"></head></html>"# }));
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

/// The one entry of a feed, as Margin reads it: the key and the entry.
fn only_entry(name: &str, xml: &str) -> Entry {
    let feed = feed_rs::parser::parse(xml.as_bytes()).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(feed.entries.len(), 1, "{name}");
    read_entry(entry_key(&feed.entries[0]), &feed.entries[0])
}

fn rss(item: &str) -> String {
    format!(
        r#"<rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/" xmlns:media="http://search.yahoo.com/mrss/" xmlns:dc="http://purl.org/dc/elements/1.1/">
        <channel><title>F</title><link>https://a.test/</link><description>D</description><item>{item}</item></channel></rss>"#
    )
}

fn atom(entry: &str) -> String {
    format!(
        r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>F</title><id>urn:f</id><updated>2026-01-01T00:00:00Z</updated><entry>{entry}</entry></feed>"#
    )
}

/// What each entry must become.
#[derive(Debug, PartialEq)]
struct Want {
    key: &'static str,
    title: &'static str,
    author: Option<&'static str>,
    text: &'static str,
    image: Option<&'static str>,
    published: Option<&'static str>,
}

#[test]
fn what_an_entry_becomes() {
    let none = || Want { key: "https://a.test/1", title: "T", author: None, text: "", image: None, published: None };
    let cases: Vec<(&str, String, Want)> = vec![
        (
            "RSS with all of it",
            rss("<title>T</title><link>https://a.test/1</link><guid>g</guid><dc:creator>Ann</dc:creator><description>Short.</description><content:encoded><![CDATA[<p>The <b>whole</b> text.</p><img src=\"https://a.test/i.png\">]]></content:encoded><pubDate>Thu, 01 Jan 2026 10:00:00 +0200</pubDate>"),
            Want { author: Some("Ann"), text: "The whole text.", image: Some("https://a.test/i.png"), published: Some("2026-01-01T08:00:00+00:00"), ..none() },
        ),
        (
            "Atom with all of it",
            atom(r#"<title>T</title><id>urn:1</id><link rel="self" href="https://a.test/1.atom"/><link href="https://a.test/1"/><author><name>Ann</name></author><summary>Short.</summary><content type="html">&lt;p&gt;The whole text.&lt;/p&gt;</content><published>2026-01-01T10:00:00+02:00</published><updated>2026-02-01T00:00:00Z</updated>"#),
            Want { author: Some("Ann"), text: "The whole text.", published: Some("2026-01-01T08:00:00+00:00"), ..none() },
        ),
        (
            "a summary alone",
            rss("<title>T</title><link>https://a.test/1</link><description>&lt;p&gt;Only &lt;i&gt;this&lt;/i&gt;.&lt;/p&gt;</description>"),
            Want { text: "Only this.", ..none() },
        ),
        (
            "no title: the start of the text",
            rss("<link>https://a.test/1</link><description>Words of a short message.</description>"),
            Want { title: "Words of a short message.", text: "Words of a short message.", ..none() },
        ),
        ("a title with HTML", atom(r#"<title type="html">&lt;b&gt;A&lt;/b&gt; &amp;amp; B</title><id>urn:1</id><link href="https://a.test/1"/><updated>2026-01-01T00:00:00Z</updated>"#), Want { title: "A & B", published: Some("2026-01-01T00:00:00+00:00"), ..none() }),
        ("no date", rss("<title>T</title><link>https://a.test/1</link>"), none()),
        (
            "Atom has only the time of the last change",
            atom(r#"<title>T</title><id>urn:1</id><link href="https://a.test/1"/><updated>2026-02-01T00:00:00Z</updated>"#),
            Want { published: Some("2026-02-01T00:00:00+00:00"), ..none() },
        ),
        ("only an id, RSS", rss("<title>T</title><guid isPermaLink=\"false\">tag-1</guid>"), Want { key: "tag-1", ..none() }),
        ("only an id, Atom", atom("<title>T</title><id>urn:uuid:1</id><updated>2026-01-01T00:00:00Z</updated>"), Want { key: "urn:uuid:1", published: Some("2026-01-01T00:00:00+00:00"), ..none() }),
        (
            "a thumbnail comes before the images of the text",
            rss("<title>T</title><link>https://a.test/1</link><media:thumbnail url=\"https://a.test/thumb.png\"/><description>&lt;img src=\"https://a.test/i.png\"&gt;</description>"),
            Want { image: Some("https://a.test/thumb.png"), ..none() },
        ),
        ("an image without a whole address", rss("<title>T</title><link>https://a.test/1</link><description>&lt;img src=\"/i.png\"&gt;</description>"), none()),
    ];
    for (name, xml, want) in cases {
        let e = only_entry(name, &xml);
        let got = (e.key.as_str(), e.title.as_str(), e.author.as_deref(), e.text.trim(), e.image.as_deref(), e.published.as_deref());
        assert_eq!(got, (want.key, want.title, want.author, want.text, want.image, want.published), "{name}");
    }
}

/// A gap, not a wish: the address stays as it is in the feed, so nobody can open it. See `TODO.md`. A repair has to keep the
/// items that are here already from coming a second time under their whole address.
#[test]
fn a_relative_link_is_kept_as_it_is() {
    let e = only_entry("rss", &rss("<title>T</title><link>/posts/1</link>"));
    let a = only_entry("atom", &atom(r#"<title>T</title><id>urn:1</id><link href="/posts/1"/><updated>2026-01-01T00:00:00Z</updated>"#));
    assert_eq!((e.key.as_str(), a.key.as_str()), ("/posts/1", "/posts/1"));
}

/// A user gives the address of a site. Its page names the feed with a link that is relative to where the page really is.
#[tokio::test(flavor = "multi_thread")]
async fn a_feed_is_found_through_the_page_of_a_site() {
    let feed = r#"<rss version="2.0"><channel><title>The feed</title><link>https://a.test/</link><description>D</description>
        <item><title>One</title><link>https://a.test/1</link><description>First.</description></item>
        <item><title>Two</title><link>https://a.test/2</link><description>Second.</description></item></channel></rss>"#;
    let page = r#"<html><head><title>Site</title><link rel="stylesheet" href="x.css"><link rel="alternate" type="text/html" href="/en">
        <link rel="alternate" type="application/rss+xml" href="feed.xml"><link rel="alternate" type="application/rss+xml" href="comments.xml"></head><body>Hello</body></html>"#;
    let site = Router::new()
        .route("/", get(|| async { axum::response::Redirect::to("/blog/") }))
        .route("/blog/", get(move || async move { axum::response::Html(page) }))
        .route("/blog/feed.xml", get(move || async move { feed }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, site).await });

    let s = TestServer::new(TestDb::new().await);
    let token = s.session(&s.db.user("a").await).await;
    let (status, feeds) = s.json(Some(&token), "POST", "/api/feeds", json!({ "url": address })).await;
    assert_eq!(status, 200, "{feeds}");
    assert_eq!(
        (feeds.as_array().unwrap().len(), &feeds[0]["url"], &feeds[0]["title"], &feeds[0]["unseen"]),
        (1, &json!(format!("{address}/blog/feed.xml")), &json!("The feed"), &json!(2))
    );
    // The address of the feed itself is the same subscription, and no item comes twice.
    let (status, again) = s.json(Some(&token), "POST", "/api/feeds", json!({ "url": format!("{address}/blog/feed.xml") })).await;
    assert_eq!((status, again.as_array().unwrap().len(), &again[0]["id"], &again[0]["unseen"]), (200, 1, &feeds[0]["id"], &json!(2)));
}
