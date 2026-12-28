//! The numbers of changes, and what a client makes of them. See sync.rs and `0015_sync.sql`.

use crate::testdb::{TestDb, TestServer};
use crate::{address, auth, blobs, db, feeds, full_text, jobs, net, sync};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

struct Setup {
    s: TestServer,
    /// User `a`.
    token: String,
}

async fn setup() -> Setup {
    let s = TestServer::new(TestDb::new().await);
    let token = s.session(&s.db.user("a").await).await;
    Setup { s, token }
}

/// What a sync says is different. Documents with new content are in both sets.
#[derive(Debug, Default, PartialEq)]
struct Changes {
    documents: BTreeSet<String>,
    content: BTreeSet<String>,
    /// Everything else: `feeds:<id>`, `views:<id>`, `highlights:<id>`, `settings`, and deletions as `-<kind>:<id>`.
    other: BTreeSet<String>,
}

fn changes(documents: &[&str], content: &[&str], other: &[&str]) -> Changes {
    let set = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    Changes { documents: set(documents), content: set(content), other: set(other) }
}

impl Setup {
    async fn call(&self, method: &str, path: &str, body: Value) -> Value {
        call(&self.s, &self.token, method, path, body).await
    }

    async fn upto(&self) -> i64 {
        sqlx::query_scalar("SELECT coalesce(max(rev), 0) FROM sync_state WHERE user_id = 'a'").fetch_one(&self.s.db.pool).await.unwrap()
    }

    async fn since(&self, since: i64) -> Changes {
        let mut out = Changes::default();
        let page = self.call("GET", &format!("/api/sync?since={since}"), json!(null)).await;
        assert_eq!((&page["reset"], &page["next"]), (&json!(false), &json!(null)), "{page}");
        let id = |v: &Value| v["id"].as_str().unwrap().to_string();
        for d in page["documents"].as_array().unwrap() {
            assert!(d["rev"].as_i64().unwrap() > since && d["rev"].as_i64() >= d["content_rev"].as_i64());
            if d["content_rev"].as_i64().unwrap() > since {
                out.content.insert(id(d));
            }
            out.documents.insert(id(d));
        }
        for kind in ["feeds", "views", "highlights"] {
            out.other.extend(page[kind].as_array().unwrap().iter().map(|v| format!("{kind}:{}", id(v))));
        }
        for (kind, ids) in page["deleted"].as_object().unwrap() {
            out.other.extend(ids.as_array().unwrap().iter().map(|v| format!("-{kind}:{}", v.as_str().unwrap())));
        }
        if !page["settings"].is_null() {
            out.other.insert("settings".into());
        }
        out
    }

    /// Runs one request, and checks that exactly this has a new number.
    async fn after(&self, method: &str, path: &str, body: Value, expected: Changes) -> Value {
        let before = self.upto().await;
        let answer = self.call(method, path, body.clone()).await;
        assert_eq!(self.since(before).await, expected, "{method} {path} {body}");
        answer
    }

    async fn after_sql(&self, sql: &'static str, expected: Changes) {
        let before = self.upto().await;
        self.s.db.run(sql).await;
        assert_eq!(self.since(before).await, expected, "{sql}");
    }

    async fn work(&self) {
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let worker = tokio::spawn(jobs::run_worker(self.s.state.clone(), jobs::Config::from_env(), stopped));
        const WAITING: &str = "SELECT count(*) FROM jobs WHERE status IN ('queued', 'running')";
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
}

async fn call(s: &TestServer, token: &str, method: &str, path: &str, body: Value) -> Value {
    let (status, v) = s.json(Some(token), method, path, body).await;
    assert_eq!(status, 200, "{method} {path}: {v}");
    v
}

/// `n` documents of a user in one place: `<prefix>1`, `<prefix>2`, and so on.
async fn documents(s: &TestServer, user: &str, prefix: &str, n: i64, location: &str, feed: Option<&str>) {
    sqlx::query(
        "INSERT INTO documents (user_id, id, url, title, category, location, feed_id, content_html, word_count, saved_at, updated_at)
         SELECT $1, $2 || i, 'https://x.example.com/' || $2 || i, 'Title ' || i, CASE WHEN $5::text IS NULL THEN 'article' ELSE 'rss' END, $4, $5, '<p>some text</p>', 2,
            now() - i * interval '1 minute', now() FROM generate_series(1, $3) i",
    )
    .bind(user)
    .bind(prefix)
    .bind(n)
    .bind(location)
    .bind(feed)
    .execute(&s.db.pool)
    .await
    .unwrap();
}

async fn feed(s: &TestServer, user: &str, id: &str, url: &str) {
    sqlx::query("INSERT INTO feeds (user_id, id, url, title, created_at) VALUES ($1, $2, $3, $2, now())")
        .bind(user)
        .bind(id)
        .bind(url)
        .execute(&s.db.pool)
        .await
        .unwrap();
}

// ---------------------------------------------------------------- the order of the numbers

/// The property that everything rests on: when a client has seen number N, nothing at or below N can appear later.
#[tokio::test(flavor = "multi_thread")]
async fn a_number_appears_after_all_numbers_below_it() {
    let t = setup().await;
    documents(&t.s, "a", "d", 3, "inbox", None).await;
    let start = t.upto().await;
    // The first one takes a number and stays open.
    let mut first = t.s.db.pool.begin().await.unwrap();
    sqlx::query("UPDATE documents SET note = 'first' WHERE id = 'd1'").execute(&mut *first).await.unwrap();
    let taken: i64 = sqlx::query_scalar("SELECT rev FROM documents WHERE id = 'd1'").fetch_one(&mut *first).await.unwrap();
    assert!(taken > start);
    // The second one changes something else, and would commit now.
    let pool = t.s.db.pool.clone();
    let second = tokio::spawn(async move {
        sqlx::query_scalar::<_, i64>("UPDATE documents SET note = 'second' WHERE id = 'd2' RETURNING rev").fetch_one(&pool).await.unwrap()
    });
    while t.s.db.count("SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' AND application_name = current_setting('application_name')").await == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // It has to wait. The reader in between sees neither, and does not think that it has seen them.
    let page = t.call("GET", &format!("/api/sync?since={start}"), json!(null)).await;
    assert_eq!((&page["upto"], &page["documents"]), (&json!(start), &json!([])));
    let whole = t.call("GET", "/api/sync", json!(null)).await;
    assert_eq!(whole["upto"], json!(start));
    assert!(!second.is_finished());
    first.commit().await.unwrap();
    assert!(second.await.unwrap() > taken);
    assert_eq!(t.since(start).await, changes(&["d1", "d2"], &[], &[]));
    assert_eq!(t.since(taken).await, changes(&["d2"], &[], &[]));
}

#[tokio::test]
async fn a_rollback_gives_its_number_back() {
    let t = setup().await;
    documents(&t.s, "a", "d", 2, "inbox", None).await;
    let start = t.upto().await;
    let mut tx = t.s.db.pool.begin().await.unwrap();
    sqlx::query("SAVEPOINT s").execute(&mut *tx).await.unwrap();
    sqlx::query("UPDATE documents SET note = 'x' WHERE id = 'd1'").execute(&mut *tx).await.unwrap();
    sqlx::query("ROLLBACK TO s").execute(&mut *tx).await.unwrap();
    // The number of the transaction is not remembered either.
    sqlx::query("UPDATE documents SET note = 'y' WHERE id = 'd2'").execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    let taken: i64 = sqlx::query_scalar("SELECT rev FROM documents WHERE id = 'd2'").fetch_one(&t.s.db.pool).await.unwrap();
    assert_eq!((t.upto().await, t.since(start).await), (taken, changes(&["d2"], &[], &[])));
}

/// Waits until the server has stored what `get_document` left for later: that a document was opened while the user was busy.
/// It is a change like any other and comes with the next sync, so a test that compares after its last sync has to wait for it.
async fn marks_are_stored(s: &TestServer, user: &str) {
    while s.state.opened.count() > 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // The task takes the marks when it has the turn, and keeps the turn until they are stored.
    drop(db::change(&s.state, &user.into()).await.unwrap());
}

/// Writers of every kind at the same time, and a client that never stops asking. No request fails, which also says that
/// they do not stop each other (see `db::change`), and in the end the client has everything.
#[tokio::test(flavor = "multi_thread")]
async fn writers_and_a_client_at_the_same_time() {
    let t = setup().await;
    feed(&t.s, "a", "f", "https://x.example.com/rss").await;
    documents(&t.s, "a", "d", 60, "inbox", None).await;
    documents(&t.s, "a", "i", 60, "feed", Some("f")).await;
    let t = &t;
    let writer = |w: usize| async move {
        for i in 0..40 {
            let id = format!("{}{}", if i % 2 == 0 { "d" } else { "i" }, (w * 7 + i * 3) % 60 + 1);
            let (doc, place) = (format!("/api/documents/{id}"), ["inbox", "later", "archive", "shortlist"][(i + w) % 4]);
            let list = json!({ "list": { "location": place } });
            let (method, path, body) = match (i + w) % 10 {
                0 => ("GET", doc, json!(null)),
                1 => ("PATCH", doc, json!({ "reading_progress": 0.3, "location": place })),
                2 => ("PATCH", doc, json!({ "tags": ["t", format!("w{w}")] })),
                3 => ("POST", "/api/documents/bulk".into(), json!({ "select": list, "action": { "add_tag": "t" } })),
                4 => ("POST", "/api/documents/bulk".into(), json!({ "select": list, "action": { "move": "later" } })),
                5 => ("POST", "/api/feed/mark-seen".into(), json!({})),
                6 => ("POST", format!("{doc}/highlights"), json!({ "text": "x", "start_offset": 0, "end_offset": 1 })),
                7 => ("PUT", "/api/settings".into(), json!({ "font": i })),
                8 => ("PATCH", "/api/feeds/f".into(), json!({ "title": format!("Feed {w} {i}") })),
                _ => ("POST", "/api/documents/bulk".into(), json!({ "select": list, "action": { "remove_tag": "t" } })),
            };
            call(&t.s, &t.token, method, &path, body).await;
        }
    };
    let done = std::sync::atomic::AtomicBool::new(false);
    let mut client = Client::default();
    let reading = async {
        while !done.load(std::sync::atomic::Ordering::Relaxed) {
            client.sync(&t.s, &t.token, 7).await;
        }
    };
    let writing = async {
        tokio::join!(writer(0), writer(1), writer(2), writer(3), writer(4), writer(5));
        done.store(true, std::sync::atomic::Ordering::Relaxed);
    };
    tokio::join!(reading, writing);
    marks_are_stored(&t.s, "a").await;
    client.sync(&t.s, &t.token, 1000).await;
    client.is_like_the_lists(&t.s, &t.token).await;
}

/// After a database is put back in its own place, the counter is older than what clients have seen. New changes do not get
/// the old numbers again.
#[tokio::test]
async fn numbers_are_not_below_the_clock() {
    let t = setup().await;
    documents(&t.s, "a", "d", 1, "inbox", None).await;
    let seen = t.upto().await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    t.s.db.run("UPDATE sync_state SET rev = rev - 1000000").await;
    t.call("PATCH", "/api/documents/d1", json!({ "note": "n" })).await;
    assert!(t.upto().await > seen);
}

// ---------------------------------------------------------------- one user with a long change

/// While a user has a long change, their own requests wait without a connection, and nobody else waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_change_holds_up_nobody_else() {
    let t = setup().await;
    documents(&t.s, "a", "d", 30, "inbox", None).await;
    t.s.db.user("b").await;
    documents(&t.s, "b", "e", 3, "inbox", None).await;
    let hash = {
        use argon2::password_hash::PasswordHasher;
        argon2::Argon2::default().hash_password(b"a good password").unwrap().to_string()
    };
    sqlx::query("UPDATE users SET password_hash = $1 WHERE id = 'b'").bind(hash).execute(&t.s.db.pool).await.unwrap();
    let t = &t;
    let mut long = db::change(&t.s.state, &"a".into()).await.unwrap();
    sqlx::query("UPDATE documents SET note = 'long' WHERE user_id = 'a'").execute(&mut *long).await.unwrap();

    let opened = std::sync::atomic::AtomicUsize::new(0);
    let waiting = std::sync::atomic::AtomicBool::new(true);
    let (opened, waiting) = (&opened, &waiting);
    let requests = futures_util::future::join_all((0..30).map(|i| async move {
        let path = format!("/api/documents/d{}", i + 1);
        if i % 3 == 0 {
            let doc = t.call("GET", &path, json!(null)).await;
            assert_eq!(
                (&doc["seen"], doc["last_opened_at"].is_string(), &doc["content_html"]),
                (&json!(true), true, &json!("<p>some text</p>"))
            );
            opened.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        } else {
            t.call("PATCH", &path, if i % 3 == 1 { json!({ "reading_progress": 0.5 }) } else { json!({ "seen": true }) }).await;
            assert!(!waiting.load(std::sync::atomic::Ordering::Relaxed), "a change did not wait for its turn");
        }
    }));
    let others = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        // Opening does not wait.
        assert_eq!(opened.load(std::sync::atomic::Ordering::Relaxed), 10);
        // Only the long change has a connection. The pool of a test has 5, and 20 requests wait.
        assert_eq!(t.s.db.pool.size() as usize - t.s.db.pool.num_idle(), 1);
        let started = std::time::Instant::now();
        let session = t.s.json(None, "POST", "/api/auth/sign-in", json!({ "email": "b@example.com", "password": "a good password" })).await;
        assert_eq!(session.0, 200, "{}", session.1);
        let token = session.1["token"].as_str().unwrap().to_string();
        let signed_in = started.elapsed();
        assert_eq!(call(&t.s, &token, "GET", "/api/documents", json!(null)).await.as_array().unwrap().len(), 3);
        call(&t.s, &token, "PATCH", "/api/documents/e1", json!({ "location": "later" })).await;
        call(&t.s, &token, "GET", "/api/sync", json!(null)).await;
        assert!(started.elapsed() < Duration::from_secs(3), "{signed_in:?} {:?}", started.elapsed());
        waiting.store(false, std::sync::atomic::Ordering::Relaxed);
        long.commit().await.unwrap();
    };
    tokio::join!(requests, others);
    // The marks of the opened documents were stored afterwards.
    for _ in 0..200 {
        if t.s.db.count("SELECT count(*) FROM documents WHERE user_id = 'a' AND last_opened_at IS NOT NULL AND seen").await == 10
            && t.s.state.turns.busy().is_empty()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the marks are missing");
}

/// A change that ends with an error, or whose request goes away, gives the turn back.
#[tokio::test]
async fn a_change_that_is_dropped_gives_the_turn_back() {
    let t = setup().await;
    documents(&t.s, "a", "d", 1, "inbox", None).await;
    assert_eq!(t.s.json(Some(&t.token), "PATCH", "/api/documents/nothing", json!({ "note": "x" })).await.0, 404);
    let mut dropped = db::change(&t.s.state, &"a".into()).await.unwrap();
    sqlx::query("UPDATE documents SET note = 'lost'").execute(&mut *dropped).await.unwrap();
    assert!(db::change_within(&t.s.state, &"a".into(), Duration::ZERO).await.unwrap().is_none());
    assert_eq!(t.s.state.turns.busy(), ["a"]);
    drop(dropped);
    assert_eq!(t.call("PATCH", "/api/documents/d1", json!({ "title": "T" })).await["note"], json!(null));
    assert!(t.s.state.turns.busy().is_empty());
}

/// A second server on the same database does not know the turns of this one. Then a change gives up after a while.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_another_server_is_not_waited_for_long() {
    let t = setup().await;
    documents(&t.s, "a", "d", 1, "inbox", None).await;
    let mut other = t.s.db.pool.begin().await.unwrap();
    db::lock_counter(&mut other, &"a".into()).await.unwrap();
    let (status, v) = t.s.json(Some(&t.token), "PATCH", "/api/documents/d1", json!({ "note": "x" })).await;
    assert_eq!((status, v), (503, json!({ "error": "Another change of your library takes long. Try again in a moment." })));
    // An article opens all the same.
    assert_eq!(t.call("GET", "/api/documents/d1", json!(null)).await["seen"], json!(true));
    other.rollback().await.unwrap();
    t.call("PATCH", "/api/documents/d1", json!({ "note": "x" })).await;
}

/// The worker does not wait for a user with a long change: the jobs of the others go on, and the job of this user runs
/// later without a lost attempt.
#[tokio::test(flavor = "multi_thread")]
async fn the_worker_leaves_a_busy_user_for_later() {
    let t = setup().await;
    let b = t.s.session(&t.s.db.user("b").await).await;
    let words = "<p>word and more.</p>".repeat(200);
    let asked = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
    let log = asked.clone();
    let port = net::tests::raw_site(move |head| {
        let path = head.split_whitespace().nth(1).unwrap().to_string();
        log.lock().unwrap().push(path.clone());
        if path == "/slow" {
            tokio::task::block_in_place(|| std::thread::sleep(Duration::from_millis(500)));
        }
        net::tests::page("text/html", &format!("<html><head><title>T</title></head><body><article>{words}</article></body></html>"))
            .into_bytes()
    })
    .await;
    let site = format!("http://127.0.0.1:{port}");
    let count = |path: &str| asked.lock().unwrap().iter().filter(|p| *p == path).count();
    t.call("POST", "/api/documents", json!({ "url": format!("{site}/slow") })).await;
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(jobs::run_worker(t.s.state.clone(), jobs::Config::from_env(), stopped));
    while count("/slow") == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // The page is on its way, and now its user becomes busy.
    let long = db::change(&t.s.state, &"a".into()).await.unwrap();
    for i in 0..3 {
        call(&t.s, &b, "POST", "/api/documents", json!({ "url": format!("{site}/b{i}") })).await;
    }
    let started = std::time::Instant::now();
    while t.s.db.count("SELECT count(*) FROM documents WHERE user_id = 'b' AND status = 'ready'").await < 3 {
        assert!(started.elapsed() < Duration::from_secs(8), "the jobs of b wait for a");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // It is not taken again at once, and it had its turn among the users.
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE user_id = 'a' AND status = 'queued' AND attempts = 0 AND run_after > started_at + interval '2 seconds'").await, 1);
    assert_eq!(count("/slow"), 1);
    long.commit().await.unwrap();
    while t.s.db.count("SELECT count(*) FROM documents WHERE status = 'ready'").await < 4 {
        assert!(started.elapsed() < Duration::from_secs(15), "the job of a never ran");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!((count("/slow"), t.s.db.count("SELECT attempts FROM jobs WHERE user_id = 'a'").await), (2, 1));
    stop.send(true).unwrap();
    worker.await.unwrap();
}

/// A site that counts how often each path was asked for. Each answer takes a moment, so that a test can do something first.
struct Site {
    address: String,
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl Site {
    async fn new() -> Site {
        let asked = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let log = asked.clone();
        let port = net::tests::raw_site(move |head| {
            let path = head.split_whitespace().nth(1).unwrap().to_string();
            log.lock().unwrap().push(path.clone());
            tokio::task::block_in_place(|| std::thread::sleep(Duration::from_millis(200)));
            let text = "word and more. ".repeat(100);
            match path.as_str() {
                "/broken" => b"HTTP/1.1 500 X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                "/missing" | "/missing-feed" => b"HTTP/1.1 404 X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                "/pic.svg" => net::tests::page("image/svg+xml", "<svg xmlns=\"http://www.w3.org/2000/svg\"/>").into_bytes(),
                "/feed" => net::tests::page("application/rss+xml", "<rss version=\"2.0\"><channel><title>F</title><link>https://site.example.com/</link><item><title>One</title><link>https://site.example.com/1</link></item></channel></rss>").into_bytes(),
                _ => net::tests::page("text/html", &format!("<html><head><title>T</title></head><body><article><p>{text}</p><img src=\"/pic.svg\"><p>{text}</p></article></body></html>")).into_bytes(),
            }
        })
        .await;
        Site { address: format!("http://127.0.0.1:{port}"), asked }
    }

    fn count(&self, path: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|p| *p == path).count()
    }

    async fn asked_for(&self, path: &str) {
        let started = std::time::Instant::now();
        while self.count(path) == 0 {
            assert!(started.elapsed() < Duration::from_secs(10), "nobody asked for {path}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

impl Setup {
    async fn worker(&self) -> (tokio::sync::watch::Sender<bool>, tokio::task::JoinHandle<()>) {
        let (stop, stopped) = tokio::sync::watch::channel(false);
        (stop, tokio::spawn(jobs::run_worker(self.s.state.clone(), jobs::Config::from_env(), stopped)))
    }

    /// Waits until the statement gives this number.
    async fn until(&self, sql: &'static str, n: i64) {
        let started = std::time::Instant::now();
        while self.s.db.count(sql).await != n {
            assert!(started.elapsed() < Duration::from_secs(15), "{sql}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn subscribe(&self, url: &str) {
        let opml = format!("<opml version=\"2.0\"><body><outline type=\"rss\" text=\"F\" xmlUrl=\"{url}\"/></body></opml>");
        let form = crate::testdb::Send::Form(vec![("location", None, "inbox".into()), ("file", Some("f.opml"), opml)]);
        let (status, text) = self.s.send(Some(&self.token), "POST", "/api/import", form).await;
        assert_eq!(status, 200, "{text}");
    }
}

/// A job that has its page, image, feed or answer waits a while for its turn, so that nothing is fetched twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_result_waits_for_its_turn() {
    let t = setup().await;
    let site = Site::new().await;
    let (stop, worker) = t.worker().await;
    let hold = || async {
        let long = db::change(&t.s.state, &"a".into()).await.unwrap();
        // Longer than a job without a result waits.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        long.commit().await.unwrap();
    };
    t.call("POST", "/api/documents", json!({ "url": format!("{}/page", site.address) })).await;
    for path in ["/page", "/pic.svg"] {
        site.asked_for(path).await;
        hold().await;
    }
    t.until("SELECT count(*) FROM document_images", 1).await;
    t.subscribe(&format!("{}/feed", site.address)).await;
    site.asked_for("/feed").await;
    hold().await;
    t.until("SELECT count(*) FROM feeds WHERE site_url = 'https://site.example.com/' AND last_fetched_at IS NOT NULL", 1).await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE location = 'feed'").await, 1);
    t.call("POST", "/api/documents", json!({ "url": format!("{}/missing", site.address) })).await;
    site.asked_for("/missing").await;
    hold().await;
    t.until("SELECT count(*) FROM documents WHERE status = 'failed'", 1).await;
    t.until("SELECT count(*) FROM jobs WHERE status IN ('queued', 'running')", 0).await;
    for path in ["/page", "/pic.svg", "/feed", "/missing"] {
        assert_eq!(site.count(path), 1, "{path}");
    }
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE attempts != 1").await, 0);
    stop.send(true).unwrap();
    worker.await.unwrap();
}

/// A failure that can pass is recorded while the library is busy, with its attempt and its wait.
#[tokio::test(flavor = "multi_thread")]
async fn a_failure_that_can_pass_needs_no_turn() {
    let t = setup().await;
    let site = Site::new().await;
    t.call("POST", "/api/documents", json!({ "url": format!("{}/broken", site.address) })).await;
    let (stop, worker) = t.worker().await;
    site.asked_for("/broken").await;
    let long = db::change(&t.s.state, &"a".into()).await.unwrap();
    t.until("SELECT count(*) FROM jobs WHERE status = 'queued' AND attempts = 1 AND error LIKE '%500%' AND run_after > now() + interval '3 seconds'", 1).await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE status = 'processing'").await, 1);
    assert_eq!(site.count("/broken"), 1);
    long.commit().await.unwrap();
    stop.send(true).unwrap();
    worker.await.unwrap();
}

/// The database refuses to store the page. The user reads one plain sentence, and the detail is only in the log.
#[tokio::test(flavor = "multi_thread")]
async fn a_failure_of_the_database_in_words_for_the_user() {
    let t = setup().await;
    let site = Site::new().await;
    t.s.db.run("ALTER TABLE documents ADD CONSTRAINT stop CHECK (status != 'ready') NOT VALID").await;
    t.call("POST", "/api/documents", json!({ "url": format!("{}/page", site.address) })).await;
    let (stop, worker) = t.worker().await;
    for waits in [
        "SELECT count(*) FROM jobs WHERE status = 'queued' AND attempts = 1 AND error = 'Margin had a problem with its database.'",
        "SELECT count(*) FROM jobs WHERE status = 'queued' AND attempts = 2 AND error = 'Margin had a problem with its database.'",
    ] {
        t.until(waits, 1).await;
        t.s.db.run("UPDATE jobs SET run_after = now()").await;
        t.s.state.jobs.notify_one();
    }
    t.until("SELECT count(*) FROM documents WHERE status = 'failed' AND error = 'Margin had a problem with its database.'", 1).await;
    stop.send(true).unwrap();
    worker.await.unwrap();
}

/// What needs a turn and does not get it: a last failure and a feed go back to the queue once, not for each statement.
#[tokio::test(flavor = "multi_thread")]
async fn a_job_without_a_turn_runs_again_later() {
    for path in ["/missing", "/feed", "/missing-feed"] {
        let t = setup().await;
        let site = Site::new().await;
        let url = format!("{}{path}", site.address);
        if path == "/missing" {
            t.call("POST", "/api/documents", json!({ "url": url })).await;
        } else {
            t.subscribe(&url).await;
        }
        let (stop, worker) = t.worker().await;
        site.asked_for(path).await;
        let started = std::time::Instant::now();
        let long = db::change(&t.s.state, &"a".into()).await.unwrap();
        t.until("SELECT count(*) FROM jobs WHERE status = 'queued' AND attempts = 0 AND started_at IS NOT NULL AND run_after > now()", 1)
            .await;
        assert!(started.elapsed() < Duration::from_millis(4500), "{path}: {:?}", started.elapsed());
        // Nobody asks again while the user is busy.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(site.count(path), 1);
        long.commit().await.unwrap();
        t.until("SELECT count(*) FROM jobs WHERE status IN ('queued', 'running')", 0).await;
        assert_eq!((site.count(path), t.s.db.count("SELECT attempts FROM jobs").await), (2, 1), "{path}");
        let left = match path {
            "/missing" => "SELECT count(*) FROM documents WHERE status = 'failed' AND error LIKE '%404%'",
            "/feed" => "SELECT count(*) FROM feeds WHERE last_fetched_at IS NOT NULL",
            _ => "SELECT count(*) FROM feeds WHERE last_error LIKE '%404%'",
        };
        assert_eq!(t.s.db.count(left).await, 1, "{path}");
        stop.send(true).unwrap();
        worker.await.unwrap();
    }
}

/// A result that cannot be recorded does not leave the job on `running`.
#[tokio::test(flavor = "multi_thread")]
async fn a_result_that_cannot_be_recorded() {
    let t = setup().await;
    let site = Site::new().await;
    t.call("POST", "/api/documents", json!({ "url": format!("{}/missing", site.address) })).await;
    t.s.db.run("ALTER TABLE jobs ADD CONSTRAINT stop CHECK (status != 'failed')").await;
    let (stop, worker) = t.worker().await;
    t.until("SELECT count(*) FROM jobs WHERE status = 'queued' AND attempts = 0 AND started_at IS NOT NULL AND run_after > now()", 1).await;
    t.s.db.run("ALTER TABLE jobs DROP CONSTRAINT stop").await;
    t.until("SELECT count(*) FROM documents WHERE status = 'failed'", 1).await;
    stop.send(true).unwrap();
    worker.await.unwrap();
}

/// A document that is opened many times during a long change waits once, and one task stores all marks.
#[tokio::test(flavor = "multi_thread")]
async fn opened_during_a_long_change() {
    let t = setup().await;
    documents(&t.s, "a", "d", 3, "inbox", None).await;
    let long = db::change(&t.s.state, &"a".into()).await.unwrap();
    let mut last = json!(null);
    for _ in 0..10 {
        for id in ["d1", "d2"] {
            last = t.call("GET", &format!("/api/documents/{id}"), json!(null)).await["last_opened_at"].clone();
        }
    }
    assert_eq!(t.s.state.opened.count(), 2);
    assert_eq!(t.s.json(Some(&t.token), "GET", "/api/documents/nothing", json!(null)).await.0, 404);
    assert_eq!(t.s.state.opened.count(), 2);
    long.commit().await.unwrap();
    t.until("SELECT count(*) FROM documents WHERE last_opened_at IS NOT NULL", 2).await;
    assert_eq!(t.s.state.opened.count(), 0);
    assert_eq!(
        t.call("GET", "/api/documents?location=inbox", json!(null)).await.as_array().unwrap().iter().find(|d| d["id"] == "d2").unwrap()
            ["last_opened_at"],
        last
    );
    assert_eq!(t.s.db.count("SELECT count(DISTINCT rev) FROM documents WHERE last_opened_at IS NOT NULL").await, 1);
}

#[test]
fn only_so_many_opened_documents_wait() {
    let (opened, now) = (db::Opened::default(), db::now());
    let (a, b): (crate::auth::UserId, crate::auth::UserId) = ("a".into(), "b".into());
    assert!(opened.add(&a, "0".into(), now));
    for i in 0..2 * db::Opened::MOST {
        assert!(!opened.add(&a, i.to_string(), now));
    }
    assert!(!opened.add(&b, "0".into(), now));
    assert_eq!(opened.count(), db::Opened::MOST);
    assert_eq!(opened.take(&a).len(), db::Opened::MOST);
    assert!(opened.add(&b, "0".into(), now) && opened.add(&a, "0".into(), now));
}

/// One import of a user at a time. The mark goes away with the task, also when it panics.
#[tokio::test(flavor = "multi_thread")]
async fn one_import_at_a_time() {
    let t = setup().await;
    let b = t.s.session(&t.s.db.user("b").await).await;
    let import = |token: String, dry_run: bool| {
        let form = crate::testdb::Send::Form(vec![
            ("location", None, "inbox".into()),
            ("dry_run", None, dry_run.to_string()),
            ("file", Some("l.txt"), "https://x.example.com/1".into()),
        ]);
        let s = &t.s;
        async move { s.send(Some(&token), "POST", "/api/import", form).await }
    };
    // The first import waits for its turn.
    let long = db::change(&t.s.state, &"a".into()).await.unwrap();
    let second = async {
        while t.s.state.imports.busy().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(
            import(t.token.clone(), false).await,
            (400, json!({ "error": "An import is still running. Wait until it is done." }).to_string())
        );
        assert_eq!(import(t.token.clone(), true).await.0, 200);
        assert_eq!(import(b.clone(), false).await.0, 200);
        long.commit().await.unwrap();
    };
    let (first, ()) = tokio::join!(import(t.token.clone(), false), second);
    assert_eq!(first.0, 200);
    assert_eq!(import(t.token.clone(), false).await.0, 200);
    let guard = t.s.state.imports.try_take(&"a".into()).unwrap();
    let task = tokio::spawn(async move {
        let _guard = guard;
        panic!("on purpose");
    });
    assert!(task.await.is_err());
    assert!(t.s.state.imports.try_take(&"a".into()).is_some());
}

/// The counts of an import are what it stored, also when somebody added the same things after the plan.
#[tokio::test(flavor = "multi_thread")]
async fn counts_of_an_import_that_is_late() {
    let t = setup().await;
    let opml = "<opml version=\"2.0\"><body><outline type=\"rss\" text=\"1\" xmlUrl=\"https://f.example.com/1\"/><outline type=\"rss\" text=\"2\" xmlUrl=\"https://f.example.com/2\"/></body></opml>";
    let form = crate::testdb::Send::Form(vec![("location", None, "inbox".into()), ("file", Some("f.opml"), opml.into())]);
    let mut long = db::change(&t.s.state, &"a".into()).await.unwrap();
    let other = async {
        while t.s.state.imports.busy().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // The plan is made, and the import waits for its turn.
        tokio::time::sleep(Duration::from_millis(300)).await;
        sqlx::query("INSERT INTO feeds (user_id, id, url, title, created_at) VALUES ('a', 'f', 'https://f.example.com/2', 'F', now())")
            .execute(&mut *long)
            .await
            .unwrap();
        long.commit().await.unwrap();
    };
    let (answer, ()) = tokio::join!(t.s.send(Some(&t.token), "POST", "/api/import", form), other);
    let v: Value = serde_json::from_str(&answer.1).unwrap();
    assert_eq!((answer.0, &v["feeds"], &v["existing_feeds"]), (200, &json!(1), &json!(1)));
    let history = t.call("GET", "/api/imports", json!(null)).await;
    assert_eq!((&history[0]["feeds"], &history[0]["existing"]), (&json!(1), &json!(1)));
}

/// The counter is locked by a change that then takes higher numbers. The restart waits, longer than one attempt, and does
/// not set the counter back.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_during_a_change() {
    let t = setup().await;
    documents(&t.s, "a", "d", 2, "inbox", None).await;
    let mut long = db::change(&t.s.state, &"a".into()).await.unwrap();
    let change = async {
        tokio::time::sleep(Duration::from_millis(2500)).await;
        sqlx::query("UPDATE sync_state SET rev = rev + 100000 WHERE user_id = 'a'").execute(&mut *long).await.unwrap();
        sqlx::query("UPDATE documents SET note = 'n' WHERE id = 'd1'").execute(&mut *long).await.unwrap();
        long.commit().await.unwrap();
    };
    let (done, ()) = tokio::join!(sync::restart_cli(&t.s.db.pool), change);
    done.unwrap();
    assert_eq!(
        t.s.db
            .count(
                "SELECT count(*) FROM documents d JOIN sync_state s ON s.user_id = d.user_id WHERE d.rev >= s.rev OR d.rev >= s.pruned_rev"
            )
            .await,
        0
    );
    assert_eq!(t.call("GET", "/api/sync", json!(null)).await["documents"].as_array().unwrap().len(), 2);
}

/// The items of a new subscription wait for a feed that another server has locked.
#[tokio::test(flavor = "multi_thread")]
async fn a_subscription_that_waits_too_long() {
    let t = setup().await;
    let site = Site::new().await;
    let url = format!("{}/feed", site.address);
    t.call("POST", "/api/feeds", json!({ "url": url })).await;
    let mut other = t.s.db.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM feeds FOR UPDATE").execute(&mut *other).await.unwrap();
    let answer = t.s.json(Some(&t.token), "POST", "/api/feeds", json!({ "url": url })).await;
    assert_eq!(answer, (503, json!({ "error": "Another change of your library takes long. Try again in a moment." })));
}

// ---------------------------------------------------------------- which statement changes what

/// Every column of a synced table is counted by a trigger, or it is here with the reason why not. A new column makes this
/// test fail until somebody decides.
#[tokio::test]
async fn every_column_is_decided() {
    let t = setup().await;
    let rows: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT c.relname::text, a.attname::text, EXISTS (SELECT 1 FROM pg_trigger g WHERE g.tgrelid = c.oid AND g.tgname LIKE 'sync_update%' AND a.attnum = ANY (g.tgattr::int2[]))
         FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid
         WHERE c.relnamespace = current_schema()::regnamespace AND c.relname IN ('documents', 'highlights', 'feeds', 'views', 'user_settings') AND c.relkind = 'r' AND a.attnum > 0 AND NOT a.attisdropped",
    )
    .fetch_all(&t.s.db.pool)
    .await
    .unwrap();
    let mut left_out: Vec<String> =
        rows.iter().filter(|(_, _, counted)| !counted).map(|(table, column, _)| format!("{table}.{column}")).collect();
    // What every table has, and what never changes.
    left_out.retain(|c| ![".id", ".user_id", ".rev", ".content_rev", ".doc_id"].iter().any(|end| c.ends_with(end)));
    left_out.sort();
    assert_eq!(
        left_out,
        [
            // Where the file of a PDF is. The client asks the server for the file by the id of the document.
            "documents.file_path",
            // In the row, but it changes together with the title or `edited_fields`, or in a request that sets `updated_at`. The one
            // exception is in `a_title_from_before_without_a_number`.
            "documents.found_title",
            // Only the server asks it, before it fetches images.
            "documents.from_token",
            // Only the server uses this one.
            "documents.import_id",
            // Only the job that organizes the library uses these two, through the filter of the server.
            "documents.organize_version",
            "documents.organized_at",
            // Only the start of the server asks for it.
            "documents.pdf_refetched_at",
            "documents.pdf_search_version",
            "documents.pdf_text_version",
            // Only the lookups of the server use these two.
            "documents.read_from_key",
            "documents.url_key",
            // Every feed is polled every 15 minutes.
            "feeds.last_fetched_at",
            // Only the daily review uses it, and the server chooses that.
            "highlights.reviewed_at",
        ]
    );
    // A trigger also compares each of its columns: one that is only in the first list of the trigger never gives a number.
    let triggers: Vec<(String, String, Vec<String>)> = sqlx::query_as(
        "SELECT g.tgrelid::regclass::text || '.' || g.tgname, pg_get_triggerdef(g.oid),
            ARRAY(SELECT a.attname::text FROM pg_attribute a WHERE a.attrelid = g.tgrelid AND a.attnum = ANY (g.tgattr::int2[]))
         FROM pg_trigger g JOIN pg_class c ON c.oid = g.tgrelid WHERE c.relnamespace = current_schema()::regnamespace AND g.tgname LIKE 'sync_update%'",
    )
    .fetch_all(&t.s.db.pool)
    .await
    .unwrap();
    assert_eq!(triggers.iter().filter(|(_, _, columns)| !columns.is_empty()).count(), 6);
    for (name, definition, columns) in triggers {
        let when = definition.split_once(" WHEN ").map_or("", |(_, when)| when).replace('"', "");
        let words: BTreeSet<&str> = when.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).collect();
        for column in columns {
            for side in ["old", "new"] {
                // The user and the key of a setting never change, so the new key is enough.
                if name == "user_settings.sync_update" && column == "key" && side == "old" {
                    continue;
                }
                assert!(words.contains(format!("{side}.{column}").as_str()), "{name} does not compare {side}.{column}");
            }
        }
    }
    let tables: Vec<String> = sqlx::query_scalar("SELECT DISTINCT tgrelid::regclass::text FROM pg_trigger WHERE tgname LIKE 'sync_%' AND tgrelid IN (SELECT oid FROM pg_class WHERE relnamespace = current_schema()::regnamespace) ORDER BY 1")
        .fetch_all(&t.s.db.pool)
        .await
        .unwrap();
    assert_eq!(
        tables,
        ["doc_tags", "doc_topics", "document_images", "documents", "feeds", "highlights", "shares", "user_settings", "views"]
    );
}

/// `found_title` is in the row and in no trigger. Each request that changes it gives the row a number for another reason, except one.
#[tokio::test]
async fn a_title_from_before_without_a_number() {
    let t = setup().await;
    documents(&t.s, "a", "d", 1, "later", None).await;
    let token =
        t.call("POST", "/api/account/tokens", json!({ "name": "Job", "scope": "organize" })).await["token"].as_str().unwrap().to_string();
    let old = t.call("GET", "/api/documents/d1", json!(null)).await["title"].clone();
    let job = async || {
        let upto = t.upto().await;
        call(&t.s, &token, "PUT", "/api/documents/d1/organize", json!({ "version": 1, "title": "Of the job" })).await;
        assert_eq!(t.since(upto).await, changes(&["d1"], &[], &[]));
        assert_eq!(t.call("GET", "/api/sync", json!(null)).await["documents"][0]["found_title"], old);
    };
    let gone = async || assert_eq!(t.call("GET", "/api/sync", json!(null)).await["documents"][0]["found_title"], json!(null));
    job().await;
    // "Put back", and the undo of an edit.
    t.after("PATCH", "/api/documents/d1", json!({ "title": old }), changes(&["d1"], &[], &[])).await;
    gone().await;
    t.after("PATCH", "/api/documents/d1", json!({ "title": "Of the job" }), changes(&["d1"], &[], &[])).await;
    assert_eq!(t.call("GET", "/api/sync", json!(null)).await["documents"][0]["found_title"], old);
    // The undo of an entry of the log, and the removal of everything.
    let log = t.call("GET", "/api/documents/d1/organize-log", json!(null)).await[0]["id"].clone();
    t.after("POST", "/api/organize/undo", json!({ "log_id": log }), changes(&["d1"], &[], &[])).await;
    gone().await;
    job().await;
    t.after("DELETE", "/api/organize", json!(null), changes(&["d1"], &[], &[])).await;
    gone().await;
    // The exception: the user sends the very title of the job to this route. No app of Margin sends a title there. The answer has the row,
    // and other clients show the old title as "from before" until something else of the row changes.
    job().await;
    t.after("PUT", "/api/documents/d1/organize", json!({ "title": "Of the job" }), changes(&[], &[], &[])).await;
    gone().await;
}

/// The address that a text was read from gives a number by itself, and is not new content. Its key gives none.
#[tokio::test]
async fn the_second_address_is_in_the_sync() {
    let t = setup().await;
    documents(&t.s, "a", "d", 1, "later", None).await;
    t.after_sql("UPDATE documents SET read_from = 'https://archive.example.com/1' WHERE id = 'd1'", changes(&["d1"], &[], &[])).await;
    t.after_sql("UPDATE documents SET read_from_key = 'https://archive.example.com/1' WHERE id = 'd1'", changes(&[], &[], &[])).await;
    assert_eq!(t.call("GET", "/api/sync", json!(null)).await["documents"][0]["read_from"], "https://archive.example.com/1");
}

/// The furthest place gives a number by itself, and is not new content.
#[tokio::test]
async fn the_furthest_place_is_in_the_sync() {
    let t = setup().await;
    documents(&t.s, "a", "d", 1, "later", None).await;
    t.after_sql("UPDATE documents SET furthest_progress = 0.7 WHERE id = 'd1'", changes(&["d1"], &[], &[])).await;
    t.after_sql("UPDATE documents SET furthest_progress = 0.7 WHERE id = 'd1'", changes(&[], &[], &[])).await;
    let page = t.call("GET", "/api/sync", json!(null)).await;
    assert_eq!((&page["documents"][0]["reading_progress"], &page["documents"][0]["furthest_progress"]), (&json!(0.0), &json!(0.7)));
}

#[tokio::test]
async fn requests_that_change_documents() {
    let t = setup().await;
    documents(&t.s, "a", "d", 4, "inbox", None).await;
    let none = || changes(&[], &[], &[]);
    let d1 = || changes(&["d1"], &[], &[]);
    // Opening: `last_opened_at`.
    t.after("GET", "/api/documents/d1", json!(null), d1()).await;
    for body in [
        json!({ "reading_progress": 0.4 }),
        json!({ "furthest_progress": 0.6 }),
        json!({ "note": "n" }),
        json!({ "location": "later" }),
        json!({ "seen": false }),
        json!({ "tags": ["one", "two"] }),
        json!({ "tags": ["one"] }),
        json!({ "tags": [] }),
        json!({ "title": "New", "author": "A", "site_name": "S", "excerpt": "E", "image_url": "https://x.example.com/i.png", "published_at": "2020-01-01" }),
    ] {
        t.after("PATCH", "/api/documents/d1", body, d1()).await;
    }
    // Reading changes nothing, and neither does syncing.
    for path in ["/api/documents", "/api/counts", "/api/documents/d1/highlights", "/api/sync"] {
        t.after("GET", path, json!(null), none()).await;
    }
    t.after("POST", "/api/sync/content", json!({ "ids": ["d1", "d2"] }), none()).await;

    t.after("POST", "/api/documents/bulk-move", json!({ "from": "inbox", "to": "later" }), changes(&["d2", "d3", "d4"], &[], &[])).await;
    let bulk = |action: Value| json!({ "select": { "ids": ["d1", "d2", "nothing"] }, "action": action });
    let both = || changes(&["d1", "d2"], &[], &[]);
    t.after("POST", "/api/documents/bulk", bulk(json!({ "count": true })), none()).await;
    t.after("POST", "/api/documents/bulk", bulk(json!({ "add_tag": "b" })), both()).await;
    t.after("POST", "/api/documents/bulk", bulk(json!({ "add_tag": "b" })), none()).await;
    t.after("POST", "/api/documents/bulk", bulk(json!({ "remove_tag": "b" })), both()).await;
    t.after("POST", "/api/documents/bulk", bulk(json!({ "move": "archive" })), both()).await;
    t.call("PATCH", "/api/documents/d1", json!({ "seen": false })).await;
    t.after("POST", "/api/documents/bulk", bulk(json!({ "seen": false })), changes(&["d2"], &[], &[])).await;
    t.after("POST", "/api/documents/bulk", bulk(json!({ "delete": true })), both()).await;
    t.after("POST", "/api/documents/bulk", bulk(json!({ "restore": true })), both()).await;

    // A public link, a new one in its place, and none.
    t.after("POST", "/api/documents/d1/share", json!(null), d1()).await;
    t.after("POST", "/api/documents/d1/share", json!(null), d1()).await;
    t.after("DELETE", "/api/documents/d1/share", json!(null), d1()).await;
    t.after("DELETE", "/api/documents/d1/share", json!(null), none()).await;
    t.call("POST", "/api/documents/d1/share", json!(null)).await;

    // What a job says of a document, and the user too. A topic belongs to the row of its documents.
    t.after("POST", "/api/topics", json!({ "name": "ai" }), none()).await;
    for body in [
        json!({ "summary": "Short." }),
        json!({ "kind": "news" }),
        json!({ "language": "en" }),
        json!({ "problem": "paywall" }),
        json!({ "topics": ["ai"] }),
        json!({ "title": "Newer" }),
        json!({ "summary": null, "kind": null, "language": null, "problem": null }),
    ] {
        t.after("PUT", "/api/documents/d1/organize", body.clone(), d1()).await;
        t.after("PUT", "/api/documents/d1/organize", body, none()).await;
    }
    t.after("GET", "/api/topics", json!(null), none()).await;
    t.after("PATCH", "/api/topics/ai", json!({ "description": "About it" }), none()).await;
    t.after("PATCH", "/api/topics/ai", json!({ "name": "ml/agents" }), d1()).await;
    t.after("DELETE", "/api/topics/ml/agents", json!(null), d1()).await;
    t.after("DELETE", "/api/organize", json!(null), none()).await;
    t.after_sql("UPDATE documents SET organized_at = now(), organize_version = 3, found_title = 'x' WHERE id = 'd1'", none()).await;

    t.after("DELETE", "/api/documents/d1", json!(null), d1()).await;
    t.after("POST", "/api/documents/d1/restore", json!(null), d1()).await;
    t.s.db.run("UPDATE documents SET status = 'failed' WHERE id = 'd1'").await;
    t.after("POST", "/api/documents/d1/retry", json!(null), changes(&["d1"], &["d1"], &[])).await;
    t.after("DELETE", "/api/documents/d1?permanent=true", json!(null), changes(&[], &[], &["-documents:d1"])).await;

    let saved = t.call("POST", "/api/documents", json!({ "url": "https://x.example.com/new", "tags": ["x"] })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    // Again: it comes to the top.
    t.after("POST", "/api/documents", json!({ "url": "https://x.example.com/new" }), changes(&[&saved], &[], &[])).await;
}

/// A client that got no answer sends its new highlight again.
#[tokio::test]
async fn a_highlight_with_an_id_of_the_client_is_made_once() {
    let t = setup().await;
    documents(&t.s, "a", "d", 2, "inbox", None).await;
    let id = "0b6f7a3e-5a1c-4c55-9d0e-0123456789ab";
    let body = json!({ "id": id, "text": "x", "note": "n", "tags": ["b", "a"], "start_offset": 0, "end_offset": 3 });
    let path = "/api/documents/d1/highlights";
    let start = t.upto().await;
    let made = t.call("POST", path, body.clone()).await;
    assert_eq!((&made["id"], &made["tags"]), (&json!(id), &json!(["a", "b"])));
    assert_eq!(t.since(start).await, changes(&["d1"], &[], &[&format!("highlights:{id}")]));
    let rev = t.upto().await;
    // The same again, also in another spelling of the id, is the same row with the same number.
    assert_eq!(t.call("POST", path, body.clone()).await, made);
    let mut upper = body.clone();
    upper["id"] = json!(id.to_uppercase());
    assert_eq!(t.call("POST", path, upper).await, made);
    // What changed in the meantime stays.
    let changed = t.call("PATCH", &format!("/api/highlights/{id}"), json!({ "note": "new" })).await;
    assert_ne!(t.upto().await, rev);
    let rev = t.upto().await;
    assert_eq!(t.call("POST", path, body.clone()).await, changed);
    assert_eq!(t.upto().await, rev);
    assert_eq!(t.s.db.count("SELECT count(*) FROM highlights").await, 1);

    // An id of another document, of another user, and one that is no UUID: one answer for all, and nothing changes.
    let other = t.s.db.user("b").await;
    let token = t.s.session(&other).await;
    documents(&t.s, "b", "bd", 1, "inbox", None).await;
    let theirs = call(&t.s, &token, "GET", "/api/sync", json!(null)).await["upto"].clone();
    let mut wrong = body.clone();
    wrong["id"] = json!("not-a-uuid");
    let mut answers = vec![t.s.json(Some(&token), "POST", "/api/documents/bd1/highlights", body.clone()).await];
    answers.push(t.s.json(Some(&token), "POST", "/api/documents/bd1/highlights", wrong).await);
    let own = t.s.session(&auth::UserId::from("a")).await;
    answers.push(t.s.json(Some(&own), "POST", "/api/documents/d2/highlights", body.clone()).await);
    for answer in answers {
        assert_eq!(answer, (400, json!({ "error": "The id of the highlight is not valid." })));
    }
    assert_eq!(t.s.json(Some(&token), "POST", path, body).await.0, 404);
    assert_eq!(t.upto().await, rev);
    assert_eq!(call(&t.s, &token, "GET", "/api/sync", json!(null)).await["upto"], theirs);
    assert_eq!(t.s.db.count("SELECT count(*) FROM highlights").await, 1);
}

/// Two requests for the same new highlight at the same time: the first one has no answer yet, and the client sends it again.
#[tokio::test(flavor = "multi_thread")]
async fn the_same_highlight_twice_at_the_same_time() {
    let t = setup().await;
    documents(&t.s, "a", "d", 1, "inbox", None).await;
    for i in 0..20 {
        let body =
            json!({ "id": format!("0b6f7a3e-5a1c-4c55-9d0e-0123456789{i:02}"), "text": "x", "start_offset": i, "end_offset": i + 1 });
        let make = || t.call("POST", "/api/documents/d1/highlights", body.clone());
        let (one, two, three) = tokio::join!(make(), make(), make());
        assert_eq!((&one, &one), (&two, &three));
        assert_eq!(t.call("GET", "/api/documents?limit=1", json!(null)).await[0]["highlight_count"], json!(i + 1));
    }
    assert_eq!(t.s.db.count("SELECT count(*) FROM highlights").await, 20);
}

/// A client says which tags it adds and removes. It need not know the others, and they stay, also those of another device.
#[tokio::test]
async fn tags_that_are_added_and_removed() {
    let t = setup().await;
    documents(&t.s, "a", "d", 1, "inbox", None).await;
    let doc = "/api/documents/d1";
    let h = t.call("POST", "/api/documents/d1/highlights", json!({ "text": "x", "start_offset": 0, "end_offset": 3 })).await;
    let mark = format!("/api/highlights/{}", h["id"].as_str().unwrap());
    for path in [doc, &mark] {
        let tags = async |body: Value| t.call("PATCH", path, body).await["tags"].clone();
        tags(json!({ "tags": ["theirs", "old"] })).await;
        assert_eq!(tags(json!({ "add_tags": [" Mine ", "theirs", ""], "remove_tags": ["OLD", "never"] })).await, json!(["mine", "theirs"]));
        // Nothing to change is no change of the tags. A tag that is in both is added.
        assert_eq!(tags(json!({ "add_tags": [], "remove_tags": [] })).await, json!(["mine", "theirs"]));
        assert_eq!(tags(json!({ "add_tags": ["mine"], "remove_tags": ["mine"] })).await, json!(["mine", "theirs"]));
        // Together with all tags, these come after them.
        assert_eq!(tags(json!({ "tags": ["a", "b"], "add_tags": ["c"], "remove_tags": ["a"] })).await, json!(["b", "c"]));
    }
    // Also in the Trash, where a bulk action would leave the document out.
    t.call("DELETE", doc, json!(null)).await;
    assert_eq!(t.call("PATCH", doc, json!({ "add_tags": ["x"] })).await["tags"], json!(["b", "c", "x"]));
    // Another user has none of this.
    let other = t.s.session(&t.s.db.user("b").await).await;
    for path in [doc, &mark] {
        assert_eq!(t.s.json(Some(&other), "PATCH", path, json!({ "add_tags": ["y"] })).await.0, 404);
    }
    assert_eq!(t.s.db.count("SELECT count(*) FROM doc_tags WHERE name = 'y'").await, 0);
}

/// The changes that a client keeps while it is offline. It sends one again when it got no answer, and nothing else may come of that.
#[tokio::test]
async fn changes_that_wait_on_a_device_are_safe_to_send_twice() {
    let t = setup().await;
    documents(&t.s, "a", "d", 2, "inbox", None).await;
    feed(&t.s, "a", "f", "https://x.example.com/rss").await;
    documents(&t.s, "a", "i", 3, "feed", Some("f")).await;
    let h = t.call("POST", "/api/documents/d1/highlights", json!({ "text": "x", "start_offset": 0, "end_offset": 3 })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let state = async || {
        let page = t.call("GET", "/api/sync", json!(null)).await;
        let mut rows: Vec<Value> = ["documents", "highlights"].iter().flat_map(|k| page[k].as_array().unwrap().clone()).collect();
        for row in &mut rows {
            let row = row.as_object_mut().unwrap();
            let trashed = row.get("deleted_at").is_some_and(|t| !t.is_null());
            // Only the times and the numbers of the changes may differ.
            for field in ["updated_at", "deleted_at", "rev", "content_rev"] {
                row.remove(field);
            }
            row.insert("trashed".into(), json!(trashed));
        }
        rows.sort_by_key(|r| r["id"].to_string());
        rows
    };
    let jobs = || t.s.db.count("SELECT count(*) FROM jobs");
    let mut before = state().await;
    for (method, path, body) in [
        ("PATCH", "/api/documents/d1".to_string(), json!({ "location": "archive" })),
        // Out of the Feed: this one also asks for the full page.
        ("PATCH", "/api/documents/i1".into(), json!({ "location": "later" })),
        ("PATCH", "/api/documents/d1".into(), json!({ "tags": ["b", "a"] })),
        ("PATCH", "/api/documents/d1".into(), json!({ "note": "n" })),
        ("PATCH", "/api/documents/d1".into(), json!({ "title": "New", "author": "A" })),
        ("PATCH", "/api/documents/d1".into(), json!({ "title": "Old", "as_found": ["title"] })),
        ("POST", "/api/documents/bulk".into(), json!({ "select": { "ids": ["i2", "i3", "gone"] }, "action": { "seen": true } })),
        ("DELETE", "/api/documents/d2".into(), json!(null)),
        ("POST", "/api/documents/d2/restore".into(), json!(null)),
        ("PATCH", format!("/api/highlights/{h}"), json!({ "color": "blue", "tags": ["t"], "note": "n" })),
        ("PATCH", "/api/documents/d1".into(), json!({ "add_tags": ["c"], "remove_tags": ["a"] })),
        ("PATCH", format!("/api/highlights/{h}"), json!({ "add_tags": ["u"], "remove_tags": ["t"] })),
    ] {
        t.call(method, &path, body.clone()).await;
        let (once, queued) = (state().await, jobs().await);
        assert_ne!(once, before, "{method} {path} {body}");
        t.call(method, &path, body.clone()).await;
        assert_eq!((state().await, jobs().await), (once.clone(), queued), "{method} {path} {body}");
        before = once;
    }
    let highlight = format!("/api/highlights/{h}");
    assert_eq!(t.s.json(Some(&t.token), "DELETE", &highlight, json!(null)).await.0, 200);
    assert_eq!(t.s.json(Some(&t.token), "DELETE", &highlight, json!(null)).await.0, 404);
}

#[tokio::test]
async fn requests_that_change_other_things() {
    let t = setup().await;
    documents(&t.s, "a", "d", 2, "inbox", None).await;
    let h = t.call("POST", "/api/documents/d1/highlights", json!({ "text": "x", "start_offset": 0, "end_offset": 3 })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (mark, gone) = (format!("highlights:{h}"), format!("-highlights:{h}"));
    // The document has the number of its highlights.
    let start = t.upto().await;
    let h2 = t.call("POST", "/api/documents/d2/highlights", json!({ "text": "x", "start_offset": 0, "end_offset": 3 })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(t.since(start).await, changes(&["d2"], &[], &[&format!("highlights:{h2}")]));
    t.after("PATCH", &format!("/api/highlights/{h}"), json!({ "note": "n", "tags": ["t"], "color": "blue" }), changes(&[], &[], &[&mark]))
        .await;
    t.after("DELETE", &format!("/api/highlights/{h}"), json!(null), changes(&["d1"], &[], &[&gone])).await;

    let v = |view: &Value| view["id"].as_str().unwrap().to_string();
    let v1 = v(&t.call("POST", "/api/views", json!({ "name": "One", "query": "tag:a" })).await);
    let start = t.upto().await;
    let v2 = v(&t.call("POST", "/api/views", json!({ "name": "Two", "query": "tag:b" })).await);
    assert_eq!(t.since(start).await, changes(&[], &[], &[&format!("views:{v2}")]));
    t.after("PATCH", &format!("/api/views/{v1}"), json!({ "pinned": true, "on_home": true }), changes(&[], &[], &[&format!("views:{v1}")]))
        .await;
    t.after("PATCH", &format!("/api/views/{v1}"), json!({ "pinned": true }), changes(&[], &[], &[])).await;
    t.after("POST", "/api/views/order", json!({ "ids": [v2, v1] }), changes(&[], &[], &[&format!("views:{v1}"), &format!("views:{v2}")]))
        .await;
    t.after("DELETE", &format!("/api/views/{v1}"), json!(null), changes(&[], &[], &[&format!("-views:{v1}")])).await;

    t.after("PUT", "/api/settings", json!({ "theme": "sepia" }), changes(&[], &[], &["settings"])).await;
    t.after("PUT", "/api/settings", json!({ "theme": "sepia" }), changes(&[], &[], &[])).await;
    // The server keeps notes of its own there.
    t.after_sql("INSERT INTO user_settings (user_id, key, value) VALUES ('a', 'note', '1')", changes(&[], &[], &[])).await;

    for f in ["f1", "f2"] {
        feed(&t.s, "a", f, &format!("https://x.example.com/{f}")).await;
    }
    documents(&t.s, "a", "i", 3, "feed", Some("f1")).await;
    documents(&t.s, "a", "j", 1, "feed", Some("f2")).await;
    t.after("PATCH", "/api/feeds/f1", json!({ "folder": "News" }), changes(&[], &[], &["feeds:f1"])).await;
    t.after("POST", "/api/feeds/rename-folder", json!({ "from": "News", "to": "Papers" }), changes(&[], &[], &["feeds:f1"])).await;
    t.call("GET", "/api/documents/i1", json!(null)).await;
    // Only what was not seen yet.
    t.after("POST", "/api/feed/mark-seen", json!({ "feed_id": "f1" }), changes(&["i2", "i3"], &[], &[])).await;
    t.call("PATCH", "/api/documents/i1", json!({ "location": "later" })).await;
    // The item in the library stays, without its feed.
    t.after("DELETE", "/api/feeds/f1", json!(null), changes(&["i1"], &[], &["-feeds:f1", "-documents:i2", "-documents:i3"])).await;

    // A document takes its highlights along: they get no line of their own.
    t.call("DELETE", "/api/documents/d2", json!(null)).await;
    t.after("POST", "/api/trash/empty", json!(null), changes(&[], &[], &["-documents:d2"])).await;
}

/// Imports, and what their screen does with the links that failed.
#[tokio::test]
async fn an_import() {
    let t = setup().await;
    let start = t.upto().await;
    let links = (1..=300).map(|i| format!("https://x.example.com/{i}")).collect::<Vec<_>>().join("\n");
    let form = crate::testdb::Send::Form(vec![("location", None, "inbox".into()), ("file", Some("links.txt"), links)]);
    let (status, text) = t.s.send(Some(&t.token), "POST", "/api/import", form).await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(t.since(start).await.documents.len(), 300);
    assert_eq!(t.s.db.count("SELECT count(DISTINCT rev) FROM documents").await, 1);
    let import = serde_json::from_str::<Value>(&text).unwrap()["import_id"].as_i64().unwrap();
    let one: String = sqlx::query_scalar("UPDATE documents SET status = 'failed' WHERE url LIKE '%/1' RETURNING id")
        .fetch_one(&t.s.db.pool)
        .await
        .unwrap();
    t.after("POST", &format!("/api/imports/{import}/retry-failed"), json!(null), changes(&[&one], &[&one], &[])).await;
    t.s.db.run("UPDATE documents SET status = 'failed' WHERE url LIKE '%/1'").await;
    t.after("DELETE", &format!("/api/imports/{import}/failed"), json!(null), changes(&[], &[], &[&format!("-documents:{one}")])).await;
}

/// A large import is stored in parts. When it stops halfway, its row says what is there, and the same file adds the rest.
#[tokio::test(flavor = "multi_thread")]
async fn an_import_that_stops_halfway() {
    let t = setup().await;
    let links = (1..=1200).map(|i| format!("https://x.example.com/{i}")).collect::<Vec<_>>().join("\n");
    let import = || async {
        let form = crate::testdb::Send::Form(vec![("location", None, "inbox".into()), ("file", Some("links.txt"), links.clone())]);
        let (status, text) = t.s.send(Some(&t.token), "POST", "/api/import", form).await;
        (status, serde_json::from_str::<Value>(&text).unwrap())
    };
    // The second part of 500 fails.
    t.s.db.run("ALTER TABLE documents ADD CONSTRAINT stop CHECK (url NOT LIKE '%/900')").await;
    let (status, v) = import().await;
    assert_eq!(status, 500);
    assert_eq!(v["error"], json!("The server had a problem with its database after 500 links. What was added is in your library. Import the file again to add the rest."));
    let history = t.call("GET", "/api/imports", json!(null)).await;
    assert_eq!(
        (history.as_array().unwrap().len(), &history[0]["links"], &history[0]["processing"], &history[0]["existing"]),
        (1, &json!(500), &json!(500), &json!(0))
    );
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs").await, 500);
    let first = history[0]["id"].clone();
    t.s.db.run("UPDATE documents SET status = 'failed' WHERE url LIKE '%/7'").await;
    assert_eq!(t.call("POST", &format!("/api/imports/{first}/retry-failed"), json!(null)).await["retried"], json!(1));

    t.s.db.run("ALTER TABLE documents DROP CONSTRAINT stop").await;
    let (status, v) = import().await;
    assert_eq!((status, &v["links"], &v["existing_links"]), (200, &json!(700), &json!(500)));
    let history = t.call("GET", "/api/imports", json!(null)).await;
    assert_eq!((&history[0]["links"], &history[0]["existing"], &history[1]["links"]), (&json!(700), &json!(500), &json!(500)));
    assert_eq!(t.s.db.count("SELECT count(DISTINCT url) FROM documents").await, 1200);
    // The first line of the file is still the newest.
    assert_eq!(t.s.db.count("SELECT count(*) FROM (SELECT url, lag(url) OVER (ORDER BY saved_at DESC) AS above FROM documents WHERE import_id = (SELECT max(id) FROM imports)) x
        WHERE split_part(url, '/', 4)::int <= split_part(above, '/', 4)::int").await, 0);
}

/// A link that the user saves while the import runs is not there twice, and other changes get their turn in between.
#[tokio::test(flavor = "multi_thread")]
async fn other_changes_between_the_parts_of_an_import() {
    let t = setup().await;
    documents(&t.s, "a", "d", 1, "inbox", None).await;
    let links = (1..=6000).map(|i| format!("https://y.example.com/{i}")).collect::<Vec<_>>().join("\n");
    let form = crate::testdb::Send::Form(vec![("location", None, "inbox".into()), ("file", Some("links.txt"), links)]);
    let importing = std::sync::atomic::AtomicBool::new(true);
    let import = async {
        let answer = t.s.send(Some(&t.token), "POST", "/api/import", form).await;
        importing.store(false, std::sync::atomic::Ordering::Relaxed);
        answer
    };
    let changes = async {
        while t.s.db.count("SELECT count(*) FROM imports").await == 0 {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        t.call("POST", "/api/documents", json!({ "url": "https://y.example.com/5999" })).await;
        let mut n = 0;
        while importing.load(std::sync::atomic::Ordering::Relaxed) {
            t.call("PATCH", "/api/documents/d1", json!({ "reading_progress": 0.1 })).await;
            n += 1;
        }
        n
    };
    let ((status, text), n) = tokio::join!(import, changes);
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!((status, &v["links"], &v["existing_links"]), (200, &json!(5999), &json!(1)));
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE url LIKE '%/5999'").await, 1);
    assert!(n > 3, "{n} changes in between");
}

/// The jobs of the server: a page that is read, its images, a feed, the full article of an item.
#[tokio::test(flavor = "multi_thread")]
async fn what_the_worker_changes() {
    let t = setup().await;
    let words = "<p>word and more.</p>".repeat(200);
    let port = net::tests::raw_site(move |head| {
        let path = head.split_whitespace().nth(1).unwrap().to_string();
        match path.as_str() {
            "/page" | "/item" => net::tests::page("text/html", &format!("<html><head><title>T</title></head><body><article>{words}<img src=\"/1.png\">{words}</article></body></html>")).into_bytes(),
            "/1.png" => b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n\x89PNG\r\n\x1a\n1".to_vec(),
            "/rss" => net::tests::page("application/rss+xml", "<rss version=\"2.0\"><channel><title>F</title><link>https://x.example.com</link><item><title>I</title><link>https://x.example.com/i</link><description>Short</description></item></channel></rss>").into_bytes(),
            _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        }
    })
    .await;
    let site = format!("http://127.0.0.1:{port}");
    let start = t.upto().await;
    let page = t.call("POST", "/api/documents", json!({ "url": format!("{site}/page") })).await["id"].as_str().unwrap().to_string();
    let bad = t.call("POST", "/api/documents", json!({ "url": format!("{site}/missing") })).await["id"].as_str().unwrap().to_string();
    assert_eq!(t.since(start).await, changes(&[&page, &bad], &[&page, &bad], &[]));
    let start = t.upto().await;
    t.work().await;
    assert_eq!(t.since(start).await, changes(&[&page, &bad], &[&page, &bad], &[]));
    // The list of the copies of images is part of the content.
    assert_eq!(t.s.db.count("SELECT count(*) FROM document_images").await, 1);
    t.after_sql("DELETE FROM document_images", changes(&[&page], &[&page], &[])).await;

    feed(&t.s, "a", "f", &format!("{site}/rss")).await;
    let before = t.upto().await;
    assert_eq!(feeds::refresh(&t.s.state, None).await, 1);
    let item: String = sqlx::query_scalar("SELECT id FROM documents WHERE feed_id = 'f'").fetch_one(&t.s.db.pool).await.unwrap();
    assert_eq!(t.since(before).await, changes(&[&item], &[&item], &[]));
    // The next poll has nothing new. It writes the time of the poll, and wakes nobody.
    let before = t.upto().await;
    t.s.db.run("UPDATE feeds SET last_fetched_at = NULL").await;
    assert_eq!(feeds::refresh(&t.s.state, None).await, 0);
    assert_eq!((t.upto().await, t.s.db.count("SELECT count(*) FROM feeds WHERE last_fetched_at IS NOT NULL").await), (before, 1));
    // An address that stops working shows an error, once.
    t.s.db.run("UPDATE feeds SET url = replace(url, '/rss', '/missing')").await;
    let before = t.upto().await;
    feeds::refresh(&t.s.state, None).await;
    assert_eq!(t.since(before).await, changes(&[], &[], &["feeds:f"]));
    let before = t.upto().await;
    feeds::refresh(&t.s.state, None).await;
    assert_eq!(t.since(before).await, changes(&[], &[], &[]));

    // The full article: asking is a change of the document, and only its arrival is new content.
    sqlx::query("UPDATE documents SET url = $1 WHERE id = $2")
        .bind(format!("{site}/item"))
        .bind(&item)
        .execute(&t.s.db.pool)
        .await
        .unwrap();
    t.after("POST", &format!("/api/documents/{item}/full-text"), json!(null), changes(&[&item], &[], &[])).await;
    let before = t.upto().await;
    t.work().await;
    assert_eq!(t.since(before).await, changes(&[&item], &[&item], &[]));
    let answer = t.call("POST", "/api/sync/content", json!({ "ids": [item] })).await;
    assert_eq!(answer["documents"][0]["full_text"], json!("done"));
}

/// What the server does by itself when it starts, or to its own columns.
#[tokio::test]
async fn upkeep_of_the_server_wakes_nobody() {
    let t = setup().await;
    documents(&t.s, "a", "d", 3, "inbox", None).await;
    // The first start gives the user the built-in views, which is a change.
    db::prepare(&t.s.db.pool).await.unwrap();
    let before = t.upto().await;
    db::prepare(&t.s.db.pool).await.unwrap();
    assert_eq!(address::fill_keys(&t.s.db.pool).await.unwrap(), 3);
    // An old PDF moves to the store.
    std::fs::write(t.s.state.data_dir.join("files/old.pdf"), b"%PDF old").unwrap();
    t.s.db.run("INSERT INTO documents (user_id, id, title, category, location, file_path, saved_at, updated_at) VALUES ('a', 'pdf', 'P', 'pdf', 'inbox', 'files/old.pdf', now(), now())").await;
    let after_insert = t.upto().await;
    assert!(after_insert > before);
    // The size of an old file is found once. A client that has the document without it has to hear of that.
    db::measure_files(&t.s.db.pool, &t.s.state.data_dir).await.unwrap();
    assert_eq!(t.since(after_insert).await, changes(&["pdf"], &["pdf"], &[]));
    let after_insert = t.upto().await;
    db::measure_files(&t.s.db.pool, &t.s.state.data_dir).await.unwrap();
    assert_eq!(blobs::move_old_files(&t.s.state).await.unwrap(), 1);
    t.s.db.run("UPDATE documents SET title = title, note = note, content_html = content_html, status = status").await;
    assert_eq!(t.upto().await, after_insert);
    let answer = t.call("POST", "/api/sync/content", json!({ "ids": ["pdf"] })).await;
    let hash: String = sqlx::query_scalar("SELECT file_hash FROM documents WHERE id = 'pdf'").fetch_one(&t.s.db.pool).await.unwrap();
    assert_eq!(answer["documents"][0]["file"], json!({ "size": 8, "hash": hash }));
    // A full article that was lost with its job is a change, because the reader shows that it waits.
    t.s.db.run("UPDATE documents SET full_text = 'pending' WHERE id = 'd1'").await;
    let before = t.upto().await;
    assert_eq!(full_text::settle_lost(&mut t.s.db.pool.acquire().await.unwrap()).await.unwrap(), 1);
    assert_eq!(t.since(before).await, changes(&["d1"], &[], &[]));
}

/// What counts as new content, column by column.
#[tokio::test]
async fn when_the_content_is_new() {
    let t = setup().await;
    documents(&t.s, "a", "d", 2, "inbox", None).await;
    let (only_rev, both) = (|| changes(&["d1"], &[], &[]), || changes(&["d1"], &["d1"], &[]));
    for (sql, expected) in [
        ("UPDATE documents SET content_html = '<p>new</p>' WHERE id = 'd1'", both()),
        ("UPDATE documents SET content_html = '<p>new</p>' WHERE id = 'd1'", changes(&[], &[], &[])),
        ("UPDATE documents SET status = 'failed' WHERE id = 'd1'", both()),
        ("UPDATE documents SET error = 'e' WHERE id = 'd1'", only_rev()),
        ("UPDATE documents SET category = 'pdf' WHERE id = 'd1'", both()),
        ("UPDATE documents SET full_text = 'pending' WHERE id = 'd1'", only_rev()),
        ("UPDATE documents SET full_text = 'done' WHERE id = 'd1'", both()),
        ("UPDATE documents SET full_text = 'failed' WHERE id = 'd1'", both()),
        ("UPDATE documents SET pdf_text = 'none' WHERE id = 'd1'", both()),
        ("UPDATE documents SET pdf_text = 'none' WHERE id = 'd1'", changes(&[], &[], &[])),
        ("UPDATE documents SET content_html = '<p>text</p>', pdf_text = 'done' WHERE id = 'd1'", both()),
        ("UPDATE documents SET word_count = 7, excerpt = 'x', updated_at = now() WHERE id = 'd1'", only_rev()),
        ("INSERT INTO blobs (hash, size, media_type, created_at) VALUES ('h', 1, 'application/pdf', now())", changes(&[], &[], &[])),
        ("UPDATE documents SET file_hash = 'h', file_size = 1 WHERE id = 'd1'", both()),
        ("INSERT INTO document_images (user_id, doc_id, url, hash) VALUES ('a', 'd1', 'https://x.example.com/1.png', 'h')", both()),
        ("INSERT INTO document_images (user_id, doc_id, url, hash) VALUES ('a', 'd1', 'https://x.example.com/1.png', 'h') ON CONFLICT DO NOTHING", changes(&[], &[], &[])),
        ("DELETE FROM document_images", both()),
    ] {
        t.after_sql(sql, expected).await;
    }
}

/// Each trigger alone. The routes also write `updated_at` of the document, and that would hide one that is missing.
#[tokio::test]
async fn rows_that_hang_on_a_document() {
    let t = setup().await;
    documents(&t.s, "a", "d", 3, "inbox", None).await;
    let (d1, both) = (|| changes(&["d1"], &[], &[]), || changes(&["d1", "d2"], &[], &[]));
    for (sql, expected) in [
        ("INSERT INTO doc_tags (doc_id, name) VALUES ('d1', 'x'), ('d2', 'x')", both()),
        ("INSERT INTO doc_tags (doc_id, name) VALUES ('d1', 'x') ON CONFLICT DO NOTHING", changes(&[], &[], &[])),
        ("UPDATE doc_tags SET name = 'y' WHERE doc_id = 'd1'", d1()),
        ("DELETE FROM doc_tags WHERE name = 'none'", changes(&[], &[], &[])),
        ("DELETE FROM doc_tags", both()),
        ("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) VALUES ('h', 'd1', 'x', 0, 1, now(), now())", changes(&["d1"], &[], &["highlights:h"])),
        ("UPDATE highlights SET color = 'blue'", changes(&[], &[], &["highlights:h"])),
        ("UPDATE highlights SET text_page = 3", changes(&[], &[], &["highlights:h"])),
        ("UPDATE highlights SET start_offset = 1, end_offset = 1, text_page = NULL", changes(&[], &[], &["highlights:h"])),
        ("UPDATE highlights SET image = 'https://a.test/i'", changes(&[], &[], &["highlights:h"])),
        ("UPDATE highlights SET image = 'https://a.test/i'", changes(&[], &[], &[])),
        ("UPDATE highlights SET review = 'often'", changes(&[], &[], &["highlights:h"])),
        ("UPDATE highlights SET review = 'often', reviewed_at = now()", changes(&[], &[], &[])),
        ("DELETE FROM highlights", changes(&["d1"], &[], &["-highlights:h"])),
        ("INSERT INTO shares (user_id, doc_id, token_hash, created_at) VALUES ('a', 'd1', '1', now()), ('a', 'd2', '2', now())", both()),
        ("UPDATE shares SET token_hash = '3' WHERE doc_id = 'd1'", d1()),
        ("DELETE FROM shares WHERE doc_id = 'none'", changes(&[], &[], &[])),
        ("DELETE FROM shares", both()),
    ] {
        t.after_sql(sql, expected).await;
    }
    // Two users in one statement: each gets a number, and each sees only their own.
    let b = t.s.session(&t.s.db.user("b").await).await;
    documents(&t.s, "b", "e", 1, "inbox", None).await;
    let of_b = call(&t.s, &b, "GET", "/api/sync", json!(null)).await["upto"].as_i64().unwrap();
    t.after_sql("INSERT INTO doc_tags (doc_id, name) SELECT id, 'z' FROM documents", changes(&["d1", "d2", "d3"], &[], &[])).await;
    let page = call(&t.s, &b, "GET", &format!("/api/sync?since={of_b}"), json!(null)).await;
    assert_eq!(
        (page["documents"].as_array().unwrap().len(), &page["documents"][0]["id"], &page["documents"][0]["tags"]),
        (1, &json!("e1"), &json!(["z"]))
    );
}

// ---------------------------------------------------------------- deletions

#[tokio::test]
async fn deleting_a_user_leaves_nothing() {
    let t = setup().await;
    t.s.db.run("UPDATE users SET role = 'admin' WHERE id = 'a'").await;
    let b = t.s.session(&t.s.db.user("b").await).await;
    for user in ["a", "b"] {
        feed(&t.s, user, &format!("{user}f"), "https://x.example.com/rss").await;
        documents(&t.s, user, &format!("{user}d"), 3, "inbox", None).await;
        documents(&t.s, user, &format!("{user}i"), 3, "feed", Some(&format!("{user}f"))).await;
    }
    call(&t.s, &b, "POST", "/api/documents/bd1/highlights", json!({ "text": "x", "start_offset": 0, "end_offset": 1 })).await;
    call(&t.s, &b, "PATCH", "/api/documents/bd1", json!({ "tags": ["x"] })).await;
    call(&t.s, &b, "POST", "/api/documents/bd1/share", json!(null)).await;
    call(&t.s, &b, "PUT", "/api/settings", json!({ "x": 1 })).await;
    call(&t.s, &b, "POST", "/api/topics", json!({ "name": "ai" })).await;
    call(&t.s, &b, "PUT", "/api/documents/bd1/organize", json!({ "topics": ["ai"] })).await;
    call(&t.s, &b, "POST", "/api/views", json!({ "name": "V", "query": "tag:x" })).await;
    call(&t.s, &b, "DELETE", "/api/documents/bd2?permanent=true", json!(null)).await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM sync_deleted WHERE user_id = 'b'").await, 1);
    t.after("DELETE", "/api/admin/users/b", json!(null), changes(&[], &[], &[])).await;
    for sql in [
        "SELECT count(*) FROM sync_state WHERE user_id = 'b'",
        "SELECT count(*) FROM sync_deleted",
        "SELECT count(*) FROM documents WHERE user_id = 'b'",
        "SELECT count(*) FROM shares WHERE user_id = 'b'",
        "SELECT count(*) FROM topics",
        "SELECT count(*) FROM doc_topics",
        "SELECT count(*) FROM organize_log",
    ] {
        assert_eq!(t.s.db.count(sql).await, 0, "{sql}");
    }
    // The cascade alone, without the statements of the server before it.
    let c = t.s.session(&t.s.db.user("c").await).await;
    documents(&t.s, "c", "cd", 3, "inbox", None).await;
    call(&t.s, &c, "POST", "/api/documents/cd1/highlights", json!({ "text": "x", "start_offset": 0, "end_offset": 1 })).await;
    call(&t.s, &c, "PATCH", "/api/documents/cd1", json!({ "tags": ["x"] })).await;
    call(&t.s, &c, "POST", "/api/documents/cd1/share", json!(null)).await;
    call(&t.s, &c, "POST", "/api/views", json!({ "name": "V", "query": "tag:x" })).await;
    t.after_sql("DELETE FROM documents WHERE user_id = 'c' AND id != 'cd1'", changes(&[], &[], &[])).await;
    let gone = sqlx::query("DELETE FROM users WHERE id = 'c'").execute(&t.s.db.pool).await;
    if let Err(e) = gone {
        // Documents do not go with their user: the server deletes them first.
        assert!(e.as_database_error().unwrap().is_foreign_key_violation(), "{e}");
        t.s.db.run("DELETE FROM documents WHERE user_id = 'c'").await;
        t.s.db.run("DELETE FROM users WHERE id = 'c'").await;
    }
    assert_eq!(
        t.s.db.count("SELECT count(*) FROM sync_state WHERE user_id = 'c'").await
            + t.s.db.count("SELECT count(*) FROM sync_deleted WHERE user_id = 'c'").await,
        0
    );
}

#[tokio::test]
async fn old_deletions_are_forgotten() {
    let t = setup().await;
    documents(&t.s, "a", "d", 5, "inbox", None).await;
    let start = t.upto().await;
    let mut revs = vec![];
    for id in ["d1", "d2", "d3"] {
        t.call("DELETE", &format!("/api/documents/{id}?permanent=true"), json!(null)).await;
        revs.push(t.upto().await);
    }
    assert_eq!(sync::prune(&t.s.state).await.unwrap(), 0);
    let first = t.call("GET", &format!("/api/sync?since={start}&limit=1"), json!(null)).await;
    assert_eq!(first["deleted"], json!({ "documents": ["d1"] }));
    t.s.db.run("UPDATE sync_deleted SET deleted_at = now() - interval '89 days' WHERE id = 'd3'").await;
    t.s.db.run("UPDATE sync_deleted SET deleted_at = now() - interval '91 days' WHERE id IN ('d1', 'd2')").await;
    assert_eq!(sync::prune(&t.s.state).await.unwrap(), 2);
    let reset = json!({ "reset": true });
    // Who has not seen the second deletion starts again, also in the middle of a sync.
    for path in [
        format!("/api/sync?since={start}"),
        format!("/api/sync?since={}", revs[0]),
        format!("/api/sync?next={}", first["next"].as_str().unwrap()),
    ] {
        assert_eq!(t.call("GET", &path, json!(null)).await, reset, "{path}");
    }
    assert_eq!(t.since(revs[1]).await, changes(&[], &[], &["-documents:d3"]));
    // The counter did not move, and a client that is up to date notices nothing.
    assert_eq!((t.upto().await, t.since(revs[2]).await), (revs[2], changes(&[], &[], &[])));
    let whole = t.call("GET", "/api/sync", json!(null)).await;
    assert_eq!((whole["documents"].as_array().unwrap().len(), &whole["deleted"]), (2, &json!({})));
}

/// Many deletions with one number, of two kinds, in pages.
#[tokio::test]
async fn pages_of_deletions() {
    let t = setup().await;
    documents(&t.s, "a", "d", 7, "inbox", None).await;
    documents(&t.s, "a", "D-", 7, "inbox", None).await;
    for i in 1..=7 {
        sqlx::query("INSERT INTO feeds (user_id, id, url, title, created_at) VALUES ('a', $1, $1, 'F', now())")
            .bind(format!("{}{i}", if i % 2 == 0 { "z" } else { "A:" }))
            .execute(&t.s.db.pool)
            .await
            .unwrap();
    }
    let start = t.upto().await;
    let mut tx = db::change(&t.s.state, &"a".into()).await.unwrap();
    for sql in ["DELETE FROM feeds", "DELETE FROM documents"] {
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    assert_eq!(t.s.db.count("SELECT count(DISTINCT rev) FROM sync_deleted").await, 1);
    for limit in [1, 2, 3, 5, 20, 21] {
        let (mut seen, mut path, mut pages) = (vec![], format!("/api/sync?since={start}&limit={limit}"), 0);
        loop {
            let page = t.call("GET", &path, json!(null)).await;
            for (kind, ids) in page["deleted"].as_object().unwrap() {
                seen.extend(ids.as_array().unwrap().iter().map(|id| format!("{kind}:{}", id.as_str().unwrap())));
            }
            pages += 1;
            let Some(next) = page["next"].as_str() else { break };
            path = format!("/api/sync?limit={limit}&next={next}");
        }
        assert_eq!((seen.len(), seen.iter().collect::<BTreeSet<_>>().len(), pages), (21, 21, 21usize.div_ceil(limit)), "{limit}");
    }
}

/// A restored backup gives out numbers again that clients have seen.
#[tokio::test]
async fn a_copy_of_the_database_starts_clients_again() {
    let t = setup().await;
    documents(&t.s, "a", "d", 2, "inbox", None).await;
    let notice = || async { sync::notice_a_copy(&t.s.db.pool).await.unwrap() };
    let seen = t.upto().await;
    // The first start only takes a note, and the next ones find it.
    notice().await;
    notice().await;
    assert_eq!(t.upto().await, seen);
    assert_eq!(t.since(seen).await, changes(&[], &[], &[]));
    t.s.db.run("UPDATE settings SET value = '\"another database\"' WHERE key = 'sync_database'").await;
    notice().await;
    assert_eq!(t.call("GET", &format!("/api/sync?since={seen}"), json!(null)).await, json!({ "reset": true }));
    let now = t.upto().await;
    assert!(now > seen);
    notice().await;
    assert_eq!(t.upto().await, now);
    // A number that was never given out.
    assert_eq!(t.call("GET", &format!("/api/sync?since={}", now + 1), json!(null)).await, json!({ "reset": true }));
    // The command for a database that was put back in its own place.
    assert_eq!(sync::restart_cli(&t.s.db.pool).await.unwrap(), "Every device gets its library again at its next sync (2 users).");
    assert_eq!(t.call("GET", &format!("/api/sync?since={now}"), json!(null)).await, json!({ "reset": true }));
    let now = t.upto().await;
    // The numbers are exact in JavaScript for a long time.
    assert!(now < 1 << 42);
}

// ---------------------------------------------------------------- pages

#[tokio::test]
async fn pages_while_things_change() {
    let t = setup().await;
    documents(&t.s, "a", "d", 50, "inbox", None).await;
    documents(&t.s, "a", "e", 30, "later", None).await;
    for i in 1..=20 {
        t.call("POST", &format!("/api/documents/d{i}/highlights"), json!({ "text": "x", "start_offset": 0, "end_offset": i })).await;
    }
    let mut client = Client::default();
    let mut seen: Vec<String> = vec![];
    let mut page = t.call("GET", "/api/sync?limit=9", json!(null)).await;
    let upto = page["upto"].clone();
    let mut n = 0;
    loop {
        assert_eq!(page["upto"], upto);
        let rows = ["documents", "highlights", "feeds", "views"].iter().map(|k| page[k].as_array().unwrap().len()).sum::<usize>();
        assert!(rows <= 9);
        seen.extend(
            ["documents", "highlights"].iter().flat_map(|k| page[k].as_array().unwrap()).map(|d| d["id"].as_str().unwrap().to_string()),
        );
        client.apply(&page);
        n += 1;
        // Behind and before the place of the client.
        t.call("PATCH", &format!("/api/documents/d{n}"), json!({ "note": format!("page {n}") })).await;
        t.call("PATCH", &format!("/api/documents/e{}", 31 - n), json!({ "tags": ["late"] })).await;
        t.call("DELETE", &format!("/api/documents/d{}?permanent=true", 50 - n), json!(null)).await;
        t.call(
            "POST",
            "/api/documents/bulk",
            json!({ "select": { "ids": ["d15", "d25", "e5"] }, "action": { "move": if n % 2 == 0 { "inbox" } else { "archive" } } }),
        )
        .await;
        let Some(next) = page["next"].as_str() else { break };
        page = t.call("GET", &format!("/api/sync?limit=9&next={next}"), json!(null)).await;
    }
    assert!(n > 5, "{n}");
    // Nothing came twice.
    assert_eq!(seen.iter().collect::<BTreeSet<_>>().len(), seen.len());
    client.since = upto.as_i64();
    client.sync(&t.s, &t.token, 1000).await;
    client.is_like_the_lists(&t.s, &t.token).await;
}

#[tokio::test]
async fn parameters_that_are_not_right() {
    let t = setup().await;
    documents(&t.s, "a", "d", 3, "inbox", None).await;
    for path in [
        "/api/sync?next=x",
        "/api/sync?next=",
        "/api/sync?next=1.2.9.0.",
        "/api/sync?next=..0.0.a",
        "/api/sync?since=x",
        "/api/sync?limit=x",
    ] {
        assert_eq!(t.s.json(Some(&t.token), "GET", path, json!(null)).await.0, 400, "{path}");
    }
    let one = t.call("GET", "/api/sync?limit=0", json!(null)).await;
    assert_eq!(one["documents"].as_array().unwrap().len(), 1);
    assert_eq!(t.call("GET", "/api/sync?limit=99999", json!(null)).await["next"], json!(null));
    // A user with nothing at all.
    let c = t.s.session(&t.s.db.user("c").await).await;
    for path in ["/api/sync", "/api/sync?since=0"] {
        let page = call(&t.s, &c, "GET", path, json!(null)).await;
        assert_eq!((&page["upto"], &page["reset"], &page["next"]), (&json!(0), &json!(false), &json!(null)));
    }
}

// ---------------------------------------------------------------- content

#[tokio::test]
async fn the_content_of_many_documents() {
    let t = setup().await;
    documents(&t.s, "a", "d", 4, "inbox", None).await;
    t.s.db.user("b").await;
    documents(&t.s, "b", "x", 1, "inbox", None).await;
    let ask = |ids: Value| t.call("POST", "/api/sync/content", json!({ "ids": ids }));
    let ids = |v: &Value| v["documents"].as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    // The order of the request. The document of someone else is like one that does not exist, and twice is once.
    let answer = ask(json!(["d3", "x1", "nothing", "d1", "d1", "a\u{0}"])).await;
    assert_eq!((ids(&answer), &answer["rest"]), (vec!["d3".to_string(), "d1".into()], &json!([])));
    let open = t.call("GET", "/api/documents/d3", json!(null)).await;
    for key in ["content_html", "content_rev", "images", "full_text", "pdf_text"] {
        assert_eq!(answer["documents"][0].get(key), open.get(key), "{key}");
    }
    assert_eq!(answer["documents"][0]["file"], json!(null));
    assert_eq!(ask(json!([])).await, json!({ "documents": [], "rest": [] }));

    // Two fit in one answer (3 + 1 MB), and a large one comes alone.
    t.s.db.run("UPDATE documents SET content_html = repeat('x', CASE id WHEN 'd1' THEN 3 WHEN 'd2' THEN 9 ELSE 1 END * 1048576) WHERE user_id = 'a'").await;
    let answer = ask(json!(["d1", "d3", "d2", "d4"])).await;
    assert_eq!((ids(&answer), &answer["rest"]), (vec!["d1".to_string(), "d3".into()], &json!(["d2", "d4"])));
    let answer = ask(answer["rest"].clone()).await;
    assert_eq!((ids(&answer), &answer["rest"]), (vec!["d2".to_string()], &json!(["d4"])));

    let many: Vec<String> = (0..101).map(|i| i.to_string()).collect();
    assert_eq!(t.s.json(Some(&t.token), "POST", "/api/sync/content", json!({ "ids": many })).await.0, 400);
}

/// What a client needs to plan which files it keeps, without a request for each document.
#[tokio::test]
async fn the_files_of_many_documents() {
    let t = setup().await;
    documents(&t.s, "a", "d", 2, "inbox", None).await;
    t.s.db.user("b").await;
    documents(&t.s, "b", "x", 1, "inbox", None).await;
    let small = blobs::put(&t.s.state, b"small".to_vec(), "image/png").await.unwrap();
    let large = blobs::put(&t.s.state, b"a larger one".to_vec(), "image/png").await.unwrap();
    let pdf = blobs::put(&t.s.state, b"%PDF 1".to_vec(), blobs::PDF).await.unwrap();
    for (doc, user, url, hash) in [
        ("d1", "a", "https://i.example.com/1", &small),
        ("d1", "a", "https://i.example.com/2", &large),
        ("x1", "b", "https://i.example.com/3", &large),
    ] {
        sqlx::query("INSERT INTO document_images (doc_id, user_id, url, hash) VALUES ($1, $2, $3, $4)")
            .bind(doc)
            .bind(user)
            .bind(url)
            .bind(hash)
            .execute(&t.s.db.pool)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE documents SET category = 'pdf', file_hash = $1, file_size = 6 WHERE id IN ('d2', 'x1')")
        .bind(&pdf)
        .execute(&t.s.db.pool)
        .await
        .unwrap();

    let answer = t.call("POST", "/api/sync/content", json!({ "ids": ["d1", "d2", "x1"] })).await;
    let images = json!([{ "url": "https://i.example.com/1", "hash": small, "size": 5 }, { "url": "https://i.example.com/2", "hash": large, "size": 12 }]);
    assert_eq!(answer["documents"].as_array().unwrap().len(), 2);
    assert_eq!((&answer["documents"][0]["images"], &answer["documents"][0]["file"]), (&images, &json!(null)));
    assert_eq!((&answer["documents"][1]["images"], &answer["documents"][1]["file"]), (&json!([]), &json!({ "size": 6, "hash": pdf })));
    assert_eq!(t.call("GET", "/api/documents/d1", json!(null)).await["images"], images);

    // The hash opens nothing: neither where the document has no such file, nor in the document of somebody else.
    let t = &t;
    let status = |path: String| async move { t.s.send(Some(&t.token), "GET", &path, crate::testdb::Send::Nothing).await.0 };
    assert_eq!(status(format!("/api/documents/d1/images/{small}")).await, 200);
    assert_eq!(status("/api/documents/d2/file".into()).await, 200);
    for path in [
        format!("/api/documents/d1/images/{pdf}"),
        format!("/api/documents/d2/images/{small}"),
        format!("/api/documents/x1/images/{large}"),
        "/api/documents/x1/file".into(),
        "/api/documents/d1/file".into(),
    ] {
        assert_eq!(status(path.clone()).await, 404, "{path}");
    }

    // A copy of an image that goes is new content.
    let before = t.upto().await;
    t.s.db.run("DELETE FROM document_images WHERE doc_id = 'd1' AND url LIKE '%1'").await;
    assert_eq!(t.since(before).await, changes(&["d1"], &["d1"], &[]));
}

// ---------------------------------------------------------------- a client

/// The local copy of a client, made only from the answers of a sync.
#[derive(Default)]
struct Client {
    since: Option<i64>,
    documents: BTreeMap<String, Value>,
    highlights: BTreeMap<String, Value>,
    feeds: BTreeMap<String, Value>,
    views: BTreeMap<String, Value>,
    settings: Value,
    /// The content of each document, with its `content_rev`.
    content: BTreeMap<String, Value>,
}

/// Fails with the fields that are different, and not with two whole libraries.
fn same_rows(what: &str, client: &BTreeMap<String, Value>, server: &BTreeMap<String, Value>) {
    let ids: BTreeSet<&String> = client.keys().chain(server.keys()).collect();
    let mut different = vec![];
    for id in ids {
        match (client.get(id), server.get(id)) {
            (Some(c), Some(s)) if c == s => {}
            (Some(c), Some(s)) => {
                let fields: BTreeSet<&String> = [c, s].iter().flat_map(|r| r.as_object().unwrap().keys()).collect();
                different.extend(
                    fields
                        .into_iter()
                        .filter(|f| c[*f] != s[*f])
                        .map(|f| format!("{id}.{f}: the client has {}, the server {}", c[f], s[f])),
                );
            }
            (Some(_), None) => different.push(format!("{id}: only the client has it")),
            _ => different.push(format!("{id}: only the server has it")),
        }
    }
    assert!(different.is_empty(), "the {what} are not the same:\n{}", different.join("\n"));
}

impl Client {
    fn apply(&mut self, page: &Value) {
        let deleted = |kind: &str| {
            page["deleted"][kind]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        for id in deleted("documents") {
            self.documents.remove(&id);
            self.content.remove(&id);
            self.highlights.retain(|_, h| h["doc_id"] != json!(id));
        }
        for (kind, map) in [("highlights", &mut self.highlights), ("feeds", &mut self.feeds), ("views", &mut self.views)] {
            for id in deleted(kind) {
                map.remove(&id);
            }
        }
        for (kind, map) in [
            ("documents", &mut self.documents),
            ("highlights", &mut self.highlights),
            ("feeds", &mut self.feeds),
            ("views", &mut self.views),
        ] {
            for row in page[kind].as_array().unwrap() {
                map.insert(row["id"].as_str().unwrap().into(), row.clone());
            }
        }
        if !page["settings"].is_null() {
            self.settings = page["settings"].clone();
        }
    }

    async fn sync(&mut self, s: &TestServer, token: &str, limit: usize) {
        let mut path = match self.since {
            Some(n) => format!("/api/sync?limit={limit}&since={n}"),
            None => format!("/api/sync?limit={limit}"),
        };
        loop {
            let page = call(s, token, "GET", &path, json!(null)).await;
            assert_eq!(page["reset"], json!(false));
            self.apply(&page);
            match page["next"].as_str() {
                Some(next) => path = format!("/api/sync?limit={limit}&next={next}"),
                None => {
                    self.since = page["upto"].as_i64();
                    return;
                }
            }
        }
    }

    /// Gets the content of the documents whose copy is old.
    async fn fill(&mut self, s: &TestServer, token: &str) {
        loop {
            let old = |(id, d): &(&String, &Value)| self.content.get(*id).is_none_or(|c| c["content_rev"] != d["content_rev"]);
            let ids: Vec<&String> = self.documents.iter().filter(old).map(|(id, _)| id).take(100).collect();
            if ids.is_empty() {
                return;
            }
            let answer = call(s, token, "POST", "/api/sync/content", json!({ "ids": ids })).await;
            let got = answer["documents"].as_array().unwrap();
            for doc in got {
                self.content.insert(doc["id"].as_str().unwrap().into(), doc.clone());
            }
            // Something else changed since the last sync. The next one says what.
            if got.iter().all(|c| self.documents[c["id"].as_str().unwrap()]["content_rev"] != c["content_rev"]) {
                return;
            }
        }
    }

    /// Compares the copy with what the server says without a sync.
    async fn is_like_the_lists(&mut self, s: &TestServer, token: &str) {
        let mut documents = BTreeMap::new();
        for location in ["inbox", "later", "shortlist", "archive", "feed", "trash"] {
            let list = call(s, token, "GET", &format!("/api/documents?location={location}&limit=1000"), json!(null)).await;
            documents.extend(list.as_array().unwrap().iter().map(|d| (d["id"].as_str().unwrap().to_string(), d.clone())));
        }
        same_rows("documents", &self.documents, &documents);
        let mut highlights = BTreeMap::new();
        for id in documents.keys() {
            let list = call(s, token, "GET", &format!("/api/documents/{id}/highlights"), json!(null)).await;
            highlights.extend(list.as_array().unwrap().iter().map(|h| (h["id"].as_str().unwrap().to_string(), h.clone())));
        }
        same_rows("highlights", &self.highlights, &highlights);
        // In the order of the lists, and without the numbers that a client counts itself. The time of the last fetch can be
        // old, see the trigger.
        let list = |v: Value, without: &[&str]| -> Vec<Value> {
            let mut rows = v.as_array().unwrap().clone();
            rows.iter_mut().for_each(|r| without.iter().for_each(|k| drop(r.as_object_mut().unwrap().remove(*k))));
            rows
        };
        let order = |map: &BTreeMap<String, Value>, key: fn(&Value) -> Value| {
            let mut rows: Vec<Value> = map.values().cloned().collect();
            rows.sort_by_key(|r| {
                (
                    key(r).as_i64(),
                    key(r).as_str().map(str::to_lowercase),
                    r["created_at"].as_str().map(String::from),
                    r["id"].as_str().map(String::from),
                )
            });
            json!(rows)
        };
        let views = list(order(&self.views, |v| v["position"].clone()), &["position", "created_at"]);
        assert_eq!(views, list(call(s, token, "GET", "/api/views", json!(null)).await, &["count"]));
        let feeds = list(order(&self.feeds, |f| f["title"].clone()), &["last_fetched_at", "created_at"]);
        assert_eq!(feeds, list(call(s, token, "GET", "/api/feeds", json!(null)).await, &["last_fetched_at", "unseen"]));
        let settings = call(s, token, "GET", "/api/settings", json!(null)).await;
        assert_eq!(if self.settings.is_null() { json!({}) } else { self.settings.clone() }, settings);
        // With the content, everything is there.
        self.fill(s, token).await;
        let rows: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT d.id, d.content_html, d.content_rev FROM documents d JOIN sessions s ON s.user_id = d.user_id WHERE s.token_hash = $1",
        )
        .bind(auth::hash_token(token))
        .fetch_all(&s.db.pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), self.documents.len());
        for (id, html, rev) in rows {
            assert_eq!((&self.content[&id]["content_html"], &self.content[&id]["content_rev"]), (&json!(html), &json!(rev)), "{id}");
        }
    }
}

/// Numbers that look random and are the same in each run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn pick(&mut self, from: &[String]) -> String {
        if from.is_empty() {
            "nothing".into()
        } else {
            from[self.roll(from.len())].clone()
        }
    }
}

async fn random_step(s: &TestServer, user: &str, token: &str, dice: &mut Dice, step: usize) {
    let ids = |sql: &'static str| async move { sqlx::query_scalar::<_, String>(sql).bind(user).fetch_all(&s.db.pool).await.unwrap() };
    let docs = ids("SELECT id FROM documents WHERE user_id = $1 ORDER BY id").await;
    let doc = dice.pick(&docs);
    let some: Vec<String> = (0..dice.roll(12)).map(|_| dice.pick(&docs)).collect();
    let place = ["inbox", "later", "shortlist", "archive"][dice.roll(4)];
    let tag = format!("t{}", dice.roll(4));
    let bulk = |dice: &mut Dice, action: Value| {
        let select = if dice.roll(2) == 0 { json!({ "ids": some }) } else { json!({ "list": { "location": place } }) };
        ("POST", "/api/documents/bulk".to_string(), json!({ "select": select, "action": action }))
    };
    let path = format!("/api/documents/{doc}");
    let (method, path, body) = match dice.roll(33) {
        0 | 1 => ("PATCH", path, json!({ "location": place })),
        2 => ("PATCH", path, json!({ "tags": [tag, "x"] })),
        3 => ("PATCH", path, json!({ "tags": [] })),
        4 => ("PATCH", path, json!({ "reading_progress": dice.roll(100) as f64 / 100.0 })),
        5 => ("PATCH", path, json!({ "title": format!("T{step}"), "note": tag })),
        6 => ("GET", path, json!(null)),
        7 | 8 => {
            ("POST", format!("{path}/highlights"), json!({ "text": format!("h{step}"), "start_offset": 0, "end_offset": 4, "tags": [tag] }))
        }
        9 => {
            let h = dice.pick(&ids("SELECT id FROM highlights WHERE user_id = $1 ORDER BY id").await);
            ("PATCH", format!("/api/highlights/{h}"), json!({ "note": format!("n{step}") }))
        }
        10 => {
            let h = dice.pick(&ids("SELECT id FROM highlights WHERE user_id = $1 ORDER BY id").await);
            ("DELETE", format!("/api/highlights/{h}"), json!(null))
        }
        11 => bulk(dice, json!({ "add_tag": tag })),
        12 => bulk(dice, json!({ "remove_tag": tag })),
        13 => bulk(dice, json!({ "move": place })),
        14 => bulk(dice, json!({ "seen": step.is_multiple_of(2) })),
        15 => ("POST", "/api/documents/bulk".into(), json!({ "select": { "ids": some }, "action": { "delete": true } })),
        16 => {
            ("POST", "/api/documents/bulk".into(), json!({ "select": { "list": { "location": "trash" } }, "action": { "restore": true } }))
        }
        17 => ("DELETE", path, json!(null)),
        18 => ("POST", format!("{path}/restore"), json!(null)),
        19 => ("DELETE", format!("{path}?permanent=true"), json!(null)),
        20 if step.is_multiple_of(3) => ("POST", "/api/trash/empty".into(), json!(null)),
        20 | 21 => {
            let id = format!("{user}-{step}-");
            documents(s, user, &id, 5, place, None).await;
            return;
        }
        22 => {
            let id = format!("{user}-f{step}");
            feed(s, user, &id, &format!("https://x.example.com/{step}")).await;
            documents(s, user, &format!("{user}-{step}i"), 4, "feed", Some(&id)).await;
            return;
        }
        23 => {
            let f = dice.pick(&ids("SELECT id FROM feeds WHERE user_id = $1 ORDER BY id").await);
            match dice.roll(4) {
                0 => ("DELETE", format!("/api/feeds/{f}"), json!(null)),
                1 => ("POST", "/api/feed/mark-seen".into(), json!({ "feed_id": f })),
                2 => ("POST", "/api/feeds/rename-folder".into(), json!({ "from": "t1", "to": tag })),
                _ => ("PATCH", format!("/api/feeds/{f}"), json!({ "title": format!("Feed {step}"), "folder": tag })),
            }
        }
        24 => ("POST", "/api/views".into(), json!({ "name": format!("V{step}"), "query": format!("tag:{tag}") })),
        25 | 26 => {
            let views = ids("SELECT id FROM views WHERE user_id = $1 ORDER BY id").await;
            let v = dice.pick(&views);
            match dice.roll(3) {
                0 => ("DELETE", format!("/api/views/{v}"), json!(null)),
                1 => ("POST", "/api/views/order".into(), json!({ "ids": [v] })),
                _ => ("PATCH", format!("/api/views/{v}"), json!({ "pinned": step.is_multiple_of(2), "sort": "saved" })),
            }
        }
        27 => ("POST", format!("{path}/share"), json!(null)),
        28 => ("DELETE", format!("{path}/share"), json!(null)),
        29 | 30 => {
            for name in ["a", "a/b", "c"] {
                s.json(Some(token), "POST", "/api/topics", json!({ "name": name })).await;
            }
            let topics = [json!([]), json!(["a"]), json!(["a/b", "c"])][dice.roll(3)].clone();
            let kind = ["news", "essay"][dice.roll(2)];
            ("PUT", format!("{path}/organize"), json!({ "summary": format!("S{step}"), "kind": kind, "topics": topics }))
        }
        31 => [
            ("DELETE", "/api/topics/a/b".into(), json!(null)),
            ("PATCH", "/api/topics/c".into(), json!({ "name": format!("c{step}") })),
            ("DELETE", "/api/organize".into(), json!(null)),
        ][dice.roll(3)]
        .clone(),
        _ => ("PUT", "/api/settings".into(), json!({ "step": step })),
    };
    let (status, v) = s.json(Some(token), method, &path, body).await;
    // The dice also choose things that are not there, or that the server refuses.
    assert!(matches!(status, 200 | 400 | 404 | 409), "{method} {path}: {status} {v}");
}

/// Two people change everything in any order, and their clients sync now and then. In the end each client has exactly what
/// the lists of its user say.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_has_what_the_lists_say() {
    let t = setup().await;
    let b = t.s.session(&t.s.db.user("b").await).await;
    let person = |user: &'static str, token: String, seed: u64| {
        let s = &t.s;
        async move {
            let (mut client, mut dice) = (Client::default(), Dice(seed));
            documents(s, user, &format!("{user}-0-"), 20, "inbox", None).await;
            for step in 1..=600 {
                random_step(s, user, &token, &mut dice, step).await;
                if dice.roll(6) == 0 {
                    let limit = [1, 3, 10, 1000][dice.roll(4)];
                    client.sync(s, &token, limit).await;
                }
                if dice.roll(25) == 0 {
                    client.fill(s, &token).await;
                }
                if step % 200 == 0 {
                    client.sync(s, &token, 50).await;
                    client.is_like_the_lists(s, &token).await;
                }
            }
            // A client that starts now has the same.
            let mut fresh = Client::default();
            fresh.sync(s, &token, 17).await;
            fresh.is_like_the_lists(s, &token).await;
            assert!(
                client.documents.len() > 20 && !client.highlights.is_empty() && !client.views.is_empty(),
                "the dice left nothing to compare"
            );
            client.documents.into_keys().collect::<BTreeSet<_>>()
        }
    };
    let (one, two) = tokio::join!(person("a", t.token.clone(), 0x9E3779B97F4A7C15), person("b", b.clone(), 0xD1B54A32D192ED03));
    assert!(one.is_disjoint(&two));
    // Both used every kind of deletion.
    assert_eq!(t.s.db.count("SELECT count(DISTINCT (user_id, kind)) FROM sync_deleted").await, 8);
}
