mod api;
mod convert;
mod db;
mod error;
mod feeds;
mod filter;
mod import;
mod jobs;
mod parser;
mod pdf;
#[cfg(test)]
mod testdb;

use axum::extract::{Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::Response;
use sqlx::PgPool;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use tracing_subscriber::{filter::Targets, layer::SubscriberExt, util::SubscriberInitExt};

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub http: reqwest::Client,
    pub data_dir: PathBuf,
    pub token: Option<String>,
    /// Wakes the job worker. Call it after the transaction that adds a job is committed.
    pub jobs: Arc<tokio::sync::Notify>,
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
    if args.get(1).map(String::as_str) == Some("healthcheck") {
        std::process::exit(healthcheck());
    }
    run(args)
}

/// `margin-server healthcheck` asks the server on this machine if it is well. The Docker image has no curl.
fn healthcheck() -> i32 {
    use std::io::{Read, Write};
    let port = bind_address().rsplit(':').next().and_then(|p| p.parse::<u16>().ok()).unwrap_or(7878);
    let ask = || -> std::io::Result<bool> {
        let mut conn = std::net::TcpStream::connect(("127.0.0.1", port))?;
        conn.set_read_timeout(Some(Duration::from_secs(4)))?;
        conn.write_all(b"GET /api/health HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
        let mut answer = String::new();
        conn.read_to_string(&mut answer)?;
        Ok(answer.split_whitespace().nth(1) == Some("200"))
    };
    match ask() {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            eprintln!("the server does not answer on port {port}: {e}");
            1
        }
    }
}

fn bind_address() -> String {
    std::env::var("MARGIN_BIND").unwrap_or_else(|_| "127.0.0.1:7878".into())
}

/// Waits for the signal to stop: SIGTERM from Docker, or Ctrl+C.
async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate()).expect("the SIGTERM handler");
        tokio::select! {
            _ = term.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

/// How long requests that are in progress can take after the signal to stop. Docker waits 30 seconds.
const STOP_TIMEOUT: Duration = Duration::from_secs(20);

#[tokio::main]
async fn run(args: Vec<String>) -> anyhow::Result<()> {
    // PostgreSQL sends notices, such as "this table exists already", at each start.
    let filter = Targets::new().with_default(tracing::Level::INFO).with_target("sqlx::postgres::notice", tracing::Level::WARN);
    // No colour codes in the log of a container.
    let colour = std::io::IsTerminal::is_terminal(&std::io::stdout()) && std::env::var_os("NO_COLOR").is_none();
    tracing_subscriber::fmt().with_ansi(colour).finish().with(filter).init();
    let result = match args.get(1).map(String::as_str) {
        None => serve().await,
        Some("import-sqlite") => match args.get(2) {
            Some(path) => convert::run(std::path::Path::new(path), &data_dir()).await,
            None => Err(anyhow::anyhow!("usage: margin-server import-sqlite <path-to-margin.db>")),
        },
        Some(other) => Err(anyhow::anyhow!("margin-server does not know the command \"{other}\"")),
    };
    if let Err(e) = result {
        // The message is for a person. The default output of an error from `main` is not.
        tracing::error!("{e:#}");
        std::process::exit(1);
    }
    // Do not wait for work on other threads, such as a page that is being parsed.
    std::process::exit(0);
}

fn data_dir() -> PathBuf {
    PathBuf::from(std::env::var("MARGIN_DATA_DIR").unwrap_or_else(|_| "data".into()))
}

/// Connects to the database and makes its tables. The database can start a little later than the server.
pub async fn open_database() -> anyhow::Result<PgPool> {
    let pool = db::connect(db::options_from_env()?, Duration::from_secs(30)).await?;
    db::migrate(&pool).await?;
    Ok(pool)
}

async fn serve() -> anyhow::Result<()> {
    let data_dir = data_dir();
    let bind = bind_address();
    let token = std::env::var("MARGIN_TOKEN").ok().filter(|t| !t.is_empty());
    let web_dir = std::env::var("MARGIN_WEB_DIR").unwrap_or_else(|_| "app/dist".into());

    std::fs::create_dir_all(data_dir.join("files"))
        .map_err(|e| anyhow::anyhow!("Margin cannot write to its data folder {}: {e}", data_dir.display()))?;
    let pool = open_database().await?;
    db::prepare(&pool).await?;
    let http = reqwest::Client::builder()
        .user_agent(concat!("Mozilla/5.0 (compatible; Margin/", env!("CARGO_PKG_VERSION"), "; self-hosted read-later app)"))
        .timeout(Duration::from_secs(30))
        .build()?;
    // The address comes before the jobs: a second server that is started by mistake stops here, and does not take
    // the running jobs of the first one.
    let listener = tokio::net::TcpListener::bind(&bind).await.map_err(|e| anyhow::anyhow!("Margin cannot listen on {bind}: {e}"))?;
    // Jobs that were running when the server stopped run again.
    let mut conn = pool.acquire().await?;
    let reset = jobs::reset_running(&mut conn).await?;
    if reset > 0 {
        tracing::info!("jobs: {reset} interrupted jobs are queued again");
    }
    jobs::prune(&mut conn, 30, chrono::Utc::now()).await?;
    drop(conn);
    let state = AppState { db: pool, http, data_dir, token, jobs: Arc::new(tokio::sync::Notify::new()) };

    // One worker runs the background jobs, one at a time.
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(jobs::run_worker(state.clone(), jobs::Config::from_env(), stopped.clone()));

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
    tracing::info!("margin-server listens on http://{bind}");
    tokio::spawn(async move {
        stop_signal().await;
        tracing::info!("stopping");
        let _ = stop.send(true);
    });
    let mut stopping = stopped.clone();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        jobs::until_stopped(&mut stopping).await;
    });
    let mut stopping = stopped;
    tokio::select! {
        r = async { server.await } => r?,
        _ = async {
            jobs::until_stopped(&mut stopping).await;
            tokio::time::sleep(STOP_TIMEOUT).await;
        } => tracing::warn!("some requests took too long and were stopped"),
    }
    // The worker puts its job back in the queue.
    let _ = tokio::time::timeout(Duration::from_secs(5), worker).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), state.db.close()).await;
    tracing::info!("stopped");
    Ok(())
}
