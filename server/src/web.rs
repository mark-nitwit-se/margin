//! The files of the web app, and how long a browser may keep them.
//!
//! The page and the service worker (`sw.js`) say which version of the app runs, so a browser asks for them each time. A
//! file in `assets` has the hash of its content in its name and never changes. The files in `pdfjs` have no hash, so a
//! browser decides itself how long it keeps them.

use crate::error::AppError;
use axum::extract::Request;
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::any;
use axum::Router;
use std::path::Path;
use tower_http::services::{ServeDir, ServeFile};

/// Serves the folder of the built app. An address without a file gets the page, except in the folders of the app: a script
/// that is gone must not come as a page. None if there is no app in the folder.
pub fn files(dir: &Path) -> Option<Router> {
    let index = dir.join("index.html");
    index.exists().then(|| {
        Router::new()
            .nest_service("/assets", ServeDir::new(dir.join("assets")))
            .nest_service("/pdfjs", ServeDir::new(dir.join("pdfjs")))
            .fallback_service(ServeDir::new(dir).fallback(ServeFile::new(index)))
            .layer(middleware::from_fn(cache_header))
    })
}

/// Adds the answer for an address of the API that does not exist, for example because the app is newer than the server. It is
/// one of the API, not the page of the web app.
pub fn unknown_api<S: Clone + Send + Sync + 'static>(routes: Router<S>) -> Router<S> {
    let unknown = || async {
        AppError(StatusCode::NOT_FOUND, "This server does not know this request. Its version can be older than that of the app.".into())
    };
    routes.route("/api/", any(unknown)).route("/api/{*rest}", any(unknown))
}

async fn cache_header(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let mut res = next.run(req).await;
    let found = matches!(res.status(), StatusCode::OK | StatusCode::PARTIAL_CONTENT);
    let value = match res.status() {
        // The browser keeps the header that it has.
        StatusCode::NOT_MODIFIED => return res,
        _ if found && path.starts_with("/assets/") => "public, max-age=31536000, immutable",
        _ if found && path.starts_with("/pdfjs/") => return res,
        // Also for a file that is not there: it can be there after an update.
        _ => "no-cache",
    };
    res.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static(value));
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::header::{CONTENT_TYPE, IF_MODIFIED_SINCE, LAST_MODIFIED, RANGE};
    use axum::routing::get;
    use tower::ServiceExt;

    #[tokio::test]
    async fn what_a_browser_may_keep() {
        let dir = std::env::temp_dir().join(format!("margin-web-{}", uuid::Uuid::new_v4()));
        assert!(files(&dir).is_none());
        for (path, text) in [
            ("index.html", "<!doctype html>page"),
            ("sw.js", "worker"),
            ("manifest.webmanifest", "{}"),
            ("assets/a-1.js", "code"),
            ("pdfjs/cmaps/a.bcmap", "map"),
        ] {
            let file = dir.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        let app = files(&dir).unwrap();
        let ask = |path: &str, header: Option<(axum::http::HeaderName, String)>| {
            let mut req = Request::get(path);
            if let Some((name, value)) = header {
                req = req.header(name, value);
            }
            app.clone().oneshot(req.body(Body::empty()).unwrap())
        };
        let text = |res: &Response, name| res.headers().get(name).map(|v| v.to_str().unwrap().to_string());
        let forever = Some("public, max-age=31536000, immutable");
        for (path, status, content_type, cache) in [
            ("/", 200, Some("text/html"), Some("no-cache")),
            ("/index.html", 200, Some("text/html"), Some("no-cache")),
            ("/any/place", 200, Some("text/html"), Some("no-cache")),
            // A browser does not run a worker with another type.
            ("/sw.js", 200, Some("text/javascript"), Some("no-cache")),
            ("/manifest.webmanifest", 200, Some("application/manifest+json"), Some("no-cache")),
            ("/assets/a-1.js", 200, Some("text/javascript"), forever),
            ("/assets/gone-2.js", 404, None, Some("no-cache")),
            ("/assets/", 404, None, Some("no-cache")),
            ("/assets/..%2findex.html", 404, None, Some("no-cache")),
            ("/pdfjs/cmaps/a.bcmap", 200, Some("application/octet-stream"), None),
            ("/pdfjs/cmaps/gone.bcmap", 404, None, Some("no-cache")),
        ] {
            let res = ask(path, None).await.unwrap();
            assert_eq!(res.status(), status, "{path}");
            assert_eq!(text(&res, CONTENT_TYPE).as_deref(), content_type, "{path}");
            assert_eq!(text(&res, CACHE_CONTROL).as_deref(), cache, "{path}");
        }
        let part = ask("/assets/a-1.js", Some((RANGE, "bytes=0-1".into()))).await.unwrap();
        assert_eq!((part.status().as_u16(), text(&part, CACHE_CONTROL).as_deref()), (206, forever));
        let bad = ask("/assets/a-1.js", Some((RANGE, "bytes=90-99".into()))).await.unwrap();
        assert_eq!((bad.status().as_u16(), text(&bad, CACHE_CONTROL).as_deref()), (416, Some("no-cache")));
        for path in ["/", "/assets/a-1.js"] {
            let time = text(&ask(path, None).await.unwrap(), LAST_MODIFIED).unwrap();
            let same = ask(path, Some((IF_MODIFIED_SINCE, time))).await.unwrap();
            assert_eq!((same.status().as_u16(), text(&same, CACHE_CONTROL)), (304, None), "{path}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn an_unknown_address_of_the_api() {
        let app = unknown_api(
            Router::new().route("/api/known/{id}", get(|| async { "here" })).route("/api/v1/known/{id}", get(|| async { "here" })),
        )
        .fallback(|| async { "page" });
        for (method, path, status) in [
            ("GET", "/api/known/1", 200),
            ("POST", "/api/known/1", 405),
            ("GET", "/api/other", 404),
            ("POST", "/api/a/b/c", 404),
            ("GET", "/api/", 404),
            ("GET", "/api/v1/known/1", 200),
            ("GET", "/api/v1/known/1/more", 404),
            ("GET", "/api/v1/other", 404),
            ("POST", "/api/v1/", 404),
            ("GET", "/apis", 200),
        ] {
            let res = app.clone().oneshot(Request::builder().method(method).uri(path).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(res.status(), status, "{method} {path}");
            let body = to_bytes(res.into_body(), 1000).await.unwrap();
            if status == 404 {
                let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert!(body["error"].as_str().unwrap().starts_with("This server does not know"), "{path}");
            }
        }
    }
    /// The whole server, with addresses that are nearly those of the API. None may reach a handler past its gate.
    #[tokio::test]
    async fn odd_addresses() {
        use crate::testdb::{TestDb, TestServer};
        let s = TestServer::new(TestDb::new().await);
        let user = s.db.user("a").await;
        let session = s.session(&user).await;
        s.db.run("INSERT INTO documents (user_id, id, title, saved_at, updated_at) VALUES ('a', 'd', 'Secret title', now(), now())").await;
        let dir = s.state.data_dir.join("web");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), "<!doctype html>page").unwrap();
        let app = crate::app(&s.state, files(&dir));
        let ask = |path: &str, token: Option<&str>| {
            let mut req = Request::get(path);
            if let Some(token) = token {
                req = req.header("authorization", format!("Bearer {token}"));
            }
            let answer = app.clone().oneshot(req.body(Body::empty()).unwrap());
            async {
                let res = answer.await.unwrap();
                let status = res.status().as_u16();
                (status, String::from_utf8(to_bytes(res.into_body(), 100_000).await.unwrap().to_vec()).unwrap())
            }
        };
        for path in ["/api/documents", "/api/v1/documents"] {
            assert_eq!(ask(path, None).await.0, 401, "{path}");
            let (status, text) = ask(path, Some(&session)).await;
            assert!(status == 200 && text.contains("Secret title"), "{path}");
        }
        for token in [None, Some(session.as_str())] {
            for path in [
                "/api/v1/",
                "/api/v1/v1/documents",
                "/api/api/documents",
                "/api//documents",
                "/api/v1//documents",
                "/api/v1/../documents",
                "/api/v1%2Fdocuments",
                "/api/v1/documents/",
                "/api/V1/documents",
            ] {
                let (status, text) = ask(path, token).await;
                assert_eq!(status, 404, "{path}: {text}");
                let error: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{path}: {text}"));
                assert!(error["error"].as_str().unwrap().starts_with("This server does not know"), "{path}");
            }
            // These are not under /api/, so they are pages of the web app.
            for path in ["//api/documents", "/API/documents", "/api%2Fdocuments", "/./api/documents"] {
                let (status, text) = ask(path, token).await;
                assert!((status == 200 && text == "<!doctype html>page") || (status == 404 && text.is_empty()), "{path}: {status} {text}");
            }
        }
    }
}
