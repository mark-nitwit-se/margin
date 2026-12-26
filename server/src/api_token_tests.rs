//! API tokens: the keys that a user makes for a phone Shortcut or a script. A token can add links and nothing else, and it
//! learns nothing: it lies in plain text in a phone.

use crate::api::{self, Access};
use crate::auth;
use crate::testdb::{Send, TestDb, TestServer};
use serde_json::{json, Value};

const SIGNED_OUT: &str = r#"{"error":"Your session has ended. Sign in again."}"#;
/// Only on the routes that a token opens.
const BAD_TOKEN: &str = r#"{"error":"This API token does not work. Make a new one in Settings."}"#;

struct Setup {
    s: TestServer,
    session: String,
}

/// An API token as the server gives it once.
struct Made {
    id: String,
    token: String,
}

impl Setup {
    async fn new() -> Setup {
        let s = TestServer::new(TestDb::new().await);
        let session = s.session(&s.db.user("a").await).await;
        Setup { s, session }
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        self.s.json(Some(&self.session), method, path, body).await
    }

    async fn make(&self, name: &str) -> Made {
        let (status, v) = self.call("POST", "/api/account/tokens", json!({ "name": name })).await;
        assert_eq!(status, 200, "{v}");
        Made { id: v["id"].as_str().unwrap().into(), token: v["token"].as_str().unwrap().into() }
    }

    async fn save(&self, token: &str, url: &str) -> (u16, Value) {
        self.s.json(Some(token), "POST", "/api/documents", json!({ "url": url })).await
    }

    async fn works(&self, token: &str) -> bool {
        let (status, text) = self.s.send(Some(token), "GET", "/api/token", Send::Nothing).await;
        assert!(status == 200 || (status, text.as_str()) == (401, BAD_TOKEN), "{status} {text}");
        status == 200
    }
}

#[tokio::test]
async fn a_token_is_shown_once() {
    let t = Setup::new().await;
    assert_eq!(t.call("GET", "/api/account/tokens", json!(null)).await, (200, json!([])));
    let (status, made) = t.call("POST", "/api/account/tokens", json!({ "name": " My\u{0} iPhone " })).await;
    let token = made["token"].as_str().unwrap();
    assert_eq!((status, &made["name"], &made["last_used_at"]), (200, &json!("My iPhone"), &json!(null)));
    // 256 random bits after the prefix.
    let random = token.strip_prefix("margin_").unwrap();
    assert!(random.len() == 64 && random.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(made["hint"], token[token.len() - 4..]);

    let (_, list) = t.call("GET", "/api/account/tokens", json!(null)).await;
    let mut listed = made.clone();
    listed.as_object_mut().unwrap().remove("token");
    assert_eq!(list, json!([listed]), "everything but the token, and nothing more");
    // The database has only the hash.
    let row: Value = sqlx::query_scalar("SELECT to_jsonb(t) FROM api_tokens t").fetch_one(&t.s.db.pool).await.unwrap();
    assert!(!row.to_string().contains(&random[..60]), "{row}");
    let hash: Vec<u8> = sqlx::query_scalar("SELECT token_hash FROM api_tokens").fetch_one(&t.s.db.pool).await.unwrap();
    assert_eq!(hash, auth::hash_token(token));

    assert!(t.works(token).await);
    let path = format!("/api/account/tokens/{}", made["id"].as_str().unwrap());
    assert_eq!(t.call("DELETE", &path, json!(null)).await, (200, json!({ "ok": true })));
    assert!(!t.works(token).await);
    assert_eq!(t.save(token, "https://x.example.com").await.0, 401);
    assert_eq!(t.call("DELETE", &path, json!(null)).await.0, 404);
    assert_eq!(t.call("GET", "/api/account/tokens", json!(null)).await.1, json!([]));
}

#[tokio::test]
async fn names_and_numbers_have_limits() {
    let t = Setup::new().await;
    for empty in ["", " \u{0} "] {
        assert_eq!(t.call("POST", "/api/account/tokens", json!({ "name": empty })).await, (400, json!({ "error": "Type a name for the token." })));
    }
    let too_long = json!({ "name": "é".repeat(61) });
    assert_eq!(t.call("POST", "/api/account/tokens", too_long).await, (400, json!({ "error": "The name of a token can have at most 60 characters." })));
    for _ in 0..18 {
        t.make(&"é".repeat(60)).await;
    }
    // Three at the same time, with room for two.
    let body = || json!({ "name": "x" });
    let (a, b, c) = tokio::join!(
        t.call("POST", "/api/account/tokens", body()),
        t.call("POST", "/api/account/tokens", body()),
        t.call("POST", "/api/account/tokens", body())
    );
    let mut codes = [a.0, b.0, c.0];
    codes.sort();
    assert_eq!(codes, [200, 200, 400]);
    let (status, v) = t.call("POST", "/api/account/tokens", body()).await;
    assert_eq!((status, v), (400, json!({ "error": "You can have at most 20 API tokens. Revoke one that you do not use." })));
    // The limit is for each user.
    let other = t.s.session(&t.s.db.user("b").await).await;
    assert_eq!(t.s.json(Some(&other), "POST", "/api/account/tokens", body()).await.0, 200);
}

/// Every row about the documents, as text.
async fn library(t: &Setup) -> Vec<String> {
    let mut all = vec![];
    for sql in [
        "SELECT to_jsonb(t)::text FROM documents t ORDER BY id",
        "SELECT to_jsonb(t)::text FROM doc_tags t ORDER BY doc_id, name",
        "SELECT to_jsonb(t)::text FROM document_search t ORDER BY doc_id",
        "SELECT to_jsonb(t)::text FROM jobs t ORDER BY id",
    ] {
        all.extend(sqlx::query_scalar::<_, String>(sql).fetch_all(&t.s.db.pool).await.unwrap());
    }
    all
}

#[tokio::test]
async fn a_token_adds_links_for_its_owner() {
    let t = Setup::new().await;
    t.s.db.user("b").await;
    let token = t.make("Phone").await.token;
    let body = json!({ "url": "https://x.example.com/page", "location": "later", "tags": ["Phone"], "user_id": "b" });
    let (status, text) = t.s.send(Some(&token), "POST", "/api/documents", Send::Json(body)).await;
    assert_eq!((status, text.as_str()), (200, r#"{"saved":true}"#));
    // It is in the library of the owner, with the same job as for a save in the app.
    let (_, docs) = t.call("GET", "/api/documents", json!(null)).await;
    assert_eq!((&docs[0]["url"], &docs[0]["location"], &docs[0]["tags"]), (&json!("https://x.example.com/page"), &json!("later"), &json!(["phone"])));
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE user_id = 'a'").await, 1);
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await, 1);
    assert_eq!(t.s.db.count("SELECT count(*) FROM jobs WHERE user_id = 'a' AND kind = 'fetch_article' AND priority = 0").await, 1);
    // Bad requests.
    for (body, error) in [
        (json!({ "url": "https://not a page" }), "this is not a valid address"),
        (json!({ "url": "https://y.example.com", "location": "nowhere" }), "unknown location"),
        // For an address that is there and for one that is not.
        (json!({ "url": "https://y.example.com", "location": "feed" }), "unknown location"),
        (json!({ "url": "https://x.example.com/page", "location": "feed" }), "unknown location"),
    ] {
        assert_eq!(t.s.json(Some(&token), "POST", "/api/documents", body).await, (400, json!({ "error": error })));
    }
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await, 1);
    // A session can still use the Feed as a location.
    assert_eq!(t.call("POST", "/api/documents", json!({ "url": "https://z.example.com", "location": "feed" })).await.0, 200);
}

/// A thief must not find out what is in the library, and must not change it.
#[tokio::test]
async fn a_token_cannot_tell_or_change_what_is_there() {
    let t = Setup::new().await;
    let token = t.make("Phone").await.token;
    let url = |name: &str| format!("https://x.example.com/{name}");
    for name in ["ready", "processing", "failed", "trash", "feed"] {
        assert_eq!(t.call("POST", "/api/documents", json!({ "url": url(name), "tags": ["mine"] })).await.0, 200);
    }
    for sql in [
        "DELETE FROM jobs",
        "UPDATE documents SET saved_at = now() - interval '9 days', updated_at = now() - interval '8 days', content_html = '<p>mine</p>', note = 'mine'",
        "UPDATE documents SET status = 'ready', location = 'archive' WHERE url LIKE '%/ready'",
        "UPDATE documents SET status = 'failed', error = 'x' WHERE url LIKE '%/failed'",
        "UPDATE documents SET status = 'ready', deleted_at = now() WHERE url LIKE '%/trash'",
        "UPDATE documents SET status = 'ready', location = 'feed', category = 'rss' WHERE url LIKE '%/feed'",
    ] {
        t.s.db.run(sql).await;
    }
    let before = library(&t).await;
    let save = |name: &'static str| {
        let body = json!({ "url": url(name), "location": "later", "tags": ["other"] });
        t.s.send(Some(&token), "POST", "/api/documents", Send::Json(body))
    };
    let new = save("new").await;
    assert_eq!(new, (200, r#"{"saved":true}"#.to_string()));
    // The new one, and nothing for those that are in the library.
    let with_new = library(&t).await;
    for name in ["ready", "processing", "failed", "new"] {
        assert_eq!(save(name).await, new, "{name}");
        assert_eq!(library(&t).await, with_new, "{name}");
    }
    // As for a save in the app, one in the Trash or the Feed does not count as saved: there is a new document.
    for name in ["trash", "feed"] {
        assert_eq!(save(name).await, new, "{name}");
    }
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await, 5 + 3);
    let after = library(&t).await;
    assert!(before.len() > 10 && before.iter().all(|row| after.contains(row)), "every row from before is as it was");

    // The app gets the whole document, moves it up and reads a failed one again, as before.
    let (_, v) = t.call("POST", "/api/documents", json!({ "url": url("failed") })).await;
    assert_eq!((&v["status"], &v["note"], &v["tags"], v.get("saved")), (&json!("processing"), &json!("mine"), &json!(["mine"]), None));
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE url LIKE '%/failed' AND saved_at > now() - interval '1 day'").await, 1);
}

#[tokio::test]
async fn saves_with_a_token_are_limited() {
    let t = Setup::new().await;
    let (token, other) = (t.make("Phone").await.token, t.make("Script").await.token);
    let page = "https://x.example.com";
    for _ in 0..auth::TOKEN_SAVES.max {
        assert_eq!(t.save(&token, page).await.0, 200);
    }
    assert_eq!(auth::TOKEN_SAVES.max, 120);
    let (status, v) = t.save(&token, page).await;
    assert_eq!((status, v), (429, json!({ "error": "There were too many attempts. Try again in 15 minutes." })));
    // Only this token: not the owner, and not their other token.
    assert_eq!(t.call("POST", "/api/documents", json!({ "url": page })).await.0, 200);
    assert_eq!(t.save(&other, page).await.0, 200);
    assert!(t.works(&token).await);
}

/// The routes that an API token opens. A change here is a decision: a token lies in a phone Shortcut or a script, and
/// has no end. Think, then edit.
const OPEN: [&str; 2] = ["GET /api/token", "POST /api/documents"];

#[tokio::test(flavor = "multi_thread")]
async fn a_token_opens_nothing_else() {
    let t = Setup::new().await;
    // Of an admin, so that the role cannot be what stops it.
    t.s.db.run("UPDATE users SET role = 'admin' WHERE id = 'a'").await;
    let made = t.make("Phone").await;
    let (_, doc) = t.call("POST", "/api/documents", json!({ "url": "https://x.example.com" })).await;
    let sessions = t.call("GET", "/api/me/sessions", json!(null)).await.1;
    let wrong = auth::new_api_token();
    let routes = api::routes(&t.s.state).1;
    let mut open: Vec<String> = routes.iter().filter(|r| r.access == Access::UserOrToken).map(|r| format!("{} {}", r.method, r.path)).collect();
    open.sort();
    assert_eq!(open, OPEN);

    let mut tried = 0;
    // By name and not by `access`, so that the list above is what counts.
    for route in routes.iter().filter(|r| !OPEN.contains(&format!("{} {}", r.method, r.path).as_str())) {
        // Ids that are good for the owner, so that a route that lets the token in does not answer 404.
        let id = match route.path {
            p if p.contains("/users/") => "a",
            p if p.contains("/sessions/") => sessions[0]["id"].as_str().unwrap(),
            p if p.contains("/tokens/") => &made.id,
            p if p.contains("/imports/") => "1",
            _ => doc["id"].as_str().unwrap(),
        };
        let path = route.path.replace("{id}", id).replace("{hash}", "x");
        let bodies = [
            Send::Nothing,
            Send::Json(json!({ "name": "x", "role": "member", "url": "https://y.example.com", "html": "<p>x</p>" })),
            // Good enough for the public routes to look at it.
            Send::Json(json!({ "name": "x", "email": "a@example.com", "password": "not the password", "token": "x", "setup_token": "x" })),
            Send::Form(vec![("file", Some("a.pdf"), "%PDF-1.4 x".into())]),
        ];
        // A GET route also answers HEAD.
        let head = (route.method == "GET").then_some("HEAD");
        for method in [route.method.as_str()].into_iter().chain(head) {
            for body in &bodies {
                let real = t.s.send(Some(&made.token), method, &path, body.clone()).await;
                let unknown = t.s.send(Some(&wrong), method, &path, body.clone()).await;
                assert_eq!(real, unknown, "{method} {path}: the answer must not show that the token is real");
                if route.access != Access::Public {
                    let text = if method == "HEAD" { "" } else { SIGNED_OUT };
                    assert_eq!(real, (401, text.to_string()), "{method} {path}");
                }
            }
        }
        tried += 1;
    }
    assert_eq!(tried, routes.len() - OPEN.len());
    // Nothing happened, and a closed route does not even look at the token.
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await, 1);
    assert_eq!(t.s.db.count("SELECT count(*) FROM api_tokens WHERE last_used_at IS NULL").await, 1);
    assert!(t.works(&made.token).await);
}

#[tokio::test]
async fn only_the_header_and_only_the_whole_token() {
    let t = Setup::new().await;
    let made = t.make("Phone").await;
    let token = made.token.as_str();
    let hash: String = auth::hash_token(token).iter().map(|b| format!("{b:02x}")).collect();
    let hashed = format!("margin_{hash}");
    let upper = token.to_uppercase();
    let inside = format!("{} {}", &token[..20], &token[20..]);
    for wrong in ["margin_", &token[7..], &token[..token.len() - 1], &upper, &inside, &hash, &hashed, &made.id, &auth::new_api_token()] {
        let (status, text) = t.s.send(Some(wrong), "GET", "/api/token", Send::Nothing).await;
        // The prefix alone decides about the text.
        assert_eq!((status, text.as_str()), (401, if wrong.starts_with("margin_") { BAD_TOKEN } else { SIGNED_OUT }), "{wrong}");
    }
    for name in ["token", "access_token", "api_key", "Authorization"] {
        let body = Send::Json(json!({ "url": "https://x.example.com", name: token }));
        for route in ["POST /api/documents", "GET /api/token"] {
            let (method, path) = route.split_once(' ').unwrap();
            let answer = t.s.send(None, method, &format!("{path}?{name}={token}"), body.clone()).await;
            assert_eq!(answer, (401, SIGNED_OUT.to_string()), "{route} with {name}");
        }
    }
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents").await, 0);

    // A paste in a phone Shortcut adds spaces around the token.
    for spaced in [format!(" {token}"), format!("{token} "), format!("\t{token}  ")] {
        assert!(t.works(&spaced).await, "{spaced:?}");
    }

    // Its name and no more: the email address is half of a sign-in.
    let (status, text) = t.s.send(Some(token), "GET", "/api/token", Send::Nothing).await;
    assert_eq!((status, text.as_str()), (200, r#"{"token":"Phone"}"#));
    assert_eq!(t.call("GET", "/api/token", json!(null)).await, (200, json!({ "token": null })));
}

#[tokio::test]
async fn a_token_goes_with_its_user_and_not_with_the_password() {
    let t = Setup::new().await;
    let token = t.make("Phone").await.token;
    let link = "INSERT INTO account_links (id, kind, token_hash, user_id, created_by, created_at, expires_at) VALUES ('l', 'reset', $1, 'a', 'a', now(), now() + interval '1 hour')";
    sqlx::query(link).bind(auth::hash_token("reset")).execute(&t.s.db.pool).await.unwrap();
    let (status, v) = t.s.json(None, "POST", "/api/auth/reset-password", json!({ "token": "reset", "password": "a new password" })).await;
    assert_eq!(status, 200, "{v}");
    let session = v["token"].as_str().unwrap();
    assert_eq!(t.call("GET", "/api/me", json!(null)).await.0, 401, "the old session ended");
    assert!(t.works(&token).await);
    let change = json!({ "current_password": "a new password", "new_password": "a newer password" });
    assert_eq!(t.s.json(Some(session), "POST", "/api/me/password", change).await.0, 200);
    assert!(t.works(&token).await);
    // The sweep of sessions that are over leaves tokens alone.
    t.s.db.run("UPDATE api_tokens SET created_at = now() - interval '3 years', last_used_at = now() - interval '2 years'").await;
    auth::prune(&mut t.s.db.pool.acquire().await.unwrap()).await.unwrap();
    assert!(t.works(&token).await);

    // Also when only the column says that the user is off.
    t.s.db.run("UPDATE users SET disabled_at = now() WHERE id = 'a'").await;
    assert!(!t.works(&token).await);
    assert_eq!(t.save(&token, "https://x.example.com").await.0, 401);
    t.s.db.run("UPDATE users SET disabled_at = NULL WHERE id = 'a'").await;
    assert!(t.works(&token).await);

    t.s.db.run("DELETE FROM users WHERE id = 'a'").await;
    assert!(!t.works(&token).await);
    assert_eq!(t.s.db.count("SELECT count(*) FROM api_tokens").await, 0);
}

#[tokio::test]
async fn the_last_use_is_written_now_and_then() {
    let t = Setup::new().await;
    let token = t.make("Phone").await.token;
    let used = || async {
        let list = t.call("GET", "/api/account/tokens", json!(null)).await.1;
        list[0]["last_used_at"].clone()
    };
    assert_eq!(used().await, json!(null));
    assert_eq!(t.save(&token, "https://x.example.com").await.0, 200);
    let first = used().await;
    assert!(first.is_string());
    t.s.db.run("UPDATE api_tokens SET last_used_at = last_used_at - interval '4 minutes'").await;
    let earlier = used().await;
    assert!(t.works(&token).await);
    assert_eq!(used().await, earlier, "not for each request");
    t.s.db.run("UPDATE api_tokens SET last_used_at = last_used_at - interval '2 minutes'").await;
    assert!(t.works(&token).await);
    assert!(used().await.as_str() >= first.as_str());
}

#[tokio::test]
async fn the_token_of_another_user_is_not_found() {
    let t = Setup::new().await;
    let made = t.make("Phone").await;
    // Also for an admin.
    let other = t.s.session(&t.s.db.user("b").await).await;
    t.s.db.run("UPDATE users SET role = 'admin' WHERE id = 'b'").await;
    let theirs = t.s.json(Some(&other), "DELETE", &format!("/api/account/tokens/{}", made.id), json!(null)).await;
    assert_eq!(theirs, (404, json!({ "error": "not found" })));
    assert_eq!(theirs, t.s.json(Some(&other), "DELETE", "/api/account/tokens/nothing", json!(null)).await);
    assert_eq!(t.s.json(Some(&other), "GET", "/api/account/tokens", json!(null)).await.1, json!([]));
    assert!(t.works(&made.token).await);
}

#[tokio::test]
async fn turning_a_user_off_deletes_their_tokens() {
    let t = Setup::new().await;
    let token = t.make("Phone").await.token;
    let admin = t.s.session(&t.s.db.user("b").await).await;
    t.s.db.run("UPDATE users SET role = 'admin' WHERE id = 'b'").await;
    let (_, theirs) = t.s.json(Some(&admin), "POST", "/api/account/tokens", json!({ "name": "Mine" })).await;
    let patch = |body: Value| t.s.json(Some(&admin), "PATCH", "/api/admin/users/a", body);
    // Another change of the account does nothing to them.
    assert_eq!(patch(json!({ "role": "member" })).await.0, 200);
    assert!(t.works(&token).await);
    assert_eq!(patch(json!({ "disabled": true })).await.0, 200);
    assert!(!t.works(&token).await);
    assert_eq!(patch(json!({ "disabled": false })).await.0, 200);
    assert!(!t.works(&token).await, "it does not come back");
    assert_eq!(t.s.db.count("SELECT count(*) FROM api_tokens WHERE user_id = 'a'").await, 0);
    assert!(t.works(theirs["token"].as_str().unwrap()).await);
}

#[tokio::test]
async fn no_cache_keeps_a_new_token() {
    use tower::ServiceExt;
    let t = Setup::new().await;
    let req = axum::http::Request::post("/api/account/tokens").header("authorization", format!("Bearer {}", t.session)).header("content-type", "application/json");
    let req = req.body(axum::body::Body::from(r#"{"name":"Phone"}"#)).unwrap();
    let res = api::routes(&t.s.state).0.with_state(t.s.state.clone()).oneshot(req).await.unwrap();
    assert_eq!((res.status().as_u16(), res.headers()["cache-control"].to_str().unwrap()), (200, "no-store"));
}
