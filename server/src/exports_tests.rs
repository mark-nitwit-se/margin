//! The exports: what is in each file, that the import reads the files back, and the tickets for the downloads.

use crate::import::{self, Place};
use crate::testdb::{Send, TestDb, TestServer};
use crate::{api, auth, blobs};
use axum::http::HeaderMap;
use serde_json::{json, Value};
use std::io::{Cursor, Read};
use tower::ServiceExt;

const NO_TICKET: &str = r#"{"error":"This download link does not work any more. Start the download again in Settings."}"#;

struct Setup {
    s: TestServer,
    session: String,
}

impl Setup {
    async fn new() -> Setup {
        let s = TestServer::new(TestDb::new().await);
        let session = s.session(&s.db.user("a").await).await;
        Setup { s, session }
    }

    async fn ticket_of(&self, session: &str, what: &str) -> String {
        let (status, v) = self.s.json(Some(session), "POST", "/api/exports", json!({ "what": what })).await;
        assert_eq!(status, 200, "{v}");
        v["url"].as_str().unwrap().to_string()
    }

    async fn ticket(&self, what: &str) -> String {
        self.ticket_of(&self.session, what).await
    }

    /// The answer without its body, which has not been read yet.
    async fn open(&self, method: &str, url: &str) -> axum::response::Response {
        let req = axum::http::Request::builder().method(method).uri(url).body(axum::body::Body::empty()).unwrap();
        api::routes(&self.s.state).0.with_state(self.s.state.clone()).oneshot(req).await.unwrap()
    }

    async fn get(&self, url: &str) -> (u16, HeaderMap, Vec<u8>) {
        let res = self.open("GET", url).await;
        let (status, headers) = (res.status().as_u16(), res.headers().clone());
        (status, headers, axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec())
    }

    async fn export_of(&self, session: &str, what: &str) -> Vec<u8> {
        let (status, _, bytes) = self.get(&self.ticket_of(session, what).await).await;
        assert_eq!(status, 200);
        bytes
    }

    async fn export(&self, what: &str) -> Vec<u8> {
        self.export_of(&self.session, what).await
    }

    async fn refused(&self, url: &str) {
        let (status, _, bytes) = self.get(url).await;
        assert_eq!((status, String::from_utf8(bytes).unwrap().as_str()), (404, NO_TICKET), "{url}");
    }

    /// A document that was saved on this day of January 2026.
    async fn doc(&self, id: &str, day: u32, url: Option<&str>, title: &str) {
        sqlx::query("INSERT INTO documents (user_id, id, url, title, saved_at, updated_at) VALUES ('a', $1, $2, $3, make_timestamptz(2026, 1, $4, 10, 0, 0.123, 'UTC'), '2026-02-03T04:05:06Z')")
            .bind(id)
            .bind(url)
            .bind(title)
            .bind(day as i32)
            .execute(&self.s.db.pool)
            .await
            .unwrap();
    }

    async fn tag(&self, id: &str, name: &str) {
        sqlx::query("INSERT INTO doc_tags (doc_id, name) VALUES ($1, $2)").bind(id).bind(name).execute(&self.s.db.pool).await.unwrap();
    }

    async fn highlight(&self, doc: &str, start: i64, page: Option<i64>, text: &str, note: Option<&str>, tags: &[&str]) {
        sqlx::query("INSERT INTO highlights (id, doc_id, text, note, tags, page, start_offset, end_offset, created_at, updated_at) VALUES (gen_random_uuid()::text, $1, $2, $3, $4, $5, $6, $6 + 1, now(), now())")
            .bind(doc)
            .bind(text)
            .bind(note)
            .bind(tags)
            .bind(page)
            .bind(start)
            .execute(&self.s.db.pool)
            .await
            .unwrap();
    }

    /// Gives a document a PDF with this content.
    async fn pdf(&self, id: &str, content: &[u8]) -> String {
        let hash = blobs::put(&self.s.state, content.to_vec(), blobs::PDF).await.unwrap();
        sqlx::query("UPDATE documents SET category = 'pdf', file_hash = $2, file_size = $3 WHERE id = $1")
            .bind(id)
            .bind(&hash)
            .bind(content.len() as i64)
            .execute(&self.s.db.pool)
            .await
            .unwrap();
        hash
    }
}

/// The names and the contents of a ZIP, in its order. This also checks the checksum of each entry.
fn unzip(bytes: &[u8]) -> Vec<(String, String)> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut entry = zip.by_index(i).unwrap();
            let mut text = String::new();
            entry.read_to_string(&mut text).unwrap();
            (entry.name().unwrap().to_string(), text)
        })
        .collect()
}

fn names(bytes: &[u8]) -> Vec<String> {
    unzip(bytes).into_iter().map(|(name, _)| name).collect()
}

/// Titles that are hard for a CSV file or for the name of a file, and that name.
fn hard_titles() -> Vec<(String, String)> {
    let long = "å".repeat(300);
    let emoji = "🦀".repeat(300);
    [
        ("One, two; three", "One, two; three"),
        ("He said \"no\"", "He said no"),
        ("Two\nlines", "Two lines"),
        ("A 🦀 family 👩‍👩‍👧", "A 🦀 family 👩‍👩‍👧"),
        ("שלום עולם", "שלום עולם"),
        ("evil\u{202e}fdp.exe", "evil fdp.exe"),
        (long.as_str(), &long[..200]),
        (emoji.as_str(), &emoji[..200]),
        ("...", "Untitled"),
        ("CON", "_CON"),
        ("nul.txt", "_nul.txt"),
        ("Com1", "_Com1"),
        ("Console", "Console"),
        ("", "Untitled (doc14)"),
        ("a/b\\c:d*e?f<g>h|i", "a b c d e f g h i"),
        ("../../etc/passwd", "etc passwd"),
        (".hidden. ", "hidden"),
        ("=1+1", "=1+1"),
        ("-5 degrees", "-5 degrees"),
        ("'quoted'", "'quoted'"),
        ("'=1+1", "'=1+1"),
        ("' '=x", "' '=x"),
        ("@home", "@home"),
        ("same", "same"),
        ("Same", "Same (doc25)"),
        ("Same (doc27)", "Same (doc27)"),
        ("SAME", "SAME (doc27 2)"),
        ("ΟΔΟΣ σ", "ΟΔΟΣ σ"),
        ("οδοσ ς", "οδοσ ς (doc29)"),
    ]
    .map(|(title, name)| (title.to_string(), name.to_string()))
    .to_vec()
}

// ---------------------------------------------------------------- the files

#[tokio::test]
async fn documents_as_csv() {
    let t = Setup::new().await;
    t.doc("one", 5, Some("https://x.example.com/a?b=1,2"), "One, \"two\"").await;
    t.doc("two", 4, None, "=SUM(A1)").await;
    t.doc("three", 3, Some("https://x.example.com/c"), "Three").await;
    t.doc("feed", 2, Some("https://x.example.com/d"), "In the feed").await;
    t.doc("trash", 1, Some("https://x.example.com/e"), "In the Trash").await;
    for sql in [
        "UPDATE documents SET author = '-Ann', site_name = 'X', location = 'later', seen = TRUE, reading_progress = 0.25, furthest_progress = 0.5, word_count = 1200, published_at = '2026-01-01', note = E'Two\nlines' WHERE id = 'one'",
        "UPDATE documents SET category = 'pdf' WHERE id = 'two'",
        "UPDATE documents SET location = 'feed' WHERE id = 'feed'",
        "UPDATE documents SET deleted_at = now() WHERE id = 'trash'",
    ] {
        t.s.db.run(sql).await;
    }
    for (id, tag) in [("one", "rust"), ("one", "long read"), ("three", "a, b"), ("three", "c")] {
        t.tag(id, tag).await;
    }
    let (status, headers, bytes) = t.get(&t.ticket("documents").await).await;
    assert_eq!(status, 200);
    assert_eq!(headers["content-type"], "text/csv; charset=utf-8");
    assert_eq!(headers["content-disposition"], "attachment; filename=\"margin-documents.csv\"");
    assert_eq!(
        (&headers["cache-control"], &headers["x-content-type-options"]),
        (&"no-store".parse().unwrap(), &"nosniff".parse().unwrap())
    );
    assert_eq!(
        String::from_utf8(bytes).unwrap(),
        "\u{feff}url,title,author,site_name,category,location,tags,seen,reading_progress,furthest_progress,word_count,saved_at,published_at,note,id\n\
         \"https://x.example.com/a?b=1,2\",\"One, \"\"two\"\"\",'-Ann,X,article,later,\"long read, rust\",true,0.25,0.5,1200,2026-01-05T10:00:00.123Z,2026-01-01,\"Two\nlines\",one\n\
         ,'=SUM(A1),,,pdf,inbox,,false,0,0,0,2026-01-04T10:00:00.123Z,,,two\n\
         https://x.example.com/c,Three,,,article,inbox,\"[\"\"a, b\"\",\"\"c\"\"]\",false,0,0,0,2026-01-03T10:00:00.123Z,,,three\n"
    );
}

#[tokio::test]
async fn the_import_reads_the_csv_back() {
    let t = Setup::new().await;
    let places = ["inbox", "later", "shortlist", "archive"];
    let titles = hard_titles();
    for (i, (title, _)) in titles.iter().enumerate() {
        let id = format!("doc{}", i + 1);
        t.doc(&id, 1 + i as u32, Some(&format!("https://x.example.com/{i}")), title).await;
        sqlx::query("UPDATE documents SET location = $2, note = $3, reading_progress = 0.1 * $4, seen = $4 = 1 WHERE id = $1")
            .bind(&id)
            .bind(places[i % 4])
            .bind(title)
            .bind((i % 2) as i32)
            .execute(&t.s.db.pool)
            .await
            .unwrap();
    }
    let tags = ["a, b", "c;d", "e|f", "=1+1", "'g'", "[h]", "\"i\"", "plain", "日本"];
    for tag in tags {
        t.tag("doc1", tag).await;
    }
    for tag in ["-x", "plain"] {
        t.tag("doc2", tag).await;
    }
    t.doc("pdf", 31, None, "No address").await;
    let csv = t.export("documents").await;

    let p = import::parse(&csv, "margin-documents.csv").unwrap();
    assert_eq!(p.format.map(|f| f.id()), Some("margin"));
    // The PDF has no address, so the import cannot do anything with its row.
    assert_eq!((p.items.len(), p.invalid, p.duplicates, p.ignored), (titles.len(), 1, 0, 0));
    for (item, (i, (title, _))) in p.items.iter().rev().zip(titles.iter().enumerate()) {
        let text = Some(title.trim().to_string()).filter(|t| !t.is_empty());
        assert_eq!((&item.url, &item.title, &item.note), (&format!("https://x.example.com/{i}"), &text, &text));
        assert_eq!(item.place.location(), Some(places[i % 4]));
        assert_eq!(item.saved_at.unwrap().to_rfc3339(), format!("2026-01-{:02}T10:00:00.123+00:00", i + 1));
        assert_eq!((item.progress, item.seen), (Some(if i % 2 == 1 { 0.1 } else { 0.0 }), Some(i % 2 == 1)));
    }
    let sorted = |tags: &[String]| {
        let mut tags = tags.to_vec();
        tags.sort();
        tags
    };
    let count = p.items.len();
    assert_eq!(sorted(&p.items[count - 1].tags), sorted(&tags.map(String::from)));
    assert_eq!(p.items[count - 2].tags, ["-x", "plain"]);
    assert_eq!(p.items[count - 1].place, Place::Inbox);

    // The same through the database, into the library of someone else.
    let b = t.s.session(&t.s.db.user("b").await).await;
    let form = Send::Bytes(vec![("file", Some("margin-documents.csv"), csv)]);
    let (status, text) = t.s.send(Some(&b), "POST", "/api/import", form).await;
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!((status, &v["label"], &v["links"], &v["invalid"]), (200, &json!("Margin"), &json!(titles.len()), &json!(1)), "{v}");
    assert_eq!(t.s.json(Some(&b), "GET", "/api/imports", json!(null)).await.1[0]["label"], "Margin");
    let library = |user: &'static str| {
        let pool = t.s.db.pool.clone();
        async move {
            let rows: Vec<Value> = sqlx::query_scalar(
                "SELECT jsonb_build_array(url, CASE WHEN title = '' THEN url ELSE btrim(title) END, location, saved_at, seen, reading_progress, nullif(btrim(note), ''),
                    ARRAY(SELECT name FROM doc_tags t WHERE t.doc_id = d.id ORDER BY name))
                 FROM documents d WHERE user_id = $1 AND url IS NOT NULL ORDER BY url",
            )
            .bind(user)
            .fetch_all(&pool)
            .await
            .unwrap();
            rows
        }
    };
    assert_eq!(library("a").await, library("b").await);
}

/// A spreadsheet that splits the file at `;` must not find a formula in the middle of a text either.
#[test]
fn a_formula_after_a_separator_gets_a_mark_too() {
    use crate::exports::{read_text_cell, text_cell};
    for (text, cell) in [
        ("News;=HYPERLINK(1)", "News;'=HYPERLINK(1)"),
        ("a; \t@b\n- c\r\n+d;e", "a; \t'@b\n'- c\r\n'+d;e"),
        ("a;\"=1+1;", "a;'\"=1+1;"),
        ("=1;=2", "'=1;'=2"),
        ("a;'=1", "a;''=1"),
        ("a = b; c - d", "a = b; c - d"),
        ("", ""),
    ] {
        assert_eq!(text_cell(text), cell);
        assert_eq!(read_text_cell(cell), text);
    }
    // Every text of up to 6 of these characters comes back, and no part of a cell starts a formula.
    let signs = ['\'', '"', ';', '\n', ' ', '=', 'a'];
    let mut texts = vec![String::new()];
    for _ in 0..6 {
        texts = texts.iter().flat_map(|t| std::iter::once(t.clone()).chain(signs.iter().map(move |c| format!("{t}{c}")))).collect();
        texts.sort();
        texts.dedup();
    }
    assert!(texts.len() > 100_000);
    for text in &texts {
        let cell = text_cell(text);
        assert_eq!(&read_text_cell(&cell), text);
        assert!(!cell.split([';', '\n']).any(|part| part.trim_start_matches(['"', ' ']).starts_with('=')), "{cell:?}");
    }
}

/// The start of the file decides, not a title in it.
#[tokio::test]
async fn a_title_with_xml_does_not_make_the_csv_another_format() {
    let t = Setup::new().await;
    t.doc("one", 1, Some("https://x.example.com/1"), "How to write <opml version=\"2.0\"> and <html>").await;
    let csv = t.export("documents").await;
    for name in ["margin-documents.csv", "x.opml"] {
        let p = import::parse(&csv, name).unwrap();
        assert_eq!((p.format.unwrap().id(), p.items.len(), p.feeds.len()), ("margin", 1, 0));
    }
    let p = import::parse(b"<opml><body><outline xmlUrl=\"https://x.example.com/rss\"/></body></opml>", "a.opml").unwrap();
    assert_eq!((p.format.unwrap().id(), p.feeds.len()), ("opml", 1));
}

/// A mark before a text belongs to the text in the file of another app.
#[test]
fn only_the_own_csv_loses_the_marks() {
    let p = import::parse(b"url,title,tags\nhttps://x.example.com/1,'=1+1,\"'-a, b\"\n", "links.csv").unwrap();
    assert_eq!((p.format.unwrap().id(), p.items[0].title.as_deref()), ("csv", Some("'=1+1")));
}

#[tokio::test]
async fn feeds_as_opml() {
    let t = Setup::new().await;
    t.s.db.user("b").await;
    for (user, id, url, title, site, folder) in [
        ("a", "1", "https://x.example.com/rss?a=1&b=2", "Zoë & \"Co\" <news>", Some("https://x.example.com/?a&b"), Some("Tech & more")),
        ("a", "2", "https://y.example.com/rss", "Alone\u{1}", None, None),
        ("a", "3", "https://z.example.com/rss", "Beta", None, Some("Art")),
        ("a", "4", "https://w.example.com/rss", "Alpha", None, Some("Tech & more")),
        ("b", "5", "https://v.example.com/rss", "Not mine", None, Some("Art")),
    ] {
        sqlx::query("INSERT INTO feeds (user_id, id, url, title, site_url, folder, created_at) VALUES ($1, $2, $3, $4, $5, $6, now())")
            .bind(user)
            .bind(id)
            .bind(url)
            .bind(title)
            .bind(site)
            .bind(folder)
            .execute(&t.s.db.pool)
            .await
            .unwrap();
    }
    let (_, headers, bytes) = t.get(&t.ticket("feeds").await).await;
    assert_eq!(headers["content-type"], "text/x-opml; charset=utf-8");
    assert_eq!(headers["content-disposition"], "attachment; filename=\"margin-feeds.opml\"");
    let expected = r#"<?xml version="1.0" encoding="UTF-8"?>
<opml version="2.0">
  <head>
    <title>Margin feeds</title>
  </head>
  <body>
    <outline type="rss" text="Alone" title="Alone" xmlUrl="https://y.example.com/rss"/>
    <outline text="Art" title="Art">
      <outline type="rss" text="Beta" title="Beta" xmlUrl="https://z.example.com/rss"/>
    </outline>
    <outline text="Tech &amp; more" title="Tech &amp; more">
      <outline type="rss" text="Alpha" title="Alpha" xmlUrl="https://w.example.com/rss"/>
      <outline type="rss" text="Zoë &amp; &quot;Co&quot; &lt;news&gt;" title="Zoë &amp; &quot;Co&quot; &lt;news&gt;" xmlUrl="https://x.example.com/rss?a=1&amp;b=2" htmlUrl="https://x.example.com/?a&amp;b"/>
    </outline>
  </body>
</opml>
"#;
    assert_eq!(String::from_utf8(bytes.clone()).unwrap(), expected);

    let p = import::parse(&bytes, "margin-feeds.opml").unwrap();
    let feeds: Vec<(&str, Option<&str>, Option<&str>)> =
        p.feeds.iter().map(|f| (f.url.as_str(), f.title.as_deref(), f.folder.as_deref())).collect();
    assert_eq!(
        feeds,
        [
            ("https://y.example.com/rss", Some("Alone"), None),
            ("https://z.example.com/rss", Some("Beta"), Some("Art")),
            ("https://w.example.com/rss", Some("Alpha"), Some("Tech & more")),
            ("https://x.example.com/rss?a=1&b=2", Some("Zoë & \"Co\" <news>"), Some("Tech & more")),
        ]
    );
    assert_eq!((p.invalid, p.duplicates), (0, 0));
}

#[tokio::test]
async fn highlights_as_markdown() {
    let t = Setup::new().await;
    t.doc("one", 5, Some("https://x.example.com/a"), "A \"title\": with\\ signs").await;
    t.s.db.run("UPDATE documents SET author = E'Ann\u{2028}\nLee', note = E'My note.\n\nIn two parts.' WHERE id = 'one'").await;
    t.tag("one", "rust").await;
    t.tag("one", "to read: later").await;
    t.highlight("one", 90, Some(2), "Later on the page", None, &["#"]).await;
    t.highlight(
        "one",
        10,
        Some(2),
        "*Not* _changed_ [x](y) # > `z`",
        Some("Line one\n- line two"),
        &["idea", "two words", "two, words", "a/b_c-d", "#c++", "日本 \u{1f600}", "& &", "#"],
    )
    .await;
    t.highlight("one", 500, Some(1), "First paragraph\nwith a line break\r\n\r\nSecond paragraph", Some(""), &[]).await;
    // Of the text of a PDF. It names its page too, and comes after those of the page.
    t.highlight("one", 3, None, "From the text", None, &[]).await;
    t.s.db.run("UPDATE highlights SET text_page = 2 WHERE text = 'From the text'").await;
    // A note alone, a highlight alone, nothing, and one in the Trash. An item of the Feed counts too.
    for (id, day) in [("note", 1), ("mark", 2), ("nothing", 3), ("trash", 4)] {
        t.doc(id, day, None, id).await;
    }
    t.s.db.run("UPDATE documents SET note = 'Only a note' WHERE id = 'note'").await;
    t.s.db.run("UPDATE documents SET note = '' WHERE id = 'nothing'").await;
    t.s.db.run("UPDATE documents SET location = 'feed' WHERE id = 'mark'").await;
    t.s.db.run("UPDATE documents SET deleted_at = now() WHERE id = 'trash'").await;
    t.highlight("mark", 1, None, "Marked", None, &[]).await;
    // An image has the address of the original site.
    t.highlight("mark", 5, None, "A cat", Some("Nice"), &["pets"]).await;
    t.s.db.run("UPDATE highlights SET image = 'https://a.test/cat(1).png', end_offset = start_offset WHERE text = 'A cat'").await;
    t.highlight("trash", 1, None, "Gone", None, &[]).await;

    let (_, headers, bytes) = t.get(&t.ticket("highlights").await).await;
    assert_eq!(
        (&headers["content-type"], &headers["content-disposition"]),
        (&"application/zip".parse().unwrap(), &"attachment; filename=\"margin-highlights.zip\"".parse().unwrap())
    );
    let files = unzip(&bytes);
    let expected = r##"---
title: "A \"title\": with\\ signs"
url: "https://x.example.com/a"
author: "Ann\u2028\nLee"
saved: 2026-01-05
tags: ["rust", "to read: later"]
---

# A "title": with\ signs

Source: https://x.example.com/a

My note.

In two parts.

> First paragraph
> with a line break
>
> Second paragraph (p. 1)

> *Not* _changed_ [x](y) # > `z` (p. 2)

Line one
- line two

#idea #two-words #a/b_c-d #c #日本-😀

> Later on the page (p. 2)

> From the text (p. 2)

"##;
    assert_eq!(files[2], ("A title with signs.md".to_string(), expected.to_string()));
    assert_eq!(files[0], ("note.md".into(), "---\ntitle: \"note\"\nsaved: 2026-01-01\n---\n\n# note\n\nOnly a note\n\n".into()));
    assert_eq!(files[1], ("mark.md".into(), "---\ntitle: \"mark\"\nsaved: 2026-01-02\n---\n\n# mark\n\n> Marked\n\n> ![A cat](https://a.test/cat%281%29.png)\n\nNice\n\n#pets\n\n".into()));
    assert_eq!(files.len(), 3);
}

#[tokio::test]
async fn highlights_in_the_format_of_the_user() {
    let t = Setup::new().await;
    t.doc("one", 5, Some("https://x.example.com/a"), "One").await;
    t.tag("one", "rust").await;
    t.s.db.run("UPDATE documents SET site_name = 'Site', published_at = '2025-12-24T10:00:00Z' WHERE id = 'one'").await;
    t.highlight("one", 9, Some(2), "Second", Some("n"), &["x"]).await;
    t.highlight("one", 1, Some(2), "First", None, &[]).await;
    t.s.db.run("UPDATE highlights SET created_at = '2026-01-06T01:02:03Z', color = 'blue'").await;
    let built_in = unzip(&t.export("highlights").await);
    let properties = "---\ntitle: \"One\"\nurl: \"https://x.example.com/a\"\nsaved: 2026-01-05\ntags: [\"rust\"]\n---\n\n";
    let save = |template: Value| {
        let t = &t;
        async move { assert_eq!(t.s.json(Some(&t.session), "PUT", "/api/settings", json!({ "notebookTemplate": template })).await.0, 200) }
    };
    save(json!("{{title}} {{site}} {{published}} {{tags}}\n{{#highlights}}\n{{quote}} {{color}} {{created}}{{#note}} {{note}}{{/note}}\n{{/highlights}}\n")).await;
    let own = "One Site 2025-12-24 #rust\n> First (p. 2) blue 2026-01-06\n> Second (p. 2) blue 2026-01-06 n\n";
    assert_eq!(unzip(&t.export("highlights").await), [("One.md".to_string(), format!("{properties}{own}"))]);
    // A template with properties of its own at the top.
    save(json!("---\r\nname: {{title}}\r\n---\r\n{{count}}")).await;
    assert_eq!(unzip(&t.export("highlights").await)[0].1, "---\nname: One\n---\n2");
    // What is no good template gives the built-in format, and so does a text that gets too long.
    for template in [
        json!(""),
        json!(" \n"),
        json!("{{#note}}"),
        json!(7),
        json!(null),
        json!(["x"]),
        json!("{{#highlights}}".to_string() + &"{{note}}".repeat(400) + "{{/highlights}}"),
    ] {
        if template.as_str().is_some_and(|t| t.contains("highlights")) {
            t.s.db.run("UPDATE highlights SET note = repeat('n', 6000) WHERE text = 'Second'").await;
            let with_note = built_in[0].1.replace("(p. 2)\n\nn\n", &format!("(p. 2)\n\n{}\n", "n".repeat(6000)));
            save(template).await;
            assert_eq!(unzip(&t.export("highlights").await)[0].1, with_note);
            continue;
        }
        save(template.clone()).await;
        assert_eq!(unzip(&t.export("highlights").await), built_in, "{template}");
    }
    // The settings refuse one that is too long, but it can be there from before.
    t.s.db.run("UPDATE highlights SET note = 'n' WHERE text = 'Second'").await;
    t.s.db.run("UPDATE user_settings SET value = jsonb_build_object('notebookTemplate', repeat('a', 8001)) WHERE key = 'client'").await;
    assert_eq!(unzip(&t.export("highlights").await), built_in);
    // Each user has their own.
    let b = t.s.session(&t.s.db.user("b").await).await;
    t.s.db.run("INSERT INTO documents (user_id, id, title, note, saved_at, updated_at) VALUES ('b', 'theirs', 'Theirs', 'n', '2026-01-05', now())").await;
    save(json!("mine")).await;
    assert_eq!(unzip(&t.export_of(&b, "highlights").await)[0].1, "---\ntitle: \"Theirs\"\nsaved: 2026-01-05\n---\n\n# Theirs\n\nn\n\n");
}

#[tokio::test]
async fn uploaded_files_and_their_names() {
    let t = Setup::new().await;
    let titles = hard_titles();
    for (i, (title, _)) in titles.iter().enumerate() {
        let id = format!("doc{}", i + 1);
        t.doc(&id, 1 + i as u32, None, title).await;
        t.pdf(&id, format!("%PDF {i}").as_bytes()).await;
    }
    let expected: Vec<(String, String)> =
        titles.iter().enumerate().map(|(i, (_, name))| (format!("{name}.pdf"), format!("%PDF {i}"))).collect();
    let first = t.export("files").await;
    assert_eq!(unzip(&first), expected);
    let mut zip = zip::ZipArchive::new(Cursor::new(&first)).unwrap();
    let entry = zip.by_index(0).unwrap();
    assert_eq!(
        (entry.compression(), entry.last_modified().unwrap().to_string().as_str()),
        (zip::CompressionMethod::Stored, "2026-01-01 10:00:00")
    );
    let mut lower: Vec<String> = expected.iter().map(|(name, _)| name.to_lowercase()).collect();
    lower.sort();
    lower.dedup();
    assert_eq!(lower.len(), titles.len(), "no two names are the same on macOS or Windows");
    for (name, _) in &expected {
        assert!(name.len() <= 255 && name.trim_end_matches(".pdf").chars().count() <= 120, "{name}");
    }
    // A new document does not change the names of the others.
    t.doc("new", 31, None, "same").await;
    t.pdf("new", b"%PDF new").await;
    let again = names(&t.export("files").await);
    assert_eq!(again[..titles.len()], names(&first));
    assert_eq!(again[titles.len()], "same (new).pdf");
}

#[tokio::test]
async fn a_file_that_is_missing_does_not_stop_the_others() {
    let t = Setup::new().await;
    for (i, id) in ["old", "gone", "blob", "trash", "article"].iter().enumerate() {
        t.doc(id, 1 + i as u32, None, id).await;
    }
    // As an older version stored it, and not moved yet.
    std::fs::write(t.s.state.data_dir.join("files/old.pdf"), "%PDF old").unwrap();
    t.s.db.run("UPDATE documents SET file_path = 'files/old.pdf', file_size = 8, category = 'pdf' WHERE id = 'old'").await;
    let gone = t.pdf("gone", b"%PDF gone").await;
    t.pdf("blob", b"%PDF blob").await;
    t.pdf("trash", b"%PDF trash").await;
    t.s.db.run("UPDATE documents SET deleted_at = now() WHERE id = 'trash'").await;
    std::fs::remove_file(blobs::path(&t.s.state.data_dir, &gone)).unwrap();
    let files = unzip(&t.export("files").await);
    assert_eq!(
        files,
        [
            ("old.pdf".to_string(), "%PDF old".to_string()),
            ("blob.pdf".into(), "%PDF blob".into()),
            ("missing.txt".into(), "These files could not be read:\n\ngone.pdf\n".into()),
        ]
    );
}

/// Any other error than a file that is gone, too.
#[tokio::test]
async fn a_file_that_cannot_be_opened_does_not_stop_the_others() {
    let t = Setup::new().await;
    for (i, id) in ["folder", "loop", "good"].iter().enumerate() {
        t.doc(id, 1 + i as u32, None, id).await;
        let hash = t.pdf(id, format!("%PDF {id}").as_bytes()).await;
        let path = blobs::path(&t.s.state.data_dir, &hash);
        if *id != "good" {
            std::fs::remove_file(&path).unwrap();
        }
        match *id {
            "folder" => std::fs::create_dir(&path).unwrap(),
            // A link to itself. To open it fails with an error of its own, also for root.
            #[cfg(unix)]
            "loop" => std::os::unix::fs::symlink(&path, &path).unwrap(),
            _ => {}
        }
    }
    let files = unzip(&t.export("files").await);
    assert_eq!(
        files,
        [
            ("good.pdf".to_string(), "%PDF good".to_string()),
            ("missing.txt".into(), "These files could not be read:\n\nfolder.pdf\nloop.pdf\n".into())
        ]
    );
}

#[tokio::test]
async fn a_user_with_nothing() {
    let t = Setup::new().await;
    let counts = t.s.json(Some(&t.session), "GET", "/api/exports", json!(null)).await;
    assert_eq!(
        counts,
        (200, json!({ "documents": 0, "feeds": 0, "highlights": 0, "highlight_documents": 0, "files": 0, "files_size": 0 }))
    );
    let csv = t.export("documents").await;
    assert_eq!(String::from_utf8(csv.clone()).unwrap().lines().count(), 1);
    assert!(import::parse(&csv, "margin-documents.csv").unwrap().items.is_empty());
    assert!(String::from_utf8(t.export("feeds").await).unwrap().ends_with("  <body>\n  </body>\n</opml>\n"));
    assert!(unzip(&t.export("highlights").await).is_empty());
    assert!(unzip(&t.export("files").await).is_empty());
}

/// More than one batch of each kind.
#[tokio::test]
async fn large_exports_come_in_batches() {
    let t = Setup::new().await;
    t.s.db.run("INSERT INTO documents (user_id, id, url, title, saved_at, updated_at) SELECT 'a', 'd' || n, 'https://x.example.com/' || n, 'T', now() - n * interval '1 minute', now() FROM generate_series(1, 1201) n").await;
    t.s.db.run("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) SELECT gen_random_uuid()::text, 'd' || n, 'h' || n || '-' || m, m, m + 1, now(), now() FROM generate_series(1, 120) n, generate_series(1, 3) m").await;
    t.s.db.run("INSERT INTO feeds (user_id, id, url, title, folder, created_at) SELECT 'a', 'f' || n, 'https://x.example.com/f' || n, 'F', 'folder' || n / 700, now() FROM generate_series(1, 1201) n").await;
    let hash = blobs::put(&t.s.state, vec![b'x'; 300_000], blobs::PDF).await.unwrap();
    sqlx::query("UPDATE documents SET file_hash = $1, file_size = 300000 WHERE id IN ('d1', 'd2')")
        .bind(&hash)
        .execute(&t.s.db.pool)
        .await
        .unwrap();

    let p = import::parse(&t.export("documents").await, "x.csv").unwrap();
    assert_eq!(
        (p.items.len(), p.items[0].url.as_str(), p.items[1200].url.as_str()),
        (1201, "https://x.example.com/1", "https://x.example.com/1201")
    );
    let p = import::parse(&t.export("feeds").await, "x.opml").unwrap();
    assert_eq!((p.feeds.len(), p.feeds.iter().filter(|f| f.folder.as_deref() == Some("folder1")).count()), (1201, 502));
    let files = unzip(&t.export("highlights").await);
    assert_eq!(files.len(), 120);
    assert!(files.iter().all(|(_, text)| text.matches("\n> h").count() == 3));
    assert!(files[119].1.contains("> h1-1\n\n> h1-2\n\n> h1-3\n"));
    let files = unzip(&t.export("files").await);
    assert!(files.len() == 2 && files.iter().all(|(_, text)| text.len() == 300_000));
    let counts = t.s.json(Some(&t.session), "GET", "/api/exports", json!(null)).await.1;
    assert_eq!(
        counts,
        json!({ "documents": 1201, "feeds": 1201, "highlights": 360, "highlight_documents": 120, "files": 2, "files_size": 600_000 })
    );
}

// ---------------------------------------------------------------- tickets

#[tokio::test]
async fn a_ticket_works_once() {
    let t = Setup::new().await;
    t.doc("one", 1, None, "One").await;
    let url = t.ticket("documents").await;
    let ticket = url.strip_prefix("/api/exports/download?ticket=").unwrap();
    assert!(ticket.len() == 64 && ticket.chars().all(|c| c.is_ascii_hexdigit()));
    // The database has only the hash.
    let row: (Vec<u8>, String) =
        sqlx::query_as("SELECT token_hash, to_jsonb(t)::text FROM export_tickets t").fetch_one(&t.s.db.pool).await.unwrap();
    assert_eq!(row.0, auth::hash_token(ticket));
    assert!(!row.1.contains(ticket));

    // To look at the link does not use it up.
    assert_eq!(t.open("HEAD", &url).await.status(), 404);
    assert_eq!(t.get(&url).await.0, 200);
    t.refused(&url).await;
    // Unknown, empty, missing, twice, and the hash.
    let hash: String = row.0.iter().map(|b| format!("{b:02x}")).collect();
    let fresh = t.ticket("documents").await;
    let fresh = fresh.split_once('?').unwrap().1;
    for query in [
        &format!("?ticket={}", auth::new_token()),
        &format!("?ticket={hash}"),
        "?ticket=",
        "",
        "?other=1",
        &format!("?{fresh}&{fresh}"),
        "?ticket=%ff",
    ] {
        t.refused(&format!("/api/exports/download{query}")).await;
    }
    // A session is no ticket.
    t.refused(&format!("/api/exports/download?ticket={}", t.session)).await;
    // The address starts like the one that asked for it, so that a client stays where it is.
    let url =
        t.s.json(Some(&t.session), "POST", "/api/v1/exports", json!({ "what": "documents" })).await.1["url"].as_str().unwrap().to_string();
    assert!(url.starts_with("/api/v1/exports/download?ticket="));
    assert_eq!(t.get(&url).await.0, 200);
    t.refused(&url.replace("/api/v1/", "/api/")).await;
    assert_eq!(
        t.s.json(Some(&t.session), "POST", "/api/exports", json!({ "what": "everything" })).await,
        (400, json!({ "error": "unknown export" }))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ticket_that_is_used_many_times_at_once_gives_one_download() {
    let t = Setup::new().await;
    for _ in 0..5 {
        let url = t.ticket("documents").await;
        let all = futures_util::future::join_all((0..4).map(|_| t.get(&url))).await;
        let mut codes: Vec<u16> = all.iter().map(|a| a.0).collect();
        codes.sort();
        assert_eq!(codes, [200, 404, 404, 404]);
    }
}

#[tokio::test]
async fn a_ticket_ends_after_a_minute() {
    let t = Setup::new().await;
    let (early, late) = (t.ticket("documents").await, t.ticket("documents").await);
    t.s.db.run("UPDATE export_tickets SET expires_at = expires_at - interval '55 seconds'").await;
    assert_eq!(t.get(&early).await.0, 200);
    t.s.db.run("UPDATE export_tickets SET expires_at = expires_at - interval '6 seconds'").await;
    t.refused(&late).await;

    // Only the start has a limit. This one starts, and is read when its ticket is long gone.
    t.doc("pdf", 1, None, "Large").await;
    t.pdf("pdf", &vec![b'x'; 2_000_000]).await;
    let res = t.open("GET", &t.ticket("files").await).await;
    assert_eq!(res.status(), 200);
    t.s.db.run("DELETE FROM export_tickets").await;
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    assert_eq!(unzip(&bytes)[0].1.len(), 2_000_000);
}

#[tokio::test]
async fn a_ticket_goes_with_its_user() {
    let t = Setup::new().await;
    let admin = t.s.session(&t.s.db.user("b").await).await;
    t.s.db.run("UPDATE users SET role = 'admin' WHERE id = 'b'").await;
    let url = t.ticket("documents").await;
    // Also when only the column says that the user is off.
    t.s.db.run("UPDATE users SET disabled_at = now() WHERE id = 'a'").await;
    t.refused(&url).await;
    t.s.db.run("UPDATE users SET disabled_at = NULL WHERE id = 'a'").await;
    for disabled in [true, false] {
        assert_eq!(t.s.json(Some(&admin), "PATCH", "/api/admin/users/a", json!({ "disabled": disabled })).await.0, 200);
    }
    t.refused(&url).await;

    let session = t.s.session(&"a".into()).await;
    let url = t.ticket_of(&session, "documents").await;
    t.s.db.run("DELETE FROM users WHERE id = 'a'").await;
    t.refused(&url).await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM export_tickets").await, 0);
}

#[tokio::test]
async fn a_ticket_ends_with_the_sessions() {
    let t = Setup::new().await;
    let hash = t.s.state.auth.hash_password("the old password").await.unwrap();
    sqlx::query("UPDATE users SET password_hash = $1 WHERE id = 'a'").bind(hash).execute(&t.s.db.pool).await.unwrap();
    t.s.db.user("b").await;
    let b = t.s.session(&"b".into()).await;
    let of_b = t.ticket_of(&b, "documents").await;

    let url = t.ticket("documents").await;
    let body = json!({ "current_password": "the old password", "new_password": "the new password" });
    let changed = t.s.json(Some(&t.session), "POST", "/api/me/password", body).await;
    assert_eq!(changed.0, 200, "{}", changed.1);
    t.refused(&url).await;

    let url = t.ticket("documents").await;
    assert_eq!(t.s.json(Some(&t.session), "POST", "/api/me/sessions/end-others", json!(null)).await.0, 200);
    t.refused(&url).await;

    let url = t.ticket("documents").await;
    let other = t.s.session(&"a".into()).await;
    assert_eq!(t.s.json(Some(&other), "POST", "/api/auth/sign-out", json!(null)).await.0, 200);
    t.refused(&url).await;

    let url = t.ticket("documents").await;
    t.s.session(&"a".into()).await;
    let id: String = sqlx::query_scalar("SELECT id FROM sessions WHERE user_id = 'a' AND token_hash != $1")
        .bind(auth::hash_token(&t.session))
        .fetch_one(&t.s.db.pool)
        .await
        .unwrap();
    assert_eq!(t.s.json(Some(&t.session), "DELETE", &format!("/api/me/sessions/{id}"), json!(null)).await.0, 200);
    t.refused(&url).await;
    // Someone else keeps theirs.
    assert_eq!(t.get(&of_b).await.0, 200);
}

#[tokio::test]
async fn tickets_have_a_limit_and_are_deleted() {
    let t = Setup::new().await;
    let other = t.s.session(&t.s.db.user("b").await).await;
    let first = t.ticket("documents").await;
    for _ in 0..9 {
        t.ticket("documents").await;
    }
    let ask = || t.s.json(Some(&t.session), "POST", "/api/exports", json!({ "what": "documents" }));
    let too_many = (429, json!({ "error": "You asked for many downloads at once. Wait a minute and try again." }));
    assert_eq!(ask().await, too_many);
    // The limit is for each user, and a used ticket does not count.
    t.ticket_of(&other, "documents").await;
    assert_eq!(t.get(&first).await.0, 200);
    assert_eq!(ask().await.0, 200);
    assert_eq!(ask().await, too_many);
    // The next ticket takes the old ones of the same user away. The sweep takes those of everyone.
    t.s.db.run("UPDATE export_tickets SET expires_at = now() - interval '1 second'").await;
    assert_eq!(ask().await.0, 200);
    assert_eq!(t.s.db.count("SELECT count(*) FROM export_tickets WHERE user_id = 'a'").await, 1);
    assert_eq!(t.s.db.count("SELECT count(*) FROM export_tickets WHERE user_id = 'b'").await, 1);
    auth::prune(&mut t.s.db.pool.acquire().await.unwrap()).await.unwrap();
    assert_eq!(t.s.db.count("SELECT count(*) FROM export_tickets").await, 1);
}

#[tokio::test]
async fn an_export_has_only_the_library_of_its_user() {
    let t = Setup::new().await;
    let b = t.s.session(&t.s.db.user("b").await).await;
    t.doc("one", 1, Some("https://alice.example.com/x"), "alice").await;
    t.highlight("one", 1, None, "alice", Some("alice"), &["alice"]).await;
    t.tag("one", "alice").await;
    t.pdf("one", b"%PDF alice").await;
    t.s.db.run("INSERT INTO feeds (user_id, id, url, title, folder, created_at) VALUES ('a', 'f', 'https://alice.example.com/rss', 'alice', 'alice', now())").await;
    // The other user has one of each too.
    t.s.db.run("INSERT INTO documents (user_id, id, title, note, file_hash, saved_at, updated_at) SELECT 'b', 'two', 'bob', 'bob', file_hash, now(), now() FROM documents").await;
    t.s.db
        .run("INSERT INTO feeds (user_id, id, url, title, created_at) VALUES ('b', 'g', 'https://bob.example.com/rss', 'bob', now())")
        .await;
    for what in ["documents", "feeds", "highlights", "files"] {
        let readable = |bytes: Vec<u8>| {
            if bytes.starts_with(b"PK") {
                format!("{:?}", names(&bytes)) + &unzip(&bytes)[0].1.replace("%PDF alice", "")
            } else {
                String::from_utf8(bytes).unwrap()
            }
        };
        let (mine, theirs) = (readable(t.export(what).await), readable(t.export_of(&b, what).await));
        assert!(mine.contains("alice") && !mine.contains("bob"), "{what}: {mine}");
        assert!(theirs.contains("bob") && !theirs.contains("alice"), "{what}: {theirs}");
    }
}

#[tokio::test]
async fn a_client_that_goes_away_stops_the_export() {
    use futures_util::StreamExt;
    let t = Setup::new().await;
    t.doc("pdf", 1, None, "Large").await;
    t.pdf("pdf", &vec![b'x'; 5_000_000]).await;
    let folders = || ["", "files", "blobs"].map(|f| std::fs::read_dir(t.s.state.data_dir.join(f)).unwrap().count());
    let before = folders();
    let tasks = || tokio::runtime::Handle::current().metrics().num_alive_tasks();
    let url = t.ticket("files").await;
    // A task of the requests before can still end: the count is the idle one when it has not changed for 100 ms.
    let mut idle = tasks();
    let mut same = 0;
    while same < 10 {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        let now = tasks();
        same = if now == idle { same + 1 } else { 0 };
        idle = now;
    }
    let mut body = t.open("GET", &url).await.into_body().into_data_stream();
    assert!(!body.next().await.unwrap().unwrap().is_empty());
    assert!(tasks() > idle);
    drop(body);
    for _ in 0..100 {
        if tasks() <= idle {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(tasks() <= idle, "the export still runs");
    assert_eq!(folders(), before);
}

/// An export that fails in the middle must not look like a complete file.
#[tokio::test]
async fn an_export_that_fails_breaks_the_download() {
    let t = Setup::new().await;
    t.doc("one", 1, None, "One").await;
    let res = t.open("GET", &t.ticket("documents").await).await;
    assert_eq!(res.status(), 200);
    // The task runs when this test waits, so the table is gone by then.
    sqlx::query("ALTER TABLE doc_tags RENAME TO x").execute(&t.s.db.pool).await.unwrap();
    assert!(axum::body::to_bytes(res.into_body(), usize::MAX).await.is_err());
}
