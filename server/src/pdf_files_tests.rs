//! The files of PDF documents in the store: uploads, readers, deletes, and the files of older versions.

use crate::auth::UserId;
use crate::blobs::{self, Incoming, WriteError};
use crate::testdb::{Send, TestDb, TestServer};
use crate::{api, jobs};
use axum::body::{Body, Bytes};
use futures_util::{stream, StreamExt};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

/// The SHA-256 of "abc".
const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
/// Not text, so a test sees when the bytes change on the way.
const ONE: &[u8] = b"%PDF-1.4\n\x00\xff one";
const TWO: &[u8] = b"%PDF-1.4\n\x00\xfe the second";

struct Setup {
    s: TestServer,
    a: String,
    b: String,
}

async fn setup() -> Setup {
    let s = TestServer::new(TestDb::new().await);
    let (a, b) = (s.db.user("a").await, s.db.user("b").await);
    let (a, b) = (s.session(&a).await, s.session(&b).await);
    Setup { s, a, b }
}

impl Setup {
    /// Every file in a folder of the data folder, however deep. The name of a temporary file ends with `.tmp`.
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

    async fn upload(&self, token: &str, bytes: &[u8]) -> Value {
        let form = Send::Bytes(vec![("file", Some("my_paper.pdf"), bytes.to_vec())]);
        let (status, text) = self.s.send(Some(token), "POST", "/api/documents/upload", form).await;
        assert_eq!(status, 200, "{text}");
        serde_json::from_str(&text).unwrap()
    }

    async fn file(&self, token: &str, doc: &str) -> (u16, Vec<u8>) {
        let req = axum::http::Request::get(format!("/api/documents/{doc}/file")).header("authorization", format!("Bearer {token}"));
        let app = api::routes(&self.s.state).0.with_state(self.s.state.clone());
        let res = tower::ServiceExt::oneshot(app, req.body(Body::empty()).unwrap()).await.unwrap();
        (res.status().as_u16(), axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec())
    }

    async fn delete(&self, token: &str, doc: &str) {
        assert_eq!(self.s.send(Some(token), "DELETE", &format!("/api/documents/{doc}"), Send::Nothing).await.0, 200);
        assert_eq!(self.s.send(Some(token), "POST", "/api/trash/empty", Send::Nothing).await.0, 200);
    }

    /// Runs the sweep as if every blob was stored an hour ago.
    async fn sweep_old(&self) -> u64 {
        self.s.db.run("UPDATE blobs SET created_at = now() - interval '61 minutes'").await;
        blobs::sweep(&self.s.state).await.unwrap()
    }

    /// A document as an older version made it. Without bytes, its file is missing.
    async fn old_doc(&self, user: &str, id: &str, rel: &str, bytes: Option<&[u8]>) {
        if let Some(bytes) = bytes {
            let file = self.s.state.data_dir.join(rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
        }
        sqlx::query("INSERT INTO documents (user_id, id, title, category, file_path, file_size, saved_at, updated_at) VALUES ($1, $2, $2, 'pdf', $3, $4, now(), now())")
            .bind(user)
            .bind(id)
            .bind(rel)
            .bind(bytes.map(|b| b.len() as i64))
            .execute(&self.s.db.pool)
            .await
            .unwrap();
    }

    /// The hash, the old path and the size.
    async fn row(&self, id: &str) -> (Option<String>, Option<String>, Option<i64>) {
        sqlx::query_as("SELECT file_hash, file_path, file_size FROM documents WHERE id = $1")
            .bind(id)
            .fetch_one(&self.s.db.pool)
            .await
            .unwrap()
    }

    async fn storage(&self, user: &str) -> i64 {
        self.s.db.run("UPDATE users SET role = 'admin' WHERE id = 'a'").await;
        let users = self.s.json(Some(&self.a), "GET", "/api/admin/users", json!(null)).await.1;
        let row = users.as_array().unwrap().iter().find(|u| u["id"] == user).unwrap();
        row["storage"].as_i64().unwrap()
    }
}

#[tokio::test]
async fn a_file_goes_out_in_pieces() {
    use futures_util::StreamExt;
    let t = setup().await;
    // Longer than some pieces, and not a whole number of them.
    let mut bytes = b"%PDF-1.4\n".to_vec();
    bytes.extend((0..300_001u32).map(|i| (i % 251) as u8));
    let doc = t.upload(&t.a, &bytes).await;
    let id = doc["id"].as_str().unwrap();
    let (_, made) = t.s.json(Some(&t.a), "POST", "/api/account/tokens", json!({ "name": "Script", "scope": "read" })).await;
    for token in [t.a.as_str(), made["token"].as_str().unwrap()] {
        let ask = |method: &str| {
            let req = axum::http::Request::builder()
                .method(method)
                .uri(format!("/api/v1/documents/{id}/file"))
                .header("authorization", format!("Bearer {token}"));
            tower::ServiceExt::oneshot(api::routes(&t.s.state).0.with_state(t.s.state.clone()), req.body(Body::empty()).unwrap())
        };
        let res = ask("GET").await.unwrap();
        assert_eq!(res.status(), 200);
        assert_eq!(
            (&res.headers()["content-type"], &res.headers()["content-length"]),
            (&"application/pdf".parse().unwrap(), &bytes.len().to_string().parse().unwrap())
        );
        let pieces: Vec<_> = res.into_body().into_data_stream().map(|p| p.unwrap()).collect().await;
        assert!(pieces.len() > 3 && pieces.iter().all(|p| p.len() <= 64 * 1024), "{} pieces", pieces.len());
        assert!(pieces.concat() == bytes);
        let head = ask("HEAD").await.unwrap();
        assert_eq!((head.status().as_u16(), head.headers()["content-length"].to_str().unwrap()), (200, bytes.len().to_string().as_str()));
    }
}

#[tokio::test]
async fn content_that_arrives_in_pieces() {
    let t = setup().await;
    let state = &t.s.state;
    for _ in 0..2 {
        let mut new = Incoming::create(&state.data_dir, 3).unwrap();
        new.write(b"a").unwrap();
        let new = new.write_async(b"bc").await.unwrap();
        assert_eq!(t.files("blobs").iter().filter(|f| f.extension().is_some_and(|e| e == "tmp")).count(), 1);
        let stored = new.store(state, "text/plain").await.unwrap();
        assert_eq!((stored.hash.as_str(), stored.size), (ABC, 3));
        assert_eq!(t.files("blobs"), [blobs::path(&state.data_dir, ABC)]);
    }
    assert_eq!(std::fs::read(blobs::path(&state.data_dir, ABC)).unwrap(), b"abc");
    assert_eq!(t.s.db.count("SELECT count(*) FROM blobs WHERE size = 3 AND media_type = 'text/plain'").await, 1);
    // The two ways into the store give the same blob, and storing again makes it new.
    t.s.db.run("UPDATE blobs SET created_at = now() - interval '61 minutes'").await;
    let mut again = Incoming::create(&state.data_dir, 3).unwrap();
    again.write(b"abc").unwrap();
    again.store(state, "text/plain").await.unwrap();
    assert_eq!(blobs::sweep(state).await.unwrap(), 0);
    assert_eq!(blobs::put(state, b"abc".to_vec(), "text/plain").await.unwrap(), ABC);
    // A file that is cut off is replaced.
    std::fs::write(blobs::path(&state.data_dir, ABC), "a").unwrap();
    let mut again = Incoming::create(&state.data_dir, 3).unwrap();
    again.write(b"abc").unwrap();
    again.store(state, "text/plain").await.unwrap();
    assert_eq!(std::fs::read(blobs::path(&state.data_dir, ABC)).unwrap(), b"abc");

    // Too large, or dropped in the middle: nothing stays.
    let mut large = Incoming::create(&state.data_dir, 3).unwrap();
    large.write(b"abc").unwrap();
    assert!(matches!(large.write_async(b"d").await, Err(WriteError::TooLarge)));
    let mut dropped = Incoming::create(&state.data_dir, 3).unwrap();
    dropped.write(b"xyz").unwrap();
    drop(dropped);
    assert_eq!(t.files("blobs").len(), 1);
    // The database does not work.
    let mut failed = Incoming::create(&state.data_dir, 3).unwrap();
    failed.write(b"xyz").unwrap();
    t.s.db.run("ALTER TABLE blobs RENAME TO gone").await;
    assert!(failed.store(state, "text/plain").await.is_err());
    assert_eq!(t.files("blobs").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_users_upload_the_same_pdf() {
    let t = setup().await;
    let (mut one, mut two) = (t.upload(&t.a, ONE).await, t.upload(&t.b, ONE).await);
    let (one_id, two_id) = (one["id"].as_str().unwrap().to_string(), two["id"].as_str().unwrap().to_string());
    assert_eq!((t.files("blobs").len(), t.files("files").len()), (1, 0));
    assert_eq!(t.s.db.count("SELECT count(*) FROM blobs WHERE media_type = 'application/pdf'").await, 1);
    assert_eq!(
        t.s.db
            .count(
                "SELECT count(*) FROM documents d JOIN blobs b ON b.hash = d.file_hash AND b.size = d.file_size WHERE d.file_path IS NULL"
            )
            .await,
        2
    );
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'extract_pdf'").await, 2);
    // The second answer is like the first.
    for doc in [&mut one, &mut two] {
        assert_eq!((&doc["title"], &doc["status"], &doc["category"]), (&json!("my paper"), &json!("processing"), &json!("pdf")));
        for own in ["id", "saved_at", "updated_at", "rev", "content_rev"] {
            doc[own] = json!(null);
        }
    }
    assert_eq!(one, two);
    // Each has only their own document.
    assert_eq!(t.file(&t.a, &one_id).await, (200, ONE.to_vec()));
    assert_eq!(t.file(&t.b, &two_id).await, (200, ONE.to_vec()));
    assert_eq!((t.file(&t.a, &two_id).await.0, t.file(&t.b, &one_id).await.0), (404, 404));
    // Never by the hash.
    let hash = t.row(&one_id).await.0.unwrap();
    assert_eq!(
        (
            t.file(&t.a, &hash).await.0,
            t.s.send(Some(&t.a), "GET", &format!("/api/documents/{one_id}/images/{hash}"), Send::Nothing).await.0
        ),
        (404, 404)
    );

    // The file stays until the last document is gone, and then until it is old enough.
    t.delete(&t.a, &one_id).await;
    assert_eq!(t.sweep_old().await, 0);
    assert_eq!(t.file(&t.b, &two_id).await, (200, ONE.to_vec()));
    assert_eq!(t.s.send(Some(&t.b), "DELETE", &format!("/api/documents/{two_id}?permanent=true"), Send::Nothing).await.0, 200);
    t.s.db.run("UPDATE blobs SET created_at = now() - interval '50 minutes'").await;
    assert_eq!((blobs::sweep(&t.s.state).await.unwrap(), t.files("blobs").len()), (0, 1));
    assert_eq!((t.sweep_old().await, t.files("blobs").len()), (1, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn uploads_that_fail_leave_nothing() {
    let t = setup().await;
    let send = |body: Body| {
        let req = axum::http::Request::post("/api/documents/upload").header("authorization", format!("Bearer {}", t.a));
        let req = req.header("content-type", "multipart/form-data; boundary=XX").body(body).unwrap();
        tower::ServiceExt::oneshot(api::routes(&t.s.state).0.with_state(t.s.state.clone()), req)
    };
    let start = "--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.pdf\"\r\n\r\n";
    for bytes in ["", "%PD", "GIF89a"] {
        let res = send(Body::from(format!("{start}{bytes}\r\n--XX--\r\n"))).await.unwrap();
        assert_eq!(res.status(), 400);
        let text = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        assert_eq!(text, r#"{"error":"only PDF files are supported at this time"}"#);
    }
    // A body that ends in the middle.
    assert_eq!(send(Body::from(format!("{start}%PDF-1.4 abc"))).await.unwrap().status(), 400);
    // One that comes in very small pieces is good.
    let pieces: Vec<_> =
        format!("{start}%PDF-1.4 small\r\n--XX--\r\n").bytes().map(|b| Ok::<_, std::io::Error>(Bytes::from(vec![b]))).collect();
    assert_eq!(send(Body::from_stream(stream::iter(pieces))).await.unwrap().status(), 200);
    assert_eq!(std::fs::read(&t.files("blobs")[0]).unwrap(), b"%PDF-1.4 small");
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await, 1);

    // A client that goes away: the server drops the request while it waits for more.
    let first = Bytes::from(format!("{start}%PDF-1.4 {}", "x".repeat(100_000)));
    let request = tokio::spawn(send(Body::from_stream(stream::iter([Ok::<_, std::io::Error>(first)]).chain(stream::pending()))));
    let wait_for = |n: usize| {
        let t = &t;
        async move {
            for _ in 0..200 {
                if t.files("blobs").len() == n {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            false
        }
    };
    assert!(wait_for(2).await, "the upload has no temporary file, so this test shows nothing");
    request.abort();
    assert!(wait_for(1).await, "the temporary file is still there");
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await + t.s.db.count("SELECT count(*) FROM blobs").await, 2);
}

/// `extract_pdf` finds the file in both places. The child process is this test program, which prints no text of a PDF, so
/// the job ends with a note about that. A file that is not found is a failure.
#[tokio::test(flavor = "multi_thread")]
async fn readers_find_new_and_old_files() {
    let t = setup().await;
    let new = t.upload(&t.a, ONE).await["id"].as_str().unwrap().to_string();
    t.old_doc("a", "old", "files/a/old.pdf", Some(TWO)).await;
    t.old_doc("a", "missing", "files/a/missing.pdf", None).await;
    assert_eq!(t.file(&t.a, &new).await, (200, ONE.to_vec()));
    assert_eq!(t.file(&t.a, "old").await, (200, TWO.to_vec()));
    assert_eq!((t.file(&t.b, "old").await.0, t.file(&t.a, "missing").await.0), (404, 404));
    for doc in ["old", "missing"] {
        jobs::enqueue(
            &mut t.s.db.pool.acquire().await.unwrap(),
            &UserId::from("a"),
            jobs::JobKind::ExtractPdf,
            doc,
            None,
            chrono::Utc::now(),
        )
        .await
        .unwrap();
    }
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(jobs::run_worker(t.s.state.clone(), jobs::Config::from_env(), stopped));
    for _ in 0..200 {
        if t.s.db.count("SELECT count(*) FROM jobs WHERE status IN ('queued', 'running')").await == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop.send(true).unwrap();
    worker.await.unwrap();
    let ended: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT doc_id, status, error FROM jobs").fetch_all(&t.s.db.pool).await.unwrap();
    for (doc, status, note) in ended {
        let wanted = if doc == "missing" { ("failed", "The file of this document is missing.") } else { ("done", "output not valid") };
        assert_eq!((status.as_str(), note.as_deref()), (wanted.0, Some(wanted.1)), "{doc}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn old_files_move_to_the_store() {
    let t = setup().await;
    let state = &t.s.state;
    assert_eq!(blobs::move_old_files(state).await.unwrap(), 0);
    let new = t.upload(&t.a, ONE).await["id"].as_str().unwrap().to_string();
    t.old_doc("a", "a1", "files/a/a1.pdf", Some(ONE)).await;
    t.old_doc("a", "a2", "files/a/a2.pdf", Some(TWO)).await;
    t.old_doc("b", "b1", "files/b/b1.pdf", Some(TWO)).await;
    t.old_doc("b", "b2", "files/b/b2.pdf", None).await;
    // From before there were users, and before the server kept the size.
    t.old_doc("a", "first", "files/first.pdf", Some(b"%PDF first")).await;
    t.s.db.run("UPDATE documents SET file_size = NULL WHERE id = 'first'").await;
    let changed = || t.s.db.count("SELECT count(DISTINCT updated_at) FROM documents");
    let times = changed().await;
    // Nothing of the user, so it stays. So does its folder.
    std::fs::write(state.data_dir.join("files/b/other.txt"), "x").unwrap();

    assert_eq!(blobs::move_old_files(state).await.unwrap(), 4);
    assert_eq!((t.files("files"), t.files("blobs").len()), (vec![state.data_dir.join("files/b/other.txt")], 3));
    assert!(!state.data_dir.join("files/a").exists() && state.data_dir.join("files").exists());
    for (token, doc, bytes) in
        [(&t.a, new.as_str(), ONE), (&t.a, "a1", ONE), (&t.a, "a2", TWO), (&t.b, "b1", TWO), (&t.a, "first", b"%PDF first")]
    {
        assert_eq!(t.file(token, doc).await, (200, bytes.to_vec()), "{doc}");
        let (hash, old, size) = t.row(doc).await;
        assert_eq!(
            (std::fs::read(blobs::path(&state.data_dir, &hash.unwrap())).unwrap().as_slice(), old, size),
            (bytes, None, Some(bytes.len() as i64))
        );
    }
    assert_eq!(t.row("b2").await, (None, Some("files/b/b2.pdf".into()), None));
    assert_eq!(t.s.db.count("SELECT count(*) FROM blobs WHERE media_type = 'application/pdf'").await, 3);
    assert_eq!(changed().await, times);
    assert_eq!(t.sweep_old().await, 0);

    // Again: nothing is left to do but the missing file, and it moves when it is back.
    assert_eq!(blobs::move_old_files(state).await.unwrap(), 0);
    assert_eq!(t.files("blobs").len(), 3);
    std::fs::write(state.data_dir.join("files/b/b2.pdf"), ONE).unwrap();
    assert_eq!(blobs::move_old_files(state).await.unwrap(), 1);
    assert_eq!((t.file(&t.b, "b2").await, t.files("blobs").len()), ((200, ONE.to_vec()), 3));
}

/// The server stopped after the file got its place in the store, and before the database knew.
#[tokio::test]
async fn a_move_that_was_cut_off_is_done_again() {
    let t = setup().await;
    let dir = &t.s.state.data_dir;
    t.old_doc("a", "x", "files/a/x.pdf", Some(b"abc")).await;
    let place = blobs::path(dir, ABC);
    std::fs::create_dir_all(place.parent().unwrap()).unwrap();
    std::fs::hard_link(dir.join("files/a/x.pdf"), &place).unwrap();
    std::fs::hard_link(dir.join("files/a/x.pdf"), dir.join("blobs/cut.tmp")).unwrap();
    blobs::clean_up(&t.s.state).await;
    assert_eq!(t.file(&t.a, "x").await, (200, b"abc".to_vec()));
    assert_eq!(blobs::move_old_files(&t.s.state).await.unwrap(), 1);
    assert_eq!((t.files("files").len(), t.files("blobs")), (0, vec![place]));
    assert_eq!(t.file(&t.a, "x").await, (200, b"abc".to_vec()));
}

/// Where a hard link is not possible, the file is copied. A symbolic link is such a case on every system that has them.
#[cfg(unix)]
#[tokio::test]
async fn a_file_that_cannot_be_linked_is_copied() {
    let t = setup().await;
    let dir = &t.s.state.data_dir;
    std::fs::write(dir.join("elsewhere"), ONE).unwrap();
    std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("files/x.pdf")).unwrap();
    t.old_doc("a", "x", "files/x.pdf", None).await;
    assert_eq!(blobs::move_old_files(&t.s.state).await.unwrap(), 1);
    let stored = t.files("blobs");
    assert!(stored.len() == 1 && std::fs::symlink_metadata(&stored[0]).unwrap().is_file());
    assert_eq!((t.file(&t.a, "x").await, t.files("files").len()), ((200, ONE.to_vec()), 0));
}

/// People read and delete their documents while the files move.
#[tokio::test(flavor = "multi_thread")]
async fn a_move_does_not_disturb_reads_and_deletes() {
    let t = setup().await;
    const N: usize = 60;
    for n in 0..N {
        t.old_doc("a", &format!("{n:02}"), &format!("files/a/{n:02}.pdf"), Some(format!("%PDF {n}").as_bytes())).await;
    }
    let state = t.s.state.clone();
    let mover = tokio::spawn(async move { blobs::move_old_files(&state).await.unwrap() });
    let mut reads = 0;
    while !mover.is_finished() {
        for n in (0..N).filter(|n| n % 3 != 0) {
            assert_eq!(t.file(&t.a, &format!("{n:02}")).await, (200, format!("%PDF {n}").into_bytes()));
            reads += 1;
        }
        for n in (0..N).filter(|n| n % 3 == 0) {
            t.s.send(Some(&t.a), "DELETE", &format!("/api/documents/{n:02}?permanent=true"), Send::Nothing).await;
        }
    }
    let moved = mover.await.unwrap();
    assert!(reads > 0 && moved >= N - N / 3, "{reads} reads, {moved} moved");
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE file_hash IS NOT NULL AND file_path IS NULL").await, (N - N / 3) as i64);
    assert!(t.files("files").is_empty());
    t.sweep_old().await;
    assert_eq!(t.files("blobs").len(), N - N / 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_storage_of_a_user() {
    let t = setup().await;
    assert_eq!((t.storage("a").await, t.storage("b").await), (0, 0));
    // Twice the same file counts once for a user, and in full for each user.
    let doc = t.upload(&t.a, ONE).await["id"].as_str().unwrap().to_string();
    t.upload(&t.a, ONE).await;
    t.upload(&t.b, ONE).await;
    t.upload(&t.b, TWO).await;
    let (one, two) = (ONE.len() as i64, TWO.len() as i64);
    assert_eq!((t.storage("a").await, t.storage("b").await), (one, one + two));
    // An image in two places of a library, and an old file.
    let image = blobs::put(&t.s.state, vec![0; 1000], "image/gif").await.unwrap();
    for url in ["https://x.example.com/1", "https://x.example.com/2"] {
        sqlx::query("INSERT INTO document_images (doc_id, user_id, url, hash) VALUES ($1, 'a', $2, $3)")
            .bind(&doc)
            .bind(url)
            .bind(&image)
            .execute(&t.s.db.pool)
            .await
            .unwrap();
    }
    t.old_doc("a", "old", "files/a/old.pdf", Some(&[1; 200])).await;
    assert_eq!((t.storage("a").await, t.storage("b").await), (one + 1200, one + two));
    blobs::move_old_files(&t.s.state).await.unwrap();
    assert_eq!(t.storage("a").await, one + 1200);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_user_leaves_the_files_of_others() {
    let t = setup().await;
    t.upload(&t.b, ONE).await;
    t.upload(&t.b, TWO).await;
    let kept = t.upload(&t.a, ONE).await["id"].as_str().unwrap().to_string();
    t.old_doc("b", "old", "files/b/old.pdf", Some(ONE)).await;
    t.s.db.run("UPDATE users SET role = 'admin' WHERE id = 'a'").await;
    let (status, text) = t.s.send(Some(&t.a), "DELETE", "/api/admin/users/b", Send::Nothing).await;
    assert_eq!(status, 200, "{text}");
    assert!(!t.s.state.data_dir.join("files/b").exists());
    assert_eq!((t.sweep_old().await, t.files("blobs").len()), (1, 1));
    assert_eq!(t.file(&t.a, &kept).await, (200, ONE.to_vec()));
}

/// Highlights of the pages and of the text are in one order: by page, and on each page those of the page first.
#[tokio::test]
async fn highlights_of_the_pages_and_of_the_text() {
    let t = setup().await;
    let doc = t.upload(&t.a, ONE).await["id"].as_str().unwrap().to_string();
    let mut text = "é".repeat(1000);
    for (at, word) in [(900, "t3"), (10, "t2"), (5, "t?")] {
        text = text.chars().take(at).chain(word.chars()).chain(text.chars().skip(at + 2)).collect();
    }
    let html = format!("<p>{text}</p>");
    sqlx::query("UPDATE documents SET status = 'ready', content_html = $1, pdf_text = 'done', url = NULL, title = 'P'")
        .bind(&html)
        .execute(&t.s.db.pool)
        .await
        .unwrap();
    let list = format!("/api/documents/{doc}/highlights");
    for (text, start, page, text_page) in [
        ("t3", 900, None, Some(3)),
        ("p2", 50, Some(2), None),
        ("t2", 10, None, Some(2)),
        ("t?", 5, None, None),
        ("p1", 70, Some(1), None),
        ("p2b", 60, Some(2), None),
    ] {
        let body = json!({ "text": text, "start_offset": start, "end_offset": start + 2, "page": page, "text_page": text_page });
        let (status, made) = t.s.json(Some(&t.a), "POST", &list, body).await;
        assert_eq!((status, &made["page"], &made["text_page"]), (200, &json!(page), &json!(text_page)));
    }
    let order = ["t?", "p1", "p2", "p2b", "t2", "t3"];
    let answer = t.s.json(Some(&t.a), "GET", &list, json!(null)).await.1;
    assert_eq!(answer.as_array().unwrap().iter().map(|h| h["text"].as_str().unwrap()).collect::<Vec<_>>(), order);
    let all = t.s.json(Some(&t.a), "GET", "/api/highlights", json!(null)).await.1;
    assert!(all.as_array().unwrap().iter().any(|h| h["text"] == "t2" && h["text_page"] == 2 && h["page"].is_null()));
    let synced = t.s.json(Some(&t.a), "GET", "/api/sync", json!(null)).await.1;
    assert!(synced["highlights"].as_array().unwrap().iter().any(|h| h["text"] == "t2" && h["text_page"] == 2));

    let row = synced["documents"].as_array().unwrap().iter().find(|d| d["id"] == doc.as_str()).unwrap().clone();
    assert_eq!((&row["pdf_text"], &row["text_size"], row.get("content_html")), (&json!("done"), &json!(html.len()), None));

    // A device gets the text, and nobody else does.
    let one = t.s.json(Some(&t.a), "GET", &format!("/api/documents/{doc}"), json!(null)).await.1;
    assert_eq!((&one["content_html"], &one["pdf_text"]), (&json!(html), &json!("done")));
    let content = t.s.json(Some(&t.a), "POST", "/api/sync/content", json!({ "ids": [doc] })).await.1;
    let content = &content["documents"][0];
    assert_eq!(
        (&content["content_html"], &content["pdf_text"], &content["file"]["size"]),
        (&json!(html), &json!("done"), &json!(ONE.len()))
    );
    // A device that has no room for the text still hears of the file.
    let less = t.s.json(Some(&t.a), "POST", "/api/sync/content", json!({ "ids": [doc], "without_text": [doc, "other"] })).await.1;
    let less = &less["documents"][0];
    assert_eq!((&less["content_html"], &less["content_rev"], &less["file"]), (&json!(""), &content["content_rev"], &content["file"]));
    assert_eq!(t.s.json(Some(&t.b), "GET", &format!("/api/documents/{doc}"), json!(null)).await.0, 404);
    assert_eq!(t.s.json(Some(&t.b), "POST", "/api/sync/content", json!({ "ids": [doc] })).await.1["documents"], json!([]));

    for bad in [
        json!({ "text": "x", "start_offset": 0, "end_offset": 1, "page": 1, "text_page": 1 }),
        json!({ "text": "x", "start_offset": 0, "end_offset": 1, "text_page": 0 }),
    ] {
        assert_eq!(t.s.json(Some(&t.a), "POST", &list, bad).await.0, 400);
    }
}

#[tokio::test]
async fn a_highlight_of_the_text_must_fit_it() {
    let t = setup().await;
    let doc = t.upload(&t.a, ONE).await["id"].as_str().unwrap().to_string();
    let list = format!("/api/documents/{doc}/highlights");
    let send = |list: String, body: Value| {
        let t = &t;
        async move {
            let (status, answer) = t.s.json(Some(&t.a), "POST", &list, body).await;
            (status, answer["error"].as_str().unwrap_or("").to_string())
        }
    };
    let at = |text: &str, start: i64, end: i64| json!({ "text": text, "start_offset": start, "end_offset": end });
    // The pages take one at any time.
    assert_eq!(send(list.clone(), json!({ "text": "x", "start_offset": 0, "end_offset": 1, "page": 1 })).await.0, 200);
    for state in [None, Some("none"), Some("failed")] {
        sqlx::query("UPDATE documents SET status = 'ready', pdf_text = $1").bind(state).execute(&t.s.db.pool).await.unwrap();
        assert_eq!(send(list.clone(), at("One", 0, 3)).await, (400, "This PDF has no text view yet.".into()), "{state:?}");
    }
    t.s.db
        .run("UPDATE documents SET pdf_text = 'truncated', content_html = '<span data-page=\"1\"></span><h2>One &amp; 😀</h2>\n<p>two</p>'")
        .await;
    // "One & 😀" has 8 UTF-16 units, then comes the line break.
    assert_eq!(send(list.clone(), at("One & 😀 two", 0, 12)).await.0, 200);
    assert_eq!(send(list.clone(), at("two", 9, 12)).await.0, 200);
    // From a text that was made again: other words, or a place behind the end of the new one.
    for (start, end) in [(8, 11), (9, 13), (1_000_000, 1_000_001)] {
        let (status, error) = send(list.clone(), at("two", start, end)).await;
        assert!(status == 409 && error.contains("Select the text again"), "{status} {error}");
    }
    assert_eq!(send(list.clone(), at("two", -3, 2)).await.0, 400);
    // An article is as it was, but it has no pages.
    t.s.db.run("INSERT INTO documents (user_id, id, title, content_html, saved_at, updated_at) VALUES ('a', 'art', '', '<p>x</p>', now(), now())").await;
    let article = "/api/documents/art/highlights".to_string();
    assert_eq!(send(article.clone(), at("other", 50, 60)).await.0, 200);
    assert_eq!(send(article, json!({ "text": "x", "start_offset": 0, "end_offset": 1, "text_page": 1 })).await.0, 400);
}

/// The two cannot cross: the highlight is in the text that stays, or it is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_highlight_while_a_newer_version_makes_the_text_again() {
    let t = setup().await;
    let doc = t.upload(&t.a, ONE).await["id"].as_str().unwrap().to_string();
    let list = format!("/api/documents/{doc}/highlights");
    let begin = || async {
        t.s.db.run("DELETE FROM highlights").await;
        t.s.db
            .run("UPDATE documents SET status = 'ready', pdf_text = 'done', pdf_text_version = 0, content_html = '<p>old text</p>'")
            .await;
    };
    let highlight = || async { t.s.json(Some(&t.a), "POST", &list, json!({ "text": "old", "start_offset": 0, "end_offset": 3 })).await.0 };
    let store = || jobs::store_view_for_test(&t.s.state, "a", &doc, "<p>new text</p>");
    // What must be there after each answer to the highlight.
    let check = |status: u16| {
        let (t, doc) = (&t, &doc);
        async move {
            let html: String =
                sqlx::query_scalar("SELECT content_html FROM documents WHERE id = $1").bind(doc).fetch_one(&t.s.db.pool).await.unwrap();
            let count = t.s.db.count("SELECT count(*) FROM highlights").await;
            match status {
                200 => assert_eq!((html.as_str(), count), ("<p>old text</p>", 1)),
                409 => assert_eq!((html.as_str(), count), ("<p>new text</p>", 0)),
                other => panic!("{other}"),
            }
        }
    };

    // One after the other, in both orders.
    begin().await;
    let status = highlight().await;
    store().await;
    assert_eq!(status, 200);
    check(status).await;
    begin().await;
    store().await;
    let status = highlight().await;
    assert_eq!(status, 409);
    check(status).await;

    // At the same time. Who is first depends on the machine, so only the result must fit.
    for round in 0..20 {
        begin().await;
        let late = |yes: bool| tokio::time::sleep(Duration::from_millis(if yes { 3 } else { 0 }));
        let (status, ()) = tokio::join!(
            async {
                late(round % 2 == 1).await;
                highlight().await
            },
            async {
                late(round % 2 == 0).await;
                store().await;
            }
        );
        check(status).await;
    }
}

#[tokio::test]
async fn somebody_waits_for_the_text_of_a_pdf() {
    let t = setup().await;
    let doc = t.upload(&t.a, ONE).await["id"].as_str().unwrap().to_string();
    let ask = format!("/api/documents/{doc}/pdf-text");
    // Its first job is there already.
    assert_eq!(t.s.json(Some(&t.a), "POST", &ask, json!(null)).await, (200, json!({ "pdf_text": null, "job": "waits" })));
    t.s.db.run("DELETE FROM jobs").await;
    t.s.db.run("UPDATE documents SET status = 'ready'").await;
    let sync = t.s.json(Some(&t.a), "GET", "/api/sync", json!(null)).await.1["upto"].clone();
    let state = || async { sqlx::query_as::<_, (String, i64)>("SELECT kind, priority FROM jobs").fetch_all(&t.s.db.pool).await.unwrap() };
    for _ in 0..2 {
        assert_eq!(t.s.json(Some(&t.a), "POST", &ask, json!(null)).await.0, 200);
        assert_eq!(state().await, [(jobs::JobKind::ReflowPdf.as_str().to_string(), jobs::PRIORITY_NORMAL)]);
    }
    t.s.db.run("UPDATE jobs SET priority = 20").await;
    assert_eq!(t.s.json(Some(&t.b), "POST", &ask, json!(null)).await.0, 404);
    assert_eq!(state().await[0].1, 20);
    assert_eq!(t.s.json(Some(&t.a), "POST", &ask, json!(null)).await.0, 200);
    assert_eq!(state().await[0].1, jobs::PRIORITY_NORMAL);
    // No device hears of it.
    assert_eq!(t.s.json(Some(&t.a), "GET", "/api/sync", json!(null)).await.1["upto"], sync);
    // A text that is there is not made again.
    t.s.db.run("DELETE FROM jobs").await;
    t.s.db.run("UPDATE documents SET pdf_text = 'none'").await;
    assert_eq!(t.s.json(Some(&t.a), "POST", &ask, json!(null)).await, (200, json!({ "pdf_text": "none", "job": "nothing" })));
    assert!(state().await.is_empty());
    // The file is not there, and then it is back.
    t.s.db.run("UPDATE documents SET pdf_text = 'failed'").await;
    let hash: String = sqlx::query_scalar("SELECT file_hash FROM documents").fetch_one(&t.s.db.pool).await.unwrap();
    let file = crate::blobs::path(&t.s.state.data_dir, &hash);
    std::fs::rename(&file, file.with_extension("away")).unwrap();
    assert_eq!(t.s.json(Some(&t.a), "POST", &ask, json!(null)).await, (200, json!({ "pdf_text": "failed", "job": "no_file" })));
    assert!(state().await.is_empty());
    std::fs::rename(file.with_extension("away"), &file).unwrap();
    assert_eq!(t.s.json(Some(&t.a), "POST", &ask, json!(null)).await, (200, json!({ "pdf_text": "failed", "job": "waits" })));
    assert_eq!(state().await.len(), 1);
    // This version tried, and could not.
    t.s.db.run("DELETE FROM jobs").await;
    sqlx::query("UPDATE documents SET pdf_text_version = $1").bind(crate::reflow::REFLOW_VERSION).execute(&t.s.db.pool).await.unwrap();
    assert_eq!(t.s.json(Some(&t.a), "POST", &ask, json!(null)).await, (200, json!({ "pdf_text": "failed", "job": "nothing" })));
}
