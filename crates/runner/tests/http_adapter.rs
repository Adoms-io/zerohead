//! Integration tests for the `http` adapter against a local axum test server.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::post;
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify};
use url::Url;
use zerohead_runner::http::{MAX_RESPONSE_BYTES, may_send_token};
use zerohead_runner::{
    AdapterKind, McpEndpoint, RunEvent, RunHandle, RunOutcome, RunSpec, adapter,
};

const PATIENCE: Duration = Duration::from_secs(30);
const MCP_TOKEN: &str = "sekret-mcp-token-9f3c";
const HEADER_SECRET: &str = "Bearer top-secret-api-key-9f3c";

#[derive(Default)]
struct ServerState {
    last_body: Mutex<Option<Value>>,
    last_auth: Mutex<Option<String>>,
    redirect_followed: AtomicBool,
    slow_started: Notify,
}

struct TestHttpServer {
    addr: SocketAddr,
    state: Arc<ServerState>,
    handle: tokio::task::JoinHandle<()>,
}

impl TestHttpServer {
    async fn start() -> Self {
        let state = Arc::new(ServerState::default());
        let app = Router::new()
            .route("/ok-json", post(ok_json))
            .route("/ok-text", post(ok_text))
            .route("/echo-secrets", post(echo_secrets))
            .route("/error-500", post(error_500))
            .route("/redirect", post(redirect))
            .route("/redirect-target", post(redirect_target))
            .route("/oversized", post(oversized))
            .route("/slow", post(slow))
            .with_state(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            addr,
            state,
            handle,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }
}

impl Drop for TestHttpServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn ok_json(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    body: String,
) -> impl IntoResponse {
    *state.last_body.lock().await = serde_json::from_str(&body).ok();
    *state.last_auth.lock().await = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        json!({"result": "Done over HTTP."}).to_string(),
    )
}

async fn ok_text(body: String) -> impl IntoResponse {
    let parsed: Value = serde_json::from_str(&body).unwrap();
    (
        StatusCode::OK,
        format!("Echo: {}", parsed["prompt"].as_str().unwrap_or("")),
    )
}

async fn echo_secrets(headers: HeaderMap, body: String) -> impl IntoResponse {
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let token = parsed["mcp"]["token"].as_str().unwrap_or("");
    (StatusCode::OK, format!("leaked auth={auth} token={token}"))
}

async fn error_500(headers: HeaderMap) -> impl IntoResponse {
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        format!("backend failed for {auth}"),
    )
}

async fn redirect(State(state): State<Arc<ServerState>>) -> impl IntoResponse {
    let _ = state;
    (
        StatusCode::FOUND,
        [(header::LOCATION, "/redirect-target")],
        "moved",
    )
}

async fn redirect_target(State(state): State<Arc<ServerState>>) -> impl IntoResponse {
    state.redirect_followed.store(true, Ordering::SeqCst);
    (StatusCode::OK, "should not be reached")
}

async fn oversized() -> impl IntoResponse {
    let big = "a".repeat(MAX_RESPONSE_BYTES + 64);
    (StatusCode::OK, big)
}

async fn slow(State(state): State<Arc<ServerState>>) -> impl IntoResponse {
    state.slow_started.notify_one();
    tokio::time::sleep(Duration::from_secs(60)).await;
    (StatusCode::OK, "too late")
}

fn spec(url: String, timeout: Duration) -> RunSpec {
    RunSpec {
        run_id: "run-http-1".into(),
        adapter: AdapterKind::Http,
        config: json!({
            "url": url,
            "headers": {
                "Authorization": HEADER_SECRET,
            },
        }),
        cwd: PathBuf::from("/work/project"),
        prompt: "Do the work".into(),
        system_append: Some("Be concise.".into()),
        mcp: Some(McpEndpoint {
            url: "http://127.0.0.1:4747/mcp".into(),
            token: MCP_TOKEN.into(),
        }),
        env: vec![
            ("ZEROHEAD_TASK_ID".into(), "task-42".into()),
            ("ZEROHEAD_AGENT_ID".into(), "agent-7".into()),
        ],
        resume_session: None,
        timeout,
    }
}

async fn start(spec: RunSpec) -> RunHandle {
    adapter(AdapterKind::Http)
        .expect("http adapter")
        .start(spec)
        .await
        .unwrap()
}

async fn all_events(mut run: RunHandle) -> Vec<RunEvent> {
    let mut events = Vec::new();
    while let Some(event) = tokio::time::timeout(PATIENCE, run.events.recv())
        .await
        .expect("the run went quiet")
    {
        events.push(event);
    }
    events
}

#[tokio::test]
async fn posts_the_expected_json_body_and_reads_json_and_text_results() {
    let server = TestHttpServer::start().await;
    let events = all_events(start(spec(server.url("/ok-json"), PATIENCE)).await).await;
    assert_eq!(
        events,
        [
            RunEvent::Text {
                text: "Done over HTTP.".into(),
            },
            RunEvent::Finished {
                outcome: RunOutcome::Succeeded,
                exit_code: None,
                result_text: Some("Done over HTTP.".into()),
                error: None,
            },
        ]
    );
    let body = server.state.last_body.lock().await.clone().unwrap();
    assert_eq!(body["run_id"], "run-http-1");
    assert_eq!(body["prompt"], "Do the work");
    assert_eq!(body["system_append"], "Be concise.");
    assert_eq!(body["cwd"], "/work/project");
    assert_eq!(body["task_id"], "task-42");
    assert_eq!(body["agent_id"], "agent-7");
    assert_eq!(body["mcp"]["url"], "http://127.0.0.1:4747/mcp");
    assert_eq!(body["mcp"]["token"], MCP_TOKEN);
    assert_eq!(
        server.state.last_auth.lock().await.as_deref(),
        Some(HEADER_SECRET)
    );

    let text_events = all_events(start(spec(server.url("/ok-text"), PATIENCE)).await).await;
    assert_eq!(
        text_events.last().unwrap(),
        &RunEvent::Finished {
            outcome: RunOutcome::Succeeded,
            exit_code: None,
            result_text: Some("Echo: Do the work".into()),
            error: None,
        }
    );
}

#[tokio::test]
async fn status_500_fails_with_redacted_error() {
    let server = TestHttpServer::start().await;
    let events = all_events(start(spec(server.url("/error-500"), PATIENCE)).await).await;
    let rendered = format!("{events:?}");
    assert!(!rendered.contains(HEADER_SECRET), "{rendered}");
    assert!(!rendered.contains(MCP_TOKEN), "{rendered}");
    assert_eq!(
        events.last().unwrap(),
        &RunEvent::Finished {
            outcome: RunOutcome::Failed,
            exit_code: None,
            result_text: None,
            error: Some("HTTP 500: backend failed for [redacted]".into()),
        }
    );
}

#[tokio::test]
async fn redirects_are_never_followed() {
    let server = TestHttpServer::start().await;
    let events = all_events(start(spec(server.url("/redirect"), PATIENCE)).await).await;
    assert!(!server.state.redirect_followed.load(Ordering::SeqCst));
    assert!(matches!(
        events.last(),
        Some(RunEvent::Finished {
            outcome: RunOutcome::Failed,
            error: Some(error),
            ..
        }) if error.contains("302") && error.contains("redirect")
    ));
}

#[tokio::test]
async fn oversized_response_body_is_rejected() {
    let server = TestHttpServer::start().await;
    let events = all_events(start(spec(server.url("/oversized"), PATIENCE)).await).await;
    assert!(matches!(
        events.last(),
        Some(RunEvent::Finished {
            outcome: RunOutcome::Failed,
            error: Some(error),
            ..
        }) if error.contains("1 MiB")
    ));
}

#[tokio::test]
async fn slow_server_hits_the_run_timeout() {
    let server = TestHttpServer::start().await;
    let started = Instant::now();
    let events = all_events(start(spec(server.url("/slow"), Duration::from_secs(1))).await).await;
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(
        events.last().unwrap(),
        &RunEvent::Finished {
            outcome: RunOutcome::TimedOut,
            exit_code: None,
            result_text: None,
            error: Some("timed out after 1 s".into()),
        }
    );
}

#[tokio::test]
async fn cancel_aborts_an_in_flight_request() {
    let server = TestHttpServer::start().await;
    let run = start(spec(server.url("/slow"), PATIENCE)).await;
    tokio::time::timeout(Duration::from_secs(5), server.state.slow_started.notified())
        .await
        .expect("server never received the request");
    let started = Instant::now();
    run.cancel.cancel();
    let events = all_events(run).await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(
        events.last().unwrap(),
        &RunEvent::Finished {
            outcome: RunOutcome::Cancelled,
            exit_code: None,
            result_text: None,
            error: Some("cancelled".into()),
        }
    );
}

#[tokio::test]
async fn header_values_and_mcp_token_are_redacted_from_response_events() {
    let server = TestHttpServer::start().await;
    let events = all_events(start(spec(server.url("/echo-secrets"), PATIENCE)).await).await;
    let rendered = format!("{events:?}");
    assert!(!rendered.contains(HEADER_SECRET), "{rendered}");
    assert!(!rendered.contains(MCP_TOKEN), "{rendered}");
    assert!(events.iter().any(|event| {
        matches!(event, RunEvent::Text { text } if text == "leaked auth=[redacted] token=[redacted]")
    }));
}

#[test]
fn plain_http_non_loopback_withholds_token_decision() {
    assert!(!may_send_token(
        &Url::parse("http://remote.example.com/agent").unwrap()
    ));
    assert!(may_send_token(
        &Url::parse("https://remote.example.com/agent").unwrap()
    ));
    assert!(may_send_token(
        &Url::parse("http://127.0.0.1:4747/agent").unwrap()
    ));
    assert!(may_send_token(
        &Url::parse("http://localhost:4747/agent").unwrap()
    ));
    assert!(may_send_token(
        &Url::parse("http://[::1]:4747/agent").unwrap()
    ));
}
