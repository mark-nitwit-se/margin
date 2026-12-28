//! Imports of a Readwise Reader export with its content ZIP, from the request to the documents.

use crate::auth::UserId;
use crate::testdb::{Send, TestDb, TestServer};
use crate::{blobs, content, import, jobs, net};
use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// A document id as Readwise Reader makes them.
fn id(n: usize) -> String {
    format!("01jj2ee77j04atdj5pccdzq6{n:02}")
}

/// A CSV with these rows: the number of the document, its address, reading progress, location and seen.
fn csv(rows: &[(usize, &str, &str, &str, &str)]) -> Vec<u8> {
    let mut out = "Title,URL,ID,Document tags,Saved date,Reading progress,Location,Seen\n".to_string();
    for (n, url, progress, location, seen) in rows {
        out += &format!("Title {n},{url},{},\"['One', 'two']\",2025-01-20 18:08:46.321000+00:00,{progress},{location},{seen}\n", id(*n));
    }
    out.into_bytes()
}

fn zip(entries: &[(String, &[u8])]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    for (i, (name, data)) in entries.iter().enumerate() {
        // The real export has both kinds.
        let method = if i % 2 == 0 { zip::CompressionMethod::Deflated } else { zip::CompressionMethod::Stored };
        z.start_file(name.as_str(), zip::write::SimpleFileOptions::default().compression_method(method)).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap().into_inner()
}

const PDF: &[u8] = b"%PDF-1.4\n\x00\xff not a complete file";
const PAGE: &[u8] =
    b"<h2 onclick=\"x()\">Heading</h2>\n<script>alert(1)</script><p>Pelicans read slowly.</p><img src=\"http://127.0.0.1:1/1.jpg\">";

fn form(csv: Vec<u8>, content: Option<Vec<u8>>, dry_run: bool) -> Send {
    let mut fields =
        vec![("location", None, b"inbox".to_vec()), ("dry_run", None, dry_run.to_string().into_bytes()), ("file", Some("export.csv"), csv)];
    fields.extend(content.map(|c| ("content", Some("../../content.zip"), c)));
    Send::Bytes(fields)
}

struct Setup {
    s: TestServer,
    user: UserId,
    token: String,
    /// A web site, and how often it was asked for a page.
    site: String,
    hits: Arc<AtomicUsize>,
}

async fn setup() -> Setup {
    let hits = Arc::new(AtomicUsize::new(0));
    let count = hits.clone();
    let port = net::tests::site(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        net::tests::page(
            "text/html",
            &format!(
                "<html><head><title>From the web</title></head><body><article><p>{}</p></article></body></html>",
                "Words of the web. ".repeat(60)
            ),
        )
    })
    .await;
    let s = TestServer::new(TestDb::new().await);
    let user = s.db.user("a").await;
    let token = s.session(&user).await;
    Setup { s, user, token, site: format!("http://127.0.0.1:{port}"), hits }
}

impl Setup {
    async fn import(&self, body: Send) -> (u16, Value) {
        let (status, text) = self.s.send(Some(&self.token), "POST", "/api/import", body).await;
        (status, serde_json::from_str(&text).unwrap())
    }

    /// Every file in a folder of the data folder, however deep.
    fn files(&self, folder: &str) -> Vec<PathBuf> {
        let (mut out, mut open) = (vec![], vec![self.s.state.data_dir.join(folder)]);
        while let Some(dir) = open.pop() {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    open.push(e.path())
                } else {
                    out.push(e.path())
                }
            }
        }
        out
    }

    /// Runs the worker until the count is 0.
    async fn work_until_none(&self, sql: &'static str) {
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let worker = tokio::spawn(jobs::run_worker(self.s.state.clone(), jobs::Config::from_env(), stopped));
        for _ in 0..200 {
            if self.s.db.count(sql).await == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        stop.send(true).unwrap();
        worker.await.unwrap();
        assert_eq!(self.s.db.count(sql).await, 0, "{sql}");
    }

    async fn doc(&self, n: usize) -> Value {
        let id: String = sqlx::query_scalar("SELECT id FROM documents WHERE url LIKE '%/' || $1")
            .bind(n.to_string())
            .fetch_one(&self.s.db.pool)
            .await
            .unwrap();
        self.s.json(Some(&self.token), "GET", &format!("/api/documents/{id}"), json!(null)).await.1
    }

    async fn jobs_of(&self, n: usize) -> Vec<(String, String)> {
        sqlx::query_as("SELECT j.kind, j.status FROM jobs j JOIN documents d ON d.id = j.doc_id WHERE d.url LIKE '%/' || $1 ORDER BY j.id")
            .bind(n.to_string())
            .fetch_all(&self.s.db.pool)
            .await
            .unwrap()
    }
}

const PROCESSING: &str = "SELECT count(*) FROM documents WHERE status = 'processing'";
const WAITING: &str = "SELECT count(*) FROM jobs WHERE kind = 'import_content' AND status IN ('queued', 'running')";
const WITH_FILE: &str = "SELECT count(*) FROM documents WHERE file_hash IS NOT NULL";
const STORED: &str = "SELECT count(*) FROM imports WHERE content_path IS NOT NULL";

#[tokio::test(flavor = "multi_thread")]
async fn an_export_with_its_content() {
    let t = setup().await;
    let url = |n: usize| format!("{}/{n}", t.site);
    let urls: Vec<String> = (0..10).map(url).collect();
    let rows = csv(&[
        (1, &urls[1], "0.25", "archive", "True"),
        (2, &urls[2], "0", "new", "False"),
        (3, &urls[3], "1", "later", "True"),
        (4, &urls[4], "0", "new", "False"),
        (5, &urls[5], "0", "new", "False"),
        (6, "private://read/x", "0", "new", "False"),
        (7, &urls[7], "0", "feed", "False"),
    ]);
    let content = zip(&[
        (format!("Library/Title 1 ({}).html", id(1)), PAGE),
        (format!("Library/Title 2 ({}).pdf", id(2)), PDF),
        // No text, and not a PDF.
        (format!("Library/Title 4 ({}).html", id(4)), b"<html><head><title>T</title></head><body><script>x</script> </body></html>"),
        (format!("Library/Title 5 ({}).pdf", id(5)), b"<html>no"),
        (format!("Library/Title 6 ({}).epub", id(6)), b"PK"),
        (format!("Feed/Title 7 ({}).html", id(7)), PAGE),
    ]);

    // The preview reads the CSV only, and leaves no file.
    let (status, v) = t.import(form(rows.clone(), Some(content.clone()), true)).await;
    assert_eq!(
        (status, &v["links"], &v["ignored"], &v["invalid"], &v["with_content"]),
        (200, &json!(5), &json!(2), &json!(0), &json!(null))
    );
    assert!(t.files("imports").is_empty());

    let (status, v) = t.import(form(rows.clone(), Some(content.clone()), false)).await;
    assert_eq!((status, &v["links"], &v["with_content"]), (200, &json!(5), &json!(4)), "{v}");
    assert_eq!(t.files("imports").len(), 1);
    assert_eq!(t.jobs_of(1).await, [("import_content".into(), "queued".into())]);
    assert_eq!(t.jobs_of(3).await, [("fetch_article".into(), "queued".into())]);
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE priority != 10").await, 0);

    t.work_until_none(PROCESSING).await;
    let one = t.doc(1).await;
    let html = one["content_html"].as_str().unwrap();
    assert!(
        html.contains("<h2>Heading</h2>")
            && html.contains("Pelicans")
            && !html.contains("script")
            && !html.contains("alert")
            && !html.contains("onclick"),
        "{html}"
    );
    assert_eq!(
        (&one["title"], &one["status"], &one["location"], &one["category"]),
        (&json!("Title 1"), &json!("ready"), &json!("archive"), &json!("article"))
    );
    assert_eq!(
        (&one["reading_progress"], &one["word_count"], &one["image_url"]),
        (&json!(0.25), &json!(4), &json!("http://127.0.0.1:1/1.jpg"))
    );
    assert_eq!(
        (&one["excerpt"], &one["tags"], &one["saved_at"]),
        (&json!("Heading Pelicans read slowly."), &json!(["one", "two"]), &json!("2025-01-20T18:08:46.321Z"))
    );
    // Its image is queued after the pages.
    let jobs = t.jobs_of(1).await;
    assert_eq!((jobs.len(), &jobs[0], jobs[1].0.as_str()), (2, &("import_content".into(), "done".into()), "fetch_images"));
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'fetch_images' AND priority = 12").await, 1);
    let found = t.s.json(Some(&t.token), "GET", "/api/documents?q=pelicans", json!(null)).await.1;
    assert_eq!(found.as_array().unwrap().len(), 1);

    let two = t.doc(2).await;
    assert_eq!(
        (&two["title"], &two["status"], &two["category"], &two["url"]),
        (&json!("Title 2"), &json!("ready"), &json!("pdf"), &json!(urls[2]))
    );
    assert_eq!(t.jobs_of(2).await, [("import_content".into(), "done".into()), ("extract_pdf".into(), "done".into())]);
    let (hash, path, size): (String, Option<String>, i64) =
        sqlx::query_as("SELECT file_hash, file_path, file_size FROM documents WHERE category = 'pdf'")
            .fetch_one(&t.s.db.pool)
            .await
            .unwrap();
    assert_eq!((std::fs::read(blobs::path(&t.s.state.data_dir, &hash)).unwrap().as_slice(), path, size), (PDF, None, PDF.len() as i64));
    assert_eq!((t.files("blobs").len(), t.files("files").len()), (1, 0));
    assert_eq!(t.s.db.count("SELECT count(*) FROM blobs WHERE media_type = 'application/pdf'").await, 1);

    // Not in the ZIP: from the web, as without a ZIP. Then the page gives the title.
    for n in [3, 4, 5] {
        let doc = t.doc(n).await;
        assert_eq!((&doc["title"], &doc["status"], &doc["category"]), (&json!("From the web"), &json!("ready"), &json!("article")), "{n}");
        assert_eq!(t.jobs_of(n).await.last().unwrap(), &("fetch_article".into(), "done".into()));
    }
    assert_eq!(t.hits.load(Ordering::SeqCst), 3);
    assert_eq!(t.s.db.count(STORED).await, 0);
    assert!(t.files("imports").is_empty(), "the ZIP goes with the last job");

    // Nothing new: no import and no file.
    let (status, v) = t.import(form(rows.clone(), Some(content), false)).await;
    assert_eq!((status, &v["links"], &v["with_content"], &v["import_id"]), (200, &json!(0), &json!(0), &json!(null)));
    // Nothing of this in the ZIP: the import does not keep it.
    let more = csv(&[(8, &urls[8], "0.5", "new", "False"), (9, &urls[9], "0", "new", "True")]);
    let (status, v) = t.import(form(more, Some(zip(&[(format!("Library/x ({}).html", id(1)), PAGE)])), false)).await;
    assert_eq!((status, &v["links"], &v["with_content"]), (200, &json!(2), &json!(0)));
    assert!(t.files("imports").is_empty());
    // Asked in the database: to open a document makes it seen.
    assert_eq!(
        t.s.db
            .count(
                "SELECT count(*) FROM documents WHERE NOT seen AND reading_progress = 0.5 AND furthest_progress = 0.5 AND url LIKE '%/8'"
            )
            .await,
        1
    );
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE seen AND reading_progress = 0 AND url LIKE '%/9'").await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_that_are_refused_leave_nothing() {
    let t = setup().await;
    let rows = || csv(&[(1, "https://x.example.com/1", "0", "new", "False")]);
    let good = || zip(&[(format!("Library/A ({}).html", id(1)), PAGE)]);
    let error = |(status, v): (u16, Value)| {
        assert_eq!(status, 400, "{v}");
        v["error"].as_str().unwrap().to_string()
    };
    let other = b"url,title\nhttps://x.example.com/1,One\n".to_vec();
    assert!(error(t.import(form(other, Some(good()), false)).await).contains("CSV export of Readwise Reader"));
    assert!(error(t.import(form(b"no format".to_vec(), Some(good()), false)).await).contains("format"));
    assert!(error(t.import(form(rows(), Some(b"PK\x03\x04 broken".to_vec()), false)).await).contains("could not open"));
    assert!(error(t.import(form(rows(), Some(vec![0; import::MAX_CONTENT as usize + 1]), false)).await).contains("too large"));
    // A body that stops in the middle of the ZIP.
    let mut cut = b"--XX\r\nContent-Disposition: form-data; name=\"content\"; filename=\"c.zip\"\r\n\r\n".to_vec();
    cut.extend(good());
    let app = crate::api::routes(&t.s.state).0.with_state(t.s.state.clone());
    let req = axum::http::Request::post("/api/import")
        .header("authorization", format!("Bearer {}", t.token))
        .header("content-type", "multipart/form-data; boundary=XX");
    let res = tower::ServiceExt::oneshot(app, req.body(axum::body::Body::from(cut)).unwrap()).await.unwrap();
    assert_eq!(res.status(), 400);
    // The ZIP alone.
    let alone = Send::Bytes(vec![("file", Some("content.zip"), good())]);
    assert_eq!(error(t.import(alone).await), import::CONTENT_ALONE);

    assert!(t.files("imports").is_empty());
    for sql in ["SELECT count(*) FROM imports", "SELECT count(*) FROM documents", "SELECT count(*) FROM jobs"] {
        assert_eq!(t.s.db.count(sql).await, 0, "{sql}");
    }
    // The largest file that is allowed is not too large, only broken.
    assert!(error(t.import(form(rows(), Some(vec![0; import::MAX_CONTENT as usize]), false)).await).contains("could not open"));
}

/// The ZIP goes away before its jobs run, or a document does.
#[tokio::test(flavor = "multi_thread")]
async fn a_zip_that_is_gone_and_documents_that_are_deleted() {
    let t = setup().await;
    let urls: Vec<String> = (0..4).map(|n| format!("{}/{n}", t.site)).collect();
    let rows = csv(&[(1, &urls[1], "0", "new", "False"), (2, &urls[2], "0", "new", "False"), (3, &urls[3], "0", "new", "False")]);
    let entries: Vec<(String, &[u8])> = (1..4).map(|n| (format!("Library/T ({}).pdf", id(n)), PDF)).collect();
    assert_eq!(t.import(form(rows, Some(zip(&entries)), false)).await.1["with_content"], 3);
    t.s.db.run("UPDATE documents SET deleted_at = now() WHERE url LIKE '%/1'").await;
    t.s.db.run("UPDATE documents SET title = 'Renamed' WHERE url LIKE '%/2'").await;
    std::fs::remove_file(&t.files("imports")[0]).unwrap();
    t.work_until_none("SELECT count(*) FROM jobs WHERE status IN ('queued', 'running')").await;
    assert_eq!(t.jobs_of(1).await, [("import_content".into(), "done".into())]);
    assert_eq!(t.doc(2).await["title"], "Renamed");
    assert_eq!(t.doc(3).await["title"], "From the web");
    assert_eq!(t.s.db.count(STORED).await, 0);
    assert!(t.files("files").is_empty() && t.files("blobs").is_empty());
}

/// The user can edit a document while its page or PDF in the ZIP waits.
#[tokio::test(flavor = "multi_thread")]
async fn the_content_leaves_what_the_user_edited() {
    let t = setup().await;
    let urls: Vec<String> = (0..4).map(|n| format!("{}/{n}", t.site)).collect();
    let rows = csv(&[(1, &urls[1], "0", "new", "False"), (2, &urls[2], "0", "new", "False"), (3, &urls[3], "0", "new", "False")]);
    let content = zip(&[(format!("Library/T ({}).html", id(1)), PAGE), (format!("Library/T ({}).html", id(2)), PAGE)]);
    assert_eq!(t.import(form(rows, Some(content), false)).await.1["with_content"], 2);
    let edit = json!({ "title": "Mine", "author": "Quokka", "excerpt": "My summary", "image_url": "https://x.example.com/mine.png" });
    for n in [1, 3] {
        let doc = t.doc(n).await["id"].as_str().unwrap().to_string();
        assert_eq!(t.s.json(Some(&t.token), "PATCH", &format!("/api/documents/{doc}"), edit.clone()).await.0, 200);
    }
    t.work_until_none(PROCESSING).await;
    // The first from the ZIP, the other from the web.
    for n in [1, 3] {
        let doc = t.doc(n).await;
        for f in ["title", "author", "excerpt", "image_url"] {
            assert_eq!(doc[f], edit[f], "{f} of {n}");
        }
    }
    let other = t.doc(2).await;
    assert_eq!((&other["title"], &other["image_url"]), (&json!("Title 2"), &json!("http://127.0.0.1:1/1.jpg")));
    assert!(other["excerpt"].as_str().unwrap().contains("Pelicans"));
    assert_eq!(t.s.json(Some(&t.token), "GET", "/api/documents?q=quokka+pelicans", json!(null)).await.1.as_array().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_clean_up_at_the_start() {
    let t = setup().await;
    for n in [1, 2] {
        let rows = csv(&[(n, &format!("{}/{n}", t.site), "0", "new", "False")]);
        assert_eq!(t.import(form(rows, Some(zip(&[(format!("Library/T ({}).html", id(n)), PAGE)])), false)).await.0, 200);
    }
    let orphans = t.s.state.data_dir.join("imports/gone");
    std::fs::create_dir_all(&orphans).unwrap();
    std::fs::write(orphans.join("x.zip"), "x").unwrap();
    std::fs::write(t.s.state.data_dir.join("imports/a/y.part"), "y").unwrap();
    std::fs::write(t.s.state.data_dir.join("files/keep.pdf"), "z").unwrap();
    assert_eq!(t.files("imports").len(), 4);
    // The files that still have work stay.
    content::clean_up(&t.s.state).await;
    assert_eq!((t.files("imports").len(), t.s.db.count(STORED).await), (2, 2));
    assert!(!orphans.exists());
    // One import has lost its documents, and their jobs with them.
    t.s.db.run("DELETE FROM documents WHERE url LIKE '%/1'").await;
    content::clean_up(&t.s.state).await;
    assert_eq!((t.files("imports").len(), t.s.db.count(STORED).await), (1, 1));
    t.s.db.run("UPDATE jobs SET status = 'done'").await;
    content::clean_up(&t.s.state).await;
    assert_eq!((t.files("imports").len(), t.s.db.count(STORED).await), (0, 0));
    assert_eq!(t.files("files").len(), 1);
}

/// Two users import the same addresses and ids, each with a ZIP of their own.
#[tokio::test(flavor = "multi_thread")]
async fn the_content_of_a_user_stays_with_that_user() {
    let t = setup().await;
    let b = t.s.db.user("b").await;
    let token_b = t.s.session(&b).await;
    let url = format!("{}/1", t.site);
    let rows = csv(&[(1, &url, "0", "new", "False")]);
    let content = |word: &str| zip(&[(format!("Library/T ({}).html", id(1)), format!("<p>{word}</p>").as_bytes())]);
    assert_eq!(t.import(form(rows.clone(), Some(content("alpha")), false)).await.0, 200);
    let (status, text) = t.s.send(Some(&token_b), "POST", "/api/import", form(rows.clone(), Some(content("beta")), false)).await;
    assert_eq!(status, 200, "{text}");
    // No answer says where the file is.
    let imports = t.s.send(Some(&t.token), "GET", "/api/imports", Send::Nothing).await.1;
    assert!(!text.contains("imports/") && !imports.contains("imports/") && !imports.contains("content_path"));
    let path: String = sqlx::query_scalar("SELECT content_path FROM imports WHERE user_id = 'a'").fetch_one(&t.s.db.pool).await.unwrap();
    assert!(path.starts_with(&format!("{}/", content::user_folder(&t.user))));
    // The database refuses a document that points to the import of someone else.
    let stolen = sqlx::query("UPDATE documents SET import_id = (SELECT id FROM imports WHERE user_id = 'a') WHERE user_id = 'b'")
        .execute(&t.s.db.pool)
        .await;
    assert!(stolen.unwrap_err().as_database_error().unwrap().is_foreign_key_violation());
    // A third user has a document without an import, and a job that asks for the same entry.
    t.s.db.user("c").await;
    sqlx::query("INSERT INTO documents (user_id, id, url, title, status, saved_at, updated_at) VALUES ('c', 'c1', $1, 'C', 'processing', now(), now())")
        .bind(format!("{}/3", t.site))
        .execute(&t.s.db.pool)
        .await
        .unwrap();
    let payload = jobs::content_payload(&format!("Library/T ({}).html", id(1)), Some("C"));
    jobs::enqueue(
        &mut t.s.db.pool.acquire().await.unwrap(),
        &UserId::from("c"),
        jobs::JobKind::ImportContent,
        "c1",
        Some(&payload),
        chrono::Utc::now(),
    )
    .await
    .unwrap();

    t.work_until_none(PROCESSING).await;
    let texts: Vec<(String, String)> =
        sqlx::query_as("SELECT user_id, content_html FROM documents ORDER BY user_id").fetch_all(&t.s.db.pool).await.unwrap();
    assert_eq!(texts[..2], [("a".into(), "<p>alpha</p>".into()), ("b".into(), "<p>beta</p>".into())]);
    assert!(texts[2].1.contains("Words of the web") && !texts[2].1.contains("alpha"));
    let doc: String = sqlx::query_scalar("SELECT id FROM documents WHERE user_id = 'a'").fetch_one(&t.s.db.pool).await.unwrap();
    assert_eq!(t.s.send(Some(&token_b), "GET", &format!("/api/documents/{doc}"), Send::Nothing).await.0, 404);
    assert_eq!(t.s.json(Some(&token_b), "GET", "/api/documents?q=alpha", json!(null)).await.1, json!([]));
    assert_eq!(t.s.db.count(WAITING).await, 0);
}

/// The ZIP of a user goes with the user, and the ZIP of another user stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_user_takes_the_zip_along() {
    let t = setup().await;
    let admin = t.s.session(&t.s.db.user("admin").await).await;
    t.s.db.run("UPDATE users SET role = 'admin' WHERE id = 'admin'").await;
    let send = |token: String| {
        let body = form(
            csv(&[(1, "https://x.example.com/1", "0", "new", "False")]),
            Some(zip(&[(format!("Library/T ({}).html", id(1)), PAGE)])),
            false,
        );
        let s = &t.s;
        async move { assert_eq!(s.send(Some(&token), "POST", "/api/import", body).await.0, 200) }
    };
    send(t.token.clone()).await;
    send(admin.clone()).await;
    assert_eq!(t.files("imports").len(), 2);
    let (status, text) = t.s.send(Some(&admin), "DELETE", "/api/admin/users/a", Send::Nothing).await;
    assert_eq!(status, 200, "{text}");
    assert!(!t.s.state.data_dir.join("imports/a").exists());
    assert_eq!(t.files("imports/admin").len(), 1);
}

/// An import with two PDFs (1 and 2) and two links (3 and 4) that failed. PDF 2 has only the address as its title.
/// PDF 5 is ready, and PDF 6 failed and is in the Trash.
async fn failed_import(t: &Setup) -> i64 {
    let url = |n: usize| format!("{}/{n}", t.site);
    let urls: Vec<String> = (0..7).map(url).collect();
    let rows = csv(&[1, 2, 3, 4, 5, 6].map(|n| (n, urls[n].as_str(), "0", "new", "False")));
    let entries: Vec<(String, &[u8])> = [1, 2, 5, 6].map(|n| (format!("Library/T ({}).pdf", id(n)), PDF)).to_vec();
    let (status, v) = t.import(form(rows, Some(zip(&entries)), false)).await;
    assert_eq!((status, &v["with_content"]), (200, &json!(4)), "{v}");
    t.work_until_none(PROCESSING).await;
    // All four have the same content.
    assert_eq!((t.files("blobs").len(), t.s.db.count(WITH_FILE).await), (1, 4));
    t.s.db.run("UPDATE documents SET status = 'failed', error = 'x' WHERE url NOT LIKE '%/5'").await;
    t.s.db.run("UPDATE documents SET deleted_at = now() WHERE url LIKE '%/6'").await;
    t.s.db.run("UPDATE documents SET title = url WHERE url LIKE '%/2'").await;
    t.s.db.run("DELETE FROM jobs").await;
    v["import_id"].as_i64().unwrap()
}

/// The count of failed documents that the UI shows for the only import.
async fn failed_count(t: &Setup) -> Value {
    t.s.json(Some(&t.token), "GET", "/api/imports", json!(null)).await.1[0]["failed"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_failed_reads_the_file_of_a_pdf_again() {
    let t = setup().await;
    let import = failed_import(&t).await;
    let path = format!("/api/imports/{import}/retry-failed");
    let hits = t.hits.load(Ordering::SeqCst);

    let other = t.s.session(&t.s.db.user("b").await).await;
    assert_eq!(t.s.send(Some(&other), "POST", &path, Send::Nothing).await.0, 404);
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs").await, 0);

    assert_eq!(failed_count(&t).await, 4);
    assert_eq!(t.s.json(Some(&t.token), "POST", &path, json!(null)).await, (200, json!({ "retried": 4 })));
    assert_eq!(failed_count(&t).await, 0);
    for (n, kind) in [(1, "extract_pdf"), (2, "extract_pdf"), (3, "fetch_article"), (4, "fetch_article")] {
        assert_eq!(t.jobs_of(n).await, [(kind.into(), "queued".into())], "{n}");
    }
    assert!(t.jobs_of(5).await.is_empty() && t.jobs_of(6).await.is_empty());
    // The title from the import stays, unless it is only the address.
    for (keep, sql) in [
        (1, "SELECT count(*) FROM jobs j JOIN documents d ON d.id = j.doc_id WHERE d.url LIKE '%/1' AND payload = '{\"title\": \"Title 1\", \"keep_title\": true}'"),
        (1, "SELECT count(*) FROM jobs j JOIN documents d ON d.id = j.doc_id WHERE d.url LIKE '%/2' AND payload = jsonb_build_object('title', d.url, 'keep_title', false)"),
        (0, "SELECT count(*) FROM jobs WHERE priority != 10 OR user_id != 'a'"),
    ] {
        assert_eq!(t.s.db.count(sql).await, keep, "{sql}");
    }

    t.work_until_none(PROCESSING).await;
    for n in [1, 2] {
        let doc = t.doc(n).await;
        assert_eq!((&doc["status"], &doc["category"], &doc["error"]), (&json!("ready"), &json!("pdf"), &json!(null)), "{n}");
    }
    assert_eq!(t.hits.load(Ordering::SeqCst), hits + 2, "only the links are fetched");
    assert_eq!(t.s.db.count(WITH_FILE).await, 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn delete_failed_leaves_the_files_of_other_pdfs() {
    let t = setup().await;
    let import = failed_import(&t).await;
    let path = format!("/api/imports/{import}/failed");
    // One of them has a file from an older version.
    let old = t.s.state.data_dir.join("files/old.pdf");
    std::fs::write(&old, PDF).unwrap();
    t.s.db.run("UPDATE documents SET file_hash = NULL, file_path = 'files/old.pdf' WHERE url LIKE '%/2'").await;

    let other = t.s.session(&t.s.db.user("b").await).await;
    assert_eq!(t.s.send(Some(&other), "DELETE", &path, Send::Nothing).await.0, 404);
    assert_eq!((t.s.db.count("SELECT count(*) FROM documents").await, t.files("files").len()), (6, 1));

    assert_eq!(failed_count(&t).await, 4);
    assert_eq!(t.s.json(Some(&t.token), "DELETE", &path, json!(null)).await, (200, json!({ "deleted": 4 })));
    assert_eq!(failed_count(&t).await, 0);
    // The one that is ready and the one in the Trash keep their file.
    let left: Vec<(String, String)> =
        sqlx::query_as("SELECT right(url, 2), file_hash FROM documents ORDER BY url").fetch_all(&t.s.db.pool).await.unwrap();
    assert_eq!(left.iter().map(|(u, _)| u.as_str()).collect::<Vec<_>>(), ["/5", "/6"]);
    t.s.db.run("UPDATE blobs SET created_at = now() - interval '61 minutes'").await;
    assert_eq!(blobs::sweep(&t.s.state).await.unwrap(), 0);
    assert!(!old.exists() && blobs::path(&t.s.state.data_dir, &left[0].1).exists());
}

/// An import is stored in parts. The jobs of the first part can be done before the next part is there, and its ZIP stays.
#[tokio::test(flavor = "multi_thread")]
async fn the_zip_stays_until_the_last_part() {
    let t = setup().await;
    let url = format!("{}/1", t.site);
    let content = zip(&[(format!("Library/Title 1 ({}).html", id(1)), PAGE)]);
    let (status, v) = t.import(form(csv(&[(1, &url, "0", "new", "False")]), Some(content), false)).await;
    assert_eq!((status, &v["with_content"]), (200, &json!(1)));
    // No document has this one here. If it had, it would not be that of the new text.
    t.s.db.run("UPDATE documents SET read_from = 'x', read_from_key = 'x'").await;
    let storing = t.s.state.importing.clone().read_owned().await;
    t.work_until_none(WAITING).await;
    assert_eq!(
        t.s.db.count("SELECT count(*) FROM documents WHERE status = 'ready' AND read_from IS NULL AND read_from_key IS NULL").await,
        1
    );
    assert_eq!((t.s.db.count(STORED).await, t.files("imports").len()), (1, 1));
    drop(storing);
    crate::content::remove_finished(&t.s.state).await;
    assert_eq!((t.s.db.count(STORED).await, t.files("imports").len()), (0, 0));
}

/// A link that was saved after the plan is not stored again, and its content does not count.
#[tokio::test(flavor = "multi_thread")]
async fn the_content_that_was_really_stored() {
    let t = setup().await;
    let urls = [format!("{}/1", t.site), format!("{}/2", t.site)];
    let rows = csv(&[(1, &urls[0], "0", "new", "False"), (2, &urls[1], "0", "new", "False")]);
    let content = zip(&[(format!("Library/Title 1 ({}).html", id(1)), PAGE), (format!("Library/Title 2 ({}).html", id(2)), PAGE)]);
    let mut long = crate::db::change(&t.s.state, &t.user).await.unwrap();
    let other = async {
        while t.s.state.imports.busy().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        sqlx::query("INSERT INTO documents (user_id, id, url, title, category, location, content_html, saved_at, updated_at) VALUES ($1, 'late', $2, 'L', 'article', 'inbox', '', now(), now())")
            .bind(&t.user)
            .bind(&urls[1])
            .execute(&mut *long)
            .await
            .unwrap();
        long.commit().await.unwrap();
    };
    let ((status, v), ()) = tokio::join!(t.import(form(rows, Some(content), false)), other);
    assert_eq!((status, &v["links"], &v["existing_links"], &v["with_content"]), (200, &json!(1), &json!(1), &json!(1)));
}
