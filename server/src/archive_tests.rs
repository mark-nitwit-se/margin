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
    let body = format!("<article><p>{0}</p><p><a href=\"https://archive.ph/o/kEUja/https://e.example.com/\">x</a> {0}</p></article>", words());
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
        let to = |address: &str| format!("HTTP/1.1 302 Found\r\nLocation: {address}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes();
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
        let id: String = sqlx::query_scalar("SELECT id FROM documents WHERE id != 'mine' AND user_id = 'a'").fetch_one(&self.s.db.pool).await.unwrap();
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
    assert!(html.contains("href=\"https://almanac.example.org/moon") && !html.contains("/o/kEUja") && !html.contains("Saved from"), "{html}");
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
                assert_eq!((&doc["site_name"], &doc["published_at"], &doc["image_url"]), (&json!("journal.example.com"), &json!(null), &json!(null)), "{what}");
            }
            let keys: (String, String) = sqlx::query_as("SELECT url_key, read_from_key FROM documents").fetch_one(&t.s.db.pool).await.unwrap();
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
        assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE id = 'mine' AND read_from IS NULL AND content_html = '<p>My text</p>'").await, 1);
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
    assert_eq!((&doc["site_name"], &doc["title"], addresses(&doc)), (&json!("My name for it"), &json!("My title"), (Some(ORIGINAL), Some(SHORT))));

    // A page without a title has its address in the place of one, and that is the new one.
    t.s.db.run("DELETE FROM documents").await;
    t.send(Way::Page, SHORT, &PAGE.replace("<title>Reading a tide table &amp; a chart</title>", "").replace("<h1", "<p").replace("</h1>", "</p>")).await;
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
    assert!(row["rev"].as_i64() > first["documents"][0]["rev"].as_i64() && row["content_rev"].as_i64() > first["documents"][0]["content_rev"].as_i64());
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

/// Two saves that end in the same address never make two documents with it. Inside one server the turns of the user (`db::change`) already
/// keep two changes apart, so each side has turns of its own here, like two servers: only the locks in the database are left.
#[tokio::test(flavor = "multi_thread")]
async fn an_original_is_given_once() {
    let t = setup().await;
    let another_server = || crate::AppState { turns: Default::default(), jobs: Default::default(), ..t.s.state.clone() };
    // Runs one job to its end.
    let one_job = |state: crate::AppState| async move {
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let done = "SELECT count(*) FROM jobs WHERE kind = 'read_html' AND status = 'done'";
        let before: i64 = sqlx::query_scalar(done).fetch_one(&state.db).await.unwrap();
        let worker = tokio::spawn(jobs::run_worker(state.clone(), jobs::Config::from_env(), stopped));
        for _ in 0..300 {
            if sqlx::query_scalar::<_, i64>(done).fetch_one(&state.db).await.unwrap() > before {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        stop.send(true).unwrap();
        worker.await.unwrap();
    };
    let live = async || -> Vec<(String, Option<String>)> {
        sqlx::query_as("SELECT url, read_from FROM documents WHERE deleted_at IS NULL ORDER BY url COLLATE \"C\"").fetch_all(&t.s.db.pool).await.unwrap()
    };
    let is = |url: &str, from: Option<&str>| (url.to_string(), from.map(String::from));
    for round in 0..6 {
        // The archive page is being stored while the original is saved.
        t.s.db.run("DELETE FROM jobs").await;
        t.s.db.run("DELETE FROM documents").await;
        t.send(Way::Page, SHORT, PAGE).await;
        let (state, session) = (t.s.state.clone(), t.session.clone());
        let save = async move {
            use tower::ServiceExt;
            let body = json!({ "url": ORIGINAL, "html": plain_page() }).to_string();
            let request = axum::http::Request::post("/api/documents/html").header("authorization", format!("Bearer {session}")).header("content-type", "application/json");
            let answer = crate::api::routes(&state).0.with_state(state.clone()).oneshot(request.body(axum::body::Body::from(body)).unwrap()).await.unwrap();
            assert_eq!(answer.status(), 200);
        };
        if round % 2 == 0 {
            both_at_once(&t, one_job(another_server()), save).await;
            t.work().await;
            // The save found the document under its new address.
            assert_eq!(live().await, [is(ORIGINAL, Some(SHORT))], "round {round}");
        } else {
            both_at_once(&t, save, one_job(another_server())).await;
            t.work().await;
            assert_eq!(live().await, [is(SHORT, None), is(ORIGINAL, None)], "round {round}");
        }

        // Two copies of one original.
        t.s.db.run("DELETE FROM jobs").await;
        t.s.db.run("DELETE FROM documents").await;
        t.send(Way::Page, SHORT, PAGE).await;
        t.send(Way::Page, LONG, PAGE).await;
        both_at_once(&t, one_job(another_server()), one_job(another_server())).await;
        t.work().await;
        let found = live().await;
        assert!(found == [is(LONG, None), is(ORIGINAL, Some(SHORT))] || found == [is(SHORT, None), is(ORIGINAL, Some(LONG))], "round {round}: {found:?}");
    }
}
