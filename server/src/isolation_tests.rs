//! Users must never see or change the library of another user. These tests go through every route of the API.
//!
//! The list of routes comes from the router itself. A new route that `case` does not know makes the tests fail, so
//! nobody can forget to think about it.

use crate::api::{self, Access, Route, PREFIXES};
use crate::auth::{self, Scope, UserId};
use crate::testdb::{Send, TestDb, TestServer};
use crate::{blobs, db, feeds, net};
use serde_json::{json, Value};
use std::sync::OnceLock;

/// The image in the article of every person. All have the same content, so all have the same blob.
const IMAGE: &[u8] = b"GIF89a";
const IMAGE_HASH: &str = "610f5ae4d76e332636a17bd357fd6ce99029316a99d320280d4d77a746bf29e8";

const PASSWORD: &str = "a good password";

/// A user with something of every kind.
struct Person {
    id: UserId,
    token: String,
    /// In every text of this user.
    mark: String,
    ready: String,
    failed: String,
    trashed: String,
    pdf: String,
    item: String,
    highlight: String,
    view: String,
    feed: String,
    import: i64,
    session: String,
    /// An API token that can read, and its id.
    api_token: (String, String),
    /// An API token that can organize.
    organizer: String,
    topic: String,
    /// The row of the log for a write of that token.
    log: i64,
}

fn password_hash() -> String {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| {
        use argon2::password_hash::PasswordHasher;
        argon2::Argon2::default().hash_password(PASSWORD.as_bytes()).unwrap().to_string()
    })
    .clone()
}

fn import_file(mark: &str) -> Send {
    let dead = |n| format!("https://{mark}.example.com/import/{n}");
    Send::Form(vec![("location", None, "inbox".into()), ("file", Some("links.txt"), format!("{}\n{}", dead(1), dead(2)))])
}

async fn person(s: &TestServer, name: &str, role: &str) -> Person {
    let id = s.db.user(name).await;
    sqlx::query("UPDATE users SET role = $1, password_hash = $2 WHERE id = $3")
        .bind(role)
        .bind(password_hash())
        .bind(&id)
        .execute(&s.db.pool)
        .await
        .unwrap();
    db::seed_views(&mut s.db.pool.acquire().await.unwrap(), &id).await.unwrap();
    let token = s.session(&id).await;
    let mark = format!("mark{name}");
    let t = Some(token.as_str());
    let made = |(status, v): (u16, Value)| {
        assert_eq!(status, 200, "{v}");
        v["id"].as_str().unwrap().to_string()
    };
    let mut docs = vec![];
    for place in ["ready", "failed", "trashed"] {
        docs.push(made(
            s.json(t, "POST", "/api/documents", json!({ "url": format!("https://{mark}.example.com/{place}"), "tags": [mark, "shared"] }))
                .await,
        ));
    }
    let [ready, failed, trashed] = docs.try_into().unwrap();
    let form = Send::Form(vec![("file", Some("paper.pdf"), format!("%PDF {mark}"))]);
    let (_, v) = s.send(t, "POST", "/api/documents/upload", form).await;
    let pdf = serde_json::from_str::<Value>(&v).unwrap()["id"].as_str().unwrap().to_string();
    let highlight = json!({ "text": format!("{mark} words"), "note": mark, "tags": ["shared", mark], "start_offset": 0, "end_offset": 3 });
    let highlight = made(s.json(t, "POST", &format!("/api/documents/{ready}/highlights"), highlight).await);
    assert_eq!(s.json(t, "POST", &format!("/api/documents/{ready}/share"), json!(null)).await.0, 200);
    let view = made(s.json(t, "POST", "/api/views", json!({ "name": mark, "query": "tag:shared", "show_count": true })).await);
    let (_, key) = s.json(t, "POST", "/api/account/tokens", json!({ "name": mark, "scope": "read" })).await;
    let api_token = (key["token"].as_str().unwrap().to_string(), key["id"].as_str().unwrap().to_string());
    s.json(t, "PUT", "/api/settings", json!({ "font": mark })).await;
    let import: Value = serde_json::from_str(&s.send(t, "POST", "/api/import", import_file(&mark)).await.1).unwrap();
    let import = import["import_id"].as_i64().unwrap();
    assert_eq!(blobs::put(&s.state, IMAGE.to_vec(), "image/gif").await.unwrap(), IMAGE_HASH);
    let (feed, item) = (format!("{name}-feed"), format!("{name}-item"));
    for (sql, a, b) in [
        ("UPDATE documents SET status = 'ready', title = $2, author = $2, note = $2, excerpt = $2, content_html = $2, last_opened_at = now(), reading_progress = 0.5, word_count = 5000 WHERE id = $1", &ready, &mark),
        ("UPDATE documents SET status = 'failed', error = $2 WHERE id = $1", &failed, &mark),
        ("UPDATE documents SET deleted_at = now(), title = $2 WHERE id = $1", &trashed, &mark),
        ("UPDATE documents SET title = $2 WHERE id = $1", &pdf, &mark),
        ("UPDATE documents SET status = 'failed', error = 'x' WHERE url = 'https://' || $2 || '.example.com/import/1' AND $1 != ''", &ready, &mark),
        ("UPDATE imports SET filename = $2 WHERE user_id = $1", &name.to_string(), &mark),
        ("INSERT INTO feeds (user_id, id, url, title, folder, created_at) VALUES ($1, $1 || '-feed', 'https://feed.example.com/rss', $2, $2, now())", &name.to_string(), &mark),
        ("INSERT INTO documents (user_id, id, title, url, category, location, feed_id, saved_at, updated_at)
            VALUES ($1, $1 || '-item', $2, 'https://feed.example.com/1', 'rss', 'feed', $1 || '-feed', now(), now())", &name.to_string(), &mark),
        // An article with an image that has no copy.
        ("INSERT INTO documents (user_id, id, title, category, location, content_html, saved_at, updated_at)
            VALUES ($1, $1 || '-old', $2, 'article', 'later', '<img src=\"https://' || $2 || '.example.com/2.gif\">', now(), now())", &name.to_string(), &mark),
        ("INSERT INTO jobs (user_id, kind, feed_id, run_after, created_at, error) VALUES ($1, 'refresh_feed', $1 || '-feed', now(), now(), $2)", &name.to_string(), &mark),
        // Old enough for the daily review.
        ("UPDATE highlights SET created_at = now() - interval '3 days' WHERE doc_id = $1 AND $2 != ''", &ready, &mark),
        ("INSERT INTO refetches (user_id, doc_id, id, state, html, title, asked_at) SELECT user_id, id, $2, 'ready', $2, $2, now() FROM documents WHERE id = $1", &ready, &mark),
        ("INSERT INTO document_images (user_id, doc_id, url, hash) SELECT user_id, id, 'https://' || $2 || '.example.com/1.gif', (SELECT hash FROM blobs WHERE media_type = 'image/gif') FROM documents WHERE id = $1", &ready, &mark),
    ] {
        sqlx::query(sql).bind(a).bind(b).execute(&s.db.pool).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    let mut conn = s.db.pool.acquire().await.unwrap();
    for doc in [&ready, &item] {
        db::index_doc(&mut conn, doc, &mark, Some(&mark), &format!("common {mark} body")).await.unwrap();
    }
    let digest = format!("/api/digest?day={}", chrono::Utc::now().date_naive());
    let digest = s.json(t, "GET", &digest, json!(null)).await.1;
    assert_eq!(digest["items"].as_array().map(Vec::len), Some(2), "{digest}");
    let review = format!("/api/review?day={}", chrono::Utc::now().date_naive());
    let review = s.json(t, "GET", &review, json!(null)).await.1;
    assert_eq!(review["items"].as_array().map(Vec::len), Some(1), "{review}");
    let (_, key) = s.json(t, "POST", "/api/account/tokens", json!({ "name": mark, "scope": "organize" })).await;
    let organizer = key["token"].as_str().unwrap().to_string();
    let topic = format!("{mark}/one");
    assert_eq!(s.json(Some(&organizer), "POST", "/api/topics", json!({ "name": topic, "description": mark })).await.0, 200);
    let about = json!({ "version": 1, "title": format!("{mark} title"), "summary": mark, "kind": "news", "language": "en", "problem": "paywall", "topics": [topic] });
    assert_eq!(s.json(Some(&organizer), "PUT", &format!("/api/documents/{name}-old/organize"), about).await.0, 200);
    let log = sqlx::query_scalar("SELECT id FROM organize_log WHERE user_id = $1").bind(&id).fetch_one(&mut *conn).await.unwrap();
    let session = sqlx::query_scalar("SELECT id FROM sessions WHERE user_id = $1").bind(&id).fetch_one(&mut *conn).await.unwrap();
    Person { id, token, mark, ready, failed, trashed, pdf, item, highlight, view, feed, import, session, api_token, organizer, topic, log }
}

impl Person {
    fn docs(&self) -> Vec<String> {
        [&self.ready, &self.failed, &self.trashed, &self.pdf, &self.item].map(String::clone).to_vec()
    }

    /// Everything that must not be in an answer to someone else.
    fn secrets(&self) -> Vec<String> {
        let mut all = self.docs();
        all.extend(
            [
                &self.mark,
                &self.highlight,
                &self.view,
                &self.feed,
                &self.session,
                &self.token,
                &self.api_token.0,
                &self.api_token.1,
                &self.organizer,
            ]
            .map(String::clone),
        );
        all
    }
}

/// Every row and file of a user, as text. Columns that change by looking at them are left out.
async fn everything(s: &TestServer, user: &UserId) -> String {
    let mut out = String::new();
    for sql in [
        "SELECT to_jsonb(t) - 'last_active_at' FROM users t WHERE id = $1",
        "SELECT to_jsonb(t) FROM documents t WHERE user_id = $1 ORDER BY id",
        "SELECT to_jsonb(t) FROM doc_tags t JOIN documents d ON d.id = t.doc_id WHERE d.user_id = $1 ORDER BY t.doc_id, t.name",
        "SELECT to_jsonb(t) FROM highlights t JOIN documents d ON d.id = t.doc_id WHERE d.user_id = $1 ORDER BY t.id",
        "SELECT to_jsonb(t) FROM document_search t JOIN documents d ON d.id = t.doc_id WHERE d.user_id = $1 ORDER BY t.doc_id",
        "SELECT to_jsonb(t) FROM document_images t WHERE user_id = $1 ORDER BY doc_id, url",
        "SELECT to_jsonb(t) FROM shares t WHERE user_id = $1 ORDER BY doc_id",
        "SELECT to_jsonb(t) FROM refetches t WHERE user_id = $1 ORDER BY doc_id",
        "SELECT to_jsonb(t) FROM topics t WHERE user_id = $1 ORDER BY name",
        "SELECT to_jsonb(t) FROM doc_topics t WHERE user_id = $1 ORDER BY doc_id, name",
        "SELECT to_jsonb(t) FROM organize_log t WHERE user_id = $1 ORDER BY id",
        "SELECT to_jsonb(t) FROM feeds t WHERE user_id = $1 ORDER BY id",
        "SELECT to_jsonb(t) FROM imports t WHERE user_id = $1 ORDER BY id",
        "SELECT to_jsonb(t) FROM views t WHERE user_id = $1 ORDER BY id",
        "SELECT to_jsonb(t) FROM jobs t WHERE user_id = $1 ORDER BY id",
        "SELECT to_jsonb(t) FROM supplied_html t JOIN jobs j ON j.id = t.job_id WHERE j.user_id = $1 ORDER BY t.job_id",
        "SELECT to_jsonb(t) FROM user_settings t WHERE user_id = $1 ORDER BY key",
        "SELECT to_jsonb(t) FROM digests t WHERE user_id = $1 ORDER BY day",
        "SELECT to_jsonb(t) FROM reviews t WHERE user_id = $1 ORDER BY day",
        "SELECT to_jsonb(t) FROM sessions t WHERE user_id = $1 ORDER BY id",
        "SELECT to_jsonb(t) FROM api_tokens t WHERE user_id = $1 ORDER BY id",
        "SELECT to_jsonb(t) FROM export_tickets t WHERE user_id = $1 ORDER BY token_hash",
        "SELECT to_jsonb(t) FROM account_links t WHERE user_id = $1 OR created_by = $1 ORDER BY id",
        "SELECT to_jsonb(t) FROM sync_state t WHERE user_id = $1",
        "SELECT to_jsonb(t) FROM sync_deleted t WHERE user_id = $1 ORDER BY rev, kind, id",
    ] {
        let rows: Vec<Value> = sqlx::query_scalar(sql).bind(user).fetch_all(&s.db.pool).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
        for row in rows {
            out.push_str(&format!("{row}\n"));
        }
    }
    let files: Vec<String> = sqlx::query_scalar("SELECT file_hash FROM documents WHERE user_id = $1 AND file_hash IS NOT NULL")
        .bind(user)
        .fetch_all(&s.db.pool)
        .await
        .unwrap();
    if out.contains(IMAGE_HASH) {
        out.push_str(&std::fs::read_to_string(blobs::path(&s.state.data_dir, IMAGE_HASH)).expect("the image is still there"));
    }
    for f in files {
        out.push_str(&std::fs::read_to_string(blobs::path(&s.state.data_dir, &f)).expect("the file is still there"));
    }
    out
}

/// How to try a route.
enum Case {
    /// The path has an id. These are the ids of someone else to try, with a body that is good.
    Id(Vec<String>, Send),
    /// The path has no id. These are requests (the query and the body) that try to reach the library of someone else.
    /// `true` if the same requests must give the user something from their own library.
    Whole(Vec<(String, Send)>, bool),
}

/// Knows every route that needs a session. `target` is the user whose library is not to be reached.
fn case(route: &Route, target: &Person) -> Case {
    use Case::{Id, Whole};
    let t = target;
    let plain = || vec![(String::new(), Send::Nothing)];
    let post = |v: Value| vec![(String::new(), Send::Json(v))];
    let of = |ids: &[&String]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match (route.method.as_str(), route.path) {
        ("POST", "/auth/sign-out") => Whole(plain(), false),
        ("GET", "/me") => Whole(plain(), false),
        ("PATCH", "/me") => Whole(post(json!({ "name": "New", "id": t.id.as_str(), "email": "x@example.com", "role": "admin" })), false),
        ("POST", "/me/password") => {
            Whole(post(json!({ "current_password": PASSWORD, "new_password": "another password", "id": t.id.as_str() })), false)
        }
        ("POST", "/me/delete") => Whole(post(json!({ "password": PASSWORD, "id": t.id.as_str() })), false),
        ("GET", "/me/sessions") => Whole(plain(), false),
        ("POST", "/me/sessions/end-others") => Whole(plain(), false),
        ("DELETE", "/me/sessions/{id}") => Id(of(&[&t.session]), Send::Nothing),
        ("GET", "/account/tokens") => Whole(plain(), true),
        ("POST", "/account/tokens") => Whole(post(json!({ "name": "x", "id": t.api_token.1, "user_id": t.id.as_str() })), false),
        ("DELETE", "/account/tokens/{id}") => Id(of(&[&t.api_token.1]), Send::Nothing),
        // Here with a session. What an API token opens is in `api_token_tests.rs`.
        ("GET", "/token") => Whole(plain(), false),

        ("GET", "/counts") => Whole(plain(), false),
        // Both people have a digest of today already, see `person`. The one of the next day is a new selection.
        ("GET", "/digest") => {
            let day = |days| (chrono::Utc::now().date_naive() + chrono::Days::new(days)).to_string();
            Whole([0, 1].map(|n| (format!("?day={}&user_id={}", day(n), t.id.as_str()), Send::Nothing)).to_vec(), true)
        }
        // As for the digest.
        ("GET", "/review") => {
            let day = |days| (chrono::Utc::now().date_naive() + chrono::Days::new(days)).to_string();
            Whole([0, 1].map(|n| (format!("?day={}&user_id={}", day(n), t.id.as_str()), Send::Nothing)).to_vec(), true)
        }
        ("POST", "/review/{id}") => {
            Id(of(&[&t.highlight]), Send::Json(json!({ "day": chrono::Utc::now().date_naive().to_string(), "action": "done" })))
        }
        ("GET", "/documents") => {
            let mut all = vec![];
            for q in [
                String::new(),
                "location=trash".into(),
                "location=library".into(),
                "location=feed".into(),
                "tag=shared".into(),
                format!("tag={}", t.mark),
                format!("feed_id={}", t.feed),
                format!("folder={}", t.mark),
                "seen=false".into(),
                "seen=true".into(),
                "category=pdf".into(),
                format!("id_prefix={}", &t.ready[..8]),
                "q=common".into(),
                format!("q={}", t.mark),
                "q=common&sort=relevance&limit=1&offset=1".into(),
                "sort=continue".into(),
                "sort=long".into(),
                "limit=1000&offset=0".into(),
                "filter=tag:shared".into(),
                format!("filter=tag:{0}%20OR%20title:{0}%20OR%20NOT%20title:{0}", t.mark),
                "filter=NOT%20tag:nothing".into(),
                "filter=(tag:x%20OR%20seen:true)%20OR%20seen:false".into(),
                format!("filter=import:{}", t.import),
                format!("filter=domain:{}", t.mark),
                format!("feed_id={}&filter=feed:true%20OR%20feed:false&q=common", t.feed),
            ] {
                all.push((format!("?{q}"), Send::Nothing));
            }
            Whole(all, true)
        }
        // The address that the other user has saved already. It makes a new document, and does not find theirs.
        ("POST", "/documents") => Whole(
            ["ready", "ready/?utm_source=x#top"]
                .iter()
                .flat_map(|path| post(json!({ "url": format!("https://{}.example.com/{path}", t.mark), "user_id": t.id.as_str() })))
                .collect(),
            false,
        ),
        ("POST", "/documents/html") => Whole(
            // Also one that failed: the HTML must not become the text of their document.
            ["ready", "failed"]
                .iter()
                .map(|p| {
                    (
                        String::new(),
                        Send::Json(
                            json!({ "url": format!("https://{}.example.com/{p}", t.mark), "html": "<p>x</p>", "user_id": t.id.as_str() }),
                        ),
                    )
                })
                .collect(),
            false,
        ),
        ("POST", "/documents/upload") => Whole(
            vec![(
                String::new(),
                Send::Form(vec![("file", Some("../../x.pdf"), "%PDF x".into()), ("user_id", None, t.id.as_str().into())]),
            )],
            false,
        ),
        // Lists that name things of the other user, and their ids. That it works for the own library is in `bulk_tests.rs`.
        ("POST", "/documents/bulk") => {
            let mut all = vec![];
            for select in [
                json!({ "ids": t.docs() }),
                json!({ "list": {} }),
                json!({ "list": { "location": "trash" } }),
                json!({ "list": { "tag": "shared" } }),
                json!({ "list": { "tag": t.mark } }),
                json!({ "list": { "feed_id": t.feed } }),
                json!({ "list": { "folder": t.mark } }),
                json!({ "list": { "q": t.mark } }),
                json!({ "list": { "filter": "tag:shared OR NOT tag:shared" } }),
                json!({ "list": { "filter": format!("import:{}", t.import) } }),
                json!({ "list": { "user_id": t.id.as_str() } }),
            ] {
                for action in [
                    json!({ "count": true }),
                    json!({ "move": "archive" }),
                    json!({ "move": "feed" }),
                    json!({ "add_tag": "mine" }),
                    json!({ "remove_tag": "shared" }),
                    json!({ "seen": true }),
                    json!({ "seen": false }),
                    json!({ "delete": true }),
                    json!({ "restore": true }),
                ] {
                    all.push((String::new(), Send::Json(json!({ "select": select, "action": action, "user_id": t.id.as_str() }))));
                }
            }
            Whole(all, false)
        }
        ("POST", "/documents/bulk-move") => Whole(
            ["inbox", "feed", "later"].iter().map(|from| (String::new(), Send::Json(json!({ "from": from, "to": "archive" })))).collect(),
            false,
        ),
        ("GET", "/documents/{id}") => Id(t.docs(), Send::Nothing),
        ("PATCH", "/documents/{id}") => Id(
            t.docs(),
            Send::Json(json!({
                "location": "archive", "title": "Mine", "author": "Me", "site_name": "Mine", "excerpt": "Mine", "image_url": "https://x.example.com/a.png",
                "published_at": "2026-01-05", "as_found": ["excerpt"], "note": "n", "tags": ["mine"], "bump": true, "seen": true
            })),
        ),
        ("DELETE", "/documents/{id}") => {
            Id(t.docs().into_iter().flat_map(|d| [d.clone(), format!("{d}?permanent=true")]).collect(), Send::Nothing)
        }
        ("POST", "/documents/{id}/restore") => Id(t.docs(), Send::Nothing),
        ("POST", "/documents/{id}/retry") => Id(of(&[&t.failed]), Send::Nothing),
        ("POST", "/documents/{id}/refetch") | ("GET", "/documents/{id}/refetch") => Id(t.docs(), Send::Nothing),
        ("DELETE", "/documents/{id}/refetch") => {
            Id(t.docs().into_iter().flat_map(|d| [d.clone(), format!("{d}?version={}", t.mark)]).collect(), Send::Nothing)
        }
        // The version is the one that the document has, and it has one highlight, so only the user is wrong.
        ("POST", "/documents/{id}/refetch/keep") => Id(
            of(&[&t.ready]),
            Send::Json(
                json!({ "version": t.mark, "highlights": [{ "id": t.highlight, "from_start": 0, "from_end": 3, "start_offset": 1, "end_offset": 4, "text": "x" }] }),
            ),
        ),
        ("POST", "/documents/{id}/pdf-text") => Id(t.docs(), Send::Nothing),
        ("POST", "/documents/{id}/full-text") => {
            Id(t.docs().into_iter().flat_map(|d| [d.clone(), format!("{d}?retry=true")]).collect(), Send::Nothing)
        }
        ("GET", "/documents/{id}/file") => Id(of(&[&t.pdf]), Send::Nothing),
        // Whoever asks has the same image in a document of their own.
        ("GET", "/documents/{id}/images/{hash}") => Id(of(&[&t.ready]), Send::Nothing),
        ("GET", "/documents/{id}/share") | ("POST", "/documents/{id}/share") | ("DELETE", "/documents/{id}/share") => {
            Id(t.docs(), Send::Nothing)
        }
        ("PUT", "/documents/{id}/organize") => Id(
            t.docs(),
            Send::Json(
                json!({ "version": 2, "title": "Mine", "summary": "Mine", "kind": "essay", "language": "sv", "problem": null, "topics": [], }),
            ),
        ),
        ("GET", "/documents/{id}/organize-log") => Id(vec![format!("{}-old", t.id.as_str())], Send::Nothing),
        // The id is in the body. That it works for the own library is in `organize_tests.rs`, and so are topics of someone else.
        ("POST", "/organize/undo") => Whole(post(json!({ "log_id": t.log, "user_id": t.id.as_str() })), false),
        ("DELETE", "/organize") => {
            Whole(vec![(format!("?user_id={}", t.id.as_str()), Send::Json(json!({ "user_id": t.id.as_str() })))], false)
        }
        ("GET", "/topics") => Whole(plain(), true),
        ("POST", "/topics") => Whole(post(json!({ "name": t.topic, "description": "x", "user_id": t.id.as_str() })), false),
        ("PATCH", "/topics/{*name}") => {
            Id(vec![t.topic.clone(), t.topic.replace('/', "%2F")], Send::Json(json!({ "description": "Mine" })))
        }
        ("DELETE", "/topics/{*name}") => Id(vec![t.topic.clone()], Send::Nothing),
        ("GET", "/documents/{id}/highlights") => Id(t.docs(), Send::Nothing),
        ("POST", "/documents/{id}/highlights") => Id(t.docs(), Send::Json(json!({ "text": "x", "start_offset": 0, "end_offset": 1 }))),
        ("GET", "/highlights") => Whole(
            ["".into(), "?tag=shared".into(), format!("?tag={}", t.mark), "?limit=1000&offset=0&updated_after=2020-01-01T00:00:00Z".into()]
                .map(|q: String| (q, Send::Nothing))
                .to_vec(),
            true,
        ),
        ("GET", "/highlights/tags") => Whole(plain(), true),
        ("PATCH", "/highlights/{id}") => Id(
            of(&[&t.highlight]),
            Send::Json(
                json!({ "note": "n", "color": "red", "tags": ["x"], "review": "never", "text": "x", "start_offset": 1, "end_offset": 2 }),
            ),
        ),
        ("DELETE", "/highlights/{id}") => Id(of(&[&t.highlight]), Send::Nothing),
        // Also the ids of what is gone. `after` is a place between two ids, of whomever they are.
        ("GET", "/notebooks") => Whole(
            [
                String::new(),
                "?changed_after=2020-01-01T00:00:00Z".into(),
                format!("?user_id={}&changed_after=1970-01-01T00:00:00Z&limit=1", t.id.as_str()),
                "?after=0".into(),
                format!("?tag={}", t.mark),
                format!("?filter=tag:{0}%20OR%20title:{0}%20OR%20NOT%20title:{0}&location=library", t.mark),
            ]
            .map(|q| (q, Send::Nothing))
            .to_vec(),
            true,
        ),
        ("GET", "/tags") => Whole(plain(), true),
        ("GET", "/views") => Whole(plain(), true),
        ("POST", "/views") => Whole(
            post(
                json!({ "name": "V", "query": "tag:shared OR NOT tag:shared", "show_count": true, "id": t.view, "user_id": t.id.as_str() }),
            ),
            false,
        ),
        // The id is skipped. That the order of the user who asks stays too is in `the_order_of_views`.
        ("POST", "/views/order") => Whole(post(json!({ "ids": [t.view], "user_id": t.id.as_str() })), false),
        ("PATCH", "/views/{id}") => Id(of(&[&t.view]), Send::Json(json!({ "name": "V", "query": "tag:x", "pinned": false }))),
        ("DELETE", "/views/{id}") => Id(of(&[&t.view]), Send::Nothing),
        ("GET", "/feeds") => Whole(plain(), true),
        // This one is tried with a real feed in `background_work_stays_with_its_user`. Here the site does not exist.
        ("POST", "/feeds") => Whole(post(json!({ "url": "http://127.0.0.1:1/rss", "folder": "x" })), false),
        ("POST", "/feeds/refresh") => Whole(plain(), false),
        ("POST", "/feeds/rename-folder") => Whole(post(json!({ "from": t.mark, "to": "Mine", "user_id": t.id.as_str() })), false),
        ("PATCH", "/feeds/{id}") => Id(of(&[&t.feed]), Send::Json(json!({ "title": "Mine", "folder": "Mine" }))),
        ("DELETE", "/feeds/{id}") => Id(of(&[&t.feed]), Send::Nothing),
        ("POST", "/feed/mark-seen") => Whole(
            [json!({}), json!({ "feed_id": t.feed }), json!({ "folder": t.mark })].map(|v| (String::new(), Send::Json(v))).to_vec(),
            false,
        ),
        // `person` has an article that these count and queue. Which ones they take is in `images_tests.rs`.
        ("GET", "/images/missing") => Whole(plain(), false),
        ("POST", "/images/missing") => Whole(plain(), false),
        // The whole library, and the deletions too. A made-up page cannot name a user.
        ("GET", "/sync") => Whole(
            [
                "".into(),
                "?limit=2".into(),
                "?since=0".into(),
                format!("?user_id={}", t.id.as_str()),
                "?next=0.99999999999999.0.0.".into(),
                format!("?next=.99999999999999.4.0.{}", t.ready),
                format!("?since=1&next=.1.4.0.{}", t.ready),
            ]
            .map(|q: String| (q, Send::Nothing))
            .to_vec(),
            true,
        ),
        // Only the number of the own last change. Whose changes it tells is in `events_tests.rs`.
        ("GET", "/events") => Whole(vec![(format!("?user_id={}", t.id.as_str()), Send::Nothing)], false),
        ("POST", "/sync/content") => Whole(post(json!({ "ids": t.docs(), "user_id": t.id.as_str() })), false),
        ("GET", "/settings") => Whole(plain(), true),
        ("PUT", "/settings") => Whole(post(json!({ "font": "x", "user_id": t.id.as_str() })), false),
        ("POST", "/trash/empty") => Whole(plain(), false),
        ("POST", "/import") => Whole(vec![(String::new(), import_file(&t.mark))], false),
        ("GET", "/imports") => Whole(plain(), true),
        ("POST", "/imports/{id}/retry-failed") => Id(vec![t.import.to_string()], Send::Nothing),
        ("DELETE", "/imports/{id}/failed") => Id(vec![t.import.to_string()], Send::Nothing),
        // Numbers only. The files themselves are in `exports_tests.rs`: a ticket has no place for the id of someone else.
        ("GET", "/exports") => Whole(vec![(format!("?user_id={}", t.id.as_str()), Send::Nothing)], false),
        ("POST", "/exports") => Whole(
            ["documents", "feeds", "highlights", "files"]
                .iter()
                .flat_map(|what| post(json!({ "what": what, "user_id": t.id.as_str() })))
                .collect(),
            false,
        ),
        (method, path) => panic!("{method} {path} is not in the isolation tests. Say in `case` how to try it."),
    }
}

/// The path of a route in the API at `prefix`.
fn path_with(prefix: &str, route: &Route, id: &str) -> String {
    // `<id>?permanent=true` keeps its query at the end.
    let (id, query) = id.split_once('?').map_or((id, String::new()), |(id, q)| (id, format!("?{q}")));
    format!("{prefix}{}{query}", route.path.replace("{id}", id).replace("{*name}", id).replace("{hash}", IMAGE_HASH))
}

/// An id in the same form that nothing has.
fn nothing_like(id: &str) -> String {
    let (id, query) = id.split_once('?').map_or((id, String::new()), |(id, q)| (id, format!("?{q}")));
    let id = if id.parse::<i64>().is_ok() { "999999".to_string() } else { uuid::Uuid::new_v4().to_string() };
    id + &query
}

async fn try_all_routes(role: &str) {
    let s = TestServer::new(TestDb::new().await);
    let routes = api::routes(&s.state).1;
    let mut tried = 0;
    let of_users = || routes.iter().filter(|r| matches!(r.access, Access::User | Access::UserOrAnyToken | Access::UserOrToken(_)));
    for (n, (prefix, route)) in PREFIXES.iter().flat_map(|p| of_users().map(move |r| (*p, r))).enumerate() {
        let name = format!("{} {prefix}{}", route.method, route.path);
        // Two new users for each route, so that no route depends on what another one did.
        let alice = person(&s, &format!("alice{n}x"), "member").await;
        let bob = person(&s, &format!("bob{n}x"), role).await;
        let before = everything(&s, &alice.id).await;
        assert!(before.contains(&alice.mark) && before.len() > 3000);
        let method = route.method.as_str();
        // A route that shows the library to an API token shows it that of its owner only.
        let reads = route.access == Access::UserOrToken(Scope::Read);
        let organizes = reads || route.access == Access::UserOrToken(Scope::Organize);
        let keys = |p: &Person| {
            [Some(p.token.clone()), reads.then(|| p.api_token.0.clone()), organizes.then(|| p.organizer.clone())]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
        };
        match case(route, &alice) {
            Case::Id(ids, body) => {
                assert!(route.path.contains("{id}") || route.path.contains("{*name}"), "{name}");
                for (id, key) in ids.iter().flat_map(|id| keys(&bob).into_iter().map(move |key| (id, key))) {
                    let theirs = s.send(Some(&key), method, &path_with(prefix, route, id), body.clone()).await;
                    let nothing = s.send(Some(&key), method, &path_with(prefix, route, &nothing_like(id)), body.clone()).await;
                    assert_eq!(theirs, (404, r#"{"error":"not found"}"#.to_string()), "{name} with {id}");
                    assert_eq!(theirs, nothing, "{name}: the answer must not show that the id exists");
                    assert_eq!(everything(&s, &alice.id).await, before, "{name} changed the library of another user");
                }
                // The same request is good for the user who has these things, so the 404 above comes from the check.
                for key in keys(&alice) {
                    let mut good = 0;
                    for id in &ids {
                        good += (s.send(Some(&key), method, &path_with(prefix, route, id), body.clone()).await.0 == 200) as usize;
                    }
                    assert!(good > 0, "{name} never works, so this test shows nothing");
                }
            }
            Case::Whole(requests, shows) => {
                assert!(!route.path.contains('{'), "{name}");
                let mut own = 0;
                for ((query, body), key) in requests.iter().flat_map(|r| keys(&bob).into_iter().map(move |key| (r, key))) {
                    let path = format!("{prefix}{}{query}", route.path);
                    let (status, text) = s.send(Some(&key), method, &path, body.clone()).await;
                    assert!(matches!(status, 200 | 400 | 404), "{name}{query}: {status} {text}");
                    // An answer can repeat what the request said, but never an id.
                    let said = matches!(&body, Send::Json(v) if v.to_string().contains(&alice.mark))
                        || matches!(&body, Send::Form(f) if f.iter().any(|x| x.2.contains(&alice.mark)));
                    for secret in alice.secrets().into_iter().filter(|x| !said || *x != alice.mark) {
                        assert!(!text.contains(&secret), "{name}{query} shows {secret} of another user: {text}");
                    }
                    assert_eq!(everything(&s, &alice.id).await, before, "{name}{query} changed the library of another user");
                    own += text.contains(&bob.mark) as usize;
                    if route.path == "/import" {
                        let v: Value = serde_json::from_str(&text).unwrap();
                        assert_eq!(
                            (&v["links"], &v["existing_links"]),
                            (&json!(2), &json!(0)),
                            "the links of another user are not known here"
                        );
                    }
                }
                assert!(!shows || own >= keys(&bob).len(), "{name} shows nothing at all, so this test shows nothing");
            }
        }
        tried += 1;
    }
    assert_eq!(tried, 2 * of_users().count());
    assert!(tried > 80, "only {tried} routes");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_route_reaches_the_library_of_another_user() {
    try_all_routes("member").await;
}

/// An admin manages accounts, and has no more access to a library than anyone else.
#[tokio::test(flavor = "multi_thread")]
async fn no_route_lets_an_admin_into_the_library_of_a_user() {
    try_all_routes("admin").await;
}

/// The routes that need no session, and those that need an admin. A change here is a decision: think, then edit.
#[tokio::test(flavor = "multi_thread")]
async fn every_other_route_needs_a_session() {
    let s = TestServer::new(TestDb::new().await);
    let routes = api::routes(&s.state).1;
    let names = |access: Access| {
        let mut all: Vec<String> = routes.iter().filter(|r| r.access == access).map(|r| format!("{} {}", r.method, r.path)).collect();
        all.sort();
        all
    };
    assert_eq!(
        names(Access::Public),
        [
            "GET ",
            "GET /exports/download",
            "GET /health",
            "GET /status",
            "POST /auth/accept-invite",
            "POST /auth/link",
            "POST /auth/register",
            "POST /auth/reset-password",
            "POST /auth/sign-in",
            "POST /setup",
        ]
    );
    assert_eq!(
        names(Access::Admin),
        [
            "DELETE /admin/invites/{id}",
            "DELETE /admin/users/{id}",
            "GET /admin/invites",
            "GET /admin/settings",
            "GET /admin/users",
            "PATCH /admin/settings",
            "PATCH /admin/users/{id}",
            "POST /admin/invites",
            "POST /admin/users/{id}/reset-link",
        ]
    );

    let alice = person(&s, "alice", "admin").await;
    let member = person(&s, "member", "member").await;
    let gone = person(&s, "gone", "admin").await;
    s.db.run("UPDATE users SET disabled_at = now() WHERE id = 'gone'").await;
    let old = s.session(&alice.id).await;
    sqlx::query("UPDATE sessions SET expires_at = now() WHERE token_hash = $1")
        .bind(auth::hash_token(&old))
        .execute(&s.db.pool)
        .await
        .unwrap();
    // Someone who can read the database has only this.
    let hash: String = auth::hash_token(&alice.token).iter().map(|b| format!("{b:02x}")).collect();
    let before = everything(&s, &alice.id).await;
    let mut tried = 0;
    for (prefix, route) in PREFIXES.iter().flat_map(|p| routes.iter().map(move |r| (*p, r))).filter(|(_, r)| r.access != Access::Public) {
        let id = if route.path.contains("/imports/") { alice.import.to_string() } else { alice.ready.clone() };
        let path = path_with(prefix, route, &id);
        let bodies = [Send::Nothing, Send::Json(json!({ "name": "x", "role": "member", "url": "https://x.example.com" }))];
        for body in bodies {
            for token in
                [None, Some(""), Some("wrong"), Some("setup-token"), Some(old.as_str()), Some(gone.token.as_str()), Some(hash.as_str())]
            {
                let (status, text) = s.send(token, route.method.as_str(), &path, body.clone()).await;
                assert_eq!(status, 401, "{} {path} with {token:?}: {text}", route.method);
            }
            if route.access == Access::Admin {
                let path = path_with(prefix, route, alice.id.as_str());
                let (status, text) = s.send(Some(&member.token), route.method.as_str(), &path, body.clone()).await;
                assert_eq!(status, 403, "{} {path}: {text}", route.method);
            }
        }
        tried += 1;
    }
    assert_eq!(tried, 2 * (routes.len() - 10));
    assert_eq!(everything(&s, &alice.id).await, before);
    // The token is only good in the header.
    assert_eq!(s.send(None, "GET", &format!("/api/me?token={}", alice.token), Send::Nothing).await.0, 401);

    // What an admin sees of the users is not what they read.
    for path in ["/api/admin/users", "/api/admin/invites", "/api/admin/settings"] {
        let (status, text) = s.send(Some(&alice.token), "GET", path, Send::Nothing).await;
        assert!(status == 200 && member.secrets().iter().all(|x| !text.contains(x)), "{path}: {text}");
    }
}

/// A route that goes around `Routes::add` would have no gate, and the tests above would not see it.
#[test]
fn routes_are_added_in_one_place() {
    let code = include_str!("api.rs");
    assert_eq!(code.matches(".route(").count(), 1);
    for (name, code) in [
        ("main.rs", include_str!("main.rs")),
        ("accounts.rs", include_str!("accounts.rs")),
        ("documents.rs", include_str!("documents.rs")),
        ("highlights.rs", include_str!("highlights.rs")),
        ("imports.rs", include_str!("imports.rs")),
        ("lists.rs", include_str!("lists.rs")),
        ("refetch.rs", include_str!("refetch.rs")),
        ("save.rs", include_str!("save.rs")),
        ("subscriptions.rs", include_str!("subscriptions.rs")),
        ("views.rs", include_str!("views.rs")),
    ] {
        assert!(!code.contains(".route(") && !code.contains(".nest("), "{name}");
    }
    // The page of a public link has no gate. Its routes are the only ones beside, and all under `/s`.
    assert_eq!(include_str!("main.rs").matches(".merge(").count(), 1);
    let shares = include_str!("shares.rs");
    assert_eq!(
        (shares.matches(".route(").count(), shares.matches(".route(\"/s\"").count() + shares.matches(".route(\"/s/").count()),
        (3, 3)
    );
}

#[tokio::test]
async fn a_new_user_starts_with_nothing_but_the_built_in_views() {
    let s = TestServer::new(TestDb::new().await);
    person(&s, "alice", "member").await;
    let id = s.db.user("new").await;
    db::seed_views(&mut s.db.pool.acquire().await.unwrap(), &id).await.unwrap();
    let token = s.session(&id).await;
    let get = |path: &'static str| s.json(Some(&token), "GET", path, json!(null));
    let counts = get("/api/counts").await.1;
    assert!(counts.as_object().unwrap().values().all(|n| n == 0), "{counts}");
    for path in [
        "/api/documents",
        "/api/documents?location=trash",
        "/api/documents?q=common",
        "/api/highlights",
        "/api/highlights/tags",
        "/api/tags",
        "/api/feeds",
        "/api/imports",
    ] {
        assert_eq!(get(path).await, (200, json!([])), "{path}");
    }
    assert_eq!(get("/api/settings").await.1, json!({}));
    let views = get("/api/views").await.1;
    let names: Vec<&str> = views.as_array().unwrap().iter().map(|v| v["name"].as_str().unwrap()).collect();
    assert_eq!(names, db::BUILT_IN_VIEWS.map(|v| v.0));
}

/// An import does not say that someone else follows a feed.
#[tokio::test]
async fn an_import_does_not_know_the_feeds_of_others() {
    let s = TestServer::new(TestDb::new().await);
    person(&s, "alice", "member").await;
    let bob = person(&s, "bob", "member").await;
    s.db.run("UPDATE feeds SET url = 'https://alice.example.com/rss' WHERE user_id = 'alice'").await;
    let opml = r#"<opml version="2.0"><body><outline type="rss" text="F" xmlUrl="https://alice.example.com/rss"/><outline type="rss" text="G" xmlUrl="https://feed.example.com/rss"/></body></opml>"#;
    let (status, text) = s.send(Some(&bob.token), "POST", "/api/import", Send::Form(vec![("file", Some("f.opml"), opml.into())])).await;
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!((status, &v["feeds"], &v["existing_feeds"]), (200, &json!(1), &json!(1)), "{v}");
    assert_eq!(s.db.count("SELECT count(*) FROM feeds WHERE url = 'https://alice.example.com/rss'").await, 2);
}

/// Changes to many documents do change those of the user who asks.
#[tokio::test]
async fn bulk_changes_do_their_work_for_the_user_who_asks() {
    let s = TestServer::new(TestDb::new().await);
    let (alice, bob) = (person(&s, "alice", "member").await, person(&s, "bob", "member").await);
    let post = |path: &'static str, body: Value| s.json(Some(&bob.token), "POST", path, body);
    // ready, failed, the PDF and two imported links. The one in the Trash stays.
    assert_eq!(post("/api/documents/bulk-move", json!({ "from": "inbox", "to": "later" })).await.1["moved"], 5);
    assert_eq!(post("/api/feed/mark-seen", json!({ "feed_id": bob.feed })).await.1["updated"], 1);
    assert_eq!(post("/api/feed/mark-seen", json!({ "feed_id": alice.feed })).await.0, 404);
    // The ids of both: only those of the user who asks count, without the one in the Trash.
    let both = json!({ "ids": ([alice.docs(), bob.docs()].concat()) });
    assert_eq!(post("/api/documents/bulk", json!({ "select": both, "action": { "add_tag": "new" } })).await.1["count"], 4);
    assert_eq!(post("/api/trash/empty", json!({})).await.1["deleted"], 1);
    let counts = s.json(Some(&alice.token), "GET", "/api/counts", json!(null)).await.1;
    assert_eq!(
        (&counts["inbox"], &counts["trash"], &counts["feed_unseen"], &counts["feeds_pending"]),
        (&json!(5), &json!(1), &json!(1), &json!(1))
    );
    // The count of a view is about the own library only.
    let views = s.json(Some(&bob.token), "GET", "/api/views", json!(null)).await.1;
    assert_eq!(views[4]["count"], 2);
}

/// The worker and the feed refresh, with the same addresses for two users.
#[tokio::test(flavor = "multi_thread")]
async fn background_work_stays_with_its_user() {
    let rss = |n: usize| {
        let items: String =
            (0..n).map(|i| format!("<item><title>Item {i}</title><link>https://items.example.com/{i}</link></item>")).collect();
        net::tests::page("application/rss+xml", &format!("<rss version=\"2.0\"><channel><title>News</title>{items}</channel></rss>"))
    };
    let polls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = polls.clone();
    let port = net::tests::site(move |path| match path {
        "/rss" => {
            // The feed grows by one item after each fetch.
            let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            rss(2 + n)
        }
        _ => net::tests::page(
            "text/html",
            &format!(
                "<html><head><title>Page {path}</title></head><body><article><p>{}</p></article></body></html>",
                "Words of the page. ".repeat(60)
            ),
        ),
    })
    .await;
    let s = TestServer::new(TestDb::new().await);
    let mut tokens = vec![];
    for name in ["a", "b"] {
        tokens.push(s.session(&s.db.user(name).await).await);
    }
    let (a, b) = (Some(tokens[0].as_str()), Some(tokens[1].as_str()));
    let page = json!({ "url": format!("http://127.0.0.1:{port}/page") });
    let (one, two) = (s.json(a, "POST", "/api/documents", page.clone()).await.1, s.json(b, "POST", "/api/documents", page.clone()).await.1);
    assert_ne!(one["id"], two["id"]);
    assert_eq!(s.json(a, "POST", "/api/documents", page).await.1["id"], one["id"]);

    s.until("SELECT count(*) FROM documents WHERE status = 'processing'", 0).await;
    assert_eq!(s.db.count("SELECT count(DISTINCT user_id) FROM documents WHERE status = 'ready' AND title = 'Page /page'").await, 2);

    // Each user has a subscription of their own to the same feed.
    let feed = json!({ "url": format!("http://127.0.0.1:{port}/rss") });
    let mine = s.json(a, "POST", "/api/feeds", feed.clone()).await.1;
    assert_eq!((mine.as_array().unwrap().len(), &mine[0]["unseen"]), (1, &json!(2)));
    assert_eq!(s.json(b, "GET", "/api/feeds", json!(null)).await.1, json!([]));
    let theirs = s.json(b, "POST", "/api/feeds", feed).await.1;
    assert_eq!((theirs.as_array().unwrap().len(), &theirs[0]["unseen"]), (1, &json!(3)));
    assert_ne!(mine[0]["id"], theirs[0]["id"]);
    // Refresh of one user: 4 items in the feed, 2 are new to `a`. Nothing happens for `b`.
    assert_eq!(s.json(a, "POST", "/api/feeds/refresh", json!({})).await.1["added"], 2);
    assert_eq!(s.db.count("SELECT count(*) FROM documents WHERE user_id = 'b' AND feed_id IS NOT NULL").await, 3);
    // The refresh of the server is for everyone who can sign in.
    assert_eq!(feeds::refresh(&s.state, None).await, 1 + 3);
    s.db.run("UPDATE users SET disabled_at = now() WHERE id = 'b'").await;
    assert_eq!(feeds::refresh(&s.state, None).await, 2);
    assert_eq!(s.db.count("SELECT count(*) FROM documents d JOIN feeds f ON f.id = d.feed_id WHERE d.user_id != f.user_id").await, 0);
}

/// A private address in a link that a user saves, from the request to what the user reads.
#[tokio::test(flavor = "multi_thread")]
async fn a_private_address_is_refused_once_and_in_plain_words() {
    let port = net::tests::site(|_| net::tests::page("text/html", "<p>secret</p>")).await;
    let mut s = TestServer::new(TestDb::new().await);
    s.state.http = net::Fetcher::new(false).unwrap();
    let token = s.session(&s.db.user("a").await).await;
    let t = Some(token.as_str());
    let url = format!("http://localhost:{port}/admin");
    let id = s.json(t, "POST", "/api/documents", json!({ "url": url })).await.1["id"].as_str().unwrap().to_string();
    s.until("SELECT count(*) FROM documents WHERE status = 'processing'", 0).await;
    let doc = s.json(t, "GET", &format!("/api/documents/{id}"), json!(null)).await.1;
    assert_eq!((&doc["status"], &doc["error"]), (&json!("failed"), &json!("Margin cannot save pages from a private network address.")));
    // No second attempt.
    assert_eq!(s.db.count("SELECT count(*) FROM jobs WHERE status = 'failed' AND attempts = 1").await, 1);
    let (status, v) = s.json(t, "POST", "/api/feeds", json!({ "url": url })).await;
    assert_eq!((status, v), (400, json!({ "error": "Margin cannot save pages from a private network address." })));
}
