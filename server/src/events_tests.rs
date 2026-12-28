//! `GET /api/events`: who hears of which change, and when a stream ends. See events.rs.

use crate::auth::UserId;
use crate::testdb::{Send, TestDb, TestServer};
use crate::{api, db, events, jobs, sync};
use axum::body::{Body, BodyDataStream};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;
use tokio::time::{timeout, Instant};

struct Setup {
    s: TestServer,
    listener: tokio::task::JoinHandle<()>,
}

/// A client that reads its stream.
struct Client {
    body: BodyDataStream,
    rev: i64,
}

impl Client {
    /// The next event, without the heartbeats. Nothing at the end of the stream.
    async fn next(&mut self) -> Option<String> {
        loop {
            let piece = String::from_utf8(self.body.next().await?.unwrap().to_vec()).unwrap();
            if !piece.starts_with(':') {
                return Some(piece);
            }
        }
    }

    async fn changed(&mut self) {
        let event = timeout(Duration::from_secs(1), self.next()).await.expect("an event within a second");
        assert_eq!(event.as_deref(), Some("event: changed\ndata:\n\n"));
    }

    async fn nothing(&mut self) {
        let event = timeout(Duration::from_millis(700), self.next()).await;
        assert!(event.is_err(), "{event:?}");
    }

    async fn ended(&mut self) {
        let event = timeout(Duration::from_secs(1), self.next()).await.expect("the end within a second");
        assert_eq!(event, None);
    }
}

/// The notifications go to every test of this database, so the ids of the users must be different in each test.
fn unique(name: &str) -> String {
    format!("{name}-{}", uuid::Uuid::new_v4())
}

impl Setup {
    async fn new() -> Setup {
        let t = Setup::with(events::Live::default()).await;
        t.listens(1).await;
        t
    }

    async fn with(live: events::Live) -> Setup {
        let mut s = TestServer::new(TestDb::new().await);
        s.state.live = live;
        let listener = tokio::spawn(events::listen(s.state.live.clone(), s.db.pool.clone()));
        Setup { s, listener }
    }

    /// Waits until the server began to hear of changes for this time.
    async fn listens(&self, times: usize) {
        for _ in 0..1000 {
            if self.s.state.live.test().begun.load(SeqCst) >= times {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("nobody listens");
    }

    async fn user(&self, name: &str) -> (UserId, String) {
        let id = self.s.db.user(&unique(name)).await;
        let token = self.s.session(&id).await;
        (id, token)
    }

    async fn ask(&self, token: &str) -> axum::http::Response<Body> {
        use tower::ServiceExt;
        let req = axum::http::Request::builder()
            .uri("/api/events")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        api::routes(&self.s.state).0.with_state(self.s.state.clone()).oneshot(req).await.unwrap()
    }

    async fn open(&self, token: &str) -> Client {
        let res = self.ask(token).await;
        assert_eq!(res.status(), 200);
        for (name, value) in
            [("content-type", "text/event-stream"), ("cache-control", "no-store, no-transform"), ("x-accel-buffering", "no")]
        {
            assert_eq!(res.headers()[name], value);
        }
        let mut client = Client { body: res.into_body().into_data_stream(), rev: 0 };
        let ready = client.next().await.unwrap();
        client.rev =
            ready.strip_prefix("event: ready\ndata: ").and_then(|r| r.trim_end().parse().ok()).unwrap_or_else(|| panic!("{ready}"));
        client
    }

    /// The stream ends within some seconds. What it says before that does not matter.
    async fn ends(&self, client: &mut Client) {
        timeout(Duration::from_secs(12), async { while client.next().await.is_some() {} }).await.expect("the stream ends");
    }

    async fn call(&self, token: &str, method: &str, path: &str, body: Value) -> Value {
        let (status, v) = self.s.json(Some(token), method, path, body).await;
        assert_eq!(status, 200, "{method} {path}: {v}");
        v
    }

    async fn save(&self, token: &str, n: usize) -> String {
        self.call(token, "POST", "/api/documents", json!({ "url": format!("http://127.0.0.1:1/{n}") })).await["id"].as_str().unwrap().into()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

#[tokio::test]
async fn a_change_reaches_every_client_of_its_user_and_nobody_else() {
    let t = Setup::new().await;
    let ((_, a), (_, b)) = (t.user("a").await, t.user("b").await);
    assert_eq!(t.open(&a).await.rev, 0, "nothing was ever there");
    let id = t.save(&a, 1).await;
    let (mut one, mut two, mut other) = (t.open(&a).await, t.open(&a).await, t.open(&b).await);
    // The number is that of the last sync, so the client knows that it missed nothing.
    let page = t.call(&a, "GET", "/api/sync", json!(null)).await;
    assert_eq!(page["upto"].as_i64(), Some(one.rev));
    t.call(&a, "PATCH", &format!("/api/documents/{id}"), json!({ "location": "archive" })).await;
    one.changed().await;
    two.changed().await;
    // What changes nothing, and what only reads.
    t.call(&a, "GET", "/api/documents", json!(null)).await;
    tokio::join!(one.nothing(), other.nothing());
    t.save(&b, 1).await;
    other.changed().await;
    one.nothing().await;
}

#[tokio::test]
async fn a_job_and_a_command_reach_the_clients_too() {
    let t = Setup::new().await;
    let (user, a) = t.user("a").await;
    t.save(&a, 1).await;
    let mut client = t.open(&a).await;
    // Nobody listens on this port. After so many attempts the job gives up, and the document is failed.
    let (stop, stopped) = tokio::sync::watch::channel(false);
    sqlx::query("UPDATE jobs SET attempts = 100").execute(&t.s.db.pool).await.unwrap();
    let worker = tokio::spawn(jobs::run_worker(t.s.state.clone(), jobs::Config::from_env(), stopped));
    let event = timeout(Duration::from_secs(10), client.next()).await.expect("the job ends");
    assert_eq!(event.as_deref(), Some("event: changed\ndata:\n\n"));
    stop.send(true).unwrap();
    worker.await.unwrap();
    while timeout(Duration::from_millis(500), client.next()).await.is_ok() {}

    sync::restart_cli(&t.s.db.pool).await.unwrap();
    client.changed().await;
    assert!(t.open(&a).await.rev > client.rev);
    // A change that is taken back.
    let mut change = db::change(&t.s.state, &user).await.unwrap();
    sqlx::query("UPDATE documents SET seen = NOT seen WHERE user_id = $1").bind(&user).execute(&mut *change).await.unwrap();
    drop(change);
    client.nothing().await;
}

#[tokio::test]
async fn one_transaction_is_one_notification_and_a_burst_is_few_events() {
    let t = Setup::new().await;
    let (user, a) = t.user("a").await;
    // Hears each notification, before the streams put them together.
    let mut raw = sqlx::postgres::PgListener::connect_with(&t.s.db.pool).await.unwrap();
    raw.listen("margin_changed").await.unwrap();
    let mut client = t.open(&a).await;
    let mut change = db::change(&t.s.state, &user).await.unwrap();
    sqlx::query("INSERT INTO documents (user_id, id, title, category, location, saved_at, updated_at) SELECT $1, $1 || n, 't', 'article', 'inbox', now(), now() FROM generate_series(1, 2000) n")
        .bind(&user)
        .execute(&mut *change)
        .await
        .unwrap();
    sqlx::query("UPDATE documents SET seen = TRUE WHERE user_id = $1").bind(&user).execute(&mut *change).await.unwrap();
    sqlx::query("INSERT INTO doc_tags (doc_id, name) SELECT id, 'x' FROM documents WHERE user_id = $1")
        .bind(&user)
        .execute(&mut *change)
        .await
        .unwrap();
    client.nothing().await;
    change.commit().await.unwrap();
    client.changed().await;
    client.nothing().await;
    let mut heard = 0;
    while let Ok(message) = timeout(Duration::from_millis(500), raw.recv()).await {
        heard += usize::from(message.unwrap().payload() == user.as_str());
    }
    assert_eq!(heard, 1);

    // 40 changes in a row: the first at once, and the last one too.
    let started = Instant::now();
    for n in 0..40 {
        t.save(&a, n).await;
    }
    let took = started.elapsed();
    let mut events = 0;
    while timeout(Duration::from_millis(500), client.next()).await.is_ok() {
        events += 1;
    }
    // The stream was not read in the meantime, so it had nothing to make room for but one.
    assert!((1..=2 + took.as_millis() / 300).contains(&events), "{events} events in {took:?}");
}

#[tokio::test]
async fn a_stream_needs_a_session() {
    let t = Setup::new().await;
    let (_, a) = t.user("a").await;
    assert_eq!(t.s.send(None, "GET", "/api/events", Send::Nothing).await.0, 401);
    let key = t.call(&a, "POST", "/api/account/tokens", json!({ "name": "phone" })).await["token"].as_str().unwrap().to_string();
    assert_eq!(t.s.send(Some(&key), "GET", "/api/events", Send::Nothing).await.0, 401);
}

#[tokio::test]
async fn a_user_has_at_most_six_streams() {
    let t = Setup::new().await;
    let ((_, a), (_, b)) = (t.user("a").await, t.user("b").await);
    let mut open = vec![];
    for _ in 0..6 {
        open.push(t.open(&a).await);
    }
    let (status, text) = t.s.send(Some(&a), "GET", "/api/events", Send::Nothing).await;
    assert_eq!((status, text.as_str()), (429, r#"{"error":"Too many devices wait for changes at the same time."}"#));
    t.open(&b).await;
    // Who goes away leaves a place.
    open.pop();
    t.open(&a).await;
}

#[tokio::test]
async fn a_stream_ends_with_its_session() {
    let t = Setup::new().await;
    let (user, a) = t.user("a").await;
    let again = || async { t.s.session(&user).await };
    let (b, c) = (again().await, again().await);
    let (mut one, mut two, mut three) = (t.open(&a).await, t.open(&b).await, t.open(&c).await);
    t.call(&a, "POST", "/api/auth/sign-out", json!(null)).await;
    one.ended().await;
    two.nothing().await;
    t.call(&b, "POST", "/api/me/sessions/end-others", json!(null)).await;
    three.ended().await;
    two.nothing().await;

    // An admin turns the user off.
    let (admin, boss) = t.user("boss").await;
    sqlx::query("UPDATE users SET role = 'admin' WHERE id = $1").bind(&admin).execute(&t.s.db.pool).await.unwrap();
    let mut theirs = t.open(&boss).await;
    t.call(&boss, "PATCH", &format!("/api/admin/users/{}", user.as_str()), json!({ "disabled": true })).await;
    two.ended().await;
    theirs.nothing().await;
    // Another process: the regular look finds it.
    sqlx::query("DELETE FROM sessions").execute(&t.s.db.pool).await.unwrap();
    let event = timeout(Duration::from_secs(4), theirs.next()).await.expect("the regular look");
    assert_eq!(event, None);
}

#[tokio::test]
async fn a_lost_connection_comes_back_and_everyone_looks() {
    let t = Setup::new().await;
    let ((_, a), (_, b)) = (t.user("a").await, t.user("b").await);
    let (mut one, mut two) = (t.open(&a).await, t.open(&b).await);
    // Only the process of this test, found by the name of its schema.
    let ended = sqlx::query_scalar::<_, bool>(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name = current_schema() AND query LIKE 'LISTEN%'",
    )
    .fetch_all(&t.s.db.pool)
    .await
    .unwrap();
    assert_eq!(ended, [true]);
    for client in [&mut one, &mut two] {
        let event = timeout(Duration::from_secs(5), client.next()).await.expect("look now");
        assert_eq!(event.as_deref(), Some("event: changed\ndata:\n\n"));
    }
    t.listens(2).await;
    t.save(&a, 1).await;
    one.changed().await;
    two.nothing().await;
}

#[tokio::test]
async fn a_server_that_stops_ends_its_streams() {
    let t = Setup::new().await;
    let (_, a) = t.user("a").await;
    let mut client = t.open(&a).await;
    t.s.state.live.stop();
    client.ended().await;
    assert_eq!(t.s.send(Some(&a), "GET", "/api/events", Send::Nothing).await.0, 503);
}

#[tokio::test]
async fn the_last_change_of_a_burst_arrives() {
    let t = Setup::new().await;
    let (_, a) = t.user("a").await;
    let mut client = t.open(&a).await;
    for n in 0..5 {
        t.save(&a, 2 * n).await;
        client.changed().await;
        // Within the quiet time after the event.
        t.save(&a, 2 * n + 1).await;
        client.changed().await;
        client.nothing().await;
    }
}

#[tokio::test]
async fn a_new_password_and_a_deleted_user_end_the_streams() {
    let t = Setup::new().await;
    let word = "a good password";
    let setup = json!({ "setup_token": "setup-token", "email": "admin@example.com", "name": "Ada", "password": word });
    let admin = t.s.json(None, "POST", "/api/setup", setup).await.1["token"].as_str().unwrap().to_string();
    let link = t.call(&admin, "POST", "/api/admin/invites", json!({})).await;
    let join = json!({ "token": link["token"], "email": "b@example.com", "name": "B", "password": word });
    let joined = t.s.json(None, "POST", "/api/auth/accept-invite", join).await.1;
    let (first, id) = (joined["token"].as_str().unwrap().to_string(), joined["user"]["id"].as_str().unwrap().to_string());
    let user = UserId::from(id.as_str());
    let second = t.s.session(&user).await;
    let mut boss = t.open(&admin).await;

    // The own session stays.
    let (mut one, mut two) = (t.open(&first).await, t.open(&second).await);
    t.call(&first, "POST", "/api/me/password", json!({ "current_password": word, "new_password": "another password" })).await;
    two.ended().await;
    one.nothing().await;
    // One session that the user ends in the list.
    let second = t.s.session(&user).await;
    let mut two = t.open(&second).await;
    let sessions = t.call(&first, "GET", "/api/me/sessions", json!(null)).await;
    let other = sessions.as_array().unwrap().iter().find(|s| s["current"] == false).unwrap()["id"].as_str().unwrap().to_string();
    t.call(&first, "DELETE", &format!("/api/me/sessions/{other}"), json!(null)).await;
    two.ended().await;
    one.nothing().await;
    // A reset link ends all.
    let link = t.call(&admin, "POST", &format!("/api/admin/users/{id}/reset-link"), json!({})).await;
    let (status, reset) = t.s.json(None, "POST", "/api/auth/reset-password", json!({ "token": link["token"], "password": word })).await;
    assert_eq!(status, 200, "{reset}");
    one.ended().await;
    let mut three = t.open(reset["token"].as_str().unwrap()).await;
    t.call(&admin, "DELETE", &format!("/api/admin/users/{id}"), json!(null)).await;
    three.ended().await;
    boss.nothing().await;
}

#[tokio::test]
async fn the_server_has_room_for_so_many_streams() {
    let t = Setup::with(events::Live::with_room_for(3)).await;
    t.listens(1).await;
    let ((_, a), (_, b)) = (t.user("a").await, t.user("b").await);
    let mut open = vec![t.open(&a).await, t.open(&a).await, t.open(&b).await];
    assert_eq!(t.ask(&b).await.status(), 429);
    open.remove(0);
    t.open(&b).await;
}

#[tokio::test]
async fn a_listener_that_panics_starts_again_and_streams_do_not_trust_it() {
    let t = Setup::new().await;
    let (_, a) = t.user("a").await;
    let mut client = t.open(&a).await;
    t.s.state.live.test().panics.store(3, SeqCst);
    // The next attempts panic, and in between the server waits for one, two and four seconds.
    sqlx::query(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name = current_schema() AND query LIKE 'LISTEN%'",
    )
    .execute(&t.s.db.pool)
    .await
    .unwrap();
    t.ends(&mut client).await;
    assert_eq!(t.ask(&a).await.status(), 503);
    t.listens(2).await;
    let mut client = t.open(&a).await;
    t.save(&a, 1).await;
    client.changed().await;
}

#[tokio::test]
async fn a_connection_on_which_nothing_arrives_does_not_count() {
    let live = events::Live::default();
    live.test().deaf.store(true, SeqCst);
    let t = Setup::with(live).await;
    let (_, a) = t.user("a").await;
    // Nobody knows it yet.
    let mut client = t.open(&a).await;
    t.ends(&mut client).await;
    assert_eq!(t.ask(&a).await.status(), 503);
    t.s.state.live.test().deaf.store(false, SeqCst);
    t.listens(1).await;
    t.open(&a).await;
}
