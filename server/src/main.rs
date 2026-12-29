mod accounts;
mod address;
#[cfg(test)]
mod address_tests;
mod api;
#[cfg(test)]
mod api_token_tests;
mod archive;
#[cfg(test)]
mod archive_tests;
mod auth;
mod blobs;
mod bulk;
#[cfg(test)]
mod bulk_tests;
#[cfg(test)]
mod capture_tests;
mod content;
#[cfg(test)]
mod content_tests;
mod convert;
mod db;
mod digest;
mod documents;
mod error;
mod events;
#[cfg(test)]
mod events_tests;
mod exports;
#[cfg(test)]
mod exports_tests;
mod feeds;
mod fetch;
mod filter;
mod flatten;
mod full_text;
#[cfg(test)]
mod full_text_tests;
mod hackernews;
#[cfg(test)]
mod highlight_tests;
mod highlights;
#[cfg(test)]
mod html_tests;
mod images;
#[cfg(test)]
mod images_tests;
mod import;
mod imports;
#[cfg(test)]
mod isolation_tests;
mod jobs;
mod lists;
#[cfg(test)]
mod metadata_tests;
mod net;
mod notebooks;
#[cfg(test)]
mod notebooks_tests;
mod organize;
#[cfg(test)]
mod organize_tests;
mod parser;
mod pdf;
#[cfg(test)]
mod pdf_files_tests;
#[cfg(test)]
mod progress_tests;
mod refetch;
#[cfg(test)]
mod refetch_tests;
mod reflow;
mod review;
#[cfg(test)]
mod row_fields_tests;
mod save;
mod shares;
mod subscriptions;
mod sync;
#[cfg(test)]
mod sync_tests;
#[cfg(test)]
mod testdb;
mod text;
mod views;
mod web;

use sqlx::PgPool;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tower_http::cors::{Any, CorsLayer};
use tracing_subscriber::{filter::Targets, layer::SubscriberExt, util::SubscriberInitExt};

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    /// For addresses that come from users.
    pub http: net::Fetcher,
    pub data_dir: PathBuf,
    pub auth: auth::SharedAuth,
    /// Lets anyone make an account, until an admin chooses.
    pub open_registration: bool,
    /// Wakes the job worker. Call it after the transaction that adds a job is committed.
    pub jobs: Arc<tokio::sync::Notify>,
    /// One change of a library at a time. See `db::change`.
    pub turns: db::Turns,
    /// Held for reading while an import is stored in parts. Its ZIP file must stay until the last part is there.
    pub importing: Arc<tokio::sync::RwLock<()>>,
    /// The users with an import that is being stored: one at a time.
    pub imports: db::Turns,
    /// Documents that were opened during a long change of their user.
    pub opened: db::Opened,
    /// The clients that wait for changes.
    pub live: events::Live,
    /// The pages of public links that are made now. See `shares::turns`.
    pub shared_pages: Arc<tokio::sync::Semaphore>,
    /// The users whose machine output is being removed.
    pub removals: organize::Removals,
}

/// An environment variable. An empty one counts as not set: Compose passes on empty values.
fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn env_switch(name: &str) -> anyhow::Result<bool> {
    match env(name).map(|v| v.to_lowercase()).as_deref() {
        None | Some("false" | "0" | "no" | "off") => Ok(false),
        Some("true" | "1" | "yes" | "on") => Ok(true),
        Some(other) => Err(anyhow::anyhow!("{name} must be true or false, not \"{other}\"")),
    }
}

/// The token for the first account.
fn setup_token() -> Option<String> {
    let old = env("MARGIN_TOKEN");
    // Also when both are set: the Compose file gives the old one its new name.
    if old.is_some() {
        tracing::info!("MARGIN_TOKEN is the old name of MARGIN_SETUP_TOKEN. It is only for the first account of the server now. People sign in with an email address and a password.");
    }
    env("MARGIN_SETUP_TOKEN").or(old)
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
    if let Some("reset-password" | "list-users" | "restart-sync") = args.get(1).map(String::as_str) {
        std::process::exit(users_cli(&args[1..]));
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

/// The commands for the person who runs the server. They print plain text, not a log, and work while the server runs.
#[tokio::main]
async fn users_cli(args: &[String]) -> i32 {
    let work = async {
        let reset = if args[0] == "reset-password" { Some(accounts::reset_arguments(&args[1..])?) } else { None };
        // No migration: that is for the server, when it starts.
        let pool = db::connect(db::options_from_env()?, Duration::from_secs(5)).await?;
        match reset {
            _ if args[0] == "restart-sync" => sync::restart_cli(&pool).await,
            Some((email, enable)) => accounts::reset_password_cli(&pool, &email, enable).await,
            None => accounts::list_users_cli(&pool).await,
        }
    };
    match work.await {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(e) => {
            eprintln!("{e:#}");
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
        Some("import-sqlite") => match convert::arguments(&args[2..]) {
            Ok((path, user)) => convert::run(&path, user.as_deref(), &data_dir()).await,
            Err(e) => Err(e),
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

/// Everything that the server answers: the API, the public pages, and the files of the web app if there are any.
fn app(state: &AppState, files: Option<axum::Router>) -> axum::Router {
    // The headers that a request asks for are named in the answer: `*` does not cover `Authorization` in every browser.
    let cors = CorsLayer::new().allow_origin(Any).allow_methods(Any).allow_headers(tower_http::cors::AllowHeaders::mirror_request());
    let app = web::unknown_api(api::routes(state).0).layer(cors).merge(shares::page()).with_state(state.clone());
    match files {
        Some(files) => app.fallback_service(files),
        None => app,
    }
}

async fn serve() -> anyhow::Result<()> {
    let data_dir = data_dir();
    let bind = bind_address();
    let (allow_private, trust_proxy, open_registration) =
        (env_switch("MARGIN_ALLOW_PRIVATE_FETCH")?, env_switch("MARGIN_TRUST_PROXY")?, env_switch("MARGIN_OPEN_REGISTRATION")?);
    let web_dir = std::env::var("MARGIN_WEB_DIR").unwrap_or_else(|_| "app/dist".into());

    std::fs::create_dir_all(data_dir.join("files"))
        .map_err(|e| anyhow::anyhow!("Margin cannot write to its data folder {}: {e}", data_dir.display()))?;
    let pool = open_database().await?;
    db::prepare(&pool).await?;
    db::measure_files(&pool, &data_dir).await?;
    if allow_private {
        tracing::warn!("MARGIN_ALLOW_PRIVATE_FETCH is on: users can make this server read addresses in its private network");
    }
    let http = net::Fetcher::new(allow_private)?;
    // The address comes before the jobs: a second server that is started by mistake stops here, and does not take
    // the running jobs of the first one.
    let listener = tokio::net::TcpListener::bind(&bind).await.map_err(|e| anyhow::anyhow!("Margin cannot listen on {bind}: {e}"))?;
    // Jobs that were running when the server stopped run again.
    let mut conn = pool.acquire().await?;
    let given_up = jobs::give_up_after_stops(&mut conn, chrono::Utc::now()).await?;
    if given_up > 0 {
        tracing::warn!("jobs: {given_up} documents are not read again, because the server stopped three times while it read them");
    }
    let reset = jobs::reset_running(&mut conn).await?;
    if reset > 0 {
        tracing::info!("jobs: {reset} interrupted jobs are queued again");
    }
    let lost = full_text::settle_lost(&mut conn).await?;
    if lost > 0 {
        tracing::warn!("{lost} feed items waited for a full article without a job");
    }
    let lost = refetch::settle_lost(&mut conn).await?;
    if lost > 0 {
        tracing::warn!("{lost} articles waited for a new version without a job");
    }
    jobs::prune(&mut conn, 30, chrono::Utc::now()).await?;
    drop(conn);
    let auth = Arc::new(auth::Auth::new(setup_token(), trust_proxy));
    let state = AppState {
        db: pool,
        http,
        data_dir,
        auth,
        open_registration,
        jobs: Arc::default(),
        turns: db::Turns::default(),
        importing: Arc::default(),
        imports: db::Turns::default(),
        opened: db::Opened::default(),
        live: events::Live::default(),
        shared_pages: shares::turns(),
        removals: organize::Removals::default(),
    };

    // Before the worker and the first request: a file that no import knows is a leftover now, not an upload in progress.
    content::clean_up(&state).await;
    blobs::clean_up(&state).await;

    // After the clean-up, which deletes temporary files.
    let old = state.clone();
    tokio::spawn(async move { blobs::move_old_files_and_log(&old).await });

    let pool = state.db.clone();
    tokio::spawn(async move { address::fill_keys_and_log(&pool).await });

    // One worker runs the background jobs, one at a time.
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(jobs::run_worker(state.clone(), jobs::Config::from_env(), stopped.clone()));

    // Before the first request, so that little can happen that no stream hears of.
    tokio::spawn(events::listen(state.live.clone(), state.db.clone()));

    // Refresh the feeds in the background.
    let bg = state.clone();
    tokio::spawn(async move {
        loop {
            let added = feeds::refresh(&bg, None).await;
            if added > 0 {
                tracing::info!("feeds: {added} new items");
            }
            // Also when the last documents of an import were deleted before their jobs ran.
            content::remove_finished(&bg).await;
            blobs::sweep_and_log(&bg).await;
            if let Ok(mut conn) = bg.db.acquire().await {
                if let Err(e) = auth::prune(&mut conn).await {
                    tracing::warn!("could not remove old sessions: {e}");
                }
            }
            if let Err(e) = sync::prune(&bg).await {
                tracing::warn!("could not forget old deletions: {e}");
            }
            tokio::time::sleep(Duration::from_secs(15 * 60)).await;
        }
    });

    let files = web::files(std::path::Path::new(&web_dir));
    if files.is_some() {
        tracing::info!("serving the web app from {web_dir}");
    }
    let app = app(&state, files);

    if accounts::setup_required(&state.db).await? {
        state.auth.announce_setup();
    }
    tracing::info!("margin-server listens on http://{bind}");
    let live = state.live.clone();
    tokio::spawn(async move {
        stop_signal().await;
        tracing::info!("stopping");
        live.stop();
        let _ = stop.send(true);
    });
    // It looks for the file of each PDF, so nobody waits for it. Its jobs run after everything that a user asks for.
    let old = state.clone();
    tokio::spawn(async move {
        jobs::enqueue_old_pdfs_and_log(&old).await;
        jobs::enqueue_pdfs_as_text_and_log(&old).await;
    });
    let mut stopping = stopped.clone();
    let server = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(async move {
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
