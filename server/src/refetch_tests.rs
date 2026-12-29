//! "Fetch again", from the request to the text and the highlights that the user keeps.

use crate::testdb::{TestDb, TestServer};
use crate::{db, jobs, net, refetch};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

const HN: &str = "news.ycombinator.com";
const OLD: &str = "<p>Alpha beta gamma.</p><p><img src=\"https://site.test/old.png\">Delta.</p>";

struct Setup {
    s: TestServer,
    token: String,
    /// What the site answers for each path, and 404 for the others. A test changes it between two fetches.
    pages: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    /// The paths that the site was asked for.
    asked: Arc<Mutex<Vec<String>>>,
    /// Each message lets the page `/slow` answer once.
    slow: mpsc::Sender<()>,
}

fn page(title: &str, body: &str) -> Vec<u8> {
    let head = format!(
        "<title>{title}</title><meta name=\"author\" content=\"New Author\"><meta property=\"article:published_time\" content=\"2024-05-06T07:08:09Z\">"
    );
    net::tests::page("text/html", &format!("<html><head>{head}</head><body><article>{body}</article></body></html>")).into_bytes()
}

/// A page with the words of the old one in it, and more before and after.
fn longer() -> Vec<u8> {
    let more = "Many more words of the new page, ".repeat(40);
    let images = "<img src=\"https://site.test/old.png\"><img src=\"https://site.test/new.png\">";
    page("New title", &format!("<p>{more}</p><p>Alpha beta gamma.</p><p>{images}Delta. Zebra.</p><script>alert(1)</script><p>{more}</p>"))
}

async fn setup() -> Setup {
    let pages = Arc::new(Mutex::new(HashMap::<String, Vec<u8>>::new()));
    let asked = Arc::new(Mutex::new(vec![]));
    let (answers, log) = (pages.clone(), asked.clone());
    let (slow, gate) = mpsc::channel();
    let gate = Mutex::new(gate);
    let port = net::tests::raw_site(move |head| {
        let path = head.split_whitespace().nth(1).unwrap().to_string();
        log.lock().unwrap().push(path.clone());
        if path == "/slow" {
            tokio::task::block_in_place(|| gate.lock().unwrap().recv_timeout(Duration::from_secs(30)).unwrap());
        }
        let known = answers.lock().unwrap().get(&path).cloned();
        known.unwrap_or_else(|| b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec())
    })
    .await;
    let mut s = TestServer::new(TestDb::new().await);
    s.state.http = net::tests::with_public_names([HN, "site.test", "web.archive.org"].map(|host| (host, port)).to_vec());
    let token = s.session(&s.db.user("a").await).await;
    Setup { s, token, pages, asked, slow }
}

impl Setup {
    fn site(&self, path: &str, answer: Vec<u8>) {
        self.pages.lock().unwrap().insert(path.into(), answer);
    }

    fn asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }

    /// An article that is ready, with `OLD` as its text.
    async fn article(&self, id: &str, url: Option<&str>) {
        sqlx::query(
            "INSERT INTO documents (user_id, id, url, title, author, excerpt, content_html, word_count, reading_progress, furthest_progress, saved_at, updated_at)
             VALUES ('a', $1, $2, 'Old title', 'Old Author', 'old', $3, 4, 0.5, 0.75, now(), now())",
        )
        .bind(id)
        .bind(url)
        .bind(OLD)
        .execute(&self.s.db.pool)
        .await
        .unwrap();
        db::index_doc(&mut self.s.db.pool.acquire().await.unwrap(), id, "Old title", None, "Alpha beta gamma. Delta.").await.unwrap();
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, v) = self.s.json(Some(&self.token), method, &format!("/api/documents/{path}"), body).await;
        assert_eq!(status, 200, "{method} {path}: {v}");
        v
    }

    async fn refused(&self, method: &str, path: &str, body: Value, status: u16, words: &str) {
        let (got, v) = self.s.json(Some(&self.token), method, &format!("/api/{path}"), body).await;
        assert_eq!(got, status, "{method} {path}: {v}");
        assert!(v["error"].as_str().unwrap().contains(words), "{v}");
    }

    async fn doc(&self, id: &str) -> Value {
        self.call("GET", id, json!(null)).await
    }

    /// Asks for a new version and fetches it.
    async fn fetch(&self, id: &str) -> Value {
        assert_eq!(self.call("POST", &format!("{id}/refetch"), json!(null)).await["refetch"], "pending");
        self.s.work().await;
        self.call("GET", &format!("{id}/refetch"), json!(null)).await
    }

    async fn highlight(&self, id: &str, body: Value) -> String {
        self.call("POST", &format!("{id}/highlights"), body).await["id"].as_str().unwrap().to_string()
    }

    async fn found(&self, q: &str) -> usize {
        let (status, v) = self.s.json(Some(&self.token), "GET", &format!("/api/documents?q={q}"), json!(null)).await;
        assert_eq!(status, 200, "{v}");
        v.as_array().unwrap().len()
    }

    /// The document has its old text and is ready.
    async fn is_old(&self, id: &str) {
        let d = self.doc(id).await;
        assert_eq!(
            (&d["content_html"], &d["status"], &d["error"], &d["title"], &d["reading_progress"], &d["word_count"]),
            (&json!(OLD), &json!("ready"), &json!(null), &json!("Old title"), &json!(0.5), &json!(4))
        );
    }

    async fn is(&self, sql: &'static str) {
        assert_eq!(self.s.db.count(sql).await, 1, "{sql}");
    }
}

/// `from` is the range in the old text.
fn place(id: &str, from: (i64, i64), start: i64, end: i64, text: &str) -> Value {
    json!({ "id": id, "from_start": from.0, "from_end": from.1, "start_offset": start, "end_offset": end, "text": text })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_version_waits_until_the_user_keeps_it() {
    let t = setup().await;
    t.article("one", Some("http://site.test/p")).await;
    t.s.db
        .run("INSERT INTO blobs (hash, size, media_type, created_at) VALUES ('h1', 1, 'image/png', now()), ('h2', 1, 'image/png', now())")
        .await;
    t.s.db.run("INSERT INTO document_images (user_id, doc_id, url, hash) VALUES ('a', 'one', 'https://site.test/old.png', 'h1'), ('a', 'one', 'https://site.test/gone.png', 'h2')").await;
    t.site("/p", longer());
    let words =
        t.highlight("one", json!({ "text": "beta gamma", "start_offset": 6, "end_offset": 16, "note": "n", "color": "blue" })).await;
    let same = t.highlight("one", json!({ "text": "Alpha", "start_offset": 0, "end_offset": 5 })).await;
    let image =
        t.highlight("one", json!({ "text": "a chart", "start_offset": 17, "end_offset": 17, "image": "https://site.test/old.png" })).await;
    t.s.db.run("UPDATE highlights SET updated_at = '2020-01-01'").await;

    let version = t.fetch("one").await;
    // Nothing of the document has changed.
    t.is_old("one").await;
    assert_eq!((t.found("zebra").await, t.doc("one").await["refetch"].clone()), (0, json!("ready")));
    assert_eq!((&version["state"], &version["title"], &version["author"]), (&json!("ready"), &json!("New title"), &json!("New Author")));
    assert!(version["word_count"].as_i64().unwrap() > 500 && version["fetched_at"].is_string() && version["error"].is_null(), "{version}");
    let html = version["content_html"].as_str().unwrap();
    assert!(html.contains("Zebra") && !html.contains("alert"));

    let id = version["id"].clone();
    let before = t.doc("one").await["content_rev"].as_i64().unwrap();
    let list = json!([
        place(&words, (6, 16), 106, 116, "beta  gamma"),
        place(&same, (0, 5), 0, 5, "Alpha"),
        place(&image, (17, 17), 120, 120, "other words")
    ]);
    let kept = t.call("POST", "one/refetch/keep", json!({ "version": id, "highlights": list })).await;
    // The answer is the stored text, which is exactly what the client looked at.
    assert_eq!((&kept["content_html"], &kept["refetch"]), (&version["content_html"], &json!(null)));
    assert_eq!((&kept["title"], &kept["author"], &kept["word_count"]), (&json!("New title"), &json!("New Author"), &version["word_count"]));
    assert_eq!((&kept["reading_progress"], &kept["furthest_progress"], &kept["highlight_count"]), (&json!(0.0), &json!(0.0), &json!(3)));
    assert_eq!((&kept["published_at"], &kept["status"]), (&json!("2024-05-06T07:08:09Z"), &json!("ready")));
    assert!(kept["content_rev"].as_i64().unwrap() > before);
    t.is("SELECT count(*) FROM documents WHERE id = 'one' AND published_time = '2024-05-06T07:08:09Z' AND replaced_rev = content_rev")
        .await;
    assert_eq!((t.found("zebra").await, t.found("old").await), (1, 0));
    t.is("SELECT count(*) FROM highlights WHERE text = 'beta  gamma' AND start_offset = 106 AND end_offset = 116 AND note = 'n' AND color = 'blue' AND updated_at > '2020-01-01'").await;
    t.is("SELECT count(*) FROM highlights WHERE text = 'a chart' AND start_offset = 120 AND end_offset = 120 AND image LIKE '%old.png'")
        .await;
    // One that did not move is not changed for those who ask for what changed.
    t.is("SELECT count(*) FROM highlights WHERE text = 'Alpha' AND start_offset = 0 AND updated_at = '2020-01-01'").await;
    // The copy of the image that is in both texts stays, and the others are fetched.
    t.is("SELECT count(*) FROM document_images WHERE doc_id = 'one'").await;
    t.is("SELECT count(*) FROM jobs WHERE kind = 'fetch_images' AND status = 'queued'").await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM refetches").await, 0);
    t.refused("GET", "documents/one/refetch", json!(null), 404, "not found").await;
    t.refused("POST", "documents/one/refetch/keep", json!({ "version": id, "highlights": [] }), 400, "not there any more").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_old_version_can_stay() {
    let t = setup().await;
    t.article("one", Some("http://site.test/p")).await;
    t.site("/p", longer());
    t.fetch("one").await;
    assert_eq!(t.call("DELETE", "one/refetch", json!(null)).await["refetch"], json!(null));
    t.is_old("one").await;
    // Also when another device was first.
    t.call("DELETE", "one/refetch", json!(null)).await;
    // While it is being fetched: the job then asks the site for nothing.
    let asked = t.asked();
    t.call("POST", "one/refetch", json!(null)).await;
    t.call("DELETE", "one/refetch", json!(null)).await;
    t.s.work().await;
    assert_eq!((t.asked(), t.s.db.count("SELECT count(*) FROM refetches").await), (asked, 0));
    t.is_old("one").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_fetch_at_a_time_and_a_new_one_after_it() {
    let t = setup().await;
    t.article("one", Some("http://site.test/p")).await;
    t.call("POST", "one/refetch", json!(null)).await;
    t.refused("POST", "documents/one/refetch", json!(null), 400, "already").await;
    let pending = t.call("GET", "one/refetch", json!(null)).await;
    assert_eq!((&pending["state"], &pending["content_html"]), (&json!("pending"), &json!(null)));
    t.refused("POST", "documents/one/refetch/keep", json!({ "version": pending["id"], "highlights": [] }), 400, "not there").await;
    t.s.work().await;
    // The page is not there. After that it is, and then it is another one.
    assert_eq!(t.doc("one").await["refetch"], "failed");
    t.site("/p", longer());
    let first = t.fetch("one").await;
    t.site("/p", page("Third", &"<p>Other words here.</p>".repeat(40)));
    let second = t.fetch("one").await;
    assert_eq!((&second["title"], first["id"] == second["id"]), (&json!("Third"), false));
    // The user looked at the first one.
    t.refused("POST", "documents/one/refetch/keep", json!({ "version": first["id"], "highlights": [] }), 400, "not there").await;
    t.is_old("one").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fetch_that_fails_leaves_the_article_alone() {
    let t = setup().await;
    let answer = |text: &str| text.as_bytes().to_vec();
    t.site("/pdf", net::tests::page("application/pdf", "%PDF-1.7\n%%EOF\n").into_bytes());
    t.site("/busy", answer("HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
    t.site("/empty", net::tests::page("text/html", "<html><body></body></html>").into_bytes());
    let bytes: Vec<u8> = page("Bytes", &format!("<p>{}</p>", "\u{1}a \u{1} ".repeat(300)));
    t.site("/binary", bytes.into_iter().map(|b| if b == 1 { 0xff } else { b }).collect());
    for (path, why) in [
        ("/gone", "404"),
        ("/pdf", "gives a PDF now"),
        ("/busy", ""),
        ("/empty", "could not find an article"),
        ("/binary", "could not find an article"),
    ] {
        t.article(path, Some(&format!("http://site.test{path}"))).await;
        let id = path.replace('/', "%2F");
        let version = t.fetch(&id).await;
        assert_eq!((&version["state"], &version["content_html"]), (&json!("failed"), &json!(null)), "{path}");
        let error = version["error"].as_str().unwrap();
        assert!(!error.is_empty() && error.contains(why), "{path}: {error}");
        t.is_old(&id).await;
        t.refused("POST", &format!("documents/{id}/refetch/keep"), json!({ "version": version["id"], "highlights": [] }), 400, "not there")
            .await;
        assert_eq!(t.call("DELETE", &format!("{id}/refetch"), json!(null)).await["refetch"], json!(null));
    }
    // A reason that can pass has the usual attempts.
    assert_eq!(t.asked.lock().unwrap().iter().filter(|p| *p == "/busy").count(), jobs::MAX_ATTEMPTS as usize);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_cannot_be_fetched_again() {
    let t = setup().await;
    t.article("one", Some("http://site.test/p")).await;
    t.article("none", None).await;
    t.article("mail", Some("mailto:a@example.com")).await;
    for (sql, id, why) in [
        ("SELECT 1", "none", "no web address"),
        ("SELECT 1", "mail", "no web address"),
        ("UPDATE documents SET category = 'pdf' WHERE id = 'one'", "one", "Only an article"),
        ("UPDATE documents SET category = 'rss' WHERE id = 'one'", "one", "Only an article"),
        ("UPDATE documents SET category = 'article', status = 'failed' WHERE id = 'one'", "one", "no text yet"),
        ("UPDATE documents SET status = 'processing' WHERE id = 'one'", "one", "no text yet"),
        ("UPDATE documents SET status = 'ready', deleted_at = now() WHERE id = 'one'", "one", "Trash"),
    ] {
        t.s.db.run(sql).await;
        t.refused("POST", &format!("documents/{id}/refetch"), json!(null), 400, why).await;
    }
    assert_eq!(t.s.db.count("SELECT (SELECT count(*) FROM refetches) + (SELECT count(*) FROM jobs)").await, 0);
    t.refused("POST", "documents/nothing/refetch", json!(null), 404, "not found").await;
    t.refused("POST", "documents/nothing/refetch/keep", json!({ "version": "x", "highlights": [] }), 404, "not found").await;
    t.refused("DELETE", "documents/nothing/refetch", json!(null), 404, "not found").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_document_that_goes_away() {
    let t = setup().await;
    t.site("/p", longer());
    for id in ["trashed", "gone", "ready", "ready2"] {
        t.article(id, Some("http://site.test/p")).await;
    }
    // While the page is being fetched. In the Trash the job asks for nothing, and after a restore the user can ask again.
    for id in ["trashed", "gone"] {
        t.call("POST", &format!("{id}/refetch"), json!(null)).await;
    }
    t.call("DELETE", "trashed", json!(null)).await;
    t.call("DELETE", "gone?permanent=true", json!(null)).await;
    t.s.work().await;
    assert_eq!((t.asked(), t.s.db.count("SELECT count(*) FROM refetches").await), (0, 0));
    t.call("POST", "trashed/restore", json!(null)).await;
    assert_eq!(t.fetch("trashed").await["state"], "ready");
    // With a version that is ready: it waits in the Trash, and cannot be kept there.
    let version = t.fetch("ready").await;
    let body = json!({ "version": version["id"], "highlights": [] });
    t.call("DELETE", "ready", json!(null)).await;
    t.refused("POST", "documents/ready/refetch/keep", body.clone(), 400, "cannot get a new version").await;
    t.call("POST", "ready/restore", json!(null)).await;
    assert_eq!(t.call("POST", "ready/refetch/keep", body).await["title"], "New title");
    t.fetch("ready2").await;
    t.call("DELETE", "ready2", json!(null)).await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM refetches").await, 2);
    assert_eq!(t.s.json(Some(&t.token), "POST", "/api/trash/empty", json!(null)).await.0, 200);
    t.is("SELECT count(*) FROM refetches WHERE doc_id = 'trashed'").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_document_that_goes_to_the_trash_during_the_fetch() {
    let t = setup().await;
    t.article("one", Some("http://site.test/slow")).await;
    t.site("/slow", longer());
    t.call("POST", "one/refetch", json!(null)).await;
    let delete = async {
        while t.asked() == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        t.call("DELETE", "one", json!(null)).await;
        t.slow.send(()).unwrap();
    };
    tokio::join!(t.s.work(), delete);
    assert_eq!(t.asked(), 1);
    assert_eq!(t.s.db.count("SELECT count(*) FROM refetches").await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_highlight_must_have_a_place() {
    let t = setup().await;
    t.article("one", Some("http://site.test/p")).await;
    t.article("two", Some("http://site.test/p")).await;
    t.site("/p", longer());
    let one = t.highlight("one", json!({ "text": "Alpha", "start_offset": 0, "end_offset": 5 })).await;
    let image = t.highlight("one", json!({ "text": "", "start_offset": 17, "end_offset": 17, "image": "https://site.test/old.png" })).await;
    let other = t.highlight("two", json!({ "text": "Alpha", "start_offset": 0, "end_offset": 5 })).await;
    let version = t.fetch("one").await["id"].clone();
    let (a, b) = (place(&one, (0, 5), 9, 14, "Alpha"), place(&image, (17, 17), 20, 20, ""));
    let changed = "have changed in the meantime";
    for (list, why) in [
        (json!([]), changed),
        (json!([a]), changed),
        (json!([a, a]), changed),
        (json!([a, b, b]), changed),
        (json!([a, place(&other, (0, 5), 1, 2, "x")]), changed),
        (json!([a, b, place(&other, (0, 5), 1, 2, "x")]), changed),
        (json!([place(&one, (0, 5), -1, 14, "Alpha"), b]), "0 or more"),
        (json!([place(&one, (0, 5), 9, 9, "Alpha"), b]), "empty"),
        (json!([place(&one, (0, 5), 9, 14, " "), b]), "empty"),
        (json!([a, place(&image, (17, 17), 20, 21, "")]), "image"),
    ] {
        t.refused("POST", "documents/one/refetch/keep", json!({ "version": version, "highlights": list }), 400, why).await;
    }
    t.is_old("one").await;
    // Another device makes one after the client looked, and deletes one.
    let late = t.highlight("one", json!({ "text": "Delta", "start_offset": 17, "end_offset": 22 })).await;
    t.refused("POST", "documents/one/refetch/keep", json!({ "version": version, "highlights": [a, b] }), 400, changed).await;
    assert_eq!(t.s.json(Some(&t.token), "DELETE", &format!("/api/highlights/{late}"), json!(null)).await.0, 200);
    let c = place(&late, (17, 22), 30, 35, "Delta");
    t.refused("POST", "documents/one/refetch/keep", json!({ "version": version, "highlights": [a, b, c] }), 400, changed).await;
    t.is("SELECT count(*) FROM highlights WHERE start_offset = 17").await;
    // Another device extends one. The place that this client found is that of fewer words.
    let at = format!("/api/highlights/{one}");
    let patch = |body: Value| t.s.json(Some(&t.token), "PATCH", &at, body);
    assert_eq!(patch(json!({ "text": "Alpha beta", "start_offset": 0, "end_offset": 10 })).await.0, 200);
    t.refused("POST", "documents/one/refetch/keep", json!({ "version": version, "highlights": [a, b] }), 400, changed).await;
    t.is("SELECT count(*) FROM highlights WHERE start_offset = 0 AND end_offset = 10 AND text = 'Alpha beta'").await;
    assert_eq!(patch(json!({ "text": "Alpha", "start_offset": 0, "end_offset": 5 })).await.0, 200);
    // A note and a color do not change the place.
    assert_eq!(patch(json!({ "note": "theirs", "color": "green" })).await.0, 200);
    t.call("POST", "one/refetch/keep", json!({ "version": version, "highlights": [a, b] })).await;
    t.is("SELECT count(*) FROM highlights WHERE note = 'theirs' AND color = 'green' AND start_offset = 9").await;
    t.is("SELECT count(*) FROM highlights WHERE start_offset = 9 AND end_offset = 14").await;
}

/// A device that was offline has offsets and places of the old text.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_was_made_in_the_old_text() {
    let t = setup().await;
    t.article("one", Some("http://site.test/p")).await;
    t.site("/p", longer());
    let moved = t.highlight("one", json!({ "text": "Alpha", "start_offset": 0, "end_offset": 5 })).await;
    let old = t.doc("one").await["content_rev"].as_i64().unwrap();
    let new_id = uuid::Uuid::new_v4().to_string();
    let body = |rev: Option<i64>, id: &str| {
        let mut body = json!({ "id": id, "text": "beta", "start_offset": 6, "end_offset": 10 });
        if let Some(rev) = rev {
            body["content_rev"] = json!(rev);
        }
        body
    };
    let again = uuid::Uuid::new_v4().to_string();
    t.highlight("one", body(Some(old), &again)).await;
    let version = t.fetch("one").await["id"].clone();
    let list = json!([place(&moved, (0, 5), 100, 105, "Alpha"), place(&again, (6, 10), 106, 110, "beta")]);
    let kept = t.call("POST", "one/refetch/keep", json!({ "version": version, "highlights": list })).await;
    let new = kept["content_rev"].as_i64().unwrap();
    let conflict = "A new version has replaced the text";
    t.refused("POST", "documents/one/highlights", body(Some(old), &new_id), 409, conflict).await;
    // The same request again, whose answer was lost: the highlight is there, at its new place.
    assert_eq!(t.call("POST", "one/highlights", body(Some(old), &again)).await["start_offset"], 106);
    let range = |rev: i64| json!({ "text": "Alpha beta", "start_offset": 0, "end_offset": 10, "content_rev": rev });
    t.refused("PATCH", &format!("highlights/{moved}"), range(old), 409, conflict).await;
    t.is("SELECT count(*) FROM highlights WHERE start_offset = 100 AND text = 'Alpha'").await;
    // A color says nothing about the text.
    let color = json!({ "color": "green", "content_rev": old });
    assert_eq!(t.s.json(Some(&t.token), "PATCH", &format!("/api/highlights/{moved}"), color).await.0, 200);
    // The place of the reader. The rest of such a request counts.
    let place = json!({ "reading_progress": 0.9, "furthest_here": true, "seen": true, "note": "mine", "content_rev": old });
    let d = t.call("PATCH", "one", place).await;
    assert_eq!((&d["reading_progress"], &d["furthest_progress"], &d["note"]), (&json!(0.0), &json!(0.0), &json!("mine")));
    // Copies of images give the content another number. A client that has the new text without them is still right.
    t.s.db.run("INSERT INTO blobs (hash, size, media_type, created_at) VALUES ('h1', 1, 'image/png', now())").await;
    t.s.db.run("INSERT INTO document_images (user_id, doc_id, url, hash) VALUES ('a', 'one', 'https://site.test/old.png', 'h1')").await;
    assert!(t.doc("one").await["content_rev"].as_i64().unwrap() > new);
    t.highlight("one", body(Some(new), &new_id)).await;
    assert_eq!(t.s.json(Some(&t.token), "PATCH", &format!("/api/highlights/{moved}"), range(new)).await.0, 200);
    let d = t.call("PATCH", "one", json!({ "reading_progress": 0.25, "content_rev": new })).await;
    assert_eq!(d["reading_progress"], 0.25);
    // A client from before this says nothing, and is believed.
    t.highlight("one", body(None, &uuid::Uuid::new_v4().to_string())).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_user_edited_stays() {
    let t = setup().await;
    t.article("one", Some("http://site.test/p")).await;
    t.site(
        "/p",
        net::tests::page("text/html", &format!("<html><body><article>{}</article></body></html>", "<p>Zebra words here.</p>".repeat(40)))
            .into_bytes(),
    );
    t.call("PATCH", "one", json!({ "title": "Mine" })).await;
    t.s.db.run("UPDATE documents SET published_at = '2020', published_time = '2020-01-01', read_from = 'https://web.archive.org/x', read_from_key = 'x', from_token = TRUE").await;
    // The page has no title, no author and no date.
    let version = t.fetch("one").await;
    assert_eq!((&version["title"], &version["author"]), (&json!(null), &json!(null)));
    let kept = t.call("POST", "one/refetch/keep", json!({ "version": version["id"], "highlights": [] })).await;
    assert_eq!((&kept["title"], &kept["author"], &kept["published_at"]), (&json!("Mine"), &json!("Old Author"), &json!("2020")));
    // The text is from the address of the document now.
    t.is("SELECT count(*) FROM documents WHERE read_from IS NULL AND read_from_key IS NULL AND NOT from_token AND published_time = '2020-01-01'").await;
    // Without an edit the old title stays only if there is no new one.
    t.article("two", Some("http://site.test/p")).await;
    let version = t.fetch("two").await;
    assert_eq!(t.call("POST", "two/refetch/keep", json!({ "version": version["id"], "highlights": [] })).await["title"], "Old title");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_discussion_is_read_as_a_whole() {
    let t = setup().await;
    // Saved from its second page, before Margin could read a discussion.
    t.article("one", Some(&format!("http://{HN}/item?id=201&p=2"))).await;
    let ask = include_str!("fixtures/hn_ask.html");
    let second = ask.replace("id=\"202\"", "id=\"302\"").replace("Paper.", "Second page.").replace("morelink", "x");
    t.site("/item?id=201", net::tests::page("text/html", ask).into_bytes());
    t.site("/item?id=201&p=2", net::tests::page("text/html", &second).into_bytes());
    let version = t.fetch("one").await;
    let html = version["content_html"].as_str().unwrap();
    assert!(html.contains("Paper.") && html.contains("Second page."), "{html}");
    assert_eq!(t.call("POST", "one/refetch/keep", json!({ "version": version["id"], "highlights": [] })).await["content_html"], html);
    t.is(&*Box::leak(format!("SELECT count(*) FROM documents WHERE url = 'http://{HN}/item?id=201&p=2'").into_boxed_str())).await;
}

/// For a first save this changes addresses, and can fill in and delete documents. A new version does nothing of that.
#[tokio::test(flavor = "multi_thread")]
async fn an_address_of_an_archive() {
    let t = setup().await;
    let copy = "http://web.archive.org/web/20210918121758/http://site.test/original";
    t.article("copy", Some(copy)).await;
    t.article("original", Some("http://site.test/original")).await;
    t.s.db.run("UPDATE documents SET status = 'failed', error = 'why' WHERE id = 'original'").await;
    t.site("/web/20210918121758/http://site.test/original", longer());
    let version = t.fetch("copy").await;
    assert_eq!((&version["state"], &version["title"]), (&json!("ready"), &json!("New title")));
    t.is("SELECT count(*) FROM documents WHERE id = 'original' AND status = 'failed' AND error = 'why' AND deleted_at IS NULL").await;
    let kept = t.call("POST", "copy/refetch/keep", json!({ "version": version["id"], "highlights": [] })).await;
    assert_eq!((&kept["url"], &kept["read_from"]), (&json!(copy), &json!(null)));
    t.is("SELECT count(*) FROM documents WHERE id = 'original' AND status = 'failed' AND url = 'http://site.test/original'").await;
}

/// A server that stops during the fetch, and a job that is lost.
#[tokio::test(flavor = "multi_thread")]
async fn after_a_start_of_the_server() {
    let t = setup().await;
    let conn = &mut *t.s.db.pool.acquire().await.unwrap();
    t.site("/p", longer());
    for id in ["runs", "lost", "stops"] {
        t.article(id, Some("http://site.test/p")).await;
        t.call("POST", &format!("{id}/refetch"), json!(null)).await;
    }
    t.s.db.run("DELETE FROM jobs WHERE doc_id = 'lost'").await;
    t.s.db.run("UPDATE jobs SET status = 'running', stops = CASE WHEN doc_id = 'stops' THEN 2 ELSE 0 END").await;
    assert_eq!(jobs::give_up_after_stops(conn, chrono::Utc::now()).await.unwrap(), 1);
    assert_eq!(jobs::reset_running(conn).await.unwrap(), 1);
    assert_eq!(refetch::settle_lost(conn).await.unwrap(), 1);
    t.s.work().await;
    for (id, state, words) in [("runs", "ready", ""), ("lost", "failed", "lost track"), ("stops", "failed", "stopped each time")] {
        let version = t.call("GET", &format!("{id}/refetch"), json!(null)).await;
        assert_eq!(version["state"], state, "{id}");
        assert!(version["error"].as_str().unwrap_or("").contains(words), "{version}");
        t.is_old(id).await;
    }
}

/// Another device discards the version that this client shows, and asks for a new one.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_version_that_the_user_saw_goes() {
    let t = setup().await;
    t.article("one", Some("http://site.test/p")).await;
    t.site("/p", longer());
    let first = t.fetch("one").await["id"].as_str().unwrap().to_string();
    let second = t.fetch("one").await["id"].as_str().unwrap().to_string();
    t.refused("DELETE", &format!("documents/one/refetch?version={first}"), json!(null), 400, "not there").await;
    assert_eq!(t.call("GET", "one/refetch", json!(null)).await["id"], second);
    assert_eq!(t.call("DELETE", &format!("one/refetch?version={second}"), json!(null)).await["refetch"], json!(null));
    // Another device was first, and nothing is left to discard.
    assert_eq!(t.call("DELETE", &format!("one/refetch?version={second}"), json!(null)).await["refetch"], json!(null));
}

/// The user keeps a new version while the worker copies the images of the old text.
#[tokio::test(flavor = "multi_thread")]
async fn the_images_of_the_old_text_are_on_their_way() {
    let t = setup().await;
    t.article("one", Some("http://site.test/p")).await;
    let words = "Many words of the new page, ".repeat(40);
    t.site(
        "/p",
        page(
            "New",
            &format!("<p>{words}</p><p><img src=\"http://site.test/both.png\"><img src=\"http://site.test/new.png\"></p><p>{words}</p>"),
        ),
    );
    for path in ["/slow", "/both.png", "/new.png"] {
        let image = [b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n\x89PNG\r\n\x1a\n".as_slice(), path.as_bytes()].concat();
        t.site(path, image);
    }
    let version = t.fetch("one").await["id"].clone();
    t.s.db.run("UPDATE documents SET content_html = '<img src=\"http://site.test/both.png\"><img src=\"http://site.test/slow\">'").await;
    t.s.db.run("INSERT INTO jobs (kind, doc_id, priority, run_after, created_at, user_id) VALUES ('fetch_images', 'one', 2, now(), now(), 'a')").await;
    let keep = async {
        while !t.asked.lock().unwrap().iter().any(|path| path == "/slow") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        t.is("SELECT count(*) FROM jobs WHERE kind = 'fetch_images' AND status = 'running'").await;
        t.call("POST", "one/refetch/keep", json!({ "version": version, "highlights": [] })).await;
        t.slow.send(()).unwrap();
    };
    tokio::join!(t.s.work(), keep);
    let images: Vec<String> =
        sqlx::query_scalar("SELECT url FROM document_images WHERE doc_id = 'one' ORDER BY url").fetch_all(&t.s.db.pool).await.unwrap();
    assert_eq!(images, ["http://site.test/both.png", "http://site.test/new.png"]);
    let notes: Vec<String> =
        sqlx::query_scalar("SELECT error FROM jobs WHERE kind = 'fetch_images' ORDER BY id").fetch_all(&t.s.db.pool).await.unwrap();
    assert_eq!(notes, ["1 of 2 images stored", "2 of 2 images stored"]);
}
