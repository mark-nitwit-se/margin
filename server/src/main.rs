mod api;
mod db;
mod error;
mod feeds;
mod filter;
mod import;
mod jobs;
mod parser;
mod pdf;

use axum::extract::{Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::Response;
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};

#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Mutex<Connection>>,
    pub http: reqwest::Client,
    pub data_dir: PathBuf,
    pub token: Option<String>,
    /// Wakes the job worker when a job is added.
    pub jobs: Arc<tokio::sync::Notify>,
}

impl AppState {
    /// Adds a job for a document and wakes the worker.
    pub fn enqueue(&self, conn: &Connection, kind: &str, doc_id: &str, payload: Option<&serde_json::Value>) -> rusqlite::Result<()> {
        jobs::enqueue(conn, kind, doc_id, payload, chrono::Utc::now())?;
        self.jobs.notify_one();
        Ok(())
    }
}

async fn auth(State(state): State<AppState>, req: Request, next: Next) -> Result<Response, StatusCode> {
    let Some(expected) = &state.token else { return Ok(next.run(req).await) };
    if req.method() == Method::OPTIONS || req.uri().path() == "/api/health" || !req.uri().path().starts_with("/api/") {
        return Ok(next.run(req).await);
    }
    let given = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    if given == Some(expected.as_str()) {
        Ok(next.run(req).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

fn main() -> anyhow::Result<()> {
    // `margin-server extract-pdf <path>` reads the text of one PDF and prints it as JSON. The job worker runs it
    // in a child process. It must not start the server or write logs to stdout.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("extract-pdf") {
        let Some(path) = args.get(2) else {
            eprintln!("usage: margin-server extract-pdf <file.pdf>");
            std::process::exit(2);
        };
        std::process::exit(jobs::extract_pdf_cli(path));
    }
    serve()
}

#[tokio::main]
async fn serve() -> anyhow::Result<()> {
    tracing_subscriber::fmt().init();

    let data_dir = PathBuf::from(std::env::var("MARGIN_DATA_DIR").unwrap_or_else(|_| "data".into()));
    let bind = std::env::var("MARGIN_BIND").unwrap_or_else(|_| "127.0.0.1:7878".into());
    let token = std::env::var("MARGIN_TOKEN").ok().filter(|t| !t.is_empty());
    let web_dir = std::env::var("MARGIN_WEB_DIR").unwrap_or_else(|_| "app/dist".into());

    let conn = db::open(&data_dir)?;
    let http = reqwest::Client::builder()
        .user_agent(concat!("Mozilla/5.0 (compatible; Margin/", env!("CARGO_PKG_VERSION"), "; self-hosted read-later app)"))
        .timeout(Duration::from_secs(30))
        .build()?;
    // Jobs that were running when the server stopped run again.
    let reset = jobs::reset_running(&conn)?;
    if reset > 0 {
        tracing::info!("jobs: {reset} interrupted jobs are queued again");
    }
    jobs::prune(&conn, 30, chrono::Utc::now())?;
    let state = AppState { db: Arc::new(Mutex::new(conn)), http, data_dir, token, jobs: Arc::new(tokio::sync::Notify::new()) };

    // One worker runs the background jobs, one at a time.
    tokio::spawn(jobs::run_worker(state.clone(), jobs::Config::from_env()));

    // Refresh the feeds in the background.
    let bg = state.clone();
    tokio::spawn(async move {
        loop {
            let added = feeds::refresh_all(&bg).await;
            if added > 0 {
                tracing::info!("feeds: {added} new items");
            }
            tokio::time::sleep(Duration::from_secs(15 * 60)).await;
        }
    });

    let cors = CorsLayer::new().allow_origin(Any).allow_methods(Any).allow_headers(Any);
    let mut app = api::router()
        .layer(middleware::from_fn_with_state(state.clone(), auth))
        .layer(cors)
        .with_state(state.clone());
    if std::path::Path::new(&web_dir).join("index.html").exists() {
        let index = ServeFile::new(std::path::Path::new(&web_dir).join("index.html"));
        app = app.fallback_service(ServeDir::new(&web_dir).fallback(index));
        tracing::info!("serving the web app from {web_dir}");
    }

    if state.token.is_none() {
        tracing::warn!("MARGIN_TOKEN is not set: the API accepts all requests");
    }
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!("margin-server listens on http://{bind}");
    axum::serve(listener, app).await?;
    Ok(())
}
