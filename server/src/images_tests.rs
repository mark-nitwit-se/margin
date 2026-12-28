//! The images of saved articles, from the page to the answer of the server.

use crate::auth::UserId;
use crate::images::{self, addresses, media_type};
use crate::testdb::{Send, TestDb, TestServer};
use crate::{blobs, jobs, net};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n one";
const JPEG: &[u8] = b"\xff\xd8\xff\xe0 two";
const SVG: &str = "<?xml version=\"1.0\"?>\n<!-- made by hand -->\n<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";

#[test]
fn the_type_comes_from_the_first_bytes() {
    for (bytes, kind) in [
        (&b"\xff\xd8\xff\xdb..."[..], Some("image/jpeg")),
        (PNG, Some("image/png")),
        (b"GIF87a...", Some("image/gif")),
        (b"GIF89a...", Some("image/gif")),
        (b"RIFF\x10\0\0\0WEBPVP8 ", Some("image/webp")),
        (b"\0\0\0\x1cftypavif\0\0\0\0avifmif1miaf", Some("image/avif")),
        (b"\0\0\0\x18ftypmif1\0\0\0\0mif1avif", Some("image/avif")),
        (b"\0\0\0\x18ftypavis\0\0\0\0msf1avis", Some("image/avif")),
        (SVG.as_bytes(), Some("image/svg+xml")),
        (b"<svg>", Some("image/svg+xml")),
        (b"<svg/>", Some("image/svg+xml")),
        (b"\xef\xbb\xbf \n<svg width=\"1\"></svg>", Some("image/svg+xml")),
        (b"<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"x.dtd\">\n<svg />", Some("image/svg+xml")),
        (b"<!DOCTYPE svg [ <!ENTITY a \"b\"> ]><svg />", Some("image/svg+xml")),
        // Not images, or not images that browsers show.
        (b"", None),
        (b"\x89PNG", None),
        (b"\xff\xd8", None),
        (b"RIFF\x10\0\0\0WAVEfmt ", None),
        (b"RIFF", None),
        (b"\0\0\0\x18ftypheic\0\0\0\0mif1heic", None),
        (b"\0\0\0\x18ftypisom\0\0\0\0mp42isom", None),
        // The minor version is not a brand, and neither is what comes after the box.
        (b"\0\0\0\x14ftypisomavifmp42avif", None),
        (b"\0\0\0\0ftyp", None),
        (b"\xff\xff\xff\xffftypa", None),
        (b"<html><body><svg></svg></body></html>", None),
        (b"<!DOCTYPE html><svg></svg>", None),
        (b"<!-- <svg>", None),
        (b"<!DOCTYPE svg [ <svg>", None),
        (b"<svgx>", None),
        (b"<svg", None),
        (b"Not found", None),
        (b"%PDF-1.4", None),
    ] {
        assert_eq!(media_type(bytes), kind, "{}", String::from_utf8_lossy(bytes));
    }
}

#[test]
fn the_addresses_in_the_html() {
    let html = r#"<p><img src="https://a.example.com/1.png?a=1&amp;b=2"><img alt="none"><img src="data:image/png;base64,AAAA">
        <picture><source srcset="https://a.example.com/2.webp"><img src="http://a.example.com/2.jpg"></picture>
        <img src="/relative.png"><img src="//a.example.com/3.png"><img src="ftp://a.example.com/4.png"><img src="">
        <img src="https://a.example.com/1.png?a=1&amp;b=2"><img src="HTTPS://a.example.com/Ä 5.png"></p>"#;
    assert_eq!(addresses(html), ["https://a.example.com/1.png?a=1&b=2", "http://a.example.com/2.jpg", "HTTPS://a.example.com/Ä 5.png"]);
}

struct Setup {
    s: TestServer,
    token: String,
    site: String,
    /// The head of each request that the site got.
    heads: Arc<Mutex<Vec<String>>>,
}

fn answer(kind: &str, body: &[u8]) -> Vec<u8> {
    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    [head.as_bytes(), body].concat()
}

fn article(images: &str) -> Vec<u8> {
    answer("text/html", format!("<html><head><title>T</title></head><body><article><p>{0}</p>{images}<p>{0}</p></article></body></html>", "Words of the page. ".repeat(60)).as_bytes())
}

async fn setup() -> Setup {
    let heads = Arc::new(Mutex::new(vec![]));
    let log = heads.clone();
    let port = net::tests::raw_site(move |head| {
        log.lock().unwrap().push(head.to_string());
        let path = head.split_whitespace().nth(1).unwrap();
        match path {
            "/page" => article(
                "<img src=\"/a.png\"><img src=\"/b.jpg\"><img src=\"/a.png\"><picture><source srcset=\"/no.webp\"><img src=\"/c.svg?x=1&amp;y=2\"></picture>\
                 <img src=\"/same.png\"><img src=\"/missing.png\"><img src=\"/text.png\"><img src=\"/large.png\"><img src=\"http://127.0.0.1:1/dead.png\">",
            ),
            "/many" => article(&(0..images::MAX_IMAGES + 5).map(|i| format!("<img src=\"/n{i}.png\">")).collect::<String>()),
            "/heavy" => article(&(0..8).map(|i| format!("<img src=\"/heavy{i}.png\">")).collect::<String>()),
            "/plain" => article(""),
            "/rss" => answer("application/rss+xml", b"<rss version=\"2.0\"><channel><title>N</title><item><title>I</title><link>https://x.example.com/1</link>
                <description>&lt;p&gt;Text&lt;/p&gt;&lt;img src=\"https://x.example.com/1.png\"&gt;</description></item></channel></rss>"),
            // The header is wrong on purpose.
            "/a.png" | "/same.png" => answer("text/plain", PNG),
            "/b.jpg" => answer("image/png", JPEG),
            "/c.svg?x=1&y=2" => answer("image/svg+xml", SVG.as_bytes()),
            "/text.png" => answer("image/png", b"<html>Please sign in</html>"),
            // No size in the header.
            "/large.png" => [b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n", PNG, &vec![0; images::MAX_IMAGE]].concat(),
            p if p.starts_with("/n") => answer("image/png", &[PNG, p.as_bytes()].concat()),
            p if p.starts_with("/heavy") => answer("image/png", &[PNG, p.as_bytes(), &vec![0; 9 * 1024 * 1024]].concat()),
            _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        }
    })
    .await;
    let s = TestServer::new(TestDb::new().await);
    let token = s.session(&s.db.user("a").await).await;
    Setup { s, token, site: format!("http://127.0.0.1:{port}"), heads }
}

const WAITING: &str = "SELECT count(*) FROM jobs WHERE status IN ('queued', 'running')";
const IMAGE_JOBS: &str = "SELECT count(*) FROM jobs WHERE kind = 'fetch_images'";

impl Setup {
    /// Runs the worker until no job is left.
    async fn work(&self) {
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let worker = tokio::spawn(jobs::run_worker(self.s.state.clone(), jobs::Config::from_env(), stopped));
        for _ in 0..600 {
            if self.s.db.count(WAITING).await == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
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

    async fn save(&self, token: &str, path: &str) -> String {
        let (status, v) = self.s.json(Some(token), "POST", "/api/documents", json!({ "url": format!("{}{path}", self.site) })).await;
        assert_eq!(status, 200, "{v}");
        v["id"].as_str().unwrap().to_string()
    }

    /// The status and the note of the newest image job of a document.
    async fn job(&self, doc: &str) -> Option<(String, Option<String>)> {
        sqlx::query_as("SELECT status, error FROM jobs WHERE doc_id = $1 AND kind = 'fetch_images' ORDER BY id DESC LIMIT 1")
            .bind(doc)
            .fetch_optional(&self.s.db.pool)
            .await
            .unwrap()
    }

    fn asked(&self, path: &str) -> usize {
        self.heads.lock().unwrap().iter().filter(|h| h.starts_with(&format!("GET {path} "))).count()
    }

    fn files(&self) -> Vec<PathBuf> {
        let list = |dir: PathBuf| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
        list(self.s.state.data_dir.join("blobs")).into_iter().flat_map(list).collect()
    }

    /// The bytes and the headers of a stored image.
    async fn image(&self, token: &str, doc: &str, hash: &str) -> (u16, axum::http::HeaderMap, Vec<u8>) {
        let req = axum::http::Request::get(format!("/api/documents/{doc}/images/{hash}")).header("authorization", format!("Bearer {token}"));
        let app = crate::api::routes(&self.s.state).0.with_state(self.s.state.clone());
        let res = tower::ServiceExt::oneshot(app, req.body(axum::body::Body::empty()).unwrap()).await.unwrap();
        let (status, headers) = (res.status().as_u16(), res.headers().clone());
        (status, headers, axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec())
    }

    /// A feed item with an image, in the Feed.
    async fn item(&self, id: &str) {
        sqlx::query(
            "INSERT INTO documents (user_id, id, title, category, location, content_html, saved_at, updated_at)
             VALUES ('a', $1, $1, 'rss', 'feed', '<p>x</p><img src=\"' || $2 || '/a.png\">', now(), now())",
        )
        .bind(id)
        .bind(&self.site)
        .execute(&self.s.db.pool)
        .await
        .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_images_of_a_saved_page() {
    let t = setup().await;
    let id = t.save(&t.token, "/page").await;
    t.work().await;
    assert_eq!(t.job(&id).await, Some(("done".into(), Some("4 of 8 images stored".into()))));
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'fetch_images' AND priority = 2 AND attempts = 1").await, 1);

    let doc = t.call("GET", &format!("/api/documents/{id}"), json!(null)).await;
    assert_eq!((&doc["status"], &doc["error"]), (&json!("ready"), &json!(null)));
    // The HTML still has the addresses of the site, and the list has them in the same form.
    let html = doc["content_html"].as_str().unwrap();
    let images = doc["images"].as_array().unwrap();
    let mut urls: Vec<&str> = images.iter().map(|i| i["url"].as_str().unwrap()).collect();
    urls.sort();
    assert_eq!(urls, ["/a.png", "/b.jpg", "/c.svg?x=1&y=2", "/same.png"].map(|p| format!("{}{p}", t.site)));
    assert!(urls.iter().all(|u| html.contains(&u.replace('&', "&amp;"))), "{html}");
    let hash = |path: &str| images.iter().find(|i| i["url"].as_str().unwrap().ends_with(path)).unwrap()["hash"].as_str().unwrap().to_string();
    // The same bytes under two addresses are one file.
    assert_eq!(hash("/a.png"), hash("/same.png"));
    assert_eq!((t.files().len(), t.s.db.count("SELECT count(*) FROM blobs").await), (3, 3));
    // Lists do not have the images.
    assert!(t.call("GET", "/api/documents", json!(null)).await[0].get("images").is_none());

    for (path, kind, bytes) in [("/a.png", "image/png", PNG), ("/b.jpg", "image/jpeg", JPEG), ("y=2", "image/svg+xml", SVG.as_bytes())] {
        let (status, headers, body) = t.image(&t.token, &id, &hash(path)).await;
        assert_eq!((status, body.as_slice()), (200, bytes));
        for (name, value) in [
            ("content-type", kind),
            ("x-content-type-options", "nosniff"),
            ("content-security-policy", "default-src 'none'; style-src 'unsafe-inline'; sandbox"),
            ("cache-control", "private, max-age=31536000, immutable"),
        ] {
            assert_eq!(headers[name], value, "{path}");
        }
    }
    assert_eq!(t.image(&t.token, &id, &"0".repeat(64)).await.0, 404);
    assert_eq!(t.image(&t.token, &id, "x").await.0, 404);

    // The site knows from which page the request comes. Nothing else than `src` is fetched, and each address once.
    let heads = t.heads.lock().unwrap().clone();
    let head = heads.iter().find(|h| h.starts_with("GET /a.png ")).unwrap().to_lowercase();
    assert!(head.contains(&format!("referer: {}/page\r\n", t.site)), "{head}");
    assert_eq!((t.asked("/a.png"), t.asked("/no.webp"), t.asked("/missing.png")), (1, 0, 1));

    // In the Trash the images are still there, like the file of a PDF.
    t.call("DELETE", &format!("/api/documents/{id}"), json!(null)).await;
    assert_eq!(t.image(&t.token, &id, &hash("/a.png")).await.0, 200);
}

/// The job runs again and fetches only what is not there.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_run_fetches_only_what_is_missing() {
    let t = setup().await;
    let id = t.save(&t.token, "/page").await;
    t.work().await;
    sqlx::query("DELETE FROM document_images WHERE url LIKE '%/b.jpg'").execute(&t.s.db.pool).await.unwrap();
    jobs::enqueue(&mut t.s.db.pool.acquire().await.unwrap(), &UserId::from("a"), jobs::FETCH_IMAGES, &id, None, chrono::Utc::now()).await.unwrap();
    t.work().await;
    assert_eq!(t.job(&id).await.unwrap().1.as_deref(), Some("4 of 8 images stored"));
    assert_eq!((t.asked("/a.png"), t.asked("/same.png"), t.asked("/b.jpg"), t.asked("/page")), (1, 1, 2, 1));
    assert_eq!((t.s.db.count("SELECT count(*) FROM document_images").await, t.files().len()), (4, 3));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_limits_of_one_document() {
    let t = setup().await;
    let (many, plain, heavy) = (t.save(&t.token, "/many").await, t.save(&t.token, "/plain").await, t.save(&t.token, "/heavy").await);
    t.work().await;
    assert_eq!(t.job(&many).await, Some(("done".into(), Some("60 of 65 images stored".into()))));
    assert_eq!((t.asked("/n59.png"), t.asked("/n60.png")), (1, 0));
    // 6 images of 9 MB, not 7.
    assert_eq!(t.job(&heavy).await, Some(("done".into(), Some("6 of 8 images stored".into()))));
    // A page without images gets no job.
    assert_eq!(t.job(&plain).await, None);
}

/// Two users save the same page. The files are there once, and each user reads them through their own document only.
#[tokio::test(flavor = "multi_thread")]
async fn users_share_the_files_but_not_the_access() {
    let t = setup().await;
    let b = t.s.session(&t.s.db.user("b").await).await;
    let (one, two) = (t.save(&t.token, "/page").await, t.save(&b, "/page").await);
    t.work().await;
    assert_eq!((t.s.db.count("SELECT count(*) FROM document_images").await, t.files().len()), (8, 3));
    let hash: String = sqlx::query_scalar("SELECT hash FROM document_images WHERE doc_id = $1 LIMIT 1").bind(&one).fetch_one(&t.s.db.pool).await.unwrap();
    for (token, own, other) in [(&t.token, &one, &two), (&b, &two, &one)] {
        assert_eq!(t.image(token, own, &hash).await.0, 200);
        assert_eq!(t.image(token, other, &hash).await.0, 404);
    }
    // The database refuses an image that is in the document of someone else.
    let e = sqlx::query("UPDATE document_images SET user_id = 'b' WHERE doc_id = $1").bind(&one).execute(&t.s.db.pool).await.unwrap_err();
    assert!(e.as_database_error().unwrap().is_foreign_key_violation());

    // The files stay until the last document is gone, and then until they are old enough.
    let old = || t.s.db.run("UPDATE blobs SET created_at = now() - interval '61 minutes'");
    t.call("DELETE", &format!("/api/documents/{one}?permanent=true"), json!(null)).await;
    old().await;
    assert_eq!((blobs::sweep(&t.s.state).await.unwrap(), t.files().len()), (0, 3));
    assert_eq!(t.image(&b, &two, &hash).await.0, 200);
    assert_eq!(t.s.send(Some(&b), "DELETE", &format!("/api/documents/{two}"), Send::Nothing).await.0, 200);
    assert_eq!(t.s.send(Some(&b), "POST", "/api/trash/empty", Send::Nothing).await.0, 200);
    assert_eq!(t.s.db.count("SELECT count(*) FROM document_images").await, 0);
    t.s.db.run("UPDATE blobs SET created_at = now() - interval '50 minutes'").await;
    assert_eq!((blobs::sweep(&t.s.state).await.unwrap(), t.files().len()), (0, 3));
    old().await;
    assert_eq!((blobs::sweep(&t.s.state).await.unwrap(), t.files().len()), (3, 0));
    assert_eq!(t.s.db.count("SELECT count(*) FROM blobs").await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_images_of_a_deleted_user_go() {
    let t = setup().await;
    let admin = t.s.session(&t.s.db.user("admin").await).await;
    t.s.db.run("UPDATE users SET role = 'admin' WHERE id = 'admin'").await;
    t.save(&t.token, "/page").await;
    t.work().await;
    assert_eq!(t.s.send(Some(&admin), "DELETE", "/api/admin/users/a", Send::Nothing).await.0, 200);
    assert_eq!((t.s.db.count("SELECT count(*) FROM document_images").await, t.files().len()), (0, 3));
    t.s.db.run("UPDATE blobs SET created_at = now() - interval '61 minutes'").await;
    blobs::sweep(&t.s.state).await.unwrap();
    assert!(t.files().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn feed_items_get_their_images_in_the_library() {
    let t = setup().await;
    // From a real feed: nothing is copied while the items are in the Feed.
    t.call("POST", "/api/feeds", json!({ "url": format!("{}/rss", t.site) })).await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE location = 'feed' AND content_html LIKE '%<img %'").await, 1);
    for id in ["one", "two", "three"] {
        t.item(id).await;
    }
    t.call("PATCH", "/api/documents/one", json!({ "seen": true, "title": "One" })).await;
    t.call("PATCH", "/api/documents/one", json!({ "location": "feed" })).await;
    assert_eq!(t.s.db.count(IMAGE_JOBS).await, 0);

    t.call("PATCH", "/api/documents/one", json!({ "location": "later" })).await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'fetch_images' AND doc_id = 'one' AND priority = 2 AND user_id = 'a'").await, 1);
    // Back and forth does not make a second job, neither before it runs nor after.
    for to in ["feed", "inbox"] {
        t.call("PATCH", "/api/documents/one", json!({ "location": to })).await;
    }
    t.work().await;
    for to in ["feed", "inbox", "later"] {
        t.call("PATCH", "/api/documents/one", json!({ "location": to })).await;
    }
    assert_eq!(t.s.db.count(IMAGE_JOBS).await, 1);
    assert_eq!(t.call("GET", "/api/documents/one", json!(null)).await["images"].as_array().unwrap().len(), 1);

    // Many at once. The item of the real feed goes too: its site does not exist, so it is taken out of the way first.
    t.s.db.run("DELETE FROM documents WHERE feed_id IS NOT NULL").await;
    t.call("PATCH", "/api/documents/one", json!({ "location": "feed" })).await;
    assert_eq!(t.call("POST", "/api/documents/bulk-move", json!({ "from": "feed", "to": "archive" })).await["moved"], 3);
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'fetch_images' AND doc_id IN ('two', 'three') AND priority = 12").await, 2);
    assert_eq!(t.s.db.count(IMAGE_JOBS).await, 3);
    t.work().await;
    assert_eq!(t.job("two").await, Some(("done".into(), Some("1 of 1 images stored".into()))));
    // An article from before there were copies does not get them when it moves inside the library.
    t.item("old").await;
    t.s.db.run("UPDATE documents SET location = 'inbox', category = 'article' WHERE id = 'old'").await;
    t.call("PATCH", "/api/documents/old", json!({ "location": "archive" })).await;
    assert_eq!(t.s.db.count(IMAGE_JOBS).await, 3);
}

/// A page that is saved into the Feed, and one that is in the Trash when the job runs.
#[tokio::test(flavor = "multi_thread")]
async fn places_that_have_to_wait() {
    let t = setup().await;
    let feed = t.call("POST", "/api/documents", json!({ "url": format!("{}/page", t.site), "location": "feed" })).await["id"].as_str().unwrap().to_string();
    t.work().await;
    assert_eq!(t.s.db.count(IMAGE_JOBS).await, 0);
    t.call("PATCH", &format!("/api/documents/{feed}"), json!({ "location": "inbox" })).await;
    t.call("DELETE", &format!("/api/documents/{feed}"), json!(null)).await;
    t.work().await;
    assert_eq!(t.job(&feed).await, Some(("done".into(), Some(images::DELETED.into()))));
    assert_eq!(t.asked("/a.png"), 0);
    for _ in 0..2 {
        t.call("POST", &format!("/api/documents/{feed}/restore"), json!(null)).await;
        t.work().await;
        assert_eq!(t.job(&feed).await.unwrap().1.as_deref(), Some("4 of 8 images stored"));
        t.call("DELETE", &format!("/api/documents/{feed}"), json!(null)).await;
    }
    assert_eq!((t.s.db.count(IMAGE_JOBS).await, t.asked("/a.png")), (2, 1));
}

/// Nothing that goes wrong with the images touches the article.
#[tokio::test(flavor = "multi_thread")]
async fn a_failure_leaves_the_article_as_it_is() {
    let t = setup().await;
    let id = t.save(&t.token, "/page").await;
    // The folder cannot be made: a file is in its place.
    std::fs::write(t.s.state.data_dir.join("blobs"), "x").unwrap();
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(jobs::run_worker(t.s.state.clone(), jobs::Config::from_env(), stopped));
    for _ in 0..200 {
        // The waits between the attempts are not part of this test.
        t.s.db.run("UPDATE jobs SET run_after = now() WHERE status = 'queued'").await;
        t.s.state.jobs.notify_one();
        if t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'fetch_images' AND status = 'failed'").await == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop.send(true).unwrap();
    worker.await.unwrap();
    let (status, note) = t.job(&id).await.unwrap();
    assert!(status == "failed" && note.as_deref().unwrap().starts_with("Margin could not store the images"), "{status} {note:?}");
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE status = 'ready' AND error IS NULL").await, 1);
    // No row without its file.
    assert_eq!(t.s.db.count("SELECT count(*) FROM blobs").await, 0);
}

/// An address that is longer than an index allows.
#[tokio::test(flavor = "multi_thread")]
async fn a_very_long_address() {
    let t = setup().await;
    let long: String = (0..150).map(|_| uuid::Uuid::new_v4().simple().to_string()).collect();
    t.item("long").await;
    sqlx::query("UPDATE documents SET location = 'inbox', content_html = '<img src=\"' || $1 || '/n' || $2 || '\">' WHERE id = 'long'").bind(&t.site).bind(&long).execute(&t.s.db.pool).await.unwrap();
    jobs::enqueue(&mut t.s.db.pool.acquire().await.unwrap(), &UserId::from("a"), jobs::FETCH_IMAGES, "long", None, chrono::Utc::now()).await.unwrap();
    t.work().await;
    assert_eq!(t.job("long").await.unwrap().1.as_deref(), Some("1 of 1 images stored"));
}

/// One document for each rule. Only those with `yes` in their id are from before there were copies and can get them.
#[tokio::test(flavor = "multi_thread")]
async fn the_images_of_a_whole_library() {
    let t = setup().await;
    let b = t.s.session(&t.s.db.user("b").await).await;
    let all = [
        "yes-article", "yes-from-feed", "yes-archive", "in-feed", "in-trash", "a-pdf", "processing", "failed", "no-image", "has-copy", "job-done", "job-failed",
        "job-waits", "of-b",
    ];
    for id in all {
        t.item(id).await;
    }
    t.s.db.run("UPDATE documents SET location = 'later' WHERE id != 'in-feed'").await;
    t.s.db.run("UPDATE documents SET category = 'article' WHERE id NOT IN ('in-feed', 'yes-from-feed')").await;
    blobs::put(&t.s.state, PNG.to_vec(), "image/png").await.unwrap();
    for sql in [
        "UPDATE documents SET location = 'archive' WHERE id = 'yes-archive'",
        "UPDATE documents SET deleted_at = now() WHERE id = 'in-trash'",
        "UPDATE documents SET category = 'pdf' WHERE id = 'a-pdf'",
        "UPDATE documents SET status = id WHERE id IN ('processing', 'failed')",
        "UPDATE documents SET content_html = '<p>an img</p>' WHERE id = 'no-image'",
        "UPDATE documents SET user_id = 'b' WHERE id = 'of-b'",
        "INSERT INTO document_images (user_id, doc_id, url, hash) SELECT 'a', 'has-copy', 'https://x.example.com/1.png', hash FROM blobs",
        "INSERT INTO jobs (user_id, kind, doc_id, status, run_after, created_at, finished_at)
         SELECT 'a', 'fetch_images', 'job-' || s, s, now(), now(), now() FROM unnest(ARRAY['done', 'failed']) s",
        "INSERT INTO jobs (user_id, kind, doc_id, run_after, created_at) VALUES ('a', 'fetch_images', 'job-waits', now(), now())",
        // A different job of a document does not count.
        "INSERT INTO jobs (user_id, kind, doc_id, status, run_after, created_at) VALUES ('a', 'fetch_article', 'yes-article', 'done', now(), now())",
    ] {
        t.s.db.run(sql).await;
    }

    let path = "/api/images/missing";
    assert_eq!(t.call("GET", path, json!(null)).await, json!({ "documents": 3, "running": 1 }));
    assert_eq!(t.s.json(Some(&b), "GET", path, json!(null)).await, (200, json!({ "documents": 1, "running": 0 })));
    assert_eq!(t.s.db.count(IMAGE_JOBS).await, 3);

    // Two at the same time do not add a job twice.
    let (one, two) = tokio::join!(t.call("POST", path, json!(null)), t.call("POST", path, json!(null)));
    let mut queued = [one["queued"].as_i64().unwrap(), two["queued"].as_i64().unwrap()];
    queued.sort();
    assert_eq!(queued, [0, 3]);
    assert_eq!(t.call("POST", path, json!(null)).await, json!({ "queued": 0 }));
    let new: Vec<(String, String, i64)> =
        sqlx::query_as("SELECT doc_id, user_id, priority FROM jobs WHERE kind = 'fetch_images' AND priority != 0 ORDER BY doc_id").fetch_all(&t.s.db.pool).await.unwrap();
    assert_eq!(new, ["yes-archive", "yes-article", "yes-from-feed"].map(|d| (d.into(), "a".into(), jobs::PRIORITY_IMAGES_LOW)));
    assert_eq!(t.call("GET", path, json!(null)).await, json!({ "documents": 0, "running": 4 }));
    assert_eq!(t.s.json(Some(&b), "GET", path, json!(null)).await.1, json!({ "documents": 1, "running": 0 }));

    t.work().await;
    assert_eq!(t.call("GET", path, json!(null)).await, json!({ "documents": 0, "running": 0 }));
    assert_eq!(t.call("POST", path, json!(null)).await, json!({ "queued": 0 }));
    for id in ["yes-archive", "yes-article", "yes-from-feed"] {
        assert_eq!(t.job(id).await, Some(("done".into(), Some("1 of 1 images stored".into()))));
    }
    // Those three, the one that waited, and the one that had a copy.
    assert_eq!(t.s.db.count("SELECT count(*) FROM document_images WHERE user_id = 'a'").await, 5);
    // Out of the Trash, a document counts too.
    t.call("POST", "/api/documents/in-trash/restore", json!(null)).await;
    assert_eq!(t.call("GET", path, json!(null)).await, json!({ "documents": 1, "running": 0 }));
}

/// Everything that is known of one document: `from_token`, the cover, and the addresses that have a copy.
type Known = (bool, Option<String>, Vec<String>);

/// The page `/post` of this host has four images. Two are of its site, one is of another site, and one is of its site and redirects to
/// the other. Its cover is on the other site.
const POST: &str = "http://www.page.test/post";
const OWN: [&str; 2] = ["http://img.page.test/b.jpg", "http://www.page.test/a.png"];
const FAR: [&str; 2] = ["http://other.test/far.png", "http://www.page.test/away.png"];

fn post(cover: &str) -> String {
    let images: String = [OWN[1], OWN[0], FAR[0], FAR[1]].iter().map(|src| format!("<img src=\"{src}\">")).collect();
    let words = "Words of the page. ".repeat(60);
    format!("<html><head><title>T</title><meta property=\"og:image\" content=\"{cover}\"></head><body><article><p>{words}</p>{images}<p>{words}</p></article></body></html>")
}

const OTHER_COVER: &str = "http://other.test/cover.png";

/// The site of the page, and another one. The list has the head of each request that the other one got.
async fn two_sites() -> (Setup, String, Arc<Mutex<Vec<String>>>) {
    let mut t = setup().await;
    let heads = t.heads.clone();
    let own = net::tests::raw_site(move |head| {
        heads.lock().unwrap().push(head.to_string());
        match head.split_whitespace().nth(1).unwrap() {
            "/post" => answer("text/html", post(OTHER_COVER).as_bytes()),
            "/a.png" => answer("image/png", PNG),
            "/b.jpg" => answer("image/jpeg", JPEG),
            "/away.png" => b"HTTP/1.1 302 Found\r\nLocation: http://other.test/away.png\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        }
    })
    .await;
    let asked = Arc::new(Mutex::new(vec![]));
    let log = asked.clone();
    let other = net::tests::raw_site(move |head| {
        log.lock().unwrap().push(head.to_string());
        answer("image/png", &[PNG, head.as_bytes()].concat())
    })
    .await;
    t.s.state.http = net::tests::with_public_names(vec![("www.page.test", own), ("img.page.test", own), ("other.test", other)]);
    let made = t.call("POST", "/api/account/tokens", json!({ "name": "Phone" })).await;
    let phone = made["token"].as_str().unwrap().to_string();
    (t, phone, asked)
}

impl Setup {
    async fn send_page(&self, token: &str, url: &str, html: &str) {
        let (status, v) = self.s.json(Some(token), "POST", "/api/documents/html", json!({ "url": url, "html": html })).await;
        assert_eq!(status, 200, "{v}");
    }

    async fn known(&self) -> Known {
        sqlx::query_as("SELECT from_token, image_url, ARRAY(SELECT i.url FROM document_images i WHERE i.doc_id = d.id ORDER BY i.url COLLATE \"C\") FROM documents d")
            .fetch_one(&self.s.db.pool)
            .await
            .unwrap()
    }

    /// The stored page still has all its images, with or without a copy.
    async fn has_every_image(&self) {
        let html: String = sqlx::query_scalar("SELECT content_html FROM documents").fetch_one(&self.s.db.pool).await.unwrap();
        assert_eq!(addresses(&html), [OWN[1], OWN[0], FAR[0], FAR[1]]);
    }
}

fn copies(of: &[&str]) -> Vec<String> {
    let mut all: Vec<String> = of.iter().map(|a| a.to_string()).collect();
    all.sort();
    all
}

/// Whoever has a token must not learn from a server of their own if an address was in the library.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_from_a_token_makes_no_request_to_another_site() {
    let (t, phone, asked) = two_sites().await;
    let quiet = || asked.lock().unwrap().is_empty();

    // A new address.
    t.send_page(&phone, POST, &post(OTHER_COVER)).await;
    t.work().await;
    let from_token: Known = (true, None, copies(&OWN));
    assert_eq!(t.known().await, from_token);
    assert!(quiet(), "a new address");
    assert_eq!(t.asked("/away.png"), 1, "the redirect was seen, and not followed");
    t.has_every_image().await;

    // One that is in the library: the images are not even asked for on the site of the page.
    t.heads.lock().unwrap().clear();
    t.send_page(&phone, POST, &post(OTHER_COVER)).await;
    t.work().await;
    assert!(quiet() && t.heads.lock().unwrap().is_empty(), "an address that is there");

    // Later sweeps: the images of the whole library, and a restore from the Trash whose job came by in between.
    t.s.db.run("DELETE FROM document_images").await;
    t.s.db.run("DELETE FROM jobs").await;
    assert_eq!(t.call("POST", "/api/images/missing", json!(null)).await["queued"], 1);
    t.work().await;
    assert_eq!(t.known().await, from_token);
    assert!(quiet(), "the images of the whole library");
    let id: String = sqlx::query_scalar("SELECT id FROM documents").fetch_one(&t.s.db.pool).await.unwrap();
    t.s.db.run("DELETE FROM document_images").await;
    t.s.db.run("DELETE FROM jobs").await;
    assert_eq!(t.call("POST", "/api/images/missing", json!(null)).await["queued"], 1);
    t.call("DELETE", &format!("/api/documents/{id}"), json!(null)).await;
    t.work().await;
    t.call("POST", &format!("/api/documents/{id}/restore"), json!(null)).await;
    t.work().await;
    assert_eq!(t.known().await, from_token);
    assert!(quiet(), "a restore from the Trash");

    // One that failed. Its cover from before goes too, but one that the user chose stays.
    for (edited, cover) in [("{}", None), ("{image_url}", Some("http://old.test/mine.png".to_string()))] {
        t.s.db.run("DELETE FROM documents").await;
        t.s.json(Some(&t.token), "POST", "/api/documents", json!({ "url": POST })).await;
        t.s.db.run("DELETE FROM jobs").await;
        let sql = "UPDATE documents SET status = 'failed', error = 'x', image_url = 'http://old.test/mine.png', edited_fields = $1::text[]";
        sqlx::query(sql).bind(edited).execute(&t.s.db.pool).await.unwrap();
        t.send_page(&phone, POST, &post(OTHER_COVER)).await;
        t.work().await;
        assert_eq!(t.known().await, (true, cover, copies(&OWN)));
        assert!(quiet(), "an address that failed");
        t.has_every_image().await;
    }
}

/// The images that are left out do not use up the number of images that a document can have.
#[tokio::test(flavor = "multi_thread")]
async fn images_of_other_sites_take_no_place() {
    let (t, phone, asked) = two_sites().await;
    let far: String = (0..images::MAX_IMAGES).map(|i| format!("<img src=\"http://other.test/{i}.png\">")).collect();
    let words = "Words of the page. ".repeat(60);
    let html = format!("<html><head><title>T</title></head><body><article><p>{words}</p>{far}<img src=\"{}\"><p>{words}</p></article></body></html>", OWN[1]);
    t.send_page(&phone, POST, &html).await;
    t.work().await;
    let stored: String = sqlx::query_scalar("SELECT content_html FROM documents").fetch_one(&t.s.db.pool).await.unwrap();
    assert_eq!(addresses(&stored).iter().position(|a| a == OWN[1]), Some(images::MAX_IMAGES), "it is after all the others");
    assert_eq!(t.known().await, (true, None, copies(&OWN[1..])));
    assert!(asked.lock().unwrap().is_empty());
}

/// The rule is only for tokens, and only for the text that a token sent.
#[tokio::test(flavor = "multi_thread")]
async fn every_other_page_gets_all_its_images() {
    let (t, phone, asked) = two_sites().await;
    let all = [OWN, FAR].concat();
    t.send_page(&t.token, POST, &post(OTHER_COVER)).await;
    t.work().await;
    assert_eq!(t.known().await, (false, Some(OTHER_COVER.into()), copies(&all)));
    assert_eq!(asked.lock().unwrap().len(), 2);
    t.has_every_image().await;

    // A cover of the site of the page stays with a token too.
    t.s.db.run("DELETE FROM documents").await;
    asked.lock().unwrap().clear();
    t.send_page(&phone, POST, &post("http://img.page.test/cover.png")).await;
    t.work().await;
    assert_eq!(t.known().await, (true, Some("http://img.page.test/cover.png".into()), copies(&OWN)));
    assert!(asked.lock().unwrap().is_empty());

    // The user tries again, and the server reads the page itself. The job of the images from before does not count.
    t.s.db.run("UPDATE documents SET status = 'failed', error = 'x'").await;
    let id: String = sqlx::query_scalar("SELECT id FROM documents").fetch_one(&t.s.db.pool).await.unwrap();
    t.call("POST", &format!("/api/documents/{id}/retry"), json!(null)).await;
    t.work().await;
    assert_eq!(t.known().await, (false, Some(OTHER_COVER.into()), copies(&all)));
    assert_eq!(asked.lock().unwrap().len(), 2);
}

/// Text that looks like the bytes of a PDF makes each start of the server ask the site, but not if a token sent it.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_from_a_token_is_never_fetched_again_as_a_pdf() {
    let (t, phone, _) = two_sites().await;
    let words = "Words of the page. ".repeat(60);
    let html = format!("<html><head><title>T</title></head><body><article><p>%PDF-1.7 {words}</p><p>{words}</p></article></body></html>");
    for (token, queued) in [(&t.token, 1), (&phone, 0)] {
        t.s.db.run("DELETE FROM documents").await;
        t.send_page(token, POST, &html).await;
        t.work().await;
        assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE status = 'ready'").await, 1);
        assert_eq!(jobs::enqueue_pdfs_as_text(&t.s.state, chrono::Utc::now()).await.unwrap(), queued);
    }
}

/// A page of an archive that a token sent: its images come from the archive, also after the document has the address of the original,
/// and no other site hears of it. Not the one of the original either.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_of_an_archive_from_a_token() {
    let (mut t, phone, asked) = two_sites().await;
    let heads = t.heads.clone();
    let own = net::tests::raw_site(move |head| {
        heads.lock().unwrap().push(head.to_string());
        if head.contains("away") { b"HTTP/1.1 302 Found\r\nLocation: http://other.test/away.png\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec() } else { answer("image/png", PNG) }
    })
    .await;
    let other = net::tests::raw_site({
        let log = asked.clone();
        move |head| {
            log.lock().unwrap().push(head.to_string());
            answer("image/png", PNG)
        }
    })
    .await;
    t.s.state.http = net::tests::with_public_names(vec![("archive.ph", own), ("x1.archive.ph", own), ("other.test", other), ("evil.test", other)]);
    let words = "Words of the page. ".repeat(60);
    let images = "<img src=\"/k/1.png\"><img src=\"http://archive.ph/k/2.png\"><img src=\"/k/away.png\"><img src=\"http://other.test/3.png\"><img src=\"http://evil.test/4.png\">";
    let html = |base: &str, original: &str| {
        format!("<html><head><title>T</title><base href=\"{base}\"><link rel=\"canonical\" href=\"http://archive.ph/2021/{original}\"><meta property=\"og:image\" content=\"http://evil.test/cover.png\"></head>
            <body><div id=\"CONTENT\"><article><p>{words}</p>{images}<p>{words}</p></article></div></body></html>")
    };
    // The original is on the other site, which must hear nothing.
    for (base, host) in [("//x1.archive.ph", "x1.archive.ph"), ("http://evil.test/", "archive.ph")] {
        t.s.db.run("DELETE FROM documents").await;
        t.heads.lock().unwrap().clear();
        t.send_page(&phone, "http://archive.ph/k", &html(base, "http://other.test/post")).await;
        t.work().await;
        let known: Known = (true, None, copies(&["http://archive.ph/k/2.png", &format!("http://{host}/k/1.png")]));
        assert_eq!(t.known().await, known, "{base}");
        let addresses: (String, String) = sqlx::query_as("SELECT url, read_from FROM documents").fetch_one(&t.s.db.pool).await.unwrap();
        assert_eq!(addresses, ("http://other.test/post".to_string(), "http://archive.ph/k".to_string()));
        assert!(asked.lock().unwrap().is_empty(), "{base}");
        // The archive hears its own address, and not that of the original.
        let referers: Vec<String> = t.heads.lock().unwrap().iter().filter_map(|h| h.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("referer: ").map(String::from))).collect();
        assert!(referers.len() == 3 && referers.iter().all(|r| r.starts_with("http://archive.ph/")), "{referers:?}");

        // Later sweeps follow the same rule. `/2.png` of the archive is there again, and nothing else is asked for.
        t.s.db.run("DELETE FROM document_images").await;
        t.s.db.run("DELETE FROM jobs").await;
        assert_eq!(t.call("POST", "/api/images/missing", json!(null)).await["queued"], 1);
        t.work().await;
        assert_eq!(t.known().await, known, "{base}");
        assert!(asked.lock().unwrap().is_empty(), "{base}");
    }

    // The requests do not say if the original was in the library, although the copy has another address then.
    let mut all = vec![];
    for there in [false, true] {
        t.s.db.run("DELETE FROM documents").await;
        t.heads.lock().unwrap().clear();
        if there {
            t.s.db.run(
                "INSERT INTO documents (user_id, id, url, url_key, title, category, location, content_html, status, saved_at, updated_at)
                 VALUES ('a', 'mine', 'http://other.test/post', 'http://other.test/post', 'Mine', 'article', 'later', '<p>x</p>', 'ready', now(), now())",
            )
            .await;
        }
        t.send_page(&phone, "http://archive.ph/k", &html("//x1.archive.ph", "http://other.test/post")).await;
        t.work().await;
        let url: String = sqlx::query_scalar("SELECT url FROM documents WHERE id != 'mine'").fetch_one(&t.s.db.pool).await.unwrap();
        assert_eq!(url, if there { "http://archive.ph/k" } else { "http://other.test/post" });
        let mut heads = t.heads.lock().unwrap().clone();
        heads.sort();
        assert!(asked.lock().unwrap().is_empty());
        all.push(heads);
    }
    assert_eq!((all[0].len(), &all[0]), (3, &all[1]));

    // A session has no such rule.
    t.s.db.run("DELETE FROM documents").await;
    t.send_page(&t.token, "http://archive.ph/k", &html("//x1.archive.ph", "http://other.test/post")).await;
    t.work().await;
    let (from_token, cover, stored) = t.known().await;
    assert_eq!((from_token, cover, stored.len()), (false, None, 5));
}
