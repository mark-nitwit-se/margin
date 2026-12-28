//! `GET /notebooks`, the pages of `GET /highlights`, and the start of an id in the list of documents.

use crate::notebooks::{MAX_ANSWER, MAX_HIGHLIGHTS, MAX_REMOVED};
use crate::testdb::{TestDb, TestServer};
use serde_json::{json, Value};

struct Setup {
    s: TestServer,
    session: String,
    /// It reads, and changes nothing.
    token: String,
}

/// User `a` with the articles `d1` to `d4` and one highlight in `d1` and `d2`. User `b` has `other` with a note.
async fn setup() -> Setup {
    let s = TestServer::new(TestDb::new().await);
    let session = s.session(&s.db.user("a").await).await;
    s.db.user("b").await;
    let token = s.json(Some(&session), "POST", "/api/v1/account/tokens", json!({ "name": "x", "scope": "read" })).await.1["token"]
        .as_str()
        .unwrap()
        .to_string();
    s.db.run("INSERT INTO documents (user_id, id, title, status, content_html, note, saved_at, updated_at) VALUES
        ('a', 'd1', 'One', 'ready', '<p>one two three</p>', NULL, now(), now()), ('a', 'd2', 'Two', 'ready', '<p>one two</p>', NULL, now(), now()),
        ('a', 'd3', 'Three', 'ready', '<p>one two</p>', NULL, now(), now()), ('a', 'd4', 'Four', 'ready', '<p>one two</p>', '', now(), now()),
        ('b', 'other', 'Other', 'ready', '<p>one two</p>', 'secret', now(), now())")
        .await;
    let t = Setup { s, session, token };
    for doc in ["d1", "d2"] {
        t.mark(doc).await;
    }
    t
}

impl Setup {
    async fn call(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, v) = self.s.json(Some(&self.session), method, &format!("/api/v1{path}"), body).await;
        assert_eq!(status, 200, "{method} {path}: {v}");
        v
    }

    /// With the token.
    async fn read(&self, path: &str) -> Value {
        let (status, v) = self.s.json(Some(&self.token), "GET", &format!("/api/v1{path}"), json!(null)).await;
        assert_eq!(status, 200, "{path}: {v}");
        v
    }

    async fn mark(&self, doc: &str) -> String {
        let body = json!({ "text": "one", "start_offset": 0, "end_offset": 3 });
        self.call("POST", &format!("/documents/{doc}/highlights"), body).await["id"].as_str().unwrap().into()
    }

    async fn now(&self) -> String {
        self.read("/notebooks?limit=1").await["now"].as_str().unwrap().into()
    }

    /// The ids of the notebooks that changed, the removed ids, and the next `now`.
    async fn since(&self, now: &str) -> (Vec<String>, Vec<String>, String) {
        let v = self.read(&format!("/notebooks?changed_after={now}")).await;
        assert_eq!((&v["complete"], &v["next"]), (&json!(true), &json!(null)));
        (ids(&v["notebooks"]), serde_json::from_value(v["removed"].clone()).unwrap(), v["now"].as_str().unwrap().into())
    }
}

fn ids(rows: &Value) -> Vec<String> {
    rows.as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn what_changed_since_the_last_time() {
    let t = setup().await;
    let all = t.read("/notebooks").await;
    assert_eq!((ids(&all["notebooks"]), &all["removed"], &all["next"]), (vec!["d1".into(), "d2".into()], &json!([]), &json!(null)));
    let mut now = all["now"].as_str().unwrap().to_string();
    assert_eq!(t.since(&now).await, (vec![], vec![], now.clone()), "nothing changed, and `now` stays");

    let second = t.mark("d1").await;
    let h = format!("/highlights/{second}");
    // Each change, and what it gives.
    for (method, path, body, changed, removed) in [
        ("PATCH", h.as_str(), json!({ "note": "n" }), "d1", ""),
        ("PATCH", &h, json!({ "color": "blue" }), "d1", ""),
        ("PATCH", &h, json!({ "add_tags": ["x"] }), "d1", ""),
        ("PATCH", &h, json!({ "text": "two", "start_offset": 4, "end_offset": 7 }), "d1", ""),
        ("DELETE", &h, json!(null), "d1", ""),
        ("PATCH", "/documents/d2", json!({ "note": "of the document" }), "d2", ""),
        ("PATCH", "/documents/d2", json!({ "title": "New" }), "d2", ""),
        ("PATCH", "/documents/d2", json!({ "add_tags": ["work"] }), "d2", ""),
        ("PATCH", "/documents/d2", json!({ "remove_tags": ["work"] }), "d2", ""),
        // Only a note.
        ("PATCH", "/documents/d3", json!({ "note": "alone" }), "d3", ""),
        ("PATCH", "/documents/d3", json!({ "note": "" }), "", "d3"),
        // This one never had a notebook, and nobody can tell.
        ("PATCH", "/documents/d4", json!({ "location": "later" }), "", "d4"),
        ("DELETE", "/documents/d2", json!(null), "", "d2"),
        ("POST", "/documents/d2/restore", json!(null), "d2", ""),
        ("DELETE", "/documents/d2", json!(null), "", "d2"),
        ("DELETE", "/documents/d2?permanent=true", json!(null), "", "d2"),
    ] {
        t.call(method, path, body.clone()).await;
        let (was, gone, next) = t.since(&now).await;
        assert_eq!((was.join(" "), gone.join(" ")), (changed.to_string(), removed.to_string()), "{method} {path} {body}");
        assert!(next > now, "{method} {path} {body}");
        now = next;
    }
    // The last highlight of a document.
    let last = ids(&t.read("/documents/d1/highlights").await).remove(0);
    t.call("DELETE", &format!("/highlights/{last}"), json!(null)).await;
    assert_eq!(t.since(&now).await.1, ["d1"]);
    // The other user did something in the meantime, and nothing of it is here.
    t.s.db.run("UPDATE documents SET note = 'new secret' WHERE id = 'other'").await;
    let all = t.read("/notebooks?changed_after=2026-01-01T00:00:00Z&user_id=b").await.to_string();
    assert!(!all.contains("other") && !all.contains("secret"), "{all}");
}

/// A change that is not stored yet when somebody asks is in the next answer, although it began before.
#[tokio::test]
async fn a_change_that_ends_later_is_not_missed() {
    let t = setup().await;
    let mut tx = t.s.db.pool.begin().await.unwrap();
    sqlx::query("UPDATE documents SET note = 'slow', updated_at = now() WHERE id = 'd3'").execute(&mut *tx).await.unwrap();
    let now = t.now().await;
    assert_eq!(t.since(&now).await.0, Vec::<String>::new());
    tx.commit().await.unwrap();
    assert_eq!(t.since(&now).await.0, ["d3"]);
}

#[tokio::test]
async fn a_notebook_has_all_that_the_file_needs() {
    let t = setup().await;
    t.s.db.run("UPDATE documents SET url = 'https://x.example.com', author = 'Ann', site_name = 'X', note = 'N', published_at = 'Mon, 05 Jan 2026 10:00:00 GMT',
        published_time = '2026-01-05T10:00:00Z', saved_at = '2026-01-05T10:00:00Z' WHERE id = 'd1'").await;
    t.s.db.run("INSERT INTO doc_tags (doc_id, name) VALUES ('d1', 'b'), ('d1', 'a')").await;
    let later = t.call("POST", "/documents/d1/highlights", json!({ "text": "two", "start_offset": 4, "end_offset": 7, "note": "n" })).await;
    let v = t.read("/notebooks?tag=a").await;
    let d = &v["notebooks"][0];
    assert_eq!(v["notebooks"].as_array().unwrap().len(), 1);
    for (field, expected) in [
        ("url", json!("https://x.example.com")),
        ("title", json!("One")),
        ("author", json!("Ann")),
        ("site_name", json!("X")),
        ("note", json!("N")),
        ("tags", json!(["a", "b"])),
        ("published_at", json!("Mon, 05 Jan 2026 10:00:00 GMT")),
        ("saved_at", json!("2026-01-05T10:00:00.000Z")),
        ("more_highlights", json!(false)),
    ] {
        assert_eq!(d[field], expected, "{field}");
    }
    // The same rows as the route for one document, in the same order.
    assert_eq!(d["highlights"], t.read("/documents/d1/highlights").await);
    assert_eq!(d["highlights"][1]["id"], later["id"]);

    assert_eq!(ids(&t.read("/notebooks?location=inbox&filter=title:two").await["notebooks"]), ["d2"]);
    for query in ["location=trash", "location=nowhere", "tag=nothing"] {
        assert_eq!(t.read(&format!("/notebooks?{query}")).await["notebooks"], json!([]), "{query}");
    }
    for query in ["changed_after=yesterday", "changed_after=", "changed_after=2026-01-05", "filter=(", "limit=x"] {
        assert_eq!(
            t.s.send(Some(&t.token), "GET", &format!("/api/v1/notebooks?{query}"), crate::testdb::Send::Nothing).await.0,
            400,
            "{query}"
        );
    }
}

#[tokio::test]
async fn pages_of_notebooks() {
    let t = setup().await;
    t.s.db.run("UPDATE documents SET note = 'n' WHERE user_id = 'a'").await;
    let mut found = vec![];
    let mut after = String::new();
    loop {
        let v = t.read(&format!("/notebooks?limit=1{after}&changed_after=2999-01-01T00:00:00Z")).await;
        assert_eq!(v["notebooks"], json!([]), "a time that is not here yet");
        let v = t.read(&format!("/notebooks?limit=1{after}")).await;
        found.extend(ids(&v["notebooks"]));
        // One that is gone does not move the others.
        t.s.db.run("UPDATE documents SET deleted_at = now() WHERE id = 'd1'").await;
        let Some(next) = v["next"].as_str() else { break };
        after = format!("&after={next}");
    }
    assert_eq!(found, ["d1", "d2", "d3", "d4"]);
    // Notes alone take little space.
    t.s.db.run("INSERT INTO documents (user_id, id, title, note, saved_at, updated_at) SELECT 'a', 'n' || n, 'N', 'n', now(), now() FROM generate_series(1, 300) n").await;
    let v = t.read("/notebooks?limit=1000").await;
    assert_eq!((v["notebooks"].as_array().unwrap().len(), v["next"].is_string()), (200, true));
    assert_eq!(ids(&t.read("/notebooks").await["notebooks"]).len(), 50);
    // Only the first page has the removed ones.
    let removed = |v: Value| v["removed"].as_array().unwrap().len();
    let now = "changed_after=2026-01-01T00:00:00Z";
    assert_eq!(removed(t.read(&format!("/notebooks?{now}&limit=1")).await), 1);
    assert_eq!(removed(t.read(&format!("/notebooks?{now}&limit=1&after=d2")).await), 0);
}

#[tokio::test]
async fn an_answer_has_a_limit() {
    let t = setup().await;
    // More highlights than one notebook has in an answer.
    let many = "INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) SELECT 'm' || n, 'd3', 'x', n, n + 1, now(), now() FROM generate_series(1, 5000) n";
    t.s.db.run(many).await;
    let v = t.read("/notebooks?filter=title:three").await;
    let d = &v["notebooks"][0];
    assert_eq!((d["highlights"].as_array().unwrap().len() as i64, &d["more_highlights"]), (MAX_HIGHLIGHTS, &json!(true)));
    assert_eq!(d["highlights"][999]["id"], "m1000");
    assert_eq!(t.read("/documents/d3/highlights").await.as_array().unwrap().len(), 5000);

    // Four notebooks with 6 MB each: 4 MB of one, and the page ends early.
    t.s.db.run("DELETE FROM highlights").await;
    t.s.db
        .run(
            "INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at)
        SELECT d || '-' || n, 'd' || d, repeat('x', 1000000), n, n + 1, now(), now() FROM generate_series(1, 4) d, generate_series(1, 6) n",
        )
        .await;
    let (mut found, mut after) = (vec![], String::new());
    loop {
        let v = t.read(&format!("/notebooks?limit=200{after}")).await;
        assert!((v.to_string().len() as i64) < MAX_ANSWER + 100_000);
        for d in v["notebooks"].as_array().unwrap() {
            assert_eq!((d["highlights"].as_array().unwrap().len(), &d["more_highlights"]), (4, &json!(true)));
        }
        found.push(ids(&v["notebooks"]).len());
        let Some(next) = v["next"].as_str() else { break };
        after = format!("&after={next}");
    }
    assert_eq!(found, [2, 2]);
}

/// Deletions are forgotten after a while, and a restored backup starts the numbers again.
#[tokio::test]
async fn the_server_says_what_it_cannot_tell() {
    let t = &setup().await;
    let now = t.now().await;
    t.call("DELETE", "/documents/d2?permanent=true", json!(null)).await;
    let later = t.now().await;
    t.s.db.run("UPDATE sync_deleted SET deleted_at = now() - interval '91 days'").await;
    crate::sync::prune(&t.s.state).await.unwrap();
    let complete = |now: String| async move { t.read(&format!("/notebooks?changed_after={now}")).await["complete"].clone() };
    assert_eq!((complete(now).await, complete(later.clone()).await), (json!(false), json!(true)));
    assert_eq!(t.read("/notebooks").await["complete"], true);
    crate::sync::restart_cli(&t.s.db.pool).await.unwrap();
    assert_eq!((complete(later).await, complete(t.now().await).await), (json!(false), json!(true)));
    // A time that is not here yet: what changes before it would be missed.
    assert_eq!(complete("2999-01-01T00:00:00Z".into()).await, false);
}

/// Too many are gone for one answer.
#[tokio::test]
async fn more_removed_than_an_answer_has() {
    let t = setup().await;
    let now = t.now().await;
    let add = "INSERT INTO documents (user_id, id, title, saved_at, updated_at) SELECT 'a', 'n' || n, 'N', now(), now() FROM generate_series($1::bigint, $2) n";
    for (from, to, complete) in [(1, MAX_REMOVED, true), (MAX_REMOVED + 1, MAX_REMOVED + 1, false)] {
        sqlx::query(add).bind(from).bind(to).execute(&t.s.db.pool).await.unwrap();
        let v = t.read(&format!("/notebooks?changed_after={now}")).await;
        assert_eq!((v["removed"].as_array().unwrap().len() as i64, &v["complete"]), (MAX_REMOVED, &json!(complete)));
    }
}

/// The same for each token of an account, another one for another account, and never the id of the user.
#[tokio::test]
async fn the_name_of_a_library() {
    let t = setup().await;
    let library = |v: Value| v["library"].as_str().unwrap().to_string();
    let a = library(t.read("/notebooks").await);
    assert_eq!(a, library(t.call("GET", "/notebooks?tag=x&changed_after=2026-01-01T00:00:00Z", json!(null)).await));
    let session = t.s.session(&"b".into()).await;
    let b = library(t.s.json(Some(&session), "GET", "/api/v1/notebooks", json!(null)).await.1);
    assert!(a != b && [&a, &b].iter().all(|l| l.len() == 32 && l.bytes().all(|c| c.is_ascii_hexdigit())), "{a} {b}");
}

#[tokio::test]
async fn pages_of_highlights() {
    let t = setup().await;
    t.s.db.run("DELETE FROM highlights").await;
    assert_eq!(t.read("/highlights").await, json!([]));
    // Many have the same time.
    t.s.db.run("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at)
        SELECT 'h' || n, 'd1', 'x', n, n + 1, '2026-01-05T00:00:00Z'::timestamptz + (n % 3) * interval '1 day', now() FROM generate_series(1, 1203) n").await;
    let len = |v: &Value| v.as_array().unwrap().len();
    assert_eq!(len(&t.read("/highlights").await), 500, "as before");
    assert_eq!((len(&t.read("/highlights?limit=5000").await), len(&t.read("/highlights?limit=0").await)), (1000, 1));
    let mut found = vec![];
    loop {
        let rows = ids(&t.read(&format!("/highlights?limit=101&offset={}", found.len())).await);
        let more = rows.len() > 100;
        found.extend(rows.into_iter().take(100));
        if !more {
            break;
        }
    }
    assert_eq!(found[..500], ids(&t.read("/highlights").await), "the same order");
    let all: std::collections::HashSet<_> = found.iter().collect();
    assert_eq!((found.len(), all.len()), (1203, 1203));
}

#[tokio::test]
async fn highlights_that_changed() {
    let t = setup().await;
    let id = t.mark("d3").await;
    for body in [
        json!({ "note": "n" }),
        json!({ "color": "blue" }),
        json!({ "tags": ["x"] }),
        json!({ "remove_tags": ["x"] }),
        json!({ "text": "two", "start_offset": 4, "end_offset": 7 }),
        json!({ "review": "never" }),
    ] {
        t.s.db.run("UPDATE highlights SET updated_at = '2026-01-05T00:00:00Z'").await;
        t.call("PATCH", &format!("/highlights/{id}"), body.clone()).await;
        let rows = t.read("/highlights?updated_after=2026-01-05T00:00:00.000Z").await;
        assert_eq!((ids(&rows), &rows[0]["doc_id"]), (vec![id.clone()], &json!("d3")), "{body}");
    }
    let new = t.mark("d4").await;
    assert_eq!(ids(&t.read("/highlights?updated_after=2026-01-05T01:00:00%2B01:00&limit=1").await), [new]);
    assert_eq!(
        t.s.json(Some(&t.token), "GET", "/api/v1/highlights?updated_after=x", json!(null)).await,
        (400, json!({ "error": "updated_after must be a time such as 2026-12-26T09:30:00.000Z." }))
    );
}

#[tokio::test]
async fn the_start_of_an_id() {
    let t = &setup().await;
    t.s.db.run("INSERT INTO documents (user_id, id, title, saved_at, updated_at, deleted_at) VALUES
        ('a', 'abcdef01-0000-4000-8000-000000000001', 'A', now(), now(), NULL), ('a', 'abcdef02-0000-4000-8000-000000000002', 'B', now(), now(), NULL),
        ('a', 'abcdef03-0000-4000-8000-000000000003', 'C', now(), now(), now()), ('b', 'abcdef04-0000-4000-8000-000000000004', 'D', now(), now(), NULL)").await;
    let found = |start: &'static str| async move { ids(&t.read(&format!("/documents?sort=shortest&id_prefix={start}")).await).len() };
    assert_eq!(
        (
            found("abcdef").await,
            found("ABCDEF01").await,
            found("abcdef01-0000-4000-8000-000000000001").await,
            found("abcdef03").await,
            found("abcdef04").await
        ),
        (2, 1, 1, 0, 0)
    );
    assert_eq!(ids(&t.read("/documents?location=trash&id_prefix=abcdef").await).len(), 1);
    for bad in [
        "",
        "abcde",
        "%25%25%25%25%25%25",
        "______",
        "abcdef%25",
        "abcdef_",
        "abcdef%5C",
        "abcdeg",
        "abcdef%00",
        "abcdef01-0000-4000-8000-0000000000011",
    ] {
        let (status, v) = t.s.json(Some(&t.token), "GET", &format!("/api/v1/documents?id_prefix={bad}"), json!(null)).await;
        assert_eq!((status, v["error"].as_str().unwrap().starts_with("The start of an id has 6 to 36")), (400, true), "{bad}");
    }
}
