//! Composio end to end on `/ws` and `/mcp` against the loopback stand-in Composio server.
//! Nothing here contacts Composio or any outside service.

mod common;
#[path = "../../connectors/tests/composio_standin/mod.rs"]
mod composio_standin;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Client, HoldingAdapter, PATIENCE, TestServer, next_run, post};
use composio_standin::{ComposioStandin, ExecuteMode, FakeAccount, FakeTool, FakeToolkit, Fault};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;
use zerohead_connectors::Limits;
use zerohead_core::{CompanyId, ComposioAccountStatus, ConnectorApproval, ConnectorId};
use zerohead_engine::EngineConfig;
use zerohead_runner::RunSpec;
use zerohead_server::{Config, PushMessage, PushTransport, Server};
use zerohead_store::NewComposioConnector;

struct NoPush;

impl PushTransport for NoPush {
    fn send(&self, _: &PushMessage) -> Result<u16, String> {
        Err("tests do not contact push services".into())
    }
}

fn made_up_key() -> String {
    ["made", "up", "composio", "server", "key", "424242"].join("-")
}

fn made_up_serp_key() -> String {
    ["made", "up", "serpapi", "server", "key", "999999"].join("-")
}

fn config(dir: &tempfile::TempDir) -> Config {
    Config {
        home: dir.path().join("data"),
        bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
        port: 0,
        web_dir: Some(dir.path().join("no-web-app")),
        allowed_hosts: Vec::new(),
        engine: EngineConfig {
            tick: Duration::from_millis(20),
            max_runs: 4,
            ..EngineConfig::default()
        },
        push: Some(Arc::new(NoPush)),
        connect_url: None,
        update: Default::default(),
        composio_cli: zerohead_server::ComposioCliOptions {
            search_path: false,
            ..Default::default()
        },
        harness: zerohead_server::harness::HarnessOptions {
            home: Some(dir.path().join("home")),
            search: Some(Vec::new()),
            ..Default::default()
        },
    }
}

struct Rig {
    server: TestServer,
    client: Client,
    specs: UnboundedReceiver<RunSpec>,
    company_id: String,
    standin: ComposioStandin,
    api_key: String,
}

impl Rig {
    async fn new() -> Self {
        Self::with_options(
            Limits {
                connect_timeout: Duration::from_secs(5),
                list_timeout: Duration::from_secs(5),
                call_timeout: Duration::from_secs(5),
                ..Limits::default()
            },
            Duration::from_millis(40),
            None,
        )
        .await
    }

    async fn with_options(
        limits: Limits,
        poll_interval: Duration,
        poll_max: Option<Duration>,
    ) -> Self {
        let api_key = made_up_key();
        let standin = ComposioStandin::start(&api_key).await;
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(&dir);
        let specs = HoldingAdapter::install(&mut cfg);
        let server = match poll_max {
            Some(max) => Server::start_with_composio_poll_for_test(
                cfg,
                limits,
                standin.url.clone(),
                poll_interval,
                max,
            )
            .await
            .unwrap(),
            None => Server::start_with_composio_for_test(
                cfg,
                limits,
                standin.url.clone(),
                poll_interval,
            )
            .await
            .unwrap(),
        };
        let server = TestServer { server, dir };
        server.connect_harnesses().await;
        let mut client = server.client().await;
        let company_id =
            client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
                .as_str()
                .unwrap()
                .to_owned();
        client
            .ok("events.subscribe", json!({"company_id": company_id}))
            .await;
        Self {
            server,
            client,
            specs,
            company_id,
            standin,
            api_key,
        }
    }

    async fn create_agent(&mut self, name: &str) -> String {
        self.client
            .ok(
                "agents.create",
                json!({
                    "company_id": self.company_id,
                    "name": name,
                    "title": "Engineer",
                    "adapter": "claude_code",
                    "instructions": "Help out."
                }),
            )
            .await["agent"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn start_run(&mut self, agent_id: &str) -> RunSpec {
        self.client
            .ok(
                "agents.run_now",
                json!({"company_id": self.company_id, "agent_id": agent_id}),
            )
            .await;
        next_run(&mut self.specs).await
    }

    async fn mcp(&self, spec: &RunSpec, body: Value) -> Value {
        let token = &spec.mcp.as_ref().unwrap().token;
        let url = format!("http://{}/mcp", self.server.server.local_address());
        let (status, answer) = post(&url, Some(token), body).await;
        assert_eq!(status, 200, "{answer}");
        answer
    }

    async fn wait_connector_status(&mut self, connector_id: &str, want: &str) -> Value {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let list = self
                .client
                .ok("connectors.list", json!({"company_id": self.company_id}))
                .await;
            if let Some(found) = list["connectors"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["id"] == connector_id)
                && found["composio"]["account_status"] == want
            {
                return found.clone();
            }
            assert!(
                Instant::now() < deadline,
                "connector {connector_id} never reached status {want}"
            );
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
}

#[tokio::test]
async fn a_connect_or_user_key_is_refused_with_where_to_find_the_project_key() {
    let mut rig = Rig::new().await;
    for prefix in ["ck_", "uak_"] {
        // Made up at run time; never a real key.
        let wrong = format!("{prefix}{}", ["made", "up", "key", "4242"].join(""));
        let before = rig.standin.requests_count();
        let err = rig
            .client
            .call("composio.set_key", json!({"api_key": wrong}))
            .await
            .unwrap_err();
        assert!(err.message.contains("ak_"), "{}", err.message);
        assert!(err.message.contains("API Keys"), "{}", err.message);
        assert!(err.message.contains("Composio platform"), "{}", err.message);
        assert!(!err.message.contains(&wrong));
        assert_eq!(
            rig.standin.requests_count(),
            before,
            "the key was sent to Composio"
        );
        let status = rig.client.ok("composio.status", json!({})).await;
        assert_eq!(status["key"], json!({"set": false}));
    }
}

#[tokio::test]
async fn milestone_1_key_is_sealed_tested_lists_toolkits_and_never_leaks() {
    let mut rig = Rig::new().await;

    // Initially unset.
    let status = rig.client.ok("composio.status", json!({})).await;
    assert_eq!(status["key"], json!({"set": false}));

    // Wrong key is refused, never echoed, never stored.
    let wrong = ["wrong", "composio", "key", "111111"].join("-");
    let err = rig
        .client
        .call("composio.set_key", json!({"api_key": wrong}))
        .await
        .unwrap_err();
    assert!(!err.message.contains(&wrong));
    let status = rig.client.ok("composio.status", json!({})).await;
    assert_eq!(status["key"], json!({"set": false}));

    // Valid key is accepted, sealed on disk, never returned.
    let set = rig
        .client
        .ok("composio.set_key", json!({"api_key": rig.api_key}))
        .await;
    assert_eq!(set["status"]["key"], json!({"set": true}));
    assert!(set["status"]["verified_at"].is_i64());
    assert!(!set.to_string().contains(&rig.api_key));

    // The raw SQLite file never holds the plaintext key.
    let db_bytes = std::fs::read(rig.server.dir.path().join("data/instance.sqlite")).unwrap();
    assert!(
        !db_bytes
            .windows(rig.api_key.len())
            .any(|w| w == rig.api_key.as_bytes()),
        "instance.sqlite contains the Composio API key in plaintext!"
    );

    // Test key passes, then fails cleanly when revoked at Composio.
    let tested = rig.client.ok("composio.test_key", json!({})).await;
    assert_eq!(tested["ok"], true);

    // Toolkits list surfaces featured toolkits first and supports search.
    let toolkits = rig.client.ok("composio.toolkits", json!({})).await;
    let slugs: Vec<&str> = toolkits["toolkits"]
        .as_array()
        .unwrap()
        .iter()
        .take(6)
        .map(|t| t["slug"].as_str().unwrap())
        .collect();
    assert_eq!(
        slugs,
        [
            "gmail",
            "googlecalendar",
            "slack",
            "github",
            "linear",
            "notion"
        ]
    );
    let searched = rig
        .client
        .ok("composio.toolkits", json!({"search": "serp"}))
        .await;
    assert_eq!(searched["toolkits"].as_array().unwrap().len(), 1);
    assert_eq!(searched["toolkits"][0]["slug"], "serpapi");

    // Rotating the key on Composio causes test_key to report ok: false.
    rig.standin
        .set_api_key(["rotated", "composio", "key", "888888"].join("-"));
    let bad_test = rig.client.ok("composio.test_key", json!({})).await;
    assert_eq!(bad_test["ok"], false);
    assert!(bad_test["detail"].is_string());

    // Remove key clears it.
    let removed = rig.client.ok("composio.remove_key", json!({})).await;
    assert_eq!(removed["key"], json!({"set": false}));
}

#[tokio::test]
async fn milestone_2_and_3_connect_poll_tools_approvals_versions_expiry_and_usage() {
    let mut rig = Rig::new().await;
    rig.client
        .ok("composio.set_key", json!({"api_key": rig.api_key}))
        .await;

    // 1. OAuth Connect Link for Gmail: returns redirect_url, polls until ACTIVE.
    let connected = rig
        .client
        .ok(
            "composio.connect",
            json!({"company_id": rig.company_id, "toolkit": "gmail"}),
        )
        .await;
    assert_eq!(connected["status"], "pending");
    let connector_id = connected["connector"]["id"].as_str().unwrap().to_owned();
    let account_id = connected["connected_account_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let redirect = connected["redirect_url"].as_str().unwrap();
    assert!(redirect.starts_with(&rig.standin.url));
    assert_eq!(connected["connector"]["kind"], "composio");
    assert_eq!(connected["connector"]["slug"], "gmail");
    assert_eq!(connected["connector"]["composio"]["version"], "20260101_00");

    // Complete sign-in on stand-in -> background poller flips status to active.
    rig.standin.set_account_status(&account_id, "ACTIVE");
    let active_conn = rig.wait_connector_status(&connector_id, "active").await;
    assert_eq!(active_conn["composio"]["account_status"], "active");

    // 2. API-key toolkit (SerpApi) connects immediately without storing provider key locally.
    let serp_key = made_up_serp_key();
    let serp = rig
        .client
        .ok(
            "composio.connect",
            json!({
                "company_id": rig.company_id,
                "toolkit": "serpapi",
                "api_key": serp_key,
            }),
        )
        .await;
    assert_eq!(serp["status"], "active");
    assert!(serp.get("redirect_url").is_none());
    assert!(!serp.to_string().contains(&serp_key));

    // 3. Tool picker listing via composio.toolkit_tools returns read_only hints.
    let tools_res = rig
        .client
        .ok(
            "composio.toolkit_tools",
            json!({"company_id": rig.company_id, "connector_id": connector_id}),
        )
        .await;
    assert_eq!(tools_res["pinned_version"], "20260101_00");
    let tools = tools_res["tools"].as_array().unwrap();
    assert!(
        tools
            .iter()
            .any(|t| t["name"] == "GMAIL_FETCH_EMAILS" && t["read_only"] == true)
    );
    assert!(
        tools
            .iter()
            .any(|t| t["name"] == "GMAIL_SEND_EMAIL" && t["read_only"] == false)
    );

    // 4. Grant Gmail tools to an agent; allow read tool without approval, keep send requiring approval.
    let agent_id = rig.create_agent("Ada").await;
    rig.client
        .ok(
            "connectors.set_tool_approval",
            json!({
                "company_id": rig.company_id,
                "connector_id": connector_id,
                "tool": "GMAIL_FETCH_EMAILS",
                "needs_approval": false,
            }),
        )
        .await;
    rig.client
        .ok(
            "connectors.grant",
            json!({
                "company_id": rig.company_id,
                "connector_id": connector_id,
                "agent_id": agent_id,
                "scope": {"type": "tools", "tools": ["GMAIL_FETCH_EMAILS", "GMAIL_SEND_EMAIL"]},
            }),
        )
        .await;

    // 5. Run agent, verify tools/list and tool execution + approval_run + monthly call count.
    let spec = rig.start_run(&agent_id).await;
    let listed = rig
        .mcp(
            &spec,
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
        )
        .await;
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"x_gmail_GMAIL_FETCH_EMAILS"));
    assert!(names.contains(&"x_gmail_GMAIL_SEND_EMAIL"));

    // Read call runs directly and increments monthly call count to 1.
    let fetch_res = rig
        .mcp(
            &spec,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {"name": "x_gmail_GMAIL_FETCH_EMAILS", "arguments": {"q": "hello"}}
            }),
        )
        .await;
    assert_eq!(fetch_res["result"]["isError"], false);
    assert_eq!(rig.standin.executions().len(), 1);
    assert_eq!(
        rig.standin.executions()[0].user_id.as_deref(),
        Some(format!("zh-{}", rig.company_id).as_str())
    );
    let accts = rig
        .client
        .ok("composio.accounts", json!({"company_id": rig.company_id}))
        .await;
    assert_eq!(accts["calls_this_month"], 1);

    // Send call needs approval -> does NOT hit Composio or increment usage.
    let send_ask = rig
        .mcp(
            &spec,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "x_gmail_GMAIL_SEND_EMAIL",
                    "arguments": {"to": "bob@example.test", "subject": "Update"}
                }
            }),
        )
        .await;
    let ask_text = send_ask["result"]["content"][0]["text"].as_str().unwrap();
    assert!(ask_text.contains("Approval ID:"));
    assert_eq!(rig.standin.executions().len(), 1);

    let approvals = rig
        .client
        .ok(
            "approvals.list",
            json!({"company_id": rig.company_id, "status": "pending"}),
        )
        .await;
    let approval_id = approvals["approvals"][0]["id"].as_str().unwrap().to_owned();
    rig.client
        .ok(
            "approvals.decide",
            json!({
                "company_id": rig.company_id,
                "approval_id": approval_id,
                "decision": "approved",
            }),
        )
        .await;

    // Run approved call once with approval_run -> executes once, count becomes 2.
    let ran = rig
        .mcp(
            &spec,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {"name": "approval_run", "arguments": {"approval_id": approval_id}}
            }),
        )
        .await;
    assert_eq!(ran["result"]["isError"], false);
    assert_eq!(rig.standin.executions().len(), 2);
    let accts = rig
        .client
        .ok("composio.accounts", json!({"company_id": rig.company_id}))
        .await;
    assert_eq!(accts["calls_this_month"], 2);

    // Second approval_run is refused.
    let again = rig
        .mcp(
            &spec,
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {"name": "approval_run", "arguments": {"approval_id": approval_id}}
            }),
        )
        .await;
    assert_eq!(again["result"]["isError"], true);
    assert_eq!(rig.standin.executions().len(), 2);

    // 6. Redaction: echoed Composio API key never reaches agent or connector_calls.
    rig.standin.set_execute_mode(ExecuteMode::EchoApiKey);
    let redacted = rig
        .mcp(
            &spec,
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {"name": "x_gmail_GMAIL_FETCH_EMAILS", "arguments": {}}
            }),
        )
        .await;
    assert!(!redacted.to_string().contains(&rig.api_key));
    let calls = rig
        .client
        .ok(
            "connectors.calls",
            json!({"company_id": rig.company_id, "connector_id": connector_id}),
        )
        .await;
    assert!(!calls.to_string().contains(&rig.api_key));
    rig.standin.set_execute_mode(ExecuteMode::Normal);

    // 7. Pinned version + explicit Update.
    rig.standin.add_version(
        "gmail",
        "20260201_00",
        vec![
            FakeTool {
                slug: "GMAIL_FETCH_EMAILS".into(),
                name: "Fetch Emails".into(),
                description: "v2 fetch".into(),
                input_parameters: json!({"type": "object"}),
                read_only: true,
            },
            FakeTool {
                slug: "GMAIL_NEW_V2".into(),
                name: "New V2".into(),
                description: "New tool in v2".into(),
                input_parameters: json!({"type": "object"}),
                read_only: true,
            },
        ],
    );
    let before_update = rig
        .client
        .ok(
            "composio.toolkit_tools",
            json!({"company_id": rig.company_id, "connector_id": connector_id}),
        )
        .await;
    assert_eq!(before_update["pinned_version"], "20260101_00");
    assert_eq!(before_update["latest_version"], "20260201_00");
    assert!(
        !before_update["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "GMAIL_NEW_V2")
    );

    let updated = rig
        .client
        .ok(
            "composio.update_version",
            json!({"company_id": rig.company_id, "connector_id": connector_id}),
        )
        .await;
    assert_eq!(updated["connector"]["composio"]["version"], "20260201_00");
    let after_update = rig
        .client
        .ok(
            "composio.toolkit_tools",
            json!({"company_id": rig.company_id, "connector_id": connector_id}),
        )
        .await;
    assert!(
        after_update["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "GMAIL_NEW_V2")
    );

    // 8. Expiry on failed call marks the connector expired.
    rig.standin.set_account_status(&account_id, "EXPIRED");
    let expired_call = rig
        .mcp(
            &spec,
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {"name": "x_gmail_GMAIL_FETCH_EMAILS", "arguments": {}}
            }),
        )
        .await;
    assert_eq!(expired_call["result"]["isError"], true);
    let marked = rig.wait_connector_status(&connector_id, "expired").await;
    assert_eq!(marked["composio"]["account_status"], "expired");

    // 9. Disconnect marks disconnected and removes account at Composio.
    let disconnected = rig
        .client
        .ok(
            "composio.disconnect",
            json!({"company_id": rig.company_id, "connector_id": connector_id}),
        )
        .await;
    assert_eq!(
        disconnected["connector"]["composio"]["account_status"],
        "disconnected"
    );
}

#[tokio::test]
async fn transient_failures_never_mark_account_expired_and_use_plain_words() {
    let limits = Limits {
        connect_timeout: Duration::from_millis(120),
        list_timeout: Duration::from_secs(5),
        call_timeout: Duration::from_millis(120),
        ..Limits::default()
    };
    let mut rig = Rig::with_options(limits, Duration::from_millis(40), None).await;
    rig.client
        .ok("composio.set_key", json!({"api_key": rig.api_key}))
        .await;

    // Connect Gmail and activate it.
    let connected = rig
        .client
        .ok(
            "composio.connect",
            json!({"company_id": rig.company_id, "toolkit": "gmail"}),
        )
        .await;
    let connector_id = connected["connector"]["id"].as_str().unwrap().to_owned();
    let account_id = connected["connected_account_id"]
        .as_str()
        .unwrap()
        .to_owned();
    rig.standin.set_account_status(&account_id, "ACTIVE");
    rig.wait_connector_status(&connector_id, "active").await;

    let agent_id = rig.create_agent("Ada").await;
    rig.client
        .ok(
            "connectors.set_tool_approval",
            json!({
                "company_id": rig.company_id,
                "connector_id": connector_id,
                "tool": "GMAIL_FETCH_EMAILS",
                "needs_approval": false,
            }),
        )
        .await;
    rig.client
        .ok(
            "connectors.grant",
            json!({
                "company_id": rig.company_id,
                "connector_id": connector_id,
                "agent_id": agent_id,
                "scope": {"type": "tools", "tools": ["GMAIL_FETCH_EMAILS"]},
            }),
        )
        .await;
    let spec = rig.start_run(&agent_id).await;
    let plain = "Composio could not be reached. Try again later.";

    // 1. Direct execute failures: 429, 500, 503, timeout, bad JSON, unreadable JSON.
    let mut expected_calls = 0i64;
    for (idx, (label, mode)) in [
        ("429", ExecuteMode::RateLimited),
        ("500", ExecuteMode::ServerError(500)),
        ("503", ExecuteMode::ServerError(503)),
        ("timeout", ExecuteMode::DelayMs(300)),
        ("bad_json", ExecuteMode::BadJson),
        ("unreadable_json", ExecuteMode::UnreadableJson),
    ]
    .into_iter()
    .enumerate()
    {
        rig.standin.clear_executions();
        rig.standin.set_execute_mode(mode);
        let res = rig
            .mcp(
                &spec,
                json!({
                    "jsonrpc": "2.0",
                    "id": 100 + idx,
                    "method": "tools/call",
                    "params": {"name": "x_gmail_GMAIL_FETCH_EMAILS", "arguments": {}}
                }),
            )
            .await;
        assert_eq!(res["result"]["isError"], true, "isError for {label}");
        let text = res["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains(plain),
            "expected plain words on {label}, got: {text}"
        );
        assert!(!text.contains(&rig.api_key), "leaked key on {label}");
        assert_eq!(rig.standin.executions().len(), 1, "no retry on {label}");
        expected_calls += 1;
        let accts = rig
            .client
            .ok("composio.accounts", json!({"company_id": rig.company_id}))
            .await;
        assert_eq!(
            accts["calls_this_month"], expected_calls,
            "call must not be counted twice on {label}"
        );
        assert_eq!(
            accts["accounts"][0]["status"], "active",
            "account must stay active on execute {label}"
        );
    }

    // 2. Execute returns 401, then GET /connected_accounts/{id} fails transiently:
    //    401, 429, 500, 503, timeout, bad JSON, unreadable JSON -> account MUST stay active!
    rig.standin.set_execute_mode(ExecuteMode::Unauthorized);
    for (idx, (label, fault)) in [
        ("401", Fault::Unauthorized),
        ("429", Fault::RateLimited),
        ("500", Fault::ServerError(500)),
        ("503", Fault::ServerError(503)),
        ("timeout", Fault::DelayMs(300)),
        ("bad_json", Fault::BadJson),
        ("unreadable_json", Fault::UnreadableJson),
        ("404_unreadable", Fault::NotFoundUnreadable),
    ]
    .into_iter()
    .enumerate()
    {
        rig.standin.set_account_get_fault(Some(fault));
        let res = rig
            .mcp(
                &spec,
                json!({
                    "jsonrpc": "2.0",
                    "id": 200 + idx,
                    "method": "tools/call",
                    "params": {"name": "x_gmail_GMAIL_FETCH_EMAILS", "arguments": {}}
                }),
            )
            .await;
        assert_eq!(res["result"]["isError"], true, "isError on confirm {label}");
        let accts = rig
            .client
            .ok("composio.accounts", json!({"company_id": rig.company_id}))
            .await;
        assert_eq!(
            accts["accounts"][0]["status"], "active",
            "account must NOT be marked expired when confirmation GET returns {label}"
        );
    }

    // 3. Confirmed expiry: REVOKED, INACTIVE, or explicit 404/410 DO mark expired.
    for (idx, (label, setup)) in [
        ("REVOKED", (None, Some("REVOKED"))),
        ("INACTIVE", (None, Some("INACTIVE"))),
        ("404", (Some(Fault::NotFound), None)),
        ("410", (Some(Fault::Gone), None)),
    ]
    .into_iter()
    .enumerate()
    {
        // Reset connector back to active by reconnecting via stand-in.
        rig.standin.set_account_get_fault(None);
        rig.standin.set_execute_mode(ExecuteMode::Normal);
        let re = rig
            .client
            .ok(
                "composio.connect",
                json!({"company_id": rig.company_id, "toolkit": "gmail"}),
            )
            .await;
        let new_acct = re["connected_account_id"].as_str().unwrap().to_owned();
        rig.standin.set_account_status(&new_acct, "ACTIVE");
        rig.wait_connector_status(&connector_id, "active").await;

        if let Some(status) = setup.1 {
            rig.standin.set_account_status(&new_acct, status);
        }
        rig.standin.set_account_get_fault(setup.0);
        rig.standin.set_execute_mode(ExecuteMode::Unauthorized);
        let res = rig
            .mcp(
                &spec,
                json!({
                    "jsonrpc": "2.0",
                    "id": 300 + idx,
                    "method": "tools/call",
                    "params": {"name": "x_gmail_GMAIL_FETCH_EMAILS", "arguments": {}}
                }),
            )
            .await;
        assert_eq!(res["result"]["isError"], true, "isError for {label}");
        let marked = rig.wait_connector_status(&connector_id, "expired").await;
        assert_eq!(
            marked["composio"]["account_status"], "expired",
            "confirmed {label} should mark account expired"
        );
    }
}

#[tokio::test]
async fn key_check_handles_401_429_5xx_timeout_and_bad_json() {
    let limits = Limits {
        connect_timeout: Duration::from_millis(120),
        list_timeout: Duration::from_secs(5),
        call_timeout: Duration::from_secs(5),
        ..Limits::default()
    };
    let mut rig = Rig::with_options(limits, Duration::from_millis(40), None).await;
    let plain = "Composio could not be reached. Try again later.";

    for (label, fault, expect_plain) in [
        ("401", Fault::Unauthorized, false),
        ("429", Fault::RateLimited, true),
        ("500", Fault::ServerError(500), true),
        ("timeout", Fault::DelayMs(300), true),
        ("bad_json", Fault::BadJson, true),
        ("unreadable_json", Fault::UnreadableJson, true),
    ] {
        rig.standin.set_toolkits_fault(Some(fault));
        let err = rig
            .client
            .call("composio.set_key", json!({"api_key": rig.api_key}))
            .await
            .expect_err(&format!("set_key should fail on {label}"));
        assert!(
            !err.message.contains(&rig.api_key),
            "set_key leaked key on {label}"
        );
        if expect_plain {
            assert!(
                err.message.contains(plain),
                "set_key on {label} expected plain words, got: {}",
                err.message
            );
        }
    }

    // Save the valid key, then test_key under each fault.
    rig.standin.set_toolkits_fault(None);
    rig.client
        .ok("composio.set_key", json!({"api_key": rig.api_key}))
        .await;

    for (label, fault, expect_plain) in [
        ("401", Fault::Unauthorized, false),
        ("429", Fault::RateLimited, true),
        ("500", Fault::ServerError(500), true),
        ("timeout", Fault::DelayMs(300), true),
        ("bad_json", Fault::BadJson, true),
        ("unreadable_json", Fault::UnreadableJson, true),
    ] {
        rig.standin.set_toolkits_fault(Some(fault));
        let res = rig.client.ok("composio.test_key", json!({})).await;
        assert_eq!(res["ok"], false, "test_key ok=false on {label}");
        let detail = res["detail"].as_str().unwrap_or("");
        assert!(
            !detail.contains(&rig.api_key),
            "test_key leaked key on {label}"
        );
        if expect_plain {
            assert_eq!(detail, plain, "test_key wording on {label}");
        }
    }
}

#[tokio::test]
async fn unfinished_sign_in_ends_failed_not_expired_and_handles_polling_faults() {
    let limits = Limits {
        connect_timeout: Duration::from_millis(100),
        list_timeout: Duration::from_secs(5),
        call_timeout: Duration::from_secs(5),
        ..Limits::default()
    };
    let mut rig = Rig::with_options(
        limits,
        Duration::from_millis(30),
        Some(Duration::from_millis(140)),
    )
    .await;
    rig.client
        .ok("composio.set_key", json!({"api_key": rig.api_key}))
        .await;

    // 1. Unfinished sign-in (stays INITIATED past poll_max) ends `failed`, never `expired`.
    let conn1 = rig
        .client
        .ok(
            "composio.connect",
            json!({"company_id": rig.company_id, "toolkit": "gmail"}),
        )
        .await;
    let gmail_id = conn1["connector"]["id"].as_str().unwrap().to_owned();
    let failed = rig.wait_connector_status(&gmail_id, "failed").await;
    assert_eq!(failed["composio"]["account_status"], "failed");

    // 1b. Composio later calls that never-finished account EXPIRED: a refresh keeps it `failed`
    //     ("Sign-in not finished"), because only a signed-in account can expire.
    let gmail_acct = conn1["connected_account_id"].as_str().unwrap().to_owned();
    rig.standin.set_account_status(&gmail_acct, "EXPIRED");
    let refreshed = rig
        .client
        .ok(
            "composio.accounts",
            json!({"company_id": rig.company_id, "refresh": true}),
        )
        .await;
    let gmail_now = refreshed["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["connector_id"] == gmail_id)
        .unwrap();
    assert_eq!(gmail_now["status"], "failed");
    let gmail_stored = rig.wait_connector_status(&gmail_id, "failed").await;
    assert_eq!(gmail_stored["composio"]["account_status"], "failed");

    // 2. Transient faults (429/500/bad JSON) during polling don't stop it; if user finishes
    //    before the deadline check, the final check at deadline sees ACTIVE and marks `active`.
    rig.standin.set_account_get_fault(Some(Fault::RateLimited));
    let conn2 = rig
        .client
        .ok(
            "composio.connect",
            json!({"company_id": rig.company_id, "toolkit": "slack"}),
        )
        .await;
    let slack_id = conn2["connector"]["id"].as_str().unwrap().to_owned();
    let slack_acct = conn2["connected_account_id"].as_str().unwrap().to_owned();
    tokio::time::sleep(Duration::from_millis(60)).await;
    // Still pending while fault is active.
    let list = rig
        .client
        .ok("connectors.list", json!({"company_id": rig.company_id}))
        .await;
    let slack_now = list["connectors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == slack_id)
        .unwrap();
    assert_eq!(slack_now["composio"]["account_status"], "pending");
    // Clear fault and activate before deadline -> finishes active.
    rig.standin.set_account_status(&slack_acct, "ACTIVE");
    rig.standin.set_account_get_fault(None);
    let active = rig.wait_connector_status(&slack_id, "active").await;
    assert_eq!(active["composio"]["account_status"], "active");

    // 3. Each fault, lasting through the deadline, ends `failed`, never `expired`.
    for (label, fault) in [
        ("401", Fault::Unauthorized),
        ("429", Fault::RateLimited),
        ("500", Fault::ServerError(500)),
        ("503", Fault::ServerError(503)),
        ("timeout", Fault::DelayMs(300)),
        ("bad_json", Fault::BadJson),
        ("unreadable_json", Fault::UnreadableJson),
    ] {
        rig.standin.set_account_get_fault(Some(fault));
        let conn3 = rig
            .client
            .ok(
                "composio.connect",
                json!({"company_id": rig.company_id, "toolkit": "linear"}),
            )
            .await;
        assert_eq!(
            conn3["connector"]["composio"]["account_status"], "pending",
            "{label}"
        );
        let linear_id = conn3["connector"]["id"].as_str().unwrap().to_owned();
        let linear_failed = rig.wait_connector_status(&linear_id, "failed").await;
        assert_eq!(
            linear_failed["composio"]["account_status"], "failed",
            "polling through {label}"
        );
    }
    rig.standin.set_account_get_fault(None);

    // 4. Removing the Composio key while polling transitions pending -> failed (no stuck pending).
    let conn4 = rig
        .client
        .ok(
            "composio.connect",
            json!({"company_id": rig.company_id, "toolkit": "notion"}),
        )
        .await;
    let notion_id = conn4["connector"]["id"].as_str().unwrap().to_owned();
    rig.client.ok("composio.remove_key", json!({})).await;
    let notion_failed = rig.wait_connector_status(&notion_id, "failed").await;
    assert_eq!(notion_failed["composio"]["account_status"], "failed");
}

#[tokio::test]
async fn disconnected_call_not_counted_missing_version_refused_and_failed_disconnect_recorded() {
    let mut rig = Rig::new().await;
    rig.client
        .ok("composio.set_key", json!({"api_key": rig.api_key}))
        .await;

    // Minor 2: toolkit with no reported version is refused instead of inventing "20260101_00".
    rig.standin.add_toolkit(FakeToolkit {
        slug: "noversion".into(),
        name: "No Version App".into(),
        description: "Reports no version.".into(),
        auth_schemes: vec!["OAUTH2".into()],
        managed_auth_schemes: vec!["OAUTH2".into()],
        versions: vec![],
        tools_by_version: Default::default(),
    });
    let err = rig
        .client
        .call(
            "composio.connect",
            json!({"company_id": rig.company_id, "toolkit": "noversion"}),
        )
        .await
        .expect_err("toolkit with no version must be refused");
    assert!(
        err.message.to_ascii_lowercase().contains("version"),
        "expected version error, got: {}",
        err.message
    );

    // Connect Gmail, activate, grant, then disconnect while Composio DELETE returns 500 (Minor 3).
    let conn = rig
        .client
        .ok(
            "composio.connect",
            json!({"company_id": rig.company_id, "toolkit": "gmail"}),
        )
        .await;
    let connector_id = conn["connector"]["id"].as_str().unwrap().to_owned();
    let account_id = conn["connected_account_id"].as_str().unwrap().to_owned();
    rig.standin.set_account_status(&account_id, "ACTIVE");
    rig.wait_connector_status(&connector_id, "active").await;

    let agent_id = rig.create_agent("Ada").await;
    rig.client
        .ok(
            "connectors.set_tool_approval",
            json!({
                "company_id": rig.company_id,
                "connector_id": connector_id,
                "tool": "GMAIL_FETCH_EMAILS",
                "needs_approval": false,
            }),
        )
        .await;
    rig.client
        .ok(
            "connectors.grant",
            json!({
                "company_id": rig.company_id,
                "connector_id": connector_id,
                "agent_id": agent_id,
                "scope": {"type": "tools", "tools": ["GMAIL_FETCH_EMAILS"]},
            }),
        )
        .await;

    rig.standin
        .set_delete_account_fault(Some(Fault::ServerError(500)));
    let disc = rig
        .client
        .ok(
            "composio.disconnect",
            json!({"company_id": rig.company_id, "connector_id": connector_id}),
        )
        .await;
    assert_eq!(
        disc["connector"]["composio"]["account_status"],
        "disconnected"
    );
    rig.standin.set_delete_account_fault(None);

    // Activity entry records that remote deletion failed.
    let activity = rig
        .client
        .ok("activity.list", json!({"company_id": rig.company_id}))
        .await;
    let disc_entry = activity["activity"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["action"] == "composio.disconnected")
        .expect("expected composio.disconnected activity entry");
    assert_eq!(disc_entry["details"]["remote_deleted"], false);
    assert!(disc_entry["details"]["remote_error"].is_string());

    // Minor 1: calling a disconnected Composio connector must NOT increment calls_this_month.
    let spec = rig.start_run(&agent_id).await;
    let res = rig
        .mcp(
            &spec,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {"name": "x_gmail_GMAIL_FETCH_EMAILS", "arguments": {}}
            }),
        )
        .await;
    assert_eq!(res["result"]["isError"], true);
    assert!(rig.standin.executions().is_empty());
    let accts = rig
        .client
        .ok("composio.accounts", json!({"company_id": rig.company_id}))
        .await;
    assert_eq!(
        accts["calls_this_month"], 0,
        "local not-signed-in refusal must not increment monthly call count"
    );
}

impl Rig {
    async fn connect_serpapi(&mut self) -> String {
        self.client
            .ok("composio.set_key", json!({"api_key": self.api_key}))
            .await;
        let serp = self
            .client
            .ok(
                "composio.connect",
                json!({
                    "company_id": self.company_id,
                    "toolkit": "serpapi",
                    "api_key": made_up_serp_key(),
                }),
            )
            .await;
        assert_eq!(serp["status"], "active");
        serp["connector"]["id"].as_str().unwrap().to_owned()
    }

    async fn grant(&mut self, connector_id: &str, agent_id: &str) -> Result<Value, String> {
        self.client
            .call(
                "connectors.grant",
                json!({
                    "company_id": self.company_id,
                    "connector_id": connector_id,
                    "agent_id": agent_id,
                    "scope": {"type": "tools", "tools": ["SERPAPI_SEARCH"]},
                }),
            )
            .await
            .map_err(|error| zerohead_core::enum_str(&error.code))
    }

    async fn tool_names(&self, spec: &RunSpec) -> Vec<String> {
        let listed = self
            .mcp(
                spec,
                json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
            )
            .await;
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    }

    async fn call_tool(&self, spec: &RunSpec, name: &str, arguments: Value) -> Value {
        self.mcp(
            spec,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {"name": name, "arguments": arguments}
            }),
        )
        .await
    }

    async fn end_run(&mut self, spec: &RunSpec) {
        self.client
            .ok(
                "runs.cancel",
                json!({"company_id": self.company_id, "run_id": spec.run_id}),
            )
            .await;
        let deadline = Instant::now() + PATIENCE;
        loop {
            let event = self.client.event_named("run.finished").await;
            if event["data"]["run"]["id"] == spec.run_id.as_str() {
                return;
            }
            assert!(Instant::now() < deadline, "the run never ended");
        }
    }
}

/// `plan/11` with `plan/12`: an archived agent's pending Composio approval is retired with its
/// other approvals and `approval_run` refuses it after a restore; an archived or deleted agent
/// gets no Composio grant and no tool; deleting it removes its Composio grants.
#[tokio::test]
async fn archived_and_deleted_agents_get_no_composio_tools_grants_or_approvals() {
    let mut rig = Rig::new().await;
    let connector_id = rig.connect_serpapi().await;
    let bo = rig.create_agent("Bo").await;
    rig.grant(&connector_id, &bo).await.unwrap();

    // Bo asks for a Composio call that needs the owner's approval (the default rule).
    let spec = rig.start_run(&bo).await;
    assert!(
        rig.tool_names(&spec)
            .await
            .contains(&"x_serpapi_SERPAPI_SEARCH".to_owned())
    );
    let asked = rig
        .call_tool(&spec, "x_serpapi_SERPAPI_SEARCH", json!({"q": "zerohead"}))
        .await;
    assert!(
        asked["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Approval ID:"),
        "{asked}"
    );
    let pending = rig
        .client
        .ok(
            "approvals.list",
            json!({"company_id": rig.company_id, "status": "pending"}),
        )
        .await;
    let approval_id = pending["approvals"][0]["id"].as_str().unwrap().to_owned();
    rig.end_run(&spec).await;

    // Archived: the approval is retired, the old run's token opens nothing, no grant is taken.
    rig.client
        .ok(
            "agents.archive",
            json!({"company_id": rig.company_id, "agent_id": bo}),
        )
        .await;
    let approval = rig
        .client
        .ok(
            "approvals.get",
            json!({"company_id": rig.company_id, "approval_id": approval_id}),
        )
        .await;
    assert_eq!(approval["approval"]["status"], "rejected");
    let url = format!("http://{}/mcp", rig.server.server.local_address());
    let token = &spec.mcp.as_ref().unwrap().token;
    let (status, _) = post(
        &url,
        Some(token),
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
    )
    .await;
    assert_eq!(status, 401, "an ended run's token lists no tool");
    assert_eq!(rig.grant(&connector_id, &bo).await.unwrap_err(), "conflict");
    assert_eq!(
        rig.client
            .fails(
                "agents.run_now",
                json!({"company_id": rig.company_id, "agent_id": bo}),
            )
            .await,
        "conflict"
    );

    // Restored and resumed: the retired approval stays refused, and nothing reaches Composio.
    rig.client
        .ok(
            "agents.restore",
            json!({"company_id": rig.company_id, "agent_id": bo}),
        )
        .await;
    rig.client
        .ok(
            "agents.update",
            json!({"company_id": rig.company_id, "agent_id": bo, "status": "active"}),
        )
        .await;
    let spec = rig.start_run(&bo).await;
    let refused = rig
        .call_tool(&spec, "approval_run", json!({"approval_id": approval_id}))
        .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(rig.standin.executions().is_empty());
    rig.end_run(&spec).await;

    // Deleted: its Composio grant goes with it, said by `connector.revoked`.
    rig.client
        .ok(
            "agents.archive",
            json!({"company_id": rig.company_id, "agent_id": bo}),
        )
        .await;
    rig.client
        .ok(
            "agents.delete",
            json!({"company_id": rig.company_id, "agent_id": bo}),
        )
        .await;
    let revoked = rig.client.event_named("connector.revoked").await;
    assert_eq!(revoked["data"]["connector_id"], connector_id.as_str());
    assert_eq!(revoked["data"]["agent_id"], bo.as_str());
    let grants = rig
        .client
        .ok(
            "connectors.grants",
            json!({"company_id": rig.company_id, "connector_id": connector_id}),
        )
        .await;
    assert!(grants["grants"].as_array().unwrap().is_empty(), "{grants}");
    assert_eq!(
        rig.grant(&connector_id, &bo).await.unwrap_err(),
        "not_found"
    );
    assert!(rig.standin.executions().is_empty());
}

/// `plan/11` with `plan/14`: an agent that works on its own is granted Composio tools like any
/// other, sees them and calls them.
#[tokio::test]
async fn an_agent_on_its_own_is_granted_and_calls_composio_tools() {
    let mut rig = Rig::new().await;
    let connector_id = rig.connect_serpapi().await;
    let sol = rig
        .client
        .ok(
            "agents.create",
            json!({
                "company_id": rig.company_id,
                "name": "Sol",
                "title": "Researcher",
                "adapter": "claude_code",
                "instructions": "Look things up.",
                "independent": true,
            }),
        )
        .await;
    assert_eq!(sol["agent"]["independent"], true);
    let sol = sol["agent"]["id"].as_str().unwrap().to_owned();
    rig.grant(&connector_id, &sol).await.unwrap();
    rig.client
        .ok(
            "connectors.set_tool_approval",
            json!({
                "company_id": rig.company_id,
                "connector_id": connector_id,
                "tool": "SERPAPI_SEARCH",
                "needs_approval": false,
            }),
        )
        .await;

    let spec = rig.start_run(&sol).await;
    assert!(
        rig.tool_names(&spec)
            .await
            .contains(&"x_serpapi_SERPAPI_SEARCH".to_owned())
    );
    let called = rig
        .call_tool(&spec, "x_serpapi_SERPAPI_SEARCH", json!({"q": "zerohead"}))
        .await;
    assert_eq!(called["result"]["isError"], false, "{called}");
    assert_eq!(rig.standin.executions().len(), 1);
    rig.end_run(&spec).await;
}

#[tokio::test]
async fn import_from_composio_adds_project_accounts_is_idempotent_executes_and_marks_revoked_expired()
 {
    let mut rig = Rig::new().await;
    rig.client
        .ok("composio.set_key", json!({"api_key": rig.api_key}))
        .await;

    // Two active Gmail accounts under external project users, one active Slack, and one non-active.
    rig.standin.add_account(FakeAccount {
        id: "ca_gmail_1".into(),
        user_id: "owner-personal".into(),
        toolkit_slug: "gmail".into(),
        auth_config_id: "ac_gmail".into(),
        auth_scheme: "OAUTH2".into(),
        status: "ACTIVE".into(),
        api_key: None,
        label: Some("alice@example.com".into()),
    });
    rig.standin.add_account(FakeAccount {
        id: "ca_gmail_2".into(),
        user_id: "owner-work".into(),
        toolkit_slug: "gmail".into(),
        auth_config_id: "ac_gmail".into(),
        auth_scheme: "OAUTH2".into(),
        status: "ACTIVE".into(),
        api_key: None,
        label: None,
    });
    rig.standin.add_account(FakeAccount {
        id: "ca_slack_1".into(),
        user_id: "team-user".into(),
        toolkit_slug: "slack".into(),
        auth_config_id: "ac_slack".into(),
        auth_scheme: "OAUTH2".into(),
        status: "ACTIVE".into(),
        api_key: None,
        label: None,
    });
    rig.standin.add_account(FakeAccount {
        id: "ca_inactive".into(),
        user_id: "team-user".into(),
        toolkit_slug: "notion".into(),
        auth_config_id: "ac_notion".into(),
        auth_scheme: "OAUTH2".into(),
        status: "INITIATED".into(),
        api_key: None,
        label: None,
    });

    let first = rig
        .client
        .ok("composio.import", json!({"company_id": rig.company_id}))
        .await;
    let imported = first["imported"].as_array().unwrap();
    assert_eq!(imported.len(), 3, "{first}");

    let list = rig
        .client
        .ok("connectors.list", json!({"company_id": rig.company_id}))
        .await;
    let conns = list["connectors"].as_array().unwrap();
    assert_eq!(conns.len(), 3, "{conns:?}");

    let gmail_1 = conns
        .iter()
        .find(|c| c["composio"]["account_id"] == "ca_gmail_1")
        .unwrap();
    let gmail_2 = conns
        .iter()
        .find(|c| c["composio"]["account_id"] == "ca_gmail_2")
        .unwrap();
    let slack_1 = conns
        .iter()
        .find(|c| c["composio"]["account_id"] == "ca_slack_1")
        .unwrap();

    assert_eq!(gmail_1["composio"]["imported"], true);
    assert_eq!(gmail_1["composio"]["user_id"], "owner-personal");
    assert_eq!(gmail_1["name"], "Gmail (alice@example.com)");
    assert!(
        gmail_2["name"].as_str().unwrap().starts_with("Gmail (")
            && (gmail_2["name"].as_str().unwrap().contains("mail_2")
                || gmail_2["name"].as_str().unwrap().contains("ca_gmail_2")),
        "expected labeled second gmail name, got {}",
        gmail_2["name"]
    );
    assert_eq!(slack_1["name"], "Slack");
    assert_eq!(slack_1["composio"]["imported"], true);
    assert_eq!(slack_1["composio"]["user_id"], "team-user");

    // Calling import again makes none twice.
    let second = rig
        .client
        .ok("composio.import", json!({"company_id": rig.company_id}))
        .await;
    assert!(
        second["imported"].as_array().unwrap().is_empty(),
        "{second}"
    );

    // Imported connector executes using its own account user_id and connected_account_id.
    let ada = rig.create_agent("Ada").await;
    let gmail_id = gmail_1["id"].as_str().unwrap().to_owned();
    rig.client
        .ok(
            "connectors.grant",
            json!({
                "company_id": rig.company_id,
                "connector_id": gmail_id,
                "agent_id": ada,
                "scope": {"type": "connector"},
            }),
        )
        .await;
    rig.client
        .ok(
            "connectors.update",
            json!({
                "company_id": rig.company_id,
                "connector_id": gmail_id,
                "approval": {"type": "never"},
            }),
        )
        .await;
    let spec = rig.start_run(&ada).await;
    let tools = rig.tool_names(&spec).await;
    assert!(
        tools.contains(&format!(
            "x_{}_GMAIL_SEND_EMAIL",
            gmail_1["slug"].as_str().unwrap()
        )),
        "{tools:?}"
    );
    let call = rig
        .call_tool(
            &spec,
            &format!("x_{}_GMAIL_SEND_EMAIL", gmail_1["slug"].as_str().unwrap()),
            json!({"to": "bob@example.com"}),
        )
        .await;
    assert_eq!(call["result"]["isError"], false, "{call}");
    let execs = rig.standin.executions();
    assert_eq!(execs.len(), 1);
    assert_eq!(execs[0].user_id.as_deref(), Some("owner-personal"));
    assert_eq!(execs[0].connected_account_id.as_deref(), Some("ca_gmail_1"));
    rig.end_run(&spec).await;

    // A revoked account becomes `expired` without removing connector, grants, or call logs.
    rig.standin.set_account_status("ca_gmail_1", "REVOKED");
    rig.standin.remove_account("ca_slack_1");
    rig.client
        .ok("composio.import", json!({"company_id": rig.company_id}))
        .await;
    let after = rig
        .client
        .ok("connectors.list", json!({"company_id": rig.company_id}))
        .await;
    let after_conns = after["connectors"].as_array().unwrap();
    assert_eq!(after_conns.len(), 3);
    assert_eq!(
        after_conns.iter().find(|c| c["id"] == gmail_id).unwrap()["composio"]["account_status"],
        "expired"
    );
    assert_eq!(
        after_conns
            .iter()
            .find(|c| c["composio"]["account_id"] == "ca_slack_1")
            .unwrap()["composio"]["account_status"],
        "expired"
    );
    let calls = rig
        .client
        .ok(
            "connectors.calls",
            json!({"company_id": rig.company_id, "connector_id": gmail_id}),
        )
        .await;
    assert_eq!(calls["calls"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn import_dedupes_accounts_skips_missing_user_id_races_safely_and_validates_reconnect_toolkit()
 {
    let mut rig = Rig::new().await;
    rig.client
        .ok("composio.set_key", json!({"api_key": rig.api_key}))
        .await;

    // Duplicate across pages (`set_duplicate_accounts_across_pages`) + missing user_id + valid slack.
    rig.standin.set_page_size(1);
    rig.standin.set_duplicate_accounts_across_pages(true);
    rig.standin.add_account(FakeAccount {
        id: "ca_slack_only".into(),
        user_id: "owner-slack".into(),
        toolkit_slug: "slack".into(),
        auth_config_id: "ac_slack".into(),
        auth_scheme: "OAUTH2".into(),
        status: "ACTIVE".into(),
        api_key: None,
        label: None,
    });
    rig.standin.add_account(FakeAccount {
        id: "ca_no_user".into(),
        user_id: "   ".into(),
        toolkit_slug: "slack".into(),
        auth_config_id: "ac_slack".into(),
        auth_scheme: "OAUTH2".into(),
        status: "ACTIVE".into(),
        api_key: None,
        label: None,
    });

    let first = rig
        .client
        .ok("composio.import", json!({"company_id": rig.company_id}))
        .await;
    // Empty `user_id` is skipped and reported in `skipped`; duplicate `ca_slack_only` is deduped,
    // so the single Slack account keeps the clean name "Slack" rather than "Slack (...)".
    assert_eq!(first["skipped"], 1, "{first}");
    let imported = first["imported"].as_array().unwrap();
    assert_eq!(imported.len(), 1, "{first}");
    assert_eq!(imported[0]["composio"]["account_id"], "ca_slack_only");
    assert_eq!(imported[0]["name"], "Slack");
    let slack_id = imported[0]["id"].as_str().unwrap().to_owned();

    let created_ev = rig.client.event_named("connector.created").await;
    assert_eq!(created_ev["data"]["connector"]["id"], slack_id.as_str());
    assert!(rig.client.no_event_within(Duration::from_millis(80)).await);

    // Reconnecting by `connector_id` refuses when `toolkit` differs from the stored connector's.
    let mismatch = rig
        .client
        .call(
            "composio.connect",
            json!({
                "company_id": rig.company_id,
                "toolkit": "gmail",
                "connector_id": slack_id,
            }),
        )
        .await
        .expect_err("mismatched toolkit on reconnect must be refused");
    assert_eq!(zerohead_core::enum_str(&mismatch.code), "invalid");

    // An imported connector stored without a user_id never falls back to `zh-<company_id>`.
    let bad_id = ConnectorId::new();
    {
        let db = rig
            .server
            .server
            .store()
            .company(&CompanyId::from(rig.company_id.clone()))
            .unwrap();
        db.create_composio_connector(NewComposioConnector {
            id: bad_id.clone(),
            slug: "badimp".into(),
            name: "Bad Imported".into(),
            toolkit: "gmail".into(),
            version: "20260101_00".into(),
            account_id: Some("ca_bad_no_uid".into()),
            account_status: ComposioAccountStatus::Active,
            auth_config_id: None,
            user_id: None,
            imported: true,
            approval: ConnectorApproval::Never,
        })
        .unwrap();
    }
    let ada = rig.create_agent("Ada").await;
    rig.client
        .ok(
            "connectors.grant",
            json!({
                "company_id": rig.company_id,
                "connector_id": bad_id.as_str(),
                "agent_id": ada,
                "scope": {"type": "connector"},
            }),
        )
        .await;
    let spec = rig.start_run(&ada).await;
    let call_bad = rig
        .call_tool(&spec, "x_badimp_GMAIL_SEND_EMAIL", json!({"to": "a@b.com"}))
        .await;
    assert_eq!(call_bad["result"]["isError"], true, "{call_bad}");
    assert!(rig.standin.executions().is_empty());
    rig.end_run(&spec).await;

    // Concurrent race with `composio.connect`: `composio.connect` on serpapi allocates `ca_1`
    // while `composio.import` is paused inside `get_toolkit("gmail")`.
    rig.standin.set_duplicate_accounts_across_pages(false);
    rig.standin.set_page_size(50);
    rig.standin.add_account(FakeAccount {
        id: "ca_2".into(),
        user_id: "owner-serp".into(),
        toolkit_slug: "serpapi".into(),
        auth_config_id: "ac_serp".into(),
        auth_scheme: "API_KEY".into(),
        status: "ACTIVE".into(),
        api_key: None,
        label: None,
    });
    rig.standin.add_account(FakeAccount {
        id: "ca_gmail_after_race".into(),
        user_id: "owner-gmail".into(),
        toolkit_slug: "gmail".into(),
        auth_config_id: "ac_gmail".into(),
        auth_scheme: "OAUTH2".into(),
        status: "ACTIVE".into(),
        api_key: None,
        label: None,
    });

    let (entered, release) = rig.standin.pause_next_get_toolkit("gmail");
    let mut importer = rig.server.client().await;
    let cid = rig.company_id.clone();
    let import_task = tokio::spawn(async move {
        importer
            .ok("composio.import", json!({"company_id": cid}))
            .await
    });

    entered.notified().await;
    let connected = rig
        .client
        .ok(
            "composio.connect",
            json!({
                "company_id": rig.company_id,
                "toolkit": "serpapi",
                "api_key": made_up_serp_key(),
            }),
        )
        .await;
    assert_eq!(connected["connected_account_id"], "ca_2");
    release.notify_one();

    let raced = import_task.await.unwrap();
    // `ca_2` conflicted and was skipped + counted; `ca_gmail_after_race` succeeded cleanly and
    // emitted its `connector.created` event (together with `ca_no_user`, total skipped = 2).
    assert_eq!(raced["skipped"], 2, "{raced}");
    let raced_imported = raced["imported"].as_array().unwrap();
    assert_eq!(raced_imported.len(), 1, "{raced}");
    assert_eq!(
        raced_imported[0]["composio"]["account_id"],
        "ca_gmail_after_race"
    );
    let gmail_id = raced_imported[0]["id"].as_str().unwrap().to_owned();

    // Both `ca_1` (from composio.connect) and `ca_gmail_after_race` (from import) emitted events.
    let mut seen_created = Vec::new();
    for _ in 0..2 {
        let ev = rig.client.event_named("connector.created").await;
        seen_created.push(ev["data"]["connector"]["id"].as_str().unwrap().to_owned());
    }
    assert!(seen_created.contains(&gmail_id), "{seen_created:?}");
}

#[tokio::test]
async fn import_isolates_companies_and_transient_errors_do_not_expire_active_accounts() {
    let mut rig = Rig::with_options(
        Limits {
            connect_timeout: Duration::from_secs(5),
            list_timeout: Duration::from_millis(120),
            call_timeout: Duration::from_secs(5),
            ..Limits::default()
        },
        Duration::from_millis(40),
        None,
    )
    .await;
    rig.client
        .ok("composio.set_key", json!({"api_key": rig.api_key}))
        .await;

    let company_b = rig
        .client
        .ok("companies.create", json!({"name": "Beta"}))
        .await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Company A connects SerpApi (`user_id: zh-<company_a>`), plus accounts for Company B and an
    // external owner user.
    let serp = rig
        .client
        .ok(
            "composio.connect",
            json!({
                "company_id": rig.company_id,
                "toolkit": "serpapi",
                "api_key": made_up_serp_key(),
            }),
        )
        .await;
    let ca_a = serp["connected_account_id"].as_str().unwrap().to_owned();
    rig.standin.add_account(FakeAccount {
        id: "ca_b_zh".into(),
        user_id: format!("zh-{company_b}"),
        toolkit_slug: "slack".into(),
        auth_config_id: "ac_slack".into(),
        auth_scheme: "OAUTH2".into(),
        status: "ACTIVE".into(),
        api_key: None,
        label: None,
    });
    rig.standin.add_account(FakeAccount {
        id: "ca_ext".into(),
        user_id: "owner-personal".into(),
        toolkit_slug: "gmail".into(),
        auth_config_id: "ac_gmail".into(),
        auth_scheme: "OAUTH2".into(),
        status: "ACTIVE".into(),
        api_key: None,
        label: None,
    });

    // Importing Company A only takes `ca_ext` (skips `zh-<company_b>`).
    let imp_a = rig
        .client
        .ok("composio.import", json!({"company_id": rig.company_id}))
        .await;
    let a_accts: Vec<&str> = imp_a["imported"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["composio"]["account_id"].as_str())
        .collect();
    assert_eq!(a_accts, vec!["ca_ext"]);
    assert_eq!(imp_a["skipped"], 0);

    // Importing Company B takes `ca_b_zh` and `ca_ext`, never Company A's `zh-<company_a>`.
    let imp_b = rig
        .client
        .ok("composio.import", json!({"company_id": company_b}))
        .await;
    let b_accts: Vec<&str> = imp_b["imported"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["composio"]["account_id"].as_str())
        .collect();
    assert!(b_accts.contains(&"ca_b_zh"), "{b_accts:?}");
    assert!(b_accts.contains(&"ca_ext"), "{b_accts:?}");
    assert!(!b_accts.contains(&ca_a.as_str()), "{b_accts:?}");

    // Transient errors (429, 500, timeout) fail import cleanly and keep active connectors active.
    for fault in [
        Fault::RateLimited,
        Fault::ServerError(500),
        Fault::DelayMs(300),
    ] {
        rig.standin.set_accounts_list_fault(Some(fault));
        let err = rig
            .client
            .call("composio.import", json!({"company_id": rig.company_id}))
            .await
            .expect_err("transient fault must fail composio.import");
        assert_eq!(zerohead_core::enum_str(&err.code), "invalid");
        let list = rig
            .client
            .ok("connectors.list", json!({"company_id": rig.company_id}))
            .await;
        for conn in list["connectors"].as_array().unwrap() {
            assert_eq!(conn["composio"]["account_status"], "active", "{conn}");
        }
    }
    rig.standin.set_accounts_list_fault(None);
}

#[tokio::test]
async fn server_shutdown_joins_in_flight_composio_account_sync() {
    let api_key = made_up_key();
    let standin = ComposioStandin::start(&api_key).await;
    standin.add_account(FakeAccount {
        id: "ca_startup".into(),
        user_id: "owner-1".into(),
        toolkit_slug: "gmail".into(),
        auth_config_id: "ac_gmail".into(),
        auth_scheme: "OAUTH2".into(),
        status: "ACTIVE".into(),
        api_key: None,
        label: None,
    });
    let dir = tempfile::tempdir().unwrap();

    // First boot: save a Composio key and create a company, then shut down.
    {
        let mut cfg = config(&dir);
        let _specs = HoldingAdapter::install(&mut cfg);
        let server = Server::start_with_composio_for_test(
            cfg,
            Limits::default(),
            standin.url.clone(),
            Duration::from_millis(40),
        )
        .await
        .unwrap();
        let ts = TestServer {
            server,
            dir: tempfile::tempdir().unwrap(),
        };
        let mut client = ts.client().await;
        client.ok("companies.create", json!({"name": "Sync"})).await;
        client
            .ok("composio.set_key", json!({"api_key": api_key}))
            .await;
        ts.stop().await;
    }

    // Second boot: pause `GET /api/v3/toolkits/gmail` during startup `sync_accounts`, then call
    // `Server::shutdown` without releasing the pause — shutdown cancels and joins it promptly.
    let (entered, _release) = standin.pause_next_get_toolkit("gmail");
    let mut cfg = config(&dir);
    let _specs = HoldingAdapter::install(&mut cfg);
    let server = Server::start_with_composio_for_test(
        cfg,
        Limits::default(),
        standin.url.clone(),
        Duration::from_millis(40),
    )
    .await
    .unwrap();
    tokio::time::timeout(PATIENCE, entered.notified())
        .await
        .expect("startup sync_accounts never reached get_toolkit");
    tokio::time::timeout(Duration::from_secs(2), server.shutdown())
        .await
        .expect("server.shutdown did not cancel and join composio::sync_accounts");
}

#[tokio::test]
async fn composio_disabled_tools_are_hidden_and_blocked() {
    let mut rig = Rig::new().await;
    rig.client
        .ok("composio.set_key", json!({"api_key": rig.api_key}))
        .await;
    let connected = rig
        .client
        .ok(
            "composio.connect",
            json!({"company_id": rig.company_id, "toolkit": "gmail"}),
        )
        .await;
    let connector_id = connected["connector"]["id"].as_str().unwrap().to_owned();
    let account_id = connected["connector"]["composio"]["account_id"]
        .as_str()
        .unwrap()
        .to_owned();
    rig.standin.set_account_status(&account_id, "ACTIVE");
    rig.wait_connector_status(&connector_id, "active").await;
    let agent_id = rig.create_agent("Ada").await;

    rig.client
        .ok(
            "connectors.update",
            json!({
                "company_id": rig.company_id,
                "connector_id": connector_id,
                "approval": {"type": "never"},
                "disabled_tools": ["GMAIL_SEND_EMAIL"]
            }),
        )
        .await;

    let spec = rig.start_run(&agent_id).await;
    let tools = rig.tool_names(&spec).await;
    assert!(
        tools.contains(&"x_gmail_GMAIL_FETCH_EMAILS".to_owned()),
        "{tools:?}"
    );
    assert!(
        !tools.contains(&"x_gmail_GMAIL_SEND_EMAIL".to_owned()),
        "{tools:?}"
    );

    // Calling the disabled tool fails closed and never hits Composio.
    let blocked = rig
        .mcp(
            &spec,
            json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": {"name": "x_gmail_GMAIL_SEND_EMAIL", "arguments": {"to": "a@b.test"}}
            }),
        )
        .await;
    assert_eq!(blocked["result"]["isError"], true);
    assert!(rig.standin.executions().is_empty());

    // Re-enabling makes it callable again.
    rig.client
        .ok(
            "connectors.update",
            json!({
                "company_id": rig.company_id,
                "connector_id": connector_id,
                "disabled_tools": []
            }),
        )
        .await;
    let tools_after = rig.tool_names(&spec).await;
    assert!(
        tools_after.contains(&"x_gmail_GMAIL_SEND_EMAIL".to_owned()),
        "{tools_after:?}"
    );

    rig.server.stop().await;
}
