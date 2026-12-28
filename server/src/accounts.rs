//! The handlers for accounts: setup, sign-in, the user's own account, and the work of an admin. The routes are in
//! api.rs. Passwords, sessions and limits are in auth.rs.
//!
//! An admin manages accounts. No handler here gives an admin anything from the library of another user, only how many
//! documents there are and how much space the files take.

use crate::auth::{self, Admin, Caller, Client, Scope, User, UserId};
use crate::db::{self, Lock, ServerLock};
use crate::error::{ApiResult, AppError};
use crate::AppState;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap};
use axum::response::IntoResponse;
use axum::Json;
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};

const INVITE_DAYS: i64 = 7;
const RESET_HOURS: i64 = 24;
/// The most API tokens that a user can have.
const MAX_TOKENS: i64 = 20;

// ---------------------------------------------------------------- checks

/// An email address as it is stored: no spaces around it, in lower case.
fn normal_email(email: &str) -> String {
    db::clean(email).trim().to_lowercase()
}

/// Checks the form of a new email address. Only a message to the address could say if it is real.
fn new_email(email: &str) -> Result<String, AppError> {
    let email = normal_email(email);
    let good = email.split_once('@').is_some_and(|(name, host)| !name.is_empty() && !host.is_empty() && !host.contains('@'));
    if !good || email.chars().count() > 254 || email.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(AppError::bad_request("This is not a valid email address."));
    }
    Ok(email)
}

fn new_name(name: &str) -> Result<String, AppError> {
    let name = db::clean(name).trim().to_string();
    if name.is_empty() {
        return Err(AppError::bad_request("Type a name."));
    }
    if name.chars().count() > 100 {
        return Err(AppError::bad_request("The name can have at most 100 characters."));
    }
    Ok(name)
}

fn new_role(role: &str) -> Result<&str, AppError> {
    if matches!(role, "admin" | "member") {
        Ok(role)
    } else {
        Err(AppError::bad_request("The role must be admin or member."))
    }
}

/// What the user sees in the list of devices: the name that the client gives, or else its user agent.
fn device_name(given: Option<&str>, headers: &HeaderMap) -> String {
    let agent = || headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok());
    let name = given.filter(|d| !d.trim().is_empty()).or_else(agent).unwrap_or("Unknown device");
    db::clean(name).trim().chars().take(120).collect()
}

/// The answer to everything that signs a user in.
async fn signed_in(conn: &mut PgConnection, user: &UserId, device: &str) -> sqlx::Result<Value> {
    let token = auth::start_session(&mut *conn, user, device).await?;
    let (email, name, role): (String, String, String) =
        sqlx::query_as("SELECT email, name, role FROM users WHERE id = $1").bind(user).fetch_one(conn).await?;
    Ok(json!({ "token": token, "user": { "id": user.as_str(), "email": email, "name": name, "role": role } }))
}

/// True while nobody has made the first account.
pub async fn setup_required(pool: &PgPool) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE email IS NULL)").fetch_one(pool).await
}

fn setup_first() -> AppError {
    AppError::bad_request("This server is not set up yet.")
}

/// Open registration, as an admin set it, or else as `MARGIN_OPEN_REGISTRATION` says.
async fn registration_open(state: &AppState) -> sqlx::Result<bool> {
    let value: Option<Value> =
        sqlx::query_scalar("SELECT value FROM settings WHERE key = 'registration_open'").fetch_optional(&state.db).await?;
    Ok(value.and_then(|v| v.as_bool()).unwrap_or(state.open_registration))
}

/// True if there is an active admin besides this user. Hold `ServerLock::Accounts` until the change is done.
async fn another_admin(conn: &mut PgConnection, user: &UserId) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM users WHERE id != $1 AND role = 'admin' AND disabled_at IS NULL AND email IS NOT NULL)",
    )
    .bind(user)
    .fetch_one(conn)
    .await
}

/// Adds a user with the first data of a library. The address is taken if this gives a unique violation.
async fn add_user(tx: &mut PgConnection, email: &str, name: &str, password_hash: &str, role: &str) -> ApiResult<UserId> {
    let id = UserId::from(uuid::Uuid::new_v4().to_string().as_str());
    let done = sqlx::query("INSERT INTO users (id, email, name, password_hash, role, created_at) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (email) DO NOTHING")
        .bind(&id)
        .bind(email)
        .bind(name)
        .bind(password_hash)
        .bind(role)
        .bind(db::now())
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        // Without email messages there is no way to answer the same as for a new address. The limits keep this from
        // being a fast way to look for accounts.
        return Err(AppError::bad_request("Margin could not make an account with this email address. If you have an account, sign in."));
    }
    db::seed_views(tx, &id).await?;
    Ok(id)
}

// ---------------------------------------------------------------- without a session

pub async fn status(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let setup = setup_required(&state.db).await?;
    Ok(Json(json!({
        "name": "margin-server",
        "version": env!("CARGO_PKG_VERSION"),
        "setup_required": setup,
        "registration_open": !setup && registration_open(&state).await?,
    })))
}

#[derive(Deserialize)]
pub struct SetupBody {
    setup_token: String,
    email: String,
    name: String,
    password: String,
    device: Option<String>,
}

/// Makes the first account, an admin. It takes over the owner that the database has from the start, with all that
/// the owner has already. After that there is no owner without an email address, so this can never work again.
pub async fn setup(
    State(state): State<AppState>,
    client: Client,
    headers: HeaderMap,
    Json(body): Json<SetupBody>,
) -> ApiResult<Json<Value>> {
    let done = || AppError::bad_request("This server is set up already. Sign in.");
    if !setup_required(&state.db).await? {
        return Err(done());
    }
    state.auth.attempt(&auth::SETUP, &client.0)?;
    if !state.auth.is_setup_token(body.setup_token.trim()) {
        return Err(AppError::bad_request("The setup token is not correct."));
    }
    state.auth.good_attempt(&auth::SETUP, &client.0);
    let (email, name) = (new_email(&body.email)?, new_name(&body.name)?);
    auth::check_new_password(&body.password)?;
    let hash = state.auth.hash_password(&body.password).await?;

    let mut tx = state.db.begin().await?;
    db::lock_server(&mut tx, ServerLock::Accounts).await?;
    let owner: Option<UserId> = sqlx::query_scalar(
        "UPDATE users SET email = $1, name = $2, password_hash = $3, role = 'admin', created_at = $4 WHERE email IS NULL RETURNING id",
    )
    .bind(&email)
    .bind(&name)
    .bind(&hash)
    .bind(db::now())
    .fetch_optional(&mut *tx)
    .await?;
    let owner = owner.ok_or_else(done)?;
    let answer = signed_in(&mut tx, &owner, &device_name(body.device.as_deref(), &headers)).await?;
    tx.commit().await?;
    tracing::info!("the server is set up");
    Ok(Json(answer))
}

#[derive(Deserialize)]
pub struct SignInBody {
    email: String,
    password: String,
    device: Option<String>,
}

pub async fn sign_in(
    State(state): State<AppState>,
    client: Client,
    headers: HeaderMap,
    Json(body): Json<SignInBody>,
) -> ApiResult<Json<Value>> {
    // The same answer for an address without an account and for a wrong password.
    let wrong = || AppError::unauthorized("The email address or the password is not correct.");
    let email = normal_email(&body.email);
    if email.chars().count() > 254 {
        return Err(wrong());
    }
    state.auth.attempt(&auth::SIGN_IN_CLIENT, &client.0)?;
    state.auth.attempt(&auth::SIGN_IN_ACCOUNT, &email)?;
    let user: Option<(UserId, String, Option<DateTime<Utc>>)> =
        sqlx::query_as("SELECT id, password_hash, disabled_at FROM users WHERE email = $1").bind(&email).fetch_optional(&state.db).await?;
    let hash = user.as_ref().map(|(_, hash, _)| hash.clone());
    let good = state.auth.verify_password(&body.password, hash).await?;
    let Some((id, hash, disabled_at)) = user.filter(|_| good) else {
        tracing::warn!("a sign-in from {} failed", client.0);
        return Err(wrong());
    };
    state.auth.good_attempt(&auth::SIGN_IN_CLIENT, &client.0);
    state.auth.forget_attempts(&auth::SIGN_IN_ACCOUNT, &email);
    // Only someone who knows the password gets this answer.
    let disabled = || AppError::forbidden("This account is turned off. Ask the administrator of the server.");
    if disabled_at.is_some() {
        return Err(disabled());
    }
    let mut tx = state.db.begin().await?;
    // The password can change while it is being checked. Then the old one must not give a new session.
    let same: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM users WHERE id = $1 AND password_hash = $2 AND disabled_at IS NULL FOR SHARE")
            .bind(&id)
            .bind(&hash)
            .fetch_optional(&mut *tx)
            .await?;
    if same.is_none() {
        return Err(wrong());
    }
    let answer = signed_in(&mut tx, &id, &device_name(body.device.as_deref(), &headers)).await?;
    tx.commit().await?;
    Ok(Json(answer))
}

#[derive(Deserialize)]
pub struct RegisterBody {
    email: String,
    name: String,
    password: String,
    device: Option<String>,
}

/// Makes an account without an invitation, if the server allows it.
pub async fn register(
    State(state): State<AppState>,
    client: Client,
    headers: HeaderMap,
    Json(body): Json<RegisterBody>,
) -> ApiResult<Json<Value>> {
    if setup_required(&state.db).await? {
        return Err(setup_first());
    }
    if !registration_open(&state).await? {
        return Err(AppError::forbidden(
            "This server does not let people make an account themselves. Ask its administrator for an invitation.",
        ));
    }
    let (email, name) = (new_email(&body.email)?, new_name(&body.name)?);
    auth::check_new_password(&body.password)?;
    state.auth.attempt(&auth::REGISTER, &client.0)?;
    let hash = state.auth.hash_password(&body.password).await?;
    let mut tx = state.db.begin().await?;
    let id = add_user(&mut tx, &email, &name, &hash, "member").await?;
    let answer = signed_in(&mut tx, &id, &device_name(body.device.as_deref(), &headers)).await?;
    tx.commit().await?;
    Ok(Json(answer))
}

#[derive(sqlx::FromRow)]
struct Link {
    id: String,
    kind: String,
    /// The address that the admin gave with the invitation, or the address of the user who gets a new password.
    email: Option<String>,
    role: Option<String>,
    user_id: Option<UserId>,
    /// The name of the user, or of the admin who sent the invitation.
    name: String,
}

/// Finds a link by its token, and locks it until the transaction ends, so that it works only once.
async fn find_link(tx: &mut PgConnection, token: &str, kind: Option<&str>) -> ApiResult<Link> {
    let link: Option<Link> = sqlx::query_as(
        "SELECT l.id, l.kind, coalesce(u.email, l.email) AS email, l.role, l.user_id, coalesce(u.name, a.name) AS name
         FROM account_links l JOIN users a ON a.id = l.created_by LEFT JOIN users u ON u.id = l.user_id
         WHERE l.token_hash = $1 AND l.expires_at > $2 AND ($3::text IS NULL OR l.kind = $3) AND u.disabled_at IS NULL
         FOR UPDATE OF l",
    )
    .bind(auth::hash_token(token.trim()))
    .bind(db::now())
    .bind(kind)
    .fetch_optional(tx)
    .await?;
    link.ok_or_else(|| AppError::bad_request("This link does not work any more. It was used, removed or is too old. Ask for a new one."))
}

#[derive(Deserialize)]
pub struct LinkBody {
    token: String,
}

/// What a link is for, so that the UI can show the right screen. The token is in the body, not in the address, which
/// proxies write to their logs.
pub async fn read_link(State(state): State<AppState>, client: Client, Json(body): Json<LinkBody>) -> ApiResult<Json<Value>> {
    state.auth.attempt(&auth::LINKS, &client.0)?;
    let link = find_link(&mut *state.db.begin().await?, &body.token, None).await?;
    state.auth.good_attempt(&auth::LINKS, &client.0);
    Ok(Json(json!({ "kind": link.kind, "email": link.email, "name": link.name })))
}

#[derive(Deserialize)]
pub struct AcceptBody {
    token: String,
    email: String,
    name: String,
    password: String,
    device: Option<String>,
}

pub async fn accept_invite(
    State(state): State<AppState>,
    client: Client,
    headers: HeaderMap,
    Json(body): Json<AcceptBody>,
) -> ApiResult<Json<Value>> {
    state.auth.attempt(&auth::LINKS, &client.0)?;
    // First without a lock: nobody should make the server hash passwords without a link that works.
    find_link(&mut *state.db.begin().await?, &body.token, Some("invite")).await?;
    let (email, name) = (new_email(&body.email)?, new_name(&body.name)?);
    auth::check_new_password(&body.password)?;
    let hash = state.auth.hash_password(&body.password).await?;
    let mut tx = state.db.begin().await?;
    let link = find_link(&mut tx, &body.token, Some("invite")).await?;
    if link.email.as_ref().is_some_and(|e| *e != email) {
        return Err(AppError::bad_request("This invitation is for a different email address."));
    }
    let id = add_user(&mut tx, &email, &name, &hash, link.role.as_deref().unwrap_or("member")).await?;
    sqlx::query("DELETE FROM account_links WHERE id = $1").bind(&link.id).execute(&mut *tx).await?;
    let answer = signed_in(&mut tx, &id, &device_name(body.device.as_deref(), &headers)).await?;
    tx.commit().await?;
    state.auth.good_attempt(&auth::LINKS, &client.0);
    Ok(Json(answer))
}

#[derive(Deserialize)]
pub struct ResetBody {
    token: String,
    password: String,
    device: Option<String>,
}

/// Sets a new password with a link from an admin. All sessions of the user end, and a new one starts.
pub async fn reset_password(
    State(state): State<AppState>,
    client: Client,
    headers: HeaderMap,
    Json(body): Json<ResetBody>,
) -> ApiResult<Json<Value>> {
    state.auth.attempt(&auth::LINKS, &client.0)?;
    find_link(&mut *state.db.begin().await?, &body.token, Some("reset")).await?;
    auth::check_new_password(&body.password)?;
    let hash = state.auth.hash_password(&body.password).await?;
    let mut tx = state.db.begin().await?;
    let link = find_link(&mut tx, &body.token, Some("reset")).await?;
    let id = link.user_id.ok_or_else(AppError::not_found)?;
    set_password(&mut tx, &id, &hash, None).await?;
    let answer = signed_in(&mut tx, &id, &device_name(body.device.as_deref(), &headers)).await?;
    tx.commit().await?;
    state.live.recheck(&id);
    state.auth.good_attempt(&auth::LINKS, &client.0);
    if let Some(email) = link.email {
        state.auth.forget_attempts(&auth::SIGN_IN_ACCOUNT, &email);
    }
    Ok(Json(answer))
}

/// Changes a password. The other sessions of the user end, and so do reset links that were not used. So do the
/// API tokens that can read, also those that organize: who changes a password because somebody else may have it must not leave a key to the library. The
/// tokens that only add stay, because they show nothing and a phone Shortcut must go on.
async fn set_password(tx: &mut PgConnection, user: &UserId, hash: &str, keep_session: Option<&str>) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2").bind(hash).bind(user).execute(&mut *tx).await?;
    end_sessions(tx, user, keep_session).await?;
    // After the change of the user above, for which `create_token` waits.
    sqlx::query("DELETE FROM api_tokens WHERE user_id = $1 AND scope != 'add'").bind(user).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM account_links WHERE user_id = $1").bind(user).execute(tx).await?;
    Ok(())
}

async fn end_sessions(conn: &mut PgConnection, user: &UserId, keep: Option<&str>) -> sqlx::Result<u64> {
    let done = sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND ($2::text IS NULL OR id != $2)")
        .bind(user)
        .bind(keep)
        .execute(&mut *conn)
        .await?;
    delete_tickets(conn, user).await?;
    Ok(done.rows_affected())
}

/// Deletes the tickets for downloads, which open a file without a session. A ticket does not say which session made it, so
/// all of them go. This comes after the sessions, in the same transaction: see `exports::create`.
async fn delete_tickets(conn: &mut PgConnection, user: &UserId) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM export_tickets WHERE user_id = $1").bind(user).execute(conn).await?;
    Ok(())
}

// ---------------------------------------------------------------- the user's own account

pub async fn sign_out(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let mut tx = state.db.begin().await?;
    sqlx::query("DELETE FROM sessions WHERE id = $1 AND user_id = $2").bind(&user.session).bind(&user.id).execute(&mut *tx).await?;
    delete_tickets(&mut tx, &user.id).await?;
    tx.commit().await?;
    state.live.recheck(&user.id);
    Ok(Json(json!({ "ok": true })))
}

fn me_json(user: &User) -> Value {
    json!({ "id": user.id.as_str(), "email": user.email, "name": user.name, "role": user.role })
}

pub async fn me(user: User) -> Json<Value> {
    Json(me_json(&user))
}

#[derive(Deserialize)]
pub struct MeBody {
    name: String,
}

pub async fn update_me(State(state): State<AppState>, mut user: User, Json(body): Json<MeBody>) -> ApiResult<Json<Value>> {
    user.name = new_name(&body.name)?;
    sqlx::query("UPDATE users SET name = $1 WHERE id = $2").bind(&user.name).bind(&user.id).execute(&state.db).await?;
    Ok(Json(me_json(&user)))
}

/// Checks the password of a user who is signed in. The answer is 400, not 401: the session is still good.
async fn check_own_password(state: &AppState, user: &User, password: &str) -> ApiResult<()> {
    state.auth.attempt(&auth::OWN_PASSWORD, user.id.as_str())?;
    let hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1").bind(&user.id).fetch_one(&state.db).await?;
    if !state.auth.verify_password(password, hash).await? {
        return Err(AppError::bad_request("The current password is not correct."));
    }
    state.auth.forget_attempts(&auth::OWN_PASSWORD, user.id.as_str());
    Ok(())
}

#[derive(Deserialize)]
pub struct PasswordBody {
    current_password: String,
    new_password: String,
}

pub async fn change_password(State(state): State<AppState>, user: User, Json(body): Json<PasswordBody>) -> ApiResult<Json<Value>> {
    auth::check_new_password(&body.new_password)?;
    check_own_password(&state, &user, &body.current_password).await?;
    let hash = state.auth.hash_password(&body.new_password).await?;
    let mut tx = state.db.begin().await?;
    set_password(&mut tx, &user.id, &hash, Some(&user.session)).await?;
    tx.commit().await?;
    state.live.recheck(&user.id);
    Ok(Json(json!({ "ok": true })))
}

pub async fn list_sessions(State(state): State<AppState>, user: User) -> ApiResult<Json<Vec<Value>>> {
    let rows: Vec<(String, String, DateTime<Utc>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT id, device, created_at, last_used_at FROM sessions WHERE user_id = $1 AND expires_at > $2 ORDER BY last_used_at DESC, id",
    )
    .bind(&user.id)
    .bind(db::now())
    .fetch_all(&state.db)
    .await?;
    let row = |(id, device, created, used): (String, String, DateTime<Utc>, DateTime<Utc>)| json!({ "current": id == user.session, "id": id, "device": device, "created_at": db::ts(created), "last_used_at": db::ts(used) });
    Ok(Json(rows.into_iter().map(row).collect()))
}

pub async fn end_session(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let mut tx = state.db.begin().await?;
    let done = sqlx::query("DELETE FROM sessions WHERE id = $1 AND user_id = $2").bind(&id).bind(&user.id).execute(&mut *tx).await?;
    if done.rows_affected() == 0 {
        return Err(AppError::not_found());
    }
    delete_tickets(&mut tx, &user.id).await?;
    tx.commit().await?;
    state.live.recheck(&user.id);
    Ok(Json(json!({ "ok": true })))
}

pub async fn end_other_sessions(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let mut tx = state.db.begin().await?;
    let ended = end_sessions(&mut tx, &user.id, Some(&user.session)).await?;
    tx.commit().await?;
    state.live.recheck(&user.id);
    Ok(Json(json!({ "ended": ended })))
}

#[derive(Deserialize)]
pub struct DeleteMeBody {
    password: String,
}

pub async fn delete_me(State(state): State<AppState>, user: User, Json(body): Json<DeleteMeBody>) -> ApiResult<Json<Value>> {
    check_own_password(&state, &user, &body.password).await?;
    remove_user(&state, &user.id).await?;
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------- API tokens

/// The API tokens of the user, without the tokens themselves: nobody can see those again.
pub async fn list_tokens(State(state): State<AppState>, user: User) -> ApiResult<Json<Vec<Value>>> {
    type Row = (String, String, String, String, DateTime<Utc>, Option<DateTime<Utc>>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, name, scope, hint, created_at, last_used_at FROM api_tokens WHERE user_id = $1 ORDER BY created_at DESC, id",
    )
    .bind(&user.id)
    .fetch_all(&state.db)
    .await?;
    let row = |(id, name, scope, hint, created, used): Row| -> Value {
        json!({ "id": id, "name": name, "scope": scope, "hint": hint, "created_at": db::ts(created), "last_used_at": used.map(db::ts) })
    };
    Ok(Json(rows.into_iter().map(row).collect()))
}

#[derive(Deserialize)]
pub struct TokenBody {
    name: String,
    /// `add`, `read` or `organize`. Without one, the token can only add links and pages.
    scope: Option<String>,
}

/// Makes an API token. The answer is the only place where the token ever is.
pub async fn create_token(State(state): State<AppState>, user: User, Json(body): Json<TokenBody>) -> ApiResult<impl IntoResponse> {
    let name = db::clean(&body.name).trim().to_string();
    if name.is_empty() {
        return Err(AppError::bad_request("Type a name for the token."));
    }
    if name.chars().count() > 60 {
        return Err(AppError::bad_request("The name of a token can have at most 60 characters."));
    }
    let scope = body
        .scope
        .as_deref()
        .map_or(Some(Scope::Add), Scope::from_id)
        .ok_or_else(|| AppError::bad_request("The scope of a token must be add, read or organize."))?;
    let mut tx = state.db.begin().await?;
    // One request at a time for each user, so that the count is right. An admin can turn the user off at the same moment,
    // which deletes the tokens: none must come after that.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 AND disabled_at IS NULL FOR NO KEY UPDATE").bind(&user.id).fetch_one(&mut *tx).await?;
    // A new password can end the session while this waits, and it deletes tokens: none of that session must come after it.
    let session = sqlx::query("SELECT 1 FROM sessions WHERE id = $1 AND user_id = $2 FOR KEY SHARE")
        .bind(&user.session)
        .bind(&user.id)
        .fetch_optional(&mut *tx)
        .await?;
    session.ok_or_else(auth::signed_out)?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM api_tokens WHERE user_id = $1").bind(&user.id).fetch_one(&mut *tx).await?;
    if count >= MAX_TOKENS {
        return Err(AppError::bad_request(format!("You can have at most {MAX_TOKENS} API tokens. Revoke one that you do not use.")));
    }
    let (id, token, now) = (uuid::Uuid::new_v4().to_string(), auth::new_api_token(), db::now());
    let hint = &token[token.len() - 4..];
    sqlx::query("INSERT INTO api_tokens (id, user_id, name, token_hash, hint, created_at, scope) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(&id)
        .bind(&user.id)
        .bind(&name)
        .bind(auth::hash_token(&token))
        .bind(hint)
        .bind(now)
        .bind(scope.id())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let answer = json!({ "id": id, "name": name, "scope": scope.id(), "hint": hint, "created_at": db::ts(now), "last_used_at": null, "token": token });
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(answer)))
}

pub async fn revoke_token(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let done = sqlx::query("DELETE FROM api_tokens WHERE id = $1 AND user_id = $2").bind(&id).bind(&user.id).execute(&state.db).await?;
    if done.rows_affected() == 0 {
        return Err(AppError::not_found());
    }
    Ok(Json(json!({ "ok": true })))
}

/// Lets a person test a token. It gives the name and the scope of the token only: the email address is half of a sign-in, and the token
/// can be in the wrong hands. For a session, both are null.
pub async fn read_token(caller: Caller) -> Json<Value> {
    let token = caller.api_token;
    Json(json!({ "token": token.as_ref().map(|t| &t.name), "scope": token.as_ref().map(|t| t.scope.id()) }))
}

// ---------------------------------------------------------------- deleting a user

/// Deletes a user with their library and their files. The last admin stays while there are other users. When the only
/// user goes, the server is as new, and waits for a setup again.
async fn remove_user(state: &AppState, id: &UserId) -> ApiResult<()> {
    let mut tries = 0;
    let (files, empty) = loop {
        tries += 1;
        match remove_user_rows(state, id).await {
            // The worker or a feed refresh can hold a row that this needs, and wait for a row that this has. PostgreSQL
            // then stops one of the two.
            Err(RemoveError::Db(e)) if tries < 5 && e.as_database_error().and_then(|d| d.code()).as_deref() == Some("40P01") => continue,
            Err(RemoveError::Db(e)) => return Err(e.into()),
            Err(RemoveError::LastAdmin) => {
                return Err(AppError::bad_request("This is the only administrator. Make another user an administrator first."))
            }
            Ok(done) => break done,
        }
    };
    crate::blobs::remove_files(state, files).await;
    // The ZIP files of imports, also one that arrived a moment ago, and old uploads. What is in the store can belong to
    // other users too: the sweep deletes what nobody uses.
    for folder in [crate::blobs::user_folder(id), crate::content::user_folder(id)] {
        let dir = state.data_dir.join(folder);
        if let Err(e) = tokio::fs::remove_dir_all(&dir).await {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("could not delete the folder {}: {e}", dir.display());
            }
        }
    }
    tracing::info!("a user was deleted");
    if empty {
        state.auth.announce_setup();
    }
    Ok(())
}

enum RemoveError {
    Db(sqlx::Error),
    LastAdmin,
}

impl From<sqlx::Error> for RemoveError {
    fn from(e: sqlx::Error) -> Self {
        RemoveError::Db(e)
    }
}

/// Returns the files of the user, and whether this was the only user.
async fn remove_user_rows(state: &AppState, id: &UserId) -> Result<(Vec<Option<String>>, bool), RemoveError> {
    let mut tx = db::change(state, id).await?;
    db::lock_server(&mut tx, ServerLock::Accounts).await?;
    sqlx::query("SELECT 1 FROM users WHERE id = $1 AND email IS NOT NULL").bind(id).fetch_one(&mut *tx).await?;
    let others: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE id != $1)").bind(id).fetch_one(&mut *tx).await?;
    if others && !another_admin(&mut tx, id).await? {
        return Err(RemoveError::LastAdmin);
    }
    // Documents before their jobs and feeds, in the same order as everywhere else.
    db::lock(&mut tx, Lock::ManyDocuments, id).await?;
    let files = sqlx::query_scalar("DELETE FROM documents WHERE user_id = $1 RETURNING file_path").bind(id).fetch_all(&mut *tx).await?;
    sqlx::query("DELETE FROM feeds WHERE user_id = $1").bind(id).execute(&mut *tx).await?;
    // Sessions, API tokens, views, imports, settings, digests, reviews, links and what sync remembers go with the user.
    sqlx::query("DELETE FROM users WHERE id = $1").bind(id).execute(&mut *tx).await?;
    if !others {
        let owner = UserId::from(uuid::Uuid::new_v4().to_string().as_str());
        sqlx::query("INSERT INTO users (id, name, role, created_at) VALUES ($1, '', 'admin', $2)")
            .bind(&owner)
            .bind(db::now())
            .execute(&mut *tx)
            .await?;
        db::seed_views(&mut tx, &owner).await?;
    }
    tx.commit().await?;
    state.live.recheck(id);
    Ok((files, !others))
}

// ---------------------------------------------------------------- admin

pub async fn list_users(State(state): State<AppState>, admin: Admin) -> ApiResult<Json<Vec<Value>>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: String,
        email: String,
        name: String,
        role: String,
        disabled: bool,
        created_at: DateTime<Utc>,
        last_active_at: Option<DateTime<Utc>>,
        documents: i64,
        storage: i64,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT u.id, u.email, u.name, u.role, u.disabled_at IS NOT NULL AS disabled, u.created_at, u.last_active_at,
            coalesce(d.documents, 0) AS documents, coalesce(d.old_files, 0) + coalesce(s.size, 0) AS storage
         FROM users u
         LEFT JOIN (SELECT user_id, count(*) AS documents, (sum(file_size) FILTER (WHERE file_hash IS NULL))::bigint AS old_files
            FROM documents GROUP BY user_id) d ON d.user_id = u.id
         -- UNION counts a file once for each user, however many documents have it.
         LEFT JOIN (SELECT user_id, sum(size)::bigint AS size FROM (
                SELECT d.user_id, b.hash, b.size FROM documents d JOIN blobs b ON b.hash = d.file_hash
                UNION SELECT i.user_id, b.hash, b.size FROM document_images i JOIN blobs b ON b.hash = i.hash) f
            GROUP BY user_id) s ON s.user_id = u.id
         WHERE u.email IS NOT NULL ORDER BY u.created_at, u.id",
    )
    .fetch_all(&state.db)
    .await?;
    let row = |u: Row| {
        json!({
            "you": u.id == admin.0.id.as_str(), "id": u.id, "email": u.email, "name": u.name, "role": u.role, "disabled": u.disabled,
            "created_at": db::ts(u.created_at), "last_active_at": u.last_active_at.map(db::ts), "documents": u.documents, "storage": u.storage,
        })
    };
    Ok(Json(rows.into_iter().map(row).collect()))
}

#[derive(Deserialize)]
pub struct UserPatch {
    role: Option<String>,
    disabled: Option<bool>,
}

pub async fn update_user(
    State(state): State<AppState>,
    admin: Admin,
    Path(id): Path<String>,
    Json(body): Json<UserPatch>,
) -> ApiResult<Json<Value>> {
    let id = UserId::from(id.as_str());
    if let Some(role) = &body.role {
        new_role(role)?;
    }
    if body.disabled == Some(true) && id == admin.0.id {
        return Err(AppError::bad_request("You cannot turn off your own account."));
    }
    let mut tx = state.db.begin().await?;
    db::lock_server(&mut tx, ServerLock::Accounts).await?;
    let (role, disabled): (String, bool) =
        sqlx::query_as("SELECT role, disabled_at IS NOT NULL FROM users WHERE id = $1 AND email IS NOT NULL FOR NO KEY UPDATE")
            .bind(&id)
            .fetch_one(&mut *tx)
            .await?;
    let new_role = body.role.unwrap_or_else(|| role.clone());
    let new_disabled = body.disabled.unwrap_or(disabled);
    let was_admin = role == "admin" && !disabled;
    let is_admin = new_role == "admin" && !new_disabled;
    if was_admin && !is_admin {
        if !another_admin(&mut tx, &id).await? {
            return Err(AppError::bad_request("This is the only administrator. Make another user an administrator first."));
        }
        // Someone who is not an admin any more must not come back through an invitation that they made.
        sqlx::query("DELETE FROM account_links WHERE created_by = $1").bind(&id).execute(&mut *tx).await?;
    }
    sqlx::query("UPDATE users SET role = $1, disabled_at = CASE WHEN $2 THEN coalesce(disabled_at, $3) END WHERE id = $4")
        .bind(&new_role)
        .bind(new_disabled)
        .bind(db::now())
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    if new_disabled {
        end_sessions(&mut tx, &id, None).await?;
        sqlx::query("DELETE FROM api_tokens WHERE user_id = $1").bind(&id).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM account_links WHERE user_id = $1").bind(&id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    state.live.recheck(&id);
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_user(State(state): State<AppState>, admin: Admin, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let id = UserId::from(id.as_str());
    if id == admin.0.id {
        return Err(AppError::bad_request("You cannot delete your own account here. Use Delete my account."));
    }
    remove_user(&state, &id).await?;
    Ok(Json(json!({ "ok": true })))
}

/// Makes a link that works once, and returns its token. The database keeps the hash only, so the link is shown once.
async fn add_link(
    conn: &mut PgConnection,
    admin: &Admin,
    kind: &str,
    email: Option<&str>,
    role: Option<&str>,
    user: Option<&UserId>,
    life: Duration,
) -> sqlx::Result<Value> {
    let (id, token, now) = (uuid::Uuid::new_v4().to_string(), auth::new_token(), db::now());
    sqlx::query(
        "INSERT INTO account_links (id, kind, token_hash, email, role, user_id, created_by, created_at, expires_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(&id)
    .bind(kind)
    .bind(auth::hash_token(&token))
    .bind(email)
    .bind(role)
    .bind(user)
    .bind(&admin.0.id)
    .bind(now)
    .bind(now + life)
    .execute(conn)
    .await?;
    Ok(json!({ "id": id, "kind": kind, "token": token, "email": email, "role": role, "expires_at": db::ts(now + life) }))
}

/// A link with which a user chooses a new password. An earlier one stops working. Not for another administrator.
pub async fn create_reset_link(State(state): State<AppState>, admin: Admin, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let id = UserId::from(id.as_str());
    let mut tx = state.db.begin().await?;
    let (disabled, role): (bool, String) =
        sqlx::query_as("SELECT disabled_at IS NOT NULL, role FROM users WHERE id = $1 AND email IS NOT NULL")
            .bind(&id)
            .fetch_one(&mut *tx)
            .await?;
    if disabled {
        return Err(AppError::bad_request("This account is turned off. Turn it on first."));
    }
    // With the link, the one who makes it could sign in as the other administrator.
    if role == "admin" && id != admin.0.id {
        return Err(AppError::bad_request(
            "You cannot make a reset link for another administrator. They can change their password in Settings, or reset it on the server with the reset-password command.",
        ));
    }
    sqlx::query("DELETE FROM account_links WHERE user_id = $1").bind(&id).execute(&mut *tx).await?;
    let link = add_link(&mut tx, &admin, "reset", None, None, Some(&id), Duration::hours(RESET_HOURS)).await?;
    tx.commit().await?;
    Ok(Json(link))
}

#[derive(Deserialize)]
pub struct InviteBody {
    email: Option<String>,
    role: Option<String>,
}

pub async fn create_invite(State(state): State<AppState>, admin: Admin, Json(body): Json<InviteBody>) -> ApiResult<Json<Value>> {
    let email = body.email.as_deref().filter(|e| !e.trim().is_empty()).map(new_email).transpose()?;
    let role = new_role(body.role.as_deref().unwrap_or("member"))?;
    let mut conn = state.db.acquire().await?;
    let taken: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE email = $1)").bind(&email).fetch_one(&mut *conn).await?;
    if taken {
        return Err(AppError::bad_request("There is already a user with this email address."));
    }
    Ok(Json(add_link(&mut conn, &admin, "invite", email.as_deref(), Some(role), None, Duration::days(INVITE_DAYS)).await?))
}

/// The invitations that were not used yet.
pub async fn list_invites(State(state): State<AppState>, _: Admin) -> ApiResult<Json<Vec<Value>>> {
    type Row = (String, Option<String>, String, DateTime<Utc>, DateTime<Utc>, String);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT l.id, l.email, l.role, l.created_at, l.expires_at, u.name FROM account_links l JOIN users u ON u.id = l.created_by
         WHERE l.kind = 'invite' AND l.expires_at > $1 ORDER BY l.created_at DESC, l.id",
    )
    .bind(db::now())
    .fetch_all(&state.db)
    .await?;
    let row = |(id, email, role, created, expires, by): Row| -> Value {
        json!({ "id": id, "email": email, "role": role, "created_at": db::ts(created), "expires_at": db::ts(expires), "created_by": by })
    };
    Ok(Json(rows.into_iter().map(row).collect()))
}

pub async fn delete_invite(State(state): State<AppState>, _: Admin, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let done = sqlx::query("DELETE FROM account_links WHERE id = $1 AND kind = 'invite'").bind(&id).execute(&state.db).await?;
    if done.rows_affected() == 0 {
        return Err(AppError::not_found());
    }
    Ok(Json(json!({ "ok": true })))
}

pub async fn get_server_settings(State(state): State<AppState>, _: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({ "registration_open": registration_open(&state).await? })))
}

#[derive(Deserialize)]
pub struct ServerSettingsBody {
    registration_open: Option<bool>,
}

pub async fn update_server_settings(
    State(state): State<AppState>,
    _: Admin,
    Json(body): Json<ServerSettingsBody>,
) -> ApiResult<Json<Value>> {
    if let Some(open) = body.registration_open {
        db::set_setting(&mut *state.db.acquire().await?, "registration_open", &json!(open)).await?;
    }
    Ok(Json(json!({ "registration_open": registration_open(&state).await? })))
}

// ---------------------------------------------------------------- the command line

/// The arguments of `reset-password`: the email address, and if the account must be turned on.
pub fn reset_arguments(args: &[String]) -> anyhow::Result<(String, bool)> {
    let (flags, emails): (Vec<&str>, Vec<&str>) = args.iter().map(String::as_str).partition(|a| a.starts_with('-'));
    match emails[..] {
        [email] if flags.iter().all(|f| *f == "--enable") => Ok((email.into(), !flags.is_empty())),
        _ => anyhow::bail!("usage: margin-server reset-password <email> [--enable]"),
    }
}

/// `margin-server reset-password`: gives a user a new random password, and returns the text to print. It is for the
/// person who runs the server, so it needs no session. The role stays as it is.
pub async fn reset_password_cli(pool: &PgPool, email: &str, enable: bool) -> anyhow::Result<String> {
    let email = normal_email(email);
    let password = auth::random_password();
    let hash = auth::Auth::new(None, false).hash_password(&password).await.map_err(|e| anyhow::anyhow!(e.1))?;
    let mut tx = pool.begin().await?;
    db::lock_server(&mut tx, ServerLock::Accounts).await?;
    let user: Option<(UserId, bool)> = sqlx::query_as("SELECT id, disabled_at IS NOT NULL FROM users WHERE email = $1 FOR NO KEY UPDATE")
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((id, disabled)) = user else {
        anyhow::bail!("There is no user with the email address {}. To see all users: margin-server list-users", printable(&email));
    };
    set_password(&mut tx, &id, &hash, None).await?;
    if disabled && enable {
        sqlx::query("UPDATE users SET disabled_at = NULL WHERE id = $1").bind(&id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    let account = match (disabled, enable) {
        (true, true) => "The account was turned off. It is on again.\n",
        (true, false) => "This account is turned off, so nobody can sign in to it yet. To turn it on, run this command again with --enable.\nThat makes another new password.\n",
        _ => "",
    };
    // The running server counts wrong passwords in its memory, which this command cannot reach.
    Ok(format!(
        "The new password of {email} is:\n\n    {password}\n\n{account}Sign in with it, then choose your own password in Settings. All devices of this user are signed out.\nIf Margin says that there were too many attempts, wait 15 minutes or restart the server.",
    ))
}

/// `margin-server list-users`: the text to print.
pub async fn list_users_cli(pool: &PgPool) -> anyhow::Result<String> {
    let users: Vec<(String, String, String, bool)> =
        sqlx::query_as("SELECT email, name, role, disabled_at IS NOT NULL FROM users WHERE email IS NOT NULL ORDER BY created_at, id")
            .fetch_all(pool)
            .await?;
    if users.is_empty() {
        return Ok("This server has no users yet.".into());
    }
    let head = ["EMAIL", "NAME", "ROLE", "STATUS"].map(String::from);
    let rows = users
        .into_iter()
        .map(|(email, name, role, disabled)| [printable(&email), printable(&name), role, if disabled { "off" } else { "on" }.into()]);
    let rows: Vec<[String; 4]> = std::iter::once(head).chain(rows).collect();
    let width = |i: usize| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
    let (email, name, role) = (width(0), width(1), width(2));
    let lines: Vec<String> = rows.iter().map(|r| format!("{:email$}  {:name$}  {:role$}  {}", r[0], r[1], r[2], r[3])).collect();
    Ok(lines.join("\n"))
}

/// Users choose their own names. A control character could change what the terminal of the administrator shows.
fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

#[cfg(test)]
#[path = "accounts_tests.rs"]
pub mod tests;
