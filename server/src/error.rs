use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;

#[derive(Debug)]
pub struct AppError(pub StatusCode, pub String);

pub type ApiResult<T> = Result<T, AppError>;

impl AppError {
    pub fn not_found() -> Self {
        AppError(StatusCode::NOT_FOUND, "not found".into())
    }
    pub fn bad_request(msg: impl Into<String>) -> Self {
        AppError(StatusCode::BAD_REQUEST, msg.into())
    }
    /// The request was made for something that has changed in the meantime.
    pub fn conflict(msg: impl Into<String>) -> Self {
        AppError(StatusCode::CONFLICT, msg.into())
    }
    /// There is no session. The UI goes to its sign-in screen when it gets this for a request with a token.
    pub fn unauthorized(msg: impl Into<String>) -> Self {
        AppError(StatusCode::UNAUTHORIZED, msg.into())
    }
    pub fn forbidden(msg: impl Into<String>) -> Self {
        AppError(StatusCode::FORBIDDEN, msg.into())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        match e.downcast::<sqlx::Error>() {
            Ok(e) => e.into(),
            Err(e) => AppError(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
        }
    }
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        if matches!(e, sqlx::Error::RowNotFound) {
            return AppError::not_found();
        }
        if let Some(d) = e.as_database_error() {
            // A row that points to a document or feed that is not there.
            if d.is_foreign_key_violation() {
                return AppError::not_found();
            }
            // PostgreSQL cannot store the NUL character, in text (22021) or in JSON (22P05).
            if matches!(d.code().as_deref(), Some("22021") | Some("22P05")) {
                return AppError::bad_request("the text has a character that Margin cannot store");
            }
        }
        if crate::db::waited_too_long(&e) {
            tracing::warn!("database: {e}");
            return AppError(StatusCode::SERVICE_UNAVAILABLE, "Another change of your library takes long. Try again in a moment.".into());
        }
        tracing::error!("database: {e}");
        match e {
            sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_) => {
                AppError(StatusCode::SERVICE_UNAVAILABLE, "The database of the server does not answer.".into())
            }
            _ => AppError(StatusCode::INTERNAL_SERVER_ERROR, "The server had a problem with its database.".into()),
        }
    }
}
