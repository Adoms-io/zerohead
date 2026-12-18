//! Milestone 7 against a real local server: a temporary `--home`, a free port, the fake agent and
//! the connectors' stand-in MCP server on loopback. Sets and deletes a budget, adds a connector
//! with a credential, tests it, changes a tool's approval, grants and revokes an agent, removes
//! it, and reads the activity log. Nothing contacts the real world, and no agent runs.

#[path = "../../connectors/tests/standin/mod.rs"]
mod standin;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use zerohead_core::connectors::{
    Connector, ConnectorApproval, ConnectorsGrantsParams, ConnectorsGrantsResult,
    ConnectorsListParams, ConnectorsListResult,
};
use zerohead_core::governance::{BudgetsListParams, BudgetsListResult};
use zerohead_core::rpc::{
    ActivityListParams, ActivityListResult, AgentsCreateParams, CompaniesCreateParams,
};
use zerohead_core::{AdapterKind, AgentTrust, CompanyId};
use zerohead_engine::EngineConfig;
use zerohead_server::{Config, PushMessage, PushTransport, Server};
use zerohead_tui::actions::{BudgetFocus, Dialog};
use zerohead_tui::browse::Call;
use zerohead_tui::client::RpcClient;
use zerohead_tui::state::{ActionPostEffect, ActionResult, AppState, ConnectionStatus, KeyAction};
use zerohead_tui::theme::ColorMode;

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
        max_runs_override: None,
        push: Some(Arc::new(NoPush)),
        connect_url: None,
        update: Default::default(),
        composio_cli: Default::default(),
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

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn press(app: &mut AppState, code: KeyCode) -> KeyAction {
    app.handle_key(key(code))
}

fn type_into(app: &mut AppState, text: &str) {
    for ch in text.chars() {
        assert_eq!(press(app, KeyCode::Char(ch)), KeyAction::None, "{ch}");
    }
}

fn calls(action: KeyAction) -> Vec<Call> {
    match action {
        KeyAction::Calls(calls) => calls,
        other => panic!("expected calls, got {other:?}"),
    }
}

/// Sends each call the way the program's loop does, and feeds the answers back, following the
/// calls the answers ask for.
async fn run(client: &RpcClient, app: &mut AppState, first: Vec<Call>) {
    let mut queue = first;
    while !queue.is_empty() {
        let mut next = Vec::new();
        for call in queue {
            let (company_id, result) = match call {
                Call::Spending { company_id, call } => {
                    let result = zerohead_tui::spending::execute(client, call).await;
                    (
                        company_id.clone(),
                        ActionResult::Spending { company_id, result },
                    )
                }
                Call::Connectors { company_id, call } => {
                    let result = zerohead_tui::connectors::execute(client, call).await;
                    (
                        company_id.clone(),
                        ActionResult::Connectors { company_id, result },
                    )
                }
                Call::Activity { company_id, call } => {
                    let result = zerohead_tui::activity::execute(client, call).await;
                    (
                        company_id.clone(),
                        ActionResult::Activity { company_id, result },
                    )
                }
                // Opening Connectors reads whether a Composio key is set (API level 11).
                Call::Settings(call) => {
                    let result = zerohead_tui::settings::execute(client, call).await;
                    (
                        zerohead_core::CompanyId::from(""),
                        ActionResult::Settings(Box::new(result)),
                    )
                }
                other => panic!("unexpected call {other:?}"),
            };
            let _ = company_id;
            match app.apply_action_result(result) {
                ActionPostEffect::Calls(more) | ActionPostEffect::RefreshAndCalls(more) => {
                    next.extend(more)
                }
                _ => {}
            }
        }
        queue = next;
    }
}

fn frame_text(app: &AppState) -> String {
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|frame| {
            zerohead_tui::ui::render(frame, app, zerohead_core::now_ms(), ColorMode::Plain)
        })
        .unwrap();
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

async fn reload(client: &RpcClient, app: &mut AppState, company_id: &CompanyId, api_level: u32) {
    app.company_data = client
        .load_company_snapshot(company_id, api_level, app.harnesses.as_deref())
        .await
        .unwrap();
}

async fn first_connector(client: &RpcClient, company_id: &CompanyId) -> Connector {
    let listed: ConnectorsListResult = client
        .call(
            "connectors.list",
            &ConnectorsListParams {
                company_id: company_id.clone(),
            },
        )
        .await
        .unwrap();
    listed.connectors.into_iter().next().unwrap()
}

#[tokio::test]
async fn spending_connectors_and_activity_work_against_a_real_server() {
    let (dir, server) = start_test_server().await;
    let home = dir.path().join("data");
    let (client, login, _events, _flags) = RpcClient::connect_local(&home, server.address())
        .await
        .unwrap();
    let api_level = login.server.as_ref().map(|s| s.api_level).unwrap_or(0);
    let harnesses = client.load_harnesses(api_level).await.unwrap();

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
                project_ids: None,
                default_project_id: None,
                company_id: company_id.clone(),
                name: "Ada".into(),
                title: "Engineer".into(),
                reports_to: None,
                adapter: AdapterKind::ClaudeCode,
                adapter_config: Some(serde_json::json!({ "command": fake.to_str().unwrap() })),
                trust: Some(AgentTrust::Trusted),
                heartbeat_interval_s: None,
                instructions: None,
                introduce: Some(false),
                paused: None,
                independent: None,
                full_subagent_control: None,
            },
        )
        .await
        .unwrap();

    let mut app = AppState {
        device_name: Some(login.device.name),
        server_info: login.server,
        connection: ConnectionStatus::Connected,
        companies: client.load_companies().await.unwrap(),
        harnesses,
        active_company_id: Some(company_id.clone()),
        api_level,
        ..AppState::default()
    };
    reload(&client, &mut app, &company_id, api_level).await;
    let runs_before = app.company_data.runs.len();

    // ---- Spending: set a company budget, then remove it -----------------------------------
    let opened = calls(press(&mut app, KeyCode::Char('7')));
    run(&client, &mut app, opened).await;
    assert!(app.spending.incidents_loaded);
    // Enter on the company row opens the form and sends nothing.
    assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    assert!(matches!(app.dialog, Some(Dialog::Budget(_))));
    type_into(&mut app, "40.00");
    // Save is reached with Tab (Warn, Hard stop, Reservation, Save), never by Enter.
    for _ in 0..4 {
        press(&mut app, KeyCode::Tab);
    }
    match &app.dialog {
        Some(Dialog::Budget(d)) => assert_eq!(d.focus, BudgetFocus::Save),
        other => panic!("the budget form should be open: {other:?}"),
    }
    let params = match press(&mut app, KeyCode::Enter) {
        KeyAction::SetBudget(p) => p,
        other => panic!("expected SetBudget, got {other:?}"),
    };
    assert_eq!(params.limit_e7, 400_000_000);
    // A held Enter sends nothing more.
    assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    let saved = client.set_budget(&params).await.unwrap();
    app.apply_action_result(ActionResult::SetBudget(Ok(saved)));
    let listed: BudgetsListResult = client
        .call(
            "budgets.list",
            &BudgetsListParams {
                company_id: company_id.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(listed.budgets.len(), 1);
    reload(&client, &mut app, &company_id, api_level).await;
    assert!(frame_text(&app).contains("of $40.00"));

    // Removing it asks first: Enter on Go back sends nothing, then one delete.
    assert_eq!(press(&mut app, KeyCode::Char('x')), KeyAction::None);
    assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    let still: BudgetsListResult = client
        .call(
            "budgets.list",
            &BudgetsListParams {
                company_id: company_id.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        still.budgets.len(),
        1,
        "closing the confirmation deleted nothing"
    );
    press(&mut app, KeyCode::Char('x'));
    press(&mut app, KeyCode::Tab);
    let delete = calls(press(&mut app, KeyCode::Enter));
    assert_eq!(delete.len(), 1);
    assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    run(&client, &mut app, delete).await;
    let gone: BudgetsListResult = client
        .call(
            "budgets.list",
            &BudgetsListParams {
                company_id: company_id.clone(),
            },
        )
        .await
        .unwrap();
    assert!(gone.budgets.is_empty());
    assert!(app.company_data.budgets.budgets.is_empty());
    // The costs and usage tabs answer too (nothing has run, so they are empty).
    let costs = calls(press(&mut app, KeyCode::Char('o')));
    run(&client, &mut app, costs).await;
    assert!(frame_text(&app).contains("No usage in this period"));
    let usage = calls(press(&mut app, KeyCode::Char('u')));
    run(&client, &mut app, usage).await;
    assert!(app.spending.windows.is_some());

    // ---- Connectors: add one (with a credential), test it, change approval, grant, remove --
    let outside = standin::Standin::start(standin::Era::Modern).await;
    let secret = ["made", "up", "m7"].join("-");
    press(&mut app, KeyCode::Char('1'));
    let opened = calls(press(&mut app, KeyCode::Char('8')));
    run(&client, &mut app, opened).await;
    let presets = app.connectors.presets.as_ref().unwrap().len();
    // This computer has no Composio key: "Open Settings → Composio" comes first.
    assert_eq!(
        app.settings.composio.data.as_ref().map(|s| s.key.set),
        Some(false)
    );
    assert_eq!(press(&mut app, KeyCode::Char('n')), KeyAction::None);
    for _ in 0..presets + 1 {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter); // Any other MCP server
    type_into(&mut app, "Stand in");
    press(&mut app, KeyCode::Tab); // short name, suggested
    press(&mut app, KeyCode::Tab); // address
    type_into(&mut app, &outside.url);
    press(&mut app, KeyCode::Tab); // sign-in: bearer is first
    press(&mut app, KeyCode::Tab); // credential
    type_into(&mut app, &secret);
    assert!(
        !frame_text(&app).contains(&secret),
        "the credential is on screen"
    );
    assert!(!format!("{:?}", app.connectors).contains(&secret));
    press(&mut app, KeyCode::Tab); // Add connector
    let create = calls(press(&mut app, KeyCode::Enter));
    assert_eq!(create.len(), 1);
    // A held Enter sends nothing more, and the credential has left the state.
    assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    assert!(!format!("{:?}", app.connectors).contains(&secret));
    assert!(!frame_text(&app).contains(&secret));
    run(&client, &mut app, create).await;
    let listed: ConnectorsListResult = client
        .call(
            "connectors.list",
            &ConnectorsListParams {
                company_id: company_id.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(listed.connectors.len(), 1);
    let connector = listed.connectors[0].clone();
    assert!(connector.credential_set);
    assert_eq!(app.connectors.open.as_ref(), Some(&connector.id));
    assert!(!frame_text(&app).contains(&secret));

    // Test: one call, the stand-in's tools appear, and the credential reached the stand-in.
    let test = calls(press(&mut app, KeyCode::Char('t')));
    assert_eq!(test.len(), 1);
    assert_eq!(press(&mut app, KeyCode::Char('t')), KeyAction::None);
    run(&client, &mut app, test).await;
    let screen = frame_text(&app);
    assert!(screen.contains("Connected."), "{screen}");
    assert!(screen.contains("echo"), "{screen}");
    let sent_header = format!("Bearer {secret}");
    assert!(
        outside.seen().iter().any(|seen| seen
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            == Some(sent_header.as_str())),
        "the stand-in saw the credential"
    );
    assert!(!screen.contains(&secret));

    // Approval: turning it off for the first tool asks first, then sends one call.
    assert_eq!(press(&mut app, KeyCode::Char(' ')), KeyAction::None);
    press(&mut app, KeyCode::Tab);
    let off = calls(press(&mut app, KeyCode::Enter));
    assert_eq!(off.len(), 1);
    assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    run(&client, &mut app, off).await;
    let listed: ConnectorsListResult = client
        .call(
            "connectors.list",
            &ConnectorsListParams {
                company_id: company_id.clone(),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        &listed.connectors[0].approval,
        ConnectorApproval::AllExcept(tools) if tools.contains("echo") && tools.len() == 1
    ));

    // Granting while granular control is off shows the guard notice instead of GrantForm.
    assert_eq!(press(&mut app, KeyCode::Char('g')), KeyAction::None);
    assert!(frame_text(&app).contains("Press G on Connectors"));
    assert!(app.connectors.overlay.is_none());

    // Return to Connectors list, toggle Granular connector control on, and reopen detail.
    assert_eq!(press(&mut app, KeyCode::Esc), KeyAction::None);
    let enable_granular = calls(press(&mut app, KeyCode::Char('G')));
    assert_eq!(enable_granular.len(), 1);
    run(&client, &mut app, enable_granular).await;
    if let KeyAction::Calls(open) = press(&mut app, KeyCode::Enter) {
        run(&client, &mut app, open).await;
    }

    // Grant the agent, then take it away.
    assert_eq!(press(&mut app, KeyCode::Char('g')), KeyAction::None);
    // No agent is chosen until the owner picks one: Give access first says so.
    press(&mut app, KeyCode::Tab); // scope
    press(&mut app, KeyCode::Tab); // grant button
    assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    assert!(frame_text(&app).contains("Choose an agent."));
    press(&mut app, KeyCode::BackTab); // scope
    press(&mut app, KeyCode::BackTab); // agent
    press(&mut app, KeyCode::Right); // the first agent
    press(&mut app, KeyCode::Tab); // scope
    press(&mut app, KeyCode::Tab); // grant button
    let grant = calls(press(&mut app, KeyCode::Enter));
    assert_eq!(grant.len(), 1);
    assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    run(&client, &mut app, grant).await;
    let grants: ConnectorsGrantsResult = client
        .call(
            "connectors.grants",
            &ConnectorsGrantsParams {
                company_id: company_id.clone(),
                connector_id: Some(connector.id.clone()),
                agent_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(grants.grants.len(), 1);
    assert_eq!(grants.grants[0].agent_id, agent.agent.id);
    // Select the grant row (after every tool), x asks, then one revoke.
    let tools = app.connectors.detail_rows().len() - 1;
    for _ in 0..tools {
        press(&mut app, KeyCode::Char('j'));
    }
    assert_eq!(press(&mut app, KeyCode::Char('x')), KeyAction::None);
    press(&mut app, KeyCode::Tab);
    let revoke = calls(press(&mut app, KeyCode::Enter));
    assert_eq!(revoke.len(), 1);
    run(&client, &mut app, revoke).await;
    let grants: ConnectorsGrantsResult = client
        .call(
            "connectors.grants",
            &ConnectorsGrantsParams {
                company_id: company_id.clone(),
                connector_id: Some(connector.id.clone()),
                agent_id: None,
            },
        )
        .await
        .unwrap();
    assert!(grants.grants.is_empty());

    // On or off, "ask for every tool" and a new credential: one call each, the app's calls.
    assert!(first_connector(&client, &company_id).await.enabled);
    let off = calls(press(&mut app, KeyCode::Char('o')));
    assert_eq!(off.len(), 1);
    assert_eq!(press(&mut app, KeyCode::Char('o')), KeyAction::None);
    run(&client, &mut app, off).await;
    assert!(!first_connector(&client, &company_id).await.enabled);
    assert!(frame_text(&app).contains("is off"));
    press(&mut app, KeyCode::Char('j'));
    let on = calls(press(&mut app, KeyCode::Char('o')));
    run(&client, &mut app, on).await;
    assert!(first_connector(&client, &company_id).await.enabled);

    let all = calls(press(&mut app, KeyCode::Char('A')));
    assert_eq!(all.len(), 1);
    run(&client, &mut app, all).await;
    assert_eq!(
        first_connector(&client, &company_id).await.approval,
        ConnectorApproval::Always
    );
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(press(&mut app, KeyCode::Char('A')), KeyAction::None);

    let replacement = ["made", "up", "m7", "new"].join("-");
    assert_eq!(press(&mut app, KeyCode::Char('C')), KeyAction::None);
    type_into(&mut app, &replacement);
    assert!(!frame_text(&app).contains(&replacement));
    assert!(!format!("{:?}", app.connectors).contains(&replacement));
    // A held Enter never reaches Save: Tab does, and the one press there sends.
    assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    press(&mut app, KeyCode::Tab);
    let replace = calls(press(&mut app, KeyCode::Enter));
    assert_eq!(replace.len(), 1);
    assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    assert!(!format!("{:?}", app.connectors).contains(&replacement));
    run(&client, &mut app, replace).await;
    assert!(app.connectors.overlay.is_none());
    assert!(frame_text(&app).contains("Credential replaced"));
    assert!(!frame_text(&app).contains(&replacement));
    let retest = calls(press(&mut app, KeyCode::Char('t')));
    run(&client, &mut app, retest).await;
    let new_header = format!("Bearer {replacement}");
    assert!(
        outside.seen().iter().any(|seen| seen
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            == Some(new_header.as_str())),
        "the stand-in saw the new credential"
    );

    // Remove the connector: asks first, then one delete.
    assert_eq!(press(&mut app, KeyCode::Char('D')), KeyAction::None);
    press(&mut app, KeyCode::Tab);
    let delete = calls(press(&mut app, KeyCode::Enter));
    assert_eq!(delete.len(), 1);
    run(&client, &mut app, delete).await;
    let listed: ConnectorsListResult = client
        .call(
            "connectors.list",
            &ConnectorsListParams {
                company_id: company_id.clone(),
            },
        )
        .await
        .unwrap();
    assert!(listed.connectors.is_empty());
    assert!(app.connectors.open.is_none());

    // ---- Activity: the log has what we did, newest first -----------------------------------
    press(&mut app, KeyCode::Char('1'));
    let opened = calls(press(&mut app, KeyCode::Char('9')));
    run(&client, &mut app, opened).await;
    let log: ActivityListResult = client
        .call(
            "activity.list",
            &ActivityListParams {
                company_id: company_id.clone(),
                limit: Some(50),
            },
        )
        .await
        .unwrap();
    assert_eq!(app.activity.items.len(), log.activity.len());
    assert!(!app.activity.items.is_empty());
    assert!(
        app.activity
            .items
            .windows(2)
            .all(|w| w[0].created_at >= w[1].created_at)
    );
    assert!(frame_text(&app).contains("Activity"));

    // Nothing in all of this started a run, and no failed run was marked seen.
    reload(&client, &mut app, &company_id, api_level).await;
    assert_eq!(app.company_data.runs.len(), runs_before);

    server.shutdown().await;
}
