//! Pages from a web archive, from the save to the document: which address it has, which one it was read from, and when it stays as it is.

use crate::archive::tests::{CAPTCHA, PAGE};
use crate::testdb::{TestDb, TestServer};
use crate::{address, jobs, net};
use serde_json::{json, Value};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const WAITING: &str = "SELECT count(*) FROM jobs WHERE status IN ('queued', 'running')";
const DOCS: &str = "SELECT count(*) FROM documents";

/// The original in the fixture.
const ORIGINAL: &str = "https://journal.example.com/tides/reading-a-tide-table-1b099e63";
const SHORT: &str = "http://archive.ph/kEUja";
const LONG: &str = "http://archive.ph/2021.09.18-121758/https://journal.example.com/tides/reading-a-tide-table-1b099e63";
/// It leads to a copy that the archive has under `http`.
const WAYBACK: &str = "http://web.archive.org/web/2021/https://journal.example.com/tides/reading-a-tide-table-1b099e63";
const PLAIN: &str = "http://plain.test/page";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Link,
    Page,
    TokenPage,
}

struct Setup {
    s: TestServer,
    session: String,
    phone: String,
    /// The archive asks for a captcha.
    closed: Arc<AtomicBool>,
    /// The host and the path of each request.
    asked: Arc<Mutex<Vec<String>>>,
}

fn words() -> String {
    "Words of the page. ".repeat(60)
}

fn wayback_page() -> String {
    let link = "<a href=\"/web/20210918121758/https://almanac.example.org/moon\">the almanac</a>";
    let meta = "<meta property=\"og:site_name\" content=\"The Journal\"><meta property=\"article:published_time\" content=\"2020-05-01\">";
    format!("<html><head><title>Reading a tide table &amp; a chart</title>{meta}</head><body><article><p>{0} {link}</p><img src=\"/web/20210918121758im_/https://journal.example.com/a.png\"><p>{0}</p></article></body></html>", words())
}

fn plain_page() -> String {
    // It says that it is from an archive, but its address does not.
    let body =
        format!("<article><p>{0}</p><p><a href=\"https://archive.ph/o/kEUja/https://e.example.com/\">x</a> {0}</p></article>", words());
    format!("<html><head><title>Plain</title><link rel=\"canonical\" href=\"https://archive.ph/2021/{ORIGINAL}\"></head><body><div id=\"CONTENT\">{body}</div></body></html>")
}

async fn setup() -> Setup {
    let (closed, asked) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(vec![])));
    let (is_closed, log) = (closed.clone(), asked.clone());
    let port = net::tests::raw_site(move |head| {
        let path = head.split_whitespace().nth(1).unwrap().to_string();
        let host = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("host: ").map(str::to_string)).unwrap_or_default();
        log.lock().unwrap().push(format!("{host}{path}"));
        let html = |body: &str| net::tests::page("text/html", body).into_bytes();
        let to = |address: &str| {
            format!("HTTP/1.1 302 Found\r\nLocation: {address}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
        };
        match (host.as_str(), path.as_str()) {
            ("archive.ph", p) if !p.ends_with(".png") => html(if is_closed.load(Relaxed) { CAPTCHA } else { PAGE }),
            ("web.archive.org", p) if p.ends_with("/paper.pdf") => net::tests::page("application/pdf", "%PDF-1.7\n%%EOF\n").into_bytes(),
            ("web.archive.org", p) if p.starts_with("/web/2021/") => to(&p.replace("/web/2021/https:", "/web/20210918121758/http:")),
            ("web.archive.org", p) if !p.contains("im_/") => html(&wayback_page()),
            ("plain.test", "/go") => to(SHORT),
            ("plain.test", "/page") => html(&plain_page()),
            _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        }
    })
    .await;
    let mut s = TestServer::new(TestDb::new().await);
    let hosts = ["archive.ph", "dblcidwkffkb5c.archive.ph", "web.archive.org", "plain.test", "journal.example.com"];
    s.state.http = net::tests::with_public_names(hosts.map(|host| (host, port)).to_vec());
    let session = s.session(&s.db.user("a").await).await;
    let (_, made) = s.json(Some(&session), "POST", "/api/account/tokens", json!({ "name": "Phone" })).await;
    let phone = made["token"].as_str().unwrap().to_string();
    Setup { s, session, phone, closed, asked }
}

fn html_of(url: &str) -> String {
    match url {
        WAYBACK => wayback_page(),
        PLAIN => plain_page(),
        _ => PAGE.to_string(),
    }
}

impl Setup {
    /// Runs the worker until no job is left. The waits between attempts are left out.
    async fn work(&self) {
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let worker = tokio::spawn(jobs::run_worker(self.s.state.clone(), jobs::Config::from_env(), stopped));
        for _ in 0..600 {
            if self.s.db.count(WAITING).await == 0 {
                break;
            }
            self.s.db.run("UPDATE jobs SET run_after = now() WHERE status = 'queued' AND run_after > now()").await;
            self.s.state.jobs.notify_one();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        stop.send(true).unwrap();
        worker.await.unwrap();
        assert_eq!(self.s.db.count(WAITING).await, 0);
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, v) = self.s.json(Some(&self.session), method, path, body).await;
        assert_eq!(status, 200, "{method} {path}: {v}");
        v
    }

    async fn send(&self, way: Way, url: &str, html: &str) -> Value {
        let (token, path, body) = match way {
            Way::Link => (&self.session, "/api/documents", json!({ "url": url })),
            Way::Page => (&self.session, "/api/documents/html", json!({ "url": url, "html": html })),
            Way::TokenPage => (&self.phone, "/api/documents/html", json!({ "url": url, "html": html })),
        };
        let (status, v) = self.s.json(Some(token), "POST", path, body).await;
        assert_eq!(status, 200, "{v}");
        v
    }

    async fn save(&self, way: Way, url: &str) {
        self.send(way, url, &html_of(url)).await;
        self.work().await;
    }

    /// A document that is there already.
    async fn has(&self, user: &str, id: &str, url: &str, location: &str, deleted: bool) {
        sqlx::query(
            "INSERT INTO documents (user_id, id, url, url_key, title, category, location, content_html, status, saved_at, updated_at, deleted_at)
             VALUES ($1, $2, $3, $4, 'Mine', CASE WHEN $5 = 'feed' THEN 'rss' ELSE 'article' END, $5, '<p>My text</p>', 'ready', now(), now(), CASE WHEN $6 THEN now() END)",
        )
        .bind(user)
        .bind(id)
        .bind(url)
        .bind(address::key(url))
        .bind(location)
        .bind(deleted)
        .execute(&self.s.db.pool)
        .await
        .unwrap();
    }

    /// The document that is not `mine`, with its content.
    async fn doc(&self) -> Value {
        let id: String =
            sqlx::query_scalar("SELECT id FROM documents WHERE id != 'mine' AND user_id = 'a'").fetch_one(&self.s.db.pool).await.unwrap();
        self.call("GET", &format!("/api/documents/{id}"), json!(null)).await
    }
}

fn addresses(doc: &Value) -> (Option<&str>, Option<&str>) {
    (doc["url"].as_str(), doc["read_from"].as_str())
}

/// The text is the archived page, and nothing in it is of the archive but the images.
fn is_the_original(doc: &Value) {
    assert_eq!((&doc["status"], &doc["title"]), (&json!("ready"), &json!("Reading a tide table & a chart")), "{doc}");
    let html = doc["content_html"].as_str().unwrap();
    assert!(
        html.contains("href=\"https://almanac.example.org/moon") && !html.contains("/o/kEUja") && !html.contains("Saved from"),
        "{html}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_is_known_under_both_addresses() {
    let t = setup().await;
    for way in [Way::Link, Way::Page, Way::TokenPage] {
        for url in [SHORT, LONG, WAYBACK] {
            let what = format!("{way:?} {url}");
            t.s.db.run("DELETE FROM documents").await;
            t.save(way, url).await;
            let doc = t.doc().await;
            assert_eq!(addresses(&doc), (Some(ORIGINAL), Some(url)), "{what}");
            is_the_original(&doc);
            if url == WAYBACK {
                // What the original says of itself.
                assert_eq!((&doc["site_name"], &doc["published_at"]), (&json!("The Journal"), &json!("2020-05-01")), "{what}");
            } else {
                assert_eq!(
                    (&doc["site_name"], &doc["published_at"], &doc["image_url"]),
                    (&json!("journal.example.com"), &json!(null), &json!(null)),
                    "{what}"
                );
            }
            let keys: (String, String) =
                sqlx::query_as("SELECT url_key, read_from_key FROM documents").fetch_one(&t.s.db.pool).await.unwrap();
            assert_eq!(keys, (address::key(ORIGINAL), address::key(url)));

            // Both addresses again, in every way, and in an import.
            for again in [Way::Link, Way::Page, Way::TokenPage] {
                for address in [url.to_string(), format!("{ORIGINAL}/?utm_source=x")] {
                    t.save(again, &address).await;
                    assert_eq!(t.s.db.count(DOCS).await, 1, "{what}, then {again:?} {address}");
                }
            }
            let now = t.doc().await;
            assert_eq!((&now["id"], &now["content_html"], addresses(&now)), (&doc["id"], &doc["content_html"], addresses(&doc)), "{what}");
            let form = vec![("dry_run", None, "true".to_string()), ("file", Some("links.txt"), format!("{url}\n{ORIGINAL}\n"))];
            let (_, plan) = t.s.send(Some(&t.session), "POST", "/api/import", crate::testdb::Send::Form(form)).await;
            assert_eq!(serde_json::from_str::<Value>(&plan).unwrap()["existing_links"], 2, "{what}");
        }
    }
}

/// One page is one document, so the archive keeps its own address then, and nothing happens to the document that is there.
#[tokio::test(flavor = "multi_thread")]
async fn an_original_that_is_here_already_stays() {
    let t = setup().await;
    for way in [Way::Link, Way::Page, Way::TokenPage] {
        for url in [SHORT, LONG, WAYBACK] {
            let what = format!("{way:?} {url}");
            t.s.db.run("DELETE FROM documents").await;
            t.has("a", "mine", ORIGINAL, "archive", false).await;
            let before = t.call("GET", "/api/documents/mine", json!(null)).await;
            t.save(way, url).await;
            let doc = t.doc().await;
            assert_eq!(addresses(&doc), (Some(url), None), "{what}");
            is_the_original(&doc);
            assert_eq!(t.call("GET", "/api/documents?location=archive", json!(null)).await[0]["rev"], before["rev"], "{what}");
            for address in [url, ORIGINAL] {
                t.save(way, address).await;
                assert_eq!(t.s.db.count(DOCS).await, 2, "{what}, then {address}");
            }
            let mine = t.call("GET", "/api/documents/mine", json!(null)).await;
            assert_eq!((&mine["content_html"], addresses(&mine)), (&json!("<p>My text</p>"), (Some(ORIGINAL), None)), "{what}");
        }
    }
    // In the Trash, in the Feed, or of another user it does not count, as for a save.
    t.s.db.user("b").await;
    for (user, location, deleted) in [("a", "later", true), ("a", "feed", false), ("b", "later", false)] {
        t.s.db.run("DELETE FROM documents").await;
        t.has(user, "mine", ORIGINAL, location, deleted).await;
        t.save(Way::Link, SHORT).await;
        assert_eq!(addresses(&t.doc().await), (Some(ORIGINAL), Some(SHORT)), "{user} {location} {deleted}");
        assert_eq!(
            t.s.db
                .count("SELECT count(*) FROM documents WHERE id = 'mine' AND read_from IS NULL AND content_html = '<p>My text</p>'")
                .await,
            1
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_from_elsewhere_stays_as_it_was() {
    let t = setup().await;
    for way in [Way::Link, Way::Page, Way::TokenPage] {
        t.s.db.run("DELETE FROM documents").await;
        t.save(way, PLAIN).await;
        let doc = t.doc().await;
        assert_eq!((addresses(&doc), &doc["site_name"]), ((Some(PLAIN), None), &json!("plain.test")));
        assert!(doc["content_html"].as_str().unwrap().contains("https://archive.ph/o/kEUja/https://e.example.com/"), "{doc}");
        t.save(way, PLAIN).await;
        assert_eq!(t.s.db.count(DOCS).await, 1);
    }
    // A link that leads to the archive keeps its address, so that it is found again. The text is the archived page.
    t.s.db.run("DELETE FROM documents").await;
    t.save(Way::Link, "http://plain.test/go").await;
    let doc = t.doc().await;
    assert_eq!(addresses(&doc), (Some("http://plain.test/go"), None));
    is_the_original(&doc);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_captcha_is_no_page() {
    let t = setup().await;
    t.closed.store(true, Relaxed);
    for url in [SHORT, LONG] {
        t.s.db.run("DELETE FROM documents").await;
        t.asked.lock().unwrap().clear();
        t.save(Way::Link, url).await;
        let doc = t.doc().await;
        assert_eq!((&doc["status"], addresses(&doc)), (&json!("failed"), (Some(url), None)));
        assert!(doc["error"].as_str().unwrap().starts_with("Margin could not get the archived page."), "{doc}");
        assert_eq!(t.asked.lock().unwrap().len(), 1, "it is not tried again by itself");
    }
    let id = t.doc().await["id"].as_str().unwrap().to_string();
    let retry = format!("/api/documents/{id}/retry");
    t.call("POST", &retry, json!(null)).await;
    t.work().await;
    assert_eq!(t.doc().await["status"], "failed");
    t.closed.store(false, Relaxed);
    t.call("POST", &retry, json!(null)).await;
    t.work().await;
    assert_eq!(addresses(&t.doc().await), (Some(ORIGINAL), Some(LONG)));

    // The browser or the phone sends the page of a document that failed.
    for way in [Way::Page, Way::TokenPage] {
        t.s.db.run("DELETE FROM documents").await;
        t.closed.store(true, Relaxed);
        t.save(Way::Link, SHORT).await;
        t.save(way, SHORT).await;
        let doc = t.doc().await;
        assert_eq!(addresses(&doc), (Some(ORIGINAL), Some(SHORT)), "{way:?}");
        is_the_original(&doc);
    }
    // One that a client sent is none either. It fails, so that the page itself still fills it in.
    for way in [Way::Page, Way::TokenPage] {
        t.s.db.run("DELETE FROM documents").await;
        for _ in 0..2 {
            t.send(way, SHORT, CAPTCHA).await;
            t.work().await;
            let doc = t.doc().await;
            assert_eq!((&doc["status"], addresses(&doc)), (&json!("failed"), (Some(SHORT), None)), "{way:?}");
            assert_eq!(doc["error"], "This page of the archive has no archived article in it. If it showed a captcha, pass it in your browser and save the page again.");
        }
        t.save(way, SHORT).await;
        let doc = t.doc().await;
        assert_eq!((t.s.db.count(DOCS).await, addresses(&doc)), (1, (Some(ORIGINAL), Some(SHORT))), "{way:?}");
        is_the_original(&doc);
    }
    // It changes nothing in a document that is there, and a token gets the same answer. With the original in the library the copy has
    // the address of the archive.
    for there in [false, true] {
        t.s.db.run("DELETE FROM documents").await;
        if there {
            t.has("a", "mine", ORIGINAL, "archive", false).await;
        }
        let first = t.send(Way::TokenPage, SHORT, PAGE).await;
        t.work().await;
        let before = t.call("GET", "/api/sync", json!(null)).await;
        assert_eq!(t.send(Way::TokenPage, SHORT, CAPTCHA).await, first);
        assert_eq!(t.s.db.count(WAITING).await, 0);
        assert_eq!(t.call("GET", "/api/sync", json!(null)).await["documents"], before["documents"]);
        assert_eq!(addresses(&t.doc().await), if there { (Some(SHORT), None) } else { (Some(ORIGINAL), Some(SHORT)) });
    }
}

/// The copy of a copy, or of something that is no web page.
#[tokio::test(flavor = "multi_thread")]
async fn an_original_that_is_none() {
    let t = setup().await;
    for bad in ["https://archive.is/abcde", "https://web.archive.org/web/2020/https://e.example.com/", "ftp://journal.example.com/a"] {
        t.s.db.run("DELETE FROM documents").await;
        t.send(Way::Page, SHORT, &PAGE.replace(ORIGINAL, bad)).await;
        t.work().await;
        let doc = t.doc().await;
        assert_eq!((&doc["status"], addresses(&doc)), (&json!("ready"), (Some(SHORT), None)), "{bad}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_user_changed_before_the_page_was_read() {
    let t = setup().await;
    let id = t.send(Way::Page, SHORT, PAGE).await["id"].as_str().unwrap().to_string();
    t.call("PATCH", &format!("/api/documents/{id}"), json!({ "site_name": "My name for it", "title": "My title" })).await;
    t.work().await;
    let doc = t.doc().await;
    assert_eq!(
        (&doc["site_name"], &doc["title"], addresses(&doc)),
        (&json!("My name for it"), &json!("My title"), (Some(ORIGINAL), Some(SHORT)))
    );

    // A page without a title has its address in the place of one, and that is the new one.
    t.s.db.run("DELETE FROM documents").await;
    t.send(
        Way::Page,
        SHORT,
        &PAGE.replace("<title>Reading a tide table &amp; a chart</title>", "").replace("<h1", "<p").replace("</h1>", "</p>"),
    )
    .await;
    t.work().await;
    assert_eq!(t.doc().await["title"], ORIGINAL);
}

/// An item of a feed can have the archived text, but the feed knows it by its address.
#[tokio::test(flavor = "multi_thread")]
async fn an_item_of_a_feed_keeps_its_address() {
    let t = setup().await;
    t.has("a", "item", SHORT, "feed", false).await;
    // No item has this one. If it had, it would not be that of the new text.
    t.s.db.run("UPDATE documents SET read_from = 'x', read_from_key = 'x'").await;
    t.call("POST", "/api/documents/item/full-text", json!(null)).await;
    t.work().await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE read_from_key IS NOT NULL").await, 0);
    let doc = t.doc().await;
    assert_eq!((&doc["full_text"], addresses(&doc)), (&json!("done"), (Some(SHORT), None)), "{doc}");
    assert!(doc["content_html"].as_str().unwrap().contains("harbour wall"));

    // A captcha never takes the place of the text of the feed.
    t.s.db.run("DELETE FROM documents").await;
    t.closed.store(true, Relaxed);
    t.has("a", "item", SHORT, "feed", false).await;
    t.call("POST", "/api/documents/item/full-text", json!(null)).await;
    t.work().await;
    let doc = t.doc().await;
    assert_eq!((&doc["full_text"], &doc["status"], &doc["content_html"]), (&json!("failed"), &json!("ready"), &json!("<p>My text</p>")));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archived_pdf_keeps_its_address() {
    let t = setup().await;
    let url = "http://web.archive.org/web/2021/https://journal.example.com/paper.pdf";
    t.save(Way::Link, url).await;
    let doc = t.doc().await;
    assert_eq!((&doc["category"], addresses(&doc)), (&json!("pdf"), (Some(url), None)));
}

/// A client that syncs sees the new address, the second one and the text together.
#[tokio::test(flavor = "multi_thread")]
async fn a_sync_brings_both_addresses() {
    let t = setup().await;
    let id = t.send(Way::Page, SHORT, PAGE).await["id"].clone();
    let first = t.call("GET", "/api/sync", json!(null)).await;
    assert_eq!(addresses(&first["documents"][0]), (Some(SHORT), None));
    t.work().await;
    let next = t.call("GET", &format!("/api/sync?since={}", first["upto"]), json!(null)).await;
    let row = &next["documents"][0];
    assert_eq!((&row["id"], addresses(row)), (&id, (Some(ORIGINAL), Some(SHORT))), "{next}");
    assert!(
        row["rev"].as_i64() > first["documents"][0]["rev"].as_i64()
            && row["content_rev"].as_i64() > first["documents"][0]["content_rev"].as_i64()
    );
}

/// How many changes wait for the transaction of the process `$1`, or for one that waits for it.
const BLOCKED: &str = "WITH RECURSIVE b(pid) AS (SELECT $1::int UNION SELECT a.pid FROM pg_stat_activity a, b WHERE a.wait_event_type = 'Lock' AND b.pid = ANY (pg_blocking_pids(a.pid)))
    SELECT count(*) - 1 FROM b";

/// Holds the library of the user, starts both, and lets go when both wait in the database. The first one that waits goes first.
async fn both_at_once(t: &Setup, first: impl Future<Output = ()> + Send + 'static, second: impl Future<Output = ()> + Send + 'static) {
    let mut holder = t.s.db.pool.begin().await.unwrap();
    crate::db::lock_counter(&mut holder, &crate::auth::UserId::from("a")).await.unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()").fetch_one(&mut *holder).await.unwrap();
    let wait_for = async |count: i64| {
        for _ in 0..150 {
            if sqlx::query_scalar::<_, i64>(BLOCKED).bind(pid).fetch_one(&t.s.db.pool).await.unwrap() == count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{count} changes never waited at once");
    };
    let first = tokio::spawn(first);
    wait_for(1).await;
    let second = tokio::spawn(second);
    wait_for(2).await;
    holder.commit().await.unwrap();
    first.await.unwrap();
    second.await.unwrap();
}

/// A request to the server from beside the test, and its status.
async fn ask(state: crate::AppState, session: String, method: &'static str, uri: String, body: Value) -> u16 {
    use tower::ServiceExt;
    let request = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {session}"))
        .header("content-type", "application/json");
    let answer = crate::api::routes(&state)
        .0
        .with_state(state.clone())
        .oneshot(request.body(axum::body::Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    answer.status().as_u16()
}

/// The same server with turns of its own.
fn another_server(t: &Setup) -> crate::AppState {
    crate::AppState { turns: Default::default(), jobs: Default::default(), ..t.s.state.clone() }
}

/// Runs a worker until the one page that waits is read. Its job can go with its document.
async fn one_job(state: crate::AppState) {
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let waits = "SELECT count(*) FROM jobs WHERE kind = 'read_html' AND status IN ('queued', 'running')";
    let before: i64 = sqlx::query_scalar(waits).fetch_one(&state.db).await.unwrap();
    let worker = tokio::spawn(jobs::run_worker(state.clone(), jobs::Config::from_env(), stopped));
    for _ in 0..300 {
        if sqlx::query_scalar::<_, i64>(waits).fetch_one(&state.db).await.unwrap() < before {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    stop.send(true).unwrap();
    worker.await.unwrap();
}

/// Two saves that end in the same address never make two documents with it. Inside one server the turns of the user (`db::change`) already
/// keep two changes apart, so each side has turns of its own here, like two servers: only the locks in the database are left.
#[tokio::test(flavor = "multi_thread")]
async fn an_original_is_given_once() {
    let t = setup().await;
    let live = async || -> Vec<(String, Option<String>)> {
        sqlx::query_as("SELECT url, read_from FROM documents WHERE deleted_at IS NULL ORDER BY url COLLATE \"C\"")
            .fetch_all(&t.s.db.pool)
            .await
            .unwrap()
    };
    let is = |url: &str, from: Option<&str>| (url.to_string(), from.map(String::from));
    for round in 0..6 {
        // The archive page is being stored while the original is saved.
        t.s.db.run("DELETE FROM jobs").await;
        t.s.db.run("DELETE FROM documents").await;
        t.send(Way::Page, SHORT, PAGE).await;
        let (state, session) = (t.s.state.clone(), t.session.clone());
        let save = async move {
            let body = json!({ "url": ORIGINAL, "html": plain_page() });
            assert_eq!(ask(state, session, "POST", "/api/documents/html".into(), body).await, 200);
        };
        if round % 2 == 0 {
            both_at_once(&t, one_job(another_server(&t)), save).await;
            t.work().await;
            // The save found the document under its new address.
            assert_eq!(live().await, [is(ORIGINAL, Some(SHORT))], "round {round}");
        } else {
            both_at_once(&t, save, one_job(another_server(&t))).await;
            t.work().await;
            assert_eq!(live().await, [is(SHORT, None), is(ORIGINAL, None)], "round {round}");
        }

        // Two copies of one original.
        t.s.db.run("DELETE FROM jobs").await;
        t.s.db.run("DELETE FROM documents").await;
        t.send(Way::Page, SHORT, PAGE).await;
        t.send(Way::Page, LONG, PAGE).await;
        both_at_once(&t, one_job(another_server(&t)), one_job(another_server(&t))).await;
        t.work().await;
        let found = live().await;
        assert!(
            found == [is(LONG, None), is(ORIGINAL, Some(SHORT))] || found == [is(SHORT, None), is(ORIGINAL, Some(LONG))],
            "round {round}: {found:?}"
        );

        // Two copies of one original that failed. One fills it in, and the other stays as it is, with its text.
        t.s.db.run("DELETE FROM jobs").await;
        failed_original(&t).await;
        t.send(Way::Page, SHORT, PAGE).await;
        t.send(Way::Page, LONG, PAGE).await;
        both_at_once(&t, one_job(another_server(&t)), one_job(another_server(&t))).await;
        t.work().await;
        let filled: (String, Option<String>, String, String) =
            sqlx::query_as("SELECT status, read_from, note, location FROM documents WHERE id = 'mine'")
                .fetch_one(&t.s.db.pool)
                .await
                .unwrap();
        let (from, other) = if filled.1.as_deref() == Some(SHORT) { (SHORT, LONG) } else { (LONG, SHORT) };
        assert_eq!(filled, ("ready".into(), Some(from.into()), "My note".into(), "archive".into()), "round {round}");
        let rest: Vec<(String, Option<String>, String, bool)> =
            sqlx::query_as("SELECT url, read_from, status, content_html LIKE '%<p>%' FROM documents WHERE id != 'mine'")
                .fetch_all(&t.s.db.pool)
                .await
                .unwrap();
        assert_eq!(rest, [(other.to_string(), None, "ready".to_string(), true)], "round {round}");
    }
}

/// An original that is in the library but failed, with things of the user on it. Its address has other parts that do not count.
async fn failed_original(t: &Setup) {
    t.s.db.run("DELETE FROM documents").await;
    t.has("a", "mine", &format!("{ORIGINAL}/?utm_source=x"), "archive", false).await;
    t.s.db.run(
        "UPDATE documents SET status = 'failed', error = 'The site answered 403.', content_html = '', title = url, note = 'My note', saved_at = now() - interval '9 days' WHERE id = 'mine'",
    )
    .await;
    t.s.db.run("INSERT INTO doc_tags (doc_id, name) VALUES ('mine', 'old')").await;
}

const TAGS: &str = "SELECT count(*) FROM doc_tags WHERE doc_id = 'mine' AND name IN ('old', 'new')";
const AT_THE_TOP: &str = "SELECT count(*) FROM documents WHERE id = 'mine' AND saved_at > now() - interval '1 day'";

/// The one document is the original, with the text of the copy and all that it had.
async fn is_filled(t: &Setup, from: &str, what: &str) {
    assert_eq!(t.s.db.count(DOCS).await, 1, "{what}");
    let doc = t.call("GET", "/api/documents/mine", json!(null)).await;
    assert_eq!(addresses(&doc), (Some(format!("{ORIGINAL}/?utm_source=x").as_str()), Some(from)), "{what}");
    is_the_original(&doc);
    assert_eq!((&doc["error"], &doc["location"], &doc["note"]), (&json!(null), &json!("archive"), &json!("My note")), "{what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_fills_in_an_original_that_failed() {
    let t = setup().await;
    for way in [Way::Link, Way::Page, Way::TokenPage] {
        for url in [SHORT, LONG, WAYBACK] {
            let what = format!("{way:?} {url}");
            failed_original(&t).await;
            let sent = t.send(way, url, &html_of(url)).await;
            t.s.db.run("INSERT INTO doc_tags (doc_id, name) SELECT id, 'new' FROM documents WHERE id != 'mine'").await;
            let placeholder: String =
                sqlx::query_scalar("SELECT id FROM documents WHERE id != 'mine'").fetch_one(&t.s.db.pool).await.unwrap();
            let first = t.call("GET", "/api/sync", json!(null)).await;
            t.work().await;
            is_filled(&t, url, &what).await;
            assert_eq!((t.s.db.count(TAGS).await, t.s.db.count(AT_THE_TOP).await), (2, 1), "{what}");
            assert_eq!(sent == json!({ "saved": true }), way == Way::TokenPage);
            let state: (bool, String) =
                sqlx::query_as("SELECT from_token, read_from_key FROM documents").fetch_one(&t.s.db.pool).await.unwrap();
            assert_eq!(state, (way == Way::TokenPage, address::key(url)), "{what}");
            // The job went with its document, and the one for the images is that of the original.
            assert_eq!(
                t.s.db.count("SELECT count(*) FROM jobs WHERE doc_id != 'mine'").await
                    + t.s.db.count("SELECT count(*) FROM supplied_html").await,
                0
            );
            assert_eq!(
                t.s.db.count("SELECT count(*) FROM jobs WHERE doc_id = 'mine' AND kind = 'fetch_images' AND status = 'done'").await,
                1,
                "{what}"
            );
            // It is found by its new text.
            assert_eq!(
                t.call("GET", "/api/documents?q=page%20words", json!(null)).await.as_array().unwrap().len(),
                usize::from(url == WAYBACK),
                "{what}"
            );
            // One round of a sync has both.
            let next = t.call("GET", &format!("/api/sync?since={}", first["upto"]), json!(null)).await;
            assert_eq!(
                (&next["deleted"]["documents"], next["documents"].as_array().unwrap().len()),
                (&json!([placeholder]), 1),
                "{what}: {next}"
            );
            let (row, old) = (&next["documents"][0], first["documents"].as_array().unwrap().iter().find(|d| d["id"] == "mine").unwrap());
            assert_eq!((&row["id"], &row["status"], &row["read_from"]), (&json!("mine"), &json!("ready"), &json!(url)));
            assert!(row["content_rev"].as_i64() > old["content_rev"].as_i64());

            for again in [Way::Link, Way::Page, Way::TokenPage] {
                for address in [url, ORIGINAL] {
                    t.save(again, address).await;
                    is_filled(&t, url, &format!("{what}, then {again:?} {address}")).await;
                }
            }
        }
    }
}

/// What the document of the copy keeps, and why. `change` comes before the page is read.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_does_not_fill_in_the_original() {
    let t = setup().await;
    let copy = "id != 'mine'";
    for (way, why, change, swapped) in [
        (Way::Page, "ready", "UPDATE documents SET status = 'ready' WHERE id = 'mine'", false),
        (Way::Page, "processing", "UPDATE documents SET status = 'processing' WHERE id = 'mine'", false),
        (Way::Page, "a PDF", "UPDATE documents SET category = 'pdf' WHERE id = 'mine'", false),
        (Way::Page, "in the Trash", "UPDATE documents SET deleted_at = now() WHERE id = 'mine'", true),
        (Way::Page, "in the Feed", "UPDATE documents SET location = 'feed' WHERE id = 'mine'", true),
        (Way::Page, "a note", "UPDATE documents SET note = 'x' WHERE id != 'mine'", false),
        (Way::Page, "an edit", "UPDATE documents SET edited_fields = '{title}' WHERE id != 'mine'", false),
        (Way::Page, "a place", "UPDATE documents SET reading_progress = 0.5 WHERE id != 'mine'", false),
        (Way::Page, "a public link", "INSERT INTO shares (doc_id, user_id, token_hash, created_at) SELECT id, user_id, 'x', now() FROM documents WHERE id != 'mine'", false),
        (Way::Page, "a highlight", "INSERT INTO highlights (id, doc_id, text, color, start_offset, end_offset, created_at, updated_at) SELECT 'h', id, 'x', 'yellow', 0, 1, now(), now() FROM documents WHERE id != 'mine'", false),
    ] {
        failed_original(&t).await;
        t.send(way, SHORT, PAGE).await;
        t.s.db.run(change).await;
        let mine = "SELECT to_jsonb(d) - 'rev' FROM documents d WHERE id = 'mine'";
        let before: Value = sqlx::query_scalar(mine).fetch_one(&t.s.db.pool).await.unwrap();
        t.work().await;
        assert_eq!(sqlx::query_scalar::<_, Value>(mine).fetch_one(&t.s.db.pool).await.unwrap(), before, "{why}");
        let found: Vec<(String, Option<String>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!("SELECT url, read_from FROM documents WHERE {copy}"))).fetch_all(&t.s.db.pool).await.unwrap();
        let want = if swapped { (ORIGINAL.to_string(), Some(SHORT.to_string())) } else { (SHORT.to_string(), None) };
        assert_eq!(found, [want], "{why}");
    }
    // That of another user.
    t.s.db.user("b").await;
    failed_original(&t).await;
    t.s.db.run("UPDATE documents SET user_id = 'b' WHERE id = 'mine'").await;
    t.save(Way::Page, SHORT).await;
    assert_eq!(addresses(&t.doc().await), (Some(ORIGINAL), Some(SHORT)));
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE id = 'mine' AND status = 'failed'").await, 1);

    // An item of a feed.
    failed_original(&t).await;
    t.has("a", "item", SHORT, "feed", false).await;
    t.call("POST", "/api/documents/item/full-text", json!(null)).await;
    t.work().await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE (id = 'mine' AND status = 'failed') OR (id = 'item' AND full_text = 'done' AND read_from IS NULL)").await, 2);
}

/// The copy failed too, and gets its page later.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_failed_before_fills_in_the_original() {
    let t = setup().await;
    for way in [Way::Link, Way::Page, Way::TokenPage] {
        failed_original(&t).await;
        t.closed.store(true, Relaxed);
        t.save(Way::Link, SHORT).await;
        let copy = t.doc().await;
        assert_eq!(copy["status"], "failed");
        t.closed.store(false, Relaxed);
        if way == Way::Link {
            t.call("POST", &format!("/api/documents/{}/retry", copy["id"].as_str().unwrap()), json!(null)).await;
            t.work().await;
        } else {
            t.save(way, SHORT).await;
        }
        is_filled(&t, SHORT, &format!("{way:?}")).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_filled_original_keeps() {
    let t = setup().await;
    let title = async || t.call("GET", "/api/documents/mine", json!(null)).await["title"].clone();
    for way in [Way::Page, Way::TokenPage] {
        // An edit and a public link stay.
        failed_original(&t).await;
        t.call("PATCH", "/api/documents/mine", json!({ "title": "My title", "site_name": "My site" })).await;
        t.s.db.run("INSERT INTO shares (doc_id, user_id, token_hash, created_at) VALUES ('mine', 'a', 'x', now())").await;
        t.save(way, SHORT).await;
        let doc = t.call("GET", "/api/documents/mine", json!(null)).await;
        assert_eq!((&doc["title"], &doc["site_name"], &doc["status"]), (&json!("My title"), &json!("My site"), &json!("ready")), "{way:?}");
        assert_eq!((t.s.db.count(DOCS).await, t.s.db.count("SELECT count(*) FROM shares WHERE doc_id = 'mine'").await), (1, 1));

        // The title of an import is provisional, and one from anywhere else is not, as when the page of the original is sent.
        for (imported, want) in [(true, "Reading a tide table & a chart"), (false, "From a list")] {
            failed_original(&t).await;
            t.s.db.run("UPDATE documents SET title = 'From a list' WHERE id = 'mine'").await;
            if imported {
                t.s.db.run("WITH i AS (INSERT INTO imports (user_id, format, created_at) VALUES ('a', 'text', now()) RETURNING id) UPDATE documents SET import_id = i.id FROM i WHERE documents.id = 'mine'").await;
            }
            t.save(way, SHORT).await;
            assert_eq!((title().await, t.s.db.count(DOCS).await), (json!(want), 1), "{way:?} {imported}");
        }

        // A page without a title: the one from the client, and else the address of the original.
        let page = PAGE.replace("<title>Reading a tide table &amp; a chart</title>", "").replace("<h1", "<p").replace("</h1>", "</p>");
        let token = if way == Way::Page { &t.session } else { &t.phone };
        for (given, want) in [(json!("From the client"), "From the client".to_string()), (json!(null), format!("{ORIGINAL}/?utm_source=x"))]
        {
            failed_original(&t).await;
            let (status, _) =
                t.s.json(Some(token), "POST", "/api/documents/html", json!({ "url": SHORT, "html": page, "title": given })).await;
            assert_eq!(status, 200);
            t.work().await;
            assert_eq!((title().await, t.s.db.count(DOCS).await), (json!(want), 1), "{way:?}");
        }
    }
    // A link from a token.
    failed_original(&t).await;
    let (status, _) = t.s.json(Some(&t.phone), "POST", "/api/documents", json!({ "url": SHORT, "tags": ["new"] })).await;
    assert_eq!(status, 200);
    t.work().await;
    is_filled(&t, SHORT, "link from a token").await;
    assert_eq!(t.s.db.count(TAGS).await, 2);

    // A copy from an import does not move the original to the top.
    failed_original(&t).await;
    t.send(Way::Page, SHORT, PAGE).await;
    t.s.db.run("WITH i AS (INSERT INTO imports (user_id, format, created_at) VALUES ('a', 'text', now()) RETURNING id) UPDATE documents SET import_id = i.id FROM i WHERE documents.id != 'mine'").await;
    t.work().await;
    is_filled(&t, SHORT, "import").await;
    assert_eq!(t.s.db.count(AT_THE_TOP).await, 0);
}

/// An older library can have two documents with one address. The one that a save would take counts, and no other.
#[tokio::test(flavor = "multi_thread")]
async fn two_documents_with_the_original() {
    let t = setup().await;
    for (exact_failed, filled) in [(true, true), (false, false)] {
        failed_original(&t).await;
        // The original comes from the page without the other parts, so this one has exactly that address.
        t.has("a", "exact", ORIGINAL, "later", false).await;
        if exact_failed {
            t.s.db.run("UPDATE documents SET status = 'failed', content_html = '' WHERE id = 'exact'").await;
        }
        t.save(Way::Page, SHORT).await;
        assert_eq!(t.s.db.count(DOCS).await, if filled { 2 } else { 3 });
        assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE id = 'exact' AND read_from IS NOT NULL").await, i64::from(filled));
        assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE id = 'mine' AND status = 'failed'").await, 1);
    }
}

/// The user asks for the original again while the copy is being stored. Whoever comes first has the document.
#[tokio::test(flavor = "multi_thread")]
async fn the_original_is_tried_again_at_the_same_time() {
    let t = setup().await;
    for round in 0..6 {
        t.s.db.run("DELETE FROM jobs").await;
        failed_original(&t).await;
        t.send(Way::Page, SHORT, PAGE).await;
        let copy_first = round % 2 == 0;
        let (state, session) = (t.s.state.clone(), t.session.clone());
        let retry = async move {
            let status = ask(state, session, "POST", "/api/documents/mine/retry".into(), json!(null)).await;
            assert_eq!(status, if copy_first { 400 } else { 200 });
        };
        let store = one_job(another_server(&t));
        if copy_first {
            both_at_once(&t, store, retry).await;
            assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'fetch_article'").await, 0);
            t.work().await;
            is_filled(&t, SHORT, "copy first").await;
        } else {
            both_at_once(&t, retry, store).await;
            t.work().await;
            // The site of the original has nothing, so it failed again.
            assert_eq!(addresses(&t.doc().await), (Some(SHORT), None));
            assert_eq!(
                t.s.db.count("SELECT count(*) FROM documents WHERE id = 'mine' AND status = 'failed' AND read_from IS NULL").await,
                1
            );
        }
    }
}

/// The user moves the copy to the Trash after its page was read, and before it is stored.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_goes_to_the_trash_fills_in_nothing() {
    let t = setup().await;
    failed_original(&t).await;
    t.send(Way::Page, SHORT, PAGE).await;
    let copy: String = sqlx::query_scalar("SELECT id FROM documents WHERE id != 'mine'").fetch_one(&t.s.db.pool).await.unwrap();
    let (state, session, uri) = (t.s.state.clone(), t.session.clone(), format!("/api/documents/{copy}"));
    let remove = async move { assert_eq!(ask(state, session, "DELETE", uri, json!(null)).await, 200) };
    both_at_once(&t, remove, one_job(another_server(&t))).await;
    t.work().await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE id = 'mine' AND status = 'failed' AND read_from IS NULL").await, 1);
    // It got its text there, so the job came as far as the store.
    let kept: (String, bool, String) = sqlx::query_as("SELECT url, deleted_at IS NOT NULL, status FROM documents WHERE id != 'mine'")
        .fetch_one(&t.s.db.pool)
        .await
        .unwrap();
    assert_eq!(kept, (SHORT.to_string(), true, "ready".to_string()));
}

/// The popup moves the copy while the server reads it. The original goes there too, but else it stays where it is.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_was_moved_moves_the_original() {
    let t = setup().await;
    let location =
        async || sqlx::query_scalar::<_, String>("SELECT location FROM documents WHERE id = 'mine'").fetch_one(&t.s.db.pool).await.unwrap();
    for way in [Way::Link, Way::Page, Way::TokenPage] {
        for (at, to, want) in [
            ("archive", None, "archive"),
            ("archive", Some("later"), "later"),
            ("later", Some("archive"), "archive"),
            ("inbox", None, "inbox"),
        ] {
            failed_original(&t).await;
            sqlx::query("UPDATE documents SET location = $1 WHERE id = 'mine'").bind(at).execute(&t.s.db.pool).await.unwrap();
            t.send(way, SHORT, PAGE).await;
            let copy: (String, String) =
                sqlx::query_as("SELECT id, location FROM documents WHERE id != 'mine'").fetch_one(&t.s.db.pool).await.unwrap();
            assert_eq!(copy.1, "inbox");
            if let Some(to) = to {
                let uri = format!("/api/documents/{}", copy.0);
                t.call("PATCH", &uri, json!({ "location": to })).await;
            }
            t.work().await;
            assert_eq!(t.s.db.count(DOCS).await, 1);
            assert_eq!(location().await, want, "{way:?} {at} {to:?}");
        }
    }
    // Saved to another place than the original, and not moved after that.
    failed_original(&t).await;
    let (status, _) =
        t.s.json(Some(&t.session), "POST", "/api/documents/html", json!({ "url": SHORT, "html": PAGE, "location": "later" })).await;
    assert_eq!(status, 200);
    t.work().await;
    assert_eq!((t.s.db.count(DOCS).await, location().await), (1, "archive".to_string()));
}
