//! Metadata that the user edits: the rules of the request, and that no later write of the server replaces it.

use crate::testdb::{TestDb, TestServer};
use crate::{db, feeds, jobs, net};
use serde_json::{json, Value};
use std::time::Duration;

const FIELDS: [&str; 6] = ["title", "author", "site_name", "excerpt", "image_url", "published_at"];

struct Setup {
    s: TestServer,
    token: String,
    site: String,
}

/// A page with a value for each field, and a feed with one item.
async fn setup() -> Setup {
    let port = net::tests::site(|path| {
        if path.contains("feed") {
            let item = "<item><title>Feed title</title><link>http://127.0.0.1:1/item</link><description>Feed text</description><author>a@example.com (Feed Author)</author></item>";
            return net::tests::page("application/rss+xml", &format!("<rss version=\"2.0\"><channel><title>The feed</title><link>http://127.0.0.1:1/</link>{item}</channel></rss>"));
        }
        net::tests::page(
            "text/html",
            &format!(
                "<html><head><title>Page title</title><meta name=\"author\" content=\"Page Author\"><meta property=\"og:site_name\" content=\"Page Site\">
                 <meta property=\"og:description\" content=\"Page summary\"><meta property=\"og:image\" content=\"http://127.0.0.1:1/page.png\">
                 <meta property=\"article:published_time\" content=\"2020-02-02T00:00:00Z\"></head><body><article><p>{}</p></article></body></html>",
                "Pelicans read slowly. ".repeat(100)
            ),
        )
    })
    .await;
    let s = TestServer::new(TestDb::new().await);
    let token = s.session(&s.db.user("a").await).await;
    Setup { s, token, site: format!("http://127.0.0.1:{port}") }
}

/// What the user writes in each field.
fn mine() -> Value {
    json!({
        "title": "My title", "author": "My Author", "site_name": "My Site", "excerpt": "My summary",
        "image_url": "https://x.example.com/mine.png", "published_at": "2026-01-05",
    })
}

impl Setup {
    async fn patch(&self, id: &str, body: Value) -> (u16, Value) {
        self.s.json(Some(&self.token), "PATCH", &format!("/api/documents/{id}"), body).await
    }

    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, v) = self.s.json(Some(&self.token), method, path, body).await;
        assert_eq!(status, 200, "{method} {path}: {v}");
        v
    }

    async fn doc(&self, id: &str) -> Value {
        self.ok("GET", &format!("/api/documents/{id}"), json!(null)).await
    }

    async fn save(&self, path: &str) -> String {
        self.ok("POST", "/api/documents", json!({ "url": format!("{}{path}", self.site) })).await["id"].as_str().unwrap().to_string()
    }

    async fn found(&self, q: &str) -> usize {
        self.ok("GET", &format!("/api/documents?q={q}"), json!(null)).await.as_array().unwrap().len()
    }

    /// Runs the worker until no job is left.
    async fn work(&self) {
        const WAITING: &str = "SELECT count(*) FROM jobs WHERE status IN ('queued', 'running')";
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let worker = tokio::spawn(jobs::run_worker(self.s.state.clone(), jobs::Config::from_env(), stopped));
        for _ in 0..400 {
            if self.s.db.count(WAITING).await == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        stop.send(true).unwrap();
        worker.await.unwrap();
        assert_eq!(self.s.db.count(WAITING).await, 0);
    }

    /// The document is ready, with the values of `expected`.
    async fn has(&self, id: &str, expected: &Value) {
        let doc = self.doc(id).await;
        assert_eq!(doc["status"], "ready");
        for f in FIELDS {
            assert_eq!(doc[f], expected[f], "{f}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_field_is_saved_and_cleared() {
    let t = setup().await;
    let id = t.save("/a").await;
    t.work().await;
    let first = t.doc(&id).await;
    assert_eq!((&first["title"], &first["author"], &first["edited_fields"]), (&json!("Page title"), &json!("Page Author"), &json!([])));
    assert_eq!((t.found("page+title").await, t.found("page+author").await), (1, 1));

    for (n, f) in FIELDS.into_iter().enumerate() {
        let before = t.doc(&id).await;
        let value = mine()[f].as_str().unwrap().to_string();
        let (status, doc) = t.patch(&id, json!({ f: format!("  {value}\0 ") })).await;
        assert_eq!((status, &doc[f]), (200, &json!(value)), "{doc}");
        assert_eq!(doc["edited_fields"], json!(FIELDS[..=n]));
        // The others stay as they are.
        for other in FIELDS.into_iter().filter(|o| *o != f) {
            assert_eq!(doc[other], before[other]);
        }
    }
    // The search has the new title and author, not the old ones, and still the text.
    assert_eq!((t.found("my+title").await, t.found("my+author").await, t.found("pelicans").await), (1, 1, 1));
    assert_eq!((t.found("title+page+author").await, t.found("page+title").await), (0, 0));
    const DATE: &str = "SELECT count(*) FROM documents WHERE published_time = '2026-01-05T00:00:00Z'";
    assert_eq!(t.s.db.count(DATE).await, 1);

    for f in &FIELDS[1..] {
        let (status, doc) = t.patch(&id, json!({ *f: " " })).await;
        assert_eq!((status, &doc[f]), (200, &json!(null)));
    }
    assert_eq!(
        t.s.db
            .count("SELECT count(*) FROM documents WHERE published_time IS NULL AND author IS NULL AND cardinality(edited_fields) = 6")
            .await,
        1
    );
    assert_eq!((t.found("my+author").await, t.found("my+title").await), (0, 1));
    // A time is good too, and other changes do not mark anything.
    assert_eq!(t.patch(&id, json!({ "published_at": "2026-01-05T10:00:00+02:00" })).await.0, 200);
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE published_time = '2026-01-05T08:00:00Z'").await, 1);
    let other = t.save("/b").await;
    assert_eq!(t.patch(&other, json!({ "note": "n", "tags": ["x"], "location": "later" })).await.1["edited_fields"], json!([]));
}

#[tokio::test]
async fn values_that_are_not_good() {
    let t = setup().await;
    let id = t.save("/a").await;
    let before = t.doc(&id).await;
    let address = "The address of the cover image must start with http:// or https://.";
    let date = "This is not a date. Write it as 2026-01-31.";
    for (field, value, error) in [
        ("title", "".to_string(), "The title cannot be empty."),
        ("title", " \0 ".into(), "The title cannot be empty."),
        ("title", "x".repeat(501), "The title is too long. It can have 500 characters."),
        ("author", "x".repeat(201), "The author is too long. It can have 200 characters."),
        ("site_name", "x".repeat(201), "The source is too long. It can have 200 characters."),
        ("excerpt", "x".repeat(2001), "The summary from the page is too long. It can have 2,000 characters."),
        (
            "image_url",
            format!("https://x.example.com/{}", "x".repeat(2000)),
            "The address of the cover image is too long. It can have 2,000 characters.",
        ),
        ("image_url", "javascript:alert(1)".into(), address),
        ("image_url", "data:image/png;base64,AA".into(), address),
        ("image_url", "/a.png".into(), address),
        ("image_url", "https://".into(), address),
        ("published_at", "yesterday".into(), date),
        ("published_at", "2026-02-30".into(), date),
        ("published_at", "2026-1-5".into(), date),
        ("published_at", "1767571200".into(), date),
    ] {
        // The good change in the same request is not stored either.
        let (status, v) = t.patch(&id, json!({ field: value, "note": "n" })).await;
        assert_eq!((status, &v), (400, &json!({ "error": error })), "{field}");
    }
    let after = t.doc(&id).await;
    for f in FIELDS.into_iter().chain(["note", "edited_fields", "updated_at"]) {
        assert_eq!(after[f], before[f]);
    }
    // The limits count characters, not bytes.
    for (field, value) in [
        ("title", "é".repeat(500)),
        ("author", "é".repeat(200)),
        ("excerpt", "é".repeat(2000)),
        ("image_url", "HTTPS://x.example.com/a.png".into()),
    ] {
        assert_eq!(t.patch(&id, json!({ field: value })).await.0, 200, "{field}");
    }

    let b = t.s.session(&t.s.db.user("b").await).await;
    let before = t.doc(&id).await;
    assert_eq!(t.s.json(Some(&b), "PATCH", &format!("/api/documents/{id}"), mine()).await, (404, json!({ "error": "not found" })));
    assert_eq!(t.doc(&id).await["title"], before["title"]);
}

/// The dialog does not open for a document in the Trash, but the server has no rule for it: it was like this before.
#[tokio::test]
async fn a_document_in_the_trash_can_still_be_changed() {
    let t = setup().await;
    let id = t.save("/a").await;
    t.ok("DELETE", &format!("/api/documents/{id}"), json!(null)).await;
    let (status, doc) = t.patch(&id, json!({ "title": "New", "author": "Someone" })).await;
    assert_eq!((status, &doc["title"], &doc["author"]), (200, &json!("New"), &json!("Someone")));
    assert!(doc["deleted_at"].is_string());
    assert_eq!(t.found("someone").await, 0);
}

/// The undo of an edit puts back what the page gave, also what the user could not write.
#[tokio::test(flavor = "multi_thread")]
async fn a_value_as_it_was_found_does_not_count_as_edited() {
    let t = setup().await;
    let id = t.save("/a").await;
    let long = "x".repeat(600);
    t.patch(&id, json!({ "title": "Mine", "author": "Mine", "published_at": "2026-01-05" })).await;
    let undo = json!({ "title": long, "published_at": "last spring", "as_found": ["title", "published_at", "author", "user_id"] });
    let (status, doc) = t.patch(&id, undo).await;
    assert_eq!((status, &doc["title"], &doc["published_at"]), (200, &json!(long), &json!("last spring")));
    // Only the fields that the request has.
    assert_eq!((&doc["author"], &doc["edited_fields"]), (&json!("Mine"), &json!(["author"])));
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE published_time IS NULL").await, 1);

    // The rules that always hold.
    let address = |path: &str| format!("https://x.example.com/{path}");
    for (field, value, error) in [
        ("title", " \0 ".to_string(), "The title cannot be empty."),
        ("title", "x".repeat(20_001), "The title is too long. It can have 20,000 characters."),
        ("author", "x".repeat(20_001), "The author is too long. It can have 20,000 characters."),
        ("site_name", "x".repeat(20_001), "The source is too long. It can have 20,000 characters."),
        ("excerpt", "x".repeat(20_001), "The summary from the page is too long. It can have 20,000 characters."),
        ("published_at", "x".repeat(20_001), "The date is too long. It can have 20,000 characters."),
        ("image_url", address(&"x".repeat(2000)), "The address of the cover image is too long. It can have 2,000 characters."),
        ("image_url", "javascript:alert(1)".into(), "The address of the cover image must start with http:// or https://."),
        ("image_url", "/a.png".into(), "The address of the cover image must start with http:// or https://."),
    ] {
        assert_eq!(t.patch(&id, json!({ field: value, "as_found": [field] })).await, (400, json!({ "error": error })), "{field}");
    }
    let (status, doc) = t
        .patch(
            &id,
            json!({ "excerpt": format!(" \0{}", "é".repeat(20_000)), "image_url": address("a.png"), "as_found": ["excerpt", "image_url"] }),
        )
        .await;
    assert_eq!((status, &doc["excerpt"], &doc["image_url"]), (200, &json!("é".repeat(20_000)), &json!(address("a.png"))));
    assert_eq!(doc["edited_fields"], json!(["author"]));

    // Undone before the job ran: the job fills the field in.
    let url = format!("{}/a", t.site);
    t.patch(&id, json!({ "title": url, "as_found": ["title"] })).await;
    t.work().await;
    let doc = t.doc(&id).await;
    assert_eq!((&doc["title"], &doc["author"]), (&json!("Page title"), &json!("Mine")));
}

#[tokio::test(flavor = "multi_thread")]
async fn reading_a_page_leaves_what_the_user_edited() {
    let t = setup().await;
    // Edited while the first job waits.
    let all = t.save("/all").await;
    t.patch(&all, mine()).await;
    // Cleared fields stay empty. A title that is the address is an edit too.
    let cleared = t.save("/cleared").await;
    let url = format!("{}/cleared", t.site);
    let empty = json!({ "title": url, "author": "", "site_name": "", "excerpt": "", "image_url": "", "published_at": "" });
    t.patch(&cleared, empty).await;
    let none = t.save("/none").await;
    t.work().await;
    t.has(&all, &mine()).await;
    t.has(&cleared, &json!({ "title": url })).await;
    let page = json!({
        "title": "Page title", "author": "Page Author", "site_name": "Page Site", "excerpt": "Page summary",
        "image_url": "http://127.0.0.1:1/page.png", "published_at": "2020-02-02T00:00:00Z",
    });
    t.has(&none, &page).await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE published_time = '2026-01-05T00:00:00Z'").await, 1);
    assert_eq!((t.found("my+author").await, t.found("page+author").await), (1, 1));

    // Retry of a document that failed. For one from an import, the title at that time is provisional.
    t.s.db.run("INSERT INTO imports (id, user_id, format, created_at) VALUES (1, 'a', 'csv', now())").await;
    for import in [false, true] {
        if import {
            t.s.db.run("UPDATE documents SET import_id = 1").await;
        }
        t.s.db.run("UPDATE documents SET status = 'failed', error = 'x', content_html = ''").await;
        t.ok("POST", &format!("/api/documents/{all}/retry"), json!(null)).await;
        t.work().await;
        t.has(&all, &mine()).await;
    }
    t.s.db.run("UPDATE documents SET status = 'failed', error = 'x', content_html = ''").await;
    t.ok("POST", "/api/imports/1/retry-failed", json!(null)).await;
    t.work().await;
    t.has(&all, &mine()).await;

    // The page comes from the extension after a failure.
    t.s.db.run("UPDATE documents SET status = 'failed', error = 'x', content_html = ''").await;
    let html =
        format!("<html><head><title>Sent title</title></head><body><article><p>{}</p></article></body></html>", "Sent words. ".repeat(100));
    let sent = t.ok("POST", "/api/documents/html", json!({ "url": url, "title": "Tab title", "html": html })).await;
    assert_eq!((&sent["id"], &sent["title"]), (&json!(cleared), &json!(url)));
    t.work().await;
    t.has(&cleared, &json!({ "title": url })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_feed_leaves_what_the_user_edited() {
    let t = setup().await;
    let feeds = t.ok("POST", "/api/feeds", json!({ "url": format!("{}/feed", t.site) })).await;
    let feed = feeds[0]["id"].as_str().unwrap().to_string();
    let id: String = sqlx::query_scalar("SELECT id FROM documents WHERE feed_id = $1").bind(&feed).fetch_one(&t.s.db.pool).await.unwrap();
    // The page of the item, for the full article.
    sqlx::query("UPDATE documents SET url = 'http://127.0.0.1:1/item', saved_at = '2025-01-01' WHERE id = $1")
        .bind(&id)
        .execute(&t.s.db.pool)
        .await
        .unwrap();
    t.patch(&id, mine()).await;

    // The feed is read again, and gets a new name.
    assert_eq!(feeds::refresh(&t.s.state, None).await, 0);
    t.ok("PATCH", &format!("/api/feeds/{feed}"), json!({ "title": "New name" })).await;
    t.has(&id, &mine()).await;
    t.patch(&id, json!({ "site_name": "The feed", "as_found": ["site_name"] })).await;
    t.ok("PATCH", &format!("/api/feeds/{feed}"), json!({ "title": "Newer name" })).await;
    assert_eq!(t.doc(&id).await["site_name"], "Newer name");

    // The full article, once with all fields edited and once with empty ones.
    sqlx::query("UPDATE documents SET url = $1 WHERE id = $2")
        .bind(format!("{}/item", t.site))
        .bind(&id)
        .execute(&t.s.db.pool)
        .await
        .unwrap();
    for values in [mine(), json!({ "title": "T", "author": "", "site_name": "", "excerpt": "", "image_url": "", "published_at": "" })] {
        t.patch(&id, values.clone()).await;
        t.s.db.run("UPDATE documents SET full_text = NULL, word_count = 2").await;
        t.ok("POST", &format!("/api/documents/{id}/full-text"), json!(null)).await;
        t.work().await;
        let doc = t.doc(&id).await;
        assert_eq!(doc["full_text"], "done");
        for f in FIELDS {
            assert_eq!(doc[f], if values[f] == "" { json!(null) } else { values[f].clone() }, "{f}");
        }
    }
    // The item kept its place in the list: the time of the save is not the publication date.
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE saved_at = '2025-01-01'").await, 1);
}

/// `unless_edited` writes names of columns into SQL. Each one must be a column that exists.
#[tokio::test]
async fn the_names_of_the_fields_are_columns() {
    let t = TestDb::new().await;
    for f in FIELDS {
        let sql = format!("UPDATE documents SET {}", db::unless_edited(f, "NULL"));
        sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&t.pool).await.unwrap();
    }
}

/// The cases that the app checks itself while it is offline. Its test reads the same file.
#[test]
fn what_is_refused() {
    let cases: Value = serde_json::from_str(include_str!("metadata_cases.json")).unwrap();
    for c in cases["cases"].as_array().unwrap() {
        let mut body = c["set"].clone();
        body["as_found"] = c["found"].clone();
        assert_eq!(json!(crate::documents::metadata_problem(body)), c["error"], "{c}");
    }
    for c in cases["lengths"].as_array().unwrap() {
        let field = c["field"].as_str().unwrap();
        let found = if c["found"] == json!(true) { json!([field]) } else { json!([]) };
        let text = "é".repeat(c["length"].as_u64().unwrap() as usize);
        assert_eq!(json!(crate::documents::metadata_problem(json!({ field: text, "as_found": found }))), c["error"], "{c}");
    }
}
