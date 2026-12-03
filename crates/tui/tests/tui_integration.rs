//! Integration tests: signing in to a real local server in a temporary `--home` on a free port,
//! using `zerohead-fake-agent`, never touching the real data folder or port 4747.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use zerohead_core::rpc::{AgentsCreateParams, CompaniesCreateParams, TasksCreateParams};
use zerohead_core::{AdapterKind, AgentTrust, TaskKind, TaskPriority};
use zerohead_engine::EngineConfig;
use zerohead_server::{Config, PushMessage, PushTransport, Server};
use zerohead_tui::auth;
use zerohead_tui::client::{RpcClient, ServerMessage};
use zerohead_tui::state::{AgentsState, AppState, ConnectionStatus};

struct NoPush;

impl PushTransport for NoPush {
    fn send(&self, _: &PushMessage) -> Result<u16, String> {
        Err("tests do not contact push services".into())
    }
}

async fn start_test_server() -> (tempfile::TempDir, Server) {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        home: dir.path().join("data"),
        bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
        port: 0,
        web_dir: Some(dir.path().join("no-web-app")),
        allowed_hosts: Vec::new(),
        engine: EngineConfig {
            tick: Duration::from_millis(20),
            ..EngineConfig::default()
        },
        push: Some(Arc::new(NoPush)),
        connect_url: None,
        harness: zerohead_server::harness::HarnessOptions {
            home: Some(dir.path().join("home")),
            search: Some(Vec::new()),
            ..Default::default()
        },
    };
    let server = Server::start(config).await.unwrap();
    let fake = zerohead_fake_agent::binary_path();
    server
        .harnesses()
        .connect(AdapterKind::ClaudeCode, fake.to_str())
        .await
        .unwrap();
    (dir, server)
}

#[tokio::test]
async fn tui_auto_pairs_reuses_credential_and_re_pairs_after_revocation() {
    let (dir, server) = start_test_server().await;
    let home = dir.path().join("data");
    let addr = server.address();

    // First sign-in auto-pairs via instance.sqlite + POST /api/pair and writes tui-device.json.
    let (client, login1, _rx1) = RpcClient::connect_local(&home, addr).await.unwrap();
    assert!(auth::credential_path(&home).is_file());
    assert!(login1.server.is_some());
    drop(client);

    // Second sign-in reuses the saved device instead of pairing a second one.
    let devices_before = server.store().list_devices().unwrap();
    assert_eq!(devices_before.len(), 1);
    let (client2, login2, _rx2) = RpcClient::connect_local(&home, addr).await.unwrap();
    assert_eq!(login2.device.id, login1.device.id);
    assert_eq!(server.store().list_devices().unwrap().len(), 1);
    drop(client2);

    // If the device is revoked, connect_local automatically pairs a fresh one.
    assert!(server.store().delete_device(&login1.device.id).unwrap());
    let (_client3, login3, _rx3) = RpcClient::connect_local(&home, addr).await.unwrap();
    assert_ne!(login3.device.id, login1.device.id);

    server.shutdown().await;
}

#[tokio::test]
async fn tui_loads_home_state_and_tracks_fake_agent_without_marking_runs_seen() {
    let (dir, server) = start_test_server().await;
    let home = dir.path().join("data");
    let addr = server.address();

    let (client, login, mut events) = RpcClient::connect_local(&home, addr).await.unwrap();
    let api_level = login.server.as_ref().map(|s| s.api_level).unwrap_or(0);

    // Create company, agent (using fake-agent "fail" scenario), and a task via the same RPC.
    let company: zerohead_core::rpc::CompanyResult = client
        .call(
            "companies.create",
            &CompaniesCreateParams {
                name: "Acme".into(),
            },
        )
        .await
        .unwrap();
    let company_id = company.company.id.clone();
    client.subscribe_company(&company_id).await.unwrap();

    let fake = zerohead_fake_agent::binary_path();
    let agent: zerohead_core::rpc::AgentResult = client
        .call(
            "agents.create",
            &AgentsCreateParams {
                company_id: company_id.clone(),
                name: "Ada".into(),
                title: "Engineer".into(),
                reports_to: None,
                adapter: AdapterKind::ClaudeCode,
                adapter_config: Some(serde_json::json!({
                    "command": fake.to_str().unwrap(),
                    "env": { "ZEROHEAD_FAKE_SCENARIO": "fail" },
                })),
                trust: Some(AgentTrust::Trusted),
                heartbeat_interval_s: None,
                instructions: None,
                introduce: Some(false),
            },
        )
        .await
        .unwrap();

    let _task: zerohead_core::rpc::TaskResult = client
        .call(
            "tasks.create",
            &TasksCreateParams {
                company_id: company_id.clone(),
                title: "Trigger a failure".into(),
                description: None,
                status: None,
                kind: Some(TaskKind::Work),
                priority: Some(TaskPriority::Medium),
                project_id: None,
                assignee_agent_id: Some(agent.agent.id.clone()),
                parent_task_id: None,
                blocked_by: None,
            },
        )
        .await
        .unwrap();

    // Load initial snapshot into AppState.
    let harnesses = client.load_harnesses(api_level).await.unwrap();
    let snapshot = client
        .load_company_snapshot(&company_id, api_level, harnesses.as_deref())
        .await
        .unwrap();
    let mut app = AppState {
        server_info: login.server,
        connection: ConnectionStatus::Connected,
        companies: client.load_companies().await.unwrap(),
        active_company_id: Some(company_id.clone()),
        company_data: snapshot,
        harnesses,
        ..AppState::default()
    };

    // Wait for the fake agent run to finish via live WS events.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if app.company_data.unseen_failed.len() == 1 {
            break;
        }
        let msg = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("timed out waiting for failed run event")
            .expect("event channel closed");
        if let ServerMessage::Event(frame) = msg {
            app.apply_event(&frame);
        }
    }

    // Home now reports Needs (1 unseen failed run) and MUST NOT have marked the run seen.
    let state = app.agents_state().unwrap();
    assert_eq!(state.state, AgentsState::Needs);
    assert_eq!(state.needs.len(), 1);
    assert!(app.company_data.unseen_failed[0].seen_at.is_none());

    // Confirm on the server side too that the failed run is still unseen.
    let reloaded = client
        .load_company_snapshot(&company_id, api_level, app.harnesses.as_deref())
        .await
        .unwrap();
    assert_eq!(reloaded.unseen_failed.len(), 1);

    server.shutdown().await;
}
