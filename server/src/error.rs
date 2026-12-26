use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;

pub struct AppError(pub StatusCode, pub String);

pub type ApiResult<T> = Result<T, AppError>;

impl AppError {
    pub fn not_found() -> Self {
        AppError(StatusCode::NOT_FOUND, "not found".into())
    }
    pub fn bad_request(msg: impl Into<String>) -> Self {
        AppError(StatusCode::BAD_REQUEST, msg.into())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        AppError(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"))
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(e: rusqlite::Error) -> Self {
        match e {
            rusqlite::Error::QueryReturnedNoRows => AppError::not_found(),
            e => AppError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        }
    }
}
