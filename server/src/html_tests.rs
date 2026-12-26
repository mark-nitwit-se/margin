//! Pages that a client sends as HTML (the browser extension), from the request to the article.

use crate::testdb::{Send, TestDb, TestServer};
use crate::{api, jobs};
use serde_json::{json, Value};
use std::time::Duration;

/// Nothing listens there. A job that fetches this page fails, and tries again later.
const URL: &str = "http://127.0.0.1:1/members/letter?id=7";

const WAITING: &str = "SELECT count(*) FROM jobs WHERE status IN ('queued', 'running')";
const STORED: &str = "SELECT count(*) FROM supplied_html";
const FETCHES: &str = "SELECT count(*) FROM jobs WHERE kind = 'fetch_article'";

fn page(title: &str, body: &str) -> String {
    format!("<html><head><title>{title}</title></head><body><nav><a href=\"/\">Home</a></nav><article><p>{0}</p>{body}<p>{0}</p></article></body></html>", "Words of the page. ".repeat(60))
}

struct Setup {
    s: TestServer,
    token: String,
}

impl Setup {
    async fn new() -> Setup {
        let s = TestServer::new(TestDb::new().await);
        let token = s.session(&s.db.user("a").await).await;
        Setup { s, token }
    }

    async fn send(&self, body: Value) -> (u16, Value) {
        self.s.json(Some(&self.token), "POST", "/api/documents/html", body).await
    }

    async fn save(&self, body: Value) -> Value {
        let (status, v) = self.send(body).await;
        assert_eq!(status, 200, "{v}");
        v
    }

    async fn call(&self, method: &str, path: &str) -> Value {
        let (status, v) = self.s.json(Some(&self.token), method, path, json!(null)).await;
        assert_eq!(status, 200, "{method} {path}: {v}");
        v
    }

    async fn doc(&self, v: &Value) -> Value {
        self.call("GET", &format!("/api/documents/{}", v["id"].as_str().unwrap())).await
    }

    /// Runs the worker until no document is being read. Image jobs run too, and fail to find their images.
    async fn work(&self) {
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let worker = tokio::spawn(jobs::run_worker(self.s.state.clone(), jobs::Config::from_env(), stopped));
        for _ in 0..400 {
            if self.s.db.count(WAITING).await == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        stop.send(true).unwrap();
        worker.await.unwrap();
        assert_eq!(self.s.db.count(WAITING).await, 0);
    }

    async fn fail(&self, doc: &Value) {
        sqlx::query("UPDATE documents SET status = 'failed', error = 'x' WHERE id = $1").bind(doc["id"].as_str()).execute(&self.s.db.pool).await.unwrap();
        self.s.db.run("DELETE FROM jobs").await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_supplied_page_becomes_an_article_without_a_fetch() {
    let t = Setup::new().await;
    let html = page(
        "The letter",
        "<p onclick=\"steal()\">Read <a href=\"../more\">more</a> and \0<a href=\"javascript:steal()\">this</a></p><script>steal()</script><img src=\"/a.png\" onerror=\"steal()\"><img src=\"b.png\">",
    );
    let v = t.save(json!({ "url": format!(" {URL} "), "html": html, "title": "Tab title", "location": "later" })).await;
    assert_eq!(
        (&v["status"], &v["title"], &v["location"], &v["url"], &v["already_saved"], &v["category"], &v["site_name"]),
        (&json!("processing"), &json!("Tab title"), &json!("later"), &json!(URL), &json!(false), &json!("article"), &json!("127.0.0.1"))
    );
    // The handler does not read the page. The HTML waits with its job.
    assert_eq!(t.s.db.count(STORED).await, 1);
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'read_html' AND status = 'queued' AND priority = 0 AND user_id = 'a'").await, 1);

    t.work().await;
    let doc = t.doc(&v).await;
    assert_eq!((&doc["status"], &doc["error"], &doc["title"]), (&json!("ready"), &json!(null), &json!("The letter")));
    assert!(doc["word_count"].as_i64().unwrap() > 480);
    let html = doc["content_html"].as_str().unwrap();
    for bad in ["script", "steal", "onclick", "onerror", "\0"] {
        assert!(!html.contains(bad), "{bad} in {html}");
    }
    for good in ["href=\"http://127.0.0.1:1/more\"", "src=\"http://127.0.0.1:1/a.png\"", "src=\"http://127.0.0.1:1/members/b.png\""] {
        assert!(html.contains(good), "no {good} in {html}");
    }
    assert_eq!(t.s.db.count(STORED).await, 0);
    assert_eq!(t.s.db.count(FETCHES).await, 0);
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'read_html' AND status = 'done' AND attempts = 1").await, 1);
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'fetch_images' AND priority = 2").await, 1);
    // The search knows the new text.
    assert_eq!(t.call("GET", "/api/documents?q=words").await.as_array().unwrap().len(), 1);

    // Another user does not reach it, and their save of the same address is a document of their own.
    let b = t.s.session(&t.s.db.user("b").await).await;
    let id = v["id"].as_str().unwrap();
    assert_eq!(t.s.json(Some(&b), "GET", &format!("/api/documents/{id}"), json!(null)).await.0, 404);
    let (status, theirs) = t.s.json(Some(&b), "POST", "/api/documents/html", json!({ "url": URL, "html": page("B", "") })).await;
    assert_eq!((status, &theirs["already_saved"]), (200, &json!(false)));
    assert_ne!(theirs["id"], v["id"]);
    assert_eq!(t.s.json(None, "POST", "/api/documents/html", json!({ "url": URL, "html": "x" })).await.0, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_title_of_a_supplied_page() {
    let t = Setup::new().await;
    let save = |n: u32, title: Value, html: String| t.save(json!({ "url": format!("{URL}{n}"), "title": title, "html": html }));
    let no_title = page("", "").replace("<title></title>", "");
    let (a, b) = (save(1, json!("From the tab"), no_title.clone()).await, save(2, json!(" "), no_title).await);
    let c = save(3, json!("From the tab"), page("From the page", "")).await;
    assert_eq!(b["title"], format!("{URL}2"));
    // The user gives a title while the job waits.
    t.s.json(Some(&t.token), "PATCH", &format!("/api/documents/{}", c["id"].as_str().unwrap()), json!({ "title": "Mine" })).await;
    t.work().await;
    assert_eq!(t.doc(&a).await["title"], "From the tab");
    assert_eq!(t.doc(&b).await["title"], format!("{URL}2"));
    assert_eq!(t.doc(&c).await["title"], "Mine");
}

#[tokio::test]
async fn requests_that_are_not_good() {
    let t = Setup::new().await;
    let large = "This page is too large. Margin accepts pages up to 10 MB.";
    let address = "This is not the address of a web page. It must start with http:// or https://.";
    for (body, error) in [
        (json!({ "url": URL, "html": "x".repeat(api::MAX_HTML + 1) }), large),
        // Over the limit of the request.
        (json!({ "url": URL, "html": "x".repeat(13 * 1024 * 1024) }), large),
        (json!({ "url": "example.com", "html": "<p>x</p>" }), address),
        (json!({ "url": "chrome://settings", "html": "<p>x</p>" }), address),
        (json!({ "url": "file:///etc/hosts", "html": "<p>x</p>" }), address),
        (json!({ "url": "https://", "html": "<p>x</p>" }), address),
        (json!({ "url": URL, "html": " \n" }), "This page is empty."),
        (json!({ "url": URL, "html": "<p>x</p>", "location": "moon" }), "unknown location"),
        (json!({ "url": URL }), "The request must be JSON with a url and html."),
    ] {
        assert_eq!(t.send(body).await, (400, json!({ "error": error })));
    }
    assert_eq!(t.s.send(Some(&t.token), "POST", "/api/documents/html", Send::Nothing).await.0, 400);
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await, 0);
    assert_eq!(t.s.db.count(STORED).await, 0);
    // The largest page is good.
    t.save(json!({ "url": URL, "html": "x".repeat(api::MAX_HTML) })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_without_an_article_fails_and_retry_asks_the_site() {
    let t = Setup::new().await;
    let v = t.save(json!({ "url": URL, "html": "<html><head><title>T</title></head><body><script>app()</script></body></html>" })).await;
    t.work().await;
    let doc = t.doc(&v).await;
    assert_eq!((&doc["status"], &doc["error"]), (&json!("failed"), &json!("Margin could not find an article on this page.")));
    assert_eq!((t.s.db.count(STORED).await, t.s.db.count(FETCHES).await), (0, 0));
    let id = v["id"].as_str().unwrap();
    assert_eq!(t.call("POST", &format!("/api/documents/{id}/retry")).await["status"], "processing");
    assert_eq!(t.s.db.count(FETCHES).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_address_that_is_saved_already() {
    let t = Setup::new().await;
    let v = t.save(json!({ "url": URL, "html": page("First", "") })).await;
    // Before the job ran: the page that came first is the one that counts.
    let again = t.save(json!({ "url": URL, "html": page("Second", ""), "title": "Second", "location": "archive" })).await;
    assert_eq!((&again["id"], &again["already_saved"], &again["status"], &again["location"]), (&v["id"], &json!(true), &json!("processing"), &json!("inbox")));
    assert_eq!(t.s.db.count(STORED).await, 1);
    t.work().await;
    let before = t.doc(&v).await;
    assert_eq!(before["title"], "First");

    let again = t.save(json!({ "url": URL, "html": page("Second", "<p>new</p>"), "title": "Second", "location": "archive" })).await;
    assert_eq!((&again["id"], &again["already_saved"], &again["status"], &again["location"]), (&v["id"], &json!(true), &json!("ready"), &json!("inbox")));
    assert_eq!((t.s.db.count(STORED).await, t.s.db.count(WAITING).await), (0, 0));
    let after = t.doc(&v).await;
    assert_eq!((&after["content_html"], &after["title"]), (&before["content_html"], &before["title"]));
    assert!(after["saved_at"].as_str() > before["saved_at"].as_str(), "it moves to the top, as with an address");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_document_is_read_from_the_supplied_page() {
    let t = Setup::new().await;
    let by_address = |n: u32| {
        let body = json!({ "url": format!("{URL}{n}") });
        async { t.s.json(Some(&t.token), "POST", "/api/documents", body).await.1 }
    };
    let (plain, named, pdf) = (by_address(1).await, by_address(2).await, by_address(3).await);
    assert!(plain.get("already_saved").is_none());
    t.s.json(Some(&t.token), "PATCH", &format!("/api/documents/{}", named["id"].as_str().unwrap()), json!({ "title": "Mine" })).await;
    for doc in [&plain, &named, &pdf] {
        t.fail(doc).await;
    }
    for (n, doc, first, last) in [(1, &plain, "Tab", "Page"), (2, &named, "Mine", "Mine")] {
        let v = t.save(json!({ "url": format!("{URL}{n}"), "html": page("Page", ""), "title": "Tab" })).await;
        assert_eq!((&v["id"], &v["already_saved"], &v["status"], &v["error"], &v["title"]), (&doc["id"], &json!(false), &json!("processing"), &json!(null), &json!(first)));
        t.work().await;
        let v = t.doc(doc).await;
        assert_eq!((&v["status"], &v["title"]), (&json!("ready"), &json!(last)));
        assert!(v["content_html"].as_str().unwrap().contains("Words of the page."));
    }
    assert_eq!((t.s.db.count(STORED).await, t.s.db.count(FETCHES).await), (0, 0));
    // A PDF is read from its file.
    t.s.db.run("UPDATE documents SET category = 'pdf' WHERE status = 'failed'").await;
    let v = t.save(json!({ "url": format!("{URL}3"), "html": page("Page", "") })).await;
    assert_eq!((&v["id"], &v["already_saved"]), (&pdf["id"], &json!(true)));
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'extract_pdf' AND status = 'queued'").await, 1);
    assert_eq!(t.s.db.count(STORED).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_html_goes_with_its_document() {
    let t = Setup::new().await;
    let v = t.save(json!({ "url": URL, "html": page("T", "") })).await;
    t.call("DELETE", &format!("/api/documents/{}?permanent=true", v["id"].as_str().unwrap())).await;
    assert_eq!(t.s.db.count(STORED).await, 0);
    // In the Trash when the job runs.
    let v = t.save(json!({ "url": URL, "html": page("T", "") })).await;
    t.call("DELETE", &format!("/api/documents/{}", v["id"].as_str().unwrap())).await;
    t.work().await;
    assert_eq!(t.s.db.count(STORED).await, 0);
}

/// A failure that can pass keeps the HTML for the next attempt, and so does a stop of the server.
#[tokio::test]
async fn the_html_stays_until_the_job_ends() {
    let t = Setup::new().await;
    t.save(json!({ "url": URL, "html": page("T", "") })).await;
    let conn = &mut *t.s.db.pool.acquire().await.unwrap();
    for attempt in 1..=jobs::MAX_ATTEMPTS {
        let job = jobs::claim_next(conn, chrono::Utc::now() + chrono::Duration::days(attempt), &[]).await.unwrap().unwrap();
        if attempt == 1 {
            jobs::put_back_job(conn, job.id).await.unwrap();
            assert_eq!(t.s.db.count(STORED).await, 1);
            jobs::claim_next(conn, chrono::Utc::now() + chrono::Duration::days(attempt), &[]).await.unwrap().unwrap();
        }
        jobs::fail(conn, job.id, "x", true, chrono::Utc::now()).await.unwrap();
        assert_eq!(t.s.db.count(STORED).await, (attempt < jobs::MAX_ATTEMPTS) as i64);
    }
}
