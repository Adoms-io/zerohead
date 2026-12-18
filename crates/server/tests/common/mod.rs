//! Shared by the server's integration tests: a server on a free port with a temp data directory,
//! a WebSocket client for the client protocol, and a small HTTP client.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use zerohead_core::{AdapterKind, RpcError, RunEvent, RunOutcome};
use zerohead_engine::EngineConfig;
use zerohead_runner::{AgentAdapter, CancelHandle, RunHandle, RunSpec, RunnerError};
use zerohead_server::{Config, PAIRING_CODE_LIFETIME, PushMessage, PushTransport, Server};

/// The push sender every test server starts with, so no test can reach a real push service.
/// A test that looks at pushes puts its own recorder in `Config::push`.
struct NoPush;

impl PushTransport for NoPush {
    fn send(&self, _: &PushMessage) -> Result<u16, String> {
        Err("tests do not contact push services".into())
    }
}

/// No test should ever wait longer than this for anything.
pub const PATIENCE: Duration = Duration::from_secs(30);

pub struct TestServer {
    pub server: Server,
    pub dir: tempfile::TempDir,
}

impl TestServer {
    /// A server with the real adapters and a fast scheduler, and every harness connected (to the
    /// stand-in program, by the same `connect` the owner's button runs).
    pub async fn start() -> Self {
        Self::start_with(|_| {}).await
    }

    pub async fn start_with(configure: impl FnOnce(&mut Config)) -> Self {
        let server = Self::start_unconnected_with(configure).await;
        server.connect_harnesses().await;
        server
    }

    /// Connects Claude Code, Codex, Cursor, OpenCode and Pi, each with the stand-in program.
    pub async fn connect_harnesses(&self) {
        let fake = zerohead_fake_agent::binary_path();
        for kind in zerohead_runner::harness::HARNESSES {
            self.server
                .harnesses()
                .connect(kind, fake.to_str())
                .await
                .unwrap_or_else(|error| panic!("could not connect {kind:?}: {error}"));
        }
    }

    /// A server where nothing is connected yet, as after an update.
    pub async fn start_unconnected() -> Self {
        Self::start_unconnected_with(|_| {}).await
    }

    pub async fn start_unconnected_with(configure: impl FnOnce(&mut Config)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config {
            home: dir.path().join("data"),
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            web_dir: Some(dir.path().join("no-web-app")),
            allowed_hosts: Vec::new(),
            engine: EngineConfig {
                tick: Duration::from_millis(20),
                ..EngineConfig::default()
            },
            max_runs_override: None,
            push: Some(Arc::new(NoPush)),
            connect_url: None,
            update: Default::default(),
            harness: zerohead_server::harness::HarnessOptions {
                // Cursor's settings file goes here, never to the real home folder.
                home: Some(dir.path().join("home")),
                search: Some(Vec::new()),
                ..Default::default()
            },
            composio_cli: zerohead_server::ComposioCliOptions {
                search_path: false,
                ..Default::default()
            },
        };
        configure(&mut config);
        let server = Server::start(config).await.unwrap();
        Self { server, dir }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.server.address())
    }

    /// Pairs a new device the way the web app does and returns its token.
    pub async fn pair(&self, device_name: &str) -> String {
        let code = self
            .server
            .store()
            .create_pairing_code(PAIRING_CODE_LIFETIME)
            .unwrap();
        let body = json!({"code": code, "device_name": device_name});
        let (status, body) = post(&self.url("/api/pair"), None, body).await;
        assert_eq!(status, 200, "{body}");
        body["token"].as_str().unwrap().to_owned()
    }

    /// A socket that has not logged in.
    pub async fn connect(&self) -> Client {
        let url = format!("ws://{}/ws", self.server.address());
        let (socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        Client {
            socket,
            next_id: 0,
            events: VecDeque::new(),
        }
    }

    /// A socket of a freshly paired device, logged in.
    pub async fn client(&self) -> Client {
        let token = self.pair("Test device").await;
        let mut client = self.connect().await;
        client.ok("auth.login", json!({"token": token})).await;
        client
    }

    pub async fn stop(self) {
        tokio::time::timeout(PATIENCE, self.server.shutdown())
            .await
            .expect("shutdown hung");
    }
}

/// One thing read from a `/ws` socket.
pub enum IncomingFrame {
    Json(Value),
    Close { code: u16, reason: String },
}

/// A client of the protocol in design section 3.
pub struct Client {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    /// Events that arrived while waiting for a response.
    events: VecDeque<Value>,
}

impl Client {
    /// A client of a socket already open.
    #[allow(dead_code)]
    pub fn from_socket(socket: WebSocketStream<MaybeTlsStream<TcpStream>>) -> Self {
        Self {
            socket,
            next_id: 0,
            events: VecDeque::new(),
        }
    }

    /// Closes the socket.
    #[allow(dead_code)]
    pub async fn close(mut self) {
        let _ = self.socket.close(None).await;
    }

    /// Sends a request and waits for its response.
    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.next_id += 1;
        let id = self.next_id.to_string();
        let request = json!({"id": id, "method": method, "params": params});
        self.send_text(&request.to_string()).await;
        loop {
            let frame = self
                .frame()
                .await
                .expect("the server closed the connection");
            if frame.get("event").is_some() {
                self.events.push_back(frame);
                continue;
            }
            assert_eq!(
                frame["id"],
                id.as_str(),
                "responses come back in order: {frame}"
            );
            return match frame["ok"].as_bool() {
                Some(true) => Ok(frame["result"].clone()),
                Some(false) => Err(serde_json::from_value(frame["error"].clone()).unwrap()),
                None => panic!("not a response: {frame}"),
            };
        }
    }

    /// A call that must succeed.
    pub async fn ok(&mut self, method: &str, params: Value) -> Value {
        match self.call(method, params).await {
            Ok(result) => result,
            Err(error) => panic!("{method} failed: {error:?}"),
        }
    }

    /// A call that must fail; returns the error code.
    pub async fn fails(&mut self, method: &str, params: Value) -> String {
        match self.call(method, params).await {
            Ok(result) => panic!("{method} should have failed but returned {result}"),
            Err(error) => zerohead_core::enum_str(&error.code),
        }
    }

    pub async fn send_text(&mut self, text: &str) {
        self.socket.send(Message::text(text)).await.unwrap();
    }

    pub async fn send_binary(&mut self, bytes: Vec<u8>) {
        self.socket
            .send(Message::Binary(bytes.into()))
            .await
            .unwrap();
    }

    /// The next JSON text, or the close frame. Ping and pong are skipped.
    pub async fn incoming(&mut self) -> IncomingFrame {
        loop {
            let message = tokio::time::timeout(PATIENCE, self.socket.next())
                .await
                .expect("the server went quiet");
            match message {
                Some(Ok(Message::Text(text))) => {
                    return IncomingFrame::Json(
                        serde_json::from_str(text.as_str())
                            .unwrap_or_else(|error| panic!("not JSON: {error}: {text}")),
                    );
                }
                Some(Ok(Message::Close(frame))) => {
                    let (code, reason) = frame
                        .map(|frame| (u16::from(frame.code), frame.reason.to_string()))
                        .unwrap_or((1005, String::new()));
                    return IncomingFrame::Close { code, reason };
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                Some(Ok(other)) => panic!("unexpected frame: {other:?}"),
                Some(Err(error)) => panic!("socket error: {error}"),
                None => {
                    return IncomingFrame::Close {
                        code: 1006,
                        reason: "gone".into(),
                    };
                }
            }
        }
    }

    /// The next JSON frame, or `None` once the server has closed the connection.
    pub async fn frame(&mut self) -> Option<Value> {
        loop {
            let message = tokio::time::timeout(PATIENCE, self.socket.next())
                .await
                .expect("the server went quiet");
            match message {
                Some(Ok(Message::Text(text))) => {
                    return Some(serde_json::from_str(text.as_str()).unwrap());
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return None,
                Some(Ok(_)) => {}
            }
        }
    }

    /// The next event frame.
    pub async fn event(&mut self) -> Value {
        if let Some(event) = self.events.pop_front() {
            return event;
        }
        let frame = self
            .frame()
            .await
            .expect("the server closed the connection");
        assert!(
            frame.get("event").is_some(),
            "expected an event, got {frame}"
        );
        frame
    }

    /// Skips events until one with this name arrives.
    pub async fn event_named(&mut self, name: &str) -> Value {
        loop {
            let event = self.event().await;
            if event["event"] == name {
                return event;
            }
        }
    }

    /// Whether no event arrives within `wait`. A frame that does arrive is kept for the next
    /// `event()`, not dropped: a loop of `while !no_event_within(..) { event() }` would otherwise
    /// eat two events a turn and wait forever when an odd number was left. A closed connection
    /// counts as something happening, as before.
    pub async fn no_event_within(&mut self, wait: Duration) -> bool {
        if !self.events.is_empty() {
            return false;
        }
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            match tokio::time::timeout_at(deadline, self.socket.next()).await {
                Err(_) => return true,
                Ok(Some(Ok(Message::Text(text)))) => {
                    self.events
                        .push_back(serde_json::from_str(text.as_str()).unwrap());
                    return false;
                }
                // Pings and other control frames are not events.
                Ok(Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)))) => {}
                Ok(_) => return false,
            }
        }
    }
}

pub async fn post(url: &str, bearer: Option<&str>, body: Value) -> (u16, Value) {
    let (status, text) = post_text(url, bearer, body.to_string()).await;
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

/// POSTs a body and returns the status and the response text, whatever the status.
pub async fn post_text(url: &str, bearer: Option<&str>, body: String) -> (u16, String) {
    let url = url.to_owned();
    let bearer = bearer.map(str::to_owned);
    let request = move || {
        let mut request = agent()
            .post(&url)
            .header("Content-Type", "application/json");
        if let Some(bearer) = bearer {
            request = request.header("Authorization", format!("Bearer {bearer}"));
        }
        let mut response = request.send(body).unwrap();
        (
            response.status().as_u16(),
            response.body_mut().read_to_string().unwrap(),
        )
    };
    tokio::task::spawn_blocking(request).await.unwrap()
}

pub async fn get(url: &str) -> (u16, String) {
    let url = url.to_owned();
    let request = move || {
        let mut response = agent().get(&url).call().unwrap();
        (
            response.status().as_u16(),
            response.body_mut().read_to_string().unwrap(),
        )
    };
    tokio::task::spawn_blocking(request).await.unwrap()
}

fn agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(PATIENCE))
        .build();
    config.new_agent()
}

/// The `adapter_config` that makes the real `claude_code` adapter run the fake agent.
pub fn fake_agent(scenario: &str) -> Value {
    json!({
        "command": zerohead_fake_agent::binary_path(),
        "env": {"ZEROHEAD_FAKE_SCENARIO": scenario},
    })
}

/// An adapter that starts no process. Each run reports its `RunSpec` (with the run's tool
/// endpoint token) and then stays active until it is cancelled.
pub struct HoldingAdapter {
    started: mpsc::UnboundedSender<RunSpec>,
}

impl HoldingAdapter {
    /// Puts the adapter into a server's config and returns where its runs are reported.
    pub fn install(config: &mut Config) -> mpsc::UnboundedReceiver<RunSpec> {
        let (started, specs) = mpsc::unbounded_channel();
        let adapter = Arc::new(Self { started });
        config.engine.adapters = Arc::new(move |_| Ok(adapter.clone() as Arc<dyn AgentAdapter>));
        specs
    }
}

#[async_trait]
impl AgentAdapter for HoldingAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::ClaudeCode
    }

    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
        let _ = self.started.send(spec);
        let (sender, events) = mpsc::channel(4);
        let cancel = CancelHandle::new();
        let cancelled = cancel.clone();
        tokio::spawn(async move {
            let _ = sender.send(RunEvent::Started { pid: 1 }).await;
            let _ = sender
                .send(RunEvent::Text {
                    text: "holding".into(),
                })
                .await;
            cancelled.cancelled().await;
            let finished = RunEvent::Finished {
                outcome: RunOutcome::Cancelled,
                exit_code: None,
                result_text: None,
                error: Some("cancelled".into()),
            };
            let _ = sender.send(finished).await;
        });
        Ok(RunHandle { events, cancel })
    }
}

/// Waits for the next run the holding adapter starts.
pub async fn next_run(specs: &mut mpsc::UnboundedReceiver<RunSpec>) -> RunSpec {
    tokio::time::timeout(PATIENCE, specs.recv())
        .await
        .expect("no run started")
        .expect("the adapter is gone")
}
