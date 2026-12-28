//! The full article of feed items, from the request to the text that the user reads.

use crate::auth::UserId;
use crate::testdb::{TestDb, TestServer};
use crate::{db, full_text, jobs, net};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Setup {
    s: TestServer,
    token: String,
    site: String,
    /// The paths that the site was asked for.
    asked: Arc<Mutex<Vec<String>>>,
}

fn article(words: usize, more: &str) -> Vec<u8> {
    let half = format!("<p>{}</p>", "word, ".repeat(words / 2));
    let html = format!(
        "<html><head><title>Title of the page</title><meta name=\"author\" content=\"Page Author\"></head><body><article>{half}<p>Zebra.</p>{more}{half}</article></body></html>"
    );
    net::tests::page("text/html", &html).into_bytes()
}

async fn setup() -> Setup {
    let asked = Arc::new(Mutex::new(vec![]));
    let log = asked.clone();
    let port = net::tests::raw_site(move |head| {
        let path = head.split_whitespace().nth(1).unwrap().to_string();
        log.lock().unwrap().push(path.clone());
        match path.as_str() {
            "/long" => article(600, "<img src=\"/new.png\"><script>alert(1)</script>"),
            "/slow" => {
                tokio::task::block_in_place(|| std::thread::sleep(Duration::from_millis(700)));
                article(600, "")
            }
            "/stub" => article(100, ""),
            // Enough words, but not enough of them more than the feed has.
            "/same" => article(420, ""),
            // Bytes that are not text, as in a PDF.
            "/binary" => article(600, &"\u{1}a \u{1} ".repeat(300)).into_iter().map(|b| if b == 1 { 0xff } else { b }).collect(),
            "/new.png" | "/old.png" => {
                [b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n\x89PNG\r\n\x1a\n".as_slice(), path.as_bytes()].concat()
            }
            "/busy" => b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        }
    })
    .await;
    let s = TestServer::new(TestDb::new().await);
    let token = s.session(&s.db.user("a").await).await;
    Setup { s, token, site: format!("http://127.0.0.1:{port}"), asked }
}

const TEXT_JOBS: &str = "SELECT count(*) FROM jobs WHERE kind = 'fetch_full_text'";
const IMAGE_JOBS: &str = "SELECT count(*) FROM jobs WHERE kind = 'fetch_images'";
const WAITING: &str = "SELECT count(*) FROM jobs WHERE status IN ('queued', 'running')";

impl Setup {
    /// An item in the Feed with a text of `words` words and an image. `url` can be a path of the site.
    async fn item(&self, id: &str, url: &str, words: usize) {
        let url = if url.starts_with('/') { format!("{}{url}", self.site) } else { url.to_string() };
        let text = "short ".repeat(words);
        sqlx::query(
            "INSERT INTO documents (user_id, id, url, title, category, location, content_html, word_count, excerpt, reading_progress, furthest_progress, saved_at, updated_at)
             VALUES ('a', $1, $2, 'Title of the feed', 'rss', 'feed', '<p>' || $3 || '</p><img src=\"' || $4 || '/old.png\">', $5, 'From the feed', 0.9, 0.95, now(), now())",
        )
        .bind(id)
        .bind(url)
        .bind(&text)
        .bind(&self.site)
        .bind(words as i64)
        .execute(&self.s.db.pool)
        .await
        .unwrap();
        db::index_doc(&mut self.s.db.pool.acquire().await.unwrap(), id, "Title of the feed", None, &text).await.unwrap();
    }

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
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        stop.send(true).unwrap();
        worker.await.unwrap();
        assert_eq!(self.s.db.count(WAITING).await, 0);
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, v) = self.s.json(Some(&self.token), method, path, body).await;
        assert_eq!(status, 200, "{method} {path}: {v}");
        v
    }

    async fn ask(&self, id: &str) -> Value {
        self.call("POST", &format!("/api/documents/{id}/full-text"), json!(null)).await["full_text"].clone()
    }

    async fn doc(&self, id: &str) -> Value {
        self.call("GET", &format!("/api/documents/{id}"), json!(null)).await
    }

    async fn move_to(&self, id: &str, to: &str) {
        self.call("PATCH", &format!("/api/documents/{id}"), json!({ "location": to })).await;
    }

    async fn highlight(&self, id: &str, feed_text: bool) -> (u16, Value) {
        let body = json!({ "text": "short", "start_offset": 0, "end_offset": 5, "feed_text": feed_text });
        self.s.json(Some(&self.token), "POST", &format!("/api/documents/{id}/highlights"), body).await
    }

    async fn found(&self, q: &str) -> usize {
        self.call("GET", &format!("/api/documents?q={q}"), json!(null)).await.as_array().unwrap().len()
    }

    fn asked(&self, path: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|p| *p == path).count()
    }

    /// The document is still readable, with the text of the feed.
    async fn has_feed_text(&self, id: &str, state: &str) {
        let d = self.doc(id).await;
        assert_eq!((&d["full_text"], &d["status"], &d["error"]), (&json!(state), &json!("ready"), &json!(null)), "{id}");
        assert!(
            d["content_html"].as_str().unwrap().starts_with("<p>short ") && d["excerpt"] == "From the feed" && d["reading_progress"] == 0.9,
            "{d}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_summary_is_replaced_by_its_page() {
    let t = setup().await;
    t.item("one", "/long", 20).await;
    assert_eq!(t.doc("one").await["full_text"], json!(null));
    assert_eq!((t.ask("one").await, t.ask("one").await), (json!("pending"), json!("pending")));
    assert_eq!(
        t.s.db
            .count("SELECT count(*) FROM jobs WHERE kind = 'fetch_full_text' AND doc_id = 'one' AND user_id = 'a' AND priority = 0")
            .await,
        1
    );
    let waiting = t.doc("one").await;
    assert_eq!((&waiting["status"], &waiting["word_count"]), (&json!("ready"), &json!(20)));
    assert_eq!((t.found("zebra").await, t.found("short").await), (0, 1));
    t.s.db.run("UPDATE documents SET summary = 'Of the job', organized_at = now(), organize_version = 1 WHERE id = 'one'").await;
    t.work().await;

    // What a job said about the text of the feed stays until it has read the page.
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE id = 'one' AND summary = 'Of the job' AND organized_at IS NULL AND organize_version IS NULL").await, 1);
    let d = t.doc("one").await;
    assert_eq!((&d["full_text"], &d["status"], &d["word_count"]), (&json!("done"), &json!("ready"), &json!(601)));
    assert_eq!((&d["title"], &d["author"]), (&json!("Title of the feed"), &json!("Page Author")));
    assert_eq!((&d["reading_progress"], &d["furthest_progress"]), (&json!(0.0), &json!(0.0)));
    let html = d["content_html"].as_str().unwrap();
    assert!(html.contains("Zebra") && !html.contains("short") && !html.contains("<script"), "{html}");
    assert_ne!(d["excerpt"], "From the feed");
    assert_eq!((t.found("zebra").await, t.found("short").await), (1, 0));
    // It is still in the Feed, so its images are not copied.
    assert_eq!(t.s.db.count(IMAGE_JOBS).await, 0);

    // It happens once.
    assert_eq!(t.ask("one").await, "done");
    assert_eq!(t.call("POST", "/api/documents/one/full-text?retry=true", json!(null)).await["full_text"], "done");
    assert_eq!((t.s.db.count(TEXT_JOBS).await, t.asked("/long")), (1, 1));
    // The list has the state too.
    assert_eq!(t.call("GET", "/api/documents", json!(null)).await[0]["full_text"], "done");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_that_is_not_better_is_not_used() {
    let t = setup().await;
    for (id, path, words) in [("full", "/long", 580), ("stub", "/stub", 20), ("same", "/same", 300), ("binary", "/binary", 20)] {
        t.item(id, path, words).await;
        assert_eq!(t.ask(id).await, "pending");
    }
    t.work().await;
    for id in ["full", "stub", "same", "binary"] {
        t.has_feed_text(id, "kept").await;
        assert_eq!(t.ask(id).await, "kept");
    }
    assert_eq!(t.s.db.count(TEXT_JOBS).await, 4);
    assert_eq!(
        t.s.db
            .count(
                "SELECT count(*) FROM jobs WHERE doc_id = 'full' AND status = 'done' AND error = '601 words on the page, 580 in the feed'"
            )
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn documents_that_cannot_have_a_full_page() {
    let t = setup().await;
    t.item("article", "/long", 20).await;
    t.item("guid", "urn:uuid:1", 20).await;
    t.item("none", "/long", 20).await;
    t.item("marked", "/long", 20).await;
    t.item("trash", "/long", 20).await;
    t.s.db.run("UPDATE documents SET category = 'article' WHERE id = 'article'").await;
    t.s.db.run("UPDATE documents SET url = NULL WHERE id = 'none'").await;
    assert_eq!(t.highlight("marked", true).await.0, 200);
    t.call("DELETE", "/api/documents/trash", json!(null)).await;
    for id in ["article", "guid", "none", "marked", "trash"] {
        assert_eq!(t.ask(id).await, json!(null), "{id}");
        t.move_to(id, "inbox").await;
        assert_eq!(t.ask(id).await, json!(null), "{id}");
    }
    assert_eq!(t.s.db.count(TEXT_JOBS).await, 0);

    // Someone else, and an id that does not exist.
    t.item("mine", "/long", 20).await;
    let b = t.s.session(&t.s.db.user("b").await).await;
    for id in ["mine", "nothing"] {
        assert_eq!(t.s.json(Some(&b), "POST", &format!("/api/documents/{id}/full-text"), json!(null)).await.0, 404);
    }
    assert_eq!(t.s.db.count(TEXT_JOBS).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_leaves_the_document_ready() {
    let t = setup().await;
    t.item("gone", "/missing", 20).await;
    t.item("busy", "/busy", 20).await;
    t.ask("gone").await;
    t.ask("busy").await;
    t.work().await;
    t.has_feed_text("gone", "failed").await;
    t.has_feed_text("busy", "failed").await;
    // Only a failure that can pass is tried again.
    assert_eq!((t.asked("/missing"), t.asked("/busy")), (1, 3));
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE status = 'failed'").await, 2);

    // Not by itself, but when the user asks.
    assert_eq!(t.ask("gone").await, "failed");
    assert_eq!(t.s.db.count(TEXT_JOBS).await, 2);
    sqlx::query("UPDATE documents SET url = $1 WHERE id = 'gone'").bind(format!("{}/long", t.site)).execute(&t.s.db.pool).await.unwrap();
    assert_eq!(t.call("POST", "/api/documents/gone/full-text?retry=true", json!(null)).await["full_text"], "pending");
    assert_eq!(t.call("POST", "/api/documents/gone/full-text?retry=true", json!(null)).await["full_text"], "pending");
    assert_eq!(t.s.db.count(TEXT_JOBS).await, 3);
    t.work().await;
    assert_eq!(t.doc("gone").await["full_text"], "done");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_with_highlights_never_changes() {
    let t = setup().await;
    // Before the job runs: the page is not even fetched.
    t.item("before", "/long", 20).await;
    t.ask("before").await;
    assert_eq!(t.highlight("before", true).await.0, 200);
    t.work().await;
    assert_eq!(t.asked("/long"), 0);

    // While the page is on its way.
    t.item("during", "/slow", 20).await;
    t.ask("during").await;
    let mark = async {
        while t.asked("/slow") == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(t.highlight("during", true).await.0, 200);
    };
    tokio::join!(t.work(), mark);
    assert_eq!(t.asked("/slow"), 1);

    for id in ["before", "during"] {
        t.has_feed_text(id, "kept").await;
        let h = t.call("GET", &format!("/api/documents/{id}/highlights"), json!(null)).await;
        assert_eq!((h.as_array().unwrap().len(), &h[0]["text"], &h[0]["end_offset"]), (1, &json!("short"), &json!(5)));
    }
}

/// The page has arrived while the user makes a highlight. The job waits for the turn of the user, and then sees the highlight.
#[tokio::test(flavor = "multi_thread")]
async fn a_highlight_that_has_the_turn_comes_first() {
    let t = setup().await;
    t.item("one", "/slow", 20).await;
    t.ask("one").await;
    let highlight = async {
        while t.asked("/slow") == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let mut tx = db::change(&t.s.state, &UserId::from("a")).await.unwrap();
        // The page comes after 0.7 seconds, and the job waits for a second.
        tokio::time::sleep(Duration::from_millis(1000)).await;
        sqlx::query("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) VALUES ('h', 'one', 'short', 0, 5, now(), now())").execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    };
    tokio::join!(t.work(), highlight);
    assert_eq!(t.asked("/slow"), 1);
    t.has_feed_text("one", "kept").await;
}

/// The same with a transaction that has the counter and the document in the database, and no turn: a second server.
#[tokio::test(flavor = "multi_thread")]
async fn a_highlight_that_holds_the_lock_comes_first() {
    let t = setup().await;
    t.item("one", "/long", 20).await;
    t.ask("one").await;
    let mut tx = t.s.db.pool.begin().await.unwrap();
    db::lock_counter(&mut tx, &UserId::from("a")).await.unwrap();
    jobs::lock_title(&mut tx, "one").await.unwrap();
    sqlx::query("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) VALUES ('h', 'one', 'short', 0, 5, now(), now())").execute(&mut *tx).await.unwrap();
    let commit = async {
        while t.s.db.count("SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' AND query LIKE '%FROM sync_state%' AND pg_blocking_pids(pid) != '{}'
            AND application_name = current_setting('application_name')").await == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tx.commit().await.unwrap();
    };
    tokio::join!(t.work(), commit);
    assert_eq!(t.asked("/long"), 1);
    t.has_feed_text("one", "kept").await;
}

/// The document alone is locked, by something that makes no change of the library. The job waits for that too.
#[tokio::test(flavor = "multi_thread")]
async fn a_locked_document_is_waited_for() {
    let t = setup().await;
    t.item("one", "/long", 20).await;
    t.ask("one").await;
    let mut tx = t.s.db.pool.begin().await.unwrap();
    jobs::lock_title(&mut tx, "one").await.unwrap();
    let commit = async {
        while t.s.db.count("SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' AND query LIKE '%word_count, deleted_at IS NOT NULL%' AND pg_blocking_pids(pid) != '{}'
            AND application_name = current_setting('application_name')").await == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tx.commit().await.unwrap();
    };
    tokio::join!(t.work(), commit);
    assert_eq!(t.asked("/long"), 1);
    assert_eq!(t.doc("one").await["full_text"], "done");
}

/// A client that still shows the summary, after the page has replaced it.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_with_the_old_text_changes_nothing() {
    let t = setup().await;
    t.item("one", "/long", 20).await;
    t.ask("one").await;
    t.work().await;
    let (status, v) = t.highlight("one", true).await;
    assert_eq!((status, v["error"].as_str().unwrap().contains("full article")), (409, true));
    t.call("PATCH", "/api/documents/one", json!({ "reading_progress": 0.7, "furthest_here": true, "feed_text": true })).await;
    t.call("PATCH", "/api/documents/one", json!({ "reading_progress": 0.8, "furthest_progress": 1.0, "feed_text": true, "note": "n" }))
        .await;
    let d = t.doc("one").await;
    assert_eq!(
        (&d["reading_progress"], &d["furthest_progress"], &d["note"], &d["highlight_count"]),
        (&json!(0.0), &json!(0.0), &json!("n"), &json!(0))
    );
    // With the new text both work.
    assert_eq!(t.highlight("one", false).await.0, 200);
    t.call("PATCH", "/api/documents/one", json!({ "reading_progress": 0.5 })).await;
    let d = t.doc("one").await;
    assert_eq!((&d["reading_progress"], &d["furthest_progress"]), (&json!(0.5), &json!(0.5)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_move_to_the_library_asks_and_the_images_come_after() {
    let t = setup().await;
    for (id, path) in [("done", "/long"), ("kept", "/stub"), ("failed", "/missing")] {
        t.item(id, path, 20).await;
        t.move_to(id, "later").await;
        // Back and forth adds nothing.
        t.move_to(id, "feed").await;
        t.move_to(id, "inbox").await;
    }
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'fetch_full_text' AND priority = 0").await, 3);
    assert_eq!(t.s.db.count(IMAGE_JOBS).await, 0);
    // The button for older articles does not add them either.
    assert_eq!(t.call("GET", "/api/images/missing", json!(null)).await["documents"], 0);
    assert_eq!(t.call("POST", "/api/images/missing", json!(null)).await["queued"], 0);
    t.work().await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs i JOIN jobs f ON f.doc_id = i.doc_id AND f.kind = 'fetch_full_text' WHERE i.kind = 'fetch_images' AND i.id > f.id AND i.started_at >= f.finished_at AND i.priority = 2").await, 3);
    assert_eq!(t.s.db.count(IMAGE_JOBS).await, 3);
    for (id, image) in [("done", "/new.png"), ("kept", "/old.png"), ("failed", "/old.png")] {
        let d = t.doc(id).await;
        assert_eq!(
            (&d["full_text"], &d["images"][0]["url"], d["images"].as_array().unwrap().len()),
            (&json!(id), &json!(format!("{}{image}", t.site)), 1)
        );
    }
    for to in ["feed", "archive"] {
        t.move_to("done", to).await;
    }
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs").await, 6);

    // The page comes after all: the images of the old text make place for those of the new one.
    sqlx::query("UPDATE documents SET url = $1 WHERE id = 'failed'").bind(format!("{}/long", t.site)).execute(&t.s.db.pool).await.unwrap();
    t.call("POST", "/api/documents/failed/full-text?retry=true", json!(null)).await;
    t.work().await;
    let d = t.doc("failed").await;
    assert_eq!(
        (&d["full_text"], &d["images"][0]["url"], d["images"].as_array().unwrap().len()),
        (&json!("done"), &json!(format!("{}/new.png", t.site)), 1)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bulk_move_has_a_low_priority() {
    let t = setup().await;
    t.item("one", "/long", 20).await;
    t.item("two", "/stub", 20).await;
    t.item("marked", "/long", 20).await;
    t.highlight("marked", true).await;
    assert_eq!(t.call("POST", "/api/documents/bulk-move", json!({ "from": "feed", "to": "archive" })).await["moved"], 3);
    assert_eq!(
        t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'fetch_full_text' AND doc_id IN ('one', 'two') AND priority = 10").await,
        2
    );
    // This one keeps its text, so its images do not have to wait.
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'fetch_images' AND doc_id = 'marked' AND priority = 12").await, 1);
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs").await, 3);
    t.work().await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'fetch_images' AND priority = 12 AND status = 'done'").await, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_document_in_the_trash_is_asked_again_after_a_restore() {
    let t = setup().await;
    t.item("library", "/long", 20).await;
    t.item("feed", "/long", 20).await;
    t.move_to("library", "inbox").await;
    t.ask("feed").await;
    for id in ["library", "feed"] {
        t.call("DELETE", &format!("/api/documents/{id}"), json!(null)).await;
    }
    t.work().await;
    assert_eq!((t.asked("/long"), t.s.db.count(IMAGE_JOBS).await), (0, 0));
    for (id, state) in [("library", json!("pending")), ("feed", json!(null))] {
        assert_eq!(t.call("POST", &format!("/api/documents/{id}/restore"), json!(null)).await["full_text"], state);
    }
    t.work().await;
    assert_eq!((t.doc("library").await["full_text"].clone(), t.s.db.count(IMAGE_JOBS).await), (json!("done"), 1));
    // The item in the Feed waits until someone opens it.
    assert_eq!(t.ask("feed").await, "pending");
    t.call("DELETE", "/api/documents/feed?permanent=true", json!(null)).await;
    assert_eq!(t.s.db.count(WAITING).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_waits_for_ever_after_a_restart() {
    let t = setup().await;
    for id in ["running", "queued", "lost", "saved"] {
        t.item(id, "/long", 20).await;
        t.ask(id).await;
    }
    t.s.db.run("DELETE FROM jobs WHERE doc_id IN ('lost', 'saved')").await;
    t.s.db.run("UPDATE documents SET location = 'later' WHERE id = 'saved'").await;
    t.s.db.run("UPDATE jobs SET status = 'running', attempts = 1, started_at = now() WHERE doc_id = 'running'").await;
    // What the server does when it starts.
    {
        let conn = &mut *t.s.db.pool.acquire().await.unwrap();
        assert_eq!(jobs::reset_running(conn).await.unwrap(), 1);
        assert_eq!(full_text::settle_lost(conn).await.unwrap(), 2);
        assert_eq!(full_text::settle_lost(conn).await.unwrap(), 0);
    }
    assert_eq!(t.s.db.count(IMAGE_JOBS).await, 1);
    t.work().await;
    for (id, state) in [("running", "done"), ("queued", "done"), ("lost", "failed"), ("saved", "failed")] {
        assert_eq!(t.doc(id).await["full_text"], state, "{id}");
    }
    let owner = UserId::from("a");
    assert_eq!(
        full_text::ask(&mut t.s.db.pool.acquire().await.unwrap(), &owner, &["lost".into()], Some("failed"), 0, chrono::Utc::now())
            .await
            .unwrap(),
        1
    );
}
