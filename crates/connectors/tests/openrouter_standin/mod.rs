//! A stand-in OpenRouter on loopback for tests (`plan/15` §7): `GET /api/v1/key` only.
//!
//! It knows one key, made up by the test when it runs, and can be told to answer with a fault.
//! Nothing contacts the real OpenRouter.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// How the next answers go wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    None,
    Status(u16),
    DelayMs(u64),
    BadJson,
    NoData,
    Huge,
}

struct Inner {
    key: Mutex<String>,
    fault: Mutex<Fault>,
    calls: Mutex<u32>,
}

pub struct OpenRouterStandin {
    pub url: String,
    inner: Arc<Inner>,
    task: JoinHandle<()>,
}

impl OpenRouterStandin {
    pub async fn start(key: String) -> Self {
        let inner = Arc::new(Inner {
            key: Mutex::new(key),
            fault: Mutex::new(Fault::None),
            calls: Mutex::new(0),
        });
        let app = Router::new()
            .route("/api/v1/key", get(key_route))
            .with_state(inner.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self { url, inner, task }
    }

    pub fn set_fault(&self, fault: Fault) {
        *self.inner.fault.lock().unwrap() = fault;
    }

    /// The key OpenRouter knows now (a key revoked at OpenRouter: change it).
    pub fn set_key(&self, key: String) {
        *self.inner.key.lock().unwrap() = key;
    }

    pub fn calls(&self) -> u32 {
        *self.inner.calls.lock().unwrap()
    }
}

impl Drop for OpenRouterStandin {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn key_route(State(inner): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    *inner.calls.lock().unwrap() += 1;
    let fault = *inner.fault.lock().unwrap();
    match fault {
        Fault::Status(code) => {
            let status = StatusCode::from_u16(code).unwrap();
            return (
                status,
                Json(json!({"error": {"code": code, "message": "fault"}})),
            )
                .into_response();
        }
        Fault::DelayMs(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
        Fault::BadJson => return (StatusCode::OK, "<html>proxy</html>").into_response(),
        Fault::NoData => return Json(json!({"other": 1})).into_response(),
        Fault::Huge => return "x".repeat(200 * 1024).into_response(),
        Fault::None => {}
    }
    let expected = format!("Bearer {}", inner.key.lock().unwrap());
    let given = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok());
    if given != Some(expected.as_str()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": {"code": 401, "message": "No auth credentials found"}})),
        )
            .into_response();
    }
    // The real answer's label holds part of the key; zerohead never reads it.
    let label = inner
        .key
        .lock()
        .unwrap()
        .chars()
        .take(12)
        .collect::<String>();
    Json(json!({"data": {"label": label, "usage": 0, "limit": null, "is_free_tier": false}}))
        .into_response()
}
