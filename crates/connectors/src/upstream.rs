//! The connection to one outside MCP server, on the official Rust SDK (`rmcp`).
//!
//! This is the only place a credential is used. A session lives for one operation: connect,
//! list the tools, maybe call one, close. Nothing is kept open between operations.
//!
//! All of it runs on a runtime of its own whose threads log nothing. The SDK prints every
//! message it receives at trace level, and a server can repeat a credential back, so the
//! only way to be sure no log line carries one is to give those threads no logger at all.
//! The same separation means a server that makes the SDK work hard, or panic, does so away
//! from the caller's threads.
//
// ponytail: one session per operation costs a handshake each time. Keep one session per
// connector if the delay ever matters; the HTTP connection itself is already reused.

use std::collections::HashMap;
use std::error::Error as StdError;
use std::fmt;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, ClientCapabilities, ClientConfig, Implementation,
    ProtocolVersion,
};
use rmcp::service::{ClientInitializeError, RunningService};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::common::client_side_sse::NeverRetry;
use rmcp::transport::streamable_http_client::{
    AuthRequiredError, HttpStatusError, InsufficientScopeError,
    StreamableHttpClientTransportConfig, StreamableHttpError,
};
use rmcp::{ClientLifecycleMode, RoleClient, ServiceError, serve_client_with_lifecycle};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use crate::catalog::{Catalog, catalog, catalog_composio};
use crate::composio::{COMPOSIO_BASE_URL, ComposioClient, normalize_composio_tool};
use crate::composio_cli::{self, Cli as ComposioCli};
use crate::config::{Connector, Limits};
use crate::secret::{Redactor, Shape};

const MAX_DETAIL: usize = 512;
/// How long closing a session may take before it is dropped instead.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Where an operation was when it stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Connect,
    List,
    Call,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// The stage took longer than its limit.
    TimedOut,
    /// The caller cancelled.
    Cancelled,
    /// The server refused the credential, or it has expired.
    Unauthorized,
    /// The server reported that the requested resource does not exist or is gone (HTTP 404/410).
    NotFound,
    /// The server could not be reached, or the connection broke.
    Unreachable,
    /// The server answered with something that is not the protocol, or with a protocol error.
    Protocol,
    /// The server sent more than the limits allow.
    TooLarge,
    /// The server asked for something this version does not do, such as input from a person.
    Unsupported,
}

/// Why talking to an outside server did not produce a result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub kind: FailureKind,
    pub stage: Stage,
    /// One line for people. It is zerohead's own wording, except after "the server said:",
    /// which quotes a protocol error the server sent, redacted and cut short.
    pub detail: String,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.detail)
    }
}

impl StdError for Failure {}

impl Failure {
    fn new(kind: FailureKind, stage: Stage, detail: impl Into<String>) -> Self {
        Self {
            kind,
            stage,
            detail: detail.into(),
        }
    }

    pub(crate) fn new_pub(kind: FailureKind, stage: Stage, detail: impl Into<String>) -> Self {
        Self::new(kind, stage, detail)
    }

    pub(crate) fn protocol(stage: Stage, detail: impl Into<String>) -> Self {
        Self::new(FailureKind::Protocol, stage, detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_panic_is_reported_in_the_stage_it_happened_in() {
        let upstream = Upstream::new(Limits::default()).unwrap();
        for stage in [Stage::Connect, Stage::List, Stage::Call] {
            let failure = upstream
                .quietly(|progress| async move {
                    progress.enter(stage);
                    panic!("the SDK fell over");
                    #[allow(unreachable_code)]
                    Ok(())
                })
                .await
                .unwrap_err();
            assert_eq!(
                (failure.kind, failure.stage),
                (FailureKind::Protocol, stage)
            );
            assert_eq!(
                failure.detail,
                "the connector's client stopped unexpectedly"
            );
        }
    }
}

/// The HTTP client every connector shares. It follows no redirects, so a credential is never
/// sent anywhere but the address the owner gave, and it uses no proxy.
pub(crate) fn http_client(limits: &Limits) -> Result<reqwest::Client, reqwest::Error> {
    // rustls needs a crypto provider chosen once per process. If the program already chose
    // one, that choice stands and this does nothing.
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(limits.connect_timeout)
        .user_agent(concat!("zerohead/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// Everything that talks to outside servers, on its own silent runtime.
#[derive(Clone)]
pub(crate) struct Upstream {
    inner: Arc<Inner>,
}

struct Inner {
    /// Taken out only to shut it down.
    runtime: Option<tokio::runtime::Runtime>,
    http: reqwest::Client,
    limits: Limits,
    composio_base_url: String,
    /// The `composio` program, when the server has found one. Empty: look on `PATH`.
    cli_program: Mutex<Option<std::path::PathBuf>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // Without waiting, so that dropping a gateway inside async code is allowed.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

impl fmt::Debug for Upstream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Upstream")
    }
}

/// The stage an operation is in, shared with whoever waits for it.
#[derive(Clone)]
struct Progress(Arc<Mutex<Stage>>);

impl Default for Progress {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Stage::Connect)))
    }
}

impl Progress {
    fn enter(&self, stage: Stage) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = stage;
    }

    fn stage(&self) -> Stage {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Stops the task when whoever waits for it goes away.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Upstream {
    pub(crate) fn new(limits: Limits) -> Result<Self, String> {
        Self::with_base(limits, COMPOSIO_BASE_URL.to_owned())
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn with_composio_base_url(
        limits: Limits,
        composio_base_url: String,
    ) -> Result<Self, String> {
        Self::with_base(limits, composio_base_url)
    }

    fn with_base(limits: Limits, composio_base_url: String) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("zerohead-connectors")
            .enable_all()
            .on_thread_start(|| {
                // Kept for the life of the thread: nothing these threads log goes anywhere.
                std::mem::forget(tracing::subscriber::set_default(
                    tracing::subscriber::NoSubscriber::default(),
                ));
            })
            .build()
            .map_err(|error| error.to_string())?;
        let http = http_client(&limits).map_err(|error| error.to_string())?;
        Ok(Self {
            inner: Arc::new(Inner {
                runtime: Some(runtime),
                http,
                limits,
                composio_base_url,
                cli_program: Mutex::new(None),
            }),
        })
    }

    /// The `composio` program tool calls use when a connector has no project key (`plan/28`).
    pub(crate) fn set_composio_cli_program(&self, path: std::path::PathBuf) {
        *self
            .inner
            .cli_program
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(path);
    }

    /// A Composio client sharing this gateway's HTTP client, limits and base address.
    pub(crate) fn composio_client(&self) -> ComposioClient {
        ComposioClient::with_http_and_base(
            self.inner.http.clone(),
            self.inner.composio_base_url.clone(),
            self.inner.limits.clone(),
        )
    }

    /// Runs `work` on the silent runtime and waits for it. `work` is given a [`Progress`]
    /// and says which stage it enters, so that a panic inside the SDK is reported in the stage
    /// it happened in.
    async fn quietly<T, W>(&self, work: impl FnOnce(Progress) -> W) -> Result<T, Failure>
    where
        T: Send + 'static,
        W: Future<Output = Result<T, Failure>> + Send + 'static,
    {
        let progress = Progress::default();
        let stopped = |progress: &Progress| {
            Failure::new(
                FailureKind::Protocol,
                progress.stage(),
                "the connector's client stopped unexpectedly",
            )
        };
        let Some(runtime) = &self.inner.runtime else {
            return Err(stopped(&progress));
        };
        let mut task = AbortOnDrop(runtime.spawn(work(progress.clone())));
        // A panic inside the SDK ends here, as a failed call.
        (&mut task.0)
            .await
            .unwrap_or_else(|_| Err(stopped(&progress)))
    }

    /// Connects, reads the tool list and closes.
    pub(crate) async fn catalog(
        &self,
        connector: &Connector,
        redactor: &Redactor,
        cancel: &CancellationToken,
    ) -> Result<Catalog, Failure> {
        self.catalog_filtered(connector, None, None, redactor, cancel)
            .await
    }

    /// Connects, reads the tool list (optionally narrowed by `tool_slugs` or `search` for
    /// Composio connectors) and closes.
    pub(crate) async fn catalog_filtered(
        &self,
        connector: &Connector,
        tool_slugs: Option<Vec<String>>,
        search: Option<String>,
        redactor: &Redactor,
        cancel: &CancellationToken,
    ) -> Result<Catalog, Failure> {
        let (inner, connector) = (self.inner.clone(), connector.clone());
        let (redactor, cancel) = (redactor.clone(), cancel.clone());
        self.quietly(|progress| async move {
            if let Some(target) = connector.composio() {
                progress.enter(Stage::List);
                let Some(api_key) = connector.credential() else {
                    let cli = checked_cli(&inner, &cancel).await?;
                    let raw = cli
                        .tools(&target.toolkit, search.as_deref(), &cancel)
                        .await
                        .map_err(cli_failure)?;
                    let normalized: Vec<Value> = raw.iter().map(normalize_composio_tool).collect();
                    return Ok(catalog_composio(
                        &connector.config().slug,
                        &normalized,
                        &inner.limits,
                        &redactor,
                    ));
                };
                let client = ComposioClient::with_http_and_base(
                    inner.http.clone(),
                    inner.composio_base_url.clone(),
                    inner.limits.clone(),
                );
                let raw = client
                    .list_tools_raw(
                        api_key,
                        target,
                        tool_slugs.as_deref(),
                        search.as_deref(),
                        &redactor,
                        &cancel,
                    )
                    .await?;
                let normalized: Vec<Value> = raw.iter().map(normalize_composio_tool).collect();
                return Ok(catalog_composio(
                    &connector.config().slug,
                    &normalized,
                    &inner.limits,
                    &redactor,
                ));
            }
            let (session, catalog) = inner
                .open(&connector, &redactor, &cancel, &progress)
                .await?;
            session.close().await;
            Ok(catalog)
        })
        .await
    }

    /// Connects, reads the tool list, and calls `tool` if the server lists it in a form
    /// that can be exposed. `None` means it does not, and nothing was called. Reading the
    /// list first on the same session is also what lets the SDK send the headers a tool's
    /// schema asks for.
    pub(crate) async fn call(
        &self,
        connector: &Connector,
        redactor: &Redactor,
        tool: &str,
        arguments: Map<String, Value>,
        cancel: &CancellationToken,
    ) -> Result<Option<Value>, Failure> {
        let (inner, connector, tool) = (self.inner.clone(), connector.clone(), tool.to_owned());
        let (redactor, cancel) = (redactor.clone(), cancel.clone());
        self.quietly(|progress| async move {
            if let Some(target) = connector.composio() {
                let Some(api_key) = connector.credential() else {
                    return cli_call(
                        &inner, &connector, target, &tool, arguments, &redactor, &cancel, &progress,
                    )
                    .await;
                };
                let client = ComposioClient::with_http_and_base(
                    inner.http.clone(),
                    inner.composio_base_url.clone(),
                    inner.limits.clone(),
                );
                progress.enter(Stage::List);
                let wanted = [tool.clone()];
                let raw = client
                    .list_tools_raw(api_key, target, Some(&wanted), None, &redactor, &cancel)
                    .await?;
                let normalized: Vec<Value> = raw.iter().map(normalize_composio_tool).collect();
                let listed = catalog_composio(
                    &connector.config().slug,
                    &normalized,
                    &inner.limits,
                    &redactor,
                );
                if !listed.tools.iter().any(|t| t.name == tool) {
                    return Ok(None);
                }
                if target.connected_account_id.is_none() {
                    return Err(Failure::new(
                        FailureKind::Unauthorized,
                        Stage::Connect,
                        "this toolkit is not signed in; connect or reconnect it in Connectors",
                    ));
                }
                progress.enter(Stage::Call);
                let out = client
                    .execute_tool_raw(api_key, target, &tool, arguments, &redactor, &cancel)
                    .await?;
                return Ok(Some(out));
            }
            let (session, catalog) = inner
                .open(&connector, &redactor, &cancel, &progress)
                .await?;
            if !catalog.tools.iter().any(|listed| listed.name == tool) {
                session.close().await;
                return Ok(None);
            }
            progress.enter(Stage::Call);
            let called = session
                .call(&tool, arguments, &inner.limits, &redactor, &cancel)
                .await;
            session.close().await;
            called.map(Some)
        })
        .await
    }
}

fn cli_failure(error: composio_cli::CliError) -> Failure {
    Failure::new_pub(FailureKind::Unreachable, Stage::Call, error.message)
}

fn composio_program(inner: &Inner) -> Result<ComposioCli, Failure> {
    let set = inner
        .cli_program
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let path = set.or_else(|| {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        composio_cli::locate(home.as_deref())
    });
    path.map(ComposioCli::new).ok_or_else(|| {
        Failure::new(
            FailureKind::Unauthorized,
            Stage::Connect,
            "Composio's CLI is not installed.",
        )
    })
}

async fn checked_cli(inner: &Inner, cancel: &CancellationToken) -> Result<ComposioCli, Failure> {
    let cli = composio_program(inner)?;
    let version = cli.version(cancel).await.map_err(cli_failure)?;
    if composio_cli::version_ok(&version) {
        Ok(cli)
    } else {
        Err(Failure::new_pub(
            FailureKind::Unsupported,
            Stage::Connect,
            composio_cli::version_words(&version),
        ))
    }
}

#[allow(clippy::too_many_arguments)]
async fn cli_call(
    inner: &Inner,
    connector: &Connector,
    target: &crate::composio::ComposioTarget,
    tool: &str,
    arguments: Map<String, Value>,
    redactor: &crate::secret::Redactor,
    cancel: &CancellationToken,
    progress: &Progress,
) -> Result<Option<Value>, Failure> {
    let cli = checked_cli(inner, cancel).await?;
    progress.enter(Stage::List);
    let raw = cli
        .tools(&target.toolkit, None, cancel)
        .await
        .map_err(cli_failure)?;
    let normalized: Vec<Value> = raw.iter().map(normalize_composio_tool).collect();
    let listed = catalog_composio(
        &connector.config().slug,
        &normalized,
        &inner.limits,
        redactor,
    );
    if !listed.tools.iter().any(|t| t.name == tool) {
        return Ok(None);
    }
    let Some(account_id) = target.connected_account_id.as_deref() else {
        return Err(Failure::new(
            FailureKind::Unauthorized,
            Stage::Connect,
            "this toolkit is not signed in; connect or reconnect it in Connectors",
        ));
    };
    progress.enter(Stage::Call);
    cli.execute(tool, account_id, &arguments, cancel)
        .await
        .map(Some)
        .map_err(cli_failure)
}

impl Inner {
    async fn open(
        &self,
        connector: &Connector,
        redactor: &Redactor,
        cancel: &CancellationToken,
        progress: &Progress,
    ) -> Result<(Session, Catalog), Failure> {
        progress.enter(Stage::Connect);
        let session =
            Session::connect(&self.http, connector, &self.limits, redactor, cancel).await?;
        progress.enter(Stage::List);
        match session.list(&self.limits, redactor, cancel).await {
            Ok(raw) => {
                let catalog = catalog(&connector.config().slug, &raw, &self.limits, redactor);
                Ok((session, catalog))
            }
            Err(failure) => {
                session.close().await;
                Err(failure)
            }
        }
    }
}

/// Runs one stage under its time limit and the caller's cancel.
async fn bounded<T>(
    stage: Stage,
    limit: Duration,
    cancel: &CancellationToken,
    work: impl Future<Output = T>,
) -> Result<T, Failure> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(Failure::new(
            FailureKind::Cancelled,
            stage,
            "the call was cancelled",
        )),
        done = tokio::time::timeout(limit, work) => done.map_err(|_| Failure::new(
            FailureKind::TimedOut,
            stage,
            format!("the server did not answer within {} seconds", limit.as_secs_f32()),
        )),
    }
}

struct Session {
    service: RunningService<RoleClient, ClientConfig>,
}

impl Session {
    async fn connect(
        http: &reqwest::Client,
        connector: &Connector,
        limits: &Limits,
        redactor: &Redactor,
        cancel: &CancellationToken,
    ) -> Result<Self, Failure> {
        let mut config =
            StreamableHttpClientTransportConfig::with_uri(connector.config().url.as_str())
                .max_sse_event_size(limits.max_message_bytes)
                .max_json_response_size(limits.max_message_bytes)
                // Nothing of an HTTP error page is read: only its status is used.
                .max_error_response_size(0)
                // A request that failed is never sent a second time behind the caller's back.
                .reinit_on_expired_session(false)
                .custom_headers(HashMap::from_iter(connector.request_headers()));
        config.retry_config = Arc::new(NeverRetry::default());
        if let Some(token) = connector.bearer() {
            config = config.auth_header(token.expose());
        }
        let transport = StreamableHttpClientTransport::with_client(http.clone(), config);
        // No capabilities: this client answers no sampling, no questions and no file roots.
        let client = ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("zerohead", env!("CARGO_PKG_VERSION")),
        );
        // Try the current protocol first, and fall back to the `initialize` handshake for
        // servers on an older revision.
        let lifecycle = ClientLifecycleMode::Auto {
            preferred_versions: vec![ProtocolVersion::LATEST],
            legacy_version: Some(ProtocolVersion::LATEST_WITH_INITIALIZE),
        };
        let started = bounded(
            Stage::Connect,
            limits.connect_timeout,
            cancel,
            serve_client_with_lifecycle(client, transport, lifecycle),
        )
        .await?;
        match started {
            Ok(service) => Ok(Self { service }),
            Err(error) => Err(connect_failure(&error, redactor)),
        }
    }

    /// The server's tools as raw JSON objects, in the server's order.
    async fn list(
        &self,
        limits: &Limits,
        redactor: &Redactor,
        cancel: &CancellationToken,
    ) -> Result<Vec<Value>, Failure> {
        let listed = bounded(
            Stage::List,
            limits.list_timeout,
            cancel,
            self.service
                .peer()
                .list_all_tools_with_max_pages(limits.max_list_pages),
        )
        .await?;
        let tools = listed.map_err(|error| request_failure(&error, Stage::List, redactor))?;
        Ok(tools
            .items
            .iter()
            .map(|tool| serde_json::to_value(tool).unwrap_or(Value::Null))
            .collect())
    }

    /// Calls one tool and returns the raw result. Dropping the request, which is what a
    /// timeout or cancel does, tells the server to stop.
    async fn call(
        &self,
        tool: &str,
        arguments: Map<String, Value>,
        limits: &Limits,
        redactor: &Redactor,
        cancel: &CancellationToken,
    ) -> Result<Value, Failure> {
        let params = CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments);
        let called = bounded(
            Stage::Call,
            limits.call_timeout,
            cancel,
            self.service.peer().call_tool_once(params),
        )
        .await?;
        match called.map_err(|error| request_failure(&error, Stage::Call, redactor))? {
            CallToolResponse::Complete(result) => {
                Ok(serde_json::to_value(result).unwrap_or(Value::Null))
            }
            _ => Err(Failure::new(
                FailureKind::Unsupported,
                Stage::Call,
                "the server asked for more input or started a background task, which this \
                 version of zerohead does not do",
            )),
        }
    }

    async fn close(mut self) {
        let _ = self.service.close_with_timeout(CLOSE_TIMEOUT).await;
    }
}

fn connect_failure(error: &ClientInitializeError, redactor: &Redactor) -> Failure {
    let stage = Stage::Connect;
    match error {
        ClientInitializeError::JsonRpcError(data) => said(stage, &data.message, redactor),
        ClientInitializeError::LegacyFallbackFailed { fallback, .. } => {
            connect_failure(fallback, redactor)
        }
        ClientInitializeError::TransportError { error, .. } => {
            transport_failure(error.error.as_ref(), stage)
        }
        ClientInitializeError::ConnectionClosed(_) => Failure::new(
            FailureKind::Unreachable,
            stage,
            "the server closed the connection",
        ),
        ClientInitializeError::NoCompatibleProtocolVersion { .. } => Failure::new(
            FailureKind::Protocol,
            stage,
            "the server speaks no protocol version zerohead knows",
        ),
        _ => Failure::new(
            FailureKind::Protocol,
            stage,
            "the server's answer was not the protocol",
        ),
    }
}

fn request_failure(error: &ServiceError, stage: Stage, redactor: &Redactor) -> Failure {
    match error {
        ServiceError::McpError(data) => said(stage, &data.message, redactor),
        ServiceError::TransportSend(error) => transport_failure(error.error.as_ref(), stage),
        ServiceError::TransportClosed => Failure::new(
            FailureKind::Unreachable,
            stage,
            "the connection to the server broke",
        ),
        ServiceError::Timeout { .. } => Failure::new(
            FailureKind::TimedOut,
            stage,
            "the server did not answer in time",
        ),
        ServiceError::Cancelled { .. } => {
            Failure::new(FailureKind::Cancelled, stage, "the call was cancelled")
        }
        ServiceError::ListPaginationExceeded { max_pages } => Failure::new(
            FailureKind::TooLarge,
            stage,
            format!("the server's tool list did not end within {max_pages} pages"),
        ),
        _ => Failure::new(
            FailureKind::Protocol,
            stage,
            "the server's answer was not the protocol",
        ),
    }
}

/// A protocol error the server sent in full. Its text is the server's, so it goes through
/// the one door for outside text: redacted as sent, flattened to one line, then cut.
fn said(stage: Stage, message: &str, redactor: &Redactor) -> Failure {
    let shown = redactor.show(message, Shape::Line, MAX_DETAIL);
    let mut text = shown.text;
    if shown.cut {
        text.push('…');
    }
    Failure::new(
        FailureKind::Protocol,
        stage,
        format!("the server said: {text}"),
    )
}

/// A failure below the protocol. The SDK's own messages can quote a cut piece of what the
/// server sent, so none of their text is used: only which error it was, and an HTTP status.
fn transport_failure(error: &(dyn StdError + 'static), stage: Stage) -> Failure {
    type HttpError = StreamableHttpError<reqwest::Error>;
    let mut link = Some(error);
    while let Some(current) = link {
        if current.is::<AuthRequiredError>() || current.is::<InsufficientScopeError>() {
            return unauthorized(stage);
        }
        if let Some(status) = current.downcast_ref::<HttpStatusError>() {
            return http_status(status.status, stage);
        }
        if let Some(error) = current.downcast_ref::<reqwest::Error>() {
            return network(error, stage);
        }
        match current.downcast_ref::<HttpError>() {
            Some(HttpError::AuthRequired(_) | HttpError::InsufficientScope(_)) => {
                return unauthorized(stage);
            }
            Some(HttpError::HttpStatus(status)) => return http_status(status.status, stage),
            Some(HttpError::Client(error)) => return network(error, stage),
            Some(HttpError::ResponseBodyTooLarge { .. }) => {
                return Failure::new(
                    FailureKind::TooLarge,
                    stage,
                    "the server's answer was larger than the limit",
                );
            }
            Some(HttpError::UnexpectedServerResponse(text)) => {
                // The SDK writes these as "HTTP <status> <reason>: <body>".
                let status = text
                    .strip_prefix("HTTP ")
                    .and_then(|rest| rest.get(..3))
                    .and_then(|digits| digits.parse::<u16>().ok());
                if let Some(status) = status {
                    return http_status(status, stage);
                }
            }
            Some(HttpError::UnexpectedEndOfStream | HttpError::Io(_)) => {
                return Failure::new(
                    FailureKind::Unreachable,
                    stage,
                    "the connection to the server broke",
                );
            }
            _ => {}
        }
        link = current.source();
    }
    Failure::new(
        FailureKind::Protocol,
        stage,
        "the server's answer was not the protocol",
    )
}

fn unauthorized(stage: Stage) -> Failure {
    Failure::new(
        FailureKind::Unauthorized,
        stage,
        "the server refused the credential: it is wrong, has expired, or lacks permission",
    )
}

fn http_status(status: u16, stage: Stage) -> Failure {
    match status {
        401 | 403 => unauthorized(stage),
        _ => Failure::new(
            FailureKind::Unreachable,
            stage,
            format!("the server answered HTTP {status}"),
        ),
    }
}

fn network(error: &reqwest::Error, stage: Stage) -> Failure {
    let detail = if error.is_connect() {
        "could not connect to the server"
    } else if error.is_timeout() {
        "the server did not answer in time"
    } else {
        "the connection to the server broke"
    };
    Failure::new(FailureKind::Unreachable, stage, detail)
}
