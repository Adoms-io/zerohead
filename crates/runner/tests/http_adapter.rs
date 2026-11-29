//! Integration tests for the `http` adapter against a local axum test server.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{any, post};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Mutex, Notify};
use url::Url;
use zerohead_runner::http::{MAX_RESPONSE_BYTES, may_send_token};
use zerohead_runner::{
    AdapterKind, McpEndpoint, RunEvent, RunHandle, RunOutcome, RunSpec, adapter,
};

const PATIENCE: Duration = Duration::from_secs(30);
const MCP_TOKEN: &str = "sekret-mcp-token-9f3c";
const HEADER_SECRET: &str = "Bearer top-secret-api-key-9f3c";
/// The shape of a real per-run token: 64 hex characters.
const LONG_TOKEN: &str = "7f3a9c1e5b2d48a07f3a9c1e5b2d48a07f3a9c1e5b2d48a07f3a9c1e5b2d48a0";

#[derive(Default)]
struct ServerState {
    last_body: Mutex<Option<Value>>,
    last_auth: Mutex<Option<String>>,
    /// Requests that reached a redirect target, whatever the method.
    redirect_hits: AtomicUsize,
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
            .route("/redirect/{code}", post(redirect))
            .route("/redirect-away/{code}/{port}", post(redirect_away))
            .route("/redirect-target", any(redirect_target))
            .route("/oversized", post(oversized))
            .route("/error-long", post(error_long))
            .route("/error-read-cut/{kind}", post(error_read_cut))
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

fn redirect_status(code: u16) -> StatusCode {
    StatusCode::from_u16(code).unwrap()
}

async fn redirect(Path(code): Path<u16>) -> impl IntoResponse {
    (
        redirect_status(code),
        [(header::LOCATION, "/redirect-target")],
        "moved",
    )
}

/// Redirects to another host name (`localhost`, not `127.0.0.1`) and port.
async fn redirect_away(Path((code, port)): Path<(u16, u16)>) -> impl IntoResponse {
    (
        redirect_status(code),
        [(
            header::LOCATION,
            format!("http://localhost:{port}/redirect-target"),
        )],
        "moved",
    )
}

/// Any method: a followed 302 or 303 turns the POST into a GET, and must still be seen.
async fn redirect_target(State(state): State<Arc<ServerState>>) -> impl IntoResponse {
    state.redirect_hits.fetch_add(1, Ordering::SeqCst);
    (StatusCode::OK, "should not be reached")
}

/// An error body that puts the MCP token across the 4 KiB cut of the stored snippet.
async fn error_long() -> impl IntoResponse {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        format!("{}{MCP_TOKEN}", "a".repeat(4096 - 5)),
    )
}

/// The secret a read-cut error body is made of, and the longest secret of the run that uses it.
fn read_cut_secret(kind: &str) -> (&'static str, usize) {
    match kind {
        "token" => (MCP_TOKEN, HEADER_SECRET.len()),
        "long" => (LONG_TOKEN, LONG_TOKEN.len()),
        _ => (HEADER_SECRET, HEADER_SECRET.len()),
    }
}

/// An error body full of whole copies of a secret, with one more copy that starts 8 bytes before
/// the point where the adapter stops reading. Redaction shrinks the rest far under the 4 KiB cap,
/// so only a strip at the read cut can remove the fragment of the last copy.
async fn error_read_cut(Path(kind): Path<String>) -> impl IntoResponse {
    let (secret, longest) = read_cut_secret(&kind);
    let limit = 4096 + longest;
    let mut body = String::new();
    while body.len() + secret.len() + 10 <= limit - 8 {
        body.push_str(secret);
        body.push_str(&"a".repeat(10));
    }
    body.push_str(&"a".repeat(limit - 8 - body.len()));
    body.push_str(secret);
    body.push_str(&"a".repeat(1000));
    (StatusCode::INTERNAL_SERVER_ERROR, body)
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
    spec_with_token(url, timeout, MCP_TOKEN)
}

fn spec_with_token(url: String, timeout: Duration, token: &str) -> RunSpec {
    RunSpec {
        run_id: "run-http-1".into(),
        agent_id: "agent-7".into(),
        task_id: Some("task-42".into()),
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
            token: token.into(),
        }),
        env: Vec::new(),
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
async fn redirects_are_never_followed_whatever_the_status_or_the_host() {
    let server = TestHttpServer::start().await;
    let other = TestHttpServer::start().await;
    for code in [301u16, 302, 303, 307, 308] {
        for (label, url) in [
            ("same host", server.url(&format!("/redirect/{code}"))),
            (
                "another host",
                server.url(&format!("/redirect-away/{code}/{}", other.addr.port())),
            ),
        ] {
            let events = all_events(start(spec(url, PATIENCE)).await).await;
            let rendered = format!("{events:?}");
            assert!(!rendered.contains(MCP_TOKEN), "{code} {label}: {rendered}");
            assert!(
                matches!(
                    events.last(),
                    Some(RunEvent::Finished {
                        outcome: RunOutcome::Failed,
                        error: Some(error),
                        ..
                    }) if error == &format!("HTTP {code} redirect not followed")
                ),
                "{code} {label}: {events:?}"
            );
        }
    }
    // Neither the target on this server nor the one on the other host was ever requested.
    assert_eq!(server.state.redirect_hits.load(Ordering::SeqCst), 0);
    assert_eq!(other.state.redirect_hits.load(Ordering::SeqCst), 0);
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

/// A server that answers with a chunked body and no `Content-Length`, `total` bytes in frames of
/// `frame` bytes. It stops writing when the client goes away.
async fn chunked_server(total: usize, frame: usize) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        // Read the request head; the body does not matter.
        let mut seen = Vec::new();
        let mut buf = [0u8; 1024];
        while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
            match socket.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => seen.extend_from_slice(&buf[..n]),
            }
        }
        let head =
            "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ntransfer-encoding: chunked\r\n\r\n";
        if socket.write_all(head.as_bytes()).await.is_err() {
            return;
        }
        let mut sent = 0;
        while sent < total {
            let size = frame.min(total - sent);
            let mut chunk = format!("{size:x}\r\n").into_bytes();
            chunk.extend(std::iter::repeat_n(b'a', size));
            chunk.extend_from_slice(b"\r\n");
            if socket.write_all(&chunk).await.is_err() {
                return;
            }
            sent += size;
        }
        let _ = socket.write_all(b"0\r\n\r\n").await;
    });
    addr
}

#[tokio::test]
async fn a_chunked_body_with_no_content_length_is_capped_too() {
    // Twice the cap, in 8 KiB frames, so only the running count can stop it.
    let addr = chunked_server(2 * MAX_RESPONSE_BYTES, 8 * 1024).await;
    let events = all_events(start(spec(format!("http://{addr}/run"), PATIENCE)).await).await;
    assert!(
        matches!(
            events.last(),
            Some(RunEvent::Finished {
                outcome: RunOutcome::Failed,
                error: Some(error),
                ..
            }) if error == "response exceeded 1 MiB limit"
        ),
        "{:?}",
        events.last()
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, RunEvent::Text { .. })),
        "no part of an oversized body is kept"
    );

    // Just under the cap is fine.
    let addr = chunked_server(MAX_RESPONSE_BYTES, 8 * 1024).await;
    let events = all_events(start(spec(format!("http://{addr}/run"), PATIENCE)).await).await;
    assert!(
        matches!(
            events.last(),
            Some(RunEvent::Finished {
                outcome: RunOutcome::Succeeded,
                ..
            })
        ),
        "{:?}",
        events.last().map(|event| format!("{event:?}").len())
    );
}

#[tokio::test]
async fn an_error_snippet_cut_inside_a_secret_keeps_no_part_of_it() {
    let server = TestHttpServer::start().await;
    let events = all_events(start(spec(server.url("/error-long"), PATIENCE)).await).await;
    let Some(RunEvent::Finished {
        outcome: RunOutcome::Failed,
        error: Some(error),
        ..
    }) = events.last()
    else {
        panic!("{events:?}");
    };
    assert!(error.starts_with("HTTP 500: aaaa"), "{}", &error[..30]);
    // The token began 5 bytes before the cut. No prefix of it may remain.
    for len in 3..=MCP_TOKEN.len() {
        assert!(!error.contains(&MCP_TOKEN[..len]), "{}", &MCP_TOKEN[..len]);
    }
    assert!(error.len() <= "HTTP 500: ".len() + 4096);
}

#[tokio::test]
async fn a_secret_cut_by_the_read_limit_keeps_no_part_of_it_even_when_redaction_shrinks_the_text() {
    let server = TestHttpServer::start().await;
    // The run's secrets are its MCP token and its header value. Each is tried as the cut one.
    for (kind, token, secret) in [
        ("token", MCP_TOKEN, MCP_TOKEN),
        ("long", LONG_TOKEN, LONG_TOKEN),
        ("header", MCP_TOKEN, HEADER_SECRET),
    ] {
        let url = server.url(&format!("/error-read-cut/{kind}"));
        let events = all_events(start(spec_with_token(url, PATIENCE, token)).await).await;
        let Some(RunEvent::Finished {
            outcome: RunOutcome::Failed,
            error: Some(error),
            ..
        }) = events.last()
        else {
            panic!("{kind}: {events:?}");
        };
        assert!(
            error.contains("[redacted]"),
            "{kind}: the copies are replaced"
        );
        assert!(
            error.len() < 4096,
            "{kind}: redaction must shrink it ({})",
            error.len()
        );
        for len in 3..=secret.len() {
            assert!(
                !error.contains(&secret[..len]),
                "{kind}: {}",
                &secret[..len]
            );
        }
    }
}

#[tokio::test]
async fn slow_server_hits_the_run_timeout() {
    let server = TestHttpServer::start().await;
    // No wall-clock upper bound: a slow machine only makes this take longer. The sleep in the
    // adapter cannot end before the timeout, and `all_events` still stops a hang.
    let started = Instant::now();
    let events = all_events(start(spec(server.url("/slow"), Duration::from_secs(1))).await).await;
    assert!(started.elapsed() >= Duration::from_secs(1));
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
    // A run timeout far past anything the test waits for: a cancel that is ignored would hang
    // until `all_events` gives up, instead of racing a clock.
    let run = start(spec(server.url("/slow"), Duration::from_secs(600))).await;
    tokio::time::timeout(PATIENCE, server.state.slow_started.notified())
        .await
        .expect("server never received the request");
    run.cancel.cancel();
    let events = all_events(run).await;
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

/// The proxy test sets proxy variables, and the workspace forbids `unsafe` (so no `set_var`). It
/// runs itself again as a child process with those variables set; this is the child's half.
const PROXY_CHILD: &str = "ZEROHEAD_TEST_PROXY_CHILD";

#[tokio::test]
async fn proxy_child() {
    if std::env::var_os(PROXY_CHILD).is_none() {
        return;
    }
    for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        assert!(std::env::var_os(name).is_some(), "{name} is not set");
    }
    assert!(std::env::var_os("NO_PROXY").is_none() && std::env::var_os("no_proxy").is_none());
    let server = TestHttpServer::start().await;
    let events = all_events(start(spec(server.url("/ok-json"), PATIENCE)).await).await;
    assert!(
        matches!(
            events.last(),
            Some(RunEvent::Finished {
                outcome: RunOutcome::Succeeded,
                ..
            })
        ),
        "{events:?}"
    );
    // The real server got the request, with the token: the run did not go through the proxy.
    let body = server.state.last_body.lock().await.clone().unwrap();
    assert_eq!(body["mcp"]["token"], MCP_TOKEN);
}

#[test]
fn a_proxy_from_the_environment_never_sees_the_request_or_the_token() {
    use std::io::Read;
    use std::net::TcpListener;

    // A "proxy" that records everything it is sent and answers 502.
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_url = format!("http://{}", proxy.local_addr().unwrap());
    proxy.set_nonblocking(true).unwrap();
    let received = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let sink = {
        let (received, stop) = (Arc::clone(&received), Arc::clone(&stop));
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let Ok((mut socket, _)) = proxy.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_millis(500)))
                    .unwrap();
                let mut buf = [0u8; 4096];
                while let Ok(n) = socket.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    received.lock().unwrap().extend_from_slice(&buf[..n]);
                    if received
                        .lock()
                        .unwrap()
                        .windows(4)
                        .any(|w| w == b"\r\n\r\n")
                    {
                        break;
                    }
                }
                use std::io::Write;
                let _ = socket.write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n");
            }
        })
    };

    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "proxy_child", "--nocapture", "--test-threads=1"])
        .env(PROXY_CHILD, "1")
        .env("HTTP_PROXY", &proxy_url)
        .env("HTTPS_PROXY", &proxy_url)
        .env("ALL_PROXY", &proxy_url)
        .env("http_proxy", &proxy_url)
        .env("https_proxy", &proxy_url)
        .env("all_proxy", &proxy_url)
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .output()
        .unwrap();
    stop.store(true, Ordering::SeqCst);
    sink.join().unwrap();

    let received = String::from_utf8_lossy(&received.lock().unwrap()).into_owned();
    assert!(
        received.is_empty(),
        "the proxy was sent a request:\n{received}"
    );
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
