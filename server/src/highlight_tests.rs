//! Another range for a highlight, and highlights of images.

use crate::testdb::{TestDb, TestServer};
use serde_json::{json, Value};

const CAT: &str = "https://a.test/cat (1).png";

struct Setup {
    s: TestServer,
    a: String,
    b: String,
}

/// User `a` has the article `art` with an image, and the PDF `pdf` with a text view.
async fn setup() -> Setup {
    let s = TestServer::new(TestDb::new().await);
    let (a, b) = (s.db.user("a").await, s.db.user("b").await);
    let (a, b) = (s.session(&a).await, s.session(&b).await);
    s.db.run("INSERT INTO documents (user_id, id, title, category, status, content_html, pdf_text, saved_at, updated_at) VALUES
        ('a', 'art', 'Art', 'article', 'ready', '<p>one two three</p>', NULL, now(), now()),
        ('a', 'pdf', 'Pdf', 'pdf', 'ready', '<span data-page=\"1\"></span><p>one two</p><span data-page=\"2\"></span><p>three</p>', 'done', now(), now())")
        .await;
    Setup { s, a, b }
}

impl Setup {
    async fn call(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        self.s.json(Some(&self.a), method, path, body).await
    }

    async fn make(&self, doc: &str, body: Value) -> Value {
        let (status, made) = self.call("POST", &format!("/api/documents/{doc}/highlights"), body).await;
        assert_eq!(status, 200, "{made}");
        made
    }

    /// The row as the database has it, with its number.
    async fn row(&self, id: &str) -> Value {
        sqlx::query_scalar("SELECT to_jsonb(h) FROM highlights h WHERE id = $1").bind(id).fetch_one(&self.s.db.pool).await.unwrap()
    }
}

fn path(h: &Value) -> String {
    format!("/api/highlights/{}", h["id"].as_str().unwrap())
}

fn range(text: &str, start: i64, end: i64) -> Value {
    json!({ "text": text, "start_offset": start, "end_offset": end })
}

#[tokio::test]
async fn a_note_of_spaces_is_no_note() {
    let t = setup().await;
    let with = |note: Value| json!({ "text": "two", "start_offset": 4, "end_offset": 7, "note": note });
    for (note, stored) in
        [(json!(""), json!(null)), (json!(" \n\0 "), json!(null)), (json!(null), json!(null)), (json!(" n\n"), json!("n"))]
    {
        let h = t.make("art", with(note.clone())).await;
        assert_eq!((&h["note"], &t.row(h["id"].as_str().unwrap()).await["note"]), (&stored, &stored), "{note}");
        // An edit does the same.
        assert_eq!(t.call("PATCH", &path(&h), json!({ "note": note })).await.1["note"], stored, "{note}");
    }
}

#[tokio::test]
async fn a_new_range() {
    let t = setup().await;
    let h = t.make("art", json!({ "text": "two", "start_offset": 4, "end_offset": 7, "note": "n", "color": "blue", "tags": ["x"] })).await;
    let id = h["id"].as_str().unwrap();
    let before = t.row(id).await;
    let since = t.call("GET", "/api/sync", json!(null)).await.1["upto"].clone();

    let (status, changed) = t.call("PATCH", &path(&h), range("two\0 three", 4, 13)).await;
    assert_eq!(
        (status, &changed["text"], &changed["start_offset"], &changed["end_offset"]),
        (200, &json!("two three"), &json!(4), &json!(13))
    );
    // The rest stays.
    for field in ["id", "doc_id", "note", "color", "tags", "page", "text_page", "image", "created_at"] {
        assert_eq!(changed[field], h[field], "{field}");
    }
    assert!(t.row(id).await["rev"].as_i64() > before["rev"].as_i64());
    let news = t.call("GET", &format!("/api/sync?since={since}"), json!(null)).await.1;
    assert_eq!((&news["highlights"][0]["text"], news["highlights"].as_array().unwrap().len()), (&json!("two three"), 1));

    // Together with another change, as the queue of a client sends it.
    let mut both = range("one", 0, 3);
    both["color"] = json!("pink");
    both["add_tags"] = json!(["y"]);
    let changed = t.call("PATCH", &path(&h), both.clone()).await.1;
    assert_eq!(
        (&changed["text"], &changed["color"], &changed["tags"], &changed["note"]),
        (&json!("one"), &json!("pink"), &json!(["x", "y"]), &json!("n"))
    );
    // Twice is the same.
    assert_eq!(t.call("PATCH", &path(&h), both).await.1["text"], "one");
    // And a change of something else leaves the range.
    assert_eq!(t.call("PATCH", &path(&h), json!({ "note": "m" })).await.1["end_offset"], 3);
}

#[tokio::test]
async fn a_range_that_is_not_valid() {
    let t = setup().await;
    let h = t.make("art", range("two", 4, 7)).await;
    let before = t.row(h["id"].as_str().unwrap()).await;
    for bad in [
        json!({ "start_offset": 0 }),
        json!({ "start_offset": 0, "end_offset": 3 }),
        json!({ "end_offset": 3, "text": "one" }),
        json!({ "text": "one" }),
        json!({ "text_page": 1 }),
        json!({ "text_page": 1, "note": "n" }),
        range("", 3, 3),
        range("one", 3, 0),
        range("one", -1, 3),
        range("", 0, 3),
        range(" \0\n", 0, 3),
        // An article has no pages.
        json!({ "text": "one", "start_offset": 0, "end_offset": 3, "text_page": 1 }),
        json!({ "text": "one", "start_offset": 0, "end_offset": 3, "text_page": 0 }),
    ] {
        let (status, answer) = t.call("PATCH", &path(&h), bad.clone()).await;
        assert_eq!(status, 400, "{bad} {answer}");
    }
    // The same for a new one.
    for bad in [range("one", -1, 3), range("", 0, 3), range(" \0\n", 0, 3), range("one", 3, 3)] {
        assert_eq!(t.call("POST", "/api/documents/art/highlights", bad.clone()).await.0, 400, "{bad}");
    }
    assert_eq!(t.s.json(Some(&t.b), "PATCH", &path(&h), range("one", 0, 3)).await.0, 404);
    assert_eq!(t.call("PATCH", "/api/highlights/none", range("one", 0, 3)).await.0, 404);
    let token = t.call("POST", "/api/account/tokens", json!({ "name": "phone" })).await.1["token"].as_str().unwrap().to_string();
    assert_eq!(t.s.json(Some(&token), "PATCH", &path(&h), range("one", 0, 3)).await.0, 401);
    assert_eq!(t.row(h["id"].as_str().unwrap()).await, before);
}

#[tokio::test]
async fn a_new_range_in_a_pdf() {
    let t = setup().await;
    let on_page = t.make("pdf", json!({ "text": "x", "start_offset": 0, "end_offset": 1, "page": 1 })).await;
    let (status, answer) = t.call("PATCH", &path(&on_page), range("one", 0, 3)).await;
    assert_eq!((status, answer["error"].as_str().unwrap()), (400, "The range of a highlight on a page of a PDF cannot be changed."));
    assert_eq!(t.call("PATCH", &path(&on_page), json!({ "color": "blue" })).await.0, 200);

    // The text is "one twothree".
    let h = t.make("pdf", json!({ "text": "one", "start_offset": 0, "end_offset": 3, "text_page": 1 })).await;
    let (status, changed) =
        t.call("PATCH", &path(&h), json!({ "text": "three", "start_offset": 7, "end_offset": 12, "text_page": 2 })).await;
    assert_eq!((status, &changed["text_page"], &changed["start_offset"]), (200, &json!(2), &json!(7)));
    // Two paragraphs, with the space that a client writes between them.
    assert_eq!(t.call("PATCH", &path(&h), range("two three", 4, 12)).await.1["text_page"], json!(null));
    let before = t.row(h["id"].as_str().unwrap()).await;
    for bad in [range("three", 4, 7), range("two", 40, 43)] {
        assert_eq!(t.call("PATCH", &path(&h), bad).await.0, 409);
    }
    assert_eq!(t.row(h["id"].as_str().unwrap()).await, before);
}

#[tokio::test]
async fn a_highlight_of_an_image() {
    let t = setup().await;
    let body = json!({ "text": "A cat", "start_offset": 3, "end_offset": 3, "image": CAT, "note": "n" });
    let h = t.make("art", body.clone()).await;
    assert_eq!(
        (&h["image"], &h["start_offset"], &h["end_offset"], &h["text"], &h["note"]),
        (&json!(CAT), &json!(3), &json!(3), &json!("A cat"), &json!("n"))
    );
    for (path, list) in [("/api/documents/art/highlights", ""), ("/api/highlights", ""), ("/api/sync", "/highlights")] {
        let answer = t.call("GET", path, json!(null)).await.1;
        assert_eq!(answer.pointer(&format!("{list}/0/image")).unwrap(), CAT, "{path}");
    }
    // The list of all highlights says which copy it is, as soon as there is one.
    let hash = || async { t.call("GET", "/api/highlights", json!(null)).await.1[0].get("image_hash").cloned() };
    assert_eq!(hash().await, Some(json!(null)));
    t.s.db.run("INSERT INTO blobs (hash, size, media_type, created_at) VALUES ('abc', 1, 'image/png', now())").await;
    sqlx::query("INSERT INTO document_images (doc_id, user_id, url, hash) VALUES ('art', 'a', $1, 'abc')")
        .bind(CAT)
        .execute(&t.s.db.pool)
        .await
        .unwrap();
    assert_eq!(hash().await, Some(json!("abc")));

    // The note, the colour and the tags change as those of others, and the range does not.
    let changed = t.call("PATCH", &path(&h), json!({ "color": "pink", "tags": ["x"], "note": "" })).await.1;
    assert_eq!(
        (&changed["color"], &changed["tags"], &changed["note"], &changed["image"]),
        (&json!("pink"), &json!(["x"]), &json!(null), &json!(CAT))
    );
    assert_eq!(t.call("PATCH", &path(&h), range("one", 0, 3)).await.0, 400);

    let count = t.s.db.count("SELECT count(*) FROM highlights").await;
    let with = |field: &str, value: Value| {
        let mut b = body.clone();
        b[field] = value;
        b
    };
    let long = format!("https://a.test/{}", "x".repeat(4000));
    for bad in [
        // An empty range without an image, as before.
        with("image", json!(null)),
        with("end_offset", json!(4)),
        with("end_offset", json!(2)),
        json!({ "text": "A cat", "start_offset": -1, "end_offset": -1, "image": CAT }),
        with("image", json!("")),
        with("image", json!("cat.png")),
        with("image", json!("data:image/png;base64,AAAA")),
        with("image", json!("javascript:alert(1)")),
        with("image", json!("https://a.test/a\nb")),
        with("image", json!(long)),
        with("page", json!(1)),
        with("text_page", json!(1)),
    ] {
        let (status, answer) = t.call("POST", "/api/documents/art/highlights", bad.clone()).await;
        assert_eq!(status, 400, "{bad} {answer}");
    }
    let (status, answer) = t.call("POST", "/api/documents/pdf/highlights", body.clone()).await;
    assert_eq!((status, answer["error"].as_str().unwrap()), (400, "An image in a PDF cannot be highlighted."));
    assert_eq!(t.s.json(Some(&t.b), "POST", "/api/documents/art/highlights", body).await.0, 404);
    assert_eq!(t.s.db.count("SELECT count(*) FROM highlights").await, count);
}

#[tokio::test]
async fn how_often_it_is_reviewed() {
    let t = setup().await;
    let h = t.make("art", json!({ "text": "two", "start_offset": 4, "end_offset": 7, "note": "n" })).await;
    assert_eq!(h["review"], json!(null));
    let id = h["id"].as_str().unwrap();
    for (review, stored) in [("often", json!("often")), ("rarely", json!("rarely")), ("never", json!("never")), ("normal", json!(null))] {
        let since = t.call("GET", "/api/sync", json!(null)).await.1["upto"].clone();
        let (status, changed) = t.call("PATCH", &path(&h), json!({ "review": review })).await;
        assert_eq!((status, &changed["review"], &changed["note"], &changed["text"]), (200, &stored, &json!("n"), &json!("two")));
        let synced = t.call("GET", &format!("/api/sync?since={since}"), json!(null)).await.1;
        assert_eq!(synced["highlights"][0]["review"], stored);
    }
    // The list of those that the review never shows.
    let never = async || {
        t.call("GET", "/api/highlights?review=never", json!(null))
            .await
            .1
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["id"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(never().await, Vec::<Value>::new());
    t.call("PATCH", &path(&h), json!({ "review": "never" })).await;
    assert_eq!(never().await, [id]);
    // Another change leaves it as it is.
    t.call("PATCH", &path(&h), json!({ "review": "rarely" })).await;
    assert_eq!(t.call("PATCH", &path(&h), json!({ "color": "blue" })).await.1["review"], json!("rarely"));
    let before = t.row(id).await;
    for review in ["", "Often", "always"] {
        assert_eq!(
            t.call("PATCH", &path(&h), json!({ "review": review, "color": "pink" })).await,
            (400, json!({ "error": "review must be often, normal, rarely or never" }))
        );
    }
    assert_eq!(t.s.json(Some(&t.b), "PATCH", &path(&h), json!({ "review": "never" })).await.0, 404);
    assert_eq!(t.row(id).await, before);
    // A new one can have it, for the undo of a deletion.
    assert_eq!(
        t.make("art", json!({ "text": "one", "start_offset": 0, "end_offset": 3, "review": "never" })).await["review"],
        json!("never")
    );
    assert_eq!(
        t.call("POST", "/api/documents/art/highlights", json!({ "text": "one", "start_offset": 0, "end_offset": 3, "review": "x" }))
            .await
            .0,
        400
    );
}
