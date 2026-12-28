//! Tells the clients of a user at once that something in the library changed: `GET /api/events`, a stream of server-sent
//! events that stays open. A client answers with its normal sync, so nothing of the library is in the stream.
//!
//! The database says what changed. `sync_next` (`0016_push.sql`) sends a notification with the id of the user for each
//! transaction, so this covers the handlers, the jobs, the feeds, and the commands that are processes of their own. One
//! connection of its own listens (`listen`), and passes it on to the streams of that user.
//!
//! A stream is only a hint. A client that has none, or that misses something, finds the change with its next sync.
//!
//! What a stream sends:
//! - `ready` at the start, with the number of the last change (`sync_state.rev`). A client that has another one has missed something.
//! - `changed` when something changed, or could have. At most one in `QUIET`.
//! - A comment every `HEARTBEAT`, so that no proxy closes a connection that looks dead, and the client knows that it is not.

use crate::auth::{self, User, UserId};
use crate::error::{ApiResult, AppError};
use crate::AppState;
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use sqlx::postgres::{PgListener, PgPool, PgPoolOptions};
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::{interval_at, sleep, sleep_until, timeout, Instant, Interval, MissedTickBehavior};

/// The channel of the notifications. The same name is in `0016_push.sql`.
const CHANNEL: &str = "margin_changed";

/// Cloudflare closes a connection after about 100 seconds of silence, and other proxies after 60.
const HEARTBEAT: Duration = Duration::from_secs(25);
/// The shortest time between two `changed`. An import makes many changes in a row.
const QUIET: Duration = Duration::from_millis(300);
/// How often a stream looks if its session is still good. The end of a session in this server is known at once (`recheck`).
#[cfg(not(test))]
const CHECK: Duration = Duration::from_secs(60);
#[cfg(test)]
const CHECK: Duration = Duration::from_secs(2);
/// How long the connection that listens may be away before the streams end. Usually it is back at once, and then every client looks.
const GRACE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 5 });
/// Then the client opens a new one, so that no stream stays for ever.
const LIFE: Duration = Duration::from_secs(60 * 60);
/// A browser needs one, whatever the number of its tabs.
const MAX_FOR_USER: usize = 6;
const MAX_FOR_SERVER: usize = 1000;

/// The open streams of this server.
#[derive(Clone)]
pub struct Live(Arc<Inner>);

struct Inner {
    users: Mutex<HashMap<String, Streams>>,
    stopping: watch::Sender<bool>,
    /// Changes come in. At the start this is only a hope, but then the first connection tells every stream to look.
    listening: watch::Sender<bool>,
    max: usize,
    #[cfg(test)]
    pub test: Test,
}

/// What a test sees of the task that listens, and does to it.
#[cfg(test)]
#[derive(Default)]
pub struct Test {
    /// How often it began to hear of changes.
    pub begun: std::sync::atomic::AtomicUsize,
    /// How many of its next attempts panic.
    pub panics: std::sync::atomic::AtomicUsize,
    /// It hears nothing, as behind a pooler.
    pub deaf: std::sync::atomic::AtomicBool,
}

/// The streams of one user.
struct Streams {
    count: usize,
    changed: watch::Sender<()>,
    recheck: watch::Sender<()>,
}

impl Default for Live {
    fn default() -> Live {
        Live::with_room_for(MAX_FOR_SERVER)
    }
}

impl Live {
    pub fn with_room_for(max: usize) -> Live {
        Live(Arc::new(Inner {
            users: Mutex::default(),
            stopping: watch::Sender::new(false),
            listening: watch::Sender::new(true),
            max,
            #[cfg(test)]
            test: Test::default(),
        }))
    }

    fn users(&self) -> std::sync::MutexGuard<'_, HashMap<String, Streams>> {
        self.0.users.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn open(&self, user: &UserId) -> Result<Place, AppError> {
        let mut users = self.users();
        let all: usize = users.values().map(|s| s.count).sum();
        if all >= self.0.max || users.get(user.as_str()).is_some_and(|s| s.count >= MAX_FOR_USER) {
            return Err(AppError(StatusCode::TOO_MANY_REQUESTS, "Too many devices wait for changes at the same time.".into()));
        }
        let streams = users.entry(user.as_str().into()).or_insert_with(|| Streams {
            count: 0,
            changed: watch::Sender::new(()),
            recheck: watch::Sender::new(()),
        });
        streams.count += 1;
        Ok(Place {
            changed: streams.changed.subscribe(),
            recheck: streams.recheck.subscribe(),
            stopping: self.0.stopping.subscribe(),
            listening: self.0.listening.subscribe(),
            live: self.clone(),
            user: user.clone(),
        })
    }

    fn changed(&self, user: &str) {
        if let Some(streams) = self.users().get(user) {
            streams.changed.send_replace(());
        }
    }

    /// Something can have been missed.
    fn all_changed(&self) {
        for streams in self.users().values() {
            streams.changed.send_replace(());
        }
    }

    /// Call this after the commit when sessions of a user ended. Their streams end, and the others go on.
    pub fn recheck(&self, user: &UserId) {
        if let Some(streams) = self.users().get(user.as_str()) {
            streams.recheck.send_replace(());
        }
    }

    /// Ends all streams, and lets no new one start: the server stops, and waits for its open requests.
    pub fn stop(&self) {
        self.0.stopping.send_replace(true);
    }

    fn listening(&self) -> bool {
        *self.0.listening.borrow()
    }

    #[cfg(test)]
    pub fn test(&self) -> &Test {
        &self.0.test
    }
}

/// The place of one stream. It is free again when this is dropped, which also happens when the client goes away.
struct Place {
    changed: watch::Receiver<()>,
    recheck: watch::Receiver<()>,
    stopping: watch::Receiver<bool>,
    listening: watch::Receiver<bool>,
    live: Live,
    user: UserId,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut users = self.live.users();
        if let Some(streams) = users.get_mut(self.user.as_str()) {
            streams.count -= 1;
            if streams.count == 0 {
                users.remove(self.user.as_str());
            }
        }
    }
}

struct Stream {
    place: Place,
    db: PgPool,
    session: String,
    /// The number for `ready`, until it is sent.
    ready: Option<i64>,
    heartbeat: Interval,
    check: Interval,
    end: Instant,
    /// Nobody listens for changes, and the stream ends then if that stays so.
    deaf_until: Option<Instant>,
    /// No `changed` before this.
    quiet_until: Instant,
}

fn every(period: Duration) -> Interval {
    let mut interval = interval_at(Instant::now() + period, period);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    interval
}

impl Stream {
    /// The next piece, or nothing at the end.
    async fn next(&mut self) -> Option<String> {
        if let Some(rev) = self.ready.take() {
            return Some(format!("event: ready\ndata: {rev}\n\n"));
        }
        loop {
            let Place { changed, recheck, stopping, listening, user, .. } = &mut self.place;
            let deaf = self.deaf_until;
            let look = tokio::select! {
                biased;
                _ = stopping.wait_for(|stop| *stop) => return None,
                // Without the connection that listens, a stream says nothing, and a client that trusts it would see changes late.
                _ = async { listening.wait_for(|yes| *yes == deaf.is_some()).await.map(drop) } => {
                    self.deaf_until = if deaf.is_some() { None } else { Some(Instant::now() + GRACE) };
                    continue;
                }
                _ = sleep_until(deaf.map_or(self.end, |until| until.min(self.end))) => return None,
                _ = recheck.changed() => true,
                _ = self.check.tick() => true,
                _ = async {
                    sleep_until(self.quiet_until).await;
                    let _ = changed.changed().await;
                } => false,
                _ = self.heartbeat.tick() => return Some(":\n\n".into()),
            };
            if !look {
                self.quiet_until = Instant::now() + QUIET;
                return Some("event: changed\ndata:\n\n".into());
            }
            if !auth::session_is_good(&self.db, user, &self.session).await.unwrap_or(false) {
                return None;
            }
        }
    }
}

pub async fn events(State(state): State<AppState>, user: User) -> ApiResult<Response> {
    if !state.live.listening() || *state.live.0.stopping.borrow() {
        return Err(AppError(StatusCode::SERVICE_UNAVAILABLE, "The server cannot tell about changes just now.".into()));
    }
    // The place comes before the number, so that no change falls in between. The session is looked at again for the same reason.
    let place = state.live.open(&user.id)?;
    if !auth::session_is_good(&state.db, &user.id, &user.session).await? {
        return Err(auth::signed_out());
    }
    let rev: Option<i64> =
        sqlx::query_scalar("SELECT rev FROM sync_state WHERE user_id = $1").bind(&user.id).fetch_optional(&state.db).await?;
    let now = Instant::now();
    let stream = Stream {
        place,
        db: state.db.clone(),
        session: user.session,
        ready: Some(rev.unwrap_or(0)),
        heartbeat: every(HEARTBEAT),
        check: every(CHECK),
        end: now + LIFE,
        deaf_until: None,
        quiet_until: now,
    };
    let body = Body::from_stream(stream::unfold(stream, |mut stream| async move {
        stream.next().await.map(|piece| (Ok::<_, Infallible>(piece), stream))
    }));
    let headers = [
        (header::CONTENT_TYPE, "text/event-stream"),
        // `no-transform`: a proxy that compresses the stream would hold it back.
        (header::CACHE_CONTROL, "no-store, no-transform"),
        // For nginx, which otherwise collects an answer before it passes it on.
        (header::HeaderName::from_static("x-accel-buffering"), "no"),
    ];
    Ok((headers, body).into_response())
}

// ---------------------------------------------------------------- the connection that listens

/// The longest wait between two attempts to connect.
const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// After this long without a word, the connection has to prove that it still works.
const SILENCE: Duration = Duration::from_secs(60);
/// For a connection, and for that proof.
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 5 } else { 10 });

/// Says that changes come in, for as long as it exists: also when its task panics.
struct Listening(Live);

impl Listening {
    fn new(live: &Live) -> Listening {
        live.0.listening.send_replace(true);
        // Nobody knows what happened before this.
        live.all_changed();
        #[cfg(test)]
        live.test().begun.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Listening(live.clone())
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.0 .0.listening.send_replace(false);
    }
}

/// Listens for changes for ever, with one connection that no request can use. It starts again when that is lost, or fails in
/// any other way.
pub async fn listen(live: Live, db: PgPool) {
    let mut wait = Duration::ZERO;
    let mut well = true;
    loop {
        sleep(wait).await;
        // A task of its own, so that a panic ends only this attempt. The set ends it together with this function.
        let mut attempt = JoinSet::new();
        attempt.spawn(hear(live.clone(), db.clone()));
        let (worked, error) = match attempt.join_next().await {
            Some(Ok(ended)) => ended,
            Some(Err(e)) => (false, e.to_string()),
            None => (false, String::new()),
        };
        // At the first start this is still a hope.
        live.0.listening.send_replace(false);
        if worked || well {
            tracing::warn!(
                "the connection that hears of changes is lost or does not work ({error}). Until it does, clients see changes later"
            );
        }
        well = worked;
        wait = if worked { Duration::ZERO } else { (wait * 2).clamp(Duration::from_secs(1), LONGEST_WAIT) };
    }
}

/// Connects and passes on what comes, until the connection is lost. Says if it worked at first, and what went wrong.
async fn hear(live: Live, db: PgPool) -> (bool, String) {
    #[cfg(test)]
    if live.test().panics.try_update(std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst, |n| n.checked_sub(1)).is_ok()
    {
        panic!("for a test");
    }
    let echo = format!("margin_echo_{}", uuid::Uuid::new_v4().simple());
    let mut listener = match connect(&db, &echo).await {
        Ok(listener) => listener,
        Err(e) => return (false, e.to_string()),
    };
    if let Err(e) = prove(&live, &mut listener, &db, &echo).await {
        return (false, e);
    }
    let _listening = Listening::new(&live);
    tracing::debug!("the server hears of changes");
    loop {
        // Dropping `try_recv` in the middle loses nothing: it takes a message from its buffer only when all of it is there.
        let problem = match timeout(SILENCE, listener.try_recv()).await {
            Ok(Ok(Some(message))) => {
                live.changed(message.payload());
                continue;
            }
            Ok(Ok(None)) => "the connection ended".into(),
            Ok(Err(e)) => e.to_string(),
            Err(_) => match prove(&live, &mut listener, &db, &echo).await {
                Ok(()) => continue,
                Err(e) => e,
            },
        };
        return (true, problem);
    }
}

async fn connect(db: &PgPool, echo: &str) -> sqlx::Result<PgListener> {
    // A pool of its own with one connection: `PgListener` wants a pool.
    let options = PgPoolOptions::new().max_connections(1).acquire_timeout(PATIENCE);
    let mut listener = PgListener::connect_with(&options.connect_lazy_with((*db.connect_options()).clone())).await?;
    listener.eager_reconnect(false);
    timeout(PATIENCE, listener.listen_all([CHANNEL, echo])).await.map_err(|_| sqlx::Error::PoolTimedOut)??;
    Ok(listener)
}

/// Sends a message to itself and waits for it. It goes through another connection, as the real ones do: behind a pooler that
/// gives each transaction another connection, `LISTEN` works and nothing ever arrives.
async fn prove(live: &Live, listener: &mut PgListener, db: &PgPool, echo: &str) -> Result<(), String> {
    let until = Instant::now() + PATIENCE;
    #[cfg(test)]
    let echo = if live.test().deaf.load(std::sync::atomic::Ordering::SeqCst) { "margin_nobody" } else { echo };
    let sent = sqlx::query("SELECT pg_notify($1, '')").bind(echo).execute(db);
    timeout(PATIENCE, sent).await.map_err(|_| "the database does not answer")?.map_err(|e| e.to_string())?;
    loop {
        match tokio::time::timeout_at(until, listener.try_recv()).await {
            Ok(Ok(Some(message))) if message.channel() == echo => return Ok(()),
            Ok(Ok(Some(message))) => live.changed(message.payload()),
            Ok(Ok(None)) => return Err("the connection ended".into()),
            Ok(Err(e)) => return Err(e.to_string()),
            Err(_) => return Err("no notification arrives. A pooler such as PgBouncer in transaction mode does not pass them on".into()),
        }
    }
}
