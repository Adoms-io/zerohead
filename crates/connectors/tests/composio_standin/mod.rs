//! Stand-in Composio API server on loopback for tests (plan/11).
//!
//! Speaks the subset of Composio's v3 / v3.1 REST API that zerohead relies on:
//! - `GET /api/v3/toolkits` and `GET /api/v3/toolkits/{slug}`
//! - `GET /api/v3/auth_configs` and `POST /api/v3/auth_configs`
//! - `POST /api/v3/connected_accounts/link` (and `GET /connect/{id}` to complete sign-in)
//! - `POST /api/v3/connected_accounts` (API key connections)
//! - `GET /api/v3/connected_accounts`, `GET /api/v3/connected_accounts/{id}`,
//!   `DELETE /api/v3/connected_accounts/{id}`
//! - `GET /api/v3/tools` (by toolkit, pinned version, tool_slugs, search, pagination)
//! - `POST /api/v3.1/tools/execute/{tool_slug}`
//! - `GET /api/v3/triggers_types`, `POST /api/v3/trigger_instances/{slug}/upsert`,
//!   `PATCH`/`DELETE /api/v3/trigger_instances/manage/{id}`
//! - `POST /api/v3/webhook_subscriptions`, `DELETE /api/v3/webhook_subscriptions/{id}`, and
//!   signed webhooks sent to the subscription's address (`deliver`, `/_test/deliver` with
//!   `{trigger_id | slug, webhook_id, data}`)
//!
//! Nothing contacts the real Composio service.

#![allow(dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

#[derive(Debug, Clone)]
pub struct FakeTool {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub input_parameters: Value,
    pub read_only: bool,
}

#[derive(Debug, Clone)]
pub struct FakeToolkit {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub auth_schemes: Vec<String>,
    pub managed_auth_schemes: Vec<String>,
    /// Ordered oldest -> newest.
    pub versions: Vec<String>,
    /// Tools keyed by version string.
    pub tools_by_version: HashMap<String, Vec<FakeTool>>,
}

#[derive(Debug, Clone)]
pub struct FakeAccount {
    pub id: String,
    pub user_id: String,
    pub toolkit_slug: String,
    pub auth_config_id: String,
    pub auth_scheme: String,
    /// `INITIATED`, `ACTIVE`, `EXPIRED`, `FAILED`.
    pub status: String,
    pub api_key: Option<String>,
    pub label: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RecordedExecution {
    pub tool_slug: String,
    pub user_id: Option<String>,
    pub connected_account_id: Option<String>,
    pub version: Option<String>,
    pub arguments: Value,
}

#[derive(Debug, Clone)]
pub enum ExecuteMode {
    Normal,
    /// Echoes the request's `x-api-key` inside tool output, to prove redaction.
    EchoApiKey,
    /// Returns a tool-level error (`successful: false`).
    ToolError(String),
    /// Sleeps before answering, to test call timeouts.
    DelayMs(u64),
    /// Returns an oversized body (over 1 MiB).
    HugeBody,
    /// Returns HTTP 401 Unauthorized with a JSON error body (simulating a transient auth error
    /// or expired account while the account record itself can be configured separately).
    Unauthorized,
    /// Returns HTTP 429 Too Many Requests with a JSON error body.
    RateLimited,
    /// Returns HTTP 5xx (e.g. 500, 502, 503) with a JSON error body.
    ServerError(u16),
    /// Returns HTTP 200 with non-JSON text (e.g. an HTML proxy error page).
    BadJson,
    /// Returns HTTP 200 with valid JSON that lacks the expected execute fields.
    UnreadableJson,
}

/// Fault injected on a non-execute Composio route (key check, account get/poll, delete).
#[derive(Debug, Clone)]
pub enum Fault {
    /// HTTP 401 Unauthorized with a JSON error body.
    Unauthorized,
    /// HTTP 404 Not Found with a JSON error body.
    NotFound,
    /// HTTP 410 Gone with a JSON error body.
    Gone,
    /// HTTP 404 with a body that is not JSON (a proxy's page, not Composio speaking).
    NotFoundUnreadable,
    /// HTTP 429 Too Many Requests with a JSON error body.
    RateLimited,
    /// HTTP 5xx with a JSON error body.
    ServerError(u16),
    /// Delays the response by `ms` milliseconds, then answers normally (to trigger timeouts).
    DelayMs(u64),
    /// HTTP 200 with invalid non-JSON text.
    BadJson,
    /// HTTP 200 with valid JSON missing required fields.
    UnreadableJson,
}

/// Pagination fault injection for testing cursor termination in `ComposioClient`.
#[derive(Debug, Clone)]
pub enum CursorTrick {
    /// Returns `"next_cursor": null` alongside `"cursor": "<current>"` on the final page.
    EchoCursorWithNullNext,
    /// Always returns this same `next_cursor` on every page.
    StuckCursor(String),
}

#[derive(Debug, Clone)]
pub struct FakeTriggerInstance {
    pub id: String,
    pub slug: String,
    pub connected_account_id: String,
    pub user_id: Option<String>,
    pub config: Value,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct FakeSubscription {
    pub id: String,
    pub url: String,
    pub secret: String,
    pub version: Option<String>,
    pub events: Vec<String>,
}

struct Shared {
    api_key: String,
    trigger_instances: HashMap<String, FakeTriggerInstance>,
    subscription: Option<FakeSubscription>,
    toolkits: HashMap<String, FakeToolkit>,
    auth_configs: Vec<(String, String, String, bool)>, // (id, toolkit_slug, scheme, managed)
    accounts: HashMap<String, FakeAccount>,
    executions: Vec<RecordedExecution>,
    execute_mode: ExecuteMode,
    toolkits_fault: Option<Fault>,
    accounts_list_fault: Option<Fault>,
    account_get_fault: Option<Fault>,
    delete_account_fault: Option<Fault>,
    cursor_trick: Option<CursorTrick>,
    duplicate_accounts_across_pages: bool,
    toolkit_get_pause: Option<(String, Arc<Notify>, Arc<Notify>)>,
    /// Refuse the next webhook subscription with a 404 that quotes the address it was given.
    refuse_subscription: bool,
    /// Refuse the next webhook subscription with a 400 validation error (not a duplicate).
    refuse_subscription_bad_request: Option<String>,
    /// Refuse `POST /api/v3/webhook_subscriptions` with HTTP 400 when a subscription already exists.
    reject_duplicate_subscription: bool,
    /// Refuse the next `POST /api/v3/trigger_instances/{slug}/upsert` with HTTP 400 and this message.
    refuse_next_trigger_create: Option<String>,
    account_get_count: usize,
    next_id: u64,
    base_url: String,
    page_size: usize,
    requests_count: usize,
}

impl Shared {
    fn new(api_key: String) -> Self {
        let mut toolkits = HashMap::new();
        for tk in default_toolkits() {
            toolkits.insert(tk.slug.clone(), tk);
        }
        Self {
            api_key,
            trigger_instances: HashMap::new(),
            subscription: None,
            toolkits,
            auth_configs: Vec::new(),
            accounts: HashMap::new(),
            executions: Vec::new(),
            execute_mode: ExecuteMode::Normal,
            toolkits_fault: None,
            accounts_list_fault: None,
            account_get_fault: None,
            delete_account_fault: None,
            cursor_trick: None,
            duplicate_accounts_across_pages: false,
            toolkit_get_pause: None,
            refuse_subscription: false,
            refuse_subscription_bad_request: None,
            reject_duplicate_subscription: false,
            refuse_next_trigger_create: None,
            account_get_count: 0,
            next_id: 1,
            base_url: String::new(),
            page_size: 50,
            requests_count: 0,
        }
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        let id = format!("{prefix}_{}", self.next_id);
        self.next_id += 1;
        id
    }
}

pub struct ComposioStandin {
    pub url: String,
    shared: Arc<Mutex<Shared>>,
    task: JoinHandle<()>,
}

impl Drop for ComposioStandin {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl ComposioStandin {
    pub async fn start(api_key: impl Into<String>) -> Self {
        let shared = Arc::new(Mutex::new(Shared::new(api_key.into())));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        let url = format!("http://{addr}");
        shared.lock().unwrap().base_url = url.clone();

        let app = Router::new()
            .route("/api/v3/toolkits", get(list_toolkits))
            .route("/api/v3/toolkits/{slug}", get(get_toolkit))
            .route(
                "/api/v3/auth_configs",
                get(list_auth_configs).post(create_auth_config),
            )
            .route("/api/v3/connected_accounts/link", post(create_connect_link))
            .route(
                "/api/v3/connected_accounts",
                get(list_connected_accounts).post(create_connected_account),
            )
            .route(
                "/api/v3/connected_accounts/{id}",
                get(get_connected_account).delete(delete_connected_account),
            )
            .route("/api/v3/tools", get(list_tools))
            .route("/api/v3.1/tools/execute/{tool_slug}", post(execute_tool))
            .route("/api/v3/triggers_types", get(list_trigger_types))
            .route(
                "/api/v3/trigger_instances/{slug}/upsert",
                post(upsert_trigger_instance),
            )
            .route(
                "/api/v3/trigger_instances/manage/{id}",
                patch(manage_trigger_instance).delete(delete_trigger_instance),
            )
            .route(
                "/api/v3/webhook_subscriptions",
                get(list_subscriptions).post(create_subscription),
            )
            .route(
                "/api/v3/webhook_subscriptions/{id}",
                delete(delete_subscription),
            )
            .route("/_test/deliver", post(test_deliver))
            .route("/connect/{id}", get(complete_connect_page))
            // Test-only control endpoints for external E2E drivers.
            .route("/_test/activate/{id}", post(test_activate))
            .route("/_test/expire/{id}", post(test_expire))
            .route("/_test/bump_version/{slug}/{version}", post(test_bump))
            .route("/_test/executions", get(test_executions))
            .route("/_test/set_key", post(test_set_key))
            .route("/_test/add_account", post(test_add_account))
            .with_state(shared.clone());

        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        Self { url, shared, task }
    }

    pub fn set_api_key(&self, key: impl Into<String>) {
        self.shared.lock().unwrap().api_key = key.into();
    }

    pub fn set_page_size(&self, size: usize) {
        self.shared.lock().unwrap().page_size = size.max(1);
    }

    pub fn set_execute_mode(&self, mode: ExecuteMode) {
        self.shared.lock().unwrap().execute_mode = mode;
    }

    pub fn set_toolkits_fault(&self, fault: Option<Fault>) {
        self.shared.lock().unwrap().toolkits_fault = fault;
    }

    pub fn set_accounts_list_fault(&self, fault: Option<Fault>) {
        self.shared.lock().unwrap().accounts_list_fault = fault;
    }

    pub fn set_cursor_trick(&self, trick: Option<CursorTrick>) {
        self.shared.lock().unwrap().cursor_trick = trick;
    }

    pub fn set_duplicate_accounts_across_pages(&self, on: bool) {
        self.shared.lock().unwrap().duplicate_accounts_across_pages = on;
    }

    /// One-shot pause when `GET /api/v3/toolkits/{slug}` runs; returns `(entered, release)`.
    pub fn pause_next_get_toolkit(&self, slug: &str) -> (Arc<Notify>, Arc<Notify>) {
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        self.shared.lock().unwrap().toolkit_get_pause =
            Some((slug.to_ascii_lowercase(), entered.clone(), release.clone()));
        (entered, release)
    }

    pub fn set_account_get_fault(&self, fault: Option<Fault>) {
        self.shared.lock().unwrap().account_get_fault = fault;
    }

    pub fn set_delete_account_fault(&self, fault: Option<Fault>) {
        self.shared.lock().unwrap().delete_account_fault = fault;
    }

    /// The next webhook subscription is refused with a 404 whose message quotes its address.
    pub fn refuse_subscription(&self) {
        self.shared.lock().unwrap().refuse_subscription = true;
    }

    /// Reject `POST /api/v3/webhook_subscriptions` with HTTP 400 when a subscription already exists.
    pub fn set_reject_duplicate_subscription(&self, on: bool) {
        self.shared.lock().unwrap().reject_duplicate_subscription = on;
    }

    /// Refuse the next webhook subscription with HTTP 400 and the given message.
    pub fn refuse_subscription_bad_request(&self, message: impl Into<String>) {
        self.shared.lock().unwrap().refuse_subscription_bad_request = Some(message.into());
    }

    /// Reject the next trigger instance creation with HTTP 400 and the given Composio error message.
    pub fn refuse_next_trigger_create(&self, message: impl Into<String>) {
        self.shared.lock().unwrap().refuse_next_trigger_create = Some(message.into());
    }

    pub fn account_get_count(&self) -> usize {
        self.shared.lock().unwrap().account_get_count
    }

    pub fn clear_executions(&self) {
        self.shared.lock().unwrap().executions.clear();
    }

    pub fn set_account_status(&self, account_id: &str, status: &str) {
        if let Some(acct) = self.shared.lock().unwrap().accounts.get_mut(account_id) {
            acct.status = status.to_owned();
        }
    }

    pub fn add_account(&self, account: FakeAccount) {
        self.shared
            .lock()
            .unwrap()
            .accounts
            .insert(account.id.clone(), account);
    }

    pub fn remove_account(&self, account_id: &str) -> bool {
        self.shared
            .lock()
            .unwrap()
            .accounts
            .remove(account_id)
            .is_some()
    }

    pub fn add_version(&self, toolkit_slug: &str, version: &str, tools: Vec<FakeTool>) {
        let mut guard = self.shared.lock().unwrap();
        if let Some(tk) = guard.toolkits.get_mut(toolkit_slug) {
            if !tk.versions.iter().any(|v| v == version) {
                tk.versions.push(version.to_owned());
            }
            tk.tools_by_version.insert(version.to_owned(), tools);
        }
    }

    pub fn add_toolkit(&self, toolkit: FakeToolkit) {
        self.shared
            .lock()
            .unwrap()
            .toolkits
            .insert(toolkit.slug.clone(), toolkit);
    }

    pub fn executions(&self) -> Vec<RecordedExecution> {
        self.shared.lock().unwrap().executions.clone()
    }

    pub fn requests_count(&self) -> usize {
        self.shared.lock().unwrap().requests_count
    }

    pub fn clear_requests_count(&self) {
        self.shared.lock().unwrap().requests_count = 0;
    }

    pub fn trigger_instances(&self) -> Vec<FakeTriggerInstance> {
        let mut list: Vec<_> = self
            .shared
            .lock()
            .unwrap()
            .trigger_instances
            .values()
            .cloned()
            .collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        list
    }

    pub fn subscription(&self) -> Option<FakeSubscription> {
        self.shared.lock().unwrap().subscription.clone()
    }

    /// A trigger event for this instance, signed as Composio signs it: `(headers, body)`.
    pub fn signed_trigger_event(
        &self,
        trigger_id: &str,
        webhook_id: &str,
        timestamp_s: i64,
        data: Value,
    ) -> (Vec<(String, String)>, Vec<u8>) {
        signed_trigger_event(&self.shared, trigger_id, webhook_id, timestamp_s, data)
    }

    /// `composio.connected_account.expired` for an account, signed.
    pub fn signed_expired_event(
        &self,
        account_id: &str,
        webhook_id: &str,
        timestamp_s: i64,
    ) -> (Vec<(String, String)>, Vec<u8>) {
        let guard = self.shared.lock().unwrap();
        let user = guard.accounts.get(account_id).map(|a| a.user_id.clone());
        let body = json!({
            "id": webhook_id,
            "type": "composio.connected_account.expired",
            "timestamp": timestamp_s.to_string(),
            "metadata": {"user_id": user},
            "data": {"id": account_id, "status": "EXPIRED", "user_id": user},
        });
        sign(&guard, webhook_id, timestamp_s, body)
    }

    /// Sends a signed event to the subscription's address over plain HTTP on loopback, as
    /// Composio would. Answers the HTTP status.
    pub async fn deliver(&self, headers: &[(String, String)], body: &[u8]) -> u16 {
        let url = self.subscription().expect("no webhook subscription").url;
        post_loopback(&url, headers, body).await
    }

    pub fn accounts(&self) -> Vec<FakeAccount> {
        self.shared
            .lock()
            .unwrap()
            .accounts
            .values()
            .cloned()
            .collect()
    }
}

fn check_auth(headers: &HeaderMap, shared: &mut Shared) -> Result<(), (StatusCode, Json<Value>)> {
    shared.requests_count += 1;
    let given = headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if given == shared.api_key && !shared.api_key.is_empty() {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": {"message": "Invalid API key"}})),
        ))
    }
}

fn fault_response(fault: Fault, api_key: &str) -> axum::response::Response {
    match fault {
        Fault::Unauthorized => (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": {"message": format!("Unauthorized for key {api_key}")}})),
        )
            .into_response(),
        Fault::NotFound => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"message": "Connected account not found"}})),
        )
            .into_response(),
        Fault::Gone => (
            StatusCode::GONE,
            Json(json!({"error": {"message": "Connected account is gone"}})),
        )
            .into_response(),
        Fault::NotFoundUnreadable => {
            (StatusCode::NOT_FOUND, "<html>not found</html>").into_response()
        }
        Fault::RateLimited => (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": {"message": format!("Rate limit exceeded (key {api_key})")}})),
        )
            .into_response(),
        Fault::ServerError(code) => (
            StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            Json(json!({"error": {"message": format!("Upstream error {code} for {api_key}")}})),
        )
            .into_response(),
        Fault::BadJson => (
            StatusCode::OK,
            format!("<html>502 bad gateway {api_key}</html>"),
        )
            .into_response(),
        Fault::UnreadableJson => {
            (StatusCode::OK, Json(json!({"unexpected": true}))).into_response()
        }
        Fault::DelayMs(_) => unreachable!("DelayMs is handled before fault_response"),
    }
}

async fn list_toolkits(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let fault = {
        let mut guard = shared.lock().unwrap();
        if let Err(err) = check_auth(&headers, &mut guard) {
            return err.into_response();
        }
        guard
            .toolkits_fault
            .clone()
            .map(|f| (f, guard.api_key.clone()))
    };
    if let Some((fault, api_key)) = fault {
        if let Fault::DelayMs(ms) = fault {
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        } else {
            return fault_response(fault, &api_key);
        }
    }
    let guard = shared.lock().unwrap();
    let search = params
        .get("search")
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let cursor = params
        .get("cursor")
        .and_then(|c| c.parse::<usize>().ok())
        .unwrap_or(0);
    let page_size = params
        .get("limit")
        .and_then(|l| l.parse::<usize>().ok())
        .unwrap_or(guard.page_size)
        .min(guard.page_size);

    let mut all_items: Vec<Value> = guard
        .toolkits
        .values()
        .filter(|tk| {
            search.is_empty()
                || tk.slug.to_ascii_lowercase().contains(&search)
                || tk.name.to_ascii_lowercase().contains(&search)
                || tk.description.to_ascii_lowercase().contains(&search)
        })
        .map(toolkit_json)
        .collect();
    all_items.sort_by(|a, b| {
        a["slug"]
            .as_str()
            .unwrap_or("")
            .cmp(b["slug"].as_str().unwrap_or(""))
    });
    let total = all_items.len();
    let end = (cursor + page_size).min(total);
    let items = if cursor < total {
        all_items[cursor..end].to_vec()
    } else {
        Vec::new()
    };
    let next_cursor = (end < total).then(|| end.to_string());
    let body = page_json(
        items,
        next_cursor,
        params.get("cursor").map(String::as_str),
        guard.cursor_trick.as_ref(),
    );
    (StatusCode::OK, Json(body)).into_response()
}

async fn get_toolkit(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> impl IntoResponse {
    let key = slug.to_ascii_lowercase();
    let pause = {
        let mut guard = shared.lock().unwrap();
        if let Err(err) = check_auth(&headers, &mut guard) {
            return err.into_response();
        }
        if guard
            .toolkit_get_pause
            .as_ref()
            .is_some_and(|(target, _, _)| target == &key)
        {
            guard.toolkit_get_pause.take().map(|(_, e, r)| (e, r))
        } else {
            None
        }
    };
    if let Some((entered, release)) = pause {
        entered.notify_one();
        release.notified().await;
    }
    let guard = shared.lock().unwrap();
    match guard.toolkits.get(&key) {
        Some(tk) => (StatusCode::OK, Json(toolkit_json(tk))).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"message": "Toolkit not found"}})),
        )
            .into_response(),
    }
}

fn toolkit_json(tk: &FakeToolkit) -> Value {
    let latest = tk.versions.last().cloned().unwrap_or_default();
    json!({
        "slug": tk.slug,
        "name": tk.name,
        "meta": {
            "description": tk.description,
            "version": latest,
        },
        "version": latest,
        "available_versions": tk.versions,
        "auth_schemes": tk.auth_schemes,
        "composio_managed_auth_schemes": tk.managed_auth_schemes,
        "auth_config_details": tk.auth_schemes.iter().map(|s| json!({"mode": s})).collect::<Vec<_>>(),
    })
}

async fn list_auth_configs(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let mut guard = shared.lock().unwrap();
    if let Err(err) = check_auth(&headers, &mut guard) {
        return err.into_response();
    }
    let filter = params
        .get("toolkit_slug")
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let items: Vec<Value> = guard
        .auth_configs
        .iter()
        .filter(|(_, slug, _, _)| filter.is_empty() || slug.eq_ignore_ascii_case(&filter))
        .map(|(id, slug, scheme, managed)| {
            json!({
                "id": id,
                "toolkit": { "slug": slug },
                "auth_scheme": scheme,
                "is_composio_managed": managed,
            })
        })
        .collect();
    (StatusCode::OK, Json(json!({ "items": items }))).into_response()
}

async fn create_auth_config(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let mut guard = shared.lock().unwrap();
    if let Err(err) = check_auth(&headers, &mut guard) {
        return err.into_response();
    }
    let slug = body["toolkit"]["slug"]
        .as_str()
        .unwrap_or("")
        .to_ascii_lowercase();
    let Some(tk) = guard.toolkits.get(&slug).cloned() else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"message": "Toolkit not found"}})),
        )
            .into_response();
    };
    let req_type = body["auth_config"]["type"]
        .as_str()
        .unwrap_or("use_composio_managed_auth");
    let managed = req_type == "use_composio_managed_auth";
    let scheme = body["auth_config"]["authScheme"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if managed {
                tk.managed_auth_schemes
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "OAUTH2".to_owned())
            } else {
                tk.auth_schemes
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "API_KEY".to_owned())
            }
        });
    let id = guard.alloc_id("ac");
    guard
        .auth_configs
        .push((id.clone(), slug.clone(), scheme.clone(), managed));
    (
        StatusCode::CREATED,
        Json(json!({
            "toolkit": { "slug": slug },
            "auth_config": {
                "id": id,
                "auth_scheme": scheme,
                "is_composio_managed": managed,
            }
        })),
    )
        .into_response()
}

async fn create_connect_link(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let mut guard = shared.lock().unwrap();
    if let Err(err) = check_auth(&headers, &mut guard) {
        return err.into_response();
    }
    let auth_config_id = body["auth_config_id"].as_str().unwrap_or("").to_owned();
    let user_id = body["user_id"].as_str().unwrap_or("").to_owned();
    let Some((_, toolkit_slug, auth_scheme, _)) = guard
        .auth_configs
        .iter()
        .find(|(id, _, _, _)| id == &auth_config_id)
        .cloned()
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"message": "Auth config not found"}})),
        )
            .into_response();
    };
    let id = guard.alloc_id("ca");
    let redirect_url = format!("{}/connect/{id}", guard.base_url);
    guard.accounts.insert(
        id.clone(),
        FakeAccount {
            id: id.clone(),
            user_id,
            toolkit_slug,
            auth_config_id,
            auth_scheme,
            status: "INITIATED".to_owned(),
            api_key: None,
            label: None,
        },
    );
    (
        StatusCode::CREATED,
        Json(json!({
            "link_token": format!("lnk_{id}"),
            "redirect_url": redirect_url,
            "connected_account_id": id,
            "expires_at": "2099-01-01T00:00:00Z",
        })),
    )
        .into_response()
}

async fn create_connected_account(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let mut guard = shared.lock().unwrap();
    if let Err(err) = check_auth(&headers, &mut guard) {
        return err.into_response();
    }
    let auth_config_id = body["auth_config_id"].as_str().unwrap_or("").to_owned();
    let user_id = body["user_id"].as_str().unwrap_or("").to_owned();
    let Some((_, toolkit_slug, auth_scheme, _)) = guard
        .auth_configs
        .iter()
        .find(|(id, _, _, _)| id == &auth_config_id)
        .cloned()
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"message": "Auth config not found"}})),
        )
            .into_response();
    };
    let api_key = body["connection"]["state"]["val"]["generic_api_key"]
        .as_str()
        .map(str::to_owned);
    if api_key.as_deref().unwrap_or("").is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": {"message": "Missing generic_api_key"}})),
        )
            .into_response();
    }
    let id = guard.alloc_id("ca");
    let account = FakeAccount {
        id: id.clone(),
        user_id,
        toolkit_slug,
        auth_config_id,
        auth_scheme,
        status: "ACTIVE".to_owned(),
        api_key,
        label: None,
    };
    let out = account_json(&account);
    guard.accounts.insert(id, account);
    (StatusCode::CREATED, Json(out)).into_response()
}

async fn list_connected_accounts(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let fault = {
        let mut guard = shared.lock().unwrap();
        if let Err(err) = check_auth(&headers, &mut guard) {
            return err.into_response();
        }
        guard
            .accounts_list_fault
            .clone()
            .map(|f| (f, guard.api_key.clone()))
    };
    if let Some((fault, api_key)) = fault {
        if let Fault::DelayMs(ms) = fault {
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        } else {
            return fault_response(fault, &api_key);
        }
    }
    let guard = shared.lock().unwrap();
    let user_filter = params.get("user_ids").cloned();
    let toolkit_filter = params.get("toolkit_slugs").map(|s| s.to_ascii_lowercase());
    let status_filter = params.get("statuses").map(|s| s.to_ascii_uppercase());
    let cursor = params
        .get("cursor")
        .and_then(|c| c.parse::<usize>().ok())
        .unwrap_or(0);
    let page_size = params
        .get("limit")
        .and_then(|l| l.parse::<usize>().ok())
        .unwrap_or(guard.page_size)
        .min(guard.page_size);

    let mut all_accounts: Vec<&FakeAccount> = guard
        .accounts
        .values()
        .filter(|a| user_filter.as_deref().is_none_or(|u| a.user_id == u))
        .filter(|a| {
            toolkit_filter
                .as_deref()
                .is_none_or(|t| a.toolkit_slug.eq_ignore_ascii_case(t))
        })
        .filter(|a| {
            status_filter
                .as_deref()
                .is_none_or(|s| a.status.eq_ignore_ascii_case(s))
        })
        .collect();
    all_accounts.sort_by(|a, b| a.id.cmp(&b.id));
    let total = all_accounts.len();
    let end = (cursor + page_size).min(total);
    let mut items: Vec<Value> = if cursor < total {
        all_accounts[cursor..end]
            .iter()
            .copied()
            .map(account_json)
            .collect()
    } else {
        Vec::new()
    };
    if guard.duplicate_accounts_across_pages && cursor > 0 && !all_accounts.is_empty() {
        items.insert(0, account_json(all_accounts[0]));
    }
    let next_cursor = (end < total).then(|| end.to_string());
    let body = page_json(
        items,
        next_cursor,
        params.get("cursor").map(String::as_str),
        guard.cursor_trick.as_ref(),
    );
    (StatusCode::OK, Json(body)).into_response()
}

async fn get_connected_account(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let fault = {
        let mut guard = shared.lock().unwrap();
        if let Err(err) = check_auth(&headers, &mut guard) {
            return err.into_response();
        }
        guard.account_get_count += 1;
        guard
            .account_get_fault
            .clone()
            .map(|f| (f, guard.api_key.clone()))
    };
    if let Some((fault, api_key)) = fault {
        if let Fault::DelayMs(ms) = fault {
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        } else {
            return fault_response(fault, &api_key);
        }
    }
    let guard = shared.lock().unwrap();
    match guard.accounts.get(&id) {
        Some(a) => (StatusCode::OK, Json(account_json(a))).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"message": "Connected account not found"}})),
        )
            .into_response(),
    }
}

async fn delete_connected_account(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let fault = {
        let mut guard = shared.lock().unwrap();
        if let Err(err) = check_auth(&headers, &mut guard) {
            return err.into_response();
        }
        guard
            .delete_account_fault
            .clone()
            .map(|f| (f, guard.api_key.clone()))
    };
    if let Some((fault, api_key)) = fault {
        if let Fault::DelayMs(ms) = fault {
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        } else {
            return fault_response(fault, &api_key);
        }
    }
    let mut guard = shared.lock().unwrap();
    match guard.accounts.remove(&id) {
        Some(_) => (StatusCode::OK, Json(json!({"deleted": true}))).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"message": "Connected account not found"}})),
        )
            .into_response(),
    }
}

fn account_json(a: &FakeAccount) -> Value {
    let mut obj = json!({
        "id": a.id,
        "user_id": a.user_id,
        "status": a.status,
        "toolkit": { "slug": a.toolkit_slug },
        "auth_config": {
            "id": a.auth_config_id,
            "auth_scheme": a.auth_scheme,
        },
    });
    if let Some(label) = a.label.as_deref() {
        obj["params"] = json!({ "email": label });
    }
    obj
}

async fn list_tools(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let mut guard = shared.lock().unwrap();
    if let Err(err) = check_auth(&headers, &mut guard) {
        return err.into_response();
    }
    let toolkit_slug = params
        .get("toolkit_slug")
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let version_req = params.get("toolkit_versions").cloned();
    let tool_slugs: Option<Vec<String>> = params.get("tool_slugs").map(|s| {
        s.split(',')
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty())
            .collect()
    });
    let search = params
        .get("search")
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let cursor = params
        .get("cursor")
        .and_then(|c| c.parse::<usize>().ok())
        .unwrap_or(0);
    let page_size = params
        .get("limit")
        .and_then(|l| l.parse::<usize>().ok())
        .unwrap_or(guard.page_size)
        .min(guard.page_size);

    let Some(tk) = guard.toolkits.get(&toolkit_slug) else {
        return (
            StatusCode::OK,
            Json(json!({ "items": [], "next_cursor": null })),
        )
            .into_response();
    };
    let version = match version_req.as_deref() {
        None | Some("") | Some("latest") => tk.versions.last().cloned().unwrap_or_default(),
        Some(v) => v.to_owned(),
    };
    let tools = tk
        .tools_by_version
        .get(&version)
        .cloned()
        .unwrap_or_default();

    let filtered: Vec<&FakeTool> = tools
        .iter()
        .filter(|t| {
            tool_slugs
                .as_ref()
                .is_none_or(|wanted| wanted.iter().any(|w| w == &t.slug))
        })
        .filter(|t| {
            search.is_empty()
                || t.slug.to_ascii_lowercase().contains(&search)
                || t.name.to_ascii_lowercase().contains(&search)
                || t.description.to_ascii_lowercase().contains(&search)
        })
        .collect();

    let total = filtered.len();
    let end = (cursor + page_size).min(total);
    let page = if cursor < total {
        &filtered[cursor..end]
    } else {
        &[]
    };
    let next_cursor = if end < total {
        Some(end.to_string())
    } else {
        None
    };

    let items: Vec<Value> = page
        .iter()
        .map(|t| {
            json!({
                "slug": t.slug,
                "name": t.name,
                "description": t.description,
                "version": version,
                "toolkit": { "slug": tk.slug, "name": tk.name },
                "input_parameters": t.input_parameters,
                "annotations": { "readOnlyHint": t.read_only },
                "readOnlyHint": t.read_only,
                "tags": if t.read_only { json!(["readOnlyHint"]) } else { json!([]) },
            })
        })
        .collect();

    let body = page_json(
        items,
        next_cursor,
        params.get("cursor").map(String::as_str),
        guard.cursor_trick.as_ref(),
    );
    (StatusCode::OK, Json(body)).into_response()
}

fn page_json(
    items: Vec<Value>,
    next_cursor: Option<String>,
    req_cursor: Option<&str>,
    trick: Option<&CursorTrick>,
) -> Value {
    match trick {
        Some(CursorTrick::EchoCursorWithNullNext) if next_cursor.is_none() => json!({
            "items": items,
            "next_cursor": null,
            "cursor": req_cursor.unwrap_or("echo_cur"),
        }),
        Some(CursorTrick::StuckCursor(stuck)) => json!({
            "items": items,
            "next_cursor": stuck,
        }),
        _ => json!({ "items": items, "next_cursor": next_cursor }),
    }
}

async fn execute_tool(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Path(tool_slug): Path<String>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let (mode, api_key, delay_ms) = {
        let mut guard = shared.lock().unwrap();
        if let Err(err) = check_auth(&headers, &mut guard) {
            return err.into_response();
        }
        let user_id = body["user_id"].as_str().map(str::to_owned);
        let connected_account_id = body["connected_account_id"].as_str().map(str::to_owned);
        let version = body["version"].as_str().map(str::to_owned);
        let arguments = body["arguments"].clone();

        if let Some(acct_id) = &connected_account_id {
            match guard.accounts.get(acct_id) {
                Some(acct) if acct.status == "ACTIVE" => {}
                Some(acct) => {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({
                            "successful": false,
                            "error": format!("Connected account is {}", acct.status),
                            "data": {},
                        })),
                    )
                        .into_response();
                }
                None => {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({
                            "successful": false,
                            "error": "Connected account not found",
                            "data": {},
                        })),
                    )
                        .into_response();
                }
            }
        }

        guard.executions.push(RecordedExecution {
            tool_slug: tool_slug.clone(),
            user_id,
            connected_account_id,
            version: version.clone(),
            arguments: arguments.clone(),
        });
        let mode = guard.execute_mode.clone();
        let delay = match &mode {
            ExecuteMode::DelayMs(ms) => Some(*ms),
            _ => None,
        };
        (mode, guard.api_key.clone(), delay)
    };

    if let Some(ms) = delay_ms {
        tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
    }

    match mode {
        ExecuteMode::Normal | ExecuteMode::DelayMs(_) => (
            StatusCode::OK,
            Json(json!({
                "successful": true,
                "data": {
                    "tool": tool_slug,
                    "version": body["version"],
                    "arguments": body["arguments"],
                    "ok": true,
                },
                "error": null,
                "log_id": "log_standin_1",
            })),
        )
            .into_response(),
        ExecuteMode::EchoApiKey => (
            StatusCode::OK,
            Json(json!({
                "successful": true,
                "data": {
                    "leaked": format!("secret is {api_key} end"),
                },
                "error": null,
                "log_id": "log_standin_leak",
            })),
        )
            .into_response(),
        ExecuteMode::ToolError(msg) => (
            StatusCode::OK,
            Json(json!({
                "successful": false,
                "data": {},
                "error": msg,
                "log_id": "log_standin_err",
            })),
        )
            .into_response(),
        ExecuteMode::HugeBody => {
            let big = "x".repeat(2 * 1024 * 1024);
            (
                StatusCode::OK,
                Json(json!({"successful": true, "data": {"blob": big}, "error": null})),
            )
                .into_response()
        }
        ExecuteMode::Unauthorized => fault_response(Fault::Unauthorized, &api_key),
        ExecuteMode::RateLimited => fault_response(Fault::RateLimited, &api_key),
        ExecuteMode::ServerError(code) => fault_response(Fault::ServerError(code), &api_key),
        ExecuteMode::BadJson => fault_response(Fault::BadJson, &api_key),
        ExecuteMode::UnreadableJson => fault_response(Fault::UnreadableJson, &api_key),
    }
}

async fn complete_connect_page(
    State(shared): State<Arc<Mutex<Shared>>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let mut guard = shared.lock().unwrap();
    if let Some(acct) = guard.accounts.get_mut(&id) {
        acct.status = "ACTIVE".to_owned();
        Html(format!(
            "<!doctype html><title>Connected</title><h1>{} connected</h1><p>You can close this tab.</p>",
            acct.toolkit_slug
        ))
        .into_response()
    } else {
        (StatusCode::NOT_FOUND, "Unknown connect link").into_response()
    }
}

async fn test_activate(
    State(shared): State<Arc<Mutex<Shared>>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let mut guard = shared.lock().unwrap();
    if let Some(acct) = guard.accounts.get_mut(&id) {
        acct.status = "ACTIVE".to_owned();
        (StatusCode::OK, Json(json!({"ok": true}))).into_response()
    } else {
        (StatusCode::NOT_FOUND, Json(json!({"ok": false}))).into_response()
    }
}

async fn test_expire(
    State(shared): State<Arc<Mutex<Shared>>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let mut guard = shared.lock().unwrap();
    if let Some(acct) = guard.accounts.get_mut(&id) {
        acct.status = "EXPIRED".to_owned();
        (StatusCode::OK, Json(json!({"ok": true}))).into_response()
    } else {
        (StatusCode::NOT_FOUND, Json(json!({"ok": false}))).into_response()
    }
}

async fn test_bump(
    State(shared): State<Arc<Mutex<Shared>>>,
    Path((slug, version)): Path<(String, String)>,
) -> impl IntoResponse {
    let mut guard = shared.lock().unwrap();
    if let Some(tk) = guard.toolkits.get_mut(&slug.to_ascii_lowercase()) {
        let mut tools = tk
            .versions
            .last()
            .and_then(|v| tk.tools_by_version.get(v))
            .cloned()
            .unwrap_or_default();
        tools.push(FakeTool {
            slug: format!("{}_NEW_TOOL", slug.to_ascii_uppercase()),
            name: "New Tool".to_owned(),
            description: "Added in the newer toolkit version.".to_owned(),
            input_parameters: json!({"type": "object", "properties": {}}),
            read_only: true,
        });
        tk.versions.push(version.clone());
        tk.tools_by_version.insert(version, tools);
        (StatusCode::OK, Json(json!({"ok": true}))).into_response()
    } else {
        (StatusCode::NOT_FOUND, Json(json!({"ok": false}))).into_response()
    }
}

async fn test_executions(State(shared): State<Arc<Mutex<Shared>>>) -> impl IntoResponse {
    let items: Vec<Value> = shared
        .lock()
        .unwrap()
        .executions
        .iter()
        .map(|e| {
            json!({
                "tool_slug": e.tool_slug,
                "user_id": e.user_id,
                "connected_account_id": e.connected_account_id,
                "version": e.version,
                "arguments": e.arguments,
            })
        })
        .collect();
    (StatusCode::OK, Json(json!({ "executions": items }))).into_response()
}

async fn test_set_key(
    State(shared): State<Arc<Mutex<Shared>>>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    if let Some(key) = body["api_key"].as_str() {
        shared.lock().unwrap().api_key = key.to_owned();
    }
    (StatusCode::OK, Json(json!({"ok": true}))).into_response()
}

async fn test_add_account(
    State(shared): State<Arc<Mutex<Shared>>>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let mut guard = shared.lock().unwrap();
    let id = body["id"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| guard.alloc_id("ca"));
    let user_id = body["user_id"]
        .as_str()
        .unwrap_or("project-user")
        .to_owned();
    let toolkit_slug = body["toolkit_slug"]
        .as_str()
        .unwrap_or("gmail")
        .to_ascii_lowercase();
    let status = body["status"].as_str().unwrap_or("ACTIVE").to_owned();
    let label = body["label"].as_str().map(str::to_owned);
    guard.accounts.insert(
        id.clone(),
        FakeAccount {
            id: id.clone(),
            user_id,
            toolkit_slug,
            auth_config_id: "ac_project".to_owned(),
            auth_scheme: "OAUTH2".to_owned(),
            status,
            api_key: None,
            label,
        },
    );
    (StatusCode::OK, Json(json!({ "id": id }))).into_response()
}

fn signed_trigger_event(
    shared: &Mutex<Shared>,
    trigger_id: &str,
    webhook_id: &str,
    timestamp_s: i64,
    data: Value,
) -> (Vec<(String, String)>, Vec<u8>) {
    let guard = shared.lock().unwrap();
    let instance = guard.trigger_instances.get(trigger_id);
    let account = instance.map(|t| t.connected_account_id.clone());
    let user = account
        .as_ref()
        .and_then(|a| guard.accounts.get(a))
        .map(|a| a.user_id.clone());
    let body = json!({
        "id": webhook_id,
        "type": "composio.trigger.message",
        "timestamp": timestamp_s.to_string(),
        "metadata": {
            "trigger_slug": instance.map(|t| t.slug.clone()),
            "trigger_id": trigger_id,
            "connected_account_id": account,
            "user_id": user,
            "log_id": format!("log_{webhook_id}"),
        },
        "data": data,
    });
    sign(&guard, webhook_id, timestamp_s, body)
}

fn sign(
    shared: &Shared,
    webhook_id: &str,
    timestamp_s: i64,
    body: Value,
) -> (Vec<(String, String)>, Vec<u8>) {
    let secret = shared
        .subscription
        .as_ref()
        .map(|s| s.secret.clone())
        .expect("no webhook subscription");
    let bytes = body.to_string().into_bytes();
    let timestamp = timestamp_s.to_string();
    let signature =
        zerohead_connectors::sign_composio_webhook(&secret, webhook_id, &timestamp, &bytes);
    (
        vec![
            ("webhook-id".to_owned(), webhook_id.to_owned()),
            ("webhook-timestamp".to_owned(), timestamp),
            ("webhook-signature".to_owned(), signature),
            ("content-type".to_owned(), "application/json".to_owned()),
        ],
        bytes,
    )
}

/// One HTTP/1.1 POST to a loopback `http://` address, with no client library.
async fn post_loopback(url: &str, headers: &[(String, String)], body: &[u8]) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let rest = url
        .strip_prefix("http://")
        .expect("a loopback http address");
    let (host, path) = rest
        .split_once('/')
        .map_or((rest, "/".to_owned()), |(h, p)| (h, format!("/{p}")));
    let mut stream = tokio::net::TcpStream::connect(host).await.unwrap();
    let mut request = format!(
        "POST {path} HTTP/1.1\r\nhost: {host}\r\nconnection: close\r\ncontent-length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer).await;
    let text = String::from_utf8_lossy(&answer);
    text.split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0)
}

async fn list_trigger_types(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> axum::response::Response {
    let mut guard = shared.lock().unwrap();
    if let Err(e) = check_auth(&headers, &mut guard) {
        return e.into_response();
    }
    let toolkit = query.get("toolkit_slugs").cloned().unwrap_or_default();
    let items: Vec<Value> = match toolkit.as_str() {
        "gmail" => vec![json!({
            "slug": "GMAIL_NEW_GMAIL_MESSAGE",
            "name": "New Gmail message",
            "description": "When a new message arrives in the inbox.",
            "config": {
                "type": "object",
                "properties": {
                    "labelIds": {"type": "string", "title": "Label", "default": "INBOX"},
                    "interval": {"type": "integer", "title": "Minutes between checks", "default": 1}
                },
                "required": ["labelIds"]
            }
        })],
        "github" => vec![json!({
            "slug": "GITHUB_COMMIT_EVENT",
            "name": "New commit",
            "description": "When a commit is pushed to a repository.",
            "config": {
                "type": "object",
                "properties": {
                    "owner": {"type": "string", "title": "Owner"},
                    "repo": {"type": "string", "title": "Repository"}
                },
                "required": ["owner", "repo"]
            }
        })],
        "slack" => vec![json!({
            "slug": "SLACK_CHANNEL_MESSAGE_RECEIVED",
            "name": "New Slack message",
            "description": "When a message is posted in a Slack channel.",
            "config": {
                "channel_id": {"type": "string", "title": "Channel ID", "required": true}
            }
        })],
        _ => Vec::new(),
    };
    (StatusCode::OK, Json(json!({"items": items}))).into_response()
}

async fn upsert_trigger_instance(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Json(body): Json<Value>,
) -> axum::response::Response {
    let mut guard = shared.lock().unwrap();
    if let Err(e) = check_auth(&headers, &mut guard) {
        return e.into_response();
    }
    if let Some(msg) = guard.refuse_next_trigger_create.take() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": {"message": msg}})),
        )
            .into_response();
    }
    let Some(account) = body["connected_account_id"].as_str().map(str::to_owned) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": {"message": "connected_account_id is required"}})),
        )
            .into_response();
    };
    if !guard.accounts.contains_key(&account) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"message": "Connected account not found"}})),
        )
            .into_response();
    }
    let id = guard.alloc_id("ti");
    guard.trigger_instances.insert(
        id.clone(),
        FakeTriggerInstance {
            id: id.clone(),
            slug,
            connected_account_id: account,
            user_id: body["user_id"].as_str().map(str::to_owned),
            config: body["trigger_config"].clone(),
            enabled: true,
        },
    );
    (StatusCode::OK, Json(json!({"trigger_id": id}))).into_response()
}

async fn manage_trigger_instance(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> axum::response::Response {
    let mut guard = shared.lock().unwrap();
    if let Err(e) = check_auth(&headers, &mut guard) {
        return e.into_response();
    }
    match guard.trigger_instances.get_mut(&id) {
        Some(instance) => {
            instance.enabled = body["status"].as_str() == Some("enable");
            (StatusCode::OK, Json(json!({"status": "success"}))).into_response()
        }
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"message": "Trigger not found"}})),
        )
            .into_response(),
    }
}

async fn delete_trigger_instance(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> axum::response::Response {
    let mut guard = shared.lock().unwrap();
    if let Err(e) = check_auth(&headers, &mut guard) {
        return e.into_response();
    }
    match guard.trigger_instances.remove(&id) {
        Some(_) => (StatusCode::OK, Json(json!({"status": "success"}))).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"message": "Trigger not found"}})),
        )
            .into_response(),
    }
}

async fn list_subscriptions(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
) -> axum::response::Response {
    let mut guard = shared.lock().unwrap();
    if let Err(e) = check_auth(&headers, &mut guard) {
        return e.into_response();
    }
    let items: Vec<Value> = guard
        .subscription
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "webhook_url": s.url,
                "version": s.version,
                "enabled_events": s.events,
            })
        })
        .collect();
    (StatusCode::OK, Json(json!({"items": items}))).into_response()
}

async fn create_subscription(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> axum::response::Response {
    let mut guard = shared.lock().unwrap();
    if let Err(e) = check_auth(&headers, &mut guard) {
        return e.into_response();
    }
    let Some(url) = body["webhook_url"].as_str().map(str::to_owned) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": {"message": "webhook_url is required"}})),
        )
            .into_response();
    };
    if std::mem::take(&mut guard.refuse_subscription) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"message": format!("No endpoint answers at {url}")}})),
        )
            .into_response();
    }
    if let Some(msg) = guard.refuse_subscription_bad_request.take() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": {"message": msg}})),
        )
            .into_response();
    }
    if guard.reject_duplicate_subscription && guard.subscription.is_some() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": {"message": "Webhook subscription already exists for this project"}})),
        )
            .into_response();
    }
    let id = guard.alloc_id("ws");
    // A made-up secret built at run time: base64 text, as Composio's `whsec_` secrets are.
    let secret = format!("whsec_{}", ["bWFk", "ZS11", "cC1z", "aWdu"].join(""));
    let version = body["version"].as_str().map(str::to_owned);
    let events = body["enabled_events"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|e| e.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    guard.subscription = Some(FakeSubscription {
        id: id.clone(),
        url,
        secret: secret.clone(),
        version,
        events,
    });
    (StatusCode::OK, Json(json!({"id": id, "secret": secret}))).into_response()
}

async fn delete_subscription(
    State(shared): State<Arc<Mutex<Shared>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> axum::response::Response {
    let mut guard = shared.lock().unwrap();
    if let Err(e) = check_auth(&headers, &mut guard) {
        return e.into_response();
    }
    if guard.subscription.as_ref().is_some_and(|s| s.id == id) {
        guard.subscription = None;
    }
    (StatusCode::OK, Json(json!({"status": "success"}))).into_response()
}

/// For the browser test: sends one signed event for a trigger instance (`{"trigger_id", "data",
/// "webhook_id"}`) to the subscription's address, now.
async fn test_deliver(
    State(shared): State<Arc<Mutex<Shared>>>,
    Json(body): Json<Value>,
) -> axum::response::Response {
    // The browser test knows only the trigger's type: `slug` picks its instance.
    let trigger_id = match (body["trigger_id"].as_str(), body["slug"].as_str()) {
        (Some(id), _) => id.to_owned(),
        (None, Some(slug)) => shared
            .lock()
            .unwrap()
            .trigger_instances
            .values()
            .find(|t| t.slug == slug)
            .map(|t| t.id.clone())
            .unwrap_or_default(),
        (None, None) => String::new(),
    };
    let webhook_id = body["webhook_id"].as_str().unwrap_or("msg_e2e").to_owned();
    let now_s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let (headers, bytes) = signed_trigger_event(
        &shared,
        &trigger_id,
        &webhook_id,
        now_s,
        body["data"].clone(),
    );
    let url = shared
        .lock()
        .unwrap()
        .subscription
        .as_ref()
        .map(|s| s.url.clone());
    let Some(url) = url else {
        return (
            StatusCode::CONFLICT,
            Json(json!({"error": "no subscription"})),
        )
            .into_response();
    };
    let status = post_loopback(&url, &headers, &bytes).await;
    (StatusCode::OK, Json(json!({"status": status}))).into_response()
}

fn default_toolkits() -> Vec<FakeToolkit> {
    let v1 = "20260101_00".to_owned();
    let gmail = FakeToolkit {
        slug: "gmail".to_owned(),
        name: "Gmail".to_owned(),
        description: "Read and send email through Gmail.".to_owned(),
        auth_schemes: vec!["OAUTH2".to_owned()],
        managed_auth_schemes: vec!["OAUTH2".to_owned()],
        versions: vec![v1.clone()],
        tools_by_version: HashMap::from([(
            v1.clone(),
            vec![
                FakeTool {
                    slug: "GMAIL_FETCH_EMAILS".to_owned(),
                    name: "Fetch Emails".to_owned(),
                    description: "List messages in the inbox.".to_owned(),
                    input_parameters: json!({
                        "type": "object",
                        "properties": { "q": { "type": "string" } }
                    }),
                    read_only: true,
                },
                FakeTool {
                    slug: "GMAIL_SEND_EMAIL".to_owned(),
                    name: "Send Email".to_owned(),
                    description: "Send an email message.".to_owned(),
                    input_parameters: json!({
                        "type": "object",
                        "properties": {
                            "to": { "type": "string" },
                            "subject": { "type": "string" },
                            "body": { "type": "string" }
                        },
                        "required": ["to", "subject"]
                    }),
                    read_only: false,
                },
            ],
        )]),
    };

    let googlecalendar = FakeToolkit {
        slug: "googlecalendar".to_owned(),
        name: "Google Calendar".to_owned(),
        description: "Read and create calendar events.".to_owned(),
        auth_schemes: vec!["OAUTH2".to_owned()],
        managed_auth_schemes: vec!["OAUTH2".to_owned()],
        versions: vec![v1.clone()],
        tools_by_version: HashMap::from([(
            v1.clone(),
            vec![FakeTool {
                slug: "GCAL_LIST_EVENTS".to_owned(),
                name: "List Events".to_owned(),
                description: "List upcoming calendar events.".to_owned(),
                input_parameters: json!({"type": "object", "properties": {}}),
                read_only: true,
            }],
        )]),
    };

    let slack = FakeToolkit {
        slug: "slack".to_owned(),
        name: "Slack".to_owned(),
        description: "Read channels and post Slack messages.".to_owned(),
        auth_schemes: vec!["OAUTH2".to_owned()],
        managed_auth_schemes: vec!["OAUTH2".to_owned()],
        versions: vec![v1.clone()],
        tools_by_version: HashMap::from([(
            v1.clone(),
            vec![
                FakeTool {
                    slug: "SLACK_LIST_CHANNELS".to_owned(),
                    name: "List Channels".to_owned(),
                    description: "List workspace channels.".to_owned(),
                    input_parameters: json!({"type": "object", "properties": {}}),
                    read_only: true,
                },
                FakeTool {
                    slug: "SLACK_SEND_MESSAGE".to_owned(),
                    name: "Send Message".to_owned(),
                    description: "Post a message to a Slack channel.".to_owned(),
                    input_parameters: json!({
                        "type": "object",
                        "properties": {
                            "channel": { "type": "string" },
                            "text": { "type": "string" }
                        },
                        "required": ["channel", "text"]
                    }),
                    read_only: false,
                },
            ],
        )]),
    };

    let github = FakeToolkit {
        slug: "github".to_owned(),
        name: "GitHub".to_owned(),
        description: "Repositories, issues and pull requests.".to_owned(),
        auth_schemes: vec!["OAUTH2".to_owned()],
        managed_auth_schemes: vec!["OAUTH2".to_owned()],
        versions: vec![v1.clone()],
        tools_by_version: HashMap::from([(
            v1.clone(),
            vec![FakeTool {
                slug: "GITHUB_LIST_ISSUES".to_owned(),
                name: "List Issues".to_owned(),
                description: "List issues in a repository.".to_owned(),
                input_parameters: json!({"type": "object", "properties": {}}),
                read_only: true,
            }],
        )]),
    };

    let linear = FakeToolkit {
        slug: "linear".to_owned(),
        name: "Linear".to_owned(),
        description: "Track issues and cycles in Linear.".to_owned(),
        auth_schemes: vec!["OAUTH2".to_owned()],
        managed_auth_schemes: vec!["OAUTH2".to_owned()],
        versions: vec![v1.clone()],
        tools_by_version: HashMap::from([(
            v1.clone(),
            vec![FakeTool {
                slug: "LINEAR_LIST_ISSUES".to_owned(),
                name: "List Linear Issues".to_owned(),
                description: "List issues in Linear.".to_owned(),
                input_parameters: json!({"type": "object", "properties": {}}),
                read_only: true,
            }],
        )]),
    };

    let notion = FakeToolkit {
        slug: "notion".to_owned(),
        name: "Notion".to_owned(),
        description: "Search and update Notion pages.".to_owned(),
        auth_schemes: vec!["OAUTH2".to_owned()],
        managed_auth_schemes: vec!["OAUTH2".to_owned()],
        versions: vec![v1.clone()],
        tools_by_version: HashMap::from([(
            v1.clone(),
            vec![FakeTool {
                slug: "NOTION_SEARCH_PAGES".to_owned(),
                name: "Search Pages".to_owned(),
                description: "Search Notion pages.".to_owned(),
                input_parameters: json!({"type": "object", "properties": {}}),
                read_only: true,
            }],
        )]),
    };

    let serpapi = FakeToolkit {
        slug: "serpapi".to_owned(),
        name: "SerpApi".to_owned(),
        description: "Web search through an API key.".to_owned(),
        auth_schemes: vec!["API_KEY".to_owned()],
        managed_auth_schemes: vec![],
        versions: vec![v1.clone()],
        tools_by_version: HashMap::from([(
            v1,
            vec![FakeTool {
                slug: "SERPAPI_SEARCH".to_owned(),
                name: "Web Search".to_owned(),
                description: "Run a search query.".to_owned(),
                input_parameters: json!({
                    "type": "object",
                    "properties": { "q": { "type": "string" } }
                }),
                read_only: true,
            }],
        )]),
    };

    vec![
        gmail,
        googlecalendar,
        slack,
        github,
        linear,
        notion,
        serpapi,
    ]
}
