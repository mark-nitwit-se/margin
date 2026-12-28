//! API tokens: the keys that a user makes for a phone Shortcut or a script. With the scope `add`, a token can add links and
//! pages and nothing else, and it learns nothing: it lies in plain text in a phone. With `read` it can read the library too, and
//! still changes nothing.

use crate::api::{self, Access, PREFIXES};
use crate::auth::{self, Scope};
use crate::db;
use crate::save;
use crate::testdb::{Send, TestDb, TestServer};
use serde_json::{json, Value};

const SIGNED_OUT: &str = r#"{"error":"Your session has ended. Sign in again."}"#;
/// Only on the routes that every token opens.
const BAD_TOKEN: &str = r#"{"error":"This API token does not work. Make a new one in Settings."}"#;

struct Setup {
    s: TestServer,
    session: String,
}

/// An API token as the server gives it once.
struct Made {
    id: String,
    token: String,
}

impl Setup {
    async fn new() -> Setup {
        let s = TestServer::new(TestDb::new().await);
        let session = s.session(&s.db.user("a").await).await;
        Setup { s, session }
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        self.s.json(Some(&self.session), method, path, body).await
    }

    async fn make(&self, name: &str) -> Made {
        self.make_for(name, Scope::Add).await
    }

    async fn make_for(&self, name: &str, scope: Scope) -> Made {
        let (status, v) = self.call("POST", "/api/account/tokens", json!({ "name": name, "scope": scope.id() })).await;
        assert_eq!(status, 200, "{v}");
        Made { id: v["id"].as_str().unwrap().into(), token: v["token"].as_str().unwrap().into() }
    }

    async fn save(&self, token: &str, url: &str) -> (u16, Value) {
        self.s.json(Some(token), "POST", "/api/documents", json!({ "url": url })).await
    }

    async fn works(&self, token: &str) -> bool {
        let (status, text) = self.s.send(Some(token), "GET", "/api/token", Send::Nothing).await;
        assert!(status == 200 || (status, text.as_str()) == (401, BAD_TOKEN), "{status} {text}");
        status == 200
    }
}

#[tokio::test]
async fn a_token_is_shown_once() {
    let t = Setup::new().await;
    assert_eq!(t.call("GET", "/api/account/tokens", json!(null)).await, (200, json!([])));
    let (status, made) = t.call("POST", "/api/account/tokens", json!({ "name": " My\u{0} iPhone " })).await;
    let token = made["token"].as_str().unwrap();
    assert_eq!((status, &made["name"], &made["last_used_at"]), (200, &json!("My iPhone"), &json!(null)));
    // Nobody asked for more.
    assert_eq!(made["scope"], "add");
    // 256 random bits after the prefix.
    let random = token.strip_prefix("margin_").unwrap();
    assert!(random.len() == 64 && random.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(made["hint"], token[token.len() - 4..]);

    let (_, list) = t.call("GET", "/api/account/tokens", json!(null)).await;
    let mut listed = made.clone();
    listed.as_object_mut().unwrap().remove("token");
    assert_eq!(list, json!([listed]), "everything but the token, and nothing more");
    // The database has only the hash.
    let row: Value = sqlx::query_scalar("SELECT to_jsonb(t) FROM api_tokens t").fetch_one(&t.s.db.pool).await.unwrap();
    assert!(!row.to_string().contains(&random[..60]), "{row}");
    let hash: Vec<u8> = sqlx::query_scalar("SELECT token_hash FROM api_tokens").fetch_one(&t.s.db.pool).await.unwrap();
    assert_eq!(hash, auth::hash_token(token));

    assert!(t.works(token).await);
    let path = format!("/api/account/tokens/{}", made["id"].as_str().unwrap());
    assert_eq!(t.call("DELETE", &path, json!(null)).await, (200, json!({ "ok": true })));
    assert!(!t.works(token).await);
    assert_eq!(t.save(token, "https://x.example.com").await.0, 401);
    assert_eq!(t.call("DELETE", &path, json!(null)).await.0, 404);
    assert_eq!(t.call("GET", "/api/account/tokens", json!(null)).await.1, json!([]));
}

#[tokio::test]
async fn names_and_numbers_have_limits() {
    let t = Setup::new().await;
    for empty in ["", " \u{0} "] {
        assert_eq!(
            t.call("POST", "/api/account/tokens", json!({ "name": empty })).await,
            (400, json!({ "error": "Type a name for the token." }))
        );
    }
    let too_long = json!({ "name": "é".repeat(61) });
    assert_eq!(
        t.call("POST", "/api/account/tokens", too_long).await,
        (400, json!({ "error": "The name of a token can have at most 60 characters." }))
    );
    for _ in 0..18 {
        t.make(&"é".repeat(60)).await;
    }
    // Three at the same time, with room for two.
    let body = || json!({ "name": "x" });
    let (a, b, c) = tokio::join!(
        t.call("POST", "/api/account/tokens", body()),
        t.call("POST", "/api/account/tokens", body()),
        t.call("POST", "/api/account/tokens", body())
    );
    let mut codes = [a.0, b.0, c.0];
    codes.sort();
    assert_eq!(codes, [200, 200, 400]);
    let (status, v) = t.call("POST", "/api/account/tokens", body()).await;
    assert_eq!((status, v), (400, json!({ "error": "You can have at most 20 API tokens. Revoke one that you do not use." })));
    // The limit is for each user.
    let other = t.s.session(&t.s.db.user("b").await).await;
    assert_eq!(t.s.json(Some(&other), "POST", "/api/account/tokens", body()).await.0, 200);
}

/// Every row about the documents, as text.
async fn library(t: &Setup) -> Vec<String> {
    let mut all = vec![];
    for sql in [
        "SELECT to_jsonb(t)::text FROM documents t ORDER BY id",
        "SELECT to_jsonb(t)::text FROM doc_tags t ORDER BY doc_id, name",
        "SELECT to_jsonb(t)::text FROM document_search t ORDER BY doc_id",
        "SELECT to_jsonb(t)::text FROM jobs t ORDER BY id",
        "SELECT to_jsonb(t)::text FROM supplied_html t ORDER BY job_id",
    ] {
        all.extend(sqlx::query_scalar::<_, String>(sql).fetch_all(&t.s.db.pool).await.unwrap());
    }
    all
}

#[tokio::test]
async fn a_token_adds_links_for_its_owner() {
    let t = Setup::new().await;
    t.s.db.user("b").await;
    let token = t.make("Phone").await.token;
    let body = json!({ "url": "https://x.example.com/page", "location": "later", "tags": ["Phone"], "user_id": "b" });
    let (status, text) = t.s.send(Some(&token), "POST", "/api/documents", Send::Json(body)).await;
    assert_eq!((status, text.as_str()), (200, r#"{"saved":true}"#));
    // It is in the library of the owner, with the same job as for a save in the app.
    let (_, docs) = t.call("GET", "/api/documents", json!(null)).await;
    assert_eq!(
        (&docs[0]["url"], &docs[0]["location"], &docs[0]["tags"]),
        (&json!("https://x.example.com/page"), &json!("later"), &json!(["phone"]))
    );
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE user_id = 'a'").await, 1);
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await, 1);
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE user_id = 'a' AND kind = 'fetch_article' AND priority = 0").await, 1);
    // Bad requests.
    for (body, error) in [
        (json!({ "url": "https://not a page" }), "this is not a valid address"),
        (json!({ "url": "https://y.example.com", "location": "nowhere" }), "unknown location"),
        // For an address that is there and for one that is not.
        (json!({ "url": "https://y.example.com", "location": "feed" }), "unknown location"),
        (json!({ "url": "https://x.example.com/page", "location": "feed" }), "unknown location"),
    ] {
        assert_eq!(t.s.json(Some(&token), "POST", "/api/documents", body).await, (400, json!({ "error": error })));
    }
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await, 1);
    // A session can still use the Feed as a location.
    assert_eq!(t.call("POST", "/api/documents", json!({ "url": "https://z.example.com", "location": "feed" })).await.0, 200);
}

/// A thief must not find out what is in the library, and must not change it.
#[tokio::test]
async fn a_token_cannot_tell_or_change_what_is_there() {
    let t = Setup::new().await;
    let token = t.make("Phone").await.token;
    let url = |name: &str| format!("https://x.example.com/{name}");
    for name in ["ready", "processing", "failed", "trash", "feed"] {
        assert_eq!(t.call("POST", "/api/documents", json!({ "url": url(name), "tags": ["mine"] })).await.0, 200);
    }
    for sql in [
        "DELETE FROM jobs",
        "UPDATE documents SET saved_at = now() - interval '9 days', updated_at = now() - interval '8 days', content_html = '<p>mine</p>', note = 'mine'",
        "UPDATE documents SET status = 'ready', location = 'archive' WHERE url LIKE '%/ready'",
        "UPDATE documents SET status = 'failed', error = 'x' WHERE url LIKE '%/failed'",
        "UPDATE documents SET status = 'ready', deleted_at = now() WHERE url LIKE '%/trash'",
        "UPDATE documents SET status = 'ready', location = 'feed', category = 'rss' WHERE url LIKE '%/feed'",
    ] {
        t.s.db.run(sql).await;
    }
    let before = library(&t).await;
    let save = |name: &'static str| {
        let body = json!({ "url": url(name), "location": "later", "tags": ["other"] });
        t.s.send(Some(&token), "POST", "/api/documents", Send::Json(body))
    };
    let new = save("new").await;
    assert_eq!(new, (200, r#"{"saved":true}"#.to_string()));
    // The new one, and nothing for those that are in the library.
    let with_new = library(&t).await;
    for name in ["ready", "processing", "failed", "new"] {
        assert_eq!(save(name).await, new, "{name}");
        assert_eq!(library(&t).await, with_new, "{name}");
    }
    // As for a save in the app, one in the Trash or the Feed does not count as saved: there is a new document.
    for name in ["trash", "feed"] {
        assert_eq!(save(name).await, new, "{name}");
    }
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await, 5 + 3);
    let after = library(&t).await;
    assert!(before.len() > 10 && before.iter().all(|row| after.contains(row)), "every row from before is as it was");

    // The app gets the whole document, moves it up and reads a failed one again, as before.
    let (_, v) = t.call("POST", "/api/documents", json!({ "url": url("failed") })).await;
    assert_eq!((&v["status"], &v["note"], &v["tags"], v.get("saved")), (&json!("processing"), &json!("mine"), &json!(["mine"]), None));
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE url LIKE '%/failed' AND saved_at > now() - interval '1 day'").await, 1);
}

#[tokio::test]
async fn saves_with_a_token_are_limited() {
    let t = Setup::new().await;
    let (token, other) = (t.make("Phone").await.token, t.make("Script").await.token);
    let page = "https://x.example.com";
    for _ in 0..auth::TOKEN_SAVES.max {
        assert_eq!(t.save(&token, page).await.0, 200);
    }
    assert_eq!(auth::TOKEN_SAVES.max, 120);
    let (status, v) = t.save(&token, page).await;
    assert_eq!((status, v), (429, json!({ "error": "There were too many attempts. Try again in 15 minutes." })));
    // Only this token: not the owner, and not their other token.
    assert_eq!(t.call("POST", "/api/documents", json!({ "url": page })).await.0, 200);
    assert_eq!(t.save(&other, page).await.0, 200);
    assert!(t.works(&token).await);
}

const HTML: &str = "/api/v1/documents/html";

fn page(url: &str, words: &str) -> Value {
    json!({ "url": url, "title": "From the phone", "html": format!("<article><p>{}</p></article>", words.repeat(60)) })
}

#[tokio::test]
async fn a_token_sends_a_page() {
    let t = Setup::new().await;
    t.s.db.user("b").await;
    for (n, (scope, prefix)) in [Scope::Add, Scope::Read].into_iter().zip(PREFIXES).enumerate() {
        let token = t.make_for("Phone", scope).await.token;
        let url = format!("https://x.example.com/{n}");
        let mut body = page(&url, "Words of the page. ");
        for (field, value) in [("location", json!("later")), ("tags", json!(["Phone"])), ("user_id", json!("b"))] {
            body[field] = value;
        }
        let answer = t.s.send(Some(&token), "POST", &format!("{prefix}/documents/html"), Send::Json(body)).await;
        assert_eq!(answer, (200, r#"{"saved":true}"#.to_string()));
        let doc = &t.call("GET", "/api/documents", json!(null)).await.1[0];
        assert_eq!(
            (&doc["url"], &doc["title"], &doc["location"], &doc["tags"], &doc["status"]),
            (&json!(url), &json!("From the phone"), &json!("later"), &json!(["phone"]), &json!("processing"))
        );
    }
    // The same job as for a page of the extension, and no request to the site.
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs j JOIN supplied_html s ON s.job_id = j.id WHERE j.kind = 'read_html' AND j.user_id = 'a' AND j.priority = 0").await, 2);
    assert_eq!(
        (t.s.db.count("SELECT count(*) FROM jobs").await, t.s.db.count("SELECT count(*) FROM documents WHERE user_id = 'a'").await),
        (2, 2)
    );
}

/// As with a link. What happens to a document that failed is in `a_page_from_a_token_fills_a_document_that_failed`.
#[tokio::test]
async fn a_page_from_a_token_cannot_tell_or_change_what_is_there() {
    let t = Setup::new().await;
    let token = t.make("Phone").await.token;
    let url = |name: &str| format!("https://x.example.com/{name}");
    for name in ["ready", "processing", "failed-pdf", "trash", "feed"] {
        assert_eq!(t.call("POST", "/api/documents", json!({ "url": url(name), "tags": ["mine"] })).await.0, 200);
    }
    for sql in [
        "DELETE FROM jobs",
        "UPDATE documents SET saved_at = now() - interval '9 days', updated_at = now() - interval '8 days'",
        "UPDATE documents SET status = 'ready', location = 'archive', content_html = '<p>mine</p>' WHERE url LIKE '%/ready'",
        "UPDATE documents SET status = 'failed', error = 'x' WHERE url LIKE '%/failed-pdf'",
        "UPDATE documents SET category = 'pdf' WHERE url LIKE '%/failed-pdf'",
        "UPDATE documents SET status = 'failed', deleted_at = now() WHERE url LIKE '%/trash'",
        "UPDATE documents SET status = 'ready', location = 'feed', category = 'rss' WHERE url LIKE '%/feed'",
    ] {
        t.s.db.run(sql).await;
    }
    let before = library(&t).await;
    let send = |name: &'static str| {
        let mut body = page(&url(name), "Not mine. ");
        (body["location"], body["tags"]) = (json!("later"), json!(["other"]));
        t.s.send(Some(&token), "POST", HTML, Send::Json(body))
    };
    let new = send("new").await;
    assert_eq!(new, (200, r#"{"saved":true}"#.to_string()));
    // With the number of the last change of the library.
    let with_new = all_rows(&t).await;
    for name in ["ready", "processing", "failed-pdf", "new"] {
        assert_eq!(send(name).await, new, "{name}");
        assert_eq!(all_rows(&t).await, with_new, "{name}");
    }
    // One in the Trash or the Feed does not count as saved, and stays as it is beside the new document.
    for name in ["trash", "feed"] {
        assert_eq!(send(name).await, new, "{name}");
    }
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await, 5 + 3);
    assert_eq!((t.s.db.count("SELECT count(*) FROM jobs").await, t.s.db.count("SELECT count(*) FROM supplied_html").await), (3, 3));
    let after = library(&t).await;
    assert!(before.len() > 10 && before.iter().all(|row| after.contains(row)), "every row from before is as it was");
}

/// The one change that a token with the scope `add` makes to what is there.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_from_a_token_fills_a_document_that_failed() {
    let t = Setup::new().await;
    let token = t.make("Phone").await.token;
    // Nothing listens there.
    let url = |name: &str| format!("http://127.0.0.1:1/{name}");
    for name in ["plain", "named", "other"] {
        assert_eq!(t.call("POST", "/api/documents", json!({ "url": url(name), "tags": ["mine"] })).await.0, 200);
    }
    for sql in [
        "DELETE FROM jobs",
        "UPDATE documents SET status = 'failed', error = 'x', location = 'archive', note = 'mine', saved_at = now() - interval '9 days', updated_at = now() - interval '8 days'",
        "UPDATE documents SET title = 'Mine', edited_fields = '{title}' WHERE url LIKE '%/named'",
    ] {
        t.s.db.run(sql).await;
    }
    let fixed = "SELECT jsonb_agg(to_jsonb(d) - '{status,error,title,updated_at,rev,content_rev}'::text[] ORDER BY id) FROM documents d";
    let kept = || async { sqlx::query_scalar::<_, Value>(fixed).fetch_one(&t.s.db.pool).await.unwrap() };
    let before = kept().await;
    // A link changes nothing, as before.
    let rows = all_rows(&t).await;
    assert_eq!(t.save(&token, &url("plain")).await, (200, json!({ "saved": true })));
    assert_eq!(all_rows(&t).await, rows);

    let send = |name: &str, words: &str| {
        let mut body = page(&url(name), words);
        (body["location"], body["tags"]) = (json!("later"), json!(["other"]));
        t.s.send(Some(&token), "POST", HTML, Send::Json(body))
    };
    for name in ["plain", "named"] {
        assert_eq!(send(name, "Words of the page. ").await, (200, r#"{"saved":true}"#.to_string()), "the answer of every save");
    }
    assert_eq!(kept().await, before, "only what reading it again needs");
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs j JOIN supplied_html s ON s.job_id = j.id WHERE j.kind = 'read_html'").await, 2);
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs").await, 2);
    assert_eq!(
        t.s.db.count("SELECT count(*) FROM documents WHERE status = 'processing' AND error IS NULL AND url NOT LIKE '%/other'").await,
        2
    );
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE status = 'failed' AND error = 'x' AND url LIKE '%/other'").await, 1);
    // The first page counts, not one that comes while it waits or after it was read.
    let rows = all_rows(&t).await;
    assert_eq!(send("plain", "Too late. ").await.0, 200);
    assert_eq!(all_rows(&t).await, rows);

    let (stop, stopped) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(crate::jobs::run_worker(t.s.state.clone(), crate::jobs::Config::from_env(), stopped));
    for _ in 0..400 {
        if t.s.db.count("SELECT count(*) FROM jobs WHERE status IN ('queued', 'running')").await == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    stop.send(true).unwrap();
    worker.await.unwrap();
    let done = "SELECT count(*) FROM documents WHERE status = 'ready' AND content_html LIKE '%Words of the page.%' AND location = 'archive' AND note = 'mine'
        AND saved_at < now() - interval '8 days' AND ARRAY(SELECT name FROM doc_tags WHERE doc_id = id) = '{mine}'";
    assert_eq!(t.s.db.count(done).await, 2);
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE (url LIKE '%/named' AND title = 'Mine') OR (url LIKE '%/plain' AND title = 'From the phone')").await, 2);
    assert_eq!(t.s.db.count("SELECT count(*) FROM supplied_html").await, 0);
    let rows = all_rows(&t).await;
    assert_eq!(send("plain", "Too late. ").await.0, 200);
    assert_eq!(all_rows(&t).await, rows);
}

#[tokio::test]
async fn pages_from_a_token_that_are_refused() {
    let t = Setup::new().await;
    let token = t.make("Phone").await.token;
    let url = "https://x.example.com/page";
    let large = "This page is too large. Margin accepts pages up to 5 MB.";
    let address = "This is not the address of a web page. It must start with http:// or https://.";
    let most = save::MAX_TOKEN_HTML - url.len();
    for (body, error) in [
        (json!({ "url": url, "html": "x".repeat(most + 1) }), large),
        (json!({ "url": url, "html": "x".repeat(13 * 1024 * 1024) }), large),
        // Not beside the page either.
        (json!({ "url": url, "html": "x", "title": "x".repeat(most) }), large),
        (json!({ "url": url, "html": "x", "tags": ["x".repeat(most)] }), large),
        (json!({ "url": format!("{url}{}", "x".repeat(most)), "html": "x" }), large),
        (json!({ "url": "example.com", "html": "x" }), address),
        (json!({ "url": "file:///etc/hosts", "html": "x" }), address),
        (json!({ "url": url, "html": " \n" }), "This page is empty."),
        (json!({ "url": url }), "The request must be JSON with a url and html."),
        (json!({ "url": url, "html": "x", "location": "moon" }), "unknown location"),
        (json!({ "url": url, "html": "x", "location": "feed" }), "unknown location"),
    ] {
        assert_eq!(t.s.json(Some(&token), "POST", HTML, body).await, (400, json!({ "error": error })));
    }
    assert_eq!((t.s.db.count("SELECT count(*) FROM documents").await, t.s.db.count("SELECT count(*) FROM jobs").await), (0, 0));
    // The largest page is good. A session has a limit of its own, and the Feed.
    assert_eq!(
        t.s.json(Some(&token), "POST", HTML, json!({ "url": url, "html": "x".repeat(most) })).await,
        (200, json!({ "saved": true }))
    );
    let body = json!({ "url": format!("{url}2"), "html": "x".repeat(most + 1), "location": "feed", "tags": ["mine"] });
    let (status, v) = t.call("POST", HTML, body).await;
    assert_eq!((status, &v["location"], &v["tags"], &v["already_saved"]), (200, &json!("feed"), &json!(["mine"]), &json!(false)));
}

#[tokio::test]
async fn pages_from_a_token_are_limited() {
    let t = Setup::new().await;
    let (token, other) = (t.make("Phone").await.token, t.make("Script").await.token);
    let url = "https://x.example.com";
    let send = |token: &str, path: &str, body: Value| {
        let (token, path) = (token.to_string(), path.to_string());
        let s = &t.s;
        async move { s.json(Some(&token), "POST", &path, body).await }
    };
    assert_eq!(auth::TOKEN_PAGES.max, 30);
    // A request that is refused counts too, and both addresses count together.
    assert_eq!(send(&token, HTML, json!({ "url": url, "html": "" })).await.0, 400);
    assert_eq!(send(&token, HTML, json!("not a page")).await.0, 400);
    for n in 2..30 {
        assert_eq!(send(&token, &format!("{}/documents/html", PREFIXES[n % 2]), page(url, "x ")).await.0, 200);
    }
    let refused = json!({ "error": "An API token can send at most 30 pages in 15 minutes. Try again in 15 minutes." });
    for path in PREFIXES.map(|p| format!("{p}/documents/html")) {
        assert_eq!(send(&token, &path, page(url, "x ")).await, (429, refused.clone()));
    }
    // Nobody reads the body then, however large it is. Before the limit it is read.
    for (token, status, read) in [(&token, 429, false), (&other, 400, true)] {
        use std::sync::atomic::{AtomicBool, Ordering};
        use tower::ServiceExt;
        let asked = std::sync::Arc::new(AtomicBool::new(false));
        let log = asked.clone();
        let body = futures_util::stream::repeat_with(move || {
            log.store(true, Ordering::Relaxed);
            Ok::<_, std::io::Error>(vec![b'x'; 1024 * 1024])
        });
        let body = axum::body::Body::from_stream(futures_util::StreamExt::take(body, 20));
        let req = axum::http::Request::post(HTML)
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(body)
            .unwrap();
        let res = api::routes(&t.s.state).0.with_state(t.s.state.clone()).oneshot(req).await.unwrap();
        assert_eq!((res.status().as_u16(), asked.load(Ordering::Relaxed)), (status, read));
    }
    // It can still save links: what is left after the pages, with the three that were refused.
    for _ in 33..auth::TOKEN_SAVES.max {
        assert_eq!(t.save(&token, url).await.0, 200);
    }
    assert_eq!(t.save(&token, url).await.0, 429);
    // Only this token.
    assert_eq!(send(&other, HTML, page(url, "x ")).await.0, 200);
    for _ in 0..31 {
        assert_eq!(t.call("POST", HTML, page(url, "x ")).await.0, 200);
    }
    // Links alone use up the pages too. The other token sent two pages, one of them refused.
    for _ in 2..auth::TOKEN_SAVES.max {
        assert_eq!(t.save(&other, url).await.0, 200);
    }
    assert_eq!(
        send(&other, HTML, page(url, "x ")).await,
        (429, json!({ "error": "There were too many attempts. Try again in 15 minutes." }))
    );
}

/// The routes that every API token opens. A change here is a decision: a token lies in a phone Shortcut or a script, and
/// has no end. Think, then edit.
const ANY_OPENS: [&str; 1] = ["GET /token"];
/// The routes that a token with the scope `add` opens besides, and one with `read` too.
const ADD_OPENS: [&str; 2] = ["POST /documents", "POST /documents/html"];
/// The routes that a token with the scope `read` opens besides. They show the library, and must change nothing: a new one
/// also needs a request in `a_token_that_reads_changes_nothing`.
const READ_OPENS: [&str; 12] = [
    "GET /documents",
    "GET /documents/{id}",
    "GET /documents/{id}/file",
    "GET /documents/{id}/highlights",
    "GET /documents/{id}/images/{hash}",
    "GET /feeds",
    "GET /highlights",
    "GET /highlights/tags",
    "GET /notebooks",
    "GET /tags",
    "GET /topics",
    "GET /views",
];
/// The routes that only a token with the scope `organize` opens, besides those of `read`. It does not save links. Whoever holds it reads
/// text from strangers: a new one here must be something that the user can take back.
const ORGANIZE_OPENS: [&str; 2] = ["POST /topics", "PUT /documents/{id}/organize"];

fn opened_by(scope: Scope) -> Vec<&'static str> {
    match scope {
        Scope::Add => [&ANY_OPENS[..], &ADD_OPENS].concat(),
        Scope::Read => [&ANY_OPENS[..], &ADD_OPENS, &READ_OPENS].concat(),
        Scope::Organize => [&ANY_OPENS[..], &READ_OPENS, &ORGANIZE_OPENS].concat(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_opens_nothing_else() {
    let t = Setup::new().await;
    // Of an admin, so that the role cannot be what stops it.
    t.s.db.run("UPDATE users SET role = 'admin' WHERE id = 'a'").await;
    let made = [t.make("Phone").await, t.make_for("Script", Scope::Read).await, t.make_for("Job", Scope::Organize).await];
    let (_, doc) = t.call("POST", "/api/documents", json!({ "url": "https://x.example.com" })).await;
    let sessions = t.call("GET", "/api/me/sessions", json!(null)).await.1;
    assert_eq!(t.call("POST", "/api/topics", json!({ "name": "ai" })).await.0, 200);
    let wrong = auth::new_api_token();
    let routes = api::routes(&t.s.state).1;
    for (access, names) in [
        (Access::UserOrAnyToken, &ANY_OPENS[..]),
        (Access::UserOrToken(Scope::Add), &ADD_OPENS),
        (Access::UserOrToken(Scope::Read), &READ_OPENS),
        (Access::UserOrToken(Scope::Organize), &ORGANIZE_OPENS),
    ] {
        let mut open: Vec<String> = routes.iter().filter(|r| r.access == access).map(|r| format!("{} {}", r.method, r.path)).collect();
        open.sort();
        assert_eq!(open, names);
    }

    for (scope, made) in Scope::ALL.into_iter().zip(&made) {
        for prefix in PREFIXES {
            let open = opened_by(scope);
            let mut tried = 0;
            // By name and not by `access`, so that the lists above are what counts.
            for route in routes.iter().filter(|r| !open.contains(&format!("{} {}", r.method, r.path).as_str())) {
                // Ids that are good for the owner, so that a route that lets the token in does not answer 404.
                let id = match route.path {
                    p if p.contains("/users/") => "a",
                    p if p.contains("/sessions/") => sessions[0]["id"].as_str().unwrap(),
                    p if p.contains("/tokens/") => &made.id,
                    p if p.contains("/imports/") => "1",
                    _ => doc["id"].as_str().unwrap(),
                };
                let path = format!("{prefix}{}", route.path.replace("{id}", id).replace("{*name}", "ai").replace("{hash}", "x"));
                let bodies = [
                    Send::Nothing,
                    Send::Json(json!({ "name": "x", "role": "member", "url": "https://y.example.com", "html": "<p>x</p>" })),
                    // Good enough for the public routes to look at it.
                    Send::Json(
                        json!({ "name": "x", "email": "a@example.com", "password": "not the password", "token": "x", "setup_token": "x" }),
                    ),
                    Send::Form(vec![("file", Some("a.pdf"), "%PDF-1.4 x".into())]),
                ];
                // A GET route also answers HEAD.
                let head = (route.method == "GET").then_some("HEAD");
                for method in [route.method.as_str()].into_iter().chain(head) {
                    for body in &bodies {
                        let real = t.s.send(Some(&made.token), method, &path, body.clone()).await;
                        let unknown = t.s.send(Some(&wrong), method, &path, body.clone()).await;
                        assert_eq!(real, unknown, "{method} {path}: the answer must not show that the token is real");
                        if route.access != Access::Public {
                            // Saving is open to other tokens, so its answer speaks of tokens.
                            let closed = if ADD_OPENS.contains(&format!("{} {}", route.method, route.path).as_str()) {
                                BAD_TOKEN
                            } else {
                                SIGNED_OUT
                            };
                            let text = if method == "HEAD" { "" } else { closed };
                            assert_eq!(real, (401, text.to_string()), "{scope:?}: {method} {path}");
                        }
                    }
                }
                tried += 1;
            }
            assert_eq!(tried, routes.len() - open.len());
        }
    }
    // Nothing happened, and a closed route does not count as a use of the token.
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await, 1);
    assert_eq!(t.s.db.count("SELECT count(*) FROM topics WHERE name = 'ai' AND made_by = 'user'").await, 1);
    assert_eq!(t.s.db.count("SELECT count(*) FROM api_tokens WHERE last_used_at IS NULL").await, 3);
    for made in &made {
        assert!(t.works(&made.token).await);
    }
}

/// A row for each thing of the library and of the work of the server, as text.
async fn all_rows(t: &Setup) -> Vec<String> {
    let mut all = library(t).await;
    for sql in [
        "SELECT to_jsonb(t)::text FROM highlights t ORDER BY id",
        "SELECT to_jsonb(t)::text FROM document_images t ORDER BY doc_id, url",
        "SELECT to_jsonb(t)::text FROM feeds t ORDER BY id",
        "SELECT to_jsonb(t)::text FROM views t ORDER BY id",
        "SELECT to_jsonb(t)::text FROM user_settings t ORDER BY user_id, key",
        "SELECT to_jsonb(t)::text FROM digests t ORDER BY user_id, day",
        "SELECT to_jsonb(t)::text FROM reviews t ORDER BY user_id, day",
        "SELECT to_jsonb(t)::text FROM export_tickets t ORDER BY token_hash",
        "SELECT to_jsonb(t)::text FROM topics t ORDER BY user_id, name",
        "SELECT to_jsonb(t)::text FROM doc_topics t ORDER BY doc_id, name",
        "SELECT to_jsonb(t)::text FROM organize_log t ORDER BY id",
        // The number of the last change.
        "SELECT to_jsonb(t)::text FROM sync_state t ORDER BY user_id",
        "SELECT to_jsonb(t)::text FROM sync_deleted t ORDER BY user_id, rev, kind, id",
    ] {
        all.extend(sqlx::query_scalar::<_, String>(sql).fetch_all(&t.s.db.pool).await.unwrap());
    }
    all
}

#[tokio::test]
async fn a_token_that_reads_changes_nothing() {
    let t = Setup::new().await;
    let tokens = [t.make_for("Script", Scope::Read).await.token, t.make_for("Job", Scope::Organize).await.token];
    let token = &tokens[0];
    db::seed_views(&mut t.s.db.pool.acquire().await.unwrap(), &crate::auth::UserId::from("a")).await.unwrap();
    let doc = t.call("POST", "/api/documents", json!({ "url": "https://x.example.com/page", "tags": ["one"] })).await.1["id"]
        .as_str()
        .unwrap()
        .to_string();
    let pdf =
        t.s.send(Some(&t.session), "POST", "/api/documents/upload", Send::Form(vec![("file", Some("paper.pdf"), "%PDF paper".into())]))
            .await
            .1;
    let pdf = serde_json::from_str::<Value>(&pdf).unwrap()["id"].as_str().unwrap().to_string();
    let highlight = json!({ "text": "words", "start_offset": 0, "end_offset": 5, "tags": ["idea"] });
    assert_eq!(t.call("POST", &format!("/api/documents/{doc}/highlights"), highlight).await.0, 200);
    assert_eq!(t.call("POST", "/api/topics", json!({ "name": "ai" })).await.0, 200);
    assert_eq!(t.call("PUT", &format!("/api/documents/{doc}/organize"), json!({ "topics": ["ai"], "summary": "Short." })).await.0, 200);
    let image = crate::blobs::put(&t.s.state, b"GIF89a".to_vec(), "image/gif").await.unwrap();
    for sql in [
        "INSERT INTO feeds (user_id, id, url, title, created_at) VALUES ('a', 'f', 'https://feed.example.com/rss', 'News', now())",
        // Everything that opening it would start: it is unseen, and has only the text of its feed.
        "INSERT INTO documents (user_id, id, title, url, category, location, feed_id, seen, content_html, saved_at, updated_at)
            VALUES ('a', 'item', 'Item', 'https://feed.example.com/1', 'rss', 'feed', 'f', FALSE, '<p>short</p>', now(), now())",
        "UPDATE documents SET status = 'ready', content_html = '<p>words</p>' WHERE category = 'article'",
        // An old PDF without its text.
        "UPDATE documents SET status = 'ready' WHERE category = 'pdf'",
        "INSERT INTO document_images (user_id, doc_id, url, hash) SELECT 'a', d.id, 'https://x.example.com/1.gif', b.hash FROM documents d, blobs b WHERE d.category = 'article' AND b.media_type = 'image/gif'",
        "DELETE FROM jobs",
    ] {
        t.s.db.run(sql).await;
    }
    let before = all_rows(&t).await;
    assert!(before.len() > 15);
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE last_opened_at IS NULL").await, 3);

    let mut called: Vec<String> = vec![];
    for (route, path) in [
        ("GET /documents", "/documents?location=feed&seen=false".to_string()),
        ("GET /documents", "/documents?q=page&filter=tag:one&sort=updated&limit=2&offset=0".into()),
        ("GET /documents", "/documents?location=trash".into()),
        ("GET /documents/{id}", format!("/documents/{doc}")),
        ("GET /documents/{id}", format!("/documents/{pdf}")),
        ("GET /documents/{id}", "/documents/item".into()),
        ("GET /documents/{id}/file", format!("/documents/{pdf}/file")),
        ("GET /documents/{id}/highlights", format!("/documents/{doc}/highlights")),
        ("GET /documents/{id}/images/{hash}", format!("/documents/{doc}/images/{image}")),
        ("GET /feeds", "/feeds".into()),
        ("GET /highlights", "/highlights?tag=idea".into()),
        ("GET /highlights/tags", "/highlights/tags".into()),
        ("GET /notebooks", "/notebooks".into()),
        ("GET /notebooks", "/notebooks?changed_after=2026-01-01T00:00:00Z&tag=one&limit=1".into()),
        ("GET /tags", "/tags".into()),
        ("GET /topics", "/topics".into()),
        ("GET /views", "/views".into()),
    ] {
        for prefix in PREFIXES {
            // What only reads changes nothing for a token that can organize either.
            for (method, token) in ["GET", "HEAD"].into_iter().flat_map(|m| tokens.iter().map(move |t| (m, t))) {
                let (status, _) = t.s.send(Some(token), method, &format!("{prefix}{path}"), Send::Nothing).await;
                assert_eq!(status, 200, "{method} {prefix}{path}");
                assert_eq!(all_rows(&t).await, before, "{method} {prefix}{path}");
            }
        }
        called.push(route.into());
    }
    called.dedup();
    assert_eq!(called, READ_OPENS, "every route is in here");

    // Also while a long change of the library runs, when the mark of a session is stored later.
    let turn = db::change(&t.s.state, &crate::auth::UserId::from("a")).await.unwrap();
    let (status, v) = t.s.json(Some(token), "GET", "/api/v1/documents/item", json!(null)).await;
    assert_eq!((status, &v["seen"], &v["last_opened_at"], &v["content_html"]), (200, &json!(false), &json!(null), &json!("<p>short</p>")));
    drop(turn);
    // The app marks it as opened, as before.
    let v = t.call("GET", "/api/v1/documents/item", json!(null)).await.1;
    assert!(v["seen"] == true && v["last_opened_at"].is_string(), "{v}");
}

#[tokio::test]
async fn the_scope_of_a_token() {
    let t = Setup::new().await;
    let make = |scope: Value| t.call("POST", "/api/v1/account/tokens", json!({ "name": "x", "scope": scope }));
    for wrong in ["", "Read", "write", "admin", "Organize"] {
        assert_eq!(make(json!(wrong)).await, (400, json!({ "error": "The scope of a token must be add, read or organize." })), "{wrong}");
    }
    // Without a scope, as an older app asks.
    assert_eq!(make(json!(null)).await.1["scope"], "add");
    let read = make(json!("read")).await.1;
    assert_eq!(read["scope"], "read");
    let (_, list) = t.call("GET", "/api/v1/account/tokens", json!(null)).await;
    let mut scopes: Vec<&str> = list.as_array().unwrap().iter().map(|t| t["scope"].as_str().unwrap()).collect();
    scopes.sort();
    assert_eq!(scopes, ["add", "read"]);
    let token = read["token"].as_str().unwrap();
    assert_eq!(t.s.json(Some(token), "GET", "/api/v1/token", json!(null)).await, (200, json!({ "token": "x", "scope": "read" })));

    // It saves like the other kind: the same answer, and the same limit.
    for _ in 0..auth::TOKEN_SAVES.max {
        assert_eq!(t.save(token, "https://x.example.com").await, (200, json!({ "saved": true })));
    }
    // The limit counts both addresses of the route together.
    assert_eq!(t.s.json(Some(token), "POST", "/api/v1/documents", json!({ "url": "https://x.example.com" })).await.0, 429);
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await, 1);
}

/// A phone Shortcut from before there were scopes and versions.
#[tokio::test]
async fn an_old_token_works_as_before() {
    let db = TestDb::before(21).await;
    db.user("a").await;
    let token = auth::new_api_token();
    let old = "INSERT INTO api_tokens (id, user_id, name, token_hash, hint, created_at) VALUES ('t', 'a', 'iPhone', $1, 'abcd', now())";
    sqlx::query(old).bind(auth::hash_token(&token)).execute(&db.pool).await.unwrap();
    db::migrate(&db.pool).await.unwrap();
    let s = TestServer::new(db);
    let body = Send::Json(json!({ "url": "https://x.example.com/page" }));
    for _ in 0..2 {
        assert_eq!(s.send(Some(&token), "POST", "/api/documents", body.clone()).await, (200, r#"{"saved":true}"#.to_string()));
    }
    assert_eq!(s.db.count("SELECT count(*) FROM documents WHERE user_id = 'a' AND url = 'https://x.example.com/page'").await, 1);
    assert_eq!(s.db.count("SELECT count(*) FROM api_tokens WHERE scope = 'add'").await, 1);
    assert_eq!(s.send(Some(&token), "GET", "/api/documents", Send::Nothing).await, (401, SIGNED_OUT.to_string()));
}

/// `docs/API.md` promises that its routes stay. So it has each route that a token opens, and no other.
#[test]
fn the_document_has_the_open_routes() {
    let text = include_str!("../../docs/API.md");
    let mut named: Vec<String> = vec![];
    for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
        for (at, start) in text.match_indices(&format!("{method} {}", PREFIXES[0])) {
            let path = &text[at + start.len()..];
            let end = path.find(|c: char| c.is_whitespace() || "`?".contains(c)).unwrap_or(path.len());
            named.push(format!("{method} {}", &path[..end]));
        }
    }
    named.sort();
    named.dedup();
    let mut open = [&ANY_OPENS[..], &ADD_OPENS, &READ_OPENS, &ORGANIZE_OPENS].concat();
    // What the server is. Anyone can ask.
    open.push("GET ");
    open.sort();
    assert_eq!(named, open);
}

/// What a client asks first, without a session.
#[tokio::test]
async fn what_the_server_says_about_itself() {
    let t = Setup::new().await;
    let about = json!({ "name": "Margin", "api": 1, "version": env!("CARGO_PKG_VERSION") });
    for prefix in PREFIXES {
        assert_eq!(t.s.json(None, "GET", prefix, json!(null)).await, (200, about.clone()));
    }
}

#[tokio::test]
async fn only_the_header_and_only_the_whole_token() {
    let t = Setup::new().await;
    let made = t.make("Phone").await;
    let token = made.token.as_str();
    let hash: String = auth::hash_token(token).iter().map(|b| format!("{b:02x}")).collect();
    let hashed = format!("margin_{hash}");
    let upper = token.to_uppercase();
    let inside = format!("{} {}", &token[..20], &token[20..]);
    for wrong in ["margin_", &token[7..], &token[..token.len() - 1], &upper, &inside, &hash, &hashed, &made.id, &auth::new_api_token()] {
        let (status, text) = t.s.send(Some(wrong), "GET", "/api/token", Send::Nothing).await;
        // The prefix alone decides about the text.
        assert_eq!((status, text.as_str()), (401, if wrong.starts_with("margin_") { BAD_TOKEN } else { SIGNED_OUT }), "{wrong}");
    }
    for name in ["token", "access_token", "api_key", "Authorization"] {
        let body = Send::Json(json!({ "url": "https://x.example.com", name: token }));
        for route in ["POST /api/documents", "GET /api/token"] {
            let (method, path) = route.split_once(' ').unwrap();
            let answer = t.s.send(None, method, &format!("{path}?{name}={token}"), body.clone()).await;
            assert_eq!(answer, (401, SIGNED_OUT.to_string()), "{route} with {name}");
        }
    }
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await, 0);

    // A paste in a phone Shortcut adds spaces around the token.
    for spaced in [format!(" {token}"), format!("{token} "), format!("\t{token}  ")] {
        assert!(t.works(&spaced).await, "{spaced:?}");
    }

    // Its name, its scope and no more: the email address is half of a sign-in.
    let (status, text) = t.s.send(Some(token), "GET", "/api/token", Send::Nothing).await;
    assert_eq!((status, text.as_str()), (200, r#"{"scope":"add","token":"Phone"}"#));
    assert_eq!(t.call("GET", "/api/token", json!(null)).await, (200, json!({ "token": null, "scope": null })));
}

#[tokio::test]
async fn a_new_password_deletes_a_token_that_reads() {
    for scope in [Scope::Read, Scope::Organize] {
        a_new_password_deletes(scope).await;
    }
}

async fn a_new_password_deletes(scope: Scope) {
    let t = Setup::new().await;
    let b = t.s.db.user("b").await;
    let of_b = t.s.session(&b).await;
    assert_eq!(t.s.json(Some(&of_b), "POST", "/api/account/tokens", json!({ "name": "Other", "scope": scope.id() })).await.0, 200);
    let t = &t;
    let reads =
        |token: String| async move { (t.works(&token).await, t.s.send(Some(&token), "GET", "/api/v1/tags", Send::Nothing).await.0) };

    // Signing out the other devices is no new password.
    let read = t.make_for("Script", scope).await.token;
    assert_eq!(t.call("POST", "/api/me/sessions/end-others", json!({})).await.0, 200);
    assert_eq!(reads(read.clone()).await, (true, 200));

    // A reset link.
    let link = "INSERT INTO account_links (id, kind, token_hash, user_id, created_by, created_at, expires_at) VALUES ('l', 'reset', $1, 'a', 'a', now(), now() + interval '1 hour')";
    sqlx::query(link).bind(auth::hash_token("reset")).execute(&t.s.db.pool).await.unwrap();
    let (status, v) = t.s.json(None, "POST", "/api/auth/reset-password", json!({ "token": "reset", "password": "a new password" })).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(reads(read).await, (false, 401));

    // A change by the user. One that is refused deletes nothing.
    let session = v["token"].as_str().unwrap();
    let (status, v) = t.s.json(Some(session), "POST", "/api/account/tokens", json!({ "name": "Script", "scope": scope.id() })).await;
    assert_eq!(status, 200, "{v}");
    let read = v["token"].as_str().unwrap().to_string();
    let change = |old: &str| json!({ "current_password": old, "new_password": "a newer password" });
    assert_ne!(t.s.json(Some(session), "POST", "/api/me/password", change("not this one")).await.0, 200);
    assert_eq!(reads(read.clone()).await, (true, 200));
    assert_eq!(t.s.json(Some(session), "POST", "/api/me/password", change("a new password")).await.0, 200);
    assert_eq!(reads(read).await, (false, 401));
    assert_eq!(t.s.db.count("SELECT count(*) FROM api_tokens WHERE user_id = 'b'").await, 1, "the one of another user stays");
}

/// A request for a token that waits while a new password ends its session makes none.
#[tokio::test]
async fn no_token_comes_after_a_new_password() {
    let t = Setup::new().await;
    let mut tx = t.s.db.pool.begin().await.unwrap();
    sqlx::query("UPDATE users SET password_hash = 'x' WHERE id = 'a'").execute(&mut *tx).await.unwrap();
    let (answer, ()) = tokio::join!(t.call("POST", "/api/account/tokens", json!({ "name": "Late", "scope": "read" })), async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        sqlx::query("DELETE FROM sessions WHERE user_id = 'a'").execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    });
    assert_eq!(answer.0, 401);
    assert_eq!(t.s.db.count("SELECT count(*) FROM api_tokens").await, 0);
}

#[tokio::test]
async fn a_token_that_adds_goes_with_its_user_and_not_with_the_password() {
    let t = Setup::new().await;
    let token = t.make("Phone").await.token;
    let link = "INSERT INTO account_links (id, kind, token_hash, user_id, created_by, created_at, expires_at) VALUES ('l', 'reset', $1, 'a', 'a', now(), now() + interval '1 hour')";
    sqlx::query(link).bind(auth::hash_token("reset")).execute(&t.s.db.pool).await.unwrap();
    let (status, v) = t.s.json(None, "POST", "/api/auth/reset-password", json!({ "token": "reset", "password": "a new password" })).await;
    assert_eq!(status, 200, "{v}");
    let session = v["token"].as_str().unwrap();
    assert_eq!(t.call("GET", "/api/me", json!(null)).await.0, 401, "the old session ended");
    assert!(t.works(&token).await);
    let change = json!({ "current_password": "a new password", "new_password": "a newer password" });
    assert_eq!(t.s.json(Some(session), "POST", "/api/me/password", change).await.0, 200);
    assert!(t.works(&token).await);
    // The sweep of sessions that are over leaves tokens alone.
    t.s.db.run("UPDATE api_tokens SET created_at = now() - interval '3 years', last_used_at = now() - interval '2 years'").await;
    auth::prune(&mut t.s.db.pool.acquire().await.unwrap()).await.unwrap();
    assert!(t.works(&token).await);

    // Also when only the column says that the user is off.
    t.s.db.run("UPDATE users SET disabled_at = now() WHERE id = 'a'").await;
    assert!(!t.works(&token).await);
    assert_eq!(t.save(&token, "https://x.example.com").await.0, 401);
    t.s.db.run("UPDATE users SET disabled_at = NULL WHERE id = 'a'").await;
    assert!(t.works(&token).await);

    t.s.db.run("DELETE FROM users WHERE id = 'a'").await;
    assert!(!t.works(&token).await);
    assert_eq!(t.s.db.count("SELECT count(*) FROM api_tokens").await, 0);
}

#[tokio::test]
async fn the_last_use_is_written_now_and_then() {
    let t = Setup::new().await;
    let token = t.make("Phone").await.token;
    let used = || async {
        let list = t.call("GET", "/api/account/tokens", json!(null)).await.1;
        list[0]["last_used_at"].clone()
    };
    assert_eq!(used().await, json!(null));
    assert_eq!(t.save(&token, "https://x.example.com").await.0, 200);
    let first = used().await;
    assert!(first.is_string());
    t.s.db.run("UPDATE api_tokens SET last_used_at = last_used_at - interval '4 minutes'").await;
    let earlier = used().await;
    assert!(t.works(&token).await);
    assert_eq!(used().await, earlier, "not for each request");
    t.s.db.run("UPDATE api_tokens SET last_used_at = last_used_at - interval '2 minutes'").await;
    assert!(t.works(&token).await);
    assert!(used().await.as_str() >= first.as_str());
}

#[tokio::test]
async fn the_token_of_another_user_is_not_found() {
    let t = Setup::new().await;
    let made = t.make("Phone").await;
    // Also for an admin.
    let other = t.s.session(&t.s.db.user("b").await).await;
    t.s.db.run("UPDATE users SET role = 'admin' WHERE id = 'b'").await;
    let theirs = t.s.json(Some(&other), "DELETE", &format!("/api/account/tokens/{}", made.id), json!(null)).await;
    assert_eq!(theirs, (404, json!({ "error": "not found" })));
    assert_eq!(theirs, t.s.json(Some(&other), "DELETE", "/api/account/tokens/nothing", json!(null)).await);
    assert_eq!(t.s.json(Some(&other), "GET", "/api/account/tokens", json!(null)).await.1, json!([]));
    assert!(t.works(&made.token).await);
}

#[tokio::test]
async fn turning_a_user_off_deletes_their_tokens() {
    let t = Setup::new().await;
    let token = t.make("Phone").await.token;
    let admin = t.s.session(&t.s.db.user("b").await).await;
    t.s.db.run("UPDATE users SET role = 'admin' WHERE id = 'b'").await;
    let (_, theirs) = t.s.json(Some(&admin), "POST", "/api/account/tokens", json!({ "name": "Mine" })).await;
    let patch = |body: Value| t.s.json(Some(&admin), "PATCH", "/api/admin/users/a", body);
    // Another change of the account does nothing to them.
    assert_eq!(patch(json!({ "role": "member" })).await.0, 200);
    assert!(t.works(&token).await);
    assert_eq!(patch(json!({ "disabled": true })).await.0, 200);
    assert!(!t.works(&token).await);
    assert_eq!(patch(json!({ "disabled": false })).await.0, 200);
    assert!(!t.works(&token).await, "it does not come back");
    assert_eq!(t.s.db.count("SELECT count(*) FROM api_tokens WHERE user_id = 'a'").await, 0);
    assert!(t.works(theirs["token"].as_str().unwrap()).await);
}

#[tokio::test]
async fn no_cache_keeps_a_new_token() {
    use tower::ServiceExt;
    let t = Setup::new().await;
    let req = axum::http::Request::post("/api/account/tokens")
        .header("authorization", format!("Bearer {}", t.session))
        .header("content-type", "application/json");
    let req = req.body(axum::body::Body::from(r#"{"name":"Phone"}"#)).unwrap();
    let res = api::routes(&t.s.state).0.with_state(t.s.state.clone()).oneshot(req).await.unwrap();
    assert_eq!((res.status().as_u16(), res.headers()["cache-control"].to_str().unwrap()), (200, "no-store"));
}
