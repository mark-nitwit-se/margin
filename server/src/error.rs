use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use sqlx::postgres::PgQueryResult;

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
    /// The server could not write `what` to its disk. The answer has the reason, such as a full disk: the user can tell the person who
    /// runs the server, or is that person.
    pub fn disk(what: &str, e: std::io::Error) -> Self {
        tracing::error!("could not store {what}: {e}");
        AppError(StatusCode::INTERNAL_SERVER_ERROR, format!("The server could not store {what} ({e})."))
    }
}

/// The answer for a change that found nothing to change: there is no such thing, or it belongs to another user.
pub(crate) fn found(done: PgQueryResult) -> ApiResult<()> {
    if done.rows_affected() == 0 {
        Err(AppError::not_found())
    } else {
        Ok(())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}

/// For errors that nobody expects. Their text is for the log only, so a message for the user must be an `AppError` from the start.
impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        match e.downcast::<sqlx::Error>() {
            Ok(e) => e.into(),
            Err(e) => {
                tracing::error!("{e:#}");
                AppError(StatusCode::INTERNAL_SERVER_ERROR, "The server had a problem with this request. Its log has the reason.".into())
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{anyhow, Context};

    #[test]
    fn an_unexpected_error_keeps_its_text_for_the_log() {
        let e = AppError::from(anyhow!("/srv/margin/blobs is gone").context("the work stopped"));
        assert_eq!(
            (e.0, e.1.as_str()),
            (StatusCode::INTERNAL_SERVER_ERROR, "The server had a problem with this request. Its log has the reason.")
        );
        // One of the database is still known behind a context.
        let gone = Err::<(), _>(sqlx::Error::RowNotFound).context("a lookup").unwrap_err();
        assert_eq!(AppError::from(gone).0, StatusCode::NOT_FOUND);
        let full = AppError::disk("the ZIP file", std::io::Error::other("no space left"));
        assert_eq!(
            (full.0, full.1.as_str()),
            (StatusCode::INTERNAL_SERVER_ERROR, "The server could not store the ZIP file (no space left).")
        );
    }
}
