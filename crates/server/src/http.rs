//! Plain HTTP: health, pairing and the web app.

use std::path::Path;

use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::{Json, Router};
use tower_http::services::{ServeDir, ServeFile};
use zerohead_core::rpc::{ErrorBody, Health, PairRequest, PairResponse};
use zerohead_core::{ErrorCode, RpcError};

use crate::AppState;

const PLACEHOLDER: &str = include_str!("placeholder.html");

pub(crate) async fn health() -> Json<Health> {
    Json(Health {
        ok: true,
        version: env!("CARGO_PKG_VERSION").to_owned(),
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
    let paired = tokio::task::spawn_blocking(move || {
        if !state.store.redeem_pairing_code(&request.code)? {
            return Ok(None);
        }
        state.store.add_device(&device_name).map(Some)
    })
    .await;
    match paired {
        Ok(Ok(Some((device, token)))) => {
            let device_id = device.id;
            Json(PairResponse { token, device_id }).into_response()
        }
        Ok(Ok(None)) => error(RpcError::unauthenticated(
            "the pairing code is wrong, already used or expired",
        )),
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
        ErrorCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(ErrorBody { error })).into_response()
}

/// Serves the built web app for every other path, with `index.html` for paths that are not
/// files so the app's own routes (such as `/pair`) work. Without a built app, a placeholder.
pub(crate) fn with_web_app(api: Router, web_dir: &Path) -> Router {
    if web_dir.join("index.html").is_file() {
        let index = ServeFile::new(web_dir.join("index.html"));
        api.fallback_service(ServeDir::new(web_dir).fallback(index))
    } else {
        api.fallback(|| async { Html(PLACEHOLDER) })
    }
}
