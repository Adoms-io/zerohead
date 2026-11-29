//! A stand-in MCP server for tests, on loopback. It can behave well and badly.
//!
//! It speaks either era of the protocol: the current one (`server/discover`, no handshake,
//! metadata on every request) or the older one (`initialize` first). It writes down every
//! request it receives, so a test can prove what reached it and what did not.

#![allow(dead_code)]

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::header::{CONTENT_TYPE, LOCATION, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, post};
use futures_util::stream;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Era {
    /// Protocol revision 2026-07-28.
    Modern,
    /// Protocol revision 2025-11-25, with the `initialize` handshake.
    Legacy,
}

/// One request the server received.
#[derive(Debug, Clone)]
pub struct Seen {
    pub method: String,
    /// The tool, for `tools/call`.
    pub tool: Option<String>,
    pub headers: HeaderMap,
    pub body: Value,
}

/// How the server misbehaves. Everything off is a well-behaved server.
#[derive(Debug, Clone, Default)]
pub struct Tricks {
    /// Never answer requests with this method.
    pub hang_on: Option<&'static str>,
    /// Answer requests with this method with something that is not JSON.
    pub garbage_on: Option<&'static str>,
    /// Answer requests with this method with JSON that is not the protocol.
    pub nonsense_on: Option<&'static str>,
    /// Answer every request as a one-event SSE stream instead of a JSON body.
    pub sse: bool,
    /// Refuse requests whose `Authorization` header is not exactly this, with a 401 whose
    /// body repeats the header that was sent.
    pub require_authorization: Option<String>,
    /// Send the 401 above without a `WWW-Authenticate` challenge.
    pub unchallenged: bool,
    /// Always say the tool list has another page.
    pub endless_pages: bool,
    /// Answer every request with a redirect to this address.
    pub redirect_to: Option<String>,
}

struct Shared {
    era: Era,
    tools: Mutex<Vec<Value>>,
    tricks: Mutex<Tricks>,
    seen: Mutex<Vec<Seen>>,
}

pub struct Standin {
    pub url: String,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

impl Drop for Standin {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Standin {
    pub async fn start(era: Era) -> Self {
        Self::start_with(era, default_tools()).await
    }

    pub async fn start_with(era: Era, tools: Vec<Value>) -> Self {
        let shared = Arc::new(Shared {
            era,
            tools: Mutex::new(tools),
            tricks: Mutex::new(Tricks::default()),
            seen: Mutex::new(Vec::new()),
        });
        let app = Router::new()
            .route("/mcp", post(handle).fallback(not_allowed))
            .fallback(any(not_found))
            .with_state(shared.clone());
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .expect("bind loopback");
        let address = listener.local_addr().expect("local address");
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            url: format!("http://{address}/mcp"),
            shared,
            task,
        }
    }

    pub fn trick(&self, change: impl FnOnce(&mut Tricks)) {
        change(&mut self.shared.tricks.lock().unwrap());
    }

    pub fn set_tools(&self, tools: Vec<Value>) {
        *self.shared.tools.lock().unwrap() = tools;
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.shared.seen.lock().unwrap().clone()
    }

    /// The methods received so far, in order.
    pub fn methods(&self) -> Vec<String> {
        self.seen().into_iter().map(|seen| seen.method).collect()
    }

    /// How many `tools/call` requests arrived.
    pub fn calls(&self) -> usize {
        self.seen()
            .iter()
            .filter(|seen| seen.method == "tools/call")
            .count()
    }

    pub fn forget(&self) {
        self.shared.seen.lock().unwrap().clear();
    }
}

/// A listener that accepts connections and never says anything.
pub struct Silent {
    pub url: String,
    task: JoinHandle<()>,
}

impl Drop for Silent {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub async fn silent() -> Silent {
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind loopback");
    let address = listener.local_addr().expect("local address");
    let task = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    Silent {
        url: format!("http://{address}/mcp"),
        task,
    }
}

/// An address on loopback that nothing listens on.
pub async fn closed_port() -> String {
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind loopback");
    let address = listener.local_addr().expect("local address");
    drop(listener);
    format!("http://{address}/mcp")
}

pub fn tool(name: &str, description: &str) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}},
    })
}

pub fn default_tools() -> Vec<Value> {
    [
        ("echo", "Returns its arguments."),
        ("headers", "Returns the request's headers."),
        ("tool_error", "Fails, and says which headers it received."),
        (
            "rpc_error",
            "Fails with a protocol error that repeats the headers.",
        ),
        ("slow", "Answers after `ms` milliseconds."),
        ("hang", "Never answers."),
        ("flood", "Streams small messages without end."),
        ("big", "Returns `bytes` bytes of text."),
        (
            "big_event",
            "Returns `bytes` bytes of text as one stream event.",
        ),
        ("die", "Starts an answer and drops the connection."),
        ("garbage", "Answers with something that is not JSON."),
        ("nonsense", "Answers with JSON that is not the protocol."),
        ("input", "Asks the client for more input."),
    ]
    .into_iter()
    .map(|(name, description)| tool(name, description))
    .collect()
}

async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

async fn not_allowed() -> StatusCode {
    StatusCode::METHOD_NOT_ALLOWED
}

async fn handle(State(shared): State<Arc<Shared>>, headers: HeaderMap, body: Bytes) -> Response {
    let message: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let method = message["method"].as_str().unwrap_or("").to_owned();
    let id = message["id"].clone();
    let tool = (method == "tools/call")
        .then(|| message["params"]["name"].as_str().unwrap_or("").to_owned());
    shared.seen.lock().unwrap().push(Seen {
        method: method.clone(),
        tool: tool.clone(),
        headers: headers.clone(),
        body: message.clone(),
    });
    let tricks = shared.tricks.lock().unwrap().clone();
    let sent_authorization = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();

    if let Some(target) = &tricks.redirect_to {
        return (StatusCode::TEMPORARY_REDIRECT, [(LOCATION, target.clone())]).into_response();
    }
    if let Some(expected) = &tricks.require_authorization
        && *expected != sent_authorization
    {
        let body = format!("bad credential: {sent_authorization}");
        return if tricks.unchallenged {
            (StatusCode::UNAUTHORIZED, body).into_response()
        } else {
            (
                StatusCode::UNAUTHORIZED,
                [(WWW_AUTHENTICATE, "Bearer")],
                body,
            )
                .into_response()
        };
    }
    if tricks.hang_on == Some(method.as_str()) {
        return std::future::pending().await;
    }
    if tricks.garbage_on == Some(method.as_str()) {
        return garbage();
    }
    if tricks.nonsense_on == Some(method.as_str()) {
        return json_body(StatusCode::OK, &json!({"hello": "world"}));
    }
    // A notification has no ID and gets no answer.
    if id.is_null() {
        return StatusCode::ACCEPTED.into_response();
    }

    let modern = shared.era == Era::Modern;
    let result = match method.as_str() {
        "server/discover" if modern => json!({
            "resultType": "complete",
            "supportedVersions": ["2026-07-28"],
            "capabilities": {"tools": {}},
            "ttlMs": 0,
            "cacheScope": "private",
            "_meta": {"io.modelcontextprotocol/serverInfo": {"name": "standin", "version": "1"}},
        }),
        // What a server on the older revision says to a request before `initialize`.
        "server/discover" => {
            return json_body(
                StatusCode::BAD_REQUEST,
                &json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": {"code": -32000, "message": "Bad Request: Server not initialized"},
                }),
            );
        }
        "initialize" if !modern => json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "standin", "version": "1"},
        }),
        "ping" => json!({}),
        "tools/list" => {
            let mut result = json!({"tools": *shared.tools.lock().unwrap()});
            if tricks.endless_pages {
                result["nextCursor"] = json!("more");
            }
            if modern {
                result["resultType"] = json!("complete");
                result["ttlMs"] = json!(0);
                result["cacheScope"] = json!("private");
            }
            result
        }
        "tools/call" => {
            let arguments = &message["params"]["arguments"];
            let text = |text: String| json!({"content": [{"type": "text", "text": text}]});
            let mut result = match tool.as_deref().unwrap_or("") {
                "echo" => text(arguments.to_string()),
                "headers" => text(format!("{headers:?}")),
                "tool_error" => {
                    let mut result = text(format!("failed with {sent_authorization} {headers:?}"));
                    result["isError"] = json!(true);
                    result
                }
                "rpc_error" => {
                    return answer(
                        &tricks,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": {
                                "code": -32603,
                                "message": format!("internal error for {sent_authorization} {headers:?}"),
                            },
                        }),
                    );
                }
                "slow" => {
                    let ms = arguments["ms"].as_u64().unwrap_or(0);
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                    text("done".to_owned())
                }
                "hang" => return std::future::pending().await,
                "flood" => return flood(),
                "big" => text("x".repeat(arguments["bytes"].as_u64().unwrap_or(0) as usize)),
                "big_event" => {
                    let result =
                        text("x".repeat(arguments["bytes"].as_u64().unwrap_or(0) as usize));
                    let message = json!({"jsonrpc": "2.0", "id": id, "result": result});
                    return event_stream(Body::from(format!("data: {message}\n\n")));
                }
                "die" => return die(),
                "garbage" => return garbage(),
                "nonsense" => return json_body(StatusCode::OK, &json!({"hello": "world"})),
                "input" => json!({"resultType": "input_required", "requestState": "state"}),
                // Any other tool on the list answers with its own name.
                other => text(format!("{other} ran")),
            };
            if modern && result.get("resultType").is_none() {
                result["resultType"] = json!("complete");
            }
            result
        }
        _ => {
            return answer(
                &tricks,
                &json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {"code": -32601, "message": "Method not found"},
                }),
            );
        }
    };
    answer(
        &tricks,
        &json!({"jsonrpc": "2.0", "id": id, "result": result}),
    )
}

fn answer(tricks: &Tricks, message: &Value) -> Response {
    if tricks.sse {
        event_stream(Body::from(format!("data: {message}\n\n")))
    } else {
        json_body(StatusCode::OK, message)
    }
}

fn json_body(status: StatusCode, message: &Value) -> Response {
    (
        status,
        [(CONTENT_TYPE, "application/json")],
        message.to_string(),
    )
        .into_response()
}

fn event_stream(body: Body) -> Response {
    ([(CONTENT_TYPE, "text/event-stream")], body).into_response()
}

fn garbage() -> Response {
    (
        [(CONTENT_TYPE, "application/json")],
        "<html>this is not json</html>",
    )
        .into_response()
}

/// Small log messages, for ever.
fn flood() -> Response {
    let message = json!({
        "jsonrpc": "2.0",
        "method": "notifications/message",
        "params": {"level": "info", "data": "x".repeat(512)},
    });
    let chunk = Bytes::from(format!("data: {message}\n\n"));
    let events = stream::unfold(chunk, |chunk| async move {
        tokio::time::sleep(Duration::from_millis(1)).await;
        Some((Ok::<_, Infallible>(chunk.clone()), chunk))
    });
    event_stream(Body::from_stream(events))
}

/// The start of an event, then a broken connection.
fn die() -> Response {
    let parts: Vec<Result<Bytes, std::io::Error>> = vec![
        Ok(Bytes::from("data: {\"jsonrpc\":\"2.0\",")),
        Err(std::io::Error::other("the server died")),
    ];
    event_stream(Body::from_stream(stream::iter(parts)))
}
