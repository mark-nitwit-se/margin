//! Links that go to a PDF, and content that is no page: nothing of it becomes the text of an article.

use crate::testdb::{Send, TestDb, TestServer};
use crate::{blobs, db, fetch, jobs, net};
use serde_json::{json, Value};
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Not text, and with its end.
const PDF: &[u8] = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n\x00\xff not a complete file\n%%EOF\n";
const WAITING: &str = "SELECT count(*) FROM jobs WHERE status IN ('queued', 'running')";

struct Setup {
    s: TestServer,
    token: String,
    site: String,
    asked: Arc<Mutex<Vec<String>>>,
}

fn answer(kind: &str, body: &[u8]) -> Vec<u8> {
    [format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes(), body]
        .concat()
}

async fn setup() -> Setup {
    let asked = Arc::new(Mutex::new(vec![]));
    let log = asked.clone();
    let port = net::tests::raw_site(move |head| {
        let path = head.split_whitespace().nth(1).unwrap().to_string();
        log.lock().unwrap().push(path.clone());
        let html = format!(
            "<html><head><title>A page</title></head><body><article><p>{}</p></article></body></html>",
            "Words of the page. ".repeat(60)
        );
        match path.as_str() {
            p if p.starts_with("/files/") => answer("application/pdf", PDF),
            "/wrong-type.html" => answer("text/html; charset=utf-8", PDF),
            "/no-type" => [b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n", PDF].concat(),
            "/late-start.pdf" => answer("Application/PDF", &[b"junk before it\n", PDF].concat()),
            "/moved" => b"HTTP/1.1 302 Found\r\nLocation: /files/new.pdf\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            "/refresh" => answer("text/html", b"<meta http-equiv=\"refresh\" content=\"0; url=/files/new.pdf\">"),
            // A page with the type of a PDF.
            "/login.pdf" => answer("application/pdf", html.as_bytes()),
            "/page" => answer("text/html", html.as_bytes()),
            "/old.txt" => answer(
                "text/plain",
                format!("The harbour log.\x0c\n\nPage 2\x08 begins here.\n\n{}", "Words of the log. ".repeat(60)).as_bytes(),
            ),
            "/image" => answer("text/html", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"),
            "/zip" => answer("application/zip", b"PK\x03\x04\x14\0\0\0"),
            "/huge.pdf" => {
                [format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", fetch::MAX_PDF + 1).as_bytes(), PDF, &[0; 9000]].concat()
            }
            // It ends before it is complete.
            "/cut.pdf" => [
                format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", PDF.len() + 9009).as_bytes(),
                PDF,
                &[0; 9000],
            ]
            .concat(),
            "/huge" => answer("text/html", "<p>x</p>".repeat(3 * 1024 * 1024).as_bytes()),
            "/busy" => b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        }
    })
    .await;
    let s = TestServer::new(TestDb::new().await);
    let token = s.session(&s.db.user("a").await).await;
    Setup { s, token, site: format!("http://127.0.0.1:{port}"), asked }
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

    async fn save(&self, path: &str) -> String {
        self.call("POST", "/api/documents", json!({ "url": format!("{}{path}", self.site) })).await["id"].as_str().unwrap().to_string()
    }

    async fn doc(&self, id: &str) -> Value {
        self.call("GET", &format!("/api/documents/{id}"), json!(null)).await
    }

    /// The document is a PDF with exactly these bytes.
    async fn is_pdf(&self, id: &str, bytes: &[u8]) -> Value {
        let doc = self.doc(id).await;
        assert_eq!(
            (&doc["category"], &doc["status"], &doc["error"], &doc["content_html"]),
            (&json!("pdf"), &json!("ready"), &json!(null), &json!("")),
            "{doc}"
        );
        let (hash, size, kind): (String, i64, String) = sqlx::query_as(
            "SELECT b.hash, d.file_size, b.media_type FROM documents d JOIN blobs b ON b.hash = d.file_hash WHERE d.id = $1",
        )
        .bind(id)
        .fetch_one(&self.s.db.pool)
        .await
        .unwrap();
        assert_eq!(
            (std::fs::read(blobs::path(&self.s.state.data_dir, &hash)).unwrap().as_slice(), size, kind.as_str()),
            (bytes, bytes.len() as i64, blobs::PDF)
        );
        doc
    }

    fn temporary_files(&self) -> usize {
        std::fs::read_dir(self.s.state.data_dir.join("blobs")).into_iter().flatten().flatten().filter(|e| e.path().is_file()).count()
    }

    /// A document that has the bytes of a PDF as its text.
    async fn as_text(&self, user: &str, id: &str, path: &str, html: &str) {
        sqlx::query(
            "INSERT INTO documents (user_id, id, url, title, category, location, content_html, word_count, excerpt, reading_progress, furthest_progress, status, saved_at, updated_at, organized_at)
             VALUES ($1, $2, $3, 'From the import', 'article', 'archive', $4, 99, '%PDF-1.7', 0.5, 0.6, 'ready', now(), now(), now())",
        )
        .bind(user)
        .bind(id)
        .bind(format!("{}{path}", self.site))
        .bind(html)
        .execute(&self.s.db.pool)
        .await
        .unwrap();
        db::index_doc(&mut self.s.db.pool.acquire().await.unwrap(), id, "From the import", None, "endobj xref").await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_to_a_pdf_becomes_a_pdf() {
    let t = setup().await;
    for (path, title) in [
        ("/files/Annual_Report-2025.pdf?dl=1", "Annual Report 2025"),
        ("/wrong-type.html", "wrong type.html"),
        ("/no-type", "no type"),
        ("/moved", "moved"),
        ("/refresh", "refresh"),
    ] {
        let id = t.save(path).await;
        t.work().await;
        let doc = t.is_pdf(&id, PDF).await;
        assert_eq!(
            (&doc["title"], &doc["url"], &doc["location"]),
            (&json!(title), &json!(format!("{}{path}", t.site)), &json!("inbox")),
            "{path}"
        );
        assert_eq!(t.call("GET", "/api/documents?q=report", json!(null)).await.as_array().unwrap().len(), 1);
    }
    let id = t.save("/late-start.pdf").await;
    t.work().await;
    t.is_pdf(&id, &[b"junk before it\n", PDF].concat()).await;
    // The same content is one file.
    assert_eq!((t.s.db.count("SELECT count(*) FROM blobs").await, t.temporary_files()), (2, 0));
    // As after an upload: the job of a save by hand.
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'extract_pdf' AND status = 'done' AND priority = 0").await, 6);
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'fetch_images'").await, 0);
    // A title from the user stays, also one that is given while the job waits.
    let id = t.save("/files/mine.pdf").await;
    t.call("PATCH", &format!("/api/documents/{id}"), json!({ "title": "Mine" })).await;
    t.work().await;
    assert_eq!(t.is_pdf(&id, PDF).await["title"], "Mine");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_no_page_and_no_pdf_fails() {
    let t = setup().await;
    let no_page = "This address is a file that Margin cannot read. It reads web pages and PDFs.";
    for (path, error) in [
        ("/image", no_page),
        ("/zip", no_page),
        ("/huge.pdf", "This PDF is larger than 100 MB, so Margin does not fetch it. Download it yourself and upload the file."),
        ("/huge", "This page is too large. Margin reads pages up to 20 MB."),
        ("/cut.pdf", "Margin could not download the page."),
    ] {
        let id = t.save(path).await;
        t.work().await;
        let doc = t.doc(&id).await;
        assert_eq!(
            (&doc["status"], &doc["error"], &doc["content_html"], &doc["category"]),
            (&json!("failed"), &json!(error), &json!(""), &json!("article")),
            "{path}"
        );
    }
    assert_eq!((t.s.db.count("SELECT count(*) FROM blobs").await, t.temporary_files()), (0, 0));
    // A text from an old system.
    let id = t.save("/old.txt").await;
    t.work().await;
    let doc = t.doc(&id).await;
    assert!(doc["status"] == "ready" && doc["content_html"].as_str().unwrap().contains("begins here."), "{doc}");
    // Only the type is wrong.
    let id = t.save("/login.pdf").await;
    t.work().await;
    let doc = t.doc(&id).await;
    assert_eq!((&doc["status"], &doc["title"], &doc["category"]), (&json!("ready"), &json!("A page"), &json!("article")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_a_client_sends_as_html_fails() {
    let t = setup().await;
    let body = json!({ "url": format!("{}/files/a.pdf", t.site), "html": String::from_utf8_lossy(PDF) });
    let id = t.call("POST", "/api/documents/html", body).await["id"].as_str().unwrap().to_string();
    t.work().await;
    let doc = t.doc(&id).await;
    assert_eq!((&doc["status"], &doc["content_html"]), (&json!("failed"), &json!("")));
    assert!(doc["error"].as_str().unwrap().contains("a file and not a web page"));
    assert!(t.asked.lock().unwrap().is_empty());
    // The way out that the message names.
    t.call("POST", &format!("/api/documents/{id}/retry"), json!(null)).await;
    t.work().await;
    t.is_pdf(&id, PDF).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pdf_under_the_name_of_a_page_in_an_import() {
    let t = setup().await;
    let id = |n: usize| format!("01jj2ee77j04atdj5pccdzq6{n:02}");
    let as_text = String::from_utf8_lossy(PDF).into_owned();
    let entries: [(usize, &[u8]); 5] =
        [(1, PDF), (2, as_text.as_bytes()), (3, &PDF[..30]), (4, as_text.as_bytes()), (5, b"PK\x03\x04\0\0")];
    let mut csv = "Title,URL,ID,Document tags,Saved date,Reading progress,Location,Seen\n".to_string();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    for (n, bytes) in entries {
        let path = if n == 4 {
            "gone".to_string()
        } else if n == 5 {
            "page".into()
        } else {
            format!("files/{n}.pdf")
        };
        csv += &format!("Title {n},{}/{path},{},[],2025-01-20 18:08:46.321000+00:00,0.25,archive,True\n", t.site, id(n));
        zip.start_file(format!("Library/Title {n} ({}).html", id(n)), zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    let form = Send::Bytes(vec![
        ("location", None, b"inbox".to_vec()),
        ("dry_run", None, b"false".to_vec()),
        ("file", Some("export.csv"), csv.into_bytes()),
        ("content", Some("content.zip"), zip.finish().unwrap().into_inner()),
    ]);
    let (status, text) = t.s.send(Some(&t.token), "POST", "/api/import", form).await;
    assert_eq!(status, 200, "{text}");
    t.work().await;
    let doc_id = |title: &'static str| {
        let pool = t.s.db.pool.clone();
        async move { sqlx::query_scalar::<_, String>("SELECT id FROM documents WHERE title = $1").bind(title).fetch_one(&pool).await.unwrap() }
    };
    // Whole in the ZIP, turned into text, and cut off. The title and the place are those of the import.
    for title in ["Title 1", "Title 2", "Title 3"] {
        let doc = t.is_pdf(&doc_id(title).await, PDF).await;
        assert_eq!((&doc["title"], &doc["reading_progress"], &doc["location"]), (&json!(title), &json!(0.25), &json!("archive")));
    }
    let gone = t.doc(&doc_id("Title 4").await).await;
    assert_eq!(
        (&gone["status"], &gone["error"], &gone["content_html"]),
        (&json!("failed"), &json!("The page was not found (404)."), &json!(""))
    );
    assert_eq!(t.doc(&doc_id("A page").await).await["status"], "ready");
    let mut asked = t.asked.lock().unwrap().clone();
    asked.sort();
    assert_eq!(asked, ["/files/2.pdf", "/files/3.pdf", "/gone", "/page"]);
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE priority < 10").await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_feed_item_that_links_to_a_pdf_keeps_its_text() {
    let t = setup().await;
    t.as_text("a", "item", "/files/a.pdf", "<p>What the feed says.</p>").await;
    t.s.db.run("UPDATE documents SET category = 'rss', location = 'feed'").await;
    t.call("POST", "/api/documents/item/full-text", json!(null)).await;
    t.work().await;
    let doc = t.doc("item").await;
    assert_eq!(
        (&doc["full_text"], &doc["content_html"], &doc["category"], &doc["status"]),
        (&json!("kept"), &json!("<p>What the feed says.</p>"), &json!("rss"), &json!("ready"))
    );
    assert_eq!((t.s.db.count("SELECT count(*) FROM blobs").await, t.temporary_files()), (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn pdfs_that_were_stored_as_articles() {
    let t = setup().await;
    t.s.db.user("b").await;
    let text = String::from_utf8_lossy(PDF).replace('\0', "");
    t.as_text("a", "bare", "/files/1.pdf", &text).await;
    t.as_text("b", "wrapped", "/files/2.pdf", &format!("<div><p>{text}</p></div>")).await;
    t.as_text("a", "gone", "/gone", &text).await;
    t.as_text("a", "busy", "/busy", &text).await;
    t.as_text("a", "page", "/page", &text).await;
    // Never asked for.
    t.as_text("a", "marked", "/files/3.pdf", &text).await;
    t.as_text("a", "trash", "/files/4.pdf", &text).await;
    t.as_text("a", "about", "/files/5.pdf", "<p>A file that starts with %PDF-1.7 is a PDF.</p>").await;
    t.s.db.run("UPDATE documents SET deleted_at = now() WHERE id = 'trash'").await;
    let mark = "INSERT INTO highlights (id, doc_id, user_id, text, color, start_offset, end_offset, created_at, updated_at) VALUES";
    sqlx::query(sqlx::AssertSqlSafe(format!("{mark} ('h', 'marked', 'a', 'PDF', 'yellow', 1, 4, now(), now())")))
        .execute(&t.s.db.pool)
        .await
        .unwrap();

    let now = chrono::Utc::now();
    assert_eq!(jobs::enqueue_pdfs_as_text(&t.s.state, now).await.unwrap(), 5);
    assert_eq!(jobs::enqueue_pdfs_as_text(&t.s.state, now).await.unwrap(), 0, "they wait already");
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'refetch_pdf' AND priority = 20").await, 5);
    let before = t.doc("gone").await;
    // One gets a highlight before its job runs.
    t.as_text("a", "late", "/files/6.pdf", &text).await;
    assert_eq!(jobs::enqueue_pdfs_as_text(&t.s.state, now).await.unwrap(), 1);
    sqlx::query(sqlx::AssertSqlSafe(format!("{mark} ('h2', 'late', 'a', 'PDF', 'yellow', 1, 4, now(), now())")))
        .execute(&t.s.db.pool)
        .await
        .unwrap();
    t.work().await;

    let doc = t.is_pdf("bare", PDF).await;
    assert_eq!(
        (&doc["title"], &doc["location"], &doc["reading_progress"], &doc["furthest_progress"], &doc["word_count"]),
        (&json!("From the import"), &json!("archive"), &json!(0.0), &json!(0.0), &json!(0))
    );
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE id IN ('bare', 'wrapped') AND category = 'pdf' AND file_hash IS NOT NULL AND excerpt IS DISTINCT FROM '%PDF-1.7' AND organized_at IS NULL AND content_html = ''").await, 2);
    assert_eq!(t.s.db.count("SELECT count(*) FROM document_search WHERE doc_id IN ('bare', 'wrapped') AND body LIKE '%endobj%'").await, 0);
    // Whatever went wrong, the document is as it was.
    let after = t.doc("gone").await;
    for field in ["status", "error", "content_html", "title", "category", "reading_progress", "updated_at"] {
        assert_eq!(after[field], before[field], "{field}");
    }
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE id IN ('gone', 'busy', 'page') AND status = 'ready' AND error IS NULL AND word_count = 99").await, 3);
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE id IN ('marked', 'trash', 'about', 'late') AND category = 'article' AND word_count = 99").await, 4);
    // Only an answer that stays the same leaves a mark, and a highlight that came in the meantime.
    let marked: Vec<String> = sqlx::query_scalar("SELECT id FROM documents WHERE pdf_refetched_at IS NOT NULL ORDER BY id")
        .fetch_all(&t.s.db.pool)
        .await
        .unwrap();
    assert_eq!(marked, ["gone", "late", "page"]);
    let mut asked = t.asked.lock().unwrap().clone();
    asked.sort();
    assert_eq!(asked, ["/busy", "/busy", "/busy", "/files/1.pdf", "/files/2.pdf", "/gone", "/page"]);

    // The next start asks for the one whose site was away, and for one that is back from the Trash.
    assert_eq!(jobs::enqueue_pdfs_as_text(&t.s.state, now).await.unwrap(), 1);
    t.s.db.run("UPDATE documents SET deleted_at = NULL WHERE id = 'trash'").await;
    assert_eq!(jobs::enqueue_pdfs_as_text(&t.s.state, now).await.unwrap(), 1);
}

/// One attempt, and no mark: another day the site can be faster.
#[tokio::test(flavor = "multi_thread")]
async fn a_pdf_that_comes_too_slowly() {
    let t = setup().await;
    let asked = t.asked.clone();
    // In tests a window is 1 second, and the whole time 3.5 seconds.
    let port = net::tests::slow_site(move |path| {
        asked.lock().unwrap().push(path.to_string());
        let start = [b"HTTP/1.1 200 OK\r\nContent-Type: application/pdf\r\n\r\n", PDF, &[b' '; 4096]].concat();
        match path {
            "/drips.pdf" => (start, vec![b' '; 100], Duration::from_millis(50)),
            "/stops.pdf" => (start, vec![b' '], Duration::from_secs(60)),
            // Enough in each window, but it never ends.
            _ => (start, vec![b' '; 20_000], Duration::from_millis(50)),
        }
    })
    .await;
    let site = format!("http://127.0.0.1:{port}");
    for (path, least, most) in [("/drips.pdf", 900, 3_000), ("/stops.pdf", 900, 3_000), ("/endless.pdf", 3_300, 8_000)] {
        let started = std::time::Instant::now();
        let id = t.call("POST", "/api/documents", json!({ "url": format!("{site}{path}") })).await["id"].as_str().unwrap().to_string();
        t.work().await;
        let (doc, ms) = (t.doc(&id).await, started.elapsed().as_millis());
        assert_eq!(
            (&doc["status"], &doc["error"]),
            (&json!("failed"), &json!("The site sent this PDF too slowly, so Margin stopped. Download it yourself and upload the file."))
        );
        assert!(ms >= least && ms < most, "{path}: {ms} ms");
    }
    t.as_text("a", "old", "", "<div>%PDF-1.7 x</div>").await;
    sqlx::query("UPDATE documents SET url = $1 WHERE id = 'old'")
        .bind(format!("{site}/drips.pdf?old"))
        .execute(&t.s.db.pool)
        .await
        .unwrap();
    assert_eq!(jobs::enqueue_pdfs_as_text(&t.s.state, chrono::Utc::now()).await.unwrap(), 1);
    t.work().await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE id = 'old' AND status = 'ready' AND pdf_refetched_at IS NULL").await, 1);
    assert_eq!(*t.asked.lock().unwrap(), ["/drips.pdf", "/stops.pdf", "/endless.pdf", "/drips.pdf?old"]);
    assert_eq!((t.s.db.count("SELECT count(*) FROM blobs").await, t.temporary_files()), (0, 0));
}
