//! The routes, and the few handlers that have no module of their own.
//!
//! Each user sees only their own library. A handler gets the user as an argument (`user: User`), and each query has
//! `user_id = ...` in it, or starts from a row that was found that way. The id of something that belongs to another user
//! is the same as an id that does not exist: the answer is 404.

use crate::auth::{self, Scope, User};
use crate::error::{ApiResult, AppError};
use crate::{
    accounts, bulk, db, digest, documents, events, exports, highlights, import, imports, lists, notebooks, organize, refetch, review, save,
    shares, subscriptions, sync, views, AppState,
};
use axum::extract::{DefaultBodyLimit, State};
use axum::handler::Handler;
use axum::http::Method;
use axum::middleware::from_fn_with_state;
use axum::routing::{on, MethodFilter};
use axum::{Json, Router};
use margin_notebook::template;
use serde_json::{json, Value};

/// Who can use a route.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Access {
    /// Anyone, without a session. The handler must check a token or a password itself, or say nothing private.
    Public,
    /// A user who is signed in. An API token does not open these routes.
    User,
    /// A user who is signed in, or any API token of a user. The handler takes a `Caller`, and shows nothing of the library.
    UserOrAnyToken,
    /// A user who is signed in, or an API token of a user with this scope or one that covers it (`Scope::covers`). The handler takes a
    /// `Caller`. For a token, a route with `Scope::Add` must show nothing of the library and change nothing that is there. A route with
    /// `Scope::Read` can show the library, and must change nothing at all. One with `Scope::Organize` changes only what organize.rs allows.
    UserOrToken(Scope),
    Admin,
}

/// What the tests need to know about a route.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone)]
pub struct Route {
    pub access: Access,
    pub method: Method,
    /// Without the start of the address, which is one of `PREFIXES`.
    pub path: &'static str,
}

/// Where the API is. Every route is at both, with the same handler, gate and limits. The first one is the address that
/// `docs/API.md` describes. The other one is from before there were versions: phone Shortcuts and older clients call it.
pub const PREFIXES: [&str; 2] = ["/api/v1", "/api"];

/// Collects the routes. Each route says who can use it, and `add` puts the gate for that in front of the handler.
/// The list of the routes lets the tests check that they cover all of them.
struct Routes<'a> {
    state: &'a AppState,
    router: Router<AppState>,
    list: Vec<Route>,
}

impl Routes<'_> {
    fn add<H, T>(self, access: Access, method: Method, path: &'static str, handler: H) -> Self
    where
        H: Handler<T, AppState>,
        T: 'static,
    {
        // The default limit of the framework is 2 MB, which is enough for JSON.
        self.add_with_limit(access, method, path, handler, if access == Access::Public { 64 * 1024 } else { 2 * 1024 * 1024 })
    }

    fn add_with_limit<H, T>(mut self, access: Access, method: Method, path: &'static str, handler: H, max_body: usize) -> Self
    where
        H: Handler<T, AppState>,
        T: 'static,
    {
        let filter = MethodFilter::try_from(method.clone()).expect("a method that routes can have");
        let route = on(filter, handler).route_layer(DefaultBodyLimit::max(max_body));
        let route = match access {
            Access::Public => route,
            Access::User => route.route_layer(from_fn_with_state(self.state.clone(), auth::require_user)),
            Access::UserOrToken(scope) => {
                route.route_layer(from_fn_with_state((self.state.clone(), Some(scope)), auth::require_user_or_token))
            }
            Access::UserOrAnyToken => route.route_layer(from_fn_with_state((self.state.clone(), None), auth::require_user_or_token)),
            Access::Admin => route.route_layer(from_fn_with_state(self.state.clone(), auth::require_admin)),
        };
        for prefix in PREFIXES {
            self.router = self.router.route(&format!("{prefix}{path}"), route.clone());
        }
        self.list.push(Route { access, method, path });
        self
    }
}

/// The API, and the list of its routes. Add a route here only, with `add`: it is then at both `PREFIXES`.
pub fn routes(state: &AppState) -> (Router<AppState>, Vec<Route>) {
    use Access::{Admin, Public, User, UserOrAnyToken, UserOrToken};
    use Scope::{Add, Organize, Read};
    const GET: Method = Method::GET;
    const POST: Method = Method::POST;
    const PUT: Method = Method::PUT;
    const PATCH: Method = Method::PATCH;
    const DELETE: Method = Method::DELETE;
    // The two files and the small fields. `import_file` has the limit of each file, and says it in plain words.
    const MAX_IMPORT: usize = import::MAX_CONTENT as usize + import::MAX_FILE + 1024 * 1024;
    let all = Routes { state, router: Router::new(), list: vec![] }
        .add(Public, GET, "", about)
        .add(Public, GET, "/health", health)
        .add(Public, GET, "/status", accounts::status)
        .add(Public, POST, "/setup", accounts::setup)
        .add(Public, POST, "/auth/sign-in", accounts::sign_in)
        .add(Public, POST, "/auth/register", accounts::register)
        .add(Public, POST, "/auth/link", accounts::read_link)
        .add(Public, POST, "/auth/accept-invite", accounts::accept_invite)
        .add(Public, POST, "/auth/reset-password", accounts::reset_password)
        .add(User, POST, "/auth/sign-out", accounts::sign_out)
        .add(User, GET, "/me", accounts::me)
        .add(User, PATCH, "/me", accounts::update_me)
        .add(User, POST, "/me/password", accounts::change_password)
        .add(User, POST, "/me/delete", accounts::delete_me)
        .add(User, GET, "/me/sessions", accounts::list_sessions)
        .add(User, POST, "/me/sessions/end-others", accounts::end_other_sessions)
        .add(User, DELETE, "/me/sessions/{id}", accounts::end_session)
        .add(User, GET, "/account/tokens", accounts::list_tokens)
        .add(User, POST, "/account/tokens", accounts::create_token)
        .add(User, DELETE, "/account/tokens/{id}", accounts::revoke_token)
        .add(UserOrAnyToken, GET, "/token", accounts::read_token)
        .add(Admin, GET, "/admin/users", accounts::list_users)
        .add(Admin, PATCH, "/admin/users/{id}", accounts::update_user)
        .add(Admin, DELETE, "/admin/users/{id}", accounts::delete_user)
        .add(Admin, POST, "/admin/users/{id}/reset-link", accounts::create_reset_link)
        .add(Admin, GET, "/admin/invites", accounts::list_invites)
        .add(Admin, POST, "/admin/invites", accounts::create_invite)
        .add(Admin, DELETE, "/admin/invites/{id}", accounts::delete_invite)
        .add(Admin, GET, "/admin/settings", accounts::get_server_settings)
        .add(Admin, PATCH, "/admin/settings", accounts::update_server_settings)
        .add(User, GET, "/counts", lists::counts)
        .add(User, GET, "/digest", digest::get_digest)
        .add(User, GET, "/review", review::get_review)
        .add(User, POST, "/review/{id}", review::mark)
        .add(UserOrToken(Read), GET, "/documents", lists::list_documents)
        .add(UserOrToken(Add), POST, "/documents", save::save_document)
        .add_with_limit(UserOrToken(Add), POST, "/documents/html", save::save_html, save::MAX_HTML_BODY)
        .add_with_limit(User, POST, "/documents/upload", save::upload_document, save::MAX_UPLOAD)
        .add_with_limit(User, POST, "/documents/bulk", bulk::bulk, bulk::MAX_BODY)
        .add(User, POST, "/documents/bulk-move", documents::bulk_move)
        .add(UserOrToken(Read), GET, "/documents/{id}", documents::get_document)
        .add(User, PATCH, "/documents/{id}", documents::update_document)
        .add(User, DELETE, "/documents/{id}", documents::delete_document)
        .add(User, POST, "/documents/{id}/restore", documents::restore_document)
        .add(User, POST, "/documents/{id}/retry", documents::retry_document)
        .add(User, POST, "/documents/{id}/full-text", documents::ask_full_text)
        .add(User, POST, "/documents/{id}/refetch", refetch::start)
        .add(User, GET, "/documents/{id}/refetch", refetch::read)
        .add(User, DELETE, "/documents/{id}/refetch", refetch::discard)
        .add(User, POST, "/documents/{id}/refetch/keep", refetch::keep)
        .add(User, POST, "/documents/{id}/pdf-text", documents::hurry_pdf_text)
        .add(UserOrToken(Organize), PUT, "/documents/{id}/organize", organize::write)
        .add(User, GET, "/documents/{id}/organize-log", organize::log)
        .add(User, POST, "/organize/undo", organize::undo)
        .add(User, DELETE, "/organize", organize::remove_all)
        .add(UserOrToken(Read), GET, "/topics", organize::list_topics)
        .add(UserOrToken(Organize), POST, "/topics", organize::add_topic)
        // A name can have a `/` in it. This takes it as it is and as `%2F`.
        .add(User, PATCH, "/topics/{*name}", organize::update_topic)
        .add(User, DELETE, "/topics/{*name}", organize::delete_topic)
        .add(User, GET, "/documents/{id}/share", shares::preview)
        .add(User, POST, "/documents/{id}/share", shares::create)
        .add(User, DELETE, "/documents/{id}/share", shares::delete)
        .add(UserOrToken(Read), GET, "/documents/{id}/file", documents::document_file)
        .add(UserOrToken(Read), GET, "/documents/{id}/images/{hash}", documents::document_image)
        .add(UserOrToken(Read), GET, "/documents/{id}/highlights", highlights::list_doc_highlights)
        .add(User, POST, "/documents/{id}/highlights", highlights::create_highlight)
        .add(UserOrToken(Read), GET, "/highlights", highlights::list_highlights)
        .add(UserOrToken(Read), GET, "/highlights/tags", highlights::list_highlight_tags)
        .add(User, PATCH, "/highlights/{id}", highlights::update_highlight)
        .add(User, DELETE, "/highlights/{id}", highlights::delete_highlight)
        .add(UserOrToken(Read), GET, "/notebooks", notebooks::list)
        .add(UserOrToken(Read), GET, "/tags", lists::list_tags)
        .add(UserOrToken(Read), GET, "/views", views::list_views)
        .add(User, POST, "/views", views::create_view)
        .add(User, POST, "/views/order", views::order_views)
        .add(User, PATCH, "/views/{id}", views::update_view)
        .add(User, DELETE, "/views/{id}", views::delete_view)
        .add(UserOrToken(Read), GET, "/feeds", subscriptions::list_feeds)
        .add(User, POST, "/feeds", subscriptions::add_feed)
        .add(User, POST, "/feeds/refresh", subscriptions::refresh_feeds)
        .add(User, POST, "/feeds/rename-folder", subscriptions::rename_folder)
        .add(User, PATCH, "/feeds/{id}", subscriptions::update_feed)
        .add(User, DELETE, "/feeds/{id}", subscriptions::delete_feed)
        .add(User, POST, "/feed/mark-seen", subscriptions::mark_feed_seen)
        .add(User, GET, "/images/missing", documents::count_missing_images)
        .add(User, POST, "/images/missing", documents::copy_missing_images)
        .add(User, GET, "/sync", sync::sync)
        .add(User, GET, "/events", events::events)
        .add(User, POST, "/sync/content", sync::content)
        .add(User, GET, "/settings", get_settings)
        .add(User, PUT, "/settings", put_settings)
        .add(User, POST, "/trash/empty", documents::empty_trash)
        .add_with_limit(User, POST, "/import", imports::import_file, MAX_IMPORT)
        .add(User, GET, "/imports", imports::list_imports)
        .add(User, POST, "/imports/{id}/retry-failed", imports::retry_import_failed)
        .add(User, DELETE, "/imports/{id}/failed", imports::delete_import_failed)
        .add(User, GET, "/exports", exports::counts)
        .add(User, POST, "/exports", exports::create)
        // The ticket in the address says whose export it is.
        .add(Public, GET, "/exports/download", exports::download);
    (all.router, all.list)
}

/// Says what this is, for a program that wants to know what it talks to. `api` is the number in the address.
async fn about() -> Json<Value> {
    Json(json!({ "name": "Margin", "api": 1, "version": env!("CARGO_PKG_VERSION") }))
}

/// Says that the server runs. The health check of the Docker image uses it.
async fn health() -> Json<Value> {
    Json(json!({ "name": "margin-server", "version": env!("CARGO_PKG_VERSION") }))
}

// ---------------------------------------------------------------- settings

async fn get_settings(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let value: Option<Value> = sqlx::query_scalar("SELECT value FROM user_settings WHERE user_id = $1 AND key = 'client'")
        .bind(&user.id)
        .fetch_optional(&state.db)
        .await?;
    Ok(Json(value.unwrap_or_else(|| json!({}))))
}

async fn put_settings(State(state): State<AppState>, user: User, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    // A mistake in the template is fine here: Settings shows it.
    if body["notebookTemplate"].as_str().is_some_and(template::is_too_long) {
        return Err(AppError::bad_request(format!("The template for a notebook is longer than {} characters.", template::MAX_LENGTH)));
    }
    let mut tx = db::change(&state, &user.id).await?;
    db::set_user_setting(&mut tx, &user.id, "client", &body).await?;
    tx.commit().await?;
    Ok(Json(body))
}
