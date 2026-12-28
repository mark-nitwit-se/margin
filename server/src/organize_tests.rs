//! What a job writes through an `organize` token: the limits of each value, what is the user's, the log, the undo and the way back.

use crate::testdb::{TestDb, TestServer};
use crate::{auth, db};
use serde_json::{json, Value};

struct Setup {
    s: TestServer,
    session: String,
    token: String,
}

const DOC: &str = "/api/v1/documents/d1";
const PUT: &str = "/api/v1/documents/d1/organize";

async fn setup() -> Setup {
    let s = TestServer::new(TestDb::new().await);
    let session = s.session(&s.db.user("a").await).await;
    let token = s.json(Some(&session), "POST", "/api/account/tokens", json!({ "name": "Job", "scope": "organize" })).await.1["token"]
        .as_str()
        .unwrap()
        .to_string();
    let t = Setup { s, session, token };
    t.documents(2).await;
    for name in ["ai", "ai/agents", "rust", "food"] {
        t.user("POST", "/api/topics", json!({ "name": name, "description": format!("About {name}") })).await;
    }
    t
}

impl Setup {
    async fn documents(&self, n: i64) {
        sqlx::query(
            "INSERT INTO documents (user_id, id, url, title, content_html, saved_at, updated_at)
             SELECT 'a', 'd' || i, 'https://x.example.com/' || i, 'Found ' || i, '<p>plain body</p>', now() - i * interval '1 minute', '2026-01-01' FROM generate_series(1, $1) i ON CONFLICT DO NOTHING",
        )
        .bind(n)
        .execute(&self.s.db.pool)
        .await
        .unwrap();
        let mut conn = self.s.db.pool.acquire().await.unwrap();
        for i in 1..=n {
            db::index_doc(&mut conn, &format!("d{i}"), &format!("Found {i}"), None, "plain body").await.unwrap();
        }
    }

    async fn user(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, v) = self.s.json(Some(&self.session), method, path, body).await;
        assert_eq!(status, 200, "{method} {path}: {v}");
        v
    }

    /// A write of the job with version 1.
    async fn job(&self, mut body: Value) -> (u16, Value) {
        body.as_object_mut().unwrap().entry("version").or_insert(json!(1));
        self.s.json(Some(&self.token), "PUT", PUT, body).await
    }

    async fn job_ok(&self, body: Value) -> (Value, Value) {
        let (status, v) = self.job(body).await;
        assert_eq!(status, 200, "{v}");
        self.done(v).await
    }

    /// The names in the answer to a write. Its row must be the one that the next sync brings, with the same number.
    async fn done(&self, v: Value) -> (Value, Value) {
        let sync = self.user("GET", "/api/sync", json!(null)).await;
        let now = sync["documents"].as_array().unwrap().iter().find(|d| d["id"] == v["document"]["id"]).unwrap();
        assert_eq!(&v["document"], now);
        (v["changed"].clone(), v["left"].clone())
    }

    async fn doc(&self) -> Value {
        self.user("GET", DOC, json!(null)).await
    }

    async fn log(&self) -> Vec<Value> {
        self.user("GET", "/api/documents/d1/organize-log", json!(null)).await.as_array().unwrap().clone()
    }

    async fn undo(&self, id: &Value) -> (Value, Value) {
        let v = self.user("POST", "/api/organize/undo", json!({ "log_id": id })).await;
        self.done(v).await
    }

    async fn found(&self, q: &str) -> usize {
        self.user("GET", &format!("/api/documents?q={q}"), json!(null)).await.as_array().unwrap().len()
    }

    /// The rows without what counts changes, and without the log.
    async fn rows(&self) -> Vec<String> {
        let mut all = vec![];
        for sql in [
            "SELECT (to_jsonb(d) - 'rev' - 'last_opened_at' - 'seen')::text FROM documents d ORDER BY id",
            "SELECT to_jsonb(t)::text FROM doc_topics t ORDER BY doc_id, name",
            "SELECT to_jsonb(t)::text FROM topics t ORDER BY user_id, name",
            "SELECT to_jsonb(t)::text FROM document_search t ORDER BY doc_id",
        ] {
            all.extend(sqlx::query_scalar::<_, String>(sql).fetch_all(&self.s.db.pool).await.unwrap());
        }
        all
    }
}

fn all() -> Value {
    json!({ "title": "Better title", "summary": "A walrus.", "kind": "essay", "language": "en", "problem": "paywall", "topics": ["rust", "ai/agents"] })
}

#[tokio::test]
async fn a_job_writes_each_field_once() {
    let t = setup().await;
    let updated = t.doc().await["updated_at"].clone();
    let rev = "SELECT rev FROM documents WHERE id = 'd1'";
    assert_eq!(t.job_ok(all()).await, (json!(["kind", "language", "problem", "summary", "title", "topics"]), json!([])));
    let doc = t.doc().await;
    for field in ["title", "summary", "kind", "language", "problem"] {
        assert_eq!(doc[field], all()[field], "{field}");
    }
    // Sorted. A job leaves the time of the last change as it is, and shows the title as one that no other job may change.
    assert_eq!((&doc["topics"], &doc["updated_at"], &doc["edited_fields"]), (&json!(["ai/agents", "rust"]), &updated, &json!(["title"])));
    assert_eq!(
        t.s.db
            .count("SELECT count(*) FROM documents WHERE organized_at IS NOT NULL AND organize_version = 1 AND found_title = 'Found 1'")
            .await,
        1
    );
    let log = t.log().await;
    assert_eq!(log.len(), 1);
    assert_eq!((&log[0]["by"], &log[0]["token"]), (&json!("token"), &json!("Job")));
    assert_eq!(
        log[0]["before"],
        json!({ "title": "Found 1", "summary": null, "kind": null, "language": null, "problem": null, "topics": [] })
    );
    assert_eq!(log[0]["after"]["topics"], json!(["ai/agents", "rust"]));

    // The same again changes nothing at all.
    let before = (t.rows().await, t.s.db.count(rev).await);
    assert_eq!(t.job_ok(all()).await, (json!([]), json!([])));
    assert_eq!((t.rows().await, t.s.db.count(rev).await), before);
    assert_eq!(t.log().await.len(), 1);
    // A new version of the instructions that finds the same. The document is done, and no client hears of it.
    assert_eq!(t.job_ok(json!({ "version": 2, "kind": "essay" })).await, (json!([]), json!([])));
    assert_eq!((t.s.db.count("SELECT count(*) FROM documents WHERE organize_version = 2").await, t.s.db.count(rev).await), (1, before.1));
    assert_eq!(t.log().await.len(), 1);

    // Only what is in the request changes. The row in the log keeps the values from before its first write, and a field that is back at
    // that value leaves it. Null removes.
    assert_eq!(t.job_ok(json!({ "kind": "news", "problem": null, "summary": "A walrus." })).await, (json!(["kind", "problem"]), json!([])));
    let log = t.log().await;
    assert_eq!((log.len(), &log[0]["before"]["kind"], &log[0]["after"]["kind"]), (1, &json!(null), &json!("news")));
    assert_eq!(
        (log[0]["before"].get("problem"), log[0]["after"].get("problem"), log[0]["after"].as_object().unwrap().len()),
        (None, None, 5)
    );
    assert_eq!(t.job_ok(json!({ "topics": null, "summary": " \n" })).await, (json!(["summary", "topics"]), json!([])));
    assert_eq!((&t.doc().await["topics"], &t.doc().await["summary"]), (&json!([]), &json!(null)));
    // Only a version: the job looked, and has nothing to say.
    let (status, answer) = t.s.json(Some(&t.token), "PUT", "/api/v1/documents/d2/organize", json!({ "version": 1 })).await;
    assert_eq!((status, &answer["document"]["id"], t.done(answer.clone()).await), (200, &json!("d2"), (json!([]), json!([]))));
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE organized_at IS NOT NULL").await, 2);
}

#[tokio::test]
async fn values_have_limits() {
    let t = setup().await;
    let before = t.rows().await;
    let error = |text: &str| (400, json!({ "error": text }));
    let kinds = "The kind must be one of: essay, how-to, reference, paper, book, news, project, digest, story, recipe, discussion, other.";
    let name = "A topic has small letters a to z, digits and dashes, with at most one / for a topic inside another one, and at most 40 characters. Such as ai/agents.";
    for (body, text) in [
        (json!({ "summary": "é".repeat(2001) }), "The summary is too long. It can have 2,000 characters."),
        (json!({ "kind": "blog" }), kinds),
        (json!({ "kind": "" }), kinds),
        (json!({ "language": "eng" }), "The language must be a code of two small letters, such as en."),
        (json!({ "language": "EN" }), "The language must be a code of two small letters, such as en."),
        (json!({ "problem": "none" }), "The problem must be one of: captcha, paywall, not-found, empty, wrong-format, duplicate."),
        (json!({ "topics": ["ai", "rust", "food", "ai/agents"] }), "A document can have at most 3 topics."),
        (json!({ "topics": ["ai", "nothing"] }), "There is no topic nothing. Add it first."),
        (json!({ "topics": ["Ai"] }), name),
        (json!({ "title": " \u{0} " }), "The title cannot be empty."),
        (json!({ "title": null }), "The title cannot be empty."),
        (json!({ "title": "x".repeat(501) }), "The title is too long. It can have 500 characters."),
        (json!({ "version": null }), "The version is missing or wrong. It is the number of your instructions, from 1 on."),
        (json!({ "version": 0 }), "The version is missing or wrong. It is the number of your instructions, from 1 on."),
        (json!({ "version": 1_000_001 }), "The version is missing or wrong. It is the number of your instructions, from 1 on."),
    ] {
        let mut whole = body.clone();
        // One wrong field refuses the whole request.
        whole.as_object_mut().unwrap().entry("language").or_insert(json!("sv"));
        assert_eq!(t.job(whole).await, error(text), "{body}");
    }
    // What the token cannot write is no field here, and a wrong type is no value.
    for description in ["Say \"yes\"", "Note: read this", "Two\nlines", "a\tb", "<b>", "`x`", "a;b", "\u{202e}abc", "a!"] {
        let answer = t.s.json(Some(&t.token), "POST", "/api/topics", json!({ "name": "new", "description": description })).await;
        assert_eq!(
            answer,
            error("A description from an API token is one line of letters, digits, spaces and , . - / ( ) '"),
            "{description}"
        );
    }
    for body in [
        json!({ "tags": ["x"] }),
        json!({ "note": "x" }),
        json!({ "location": "archive" }),
        json!({ "summary": 5 }),
        json!({ "topics": "ai" }),
    ] {
        assert_eq!(t.job(body.clone()).await.0, 422, "{body}");
    }
    for name_of_topic in ["", "a b", "a/b/c", "/a", "a/", "-a", "a-", "a//b", "å", "A", "a_b", "a%", "x".repeat(41).as_str(), "<b>"] {
        assert_eq!(t.s.json(Some(&t.token), "POST", "/api/topics", json!({ "name": name_of_topic })).await, error(name), "{name_of_topic}");
    }
    let long = json!({ "name": "new", "description": "é".repeat(201) });
    assert_eq!(
        t.s.json(Some(&t.token), "POST", "/api/topics", long).await,
        error("The description is too long. It can have 200 characters.")
    );
    assert_eq!(t.s.json(Some(&t.token), "POST", "/api/topics", json!({ "name": "ai" })).await, error("There is a topic ai already."));
    assert_eq!(t.rows().await, before);

    // The longest that is good, and text that looks like something else.
    let summary = format!("{}<script>alert(\"1\")</script>\n'; DROP TABLE topics; --\u{0}", "é".repeat(1900));
    t.job_ok(json!({ "summary": summary })).await;
    assert_eq!(t.doc().await["summary"], summary.replace('\u{0}', ""));
}

#[tokio::test]
async fn topics_of_a_token_are_few() {
    let t = setup().await;
    let t = &t;
    let add = |name: String| async move {
        t.s.json(Some(&t.token), "POST", "/api/v1/topics", json!({ "name": name, "description": " Small  (and large) å/ä, it's 1-2. " }))
            .await
    };
    // The first set: up to 30 topics in all, and 4 are there.
    for i in 0..26 {
        let (status, v) = add(format!("first-{i}")).await;
        assert_eq!(
            (status, &v["made_by"], &v["count"], &v["description"]),
            (200, &json!("machine"), &json!(0), &json!("Small (and large) å/ä, it's 1-2."))
        );
    }
    let full = (400, json!({ "error": "API tokens can add at most 5 topics in 24 hours. Use one that is there." }));
    assert_eq!(add("new-0".into()).await, full);
    // From then on 5 in 24 hours.
    t.s.db.run("UPDATE topics SET created_at = now() - interval '25 hours'").await;
    for i in 0..5 {
        assert_eq!(add(format!("new-{i}")).await.0, 200);
    }
    assert_eq!(add("new-5".into()).await, full);
    // Another token of the user has the same limit, and the user has none.
    let other =
        t.user("POST", "/api/account/tokens", json!({ "name": "Other", "scope": "organize" })).await["token"].as_str().unwrap().to_string();
    assert_eq!(t.s.json(Some(&other), "POST", "/api/topics", json!({ "name": "new-5" })).await, full);
    assert_eq!(t.user("POST", "/api/topics", json!({ "name": "mine" })).await["made_by"], "user");
    t.s.db.run("UPDATE topics SET created_at = now() - interval '25 hours' WHERE name = 'new-0'").await;
    assert_eq!(add("new-5".into()).await.0, 200);
    assert_eq!(add("new-6".into()).await, full);
    // In all, tokens count only what tokens made, and the user what the user made.
    t.s.db.run("UPDATE topics SET created_at = now() - interval '9 days'").await;
    t.s.db.run("INSERT INTO topics (user_id, name, made_by, created_at) SELECT 'a', 'u' || i, 'user', now() FROM generate_series(1, 300 - (SELECT count(*) FROM topics WHERE made_by = 'user')::int) i").await;
    assert_eq!(
        t.s.json(Some(&t.session), "POST", "/api/topics", json!({ "name": "one-more" })).await,
        (400, json!({ "error": "You can make at most 300 topics." }))
    );
    assert_eq!(add("one-more".into()).await.0, 200);
    t.s.db.run("DELETE FROM topics WHERE name = 'u1'").await;
    t.s.db.run("INSERT INTO topics (user_id, name, made_by, created_at) SELECT 'a', 'm' || i, 'machine', now() - interval '9 days' FROM generate_series(1, 150 - (SELECT count(*) FROM topics WHERE made_by = 'machine')::int) i").await;
    assert_eq!(add("two-more".into()).await, (400, json!({ "error": "API tokens can make at most 150 topics. Use one that is there." })));
    assert_eq!(t.user("POST", "/api/topics", json!({ "name": "two-more" })).await["made_by"], "user");
}

/// Several at the same time are no way around the limit.
#[tokio::test(flavor = "multi_thread")]
async fn topics_at_the_same_time() {
    let t = setup().await;
    let t = &t;
    t.s.db
        .run("INSERT INTO topics (user_id, name, made_by, created_at) SELECT 'a', 'u' || i, 'user', now() FROM generate_series(1, 26) i")
        .await;
    let add = |i: usize| async move { t.s.json(Some(&t.token), "POST", "/api/topics", json!({ "name": format!("new-{i}") })).await.0 };
    let all = tokio::join!(add(0), add(1), add(2), add(3), add(4), add(5), add(6));
    let good = [all.0, all.1, all.2, all.3, all.4, all.5, all.6].iter().filter(|s| **s == 200).count();
    assert_eq!((good, t.s.db.count("SELECT count(*) FROM topics WHERE made_by = 'machine'").await), (5, 5));
}

/// Each field, by who wrote it last, and what a write of a token and of the user then does.
#[tokio::test]
async fn what_the_user_wrote_stays() {
    let t = setup().await;
    let other = |field: &str| match field {
        "title" => json!("Of the job"),
        "summary" => json!("Of the job"),
        "kind" => json!("news"),
        "language" => json!("sv"),
        "problem" => json!("captcha"),
        _ => json!(["food"]),
    };
    for field in ["title", "summary", "kind", "topics", "language", "problem"] {
        // Nobody wrote it, then a token: a token can write, and write again.
        assert_eq!(t.job_ok(json!({ field: other(field) })).await, (json!([field]), json!([])), "{field}");
        assert_eq!(t.job_ok(json!({ field: all()[field] })).await, (json!([field]), json!([])), "{field}");
        // The user says the same as the token did. That makes it theirs, and is no change of the value.
        let rows = t.log().await.len();
        let answer = t.user("PUT", PUT, json!({ field: all()[field] })).await;
        assert!(answer["document"]["edited_fields"].as_array().unwrap().contains(&json!(field)), "{field}");
        assert_eq!(t.done(answer).await, (json!([]), json!([])));
        assert_eq!(t.log().await.len(), rows);
        assert_eq!(t.job_ok(json!({ field: other(field) })).await, (json!([]), json!([field])), "{field}");
        // The user can always write.
        assert_eq!(t.user("PUT", PUT, json!({ field: other(field) })).await["left"], json!([]));
        assert_eq!(t.doc().await[field], other(field));
        // The same value from the token is no conflict.
        assert_eq!(t.job_ok(json!({ field: other(field) })).await, (json!([]), json!([])));
    }
    // Together: the answer names what was left.
    assert_eq!(t.job_ok(all()).await, (json!([]), json!(["kind", "language", "problem", "summary", "title", "topics"])));
    // A field that the user made empty is theirs too.
    t.user("PUT", PUT, json!({ "summary": null })).await;
    t.user("PUT", PUT, json!({ "problem": null })).await;
    assert_eq!(t.job_ok(json!({ "summary": "Again", "problem": "empty" })).await, (json!([]), json!(["problem", "summary"])));
    // The way back takes nothing of it.
    t.user("DELETE", "/api/organize", json!(null)).await;
    assert_eq!((&t.doc().await["language"], &t.doc().await["kind"]), (&json!("sv"), &json!("news")));
    // A write by the user is no visit of the job.
    t.user("PUT", "/api/v1/documents/d2/organize", json!({ "kind": "news", "version": 9 })).await;
    assert_eq!(
        t.s.db.count("SELECT count(*) FROM documents WHERE id = 'd2' AND organized_at IS NULL AND organize_version IS NULL").await,
        1
    );
}

#[tokio::test]
async fn titles() {
    let t = setup().await;
    // By the edit of the metadata, as the app does it.
    t.user("PATCH", DOC, json!({ "title": "Mine" })).await;
    assert_eq!(t.job_ok(json!({ "title": "Of the job", "kind": "news" })).await, (json!(["kind"]), json!(["title"])));
    assert_eq!(t.doc().await["title"], "Mine");
    // The user gives it back to Margin, as an undo in the app does.
    t.user("PATCH", DOC, json!({ "title": "Found 1", "as_found": ["title"] })).await;
    assert_eq!(t.job_ok(json!({ "title": "Of the job" })).await.0, json!(["title"]));
    // A second title of the job. The one from before the first stays known.
    assert_eq!(t.job_ok(json!({ "title": "Second walrus" })).await.0, json!(["title"]));
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE found_title = 'Found 1' AND 'title' = ANY (edited_fields)").await, 1);
    assert_eq!(
        (t.found("walrus").await, t.found("Found").await),
        (1, 1),
        "the search has the new title, and the other document the old one"
    );
    // A later job of the server does not replace it.
    let sql = format!("UPDATE documents d SET {} WHERE id = 'd1'", db::unless_edited("title", "'From the page'"));
    sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&t.s.db.pool).await.unwrap();
    assert_eq!(t.doc().await["title"], "Second walrus");
    // Back to the one that Margin found: nothing is left of the job.
    t.job_ok(json!({ "title": "Found 1" })).await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE id = 'd1' AND found_title IS NULL AND edited_fields = '{}'").await, 1);
    // An edit of the user after the job makes the title theirs.
    t.job_ok(json!({ "title": "Of the job" })).await;
    t.user("PATCH", DOC, json!({ "title": "Mine" })).await;
    assert_eq!(t.job_ok(json!({ "title": "Of the job" })).await.1, json!(["title"]));
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE found_title IS NOT NULL").await, 0);

    // The page of a public link shows the title to others, so the job does not write there.
    t.user("POST", "/api/documents/d2/share", json!(null)).await;
    let answer =
        t.s.json(Some(&t.token), "PUT", "/api/documents/d2/organize", json!({ "version": 1, "title": "Read this", "kind": "news" })).await;
    assert_eq!((answer.0, t.done(answer.1).await), (200, (json!(["kind"]), json!(["title"]))));
}

/// The row says what the title was before the job. Null means that the title is not from a job.
#[tokio::test]
async fn the_row_has_the_title_from_before() {
    let t = setup().await;
    assert_eq!(t.doc().await["found_title"], json!(null));
    t.job_ok(json!({ "title": "Of the job" })).await;
    t.job_ok(json!({ "title": "Better" })).await;
    assert_eq!(t.doc().await["found_title"], "Found 1");
    let list = t.user("GET", "/api/documents?location=library", json!(null)).await;
    assert_eq!(list.as_array().unwrap().iter().find(|d| d["id"] == "d1").unwrap()["found_title"], "Found 1");
    // An edit of the title by the user, and its undo in the app: the title is the job's again.
    assert_eq!(t.user("PATCH", DOC, json!({ "title": "Mine" })).await["found_title"], json!(null));
    assert_eq!(t.user("PATCH", DOC, json!({ "title": "Better" })).await["found_title"], "Found 1");
    // "Put back" in the app is an edit too.
    assert_eq!(t.user("PATCH", DOC, json!({ "title": "Found 1" })).await["found_title"], json!(null));
    t.user("PATCH", DOC, json!({ "title": "Better" })).await;
    let row = t.log().await[0]["id"].clone();
    assert_eq!(t.undo(&row).await.0, json!(["title"]));
    assert_eq!((&t.doc().await["found_title"], &t.doc().await["title"]), (&json!(null), &json!("Found 1")));
}

/// The app and the command line tool have copies of these lists, and their tests read the same file.
#[test]
fn kinds_and_problems() {
    let cases: Value = serde_json::from_str(include_str!("organize_cases.json")).unwrap();
    assert_eq!((json!(crate::organize::KINDS), json!(crate::organize::PROBLEMS)), (cases["kinds"].clone(), cases["problems"].clone()));
}

/// `topic_cases.json` is also read by the test of the app, so both sides have the same rule.
#[test]
fn names_of_topics() {
    let cases: Value = serde_json::from_str(include_str!("topic_cases.json")).unwrap();
    for (list, right) in [("good", true), ("bad", false)] {
        for name in cases[list].as_array().unwrap() {
            assert_eq!(crate::organize::is_topic(name.as_str().unwrap()), right, "{name}");
        }
    }
}

#[tokio::test]
async fn an_undo_gives_the_values_and_their_owner_back() {
    let t = setup().await;
    let before = t.rows().await;
    t.job_ok(all()).await;
    let first = t.log().await[0]["id"].clone();
    let six = json!(["kind", "language", "problem", "summary", "title", "topics"]);
    assert_eq!(t.undo(&first).await, (six.clone(), json!([])));
    // `organized_at` stays: the job looked at it, and must not do the same again tomorrow.
    t.s.db.run("UPDATE documents SET organized_at = NULL, organize_version = NULL").await;
    assert_eq!(t.rows().await, before);
    // The undo is in the log, by the user. Undoing the undo brings the values of the job back.
    let log = t.log().await;
    assert_eq!((log.len(), &log[0]["by"], &log[0]["token"]), (2, &json!("user"), &json!(null)));
    // Twice is no change: the fields do not have the values of the write any more.
    assert_eq!(t.undo(&first).await, (json!([]), six));
    assert_eq!(t.undo(&log[0]["id"]).await.1, json!([]));
    assert_eq!(t.doc().await["title"], "Better title");

    // What changed since stays, and the answer names it.
    t.job_ok(json!({ "kind": "news", "summary": "Second" })).await;
    let second = t.log().await[0]["id"].clone();
    t.user("PUT", PUT, json!({ "summary": "Mine" })).await;
    assert_eq!(t.undo(&second).await, (json!(["kind"]), json!(["summary"])));
    assert_eq!((&t.doc().await["summary"], &t.doc().await["kind"]), (&json!("Mine"), &json!("essay")));
    // An undo of a write of the user makes the field the job's again.
    let mine = t.log().await.iter().find(|l| l["after"] == json!({ "summary": "Mine" })).unwrap()["id"].clone();
    assert_eq!(t.undo(&mine).await.0, json!(["summary"]));
    assert_eq!(t.job_ok(json!({ "summary": "Third" })).await.0, json!(["summary"]));

    // A topic from before that is gone.
    t.job_ok(json!({ "topics": ["food"] })).await;
    let last = t.log().await[0]["id"].clone();
    t.user("DELETE", "/api/topics/rust", json!(null)).await;
    assert_eq!(t.undo(&last).await, (json!(["summary"]), json!(["topics"])));
    assert_eq!(
        t.s.json(Some(&t.session), "POST", "/api/organize/undo", json!({ "log_id": 999_999 })).await,
        (404, json!({ "error": "not found" }))
    );
}

#[tokio::test]
async fn everything_back() {
    let t = setup().await;
    t.documents(120).await;
    t.user("PUT", "/api/documents/d2/organize", json!({ "summary": "Mine", "language": "sv" })).await;
    t.user("PATCH", "/api/documents/d3", json!({ "title": "Mine" })).await;
    let before = t.rows().await;
    for i in 1..=120 {
        let (topics, path) = (json!(if i % 2 == 0 { vec!["ai"] } else { vec!["machine"] }), format!("/api/documents/d{i}/organize"));
        if i == 1 {
            t.s.json(Some(&t.token), "POST", "/api/topics", json!({ "name": "machine" })).await;
        }
        let body = json!({ "version": 3, "title": format!("Better {i}"), "summary": "Of the job", "kind": "news", "language": "sv", "problem": "empty", "topics": topics });
        assert_eq!(t.s.json(Some(&t.token), "PUT", &path, body).await.0, 200);
    }
    assert_ne!(t.rows().await, before);
    assert_eq!(t.user("DELETE", "/api/organize", json!(null)).await, json!({ "documents": 120, "topics": 1 }));
    assert_eq!(t.rows().await, before);
    // Again there is nothing to do.
    assert_eq!(t.user("DELETE", "/api/organize", json!(null)).await, json!({ "documents": 0, "topics": 0 }));

    // A topic of the machine stays while the user has it on a document, and when the user changed it.
    for name in ["m1", "m2", "m3"] {
        t.s.json(Some(&t.token), "POST", "/api/topics", json!({ "name": name })).await;
    }
    t.user("PUT", PUT, json!({ "topics": ["m1"] })).await;
    t.user("PATCH", "/api/topics/m2", json!({ "description": "Mine now" })).await;
    assert_eq!(t.user("DELETE", "/api/organize", json!(null)).await, json!({ "documents": 0, "topics": 1 }));
    assert_eq!(t.doc().await["topics"], json!(["m1"]));
}

#[tokio::test]
async fn topics_and_the_search() {
    let t = setup().await;
    t.job_ok(json!({ "summary": "Mentions a walrus.", "topics": ["ai/agents"] })).await;
    assert_eq!((t.found("walrus").await, t.found("agents").await, t.found("body").await), (1, 1, 2));
    // The stored text is only the text: it is compared with the one of a PDF.
    assert_eq!(t.s.db.count("SELECT count(*) FROM document_search WHERE body LIKE '%walrus%' OR body LIKE '%agents%'").await, 0);
    // Whatever makes the entry again keeps them.
    t.user("PATCH", DOC, json!({ "author": "Quokka" })).await;
    assert_eq!((t.found("walrus").await, t.found("quokka").await), (1, 1));

    let list = t.user("GET", "/api/topics", json!(null)).await;
    assert_eq!(
        list.as_array().unwrap().iter().map(|l| (l["name"].as_str().unwrap(), l["count"].as_i64().unwrap())).collect::<Vec<_>>(),
        [("ai", 0), ("ai/agents", 1), ("food", 0), ("rust", 0)]
    );
    let renamed = t.user("PATCH", "/api/topics/ai/agents", json!({ "name": "helpers" })).await;
    assert_eq!((&renamed["name"], &renamed["description"], &renamed["count"]), (&json!("helpers"), &json!("About ai/agents"), &json!(1)));
    assert_eq!((t.found("agents").await, t.found("helpers").await), (0, 1));
    assert_eq!(t.doc().await["topics"], json!(["helpers"]));
    let there = (400, json!({ "error": "There is a topic rust already." }));
    assert_eq!(t.s.json(Some(&t.session), "PATCH", "/api/topics/helpers", json!({ "name": "rust" })).await, there);
    assert_eq!(t.s.json(Some(&t.session), "PATCH", "/api/topics/helpers", json!({ "name": "No good" })).await.0, 400);
    // One in the Trash does not count.
    t.user("DELETE", DOC, json!(null)).await;
    assert_eq!(t.user("GET", "/api/topics", json!(null)).await[2]["count"], 0);
    t.user("POST", "/api/documents/d1/restore", json!(null)).await;
    t.user("DELETE", "/api/topics/helpers", json!(null)).await;
    assert_eq!((t.found("helpers").await, t.found("walrus").await), (0, 1));
    assert_eq!(t.doc().await["topics"], json!([]));
    assert_eq!(t.s.json(Some(&t.session), "DELETE", "/api/topics/helpers", json!(null)).await, (404, json!({ "error": "not found" })));
}

/// Two users have topics with the same name, and nothing of one is the other's.
#[tokio::test]
async fn topics_belong_to_their_user() {
    let t = setup().await;
    let b = t.s.session(&t.s.db.user("b").await).await;
    assert_eq!(t.s.json(Some(&b), "GET", "/api/topics", json!(null)).await.1, json!([]));
    assert_eq!(t.s.json(Some(&b), "POST", "/api/topics", json!({ "name": "ai" })).await.0, 200);
    assert_eq!(t.s.json(Some(&b), "POST", "/api/topics", json!({ "name": "theirs" })).await.0, 200);
    assert_eq!(t.job(json!({ "topics": ["theirs"] })).await, (400, json!({ "error": "There is no topic theirs. Add it first." })));
    t.job_ok(json!({ "topics": ["ai"] })).await;
    assert_eq!(t.s.json(Some(&b), "GET", "/api/topics", json!(null)).await.1[0]["count"], 0);
    assert_eq!(t.s.json(Some(&b), "PATCH", "/api/topics/ai", json!({ "name": "other" })).await.0, 200);
    assert_eq!(t.s.json(Some(&b), "DELETE", "/api/organize", json!(null)).await.1, json!({ "documents": 0, "topics": 0 }));
    assert_eq!(t.doc().await["topics"], json!(["ai"]));
}

#[tokio::test]
async fn writes_of_a_token_are_limited() {
    let t = setup().await;
    for i in 0..auth::TOKEN_ORGANIZE.max {
        // Also those that are refused.
        assert_eq!(t.job(json!({ "version": 0 })).await.0, 400, "{i}");
    }
    assert_eq!(t.job(json!({})).await.0, 429);
    assert_eq!(t.s.json(Some(&t.token), "POST", "/api/topics", json!({ "name": "new" })).await.0, 429);
    assert_eq!(t.s.json(Some(&t.token), "GET", "/api/topics", json!(null)).await.0, 200);
    t.user("PUT", PUT, json!({ "kind": "news" })).await;
}

/// All tokens of a user together have a limit for the day, and the user and other users do not count.
#[tokio::test]
async fn writes_of_a_day_are_limited() {
    let t = setup().await;
    for _ in 0..auth::ORGANIZE_DAY.max - 1 {
        t.s.state.auth.attempt(&auth::ORGANIZE_DAY, "a").unwrap();
    }
    t.job_ok(json!({ "kind": "news" })).await;
    let full = (429, json!({ "error": "API tokens can organize at most 3,000 times in 20 hours. Try again in 1200 minutes." }));
    assert_eq!(t.job(json!({ "kind": "essay" })).await, full);
    let other =
        t.user("POST", "/api/account/tokens", json!({ "name": "Other", "scope": "organize" })).await["token"].as_str().unwrap().to_string();
    assert_eq!(t.s.json(Some(&other), "PUT", PUT, json!({ "version": 1, "kind": "essay" })).await, full);
    t.user("PUT", PUT, json!({ "kind": "story" })).await;
    assert!(t.s.state.auth.attempt(&auth::ORGANIZE_DAY, "b").is_ok());
}

/// Whatever a token writes, and however often: one row, and its undo gives the values from before the first write back.
#[tokio::test]
async fn the_log_cannot_be_buried() {
    let t = setup().await;
    t.user("PUT", PUT, json!({ "language": "sv" })).await;
    t.s.db.run("DELETE FROM organize_log").await;
    let before = t.rows().await;
    for i in 0..300 {
        let topic = ["ai", "rust"][i % 2];
        t.job_ok(json!({ "title": format!("Title {}", i % 2), "summary": format!("Summary {i}"), "topics": [topic] })).await;
    }
    let log = t.log().await;
    assert_eq!((log.len(), &log[0]["before"]), (1, &json!({ "title": "Found 1", "summary": null, "topics": [] })));
    assert_eq!(log[0]["after"], json!({ "title": "Title 1", "summary": "Summary 299", "topics": ["rust"] }));
    assert_eq!(t.undo(&log[0]["id"]).await, (json!(["summary", "title", "topics"]), json!([])));
    t.s.db.run("UPDATE documents SET organized_at = NULL, organize_version = NULL").await;
    assert_eq!(t.rows().await, before);

    // After a row of the user the next one is new. All values back is no row.
    assert_eq!(t.log().await.len(), 2);
    t.job_ok(json!({ "kind": "news", "title": "Third" })).await;
    assert_eq!(t.log().await.len(), 3);
    t.job_ok(json!({ "kind": null })).await;
    assert_eq!(t.log().await[0]["after"], json!({ "title": "Third" }));
    t.job_ok(json!({ "title": "Found 1" })).await;
    assert_eq!(t.log().await.len(), 2);

    // Another token has a row of its own, and the title that Margin found stays known in both.
    let other =
        t.user("POST", "/api/account/tokens", json!({ "name": "Other", "scope": "organize" })).await["token"].as_str().unwrap().to_string();
    t.job_ok(json!({ "title": "One" })).await;
    for title in ["Two", "Three"] {
        assert_eq!(t.s.json(Some(&other), "PUT", PUT, json!({ "version": 1, "title": title })).await.0, 200);
    }
    let log = t.log().await;
    assert_eq!((log.len(), &log[0]["before"]["title"], &log[1]["before"]["title"]), (4, &json!("One"), &json!("Found 1")));
    t.undo(&log[0]["id"]).await;
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE id = 'd1' AND title = 'One' AND found_title = 'Found 1'").await, 1);

    // A change that has no row, here a new name of a topic, begins a new row too: the values from before are other ones.
    t.job_ok(json!({ "topics": ["ai"] })).await;
    let rows = t.log().await.len();
    t.user("PATCH", "/api/topics/ai", json!({ "name": "machines" })).await;
    t.job_ok(json!({ "topics": ["rust"] })).await;
    let log = t.log().await;
    assert_eq!((log.len(), &log[0]["before"]), (rows + 1, &json!({ "topics": ["machines"] })));
}

#[tokio::test]
async fn the_log_in_pages() {
    let t = setup().await;
    t.s.db.run("INSERT INTO organize_log (user_id, doc_id, at, before, after, held_before) SELECT 'a', 'd1', now(), '{}', '{}', '{}' FROM generate_series(1, 450)").await;
    let (mut ids, mut path) = (vec![], "/api/documents/d1/organize-log".to_string());
    for expected in [200, 200, 50, 0] {
        let page = t.user("GET", &path, json!(null)).await;
        assert_eq!(page.as_array().unwrap().len(), expected);
        ids.extend(page.as_array().unwrap().iter().map(|l| l["id"].as_i64().unwrap()));
        path = format!("/api/documents/d1/organize-log?before_id={}", ids.last().unwrap());
    }
    assert!(ids.len() == 450 && ids.is_sorted_by(|a, b| a > b));
}

/// The app sends the title from before when the user undoes an edit, and does not say whose it was.
#[tokio::test]
async fn an_undone_edit_gives_the_title_back_to_the_token() {
    let t = setup().await;
    let whose = |title: &'static str, found: Option<&'static str>| {
        let t = &t;
        async move {
            let sql = "SELECT count(*) FROM documents WHERE id = 'd1' AND title = $1 AND found_title IS NOT DISTINCT FROM $2 AND edited_fields = '{title}'";
            assert_eq!(
                sqlx::query_scalar::<_, i64>(sql).bind(title).bind(found).fetch_one(&t.s.db.pool).await.unwrap(),
                1,
                "{title} {found:?}"
            );
        }
    };
    t.job_ok(json!({ "title": "First" })).await;
    t.job_ok(json!({ "title": "Of the job" })).await;
    t.user("PATCH", DOC, json!({ "title": "Mine" })).await;
    whose("Mine", None).await;
    // A write of something else in between does not matter.
    t.job_ok(json!({ "kind": "news" })).await;
    t.user("PATCH", DOC, json!({ "title": "Of the job" })).await;
    whose("Of the job", Some("Found 1")).await;
    // Also after an undo in the log, which brought an older title of a token back.
    t.user("PUT", PUT, json!({ "title": "Mine" })).await;
    let mine = t.log().await[0]["id"].clone();
    t.undo(&mine).await;
    t.user("PATCH", DOC, json!({ "title": "Another" })).await;
    t.user("PATCH", DOC, json!({ "title": "Of the job" })).await;
    whose("Of the job", Some("Found 1")).await;
    t.s.db.run("DELETE FROM organize_log WHERE token_id IS NULL").await;
    // So the job can write again, in the same row, and everything goes back to the title that Margin found.
    t.job_ok(json!({ "title": "Second" })).await;
    assert_eq!(t.log().await.len(), 1);
    // An older title of the job is just a text.
    t.user("PATCH", DOC, json!({ "title": "Of the job" })).await;
    whose("Of the job", None).await;
    t.user("PATCH", DOC, json!({ "title": "Second" })).await;
    t.user("DELETE", "/api/organize", json!(null)).await;
    assert_eq!((&t.doc().await["title"], &t.doc().await["edited_fields"]), (&json!("Found 1"), &json!([])));
    // The user took the title of the job back, so typing it again makes it the user's.
    t.user("PATCH", DOC, json!({ "title": "Second" })).await;
    whose("Second", None).await;
}

#[tokio::test]
async fn only_ready_documents() {
    let t = setup().await;
    let no = (400, json!({ "error": "Only a document that is ready, and not in the Trash or the Feed, can be organized." }));
    let fine = "status = 'ready', deleted_at = NULL, location = 'inbox'";
    for bad in ["status = 'failed'", "status = 'processing'", "deleted_at = now()", "location = 'feed'"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("UPDATE documents SET {bad} WHERE id = 'd1'"))).execute(&t.s.db.pool).await.unwrap();
        assert_eq!(t.job(json!({ "kind": "news" })).await, no, "{bad}");
        assert_eq!(t.job(json!({})).await, no, "{bad}");
        // The user can.
        t.user("PUT", PUT, json!({ "summary": bad })).await;
        sqlx::query(sqlx::AssertSqlSafe(format!("UPDATE documents SET {fine} WHERE id = 'd1'"))).execute(&t.s.db.pool).await.unwrap();
    }
    t.job_ok(json!({ "kind": "news" })).await;
}

/// A new text comes back in the list of what the job has to do. The values stay until the job writes new ones.
#[tokio::test]
async fn a_new_text_is_not_organized() {
    let t = setup().await;
    t.s.db.run("UPDATE documents SET category = 'pdf' WHERE id = 'd1'").await;
    t.user("PUT", PUT, json!({ "language": "sv" })).await;
    t.job_ok(json!({ "summary": "Of the job" })).await;
    let visits = "SELECT count(*) FROM documents WHERE id = 'd1' AND organized_at IS NOT NULL AND organize_version = 1";
    // The same text again, by a newer reader, is no new text.
    crate::jobs::store_view_for_test(&t.s.state, "a", "d1", "<p>plain body</p>").await;
    assert_eq!(t.s.db.count(visits).await, 1);
    t.s.db.run("UPDATE documents SET pdf_text = NULL, pdf_text_version = NULL WHERE id = 'd1'").await;
    crate::jobs::store_view_for_test(&t.s.state, "a", "d1", "<p>another body</p>").await;
    assert_eq!(t.s.db.count(visits).await, 0);
    assert_eq!(
        t.s.db.count("SELECT count(*) FROM documents WHERE id = 'd1' AND organized_at IS NULL AND organize_version IS NULL").await,
        1
    );
    let doc = t.doc().await;
    assert_eq!((&doc["summary"], &doc["language"]), (&json!("Of the job"), &json!("sv")));
}

/// While the machine output goes away, no token adds more.
#[tokio::test]
async fn nothing_new_during_a_removal() {
    let t = setup().await;
    t.job_ok(json!({ "kind": "news" })).await;
    let row = t.log().await[0]["id"].clone();
    let busy = (409, json!({ "error": "The removal of all machine output is running. Try again when it is done." }));
    let removal = t.s.state.removals.begin(&auth::UserId::from("a")).ok().unwrap();
    assert_eq!(t.job(json!({ "kind": "essay" })).await, busy);
    assert_eq!(t.s.json(Some(&t.token), "POST", "/api/topics", json!({ "name": "new" })).await, busy);
    assert_eq!(t.s.json(Some(&t.session), "DELETE", "/api/organize", json!(null)).await, busy);
    assert_eq!(t.s.json(Some(&t.session), "POST", "/api/organize/undo", json!({ "log_id": row })).await, busy);
    // The user can write, and another user has nothing to do with it.
    t.user("PUT", PUT, json!({ "language": "sv" })).await;
    t.user("POST", "/api/topics", json!({ "name": "mine" })).await;
    let b = t.s.session(&t.s.db.user("b").await).await;
    assert_eq!(t.s.json(Some(&b), "DELETE", "/api/organize", json!(null)).await.0, 200);
    drop(removal);
    t.job_ok(json!({ "kind": "essay" })).await;
}

/// A job that writes as fast as it can, until it is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_beside_a_job() {
    let t = setup().await;
    t.documents(300).await;
    t.s.db.run("UPDATE documents SET summary = 'Of the job', organized_at = now(), organize_version = 1").await;
    let write = async {
        for i in 0..500 {
            let (path, name) = (format!("/api/documents/d{}/organize", i % 300 + 1), format!("new-{i}"));
            if i < 20 {
                let _ = t.s.json(Some(&t.token), "POST", "/api/topics", json!({ "name": name })).await;
            }
            let (status, v) =
                t.s.json(Some(&t.token), "PUT", &path, json!({ "version": 1, "kind": "news", "title": format!("Better {i}") })).await;
            if status == 409 {
                return true;
            }
            assert_eq!(status, 200, "{v}");
        }
        false
    };
    let remove = async {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        t.user("DELETE", "/api/organize", json!(null)).await
    };
    let (refused, _) = tokio::join!(write, remove);
    assert!(refused, "the job was never refused");
    let left = "SELECT count(*) FROM documents WHERE summary IS NOT NULL OR kind IS NOT NULL OR organized_at IS NOT NULL OR found_title IS NOT NULL OR title NOT LIKE 'Found %'";
    assert_eq!((t.s.db.count(left).await, t.s.db.count("SELECT count(*) FROM topics WHERE made_by = 'machine'").await), (0, 0));
}
