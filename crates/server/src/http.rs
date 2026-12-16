//! Plain HTTP: health, pairing and the web app.

use std::path::Path;

use axum::body::Body;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::http::{Uri, header};
use axum::response::{Html, IntoResponse, Response};
use axum::{Json, Router};
use tokio_util::io::ReaderStream;
use zerohead_core::rpc::{ErrorBody, Health, PairRequest, PairResponse};
use zerohead_core::{ErrorCode, RpcError};

use crate::AppState;

const PLACEHOLDER: &str = include_str!("placeholder.html");

pub(crate) async fn health() -> Json<Health> {
    Json(Health {
        ok: true,
        version: zerohead_core::version().to_owned(),
    })
}

/// Trades a one-time pairing code for a device token.
pub(crate) async fn pair(
    State(state): State<AppState>,
    request: Result<Json<PairRequest>, JsonRejection>,
) -> Response {
    let Ok(Json(request)) = request else {
        return error(RpcError::invalid(
            "expected JSON like {\"code\":\"…\",\"device_name\":\"…\"}",
        ));
    };
    let device_name = request.device_name.trim().to_owned();
    if device_name.is_empty() || device_name.chars().count() > 100 {
        return error(RpcError::invalid("device_name must be 1 to 100 characters"));
    }
    let store = state.store.clone();
    let paired =
        tokio::task::spawn_blocking(move || store.pair_device(&request.code, &device_name)).await;
    match paired {
        Ok(Ok(Some((device, token)))) => {
            state.pairing_failures.lock().await.succeeded();
            let device_id = device.id;
            Json(PairResponse { token, device_id }).into_response()
        }
        Ok(Ok(None)) => {
            let now = std::time::Instant::now();
            let mut failures = state.pairing_failures.lock().await;
            if failures.failed(now) {
                let mut response = error(RpcError::invalid("too many failed pairing attempts"));
                *response.status_mut() = StatusCode::TOO_MANY_REQUESTS;
                response
                    .headers_mut()
                    .insert("retry-after", axum::http::HeaderValue::from_static("60"));
                response
            } else {
                error(RpcError::unauthenticated(
                    "the pairing code is wrong, already used or expired",
                ))
            }
        }
        Ok(Err(failure)) => {
            tracing::error!(error = %failure, "pairing failed");
            error(RpcError::internal("pairing failed"))
        }
        Err(failure) => {
            tracing::error!(error = %failure, "pairing failed");
            error(RpcError::internal("pairing failed"))
        }
    }
}

pub(crate) async fn not_found() -> Response {
    error(RpcError::not_found("no such API route"))
}

/// An error as an HTTP response with the matching status.
pub(crate) fn error(error: RpcError) -> Response {
    let status = match error.code {
        ErrorCode::Unauthenticated => StatusCode::UNAUTHORIZED,
        ErrorCode::Forbidden => StatusCode::FORBIDDEN,
        ErrorCode::NotFound => StatusCode::NOT_FOUND,
        ErrorCode::Invalid => StatusCode::BAD_REQUEST,
        ErrorCode::Conflict => StatusCode::CONFLICT,
        ErrorCode::BudgetExceeded => StatusCode::PAYMENT_REQUIRED,
        ErrorCode::BudgetFault => StatusCode::LOCKED,
        ErrorCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(ErrorBody { error })).into_response()
}

/// The built web app inside the program (the `embedded-web` feature), as sorted `(path, bytes)`.
#[cfg(feature = "embedded-web")]
mod embedded {
    include!(concat!(env!("OUT_DIR"), "/web_app.rs"));
}
#[cfg(feature = "embedded-web")]
static EMBEDDED: Option<&[(&str, &[u8])]> = Some(embedded::FILES);
#[cfg(not(feature = "embedded-web"))]
static EMBEDDED: Option<&[(&str, &[u8])]> = None;

/// Serves the built web app for every other path, with `index.html` for paths that are not
/// files so the app's own routes (such as `/pair`) work. `web_dir` is a folder that holds the
/// app; `None` is the app inside the program. Without either, a placeholder.
pub(crate) fn with_web_app(api: Router, web_dir: Option<&Path>) -> Router {
    match (web_dir, EMBEDDED) {
        (Some(web_dir), _) if web_dir.join("index.html").is_file() => {
            let web_dir = web_dir.to_path_buf();
            api.fallback(axum::routing::any(move |uri: Uri| {
                let web_dir = web_dir.clone();
                async move { serve_web_file(&web_dir, uri).await }
            }))
        }
        (None, Some(files)) => api.fallback(axum::routing::any(move |uri: Uri| async move {
            serve_embedded(files, &uri)
        })),
        _ => api.fallback(|| async { Html(PLACEHOLDER) }),
    }
}

/// The app inside the program, answered exactly as [`serve_web_file`] answers for a folder that
/// holds the same files.
fn serve_embedded(files: &'static [(&'static str, &'static [u8])], uri: &Uri) -> Response {
    let mut parts = Vec::new();
    for part in Path::new(uri.path().trim_start_matches('/')).components() {
        match part {
            std::path::Component::Normal(part) => match part.to_str() {
                Some(part) => parts.push(part),
                None => return StatusCode::NOT_FOUND.into_response(),
            },
            _ => return StatusCode::NOT_FOUND.into_response(),
        }
    }
    let find = |name: &str| files.iter().find(|(path, _)| *path == name);
    // A path ending in `/` is a folder, never a file, as for the folder.
    let file = if uri.path().ends_with('/') {
        None
    } else {
        find(&parts.join("/"))
    };
    let Some((name, bytes)) = file.or_else(|| find("index.html")) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let extension = Path::new(name).extension().and_then(|ext| ext.to_str());
    Response::builder()
        .header(header::CONTENT_TYPE, content_type(extension))
        .header(header::CONTENT_LENGTH, bytes.len())
        .body(Body::from(*bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn serve_web_file(web_dir: &Path, uri: Uri) -> Response {
    let Ok(root) = tokio::fs::canonicalize(web_dir).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut relative = Path::new(uri.path().trim_start_matches('/')).to_path_buf();
    if relative
        .components()
        .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    // A path ending in `/` names a folder, never a file. Linux and Windows refuse to resolve
    // `file/` by themselves; macOS resolves it to the file, so say it here and every system
    // answers alike (and as the app inside the program does).
    let names_folder = uri.path().ends_with('/');
    let mut target = web_dir.join(&relative);
    let canonical = tokio::fs::canonicalize(&target).await;
    let resolved = match canonical {
        Ok(path) if path.starts_with(&root) && path.is_file() && !names_folder => path,
        Ok(path) if !path.starts_with(&root) => return StatusCode::NOT_FOUND.into_response(),
        Ok(_) => {
            relative = Path::new("index.html").to_path_buf();
            target = web_dir.join(relative);
            match tokio::fs::canonicalize(target).await {
                Ok(path) if path.starts_with(&root) && path.is_file() => path,
                _ => return StatusCode::NOT_FOUND.into_response(),
            }
        }
        Err(_) => {
            relative = Path::new("index.html").to_path_buf();
            target = web_dir.join(relative);
            match tokio::fs::canonicalize(target).await {
                Ok(path) if path.starts_with(&root) && path.is_file() => path,
                _ => return StatusCode::NOT_FOUND.into_response(),
            }
        }
    };
    let file = match tokio::fs::File::open(&resolved).await {
        Ok(file) => file,
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };
    // The length is the header only. The body is the file, read as it is sent.
    let content_length = match file.metadata().await {
        Ok(metadata) => metadata.len(),
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };
    let content_type = content_type(resolved.extension().and_then(|ext| ext.to_str()));
    Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, content_length)
        .body(Body::from_stream(ReaderStream::new(file)))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn content_type(extension: Option<&str>) -> &'static str {
    match extension {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use http_body::Body as HttpBody;
    use http_body_util::BodyExt;

    /// `Body::from(bytes)` reports an exact length. A file stream does not, so this fails if the
    /// handler reads the whole file into memory first.
    #[tokio::test]
    async fn a_static_file_is_streamed() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = vec![7_u8; 256 * 1024];
        std::fs::write(dir.path().join("app.js"), &bytes).unwrap();

        let response = super::serve_web_file(dir.path(), "/app.js".parse().unwrap()).await;

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let body = response.into_body();
        assert_eq!(
            HttpBody::size_hint(&body).exact(),
            None,
            "a streamed file has no exact size hint"
        );
        let collected = body.collect().await.unwrap().to_bytes();
        assert_eq!(&collected[..], &bytes[..]);
    }

    /// The app inside the program answers every path as a folder holding the same files does.
    #[tokio::test]
    async fn the_embedded_app_answers_like_the_folder() {
        static FILES: &[(&str, &[u8])] = &[
            ("assets/index-B4x9qZ.js", b"console.log('app')"),
            ("assets/ridge.webp", b"RIFF"),
            ("fonts/figtree.woff2", b"wOF2"),
            ("index.html", b"<h1>the app</h1>"),
            ("sw.js", b"self.addEventListener('fetch', () => {})"),
        ];
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in FILES {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let paths = [
            "/",
            "/index.html",
            "/assets/index-B4x9qZ.js",
            "/assets/index-B4x9qZ.js/",
            "/assets/ridge.webp",
            "/fonts/figtree.woff2",
            "/sw.js",
            "/pair",
            "/companies/0190/tasks",
            "/assets",
            "/assets/missing-123.js",
            "/../index.html",
            "/assets/../sw.js",
        ];
        for path in paths {
            let uri: axum::http::Uri = path.parse().unwrap();
            let embedded = super::serve_embedded(FILES, &uri);
            let folder = super::serve_web_file(dir.path(), uri).await;
            assert_eq!(embedded.status(), folder.status(), "{path}");
            for name in [
                axum::http::header::CONTENT_TYPE,
                axum::http::header::CONTENT_LENGTH,
                axum::http::header::CACHE_CONTROL,
            ] {
                assert_eq!(
                    embedded.headers().get(&name),
                    folder.headers().get(&name),
                    "{path}: {name}"
                );
            }
            let embedded = embedded.into_body().collect().await.unwrap().to_bytes();
            let folder = folder.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(embedded, folder, "{path}");
        }
        let ridge = super::serve_embedded(FILES, &"/assets/ridge.webp".parse().unwrap());
        assert_eq!(
            ridge.headers()[axum::http::header::CONTENT_TYPE],
            "image/webp"
        );
        let font = super::serve_embedded(FILES, &"/fonts/figtree.woff2".parse().unwrap());
        assert_eq!(
            font.headers()[axum::http::header::CONTENT_TYPE],
            "font/woff2"
        );
        let route = super::serve_embedded(FILES, &"/pair".parse().unwrap());
        let route = route.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&route[..], b"<h1>the app</h1>", "app routes get index.html");
    }

    #[tokio::test]
    async fn a_font_is_served_as_a_font() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("figtree.woff2"), b"wOF2").unwrap();

        let response = super::serve_web_file(dir.path(), "/figtree.woff2".parse().unwrap()).await;

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(
            response.headers()[axum::http::header::CONTENT_TYPE],
            "font/woff2"
        );
    }
}
