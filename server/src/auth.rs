//! Who is asking: users, passwords, sessions and tokens. The handlers of the accounts are in accounts.rs.
//!
//! A sign-in makes a session. Its token is a long random text that the client sends as `Authorization: Bearer`. The
//! database has only the SHA-256 hash of a token, which is enough because the token has 256 random bits. Passwords are
//! hashed with argon2id. No password and no token ever goes to the log.
//!
//! An API token is a key that a user makes for a phone Shortcut or a script. It is not a session: only the routes with
//! `Access::UserOrToken` look at API tokens at all. For every other route it is a token that nobody knows. The same is true for
//! a route that needs a wider scope than the token has.

use crate::error::AppError;
use crate::{db, AppState};
use argon2::password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier};
use argon2::Argon2;
use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use chrono::{DateTime, Duration, Utc};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Instant;
use unicode_normalization::UnicodeNormalization;

/// The id of a user. It is a type of its own, so that a function that needs the user cannot get another id by mistake.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::Type)]
#[sqlx(transparent)]
pub struct UserId(String);

impl UserId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for UserId {
    fn from(id: &str) -> UserId {
        UserId(id.into())
    }
}

/// The user of a request. A handler gets it as an argument, and gives `id` to every query.
#[derive(Debug, Clone)]
pub struct User {
    pub id: UserId,
    pub email: String,
    pub name: String,
    pub role: String,
    /// The session of this request.
    pub session: String,
}

impl User {
    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }
}

/// The user of a request, who is an admin.
#[derive(Debug, Clone)]
pub struct Admin(pub User);

/// Who sent a request that an API token can make too. It says whose library it is, and has no session and no role. The
/// gates give a request either a `User` or a `Caller`, so a handler that takes a `User` never runs for an API token.
#[derive(Debug, Clone)]
pub struct Caller {
    pub id: UserId,
    /// The API token of this request. Nothing if the request has a session.
    pub api_token: Option<ApiToken>,
}

#[derive(Debug, Clone)]
pub struct ApiToken {
    pub id: String,
    pub name: String,
    pub scope: Scope,
}

/// What an API token opens. The user chooses it when the token is made, and it never changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scope {
    /// Saves links, and pages that the client sends, and nothing else.
    Add,
    /// The same, and reads the library.
    Read,
    /// Reads the library, and writes what organize.rs allows. It does not save links: whoever holds it reads text from strangers, and must
    /// be able to do as little as possible.
    Organize,
}

impl Scope {
    pub const ALL: [Scope; 3] = [Scope::Add, Scope::Read, Scope::Organize];

    /// The name in the database and in the API.
    pub fn id(self) -> &'static str {
        match self {
            Scope::Add => "add",
            Scope::Read => "read",
            Scope::Organize => "organize",
        }
    }

    pub fn from_id(id: &str) -> Option<Scope> {
        Scope::ALL.into_iter().find(|s| s.id() == id)
    }

    /// True if a token with this scope opens a route that needs `needed`.
    fn covers(self, needed: Scope) -> bool {
        match self {
            Scope::Add => needed == Scope::Add,
            Scope::Read => matches!(needed, Scope::Add | Scope::Read),
            Scope::Organize => matches!(needed, Scope::Read | Scope::Organize),
        }
    }
}

/// The gate for the routes of users. Without a session, the request ends here, before its body is read.
pub async fn require_user(State(state): State<AppState>, mut req: Request, next: Next) -> Result<Response, AppError> {
    let user = authenticate(&state, req.headers()).await?;
    req.extensions_mut().insert(user);
    Ok(next.run(req).await)
}

/// The gate for the routes of admins.
pub async fn require_admin(State(state): State<AppState>, mut req: Request, next: Next) -> Result<Response, AppError> {
    let user = authenticate(&state, req.headers()).await?;
    if !user.is_admin() {
        return Err(only_admins());
    }
    req.extensions_mut().insert(user);
    Ok(next.run(req).await)
}

/// The gate for the few routes that an API token with the scope `needed` opens too. Without one, every API token opens the route.
pub async fn require_user_or_token(
    State((state, needed)): State<(AppState, Option<Scope>)>,
    mut req: Request,
    next: Next,
) -> Result<Response, AppError> {
    let with_token = bearer(req.headers()).is_some_and(|t| t.starts_with(API_TOKEN_PREFIX));
    let found = if with_token {
        authenticate_api_token(&state, req.headers(), needed).await
    } else {
        authenticate(&state, req.headers()).await.map(|user| Caller { id: user.id, api_token: None })
    };
    let caller = found.inspect_err(|_| {
        // The apps ask for the library all the time, and a session that has ended is nothing to look into.
        if with_token || matches!(needed, None | Some(Scope::Add)) {
            tracing::warn!("refused on {} {}: {}", req.method(), req.uri().path(), shape(req.headers()));
        }
    })?;
    req.extensions_mut().insert(caller);
    Ok(next.run(req).await)
}

fn only_admins() -> AppError {
    AppError::forbidden("Only an administrator of this server can do this.")
}

impl<S: Send + Sync> FromRequestParts<S> for User {
    type Rejection = AppError;
    /// The gate has put the user in the request. A handler behind no gate gets no user.
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<User, AppError> {
        parts.extensions.get::<User>().cloned().ok_or_else(signed_out)
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Caller, AppError> {
        parts.extensions.get::<Caller>().cloned().ok_or_else(signed_out)
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Admin {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Admin, AppError> {
        let user = User::from_request_parts(parts, state).await?;
        if user.is_admin() {
            Ok(Admin(user))
        } else {
            Err(only_admins())
        }
    }
}

// ---------------------------------------------------------------- tokens

/// A new random token with 256 bits, as text.
pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the system gives random numbers");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// What an API token starts with. A session token never does: it has only the digits of a hexadecimal number.
pub const API_TOKEN_PREFIX: &str = "margin_";

pub fn new_api_token() -> String {
    format!("{API_TOKEN_PREFIX}{}", new_token())
}

pub fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// Compares two texts. The time does not depend on where they differ.
fn same_secret(a: &str, b: &str) -> bool {
    hash_token(a).iter().zip(hash_token(b)).fold(0, |diff, (x, y)| diff | (x ^ y)) == 0
}

// ---------------------------------------------------------------- sessions

/// A session ends when it is not used for this long.
pub const SESSION_DAYS: i64 = 90;
/// The time of the last use is not written for each request.
const TOUCH_MINUTES: i64 = 5;

pub fn signed_out() -> AppError {
    AppError::unauthorized("Your session has ended. Sign in again.")
}

/// What the header with the token looks like, for the log: a person who sets up a phone Shortcut cannot see what it sends.
/// Only lengths and yes or no. Never a part of the value: without the word `Bearer` every part of it is the token.
fn shape(headers: &HeaderMap) -> String {
    let Some(value) = headers.get(header::AUTHORIZATION) else {
        let near: Vec<&str> =
            headers.keys().map(|k| k.as_str()).filter(|k| k.contains("auth") || k.contains("bearer") || k.contains("token")).collect();
        return format!("no Authorization header (headers with a name like it: {})", near.len());
    };
    let bytes = value.as_bytes();
    let Ok(text) = std::str::from_utf8(bytes) else { return format!("Authorization of {} bytes that is not text", bytes.len()) };
    let (scheme, token) = text.trim().split_once(char::is_whitespace).unwrap_or((text.trim(), ""));
    let token = token.trim();
    format!(
        "Authorization of {} bytes, {} of them not ASCII, {} spaces; first word is bearer: {}, {} long; rest {} long, starts with the prefix: {}, spaces inside: {}; prefix somewhere: {}",
        bytes.len(),
        bytes.iter().filter(|b| !b.is_ascii()).count(),
        text.chars().filter(|c| c.is_whitespace()).count(),
        scheme.eq_ignore_ascii_case("bearer"),
        scheme.chars().count(),
        token.chars().count(),
        token.starts_with(API_TOKEN_PREFIX),
        token.chars().filter(|c| c.is_whitespace()).count(),
        text.to_ascii_lowercase().contains(API_TOKEN_PREFIX),
    )
}

/// The token of a request. This header is the only place where it can be. A person types this header by hand in a phone
/// Shortcut, and a paste there adds spaces: so the word can be `bearer` too, and spaces around the token do not count.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = std::str::from_utf8(headers.get(header::AUTHORIZATION)?.as_bytes()).ok()?;
    let (scheme, token) = value.trim().split_once(char::is_whitespace)?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

#[cfg(test)]
mod bearer_tests {
    use super::*;

    fn read(value: &[u8]) -> Option<String> {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, axum::http::HeaderValue::from_bytes(value).unwrap());
        bearer(&headers).map(str::to_string)
    }

    #[test]
    fn spaces_and_the_case_of_the_word_do_not_count() {
        for ok in ["Bearer abc", "bearer abc", "BEARER abc", "Bearer  abc", " Bearer abc ", "Bearer\tabc", "Bearer \u{a0}abc\u{a0}"] {
            assert_eq!(read(ok.as_bytes()).as_deref(), Some("abc"), "{ok:?}");
        }
        for wrong in ["Bearer", "Bearer ", "Bearerabc", "abc", "Basic abc", "Token abc", ""] {
            assert_eq!(read(wrong.as_bytes()), None, "{wrong:?}");
        }
        // A space inside is part of the token, and such a token is not found.
        assert_eq!(read(b"Bearer ab c").as_deref(), Some("ab c"));
        assert_eq!(read(&[b'B', 0xff]), None);
    }
}

/// The sessions that work at the time `$1`. In one place, so that a request and a stream that stays open agree.
macro_rules! good_sessions {
    () => {
        " FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.expires_at > $1 AND u.disabled_at IS NULL AND u.email IS NOT NULL"
    };
}

async fn authenticate(state: &AppState, headers: &HeaderMap) -> Result<User, AppError> {
    let token = bearer(headers).ok_or_else(signed_out)?;
    let now = db::now();
    let mut conn = state.db.acquire().await?;
    let row: Option<(String, DateTime<Utc>, UserId, String, String, String)> =
        sqlx::query_as(concat!("SELECT s.id, s.last_used_at, u.id, u.email, u.name, u.role", good_sessions!(), " AND s.token_hash = $2"))
            .bind(now)
            .bind(hash_token(token))
            .fetch_optional(&mut *conn)
            .await?;
    let (session, last_used, id, email, name, role) = row.ok_or_else(signed_out)?;
    if now - last_used > Duration::minutes(TOUCH_MINUTES) {
        sqlx::query("UPDATE sessions SET last_used_at = $1, expires_at = $2 WHERE id = $3")
            .bind(now)
            .bind(now + Duration::days(SESSION_DAYS))
            .bind(&session)
            .execute(&mut *conn)
            .await?;
        sqlx::query("UPDATE users SET last_active_at = $1 WHERE id = $2").bind(now).bind(&id).execute(&mut *conn).await?;
    }
    Ok(User { id, email, name, role, session })
}

/// If this session has not ended, for a request that is open for long.
pub async fn session_is_good(db: &sqlx::PgPool, user: &UserId, session: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(concat!("SELECT EXISTS (SELECT 1", good_sessions!(), " AND s.id = $2 AND s.user_id = $3)"))
        .bind(db::now())
        .bind(session)
        .bind(user)
        .fetch_one(db)
        .await
}

/// Finds the user of an API token, for the routes that a token with the scope `needed` opens. Every failure gives the same
/// answer, also a scope that is not enough: it must not show that the token is real.
async fn authenticate_api_token(state: &AppState, headers: &HeaderMap, needed: Option<Scope>) -> Result<Caller, AppError> {
    let bad_token = || match needed {
        // Only the prefix decides who gets this text, and everyone knows the prefix.
        None | Some(Scope::Add) => AppError::unauthorized("This API token does not work. Make a new one in Settings."),
        // As on every route that is closed to the token.
        Some(Scope::Read | Scope::Organize) => signed_out(),
    };
    let token = bearer(headers).ok_or_else(bad_token)?;
    let now = db::now();
    let mut conn = state.db.acquire().await?;
    type Row = (String, String, String, Option<DateTime<Utc>>, UserId);
    let row: Option<Row> = sqlx::query_as(
        "SELECT t.id, t.name, t.scope, t.last_used_at, u.id FROM api_tokens t JOIN users u ON u.id = t.user_id
         WHERE t.token_hash = $1 AND u.disabled_at IS NULL AND u.email IS NOT NULL",
    )
    .bind(hash_token(token))
    .fetch_optional(&mut *conn)
    .await?;
    let (token_id, name, scope, last_used, id) = row.ok_or_else(bad_token)?;
    let scope = Scope::from_id(&scope).filter(|s| needed.is_none_or(|needed| s.covers(needed))).ok_or_else(bad_token)?;
    if last_used.is_none_or(|t| now - t > Duration::minutes(TOUCH_MINUTES)) {
        sqlx::query("UPDATE api_tokens SET last_used_at = $1 WHERE id = $2 AND user_id = $3")
            .bind(now)
            .bind(&token_id)
            .bind(&id)
            .execute(&mut *conn)
            .await?;
        sqlx::query("UPDATE users SET last_active_at = $1 WHERE id = $2").bind(now).bind(&id).execute(&mut *conn).await?;
    }
    Ok(Caller { id, api_token: Some(ApiToken { id: token_id, name, scope }) })
}

/// Makes a session and returns its token. This is the only time that the token is known.
pub async fn start_session(conn: &mut PgConnection, user: &UserId, device: &str) -> sqlx::Result<String> {
    let token = new_token();
    let now = db::now();
    sqlx::query(
        "INSERT INTO sessions (id, user_id, token_hash, device, created_at, last_used_at, expires_at) VALUES ($1, $2, $3, $4, $5, $5, $6)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(user)
    .bind(hash_token(&token))
    .bind(device)
    .bind(now)
    .bind(now + Duration::days(SESSION_DAYS))
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE users SET last_active_at = $1 WHERE id = $2").bind(now).bind(user).execute(conn).await?;
    Ok(token)
}

/// Removes sessions, links and download tickets that are over. API tokens have no end, so they stay.
pub async fn prune(conn: &mut PgConnection) -> sqlx::Result<()> {
    let now = db::now();
    sqlx::query("DELETE FROM sessions WHERE expires_at <= $1").bind(now).execute(&mut *conn).await?;
    sqlx::query("DELETE FROM account_links WHERE expires_at <= $1").bind(now).execute(&mut *conn).await?;
    sqlx::query("DELETE FROM export_tickets WHERE expires_at <= $1").bind(now).execute(conn).await?;
    Ok(())
}

// ---------------------------------------------------------------- passwords

pub const MIN_PASSWORD: usize = 10;
/// A longer password is not a password. The limit keeps the work small.
const MAX_PASSWORD: usize = 1000;

/// The same password can be typed as different characters on different systems, for example with an accent.
fn password_bytes(password: &str) -> Vec<u8> {
    password.nfc().collect::<String>().into_bytes()
}

pub fn check_new_password(password: &str) -> Result<(), AppError> {
    let n = password.chars().count();
    if n < MIN_PASSWORD {
        return Err(AppError::bad_request(format!("The password must have {MIN_PASSWORD} characters or more.")));
    }
    if n > MAX_PASSWORD {
        return Err(AppError::bad_request(format!("The password can have at most {MAX_PASSWORD} characters.")));
    }
    Ok(())
}

/// A new password with 100 random bits, in groups so that a person can type it. It has no i, l, o or u.
pub fn random_password() -> String {
    const LETTERS: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
    let mut bytes = [0u8; 20];
    getrandom::fill(&mut bytes).expect("the system gives random numbers");
    let groups: Vec<String> = bytes.chunks(5).map(|g| g.iter().map(|b| LETTERS[(b % 32) as usize] as char).collect()).collect();
    groups.join("-")
}

/// argon2id with the parameters that OWASP recommends, which are also the default of the library: 19 MiB, 2 passes.
fn hash_now(password: &[u8]) -> String {
    let hash: PasswordHash = Argon2::default().hash_password(password).expect("the parameters of argon2 are valid");
    hash.to_string()
}

/// A hash that no password matches. A sign-in with an unknown email address takes as long as one with a known address.
static NOBODY: LazyLock<String> = LazyLock::new(|| hash_now(new_token().as_bytes()));

/// What the server keeps in memory for accounts.
pub struct Auth {
    limits: Mutex<HashMap<String, (u32, Instant)>>,
    /// Each hash takes 19 MiB, so only a few run at the same time.
    hashing: tokio::sync::Semaphore,
    setup_token: String,
    /// The setup token is not from the settings. The server made it, and shows it in its log.
    generated: bool,
    /// The address of the client is in the `X-Forwarded-For` header of the reverse proxy.
    trust_proxy: bool,
}

impl Auth {
    pub fn new(setup_token: Option<String>, trust_proxy: bool) -> Auth {
        LazyLock::force(&NOBODY);
        let generated = setup_token.is_none();
        Auth {
            limits: Default::default(),
            hashing: tokio::sync::Semaphore::new(4),
            setup_token: setup_token.unwrap_or_else(new_token),
            generated,
            trust_proxy,
        }
    }

    pub fn is_setup_token(&self, token: &str) -> bool {
        same_secret(token, &self.setup_token)
    }

    /// Tells the person who runs the server how to make the first account.
    pub fn announce_setup(&self) {
        if self.generated {
            tracing::warn!(
                "This server has no users yet. Open it in the app or a browser and make the first account with this setup token: {}",
                self.setup_token
            );
        } else {
            tracing::warn!("This server has no users yet. Open it in the app or a browser and make the first account with the token from MARGIN_SETUP_TOKEN.");
            if self.setup_token.chars().count() < 16 {
                tracing::warn!("The setup token is short, so that others could guess it. Make a long random one, for example with: openssl rand -hex 32");
            }
        }
    }

    // Hashing takes a lot of CPU time, so it runs off the async threads.
    async fn hashing<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> Result<T, AppError> {
        let _permit = self.hashing.acquire().await.expect("the semaphore stays open");
        Ok(tokio::task::spawn_blocking(work).await.map_err(|e| anyhow::anyhow!("the password hashing failed: {e}"))?)
    }

    pub async fn hash_password(&self, password: &str) -> Result<String, AppError> {
        let password = password_bytes(password);
        self.hashing(move || hash_now(&password)).await
    }

    /// Checks a password. Without a hash the answer is no, after the same time.
    pub async fn verify_password(&self, password: &str, hash: Option<String>) -> Result<bool, AppError> {
        if password.chars().count() > MAX_PASSWORD {
            return Ok(false);
        }
        let password = password_bytes(password);
        let known = hash.is_some();
        let same = self
            .hashing(move || {
                let hash = hash.as_deref().unwrap_or(&NOBODY);
                PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(&password, &h).is_ok())
            })
            .await?;
        Ok(same && known)
    }

    // ------------------------------------------------------------ limits

    /// Also after a panic under the lock: it must not stop every later sign-in.
    fn limits(&self) -> MutexGuard<'_, HashMap<String, (u32, Instant)>> {
        self.limits.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts an attempt, and refuses it if there were too many.
    pub fn attempt(&self, limit: &Limit, who: &str) -> Result<(), AppError> {
        let now = Instant::now();
        let mut limits = self.limits();
        if limits.len() > 10_000 {
            limits.retain(|_, (_, until)| *until > now);
        }
        let (count, until) = limits.entry(limit.key(who)).or_insert((0, now + limit.window));
        if *until <= now {
            (*count, *until) = (0, now + limit.window);
        }
        if *count >= limit.max {
            let minutes = (*until - now).as_secs().div_ceil(60).max(1);
            let unit = if minutes == 1 { "minute" } else { "minutes" };
            return Err(AppError(StatusCode::TOO_MANY_REQUESTS, format!("{} Try again in {minutes} {unit}.", limit.text)));
        }
        *count += 1;
        Ok(())
    }

    /// Takes one attempt back, because it was good.
    pub fn good_attempt(&self, limit: &Limit, who: &str) {
        if let Some((count, _)) = self.limits().get_mut(&limit.key(who)) {
            *count = count.saturating_sub(1);
        }
    }

    /// Forgets the attempts of an account after a good one.
    pub fn forget_attempts(&self, limit: &Limit, who: &str) {
        self.limits().remove(&limit.key(who));
    }

    /// The address that limits count for. One client can have a whole IPv6 network of 64 bits.
    fn client(&self, headers: &HeaderMap, peer: Option<IpAddr>) -> String {
        // A proxy adds the address it sees at the end. What comes before it is from the client, who can write anything.
        let forwarded = || headers.get_all("x-forwarded-for").iter().next_back()?.to_str().ok()?.rsplit(',').next()?.trim().parse().ok();
        let ip: Option<IpAddr> = if self.trust_proxy { forwarded().or(peer) } else { peer };
        match ip.map(|ip| ip.to_canonical()) {
            Some(IpAddr::V4(ip)) => ip.to_string(),
            Some(IpAddr::V6(ip)) => {
                let s = ip.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
            None => "unknown".into(),
        }
    }
}

/// How many attempts are allowed in a window of time. The counts are in memory: a restart forgets them.
pub struct Limit {
    name: &'static str,
    pub max: u32,
    window: std::time::Duration,
    /// How the refusal begins.
    text: &'static str,
}

impl Limit {
    const fn new(name: &'static str, max: u32, minutes: u64) -> Limit {
        Limit { name, max, window: std::time::Duration::from_secs(minutes * 60), text: "There were too many attempts." }
    }

    const fn saying(self, text: &'static str) -> Limit {
        Limit { text, ..self }
    }

    fn key(&self, who: &str) -> String {
        format!("{} {who}", self.name)
    }
}

/// Failed sign-ins for one email address, whether it has an account or not.
pub const SIGN_IN_ACCOUNT: Limit = Limit::new("sign-in account", 10, 15);
/// Failed sign-ins from one address. A family can share one, and so can all clients of a Docker network.
pub const SIGN_IN_CLIENT: Limit = Limit::new("sign-in client", 50, 15);
/// Wrong setup tokens.
pub const SETUP: Limit = Limit::new("setup", 10, 15);
/// Uses of an invitation or a reset link that failed.
pub const LINKS: Limit = Limit::new("links", 30, 15);
/// Public links that did not work. Only those count, and a link that works is never refused (`shares::read`).
pub const SHARED: Limit = Limit::new("shared links", 30, 15);
/// New accounts through open registration, also those that failed.
pub const REGISTER: Limit = Limit::new("register", 10, 60);
/// Wrong passwords of a user who is signed in, for a new password or to delete the account.
pub const OWN_PASSWORD: Limit = Limit::new("own password", 10, 15);
/// Saves with one API token, also those that were refused. It keeps a token that was stolen from filling the library.
pub const TOKEN_SAVES: Limit = Limit::new("token saves", 120, 15);
/// Pages that one API token sends as HTML, also those that were refused. Each one counts for `TOKEN_SAVES` too. It has fewer, because
/// whoever holds the token chooses all of the content.
pub const TOKEN_PAGES: Limit = Limit::new("token pages", 30, 15).saying("An API token can send at most 30 pages in 15 minutes.");
/// Writes with one `organize` token, also those that were refused. Each one can make a search entry again, so a job that goes wrong must
/// not go on without an end.
pub const TOKEN_ORGANIZE: Limit = Limit::new("token organize", 600, 15);
/// The same writes of all tokens of a user. The time is shorter than a day, so that a job that starts at the same time each night never
/// meets what is left of the night before.
pub const ORGANIZE_DAY: Limit =
    Limit::new("organize day", 3000, 20 * 60).saying("API tokens can organize at most 3,000 times in 20 hours.");

/// The address of the client, for the limits.
pub struct Client(pub String);

impl FromRequestParts<AppState> for Client {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Client, Self::Rejection> {
        let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
        Ok(Client(state.auth.client(&parts.headers, peer)))
    }
}

pub type SharedAuth = Arc<Auth>;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn passwords() {
        let auth = Auth::new(None, false);
        let hash = auth.hash_password("zoe\u{308} and more").await.unwrap();
        assert!(hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{hash}");
        // The same text, with the accent written in the other way.
        assert!(auth.verify_password("zo\u{eb} and more", Some(hash.clone())).await.unwrap());
        assert!(!auth.verify_password("zoe and more", Some(hash.clone())).await.unwrap());
        assert!(!auth.verify_password("", Some(hash.clone())).await.unwrap());
        assert!(!auth.verify_password("anything", None).await.unwrap());
        assert!(!auth.verify_password("anything", Some("not a hash".into())).await.unwrap());
        assert_ne!(hash, auth.hash_password("zoe\u{308} and more").await.unwrap());
        assert!(check_new_password("123456789").is_err());
        assert!(check_new_password("ééééé éééé").is_ok());
        assert!(check_new_password(&"x".repeat(1001)).is_err());
        let random = random_password();
        assert!(random.len() == 23 && check_new_password(&random).is_ok() && random != random_password());
    }

    #[test]
    fn what_a_scope_opens() {
        use Scope::{Add, Read};
        assert_eq!((Scope::from_id("add"), Scope::from_id("read")), (Some(Add), Some(Read)));
        // The gate refuses a token with a scope that it does not know.
        for id in ["", "ADD", "Read", " read", "write", "admin", "add,read"] {
            assert_eq!(Scope::from_id(id), None, "{id}");
        }
        assert!(Scope::ALL.iter().all(|s| Scope::from_id(s.id()) == Some(*s)));
        assert_eq!([(Add, Add), (Read, Add), (Read, Read), (Add, Read)].map(|(has, needed)| has.covers(needed)), [true, true, true, false]);
    }

    #[test]
    fn tokens_and_secrets() {
        let (a, b) = (new_token(), new_token());
        assert!(a.len() == 64 && a != b);
        assert!(same_secret(&a, &a.clone()));
        assert!(!same_secret(&a, &b) && !same_secret(&a, "") && !same_secret(&a, &a[..63]));
        let auth = Auth::new(Some("from the settings".into()), false);
        assert!(auth.is_setup_token("from the settings") && !auth.is_setup_token("") && !auth.generated);
        let auth = Auth::new(None, false);
        assert!(auth.generated && !auth.is_setup_token("") && auth.setup_token.len() == 64);
    }

    #[test]
    fn limits_count_and_end() {
        let auth = Auth::new(None, false);
        let limit = Limit::new("test", 2, 15);
        assert!(auth.attempt(&limit, "a").is_ok());
        assert!(auth.attempt(&limit, "a").is_ok());
        let e = auth.attempt(&limit, "a").unwrap_err();
        assert_eq!((e.0, e.1.as_str()), (StatusCode::TOO_MANY_REQUESTS, "There were too many attempts. Try again in 15 minutes."));
        assert!(auth.attempt(&limit, "b").is_ok());
        auth.good_attempt(&limit, "a");
        assert!(auth.attempt(&limit, "a").is_ok());
        assert!(auth.attempt(&limit, "a").is_err());
        auth.forget_attempts(&limit, "a");
        assert!(auth.attempt(&limit, "a").is_ok());
        let short = Limit { window: std::time::Duration::ZERO, ..Limit::new("short", 1, 0) };
        assert!((0..5).all(|_| auth.attempt(&short, "a").is_ok()));
    }

    #[test]
    fn the_address_of_a_client() {
        let peer = |s: &str| Some(s.parse().unwrap());
        let mut headers = HeaderMap::new();
        headers.append("x-forwarded-for", "9.9.9.9".parse().unwrap());
        headers.append("x-forwarded-for", "8.8.8.8, 7.7.7.7".parse().unwrap());
        // Without a proxy the header is only something that a client says.
        assert_eq!(Auth::new(None, false).client(&headers, peer("1.2.3.4")), "1.2.3.4");
        let behind = Auth::new(None, true);
        assert_eq!(behind.client(&headers, peer("1.2.3.4")), "7.7.7.7");
        assert_eq!(behind.client(&HeaderMap::new(), peer("::ffff:1.2.3.4")), "1.2.3.4");
        assert_eq!(behind.client(&HeaderMap::new(), peer("2001:db8:1:2:3::4")), "2001:db8:1:2::/64");
        assert_eq!(behind.client(&HeaderMap::new(), None), "unknown");
    }
}
