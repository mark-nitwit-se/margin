//! A database for one test. Each test gets its own schema in the database `margin_test` on the development
//! server, so tests can run at the same time and never touch the library in `margin`.

use crate::auth::{self, UserId};
use crate::{api, db, jobs, AppState};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, ConnectOptions, Connection, PgConnection};
use std::str::FromStr;
use std::time::{Duration, Instant};

const DEFAULT_URL: &str = "postgres://margin:margin@127.0.0.1:54329/margin_test";
const HELP: &str = "The server tests need PostgreSQL. Run: docker compose -f docker-compose.dev.yml up -d --wait";

/// So long a test waits for something before it fails, and the pause between two looks.
const LIMIT: Duration = Duration::from_secs(30);
const PAUSE: Duration = Duration::from_millis(10);

/// The jobs that are not done, for `TestServer::until`.
pub const WAITING: &str = "SELECT count(*) FROM jobs WHERE status IN ('queued', 'running')";

pub struct TestDb {
    pub pool: PgPool,
    /// The owner that the migration makes. In SQL: `owner()`.
    pub owner: UserId,
    schema: String,
}

fn options() -> PgConnectOptions {
    let url = std::env::var("MARGIN_TEST_DATABASE_URL").unwrap_or_else(|_| DEFAULT_URL.into());
    PgConnectOptions::from_str(&url).expect("MARGIN_TEST_DATABASE_URL is not valid")
}

async fn admin() -> PgConnection {
    let connect = |o: PgConnectOptions| async move {
        tokio::time::timeout(Duration::from_secs(5), o.connect()).await.unwrap_or_else(|_| panic!("{HELP}"))
    };
    match connect(options()).await {
        Ok(c) => c,
        // The first run makes the test database. A test that runs at the same time can be first.
        Err(e) if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("3D000") => {
            let name = options().get_database().unwrap().to_string();
            let mut conn = connect(options().database("postgres")).await.unwrap_or_else(|e| panic!("{HELP}\n({e})"));
            sqlx::query("SELECT pg_advisory_lock(7000)").execute(&mut conn).await.unwrap();
            let _ = sqlx::query(AssertSqlSafe(format!("CREATE DATABASE \"{name}\""))).execute(&mut conn).await;
            conn.close().await.unwrap();
            connect(options()).await.unwrap_or_else(|e| panic!("{HELP}\n({e})"))
        }
        Err(e) => panic!("{HELP}\n({e})"),
    }
}

impl TestDb {
    /// A database with the current schema, and nothing in it but the owner.
    pub async fn new() -> TestDb {
        let mut db = TestDb::empty().await;
        db::migrate(&db.pool).await.unwrap();
        db.owner = sqlx::query_scalar("SELECT id FROM users").fetch_one(&db.pool).await.unwrap();
        sqlx::query(AssertSqlSafe(format!(
            "CREATE FUNCTION owner() RETURNS text LANGUAGE sql IMMUTABLE AS $$ SELECT '{}' $$",
            db.owner.as_str()
        )))
        .execute(&db.pool)
        .await
        .unwrap();
        db
    }

    /// Adds a user with this id, and the email address `<id>@example.com`.
    pub async fn user(&self, id: &str) -> UserId {
        sqlx::query("INSERT INTO users (id, email, password_hash, name, role, created_at) VALUES ($1, $1 || '@example.com', '', $1, 'member', now())")
            .bind(id)
            .execute(&self.pool)
            .await
            .unwrap();
        UserId::from(id)
    }

    /// A database from before the migration with this number, with nothing in it but the owner. `db::migrate` does the others.
    pub async fn before(version: i64) -> TestDb {
        let mut db = TestDb::empty().await;
        db::migrate_before(&db.pool, version).await.unwrap();
        db.owner = sqlx::query_scalar("SELECT id FROM users").fetch_one(&db.pool).await.unwrap();
        db
    }

    /// A database with no tables.
    pub async fn empty() -> TestDb {
        let mut conn = admin().await;
        let schema = format!("t_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(AssertSqlSafe(format!("CREATE SCHEMA {schema}"))).execute(&mut conn).await.unwrap();
        conn.close().await.unwrap();
        let pool = PgPoolOptions::new()
            .max_connections(5)
            .connect_with(options().application_name(&schema).options([("search_path", &schema)]))
            .await
            .unwrap();
        TestDb { pool, owner: UserId::from(""), schema }
    }

    pub async fn run(&self, sql: &'static str) {
        sqlx::query(sql).execute(&self.pool).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    pub async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap_or_else(|e| panic!("{sql}: {e}"))
    }

    /// Waits until a statement of this test with these words in it waits for a lock that another transaction holds. A pause in
    /// its place can end before the other side is there, and then the test shows nothing.
    pub async fn until_blocked(&self, words: &str) {
        // A connection of its own: those that wait can be all that the pool has.
        let mut conn = admin().await;
        let ends = Instant::now() + LIMIT;
        let blocked = "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
            WHERE application_name = $1 AND wait_event_type = 'Lock' AND strpos(query, $2) > 0 AND pg_blocking_pids(pid) != '{}')";
        while !sqlx::query_scalar::<_, bool>(blocked).bind(&self.schema).bind(words).fetch_one(&mut conn).await.unwrap() {
            if Instant::now() > ends {
                let now: Vec<String> = sqlx::query_scalar(
                    "SELECT concat_ws(' ', state, wait_event_type, wait_event, left(query, 200)) FROM pg_stat_activity WHERE application_name = $1",
                )
                .bind(&self.schema)
                .fetch_all(&mut conn)
                .await
                .unwrap();
                panic!("no statement with \"{words}\" waits for a lock. The connections:\n{}", now.join("\n"));
            }
            tokio::time::sleep(PAUSE).await;
        }
    }
}

impl Drop for TestDb {
    // Also runs when the test fails. A test's own runtime cannot wait here, so a thread does it.
    fn drop(&mut self) {
        let schema = self.schema.clone();
        let _ = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let mut conn = admin().await;
                // A transaction that the test left open would hold this up.
                let _ = sqlx::query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name = $1")
                    .bind(&schema)
                    .execute(&mut conn)
                    .await;
                let _ = sqlx::query("SET lock_timeout = '10s'").execute(&mut conn).await;
                if let Err(e) = sqlx::query(AssertSqlSafe(format!("DROP SCHEMA {schema} CASCADE"))).execute(&mut conn).await {
                    eprintln!("could not remove the test schema {schema}: {e}");
                }
            });
        })
        .join();
    }
}

/// The state of a server on this database, with a data folder of its own. It can fetch from this machine, and its setup
/// token is `setup-token`. Remove the folder at the end with `remove_dir_all`.
pub fn state(db: &TestDb) -> crate::AppState {
    let data_dir = std::env::temp_dir().join(format!("margin-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(data_dir.join("files")).unwrap();
    crate::AppState {
        db: db.pool.clone(),
        http: crate::net::Fetcher::new(true).unwrap(),
        data_dir,
        auth: std::sync::Arc::new(crate::auth::Auth::new(Some("setup-token".into()), false)),
        open_registration: false,
        jobs: Default::default(),
        turns: Default::default(),
        importing: Default::default(),
        imports: Default::default(),
        opened: Default::default(),
        live: Default::default(),
        shared_pages: crate::shares::turns(),
        removals: Default::default(),
    }
}

/// A server for a test, without a network port and without the job worker.
pub struct TestServer {
    pub db: TestDb,
    pub state: crate::AppState,
}

/// The body of a request in a test.
#[derive(Clone)]
pub enum Send {
    Nothing,
    Json(serde_json::Value),
    /// A form with these fields. A field with a file name is a file.
    Form(Vec<(&'static str, Option<&'static str>, String)>),
    /// The same with files that are not text.
    Bytes(Vec<(&'static str, Option<&'static str>, Vec<u8>)>),
}

fn form(fields: Vec<(&str, Option<&str>, Vec<u8>)>) -> (&'static str, Vec<u8>) {
    let mut body = vec![];
    for (name, file, value) in fields {
        let file = file.map(|f| format!("; filename=\"{f}\"")).unwrap_or_default();
        body.extend(format!("--XX\r\nContent-Disposition: form-data; name=\"{name}\"{file}\r\n\r\n").bytes());
        body.extend(value);
        body.extend(b"\r\n");
    }
    body.extend(b"--XX--\r\n");
    ("multipart/form-data; boundary=XX", body)
}

impl TestServer {
    pub fn new(db: TestDb) -> TestServer {
        let state = state(&db);
        TestServer { db, state }
    }

    /// Sends a request and returns the status and the body as text.
    pub async fn send(&self, token: Option<&str>, method: &str, path: &str, body: Send) -> (u16, String) {
        use tower::ServiceExt;
        let mut req = axum::http::Request::builder().method(method).uri(path);
        if let Some(token) = token {
            req = req.header("authorization", format!("Bearer {token}"));
        }
        let (kind, body) = match body {
            Send::Nothing => ("text/plain", vec![]),
            Send::Json(v) => ("application/json", v.to_string().into_bytes()),
            Send::Form(fields) => form(fields.into_iter().map(|(name, file, value)| (name, file, value.into_bytes())).collect()),
            Send::Bytes(fields) => form(fields),
        };
        let req = req.header("content-type", kind).body(axum::body::Body::from(body)).unwrap();
        let app = crate::api::routes(&self.state).0.with_state(self.state.clone());
        let res = app.oneshot(req).await.unwrap();
        let status = res.status().as_u16();
        // This one has no end. Its first piece says enough.
        let bytes = if path.starts_with("/api/events") || path.starts_with("/api/v1/events") {
            use futures_util::StreamExt;
            res.into_body().into_data_stream().next().await.transpose().unwrap().unwrap_or_default()
        } else {
            axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()
        };
        (status, String::from_utf8_lossy(&bytes).to_string())
    }

    /// The same with JSON in both directions.
    pub async fn json(&self, token: Option<&str>, method: &str, path: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
        let (status, text) = self.send(token, method, path, Send::Json(body)).await;
        (status, serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)))
    }

    /// Runs the worker until no job waits.
    pub async fn work(&self) {
        self.until(WAITING, 0).await;
    }

    /// Runs the worker until this counts `n`. The waits between the attempts of a job are left out. A job that still runs then
    /// goes back to the queue, as when the server stops.
    pub async fn until(&self, sql: &'static str, n: i64) {
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let worker = tokio::spawn(jobs::run_worker(self.state.clone(), jobs::Config::from_env(), stopped));
        let ends = Instant::now() + LIMIT;
        while self.db.count(sql).await != n && Instant::now() < ends {
            self.db.run("UPDATE jobs SET run_after = now() WHERE status = 'queued' AND run_after > now()").await;
            self.state.jobs.notify_one();
            tokio::time::sleep(PAUSE).await;
        }
        stop.send(true).unwrap();
        worker.await.unwrap();
        let count = self.db.count(sql).await;
        if count != n {
            let jobs: Vec<String> = sqlx::query_scalar(
                "SELECT concat_ws(' ', status, kind, coalesce(doc_id, feed_id), 'attempts', attempts, error) FROM jobs WHERE status != 'done' ORDER BY id",
            )
            .fetch_all(&self.db.pool)
            .await
            .unwrap();
            panic!("{count} and not {n}: {sql}\nThe jobs that are not done:\n{}", jobs.join("\n"));
        }
    }

    /// Waits until a request or a job waits for the turn of this user, which the test has (`db::change`).
    pub async fn until_turn_is_wanted(&self, user: &UserId) {
        let ends = Instant::now() + LIMIT;
        while self.state.turns.wanted(user) == 0 {
            assert!(Instant::now() < ends, "nobody waits for the turn of {}", user.as_str());
            tokio::time::sleep(PAUSE).await;
        }
    }

    /// A session of a user, without a sign-in.
    pub async fn session(&self, user: &UserId) -> String {
        crate::auth::start_session(&mut self.db.pool.acquire().await.unwrap(), user, "test").await.unwrap()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.state.data_dir);
    }
}

/// A server whose owner is signed in, for tests that call routes as one user.
pub struct Api {
    pub db: TestDb,
    pub state: AppState,
    pub token: String,
}

impl Api {
    /// A server whose owner is signed in.
    pub async fn new() -> Api {
        let db = TestDb::new().await;
        let state = crate::testdb::state(&db);
        db.run("UPDATE users SET email = 'owner@example.com', password_hash = '', name = 'Owner'").await;
        let token = auth::start_session(&mut db.pool.acquire().await.unwrap(), &db.owner, "test").await.unwrap();
        Api { db, state, token }
    }

    pub async fn call(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        use tower::ServiceExt;
        let req = Request::builder().method(method).uri(path).header("content-type", "application/json");
        let req = req.header("authorization", format!("Bearer {}", self.token)).body(Body::from(body.to_string())).unwrap();
        let res = api::routes(&self.state).0.with_state(self.state.clone()).oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    pub async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, v) = self.call(method, path, body).await;
        assert_eq!(status, StatusCode::OK, "{method} {path}: {v}");
        v
    }

    pub async fn doc(&self, id: &str, title: &str, body: &str) {
        sqlx::query("INSERT INTO documents (user_id, id, title, saved_at, updated_at) VALUES (owner(), $1, $2, now(), now())")
            .bind(id)
            .bind(title)
            .execute(&self.db.pool)
            .await
            .unwrap();
        db::index_doc(&mut self.db.pool.acquire().await.unwrap(), id, title, None, body).await.unwrap();
    }

    pub async fn search(&self, q: &str) -> String {
        let q: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
        let docs = self.ok("GET", &format!("/api/documents?q={q}"), json!(null)).await;
        let mut ids: Vec<&str> = docs.as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap()).collect();
        ids.sort();
        ids.join("")
    }
}

impl Drop for Api {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.state.data_dir);
    }
}

/// Runs futures at the same time, without a new dependency.
pub async fn futures_all<F: std::future::Future>(futures: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut futures: Vec<_> = futures.map(|f| (Box::pin(f), None)).collect();
    std::future::poll_fn(|cx| {
        let mut wait = false;
        for (f, out) in futures.iter_mut().filter(|(_, out)| out.is_none()) {
            match f.as_mut().poll(cx) {
                std::task::Poll::Ready(v) => *out = Some(v),
                std::task::Poll::Pending => wait = true,
            }
        }
        if wait {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
    futures.into_iter().map(|(_, out)| out.unwrap()).collect()
}
