//! Composio end to end on `/ws` and `/mcp` against the loopback stand-in Composio server.
//! Nothing here contacts Composio or any outside service.

mod common;
#[path = "../../connectors/tests/composio_standin/mod.rs"]
mod composio_standin;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Client, HoldingAdapter, PATIENCE, TestServer, next_run, post};
use composio_standin::{ComposioStandin, ExecuteMode, FakeTool};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;
use zerohead_connectors::Limits;
use zerohead_engine::EngineConfig;
use zerohead_runner::RunSpec;
use zerohead_server::{Config, PushMessage, PushTransport, Server};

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
        let api_key = made_up_key();
        let standin = ComposioStandin::start(&api_key).await;
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(&dir);
        let specs = HoldingAdapter::install(&mut cfg);
        let limits = Limits {
            connect_timeout: Duration::from_secs(5),
            list_timeout: Duration::from_secs(5),
            call_timeout: Duration::from_secs(5),
            ..Limits::default()
        };
        let server = Server::start_with_composio_for_test(
            cfg,
            limits,
            standin.url.clone(),
            Duration::from_millis(40),
        )
        .await
        .unwrap();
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
