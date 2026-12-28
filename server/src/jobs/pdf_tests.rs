use super::*;
use crate::jobs::queue::tests::{db, t0};
use crate::jobs::queue::{claim_next, enqueue_with, Target};
use crate::jobs::worker::give_up;
use crate::jobs::{imported_pdf_payload, title_payload, PRIORITY_IMAGES_LOW};

fn safe(html: &str) -> SafeHtml {
    parser::sanitize_pdf_text(html)
}

fn output(text: &str, pages: usize, failed_pages: usize) -> PdfOutput {
    PdfOutput {
        title: Some("From the PDF".into()),
        text: text.into(),
        pages,
        failed_pages,
        view: PdfView { html: Some(format!("<p>{text}</p>")), state: "done".into() }.into(),
    }
}

/// The title of a PDF after its text was read. The PDF itself says "From the PDF".
#[tokio::test]
async fn the_title_of_a_pdf_replaces_a_file_name_but_not_an_imported_title() {
    let db = db().await;
    let state = crate::testdb::state(&db);
    let url = "https://x.example.com/a.pdf";
    for (title, payload, expected) in [
        ("file name", title_payload("file name"), "From the PDF"),
        ("Renamed", title_payload("file name"), "Renamed"),
        ("From the CSV", imported_pdf_payload("From the CSV", Some(url)), "From the CSV"),
        (url, imported_pdf_payload(url, Some(url)), "From the PDF"),
    ] {
        sqlx::query("UPDATE documents SET title = $1 WHERE id = 'a'").bind(title).execute(&db.pool).await.unwrap();
        let job = {
            let conn = &mut *db.pool.acquire().await.unwrap();
            enqueue(conn, &db.owner, JobKind::ExtractPdf, "a", Some(&payload), t0()).await.unwrap();
            claim_next(conn, t0(), &[]).await.unwrap().unwrap()
        };
        let text = output("words", 2, 1);
        let note = text.note();
        assert!(note.is_some());
        assert_eq!(store_pdf_text(&state, &job, title, text).await.unwrap(), note);
        let stored: Option<String> =
            sqlx::query_scalar("SELECT error FROM jobs WHERE id = $1 AND status = 'done'").bind(job.id).fetch_one(&db.pool).await.unwrap();
        assert_eq!(stored, note);
        let now: String = sqlx::query_scalar("SELECT title FROM documents WHERE id = 'a'").fetch_one(&db.pool).await.unwrap();
        assert_eq!(now, expected);
    }
    let _ = std::fs::remove_dir_all(&state.data_dir);
}

/// The user can edit a PDF while its text is read, and a PDF from an import can be read again later.
#[tokio::test]
async fn the_text_of_a_pdf_leaves_what_the_user_edited() {
    let db = db().await;
    let state = crate::testdb::state(&db);
    // The title is the one that the job started with, so only `edited_fields` can protect it.
    db.run("UPDATE documents SET title = 'file name', excerpt = 'Mine', author = 'Quokka', edited_fields = '{title,excerpt,author}' WHERE id = 'a'").await;
    for (doc, expected) in [("a", ("file name", Some("Mine"), Some("Quokka"))), ("b", ("From the PDF", Some("words"), None))] {
        let job = {
            let conn = &mut *db.pool.acquire().await.unwrap();
            enqueue(conn, &db.owner, JobKind::ExtractPdf, doc, Some(&title_payload(if doc == "a" { "file name" } else { "b" })), t0())
                .await
                .unwrap();
            claim_next(conn, t0(), &[]).await.unwrap().unwrap()
        };
        store_pdf_text(&state, &job, if doc == "a" { "file name" } else { "b" }, output("words", 1, 0)).await.unwrap();
        let row: (String, Option<String>, Option<String>) =
            sqlx::query_as("SELECT title, excerpt, author FROM documents WHERE id = $1 AND status = 'ready'")
                .bind(doc)
                .fetch_one(&db.pool)
                .await
                .unwrap();
        assert_eq!((row.0.as_str(), row.1.as_deref(), row.2.as_deref()), expected);
    }
    // The search keeps the author.
    assert_eq!(
        db.count("SELECT count(*) FROM document_search WHERE doc_id = 'a' AND tsv @@ to_tsquery('simple', 'quokka & words')").await,
        1
    );
    let _ = std::fs::remove_dir_all(&state.data_dir);
}

/// One version makes the text view of a PDF once. A job that comes later changes nothing of the document.
#[tokio::test]
async fn a_text_view_is_made_again_only_by_a_newer_version_and_without_highlights() {
    let db = db().await;
    let state = crate::testdb::state(&db);
    db.run("UPDATE documents SET category = 'pdf', title = 'a', excerpt = 'Old', word_count = 7, reading_progress = 0.4, furthest_progress = 0.6, updated_at = '2020-01-01' WHERE id = 'a'").await;
    type Row = (String, Option<String>, Option<i32>, i64);
    let row = || async {
        sqlx::query_as::<_, Row>("SELECT content_html, pdf_text, pdf_text_version, content_rev FROM documents WHERE id = 'a'")
            .fetch_one(&db.pool)
            .await
            .unwrap()
    };
    let store = |html: Option<&'static str>, state: &'static str| {
        let db = &db;
        async move {
            store_reflow(&mut db.pool.acquire().await.unwrap(), &db.owner, "a", html.map(safe).as_ref(), state).await.unwrap();
        }
    };
    let older = || db.run("UPDATE documents SET pdf_text_version = 0 WHERE id = 'a'");
    let before = row().await;
    assert_eq!((before.1, before.2), (None, None));
    // A failure can still become a text, because nobody can have a highlight in it.
    store(None, "failed").await;
    assert_eq!(row().await.1.as_deref(), Some("failed"));
    store(Some("<p>one</p>"), "truncated").await;
    let first = row().await;
    assert_eq!((first.0.as_str(), first.1.as_deref(), first.2), ("<p>one</p>", Some("truncated"), Some(reflow::REFLOW_VERSION)));
    assert!(first.3 > before.3);
    // The same version never does it again.
    for (html, state) in [(Some("<p>two</p>"), "done"), (None, "failed"), (None, "none")] {
        store(html, state).await;
    }
    assert_eq!(row().await, first);
    // A newer one does, and a highlight on a page does not matter.
    db.run("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, page, created_at, updated_at) VALUES ('p', 'a', 'x', 0, 1, 1, now(), now())").await;
    older().await;
    store(Some("<p>two</p>"), "done").await;
    let second = row().await;
    assert_eq!((second.0.as_str(), second.1.as_deref(), second.2), ("<p>two</p>", Some("done"), Some(reflow::REFLOW_VERSION)));
    assert!(second.3 > first.3);
    // If it fails, the old text stays, and this version does not try again.
    older().await;
    store(None, "failed").await;
    assert_eq!(row().await, second);
    // A highlight in the text holds it.
    db.run("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) VALUES ('t', 'a', 'two', 0, 3, now(), now())").await;
    older().await;
    store(Some("<p>three</p>"), "done").await;
    assert_eq!((row().await.0.as_str(), row().await.3), ("<p>two</p>", second.3));
    // Only the text view.
    assert_eq!(db.count("SELECT count(*) FROM documents WHERE id = 'a' AND title = 'a' AND excerpt = 'Old' AND word_count = 7 AND updated_at = '2020-01-01' AND reading_progress = 0.4 AND furthest_progress = 0.6").await, 1);
    // The search text can be read again, for a document that failed.
    let job = {
        let conn = &mut *db.pool.acquire().await.unwrap();
        enqueue(conn, &db.owner, JobKind::ExtractPdf, "a", None, t0()).await.unwrap();
        claim_next(conn, t0(), &[]).await.unwrap().unwrap()
    };
    store_pdf_text(&state, &job, "a", output("words", 1, 0)).await.unwrap();
    assert_eq!(row().await.0, "<p>two</p>");
    // An article has none.
    store_reflow(&mut db.pool.acquire().await.unwrap(), &db.owner, "b", Some(&safe("<p>x</p>")), "done").await.unwrap();
    assert_eq!(db.count("SELECT count(*) FROM documents WHERE id = 'b' AND pdf_text IS NULL AND content_html = ''").await, 1);
    let _ = std::fs::remove_dir_all(&state.data_dir);
}

/// A new version that finds clearly less has lost something.
#[tokio::test]
async fn a_much_shorter_text_does_not_replace_the_old_one() {
    assert_eq!(letters("<p title=\"no\">a b, 1</p>\n<span data-page=\"3\"></span>é"), 4);
    let db = db().await;
    let store = |html: &'static str| {
        let db = &db;
        async move {
            db.run("UPDATE documents SET category = 'pdf', content_html = '<p>0123456789</p>', pdf_text = 'done', pdf_text_version = 1, pdf_search_version = 1 WHERE id = 'a'").await;
            let stored = store_reflow(&mut db.pool.acquire().await.unwrap(), &db.owner, "a", Some(&safe(html)), "done").await.unwrap();
            let row: (String, i32, i32) =
                sqlx::query_as("SELECT content_html, pdf_text_version, pdf_search_version FROM documents WHERE id = 'a'")
                    .fetch_one(&db.pool)
                    .await
                    .unwrap();
            // It counts as the attempt of this version.
            assert_eq!((row.1, row.2), (reflow::REFLOW_VERSION, reflow::REFLOW_VERSION));
            (stored, row.0)
        }
    };
    assert_eq!(store("<p class=\"long\">0123456</p>").await, (Stored::TooShort, "<p>0123456789</p>".into()));
    assert_eq!(store("<p>01234567</p>").await, (Stored::New, "<p>01234567</p>".into()));
}

/// The new search text of an old PDF, whatever becomes of its view.
#[tokio::test]
async fn the_search_text_of_an_old_pdf_is_made_again() {
    let db = db().await;
    let state = crate::testdb::state(&db);
    std::fs::create_dir_all(&state.data_dir).unwrap();
    std::fs::write(state.data_dir.join("x"), "x").unwrap();
    let old = "a seer of wals and more words";
    let new = "a seller of walls and more words";
    let reset = |excerpt: &'static str, edited: &'static str| {
        let db = &db;
        async move {
            sqlx::query("UPDATE documents SET category = 'pdf', status = 'ready', file_path = 'x', title = 'Mine', author = 'Quokka', excerpt = $1, edited_fields = string_to_array($2, ','), word_count = 1, content_html = '<p>x</p>', pdf_text = 'done', pdf_text_version = 1, pdf_search_version = NULL WHERE id = 'a'")
                .bind(excerpt).bind(edited).execute(&db.pool).await.unwrap();
            db::index_doc(&mut db.pool.acquire().await.unwrap(), "a", "Mine", Some("Quokka"), old).await.unwrap();
        }
    };
    let store = |text: &'static str| {
        let db = &db;
        async move { store_search_text(&mut db.pool.acquire().await.unwrap(), &db.owner, "a", text).await.unwrap() }
    };
    let row = || async {
        sqlx::query_as::<_, (String, Option<String>, i64)>("SELECT title, excerpt, word_count FROM documents WHERE id = 'a'")
            .fetch_one(&db.pool)
            .await
            .unwrap()
    };
    let found = "SELECT count(*) FROM document_search WHERE doc_id = 'a' AND tsv @@ to_tsquery('simple', 'quokka & mine & seller & walls')";
    // The excerpt goes along if the server made it from the old text and the user did not edit it.
    for (excerpt, edited, after) in [(old, "", new), (old, "excerpt", old), ("Of an import", "", "Of an import")] {
        reset(excerpt, edited).await;
        store(new).await;
        assert_eq!(row().await, ("Mine".into(), Some(after.into()), 7));
        assert_eq!(db.count(found).await, 1);
    }
    // Nothing new, nothing at all, or much less.
    let rev = db.count("SELECT rev FROM documents WHERE id = 'a'").await;
    for text in [new, "", " ", "a seller"] {
        store(text).await;
    }
    assert_eq!((db.count(found).await, db.count("SELECT rev FROM documents WHERE id = 'a'").await), (1, rev));
    // Not the document of another user.
    store_search_text(&mut db.pool.acquire().await.unwrap(), &UserId::from("nobody"), "a", "other words that are long enough")
        .await
        .unwrap();
    assert_eq!(db.count(found).await, 1);

    // A highlight holds the view. The search text is made again once for each version, and the view when the highlight is gone.
    reset(old, "").await;
    db.run("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) VALUES ('t', 'a', 'x', 0, 1, now(), now())").await;
    assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap().queued, 1);
    db.run("DELETE FROM jobs").await;
    assert_eq!(
        store_reflow(&mut db.pool.acquire().await.unwrap(), &db.owner, "a", Some(&safe("<p>new</p>")), "done").await.unwrap(),
        Stored::Old
    );
    assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap().queued, 0);
    assert_eq!(db.count("SELECT count(*) FROM documents WHERE id = 'a' AND content_html = '<p>x</p>' AND pdf_text_version = 1").await, 1);
    db.run("DELETE FROM highlights").await;
    assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap().queued, 1);
    let _ = std::fs::remove_dir_all(&state.data_dir);
}

#[tokio::test]
async fn old_pdfs_get_their_text_view_after_everything_else() {
    let db = db().await;
    let state = crate::testdb::state(&db);
    std::fs::create_dir_all(&state.data_dir).unwrap();
    std::fs::write(state.data_dir.join("x"), "x").unwrap();
    db.run("INSERT INTO documents (user_id, id, title, category, file_path, status, pdf_text, pdf_text_version, deleted_at, saved_at, updated_at)
            SELECT (SELECT user_id FROM documents WHERE id = 'a'), id, id, category, path, status, pdf_text, version, deleted, now(), now() FROM (VALUES
                ('old', 'pdf', 'x', 'ready', NULL, NULL::int, NULL::timestamptz), ('trash', 'pdf', 'x', 'ready', NULL, NULL, now()),
                ('scan', 'pdf', 'x', 'ready', 'none', 2, NULL), ('has', 'pdf', 'x', 'ready', 'done', 2, NULL), ('bad', 'pdf', 'x', 'ready', 'failed', 2, NULL),
                ('has0', 'pdf', 'x', 'ready', 'done', 1, NULL), ('bad0', 'pdf', 'x', 'ready', 'failed', 1, NULL), ('marked0', 'pdf', 'x', 'ready', 'done', 1, NULL),
                ('new', 'pdf', 'x', 'processing', NULL, NULL, NULL), ('nofile', 'pdf', NULL, 'ready', NULL, NULL, NULL), ('lost', 'pdf', 'y', 'ready', NULL, NULL, NULL),
                ('text', 'article', NULL, 'ready', NULL, NULL, NULL)) AS n (id, category, path, status, pdf_text, version, deleted)").await;
    db.run("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) VALUES ('t', 'marked0', 'x', 0, 1, now(), now())").await;
    assert_eq!(reflow::REFLOW_VERSION, 2, "change the versions above");
    // The view of `marked0` stays, but its search text is made again.
    assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap(), OldPdfs { queued: 5, no_file: 2, no_folder: false });
    assert_eq!(db.count("SELECT count(*) FROM documents WHERE id IN ('nofile', 'lost') AND pdf_text = 'failed' AND pdf_text_version IS NULL AND status = 'ready'").await, 2);
    // The next start finds the same jobs.
    assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap(), OldPdfs { queued: 0, no_file: 2, no_folder: false });
    assert_eq!(db.count("SELECT count(*) FROM jobs").await, 5);
    let conn = &mut *db.pool.acquire().await.unwrap();
    enqueue_with(conn, &db.owner, JobKind::FetchImages, Target::Doc("b"), None, PRIORITY_IMAGES_LOW, t0()).await.unwrap();
    // Somebody opened this one.
    for (doc, job) in [
        ("trash", TextJob::Waits),
        ("trash", TextJob::Waits),
        ("lost", TextJob::NoFile),
        ("nofile", TextJob::NoFile),
        ("bad", TextJob::Nothing),
        ("has0", TextJob::Nothing),
        ("scan", TextJob::Nothing),
        ("text", TextJob::Nothing),
    ] {
        assert_eq!(hurry_pdf_text(&state, conn, &db.owner, doc, t0()).await.unwrap(), job, "{doc}");
    }
    let mut order = vec![];
    while let Some(job) = claim_next(conn, t0(), &[]).await.unwrap() {
        order.push(job);
    }
    assert_eq!((order[0].doc(), order[1].kind()), ("trash", Some(JobKind::FetchImages)));
    let mut rest: Vec<&str> = order[2..].iter().map(|j| j.doc()).collect();
    rest.sort();
    assert_eq!(rest, ["bad0", "has0", "marked0", "old"]);
    // After the last attempt the document is still ready.
    let old = order.iter().find(|j| j.doc() == "old").unwrap();
    give_up(conn, old, "no", t0()).await.unwrap();
    assert_eq!(db.count("SELECT count(*) FROM documents WHERE id = 'old' AND status = 'ready' AND error IS NULL AND pdf_text = 'failed' AND pdf_text_version IS NULL").await, 1);
    let _ = std::fs::remove_dir_all(&state.data_dir);
}

/// A missing file says nothing about the PDF: the next start looks again.
#[tokio::test]
async fn a_pdf_without_its_file_is_tried_when_the_file_is_back() {
    for (count, no_folder) in [(3, false), (5, true)] {
        let db = db().await;
        let state = crate::testdb::state(&db);
        std::fs::create_dir_all(&state.data_dir).unwrap();
        sqlx::query("INSERT INTO documents (user_id, id, title, category, file_path, saved_at, updated_at) SELECT owner(), 'p' || i, '', 'pdf', 'f' || i, now(), now() FROM generate_series(1, $1) i")
            .bind(count as i32)
            .execute(&db.pool)
            .await
            .unwrap();
        db.run("UPDATE documents SET pdf_text = 'done', content_html = '<p>x</p>', pdf_text_version = 0 WHERE id = 'p2'").await;
        let missing = OldPdfs { queued: 0, no_file: count, no_folder };
        assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap(), missing);
        let revs = db.count("SELECT sum(rev)::bigint FROM documents").await;
        assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap(), missing);
        assert_eq!(db.count("SELECT sum(rev)::bigint FROM documents").await, revs, "a start that finds nothing new changes no row");
        assert_eq!(db.count("SELECT count(*) FROM jobs").await, 0);
        assert_eq!(
            db.count("SELECT count(*) FROM documents WHERE category = 'pdf' AND pdf_text = 'failed' AND pdf_text_version IS NULL").await,
            count as i64 - 1
        );
        assert_eq!(db.count("SELECT count(*) FROM documents WHERE id = 'p2' AND pdf_text = 'done' AND pdf_text_version = 0").await, 1);
        for i in 1..=count {
            std::fs::write(state.data_dir.join(format!("f{i}")), "x").unwrap();
        }
        // Somebody asks before the next start.
        assert_eq!(hurry_pdf_text(&state, &mut db.pool.acquire().await.unwrap(), &db.owner, "p1", t0()).await.unwrap(), TextJob::Waits);
        assert_eq!(enqueue_old_pdfs(&state, t0()).await.unwrap(), OldPdfs { queued: count - 1, ..Default::default() });
        store_reflow(&mut db.pool.acquire().await.unwrap(), &db.owner, "p1", Some(&safe("<p>y</p>")), "done").await.unwrap();
        assert_eq!(db.count("SELECT count(*) FROM documents WHERE id = 'p1' AND pdf_text = 'done' AND pdf_text_version = 2").await, 1);
        let _ = std::fs::remove_dir_all(&state.data_dir);
    }
}

#[test]
fn a_layout_that_takes_too_long_costs_only_the_text_view() {
    let made = |html: &str, truncated| Some(reflow::Reflowed { html: html.into(), truncated });
    let quick = |whole, r| layout(StdDuration::from_secs(5), whole, move || r);
    assert_eq!(quick(true, made("x", false)), PdfView { html: Some("x".into()), state: "done".into() });
    assert_eq!(quick(true, made("x", true)).state, "truncated");
    assert_eq!((quick(true, None).state.as_str(), quick(false, None).state.as_str()), ("none", "failed"));
    let start = std::time::Instant::now();
    let slow = layout(StdDuration::from_millis(50), true, || {
        std::thread::sleep(StdDuration::from_secs(3));
        None
    });
    assert_eq!(slow, PdfView::default());
    assert!(start.elapsed() < StdDuration::from_secs(2));
    assert_eq!(layout(StdDuration::from_secs(5), true, || panic!("a mistake")), PdfView::default());
}

#[tokio::test]
async fn the_search_text_of_a_reader_that_is_stopped_counts() {
    let run = |script: &'static str, ms| async move {
        let child = tokio::process::Command::new("sh")
            .args(["-c", script])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let out = read_output(child, StdDuration::from_millis(ms)).await.unwrap();
        (
            out.status.map(|s| s.success()),
            parse_output(&out.stdout).map(|p| (p.text, p.view.state, p.view.html.map(|html| html.to_string()))),
        )
    };
    let words = |state: &str, html: Option<&str>| Some(("words".to_string(), state.to_string(), html.map(String::from)));
    let both = r#"echo '{"title":null,"text":"words"}'; echo '{"html":"<p onclick=\"x\">y</p>","state":"done"}'"#;
    assert_eq!(run(both, 10_000).await, (Some(true), words("done", Some("<p>y</p>"))));
    // Too slow, killed from outside, and cut in the middle of the second line.
    assert_eq!(run(r#"echo '{"title":null,"text":"words"}'; exec sleep 20"#, 700).await, (None, words("failed", None)));
    assert_eq!(run(r#"echo '{"title":null,"text":"words"}'; kill -9 $$"#, 10_000).await, (Some(false), words("failed", None)));
    assert_eq!(run(r#"echo '{"title":null,"text":"words"}'; printf '{"html":"<p>'"#, 10_000).await.1, words("failed", None));
    assert_eq!(run(r#"printf '{"title":null'; exit 1"#, 10_000).await, (Some(false), None));
    assert_eq!(run("exec sleep 20", 200).await, (None, None));
}

#[test]
fn the_note_of_a_pdf_with_bad_pages() {
    let note = |json: &str| serde_json::from_str::<PdfOutput>(json).unwrap().note();
    assert_eq!(
        note(r#"{"title":null,"text":"a","pages":58,"failed_pages":2}"#).as_deref(),
        Some("2 of 58 pages gave no text or only a part of it")
    );
    assert_eq!(note(r#"{"title":null,"text":"a","pages":58,"failed_pages":0}"#), None);
    assert_eq!(note(r#"{"title":null,"text":"a"}"#), None);
}

#[test]
fn text_is_capped_at_a_character_boundary() {
    assert_eq!(cap_text("abc".into(), 10), "abc");
    assert_eq!(cap_text("abcdef".into(), 3), "abc");
    assert_eq!(cap_text("aé".into(), 2), "a");
}
