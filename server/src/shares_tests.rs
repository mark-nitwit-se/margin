//! Public links: what makes one work or not, and what its page shows.

use super::*;
use crate::testdb::{Send, TestDb, TestServer};
use axum::body::{to_bytes, Body};
use axum::http::HeaderMap;
use tower::ServiceExt;

struct Setup {
    s: TestServer,
    token: String,
}

struct Answer {
    status: u16,
    headers: HeaderMap,
    text: String,
}

impl Answer {
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |v| v.to_str().unwrap())
    }
}

const BODY: &str = "Only the article has this sentence.";

impl Setup {
    /// A user with the article `d1`.
    async fn new() -> Setup {
        let s = TestServer::new(TestDb::new().await);
        let token = s.session(&s.db.user("a").await).await;
        s.db.run("INSERT INTO documents (user_id, id, title, url, author, site_name, excerpt, content_html, saved_at, updated_at) VALUES ('a', 'd1', 'The harbour', 'https://x.example.com/a', 'Ann', 'Example', 'Only the excerpt has this.', '<p>Only the article has this sentence.</p>', now(), now())").await;
        Setup { s, token }
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        self.s.json(Some(&self.token), method, path, body).await
    }

    async fn highlight(&self, body: Value) {
        let (status, v) = self.call("POST", "/api/v1/documents/d1/highlights", body).await;
        assert_eq!(status, 200, "{v}");
    }

    /// Makes a link and gives its path.
    async fn share(&self) -> String {
        let (status, v) = self.call("POST", "/api/v1/documents/d1/share", json!(null)).await;
        assert_eq!(status, 200, "{v}");
        assert!(v["document"]["shared_at"].is_string(), "{v}");
        v["path"].as_str().unwrap().to_string()
    }

    /// Asks the whole server, with a web app, as somebody without a session.
    async fn open_as(&self, method: &str, path: &str) -> Answer {
        let dir = self.s.state.data_dir.join("web");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), "the app").unwrap();
        let req = Request::builder().method(method).uri(path).header("origin", "https://other.example.com").body(Body::empty()).unwrap();
        let res = crate::app(&self.s.state, crate::web::files(&dir)).oneshot(req).await.unwrap();
        let (status, headers) = (res.status().as_u16(), res.headers().clone());
        let text = String::from_utf8(to_bytes(res.into_body(), 10_000_000).await.unwrap().to_vec()).unwrap();
        Answer { status, headers, text }
    }

    async fn open(&self, path: &str) -> Answer {
        self.open_as("GET", path).await
    }

    async fn status(&self, path: &str) -> u16 {
        self.open(path).await.status
    }
}

/// Without what is new each time.
fn without_nonce(a: &Answer) -> String {
    let nonce = a.header("content-security-policy").split("'nonce-").nth(1).unwrap().split('\'').next().unwrap();
    assert_eq!(nonce.len(), 64);
    a.text.replace(nonce, "")
}

#[tokio::test]
async fn when_a_link_works() {
    let t = Setup::new().await;
    let first = t.share().await;
    assert!(first.starts_with("/s/") && first.len() == 3 + 64);
    assert_eq!(t.status(&first).await, 200);
    // Only the hash is stored.
    let row: Value = sqlx::query_scalar("SELECT to_jsonb(s) FROM shares s").fetch_one(&t.s.db.pool).await.unwrap();
    assert!(!row.to_string().contains(&first[3..]), "{row}");

    // A new one takes its place.
    let link = t.share().await;
    assert_eq!((t.status(&first).await, t.status(&link).await), (404, 200));
    assert_eq!(t.s.db.count("SELECT count(*) FROM shares").await, 1);

    // The Trash, and back.
    t.call("DELETE", "/api/v1/documents/d1", json!(null)).await;
    assert_eq!(t.status(&link).await, 404);
    let (status, v) = t.call("POST", "/api/v1/documents/d1/share", json!(null)).await;
    assert_eq!((status, &v["error"]), (409, &json!("This document is in the Trash. Restore it first.")));
    t.call("POST", "/api/v1/documents/d1/restore", json!(null)).await;
    assert_eq!(t.status(&link).await, 200);

    // A user who is turned off, or has no address to sign in with. Other sessions and the password change nothing.
    t.s.db.run("UPDATE users SET disabled_at = now() WHERE id = 'a'").await;
    assert_eq!(t.status(&link).await, 404);
    // Only one user can be without an address, and a new database has one.
    t.s.db.run("UPDATE users SET email = 'owner@example.com', password_hash = '' WHERE id != 'a'").await;
    t.s.db.run("UPDATE users SET disabled_at = NULL, email = NULL, password_hash = NULL WHERE id = 'a'").await;
    assert_eq!(t.status(&link).await, 404);
    t.s.db.run("UPDATE users SET email = 'a@example.com', password_hash = '' WHERE id = 'a'").await;
    t.call("POST", "/api/v1/me/sessions/end-others", json!(null)).await;
    let hash = t.s.state.auth.hash_password("the old password").await.unwrap();
    sqlx::query("UPDATE users SET password_hash = $1").bind(hash).execute(&t.s.db.pool).await.unwrap();
    let (status, v) =
        t.call("POST", "/api/v1/me/password", json!({ "current_password": "the old password", "new_password": "another password" })).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(t.status(&link).await, 200);

    // Off. Also in the Trash, and again when there is none.
    let token = t.s.session(&auth::UserId::from("a")).await;
    t.s.db.run("UPDATE documents SET deleted_at = now()").await;
    for _ in 0..2 {
        let (status, v) = t.s.json(Some(&token), "DELETE", "/api/v1/documents/d1/share", json!(null)).await;
        assert_eq!((status, &v["document"]["shared_at"]), (200, &json!(null)));
    }
    t.s.db.run("UPDATE documents SET deleted_at = NULL").await;
    assert_eq!(t.status(&link).await, 404);
    assert_eq!(t.s.db.count("SELECT count(*) FROM shares").await, 0);

    // Deleted for good.
    let (_, v) = t.s.json(Some(&token), "POST", "/api/v1/documents/d1/share", json!(null)).await;
    let link = v["path"].as_str().unwrap();
    assert_eq!(t.status(link).await, 200);
    t.s.json(Some(&token), "DELETE", "/api/v1/documents/d1?permanent=true", json!(null)).await;
    assert_eq!((t.status(link).await, t.s.db.count("SELECT count(*) FROM shares").await), (404, 0));
}

#[tokio::test]
async fn who_can_make_and_end_a_link() {
    let t = Setup::new().await;
    let link = t.share().await;
    let b = t.s.session(&t.s.db.user("b").await).await;
    let (_, key) = t.call("POST", "/api/v1/account/tokens", json!({ "name": "x", "scope": "read" })).await;
    let key = key["token"].as_str().unwrap();
    for method in ["GET", "POST", "DELETE"] {
        let path = "/api/v1/documents/d1/share";
        assert_eq!(t.s.json(Some(&b), method, path, json!(null)).await, (404, json!({ "error": "not found" })));
        assert_eq!(t.s.json(None, method, path, json!(null)).await.0, 401);
        assert_eq!(t.s.json(Some(key), method, path, json!(null)).await.0, 401);
    }
    assert_eq!(t.status(&link).await, 200);
    // The answer with the secret is not kept by a browser or a proxy.
    let req =
        Request::post("/api/v1/documents/d1/share").header("authorization", format!("Bearer {}", t.token)).body(Body::empty()).unwrap();
    let res = crate::app(&t.s.state, None).oneshot(req).await.unwrap();
    assert_eq!((res.status().as_u16(), res.headers()["cache-control"].to_str().unwrap()), (200, "no-store"));
}

#[tokio::test]
async fn what_the_page_shows() {
    let t = Setup::new().await;
    t.call("PATCH", "/api/v1/documents/d1", json!({ "note": "First line\nSecond line", "tags": ["ports"], "published_at": "2026-01-31" }))
        .await;
    let link = t.share().await;
    assert!(t.open(&link).await.text.contains("There are no highlights yet."));
    t.highlight(
        json!({ "text": "later words", "start_offset": 20, "end_offset": 30, "color": "blue", "note": "My thought", "tags": ["sea"] }),
    )
    .await;
    t.highlight(json!({ "text": "early words", "start_offset": 0, "end_offset": 5, "color": "no\" colour" })).await;
    t.highlight(
        json!({ "text": "the alt text", "start_offset": 8, "end_offset": 8, "image": "https://img.example.com/1.png", "note": "A map" }),
    )
    .await;
    let page = t.open(&link).await;
    assert_eq!(page.status, 200);
    let text = &page.text;
    for part in [
        "<title>The harbour</title>",
        "<h1 dir=\"auto\">The harbour</h1>",
        "by Ann · Example · 31 January 2026",
        "<a href=\"https://x.example.com/a\" rel=\"noopener noreferrer nofollow\">Read the original</a>",
        "<li dir=\"auto\">ports</li>",
        "First line\nSecond line",
        "<article class=\"blue\">\n<blockquote dir=\"auto\">later words</blockquote>\n<p class=\"note\" dir=\"auto\">My thought</p>",
        "<li dir=\"auto\">sea</li>",
        "<article class=\"yellow\">\n<blockquote dir=\"auto\">early words</blockquote>",
        "<p class=\"image\">Image</p>\n<p class=\"note\" dir=\"auto\">A map</p>",
        "Shared with Margin",
    ] {
        assert!(text.contains(part), "{part} is not in {text}");
    }
    let at = |s: &str| text.find(s).unwrap();
    assert!(at("early words") < at("A map") && at("A map") < at("later words"));
    // Nothing else of the document or of its user.
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM highlights").fetch_all(&t.s.db.pool).await.unwrap();
    // The number of the style can have any letters and digits.
    let body = &text[text.find("<body>").unwrap()..];
    let year = Utc::now().format("%Y-%m").to_string();
    for part in [
        BODY,
        "Only the excerpt has this.",
        "img.example.com",
        "the alt text",
        "a@example.com",
        "d1",
        "<script",
        "<img",
        "src=",
        "colour",
        &link[3..],
        &year,
    ]
    .into_iter()
    .chain(ids.iter().map(String::as_str))
    {
        assert!(!body.contains(part), "{part} is in {body}");
    }
    // The page has the state of now.
    t.highlight(json!({ "text": "a new one", "start_offset": 31, "end_offset": 34 })).await;
    assert!(t.open(&link).await.text.contains("a new one"));
}

#[tokio::test]
async fn a_pdf_shows_the_page_of_a_highlight() {
    let t = Setup::new().await;
    t.s.db.run("UPDATE documents SET category = 'pdf', pdf_text = 'done', url = NULL WHERE id = 'd1'").await;
    t.highlight(json!({ "text": "Only", "start_offset": 0, "end_offset": 4, "text_page": 12 })).await;
    t.highlight(json!({ "text": "from the page", "start_offset": 0, "end_offset": 4, "page": 3 })).await;
    let page = t.open(&t.share().await).await.text;
    let at = |s: &str| page.find(s).unwrap_or_else(|| panic!("{s} is not in {page}"));
    assert!(at("from the page") < at("p. 3<") && at("p. 3<") < at(">Only<") && at(">Only<") < at("p. 12<"));
    assert!(!page.contains("<a "), "{page}");
}

#[tokio::test]
async fn every_text_is_escaped() {
    let t = Setup::new().await;
    let bad = |name: &str| format!("</style></title><script>{name}</script>\"'&{name}");
    let v = json!({ "title": bad("title"), "author": bad("author"), "site_name": bad("site"), "note": bad("note"), "tags": [bad("tag")] });
    let (status, answer) = t.call("PATCH", "/api/v1/documents/d1", v).await;
    assert_eq!(status, 200, "{answer}");
    t.highlight(json!({ "text": bad("quote"), "start_offset": 0, "end_offset": 5, "note": bad("thought"), "tags": [bad("mark")], "color": bad("color") })).await;
    let link = t.share().await;
    let page = t.open(&link).await.text;
    for name in ["title", "author", "site", "note", "tag", "quote", "thought", "mark"] {
        let good = format!("&lt;/style&gt;&lt;/title&gt;&lt;script&gt;{name}&lt;/script&gt;&quot;&#39;&amp;{name}");
        assert!(page.contains(&good), "{name}: {page}");
    }
    assert!(!page.contains("<script") && page.matches("</style>").count() == 1 && page.matches("</title>").count() == 1);

    // An address gets on the page only as a link to a web page.
    for (url, want) in [
        ("javascript:alert(1)", None),
        (" JavaScript:alert(1)", None),
        ("data:text/html,x", None),
        ("file:///etc/passwd", None),
        ("nothing", None),
        ("https://x.example.com/?a=\"><script>&b='", Some("https://x.example.com/?a=%22%3E%3Cscript%3E&amp;b=%27")),
        ("https://name:word@x.example.com/a", Some("https://x.example.com/a")),
        ("HTTP://x.example.com/a", Some("http://x.example.com/a")),
    ] {
        sqlx::query("UPDATE documents SET url = $1").bind(url).execute(&t.s.db.pool).await.unwrap();
        let page = t.open(&link).await.text;
        match want {
            Some(want) => assert!(page.contains(&format!("<a href=\"{want}\"")), "{url}: {page}"),
            None => assert!(!page.contains("href") && !page.contains("alert"), "{url}: {page}"),
        }
    }
}

#[test]
fn escaping() {
    assert_eq!(escape("a <b> & \"c\" 'd' é\n"), "a &lt;b&gt; &amp; &quot;c&quot; &#39;d&#39; é\n");
    assert_eq!(escape("&lt;"), "&amp;lt;");
}

/// Every answer under `/s` has the same headers, and every link that does not work the same page.
#[tokio::test]
async fn headers_and_links_that_do_not_work() {
    let t = Setup::new().await;
    let link = t.share().await;
    let old = link.clone();
    let link = [t.share().await, old];
    let unknown = format!("/s/{}", auth::new_token());
    let upper = link[0].to_uppercase().replacen("/S/", "/s/", 1);
    let (more, short) = (format!("{}/", link[0]), link[0][..40].to_string());
    let dead = [link[1].as_str(), &unknown, &upper, &more, &short, "/s", "/s/", "/s/a/b/c", "/s/%FF%00", "/s/..%2f..", "/s/x?secret=1"];
    let first = t.open(dead[0]).await;
    for path in dead {
        let a = t.open(path).await;
        assert_eq!((a.status, without_nonce(&a)), (404, without_nonce(&first)), "{path}");
        assert!(a.text.contains("This link does not work"));
    }
    for (method, path, status) in [("GET", link[0].as_str(), 200), ("HEAD", &link[0], 200), ("GET", &unknown, 404), ("POST", &link[0], 405)]
    {
        let a = t.open_as(method, path).await;
        assert_eq!(a.status, status);
        assert_eq!(
            (a.header("cache-control"), a.header("x-robots-tag"), a.header("referrer-policy"), a.header("x-content-type-options")),
            ("no-store", "noindex, nofollow", "no-referrer", "nosniff")
        );
        // Another site cannot read it with a script.
        assert_eq!(a.header("access-control-allow-origin"), "");
        assert_eq!((a.header("cross-origin-opener-policy"), a.header("cross-origin-resource-policy")), ("same-origin", "same-origin"));
        if status != 405 {
            let policy = a.header("content-security-policy");
            assert!(
                policy.starts_with("default-src 'none'; style-src 'nonce-")
                    && policy.ends_with("'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"),
                "{policy}"
            );
            assert!(!policy.contains("unsafe") && !policy.contains("script"), "{policy}");
            assert_eq!(a.header("content-type"), "text/html; charset=utf-8");
        }
        if method == "GET" {
            assert!(a.text.contains("<meta name=\"robots\" content=\"noindex, nofollow\">"));
        }
    }
    // Other addresses are still those of the app.
    for path in ["/", "/shared", "/sx/1"] {
        assert_eq!(t.open(path).await.text, "the app", "{path}");
    }
}

#[tokio::test]
async fn too_many_wrong_links() {
    let t = Setup::new().await;
    let link = t.share().await;
    // One that works does not count, and neither does an error of the server.
    for _ in 0..3 {
        assert_eq!(t.status(&link).await, 200);
    }
    t.s.db.run("ALTER TABLE shares RENAME TO gone").await;
    for _ in 0..auth::SHARED.max + 1 {
        assert_eq!(t.status("/s/wrong").await, 500);
    }
    t.s.db.run("ALTER TABLE gone RENAME TO shares").await;
    for _ in 0..auth::SHARED.max {
        assert_eq!(t.status("/s/wrong").await, 404);
    }
    let a = t.open("/s/wrong").await;
    assert_eq!((a.status, a.header("cache-control")), (429, "no-store"));
    assert!(a.text.contains("There were too many attempts. Try again in 15 minutes."), "{}", a.text);
    // Many people can be behind one address, and one of them must not turn the links off for the others.
    assert_eq!(t.status(&link).await, 200);
    assert_eq!(t.status("/s/wrong").await, 429);
    // And the way in for users stays open.
    let hash = t.s.state.auth.hash_password("a long password").await.unwrap();
    sqlx::query("UPDATE users SET password_hash = $1 WHERE id = 'a'").bind(hash).execute(&t.s.db.pool).await.unwrap();
    let email: String = sqlx::query_scalar("SELECT email FROM users WHERE id = 'a'").fetch_one(&t.s.db.pool).await.unwrap();
    let (status, v) =
        t.s.json(None, "POST", "/api/v1/auth/sign-in", json!({ "email": email, "password": "a long password", "device": "x" })).await;
    assert_eq!(status, 200, "{}", v["error"]);
}

/// Strangers wait for each other, and not for ever. The users do not wait for them.
#[tokio::test]
async fn not_too_many_pages_at_once() {
    let t = Setup::new().await;
    let link = t.share().await;
    let turns = t.s.state.shared_pages.clone();
    let held = turns.clone().acquire_many_owned(AT_ONCE as u32).await.unwrap();
    let (a, started) = (t.open(&link).await, t.call("GET", "/api/v1/documents/d1", json!(null)).await.0);
    assert_eq!((a.status, started), (503, 200));
    assert!(a.text.contains("This page cannot be shown now") && a.text.contains("Try again in a moment."));
    assert_eq!(
        (a.header("cache-control"), a.header("x-robots-tag"), a.header("referrer-policy")),
        ("no-store", "noindex, nofollow", "no-referrer")
    );
    assert!(a.header("content-security-policy").starts_with("default-src 'none'"));
    // A request that is dropped while it waits or works leaves nothing behind.
    assert!(tokio::time::timeout(Duration::from_millis(50), t.open(&link)).await.is_err());
    drop(held);
    for _ in 0..20 {
        let _ = tokio::time::timeout(Duration::from_millis(1), t.open(&link)).await;
    }
    assert_eq!(turns.available_permits(), AT_ONCE);
    assert_eq!(t.status(&link).await, 200);
}

#[tokio::test]
async fn a_page_has_a_limit() {
    let t = Setup::new().await;
    let link = t.share().await;
    let many = "INSERT INTO highlights (id, doc_id, text, note, color, start_offset, end_offset, created_at, updated_at)
        SELECT 'h' || n, 'd1', 'quote ' || n || '.', NULL, 'yellow', n, n + 1, now(), now() FROM generate_series(1, 2000) n";
    t.s.db.run(many).await;
    let page = t.open(&link).await.text;
    assert_eq!(page.matches("<blockquote").count(), 2000);
    assert!(!page.contains("Only the first"));
    t.s.db.run("INSERT INTO highlights (id, doc_id, text, color, start_offset, end_offset, created_at, updated_at) VALUES ('z', 'd1', 'the last', 'yellow', 9999, 10000, now(), now())").await;
    let page = t.open(&link).await.text;
    assert_eq!(page.matches("<blockquote").count(), 2000);
    assert!(page.contains("Only the first 2,000 highlights are shown.") && page.contains("quote 2000.") && !page.contains("the last"));

    // The size counts too: here each has 600 KB in its text, its note or its tags.
    t.s.db.run("DELETE FROM highlights WHERE start_offset > 5").await;
    t.s.db.run("UPDATE highlights SET text = repeat('x', 600000) WHERE start_offset = 1").await;
    t.s.db.run("UPDATE highlights SET note = repeat('é', 300000) WHERE start_offset = 2").await;
    t.s.db.run("UPDATE highlights SET tags = ARRAY[repeat('x', 600000)] WHERE start_offset = 3").await;
    t.s.db.run("UPDATE highlights SET text = repeat('x', 600000) WHERE start_offset = 4").await;
    let page = t.open(&link).await.text;
    assert_eq!(page.matches("<blockquote").count(), 3);
    assert!(page.contains("Only the first 3 highlights are shown.") && page.contains("quote 3.") && !page.contains("quote 5."));
    for (sql, line) in [
        ("UPDATE highlights SET text = repeat('x', 3000000) WHERE start_offset = 2", "Only the first highlight is shown."),
        ("UPDATE highlights SET text = repeat('x', 3000000) WHERE start_offset = 1", "The highlights are too long to show here."),
    ] {
        t.s.db.run(sql).await;
        let page = t.open(&link).await.text;
        assert!(page.contains(line) && !page.contains("no highlights yet"), "{line}");
    }
}

#[test]
fn numbers_in_words() {
    assert_eq!([thousands(37), thousands(1000), thousands(1999)], ["37", "1,000", "1,999"]);
}

/// Another document of the same user, and one of another user.
#[tokio::test]
async fn nothing_of_another_document() {
    let t = Setup::new().await;
    let b = t.s.db.user("b").await;
    let other = t.s.session(&b).await;
    t.s.db.run("INSERT INTO documents (user_id, id, title, url, author, site_name, content_html, saved_at, updated_at) SELECT u, u || '2', 'title of ' || u, 'https://' || u || '.example.net/', 'author of ' || u, 'site of ' || u, '<p>Some words of the text.</p>', now(), now() FROM unnest(ARRAY['a', 'b']) u").await;
    for (token, id) in [(&t.token, "a2"), (&other, "b2")] {
        let mark = json!({ "text": format!("quote of {id}"), "start_offset": 0, "end_offset": 4, "note": format!("thought of {id}"), "tags": [format!("mark of {id}")] });
        assert_eq!(t.s.json(Some(token), "POST", &format!("/api/v1/documents/{id}/highlights"), mark).await.0, 200);
        let about = json!({ "note": format!("note of {id}"), "tags": [format!("tag of {id}")] });
        assert_eq!(t.s.json(Some(token), "PATCH", &format!("/api/v1/documents/{id}"), about).await.0, 200);
        assert_eq!(t.s.json(Some(token), "POST", &format!("/api/v1/documents/{id}/share"), json!(null)).await.0, 200);
    }
    t.highlight(json!({ "text": "my quote", "start_offset": 0, "end_offset": 4, "note": "my thought" })).await;
    let page = t.open(&t.share().await).await.text;
    assert!(page.contains("my quote") && page.matches("<article").count() == 1 && !page.contains("<ul"));
    for part in [" of a", " of b", "example.net"] {
        assert!(!page.contains(part), "{part} is in {page}");
    }
}

#[test]
fn addresses_with_a_secret() {
    for name in [
        "token",
        "TOKEN",
        "access_token",
        "authtoken",
        "csrf-token",
        "key",
        "api_key",
        "api-key",
        "apikey",
        "private_key",
        "sig",
        "url_sig",
        "signature",
        "Signature",
        "auth",
        "authorization",
        "code",
        "secret",
        "client_secret",
        "my-secret-id",
        "password",
        "passwd",
        "pwd",
        "pass",
        "session",
        "session_id",
        "sessionToken",
        "PHPSESSID",
        "sid",
        "jwt",
        "otp",
        "X-Amz-Signature",
        "X-Amz-Credential",
        "X-Goog-Credential",
        "user[token]",
        "%74oken",
    ] {
        for address in [
            format!("https://x.example.com/a?{name}=abc"),
            format!("https://x.example.com/a?id=1&{name}=abc&v=2"),
            format!("https://x.example.com/a?id=1;{name}=abc"),
            format!("https://x.example.com/a;{name}=abc"),
            format!("https://x.example.com/a#{name}=abc"),
            format!("https://x.example.com/a#/b?{name}=abc"),
            format!("https://x.example.com/a#!{name}=abc"),
            format!("https://x.example.com/a?next=https%3A%2F%2Fy.example.com%2F%3F{}%3Dabc", name.replace('%', "%25")),
        ] {
            assert_eq!(link(&address), None, "{address}");
        }
    }
    assert_eq!(link("https://x.example.com/a?Expires=1&Signature=2&Key-Pair-Id=3"), None);
    for (address, want) in [
        ("https://x.example.com/watch?v=abc&t=3", "https://x.example.com/watch?v=abc&t=3"),
        ("https://x.example.com/?id=1&page=2&q=token", "https://x.example.com/?id=1&page=2&q=token"),
        (
            "https://x.example.com/?country_code=se&author=ann&keyword=x&design=y",
            "https://x.example.com/?country_code=se&author=ann&keyword=x&design=y",
        ),
        ("https://x.example.com/token/key?next=%2Fcode", "https://x.example.com/token/key?next=%2Fcode"),
        ("https://x.example.com/a#part-2", "https://x.example.com/a"),
        ("https://x.example.com/#/a/b", "https://x.example.com/#/a/b"),
        ("https://x.example.com/#!a", "https://x.example.com/#!a"),
        ("https://name:word@x.example.com/a", "https://x.example.com/a"),
    ] {
        assert_eq!(link(address).as_deref(), Some(want), "{address}");
    }
    // One value inside the other, many times, is no work without an end.
    assert!(link(&format!("https://x.example.com/?{}", "a=".repeat(100_000))).is_some());
}

#[test]
fn titles_that_are_an_address() {
    let page = "https://name:word@x.example.com/a?token=abc";
    for (title, url, want) in [
        (page, Some(page), "x.example.com"),
        (page, None, "x.example.com"),
        (" HTTPS://y.example.com/?token=abc ", Some(page), "y.example.com"),
        ("https://x.example.com/a?token=abc - Example", Some("https://x.example.com/"), "x.example.com"),
        ("name:word@x.example.com/a?token=abc", Some(page), "x.example.com"),
        ("https://", Some(page), "Untitled"),
        ("urn:1:token", Some("urn:1:token"), "Untitled"),
        ("", Some(page), "Untitled"),
        (" ", None, "Untitled"),
        (" The harbour ", Some(page), "The harbour"),
        ("Note: a colon", Some(page), "Note: a colon"),
        ("x.example.com", Some(page), "x.example.com"),
    ] {
        assert_eq!(title_of(title, url), want, "{title}");
    }
}

/// What the dialog shows before there is a link is what the page has.
#[tokio::test]
async fn the_preview_is_the_page() {
    let t = Setup::new().await;
    let preview = || async { t.call("GET", "/api/v1/documents/d1/share", json!(null)).await };
    assert_eq!(preview().await, (200, json!({ "shared_at": null, "title": "The harbour", "link": "https://x.example.com/a" })));
    let link = t.share().await;
    let secret = "https://name:word@x.example.com/a?token=abc";
    for (title, url, want) in [
        (
            "A <b> & c",
            Some("https://x.example.com/?v=1&id=2#top"),
            json!({ "title": "A <b> & c", "link": "https://x.example.com/?v=1&id=2" }),
        ),
        (secret, Some(secret), json!({ "title": "x.example.com", "link": null })),
        (
            "https://name:word@x.example.com/a",
            Some("https://name:word@x.example.com/a"),
            json!({ "title": "x.example.com", "link": "https://x.example.com/a" }),
        ),
        ("A file", None, json!({ "title": "A file", "link": null })),
    ] {
        sqlx::query("UPDATE documents SET title = $1, url = $2").bind(title).bind(url).execute(&t.s.db.pool).await.unwrap();
        let (_, v) = preview().await;
        assert!(v["shared_at"].is_string());
        assert_eq!((&v["title"], &v["link"]), (&want["title"], &want["link"]));
        let page = t.open(&link).await.text;
        let shown = escape(v["title"].as_str().unwrap());
        assert!(page.contains(&format!("<title>{shown}</title>")) && page.contains(&format!("<h1 dir=\"auto\">{shown}</h1>")), "{page}");
        match v["link"].as_str() {
            Some(link) => assert!(page.contains(&format!("<a href=\"{}\"", escape(link))), "{page}"),
            None => assert!(!page.contains("href"), "{page}"),
        }
        assert!(page.contains("Example"));
        for part in ["name:word", "abc", "token"] {
            assert!(!page[page.find("<body>").unwrap()..].contains(part), "{part} is in {page}");
        }
    }
}

/// The way to the Trash and back says how many links it is about.
#[tokio::test]
async fn the_trash_tells_of_links() {
    let t = Setup::new().await;
    t.s.db.run("INSERT INTO documents (user_id, id, title, saved_at, updated_at) VALUES ('a', 'd2', 'No link', now(), now())").await;
    let bulk = |action: Value| t.call("POST", "/api/v1/documents/bulk", json!({ "select": { "ids": ["d1", "d2"] }, "action": action }));
    assert_eq!(t.call("DELETE", "/api/v1/documents/d1", json!(null)).await.1["shared"], false);
    assert_eq!(t.call("POST", "/api/v1/documents/d1/restore", json!(null)).await.1["shared_at"], json!(null));
    t.share().await;
    for action in [json!({ "delete": true }), json!({ "restore": true })] {
        let v = bulk(action).await.1;
        assert_eq!((&v["count"], &v["shared"]), (&json!(2), &json!(1)));
    }
    assert_eq!(t.call("DELETE", "/api/v1/documents/d1", json!(null)).await.1["shared"], true);
    assert!(t.call("POST", "/api/v1/documents/d1/restore", json!(null)).await.1["shared_at"].is_string());
}

/// Everything that the server can log, down to the smallest level, while links are made, opened and turned off.
#[tokio::test]
async fn no_link_in_the_log() {
    use std::sync::{Arc, Mutex};
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Log {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let t = Setup::new().await;
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_writer(move || writer.clone()).finish();
    let guard = tracing::subscriber::set_default(subscriber);
    let link = t.share().await;
    assert_eq!(t.status(&link).await, 200);
    let next = t.share().await;
    assert_eq!(t.status(&link).await, 404);
    t.s.send(Some(&t.token), "DELETE", "/api/v1/documents/d1/share", Send::Nothing).await;
    // An error of the database, which is logged.
    t.s.db.run("ALTER TABLE shares RENAME TO gone").await;
    assert_eq!(t.status(&next).await, 500);
    drop(guard);
    let log = String::from_utf8_lossy(&log.0.lock().unwrap()).to_string();
    assert!(log.contains("database: "), "the test sees the log: {log}");
    for secret in [&link[3..], &next[3..]] {
        let hash: String = auth::hash_token(secret).iter().map(|b| format!("{b:02x}")).collect();
        assert!(!log.contains(secret) && !log.contains(&hash));
    }
    assert!(!log.contains("/s/"), "{log}");
}

/// The colours of the page are those of the app.
#[test]
fn the_colours_are_those_of_the_app() {
    let app = include_str!("../../app/src/app.css");
    let part = |css: &str, start: &str| -> Vec<(String, String)> {
        let from = css.find(start).unwrap_or_else(|| panic!("no {start}"));
        let block = &css[from + start.len()..];
        let tokens = block[..block.find('}').unwrap()]
            .split(';')
            .filter_map(|line| line.rsplit("*/").next().unwrap().trim().strip_prefix("--")?.split_once(": "));
        tokens.map(|(name, value)| (name.to_string(), value.to_string())).collect()
    };
    for (mine, theirs) in [(":root {", "\n:root {"), ("light) {\n  :root {", ":root[data-theme='light'] {")] {
        let (mine, theirs) = (part(STYLE, mine), part(app, theirs));
        assert!(mine.len() > 12);
        for token in mine {
            assert!(theirs.contains(&token), "{token:?} is another one in app.css");
        }
    }
}
