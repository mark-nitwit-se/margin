//! Bulk actions: that they change exactly the documents of the list, and that an undo puts back what was there.

use crate::testdb::{TestDb, TestServer};
use crate::{db, jobs};
use serde_json::{json, Map, Value};

struct Setup {
    s: TestServer,
    token: String,
}

/// One list of each kind, as the UI asks for it.
fn lists() -> Vec<Value> {
    vec![
        json!({ "location": "inbox" }),
        json!({ "location": "later", "category": "pdf" }),
        json!({ "location": "feed" }),
        json!({ "location": "feed", "seen": false }),
        json!({ "location": "feed", "feed_id": "f1" }),
        json!({ "location": "feed", "feed_id": "f1", "seen": false }),
        json!({ "location": "feed", "folder": "News" }),
        json!({ "tag": "red" }),
        json!({ "tag": "red", "category": "article" }),
        json!({ "q": "zebra" }),
        json!({ "q": "zebra read-later", "category": "article" }),
        json!({ "filter": "tag:red OR words__gt:500" }),
        json!({ "filter": "NOT tag:red", "sort": "saved" }),
        json!({ "filter": "NOT tag:red", "sort": "oldest", "location": "later" }),
        json!({ "filter": "words__gt:100", "sort": "saved", "seen": true }),
        // An order that leaves documents out.
        json!({ "filter": "words__gt:0", "sort": "continue" }),
        json!({ "location": "library" }),
        // Only these two do not count.
        json!({ "location": "inbox", "limit": 1, "offset": 1 }),
    ]
}

fn sorted(v: &Value) -> Vec<String> {
    let mut ids: Vec<String> =
        v.as_array().unwrap_or_else(|| panic!("{v}")).iter().map(|x| x.as_str().or(x["id"].as_str()).unwrap().to_string()).collect();
    ids.sort();
    ids
}

/// All ids of the answer to a move.
fn moved(answer: &Value) -> Vec<String> {
    let mut ids: Vec<String> = answer["changed"].as_object().unwrap().values().flat_map(sorted).collect();
    ids.sort();
    ids
}

impl Setup {
    /// A library of 120 documents of all kinds, and one of someone else with the same things in it.
    async fn new() -> Setup {
        let s = TestServer::new(TestDb::new().await);
        let token = s.session(&s.db.user("a").await).await;
        s.db.user("b").await;
        for user in ["a", "b"] {
            for sql in [
                "INSERT INTO feeds (user_id, id, url, title, folder, created_at) SELECT $1, CASE $1 WHEN 'a' THEN 'f' ELSE 'g' END || i, 'https://f.example.com/' || i, 'F', CASE WHEN i < 3 THEN 'News' END, now() FROM generate_series(1, 3) i",
                "INSERT INTO documents (user_id, id, url, title, category, location, feed_id, seen, word_count, status, error, last_opened_at, reading_progress, deleted_at, saved_at, updated_at)
                 SELECT $1, $1 || i, 'https://x.example.com/' || i, 'T' || i,
                    CASE WHEN i % 5 = 4 THEN 'rss' WHEN i % 7 = 0 THEN 'pdf' ELSE 'article' END,
                    (ARRAY['inbox', 'later', 'shortlist', 'archive', 'feed'])[i % 5 + 1],
                    CASE WHEN i % 5 = 4 THEN CASE $1 WHEN 'a' THEN 'f' ELSE 'g' END || (i % 3 + 1) END,
                    i % 2 = 0, i * 10,
                    CASE i % 11 WHEN 0 THEN 'processing' WHEN 1 THEN 'failed' ELSE 'ready' END, CASE i % 11 WHEN 1 THEN 'x' END,
                    CASE WHEN i % 4 = 0 THEN now() END, (i % 10) / 10.0, CASE WHEN i % 13 = 0 THEN now() END,
                    '2026-01-01'::timestamptz + i * interval '1 minute', '2026-01-01'
                 FROM generate_series(1, 120) i",
                "INSERT INTO doc_tags SELECT id, 'red' FROM documents WHERE user_id = $1 AND word_count % 30 = 0",
            ] {
                sqlx::query(sql).bind(user).execute(&s.db.pool).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
            }
        }
        let mut conn = s.db.pool.acquire().await.unwrap();
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM documents WHERE word_count % 40 = 0").fetch_all(&mut *conn).await.unwrap();
        for id in ids {
            db::index_doc(&mut conn, &id, "T", None, "a zebra in a read-later app").await.unwrap();
        }
        drop(conn);
        Setup { s, token }
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        self.s.json(Some(&self.token), method, path, body).await
    }

    async fn bulk(&self, select: Value, action: Value) -> Value {
        let (status, v) = self.call("POST", "/api/documents/bulk", json!({ "select": select, "action": action })).await;
        assert_eq!(status, 200, "{select} {action}: {v}");
        v
    }

    async fn refused(&self, body: Value) {
        let before = self.all().await;
        let (status, v) = self.call("POST", "/api/documents/bulk", body.clone()).await;
        assert!(status == 400 && v["error"].is_string(), "{body}: {status} {v}");
        assert_eq!(self.all().await, before, "{body}");
    }

    /// The ids that `GET /api/documents` gives for a list.
    async fn shown(&self, list: &Value) -> Vec<String> {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in list.as_object().unwrap().iter().filter(|(k, _)| !["limit", "offset"].contains(&k.as_str())) {
            query.append_pair(k, &v.as_str().map_or_else(|| v.to_string(), String::from));
        }
        let (status, v) = self.call("GET", &format!("/api/documents?limit=1000&{}", query.finish()), json!(null)).await;
        assert_eq!(status, 200, "{v}");
        sorted(&v)
    }

    /// The documents of everyone with what a bulk action can change, by id.
    async fn all(&self) -> Map<String, Value> {
        let rows: Vec<Value> = sqlx::query_scalar(
            "SELECT jsonb_build_object('id', id, 'location', location, 'seen', seen, 'trash', deleted_at IS NOT NULL,
                'tags', ARRAY(SELECT name FROM doc_tags WHERE doc_id = d.id ORDER BY name)) FROM documents d ORDER BY id",
        )
        .fetch_all(&self.s.db.pool)
        .await
        .unwrap();
        rows.into_iter().map(|r| (r["id"].as_str().unwrap().to_string(), r)).collect()
    }
}

fn different(a: &Map<String, Value>, b: &Map<String, Value>) -> Vec<String> {
    a.iter().filter(|(id, v)| b[*id] != **v).map(|(id, _)| id.clone()).collect::<std::collections::BTreeSet<_>>().into_iter().collect()
}

/// For each kind of list and each action: exactly the documents that the list shows change, and the requests that the UI
/// sends for an undo put back their location, seen, tags and Trash state. `updated_at` and the jobs are not compared here.
#[tokio::test(flavor = "multi_thread")]
async fn an_action_changes_exactly_the_list_and_an_undo_puts_it_back() {
    let t = Setup::new().await;
    let start = t.all().await;
    for list in lists() {
        let shown = t.shown(&list).await;
        assert!(!shown.is_empty() && shown.len() < 110, "{list} shows {}", shown.len());
        let select = json!({ "list": list });
        assert_eq!(t.bulk(select.clone(), json!({ "count": true })).await, json!({ "count": shown.len(), "changed": [] }), "{list}");
        // What the action has to change: the documents of the list that are not in that state already.
        let need = |test: &dyn Fn(&Value) -> bool| shown.iter().filter(|id| test(&start[*id])).cloned().collect::<Vec<_>>();
        let red = |d: &Value| d["tags"].as_array().unwrap().contains(&json!("red"));

        for (action, back, expected) in [
            (json!({ "add_tag": "new" }), json!({ "remove_tag": "new" }), shown.clone()),
            (json!({ "add_tag": " RED " }), json!({ "remove_tag": "red" }), need(&|d| !red(d))),
            (json!({ "remove_tag": "red" }), json!({ "add_tag": "red" }), need(&red)),
            (json!({ "seen": true }), json!({ "seen": false }), need(&|d| d["seen"] == false)),
            (json!({ "seen": false }), json!({ "seen": true }), need(&|d| d["seen"] == true)),
            (json!({ "delete": true }), json!({ "restore": true }), shown.clone()),
            (json!({ "restore": true }), json!({ "delete": true }), vec![]),
        ] {
            let answer = t.bulk(select.clone(), action.clone()).await;
            assert_eq!((sorted(&answer["changed"]), &answer["count"]), (expected.clone(), &json!(expected.len())), "{list} {action}");
            assert_eq!(different(&start, &t.all().await), expected, "{list} {action}");
            assert_eq!(t.bulk(json!({ "ids": answer["changed"] }), back).await["count"], expected.len());
            assert_eq!(t.all().await, start, "the undo of {action} on {list}");
        }
        for to in ["inbox", "later", "shortlist", "archive"] {
            let expected = need(&|d| d["location"] != to);
            let answer = t.bulk(select.clone(), json!({ "move": to })).await;
            assert_eq!((moved(&answer), &answer["count"]), (expected.clone(), &json!(expected.len())), "{list} to {to}");
            let now = t.all().await;
            assert_eq!(different(&start, &now), expected);
            assert!(expected.iter().all(|id| now[id]["location"] == to && now[id]["seen"] == true));
            for (from, ids) in answer["changed"].as_object().unwrap() {
                t.bulk(json!({ "ids": ids }), json!({ "move": from })).await;
            }
            t.bulk(json!({ "ids": answer["made_seen"] }), json!({ "seen": false })).await;
            assert_eq!(t.all().await, start, "the undo of a move of {list} to {to}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_restore_touches_the_trash() {
    let t = Setup::new().await;
    let start = t.all().await;
    let trash = t.shown(&json!({ "location": "trash" })).await;
    assert_eq!(trash.len(), 9);
    for select in [json!({ "list": { "location": "trash" } }), json!({ "ids": trash })] {
        assert_eq!(t.bulk(select.clone(), json!({ "count": true })).await["count"], 9);
        for action in [
            json!({ "move": "archive" }),
            json!({ "add_tag": "x" }),
            json!({ "remove_tag": "red" }),
            json!({ "seen": true }),
            json!({ "seen": false }),
            json!({ "delete": true }),
        ] {
            assert_eq!(t.bulk(select.clone(), action).await["count"], 0);
        }
        assert_eq!(t.all().await, start);
        let answer = t.bulk(select, json!({ "restore": true })).await;
        assert_eq!(sorted(&answer["changed"]), trash);
        assert_eq!(different(&start, &t.all().await), trash);
        assert_eq!(t.bulk(json!({ "ids": trash }), json!({ "delete": true })).await["count"], 9);
        assert_eq!(t.all().await, start);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ids_that_are_not_there_are_skipped() {
    let t = Setup::new().await;
    let start = t.all().await;
    // One of the user, one in the Trash, one of someone else, and one that does not exist. The first one twice.
    let ids = json!(["a5", "a5", "a13", "b5", "nothing"]);
    for (action, back) in [
        (json!({ "add_tag": "x" }), json!({ "remove_tag": "x" })),
        (json!({ "seen": true }), json!({ "seen": false })),
        (json!({ "delete": true }), json!({ "restore": true })),
    ] {
        let mut want = json!({ "count": 1, "changed": ["a5"] });
        if action["delete"] == true {
            want["shared"] = json!(0);
        }
        assert_eq!(t.bulk(json!({ "ids": ids }), action).await, want);
        assert_eq!(different(&start, &t.all().await), ["a5"]);
        t.bulk(json!({ "ids": ["a5", "b13"] }), back).await;
        assert_eq!(t.all().await, start);
    }
    let answer = t.bulk(json!({ "ids": ids }), json!({ "move": "archive" })).await;
    assert_eq!(answer, json!({ "count": 1, "changed": { "inbox": ["a5"] }, "made_seen": ["a5"] }));
    // The count is about the ids of the user, in the Trash too.
    assert_eq!(t.bulk(json!({ "ids": ids }), json!({ "count": true })).await["count"], 2);
    assert_eq!(t.bulk(json!({ "ids": [] }), json!({ "delete": true })).await["count"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_is_not_clear_changes_nothing() {
    let t = Setup::new().await;
    let list = json!({ "list": { "location": "inbox" } });
    for action in [
        json!({ "move": "feed" }),
        json!({ "move": "trash" }),
        json!({ "move": "" }),
        json!({ "add_tag": " " }),
        json!({ "remove_tag": "\u{0}" }),
        json!({ "delete": false }),
        json!({ "restore": false }),
        json!({ "count": false }),
        json!({ "seen": "yes" }),
        json!({ "burn": true }),
        json!({}),
        json!(null),
        json!("delete"),
        json!({ "delete": true, "move": "later" }),
    ] {
        t.refused(json!({ "select": list, "action": action })).await;
    }
    for select in [
        // Without the check, these would be the whole library.
        json!({ "list": { "loction": "inbox" } }),
        json!({ "list": { "location": "inbox", "user_id": "b" } }),
        json!({ "list": { "seen": "no" } }),
        json!({ "list": { "filter": "tag:(" } }),
        json!({ "list": null }),
        json!({ "list": { "location": null } }),
        json!({ "list": { "location": "inbox", "tag": null } }),
        json!({ "list": { "q": "???" } }),
        json!({ "list": { "q": "" } }),
        json!({ "list": { "q": " & ", "location": "inbox" } }),
        json!({ "list": { "filter": "" } }),
        json!({ "list": { "filter": " \n" } }),
        json!({}),
        json!(null),
        json!({ "ids": "a5" }),
        json!({ "ids": ["a5"], "list": {} }),
    ] {
        t.refused(json!({ "select": select, "action": { "delete": true } })).await;
    }
    t.refused(json!({ "select": list })).await;
    t.refused(json!({ "action": { "delete": true } })).await;
    // More than the limit of a request.
    t.refused(json!({ "select": { "ids": ["x".repeat(crate::bulk::MAX_BODY)] }, "action": { "delete": true } })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn all_documents_of_a_long_list_change() {
    let t = Setup::new().await;
    t.s.db.run("INSERT INTO documents (user_id, id, title, location, saved_at, updated_at) SELECT 'a', gen_random_uuid()::text, 'T', 'inbox', now(), now() FROM generate_series(1, 12000)").await;
    t.s.db.run("INSERT INTO doc_tags SELECT id, 'many' FROM documents WHERE title = 'T' LIMIT 1200").await;
    let start = t.all().await;
    // More than one answer of the list can have.
    let answer = t.bulk(json!({ "list": { "tag": "many" } }), json!({ "move": "archive" })).await;
    assert_eq!((&answer["count"], answer["changed"]["inbox"].as_array().unwrap().len()), (&json!(1200), 1200));
    assert_eq!(
        t.s.db
            .count("SELECT count(*) FROM documents d JOIN doc_tags t ON t.doc_id = d.id WHERE t.name = 'many' AND location = 'archive'")
            .await,
        1200
    );
    assert_eq!(different(&start, &t.all().await).len(), 1200);
    t.bulk(json!({ "ids": answer["changed"]["inbox"] }), json!({ "move": "inbox" })).await;

    for (action, back) in
        [(json!({ "add_tag": "x" }), json!({ "remove_tag": "x" })), (json!({ "delete": true }), json!({ "restore": true }))]
    {
        let answer = t.bulk(json!({ "list": { "filter": "title:T", "location": "inbox" } }), action).await;
        assert_eq!(answer["count"], 12000);
        assert_eq!(t.bulk(json!({ "ids": answer["changed"] }), back).await["count"], 12000);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_feed_item_that_moves_to_the_library_gets_its_jobs() {
    let t = Setup::new().await;
    t.s.db.run("DELETE FROM documents WHERE location = 'feed' AND id NOT IN ('a4', 'a9')").await;
    t.s.db
        .run("UPDATE documents SET status = 'ready', content_html = '<img src=\"https://x.example.com/1.png\">' WHERE location = 'feed'")
        .await;
    t.s.db.run("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) VALUES ('h', 'a9', 'x', 0, 1, now(), now())").await;
    t.bulk(json!({ "list": { "location": "inbox" } }), json!({ "move": "later" })).await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs").await, 0);
    let answer = t.bulk(json!({ "list": { "location": "feed" } }), json!({ "move": "archive" })).await;
    assert_eq!(answer["count"], 2);
    // The one with a highlight keeps its text, so only its images are copied.
    assert_eq!(
        t.s.db
            .count("SELECT count(*) FROM jobs WHERE kind = 'fetch_full_text' AND doc_id = 'a4' AND priority = 10 AND user_id = 'a'")
            .await,
        1
    );
    assert_eq!(
        t.s.db.count("SELECT count(*) FROM jobs WHERE kind = 'fetch_images' AND doc_id = 'a9' AND priority = 12 AND user_id = 'a'").await,
        1
    );
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs").await, 2);
    // Back to the Feed, and to the library again: the jobs that wait are enough.
    t.bulk(json!({ "ids": answer["changed"]["feed"] }), json!({ "move": "feed" })).await;
    assert_eq!(t.shown(&json!({ "location": "feed" })).await, ["a4", "a9"]);
    t.bulk(json!({ "list": { "location": "feed" } }), json!({ "move": "inbox" })).await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs").await, 2);
}

/// The same as the restore of one document does, for each document.
#[tokio::test(flavor = "multi_thread")]
async fn a_restore_reads_the_pdfs_before_the_articles() {
    let t = Setup::new().await;
    t.s.db.run("DELETE FROM documents").await;
    t.s.db
        .run(
            "INSERT INTO documents (user_id, id, url, title, category, status, deleted_at, saved_at, updated_at) VALUES
        ('a', 'article', 'https://x.example.com/1', 'A', 'article', 'processing', now(), '2026-01-01', now()),
        ('a', 'pdf', 'https://x.example.com/2', 'P', 'pdf', 'processing', now(), '2026-01-02', now())",
        )
        .await;
    t.bulk(json!({ "list": { "location": "trash" } }), json!({ "restore": true })).await;
    let order: Vec<String> = sqlx::query_scalar("SELECT doc_id FROM jobs ORDER BY id").fetch_all(&t.s.db.pool).await.unwrap();
    assert_eq!(order, ["pdf", "article"]);
}

#[tokio::test]
async fn a_restore_adds_the_jobs_that_were_lost_in_the_trash() {
    let t = Setup::new().await;
    t.s.db.run("DELETE FROM documents").await;
    t.s.db.run("INSERT INTO imports (user_id, id, format, created_at) VALUES ('a', 1, 'csv', now())").await;
    t.s.db.run("INSERT INTO documents (user_id, id, url, title, category, location, status, import_id, content_html, full_text, deleted_at, saved_at, updated_at)
        SELECT 'a', id, 'https://x.example.com/' || id, 'Title', category, 'inbox', status, import, '<img src=\"x\">', full_text, now(), now(), now() FROM (VALUES
            ('article', 'article', 'processing', NULL, NULL), ('imported', 'article', 'processing', 1, NULL), ('pdf', 'pdf', 'processing', NULL, NULL),
            ('waits', 'article', 'processing', NULL, NULL), ('ready', 'article', 'ready', NULL, NULL), ('images', 'article', 'ready', NULL, NULL),
            ('text', 'rss', 'ready', NULL, NULL), ('failed', 'article', 'failed', NULL, NULL)) v (id, category, status, import, full_text)").await;
    t.s.db.run("INSERT INTO jobs (user_id, kind, doc_id, status, error, run_after, created_at) VALUES
        ('a', 'fetch_article', 'article', 'done', 'the document was deleted', now(), now()), ('a', 'fetch_article', 'waits', 'queued', NULL, now(), now()),
        ('a', 'fetch_images', 'ready', 'done', '1 of 1 images stored', now(), now()), ('a', 'fetch_images', 'images', 'done', 'the document was deleted', now(), now()),
        ('a', 'fetch_full_text', 'text', 'done', 'the document was deleted', now(), now())").await;
    let added = "SELECT coalesce(string_agg(doc_id || ' ' || kind || ' ' || priority || ' ' || coalesce(payload::text, '-'), ', ' ORDER BY doc_id), '') FROM jobs WHERE id > 5";
    let answer = t.bulk(json!({ "list": { "location": "trash" } }), json!({ "restore": true })).await;
    assert_eq!(answer["count"], 8);
    let many: String = sqlx::query_scalar(added).fetch_one(&t.s.db.pool).await.unwrap();
    let names: Vec<&str> = many.split(", ").map(|j| j.split(" {").next().unwrap()).collect();
    assert_eq!(
        names,
        [
            "article fetch_article 10 -",
            "images fetch_images 12 -",
            "imported fetch_article 10",
            "pdf extract_pdf 10",
            "text fetch_full_text 10 -"
        ],
        "{many}"
    );

    // One by one gives the same jobs, with the priority of something done by hand.
    t.s.db.run("DELETE FROM jobs WHERE id > 5").await;
    t.s.db.run("UPDATE documents SET deleted_at = now(), full_text = NULL").await;
    for id in ["article", "imported", "pdf", "waits", "ready", "images", "text", "failed"] {
        assert_eq!(t.call("POST", &format!("/api/documents/{id}/restore"), json!(null)).await.0, 200);
    }
    let single: String = sqlx::query_scalar(added).fetch_one(&t.s.db.pool).await.unwrap();
    assert_eq!(single, many.replace("fetch_images 12", "fetch_images 2").replace(" 10", " 0"));
    assert_eq!((jobs::PRIORITY_NORMAL, jobs::PRIORITY_IMAGES), (0, 2));
}

/// Each action on one document by hand and on another in bulk, one after the other. Both start unseen, with the same dates.
/// Compared are the location, seen, the tag, the Trash, and whether `updated_at` changed.
#[tokio::test(flavor = "multi_thread")]
async fn a_bulk_action_does_what_the_change_of_one_document_does() {
    let t = Setup::new().await;
    let state = "SELECT jsonb_build_array(location, seen, updated_at > '2026-01-01', deleted_at IS NOT NULL, ARRAY(SELECT name FROM doc_tags WHERE doc_id = d.id AND name = 'x')) FROM documents d WHERE id = $1";
    let one = "/api/documents/a5";
    for (method, path, body, action, expected) in [
        ("PATCH", one, json!({ "location": "archive" }), json!({ "move": "archive" }), json!(["archive", true, true, false, []])),
        ("PATCH", one, json!({ "seen": false }), json!({ "seen": false }), json!(["archive", false, true, false, []])),
        ("PATCH", one, json!({ "seen": true }), json!({ "seen": true }), json!(["archive", true, true, false, []])),
        ("PATCH", one, json!({ "tags": ["x"] }), json!({ "add_tag": "x" }), json!(["archive", true, true, false, ["x"]])),
        ("PATCH", one, json!({ "tags": [] }), json!({ "remove_tag": "x" }), json!(["archive", true, true, false, []])),
        ("DELETE", one, json!(null), json!({ "delete": true }), json!(["archive", true, false, true, []])),
        ("POST", "/api/documents/a5/restore", json!(null), json!({ "restore": true }), json!(["archive", true, false, false, []])),
    ] {
        assert_eq!(t.call(method, path, body).await.0, 200, "{action}");
        t.bulk(json!({ "ids": ["a25"] }), action.clone()).await;
        for id in ["a5", "a25"] {
            let now: Value = sqlx::query_scalar(state).bind(id).fetch_one(&t.s.db.pool).await.unwrap();
            assert_eq!(now, expected, "{id} {action}");
        }
        t.s.db.run("UPDATE documents SET updated_at = '2026-01-01'").await;
    }
}
