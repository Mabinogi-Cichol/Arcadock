use std::borrow::Cow;

use axum::extract::{rejection::PathRejection, Path};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../web/dist"]
struct WebAssets;

pub fn web_router() -> Router {
    router_with_assets(|path| WebAssets::get(path).map(|file| file.data))
}

fn router_with_assets(
    read: impl Fn(&str) -> Option<Cow<'static, [u8]>> + Clone + Send + Sync + 'static,
) -> Router {
    let read_index = read.clone();
    Router::new()
        .route(
            "/",
            get(move || async move { serve("index.html", read_index) }),
        )
        .route(
            "/{*path}",
            get(
                move |path: Result<Path<String>, PathRejection>| async move {
                    let Ok(Path(path)) = path else {
                        return StatusCode::BAD_REQUEST.into_response();
                    };
                    serve(path.trim_start_matches('/'), read)
                },
            ),
        )
}

fn serve(path: &str, read: impl Fn(&str) -> Option<Cow<'static, [u8]>>) -> Response {
    if path.contains([':', '\\', '\0']) || path.split('/').any(|segment| segment == "..") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let file = read(path);
    let (path, data) = match file {
        Some(data) => (path, data),
        None if path != "index.html"
            && path
                .rsplit('/')
                .next()
                .is_some_and(|name| name.contains('.')) =>
        {
            return StatusCode::NOT_FOUND.into_response();
        }
        None => match read("index.html") {
            Some(data) => ("index.html", data),
            None => {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Web assets unavailable. Build the frontend first.",
                )
                    .into_response()
            }
        },
    };
    let mime = if path == "index.html" {
        "text/html; charset=utf-8".to_owned()
    } else {
        mime_guess::from_path(path)
            .first_or_octet_stream()
            .to_string()
    };
    let cache = if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        [
            (header::CONTENT_TYPE, mime.as_str()),
            (header::CACHE_CONTROL, cache),
        ],
        data,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Arc;

    use axum::body::{to_bytes, Body};
    use axum::extract::Request;
    use tower::ServiceExt;

    const HTML: &[u8] = b"<!doctype html><title>Arcadock fixture</title>";

    fn fixture(with_index: bool) -> Router {
        let temp = Arc::new(tempfile::tempdir().unwrap());
        let path = temp.path();
        fs::create_dir(path.join("assets")).unwrap();
        if with_index {
            fs::write(path.join("index.html"), HTML).unwrap();
        }
        fs::write(path.join("assets/app-abc.js"), b"console.log(1)").unwrap();
        fs::write(path.join("assets/style-abc.css"), b"body {}").unwrap();
        fs::write(path.join("favicon.ico"), b"icon").unwrap();
        fs::write(path.join("Cargo.toml"), b"fixture manifest").unwrap();
        router_with_assets(move |path| fs::read(temp.path().join(path)).ok().map(Cow::Owned))
    }

    async fn request(router: Router, method: &str, path: &str) -> Response {
        router
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    async fn body(response: Response) -> axum::body::Bytes {
        to_bytes(response.into_body(), 1024).await.unwrap()
    }

    #[tokio::test]
    async fn w1_serves_index_and_spa_routes_with_no_cache() {
        let router = fixture(true);
        for path in ["/", "/index.html", "/games/abc123", "/ops"] {
            let response = request(router.clone(), "GET", path).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response.headers()[header::CONTENT_TYPE],
                "text/html; charset=utf-8"
            );
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-cache");
            assert_eq!(body(response).await, HTML);
        }
        let head = request(router.clone(), "HEAD", "/ops").await;
        assert_eq!(head.status(), StatusCode::OK);
        assert_eq!(head.headers()[header::CACHE_CONTROL], "no-cache");
        assert!(body(head).await.is_empty());
        assert_eq!(
            request(router, "POST", "/ops").await.status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
    }

    #[tokio::test]
    async fn w2_serves_static_files_with_mime_and_cache_policy() {
        let router = fixture(true);
        for (path, mime, contents) in [
            (
                "/assets/app-abc.js",
                "text/javascript",
                &b"console.log(1)"[..],
            ),
            ("/assets/style-abc.css", "text/css", &b"body {}"[..]),
        ] {
            let response = request(router.clone(), "GET", path).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::CONTENT_TYPE], mime);
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "public, max-age=31536000, immutable"
            );
            assert_eq!(body(response).await, contents);
        }
        let response = request(router, "GET", "/favicon.ico").await;
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-cache");
        assert_eq!(body(response).await, b"icon".as_slice());
    }

    #[tokio::test]
    async fn w3_returns_404_for_missing_static_files() {
        let router = fixture(true);
        for path in ["/assets/not-found.js", "/missing.png"] {
            let response = request(router.clone(), "GET", path).await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert!(body(response).await.is_empty());
        }
    }

    #[tokio::test]
    async fn w4_blocks_literal_and_encoded_traversal() {
        let router = fixture(true);
        for path in [
            "/../Cargo.toml",
            "/assets/../Cargo.toml",
            "/assets/%2e%2e/Cargo.toml",
            "/assets/%2E%2e%5CCargo.toml",
            "/%2e%2e/ops",
        ] {
            let response = request(router.clone(), "GET", path).await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert!(body(response).await.is_empty());
        }
    }

    #[tokio::test]
    async fn w5_returns_503_when_index_is_missing() {
        let router = fixture(false);
        for path in ["/", "/index.html", "/games/abc123"] {
            let response = request(router.clone(), "GET", path).await;
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert!(std::str::from_utf8(&body(response).await)
                .unwrap()
                .contains("Build the frontend"));
        }
    }
}
