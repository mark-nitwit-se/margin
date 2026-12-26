//! A database for one test. Each test gets its own schema in the database `margin_test` on the development
//! server, so tests can run at the same time and never touch the library in `margin`.

use crate::db;
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, ConnectOptions, Connection, PgConnection};
use std::str::FromStr;
use std::time::Duration;

const DEFAULT_URL: &str = "postgres://margin:margin@127.0.0.1:54329/margin_test";
const HELP: &str = "The server tests need PostgreSQL. Run: docker compose -f docker-compose.dev.yml up -d --wait";

pub struct TestDb {
    pub pool: PgPool,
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
    /// A database with the current schema and no rows.
    pub async fn new() -> TestDb {
        let mut conn = admin().await;
        let schema = format!("t_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(AssertSqlSafe(format!("CREATE SCHEMA {schema}"))).execute(&mut conn).await.unwrap();
        conn.close().await.unwrap();
        let pool = PgPoolOptions::new().max_connections(5).connect_with(options().application_name(&schema).options([("search_path", &schema)])).await.unwrap();
        let db = TestDb { pool, schema };
        db::migrate(&db.pool).await.unwrap();
        db
    }

    pub async fn run(&self, sql: &'static str) {
        sqlx::query(sql).execute(&self.pool).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    pub async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap_or_else(|e| panic!("{sql}: {e}"))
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
