//! Integration tests: signing in to a real local server in a temporary `--home` on a free port,
//! using `zerohead-fake-agent`, never touching the real data folder or port 4747.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use zerohead_core::RunId;
use zerohead_core::governance::{
    ApprovalDecision, ApprovalStatus, ApprovalsGetParams, ApprovalsListParams, BudgetScope,
    BudgetsListParams, BudgetsListResult, BudgetsSetParams, CostsByTaskParams, CostsByTaskResult,
    SpendFault,
};
use zerohead_core::rpc::{
    AgentsCreateParams, CompaniesCreateParams, RunsCancelParams, RunsListParams, RunsListResult,
    RunsMarkSeenParams, TasksCommentParams, TasksCreateParams,
};
use zerohead_core::{AdapterKind, AgentTrust, TaskKind, TaskPriority};
use zerohead_engine::EngineConfig;
use zerohead_server::{Config, PushMessage, PushTransport, Server};
use zerohead_tui::actions::{ApproveFocus, BudgetFocus, ConfirmFocus, Dialog, TaskCreateFocus};
use zerohead_tui::auth;
use zerohead_tui::client::{RpcClient, ServerMessage};
use zerohead_tui::state::{
    ActionPostEffect, ActionResult, AgentsState, AppState, ConnectionStatus, KeyAction, StoppedBy,
};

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

#[tokio::test]
async fn tui_auto_pairs_reuses_credential_and_re_pairs_after_revocation() {
    let (dir, server) = start_test_server().await;
    let home = dir.path().join("data");
    let addr = server.address();

    // First sign-in auto-pairs via instance.sqlite + POST /api/pair and writes tui-device.json.
    let (client, login1, _rx1, _flags) = RpcClient::connect_local(&home, addr).await.unwrap();
    assert!(auth::credential_path(&home).is_file());
    assert!(login1.server.is_some());
    drop(client);

    // Second sign-in reuses the saved device instead of pairing a second one.
    let devices_before = server.store().list_devices().unwrap();
    assert_eq!(devices_before.len(), 1);
    let (client2, login2, _rx2, _flags) = RpcClient::connect_local(&home, addr).await.unwrap();
    assert_eq!(login2.device.id, login1.device.id);
    assert_eq!(server.store().list_devices().unwrap().len(), 1);
    drop(client2);

    // If the device is revoked, connect_local automatically pairs a fresh one.
    assert!(server.store().delete_device(&login1.device.id).unwrap());
    let (_client3, login3, _rx3, _flags) = RpcClient::connect_local(&home, addr).await.unwrap();
    assert_ne!(login3.device.id, login1.device.id);

    server.shutdown().await;
}

/// After this terminal's device is revoked, the shown socket's reconnect and the control socket's
/// retry both find the saved token refused. They must not each pair a device: one pairs, and the
/// other uses what the first saved (`client.rs`, `PAIRING`).
#[tokio::test(flavor = "multi_thread")]
async fn two_reconnects_after_a_revocation_pair_one_device_not_two() {
    let (dir, server) = start_test_server().await;
    let home = dir.path().join("data");
    let addr = server.address();

    let (first, login, _events, _flags) = RpcClient::connect_local(&home, addr).await.unwrap();
    drop(first);
    assert!(server.store().delete_device(&login.device.id).unwrap());
    assert!(server.store().list_devices().unwrap().is_empty());

    let (a, b, c) = tokio::join!(
        RpcClient::connect_local(&home, addr),
        RpcClient::connect_local(&home, addr),
        RpcClient::connect_local(&home, addr),
    );
    let (a, la, _, _) = a.unwrap();
    let (b, lb, _, _) = b.unwrap();
    let (c, lc, _, _) = c.unwrap();
    assert_eq!(la.device.id, lb.device.id);
    assert_eq!(la.device.id, lc.device.id);
    assert_eq!(
        server.store().list_devices().unwrap().len(),
        1,
        "each reconnect paired a device of its own"
    );
    drop((a, b, c));
    server.shutdown().await;
}

#[tokio::test]
async fn tui_loads_home_state_and_tracks_fake_agent_without_marking_runs_seen() {
    let (dir, server) = start_test_server().await;
    let home = dir.path().join("data");
    let addr = server.address();

    let (client, login, mut events, _flags) = RpcClient::connect_local(&home, addr).await.unwrap();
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
                project_ids: None,
                default_project_id: None,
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
                paused: None,
                independent: None,
                full_subagent_control: None,
            },
        )
        .await
        .unwrap();

    let _task: zerohead_core::rpc::TaskResult = client
        .call(
            "tasks.create",
            &TasksCreateParams {
                staged_upload_ids: None,
                company_id: company_id.clone(),
                title: "Trigger a failure".into(),
                description: None,
                status: None,
                kind: Some(TaskKind::Work),
                priority: Some(TaskPriority::Medium),
                project_id: None,
                assignee_agent_id: Some(agent.agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                blocked_by: None,
                workspace_mode: None,
                model_override: None,
                effort_override: None,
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
        // As `run` does: below level 2 a failed run is never counted as unseen, so on a slower
        // computer, where the run fails after the snapshot was read, its event would add nothing.
        api_level,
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
    assert!(reloaded.unseen_failed[0].seen_at.is_none());

    // Opening the failed run is the call that marks it. The list above did not.
    assert!(api_level >= 2);
    let marked = client
        .mark_seen(&RunsMarkSeenParams {
            company_id: company_id.clone(),
            run_id: reloaded.unseen_failed[0].id.clone(),
        })
        .await
        .unwrap();
    assert!(marked.seen_at.is_some());
    let after_seen = client
        .load_company_snapshot(&company_id, api_level, app.harnesses.as_deref())
        .await
        .unwrap();
    assert!(after_seen.unseen_failed.is_empty());

    // One costs.by_task for the company. An empty answer is still a success.
    assert!(api_level >= 3);
    let costs: CostsByTaskResult = client
        .call(
            "costs.by_task",
            &CostsByTaskParams {
                company_id: company_id.clone(),
            },
        )
        .await
        .unwrap();
    assert!(after_seen.task_costs.is_some());
    assert_eq!(
        after_seen.task_costs.as_ref().map(Vec::len),
        Some(costs.rows.len())
    );

    // A comment on a task with nobody assigned does not start a run.
    let quiet: zerohead_core::rpc::TaskResult = client
        .call(
            "tasks.create",
            &TasksCreateParams {
                staged_upload_ids: None,
                company_id: company_id.clone(),
                title: "A note with nobody assigned".into(),
                description: None,
                status: None,
                kind: Some(TaskKind::Work),
                priority: Some(TaskPriority::Low),
                project_id: None,
                assignee_agent_id: None,
                assignee_team_id: None,
                parent_task_id: None,
                blocked_by: None,
                workspace_mode: None,
                model_override: None,
                effort_override: None,
            },
        )
        .await
        .unwrap();
    let body = "Written with nobody assigned, so nobody is woken.";
    let comment = client
        .comment_task(&TasksCommentParams {
            staged_upload_ids: None,
            company_id: company_id.clone(),
            task_id: quiet.task.id.clone(),
            body: body.into(),
        })
        .await
        .unwrap();
    assert_eq!(comment.body, body);
    let after_comment = client
        .load_company_snapshot(&company_id, api_level, app.harnesses.as_deref())
        .await
        .unwrap();
    assert!(
        after_comment
            .runs
            .iter()
            .all(|run| run.task_id.as_ref() != Some(&quiet.task.id))
    );

    server.shutdown().await;
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn type_into(app: &mut AppState, text: &str) {
    for ch in text.chars() {
        assert_eq!(app.handle_key(key(KeyCode::Char(ch))), KeyAction::None);
    }
}

#[tokio::test]
async fn tui_m2_first_company_and_home_actions_work_against_real_server() {
    let (dir, server) = start_test_server().await;
    let home = dir.path().join("data");
    let addr = server.address();

    let (client, login, mut events, _flags) = RpcClient::connect_local(&home, addr).await.unwrap();
    let api_level = login.server.as_ref().map(|s| s.api_level).unwrap_or(0);
    let harnesses = client.load_harnesses(api_level).await.unwrap();

    let mut app = AppState {
        device_name: Some(login.device.name),
        server_info: login.server,
        connection: ConnectionStatus::Connected,
        companies: client.load_companies().await.unwrap(),
        harnesses,
        ..AppState::default()
    };

    // 1. First company screen -> companies.create (once, with in-flight repeat guard).
    assert!(app.is_first_company());
    type_into(&mut app, "Acme");
    let create_company_params = match app.handle_key(key(KeyCode::Enter)) {
        KeyAction::CreateCompany(p) => p,
        other => panic!("expected CreateCompany, got {other:?}"),
    };
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);

    let created_company = client.create_company(&create_company_params).await.unwrap();
    let company_id = created_company.id.clone();
    assert_eq!(
        app.apply_action_result(ActionResult::CreateCompany(Ok(created_company))),
        ActionPostEffect::SubscribeAndLoad(company_id.clone())
    );
    assert!(!app.is_first_company());
    client.subscribe_company(&company_id).await.unwrap();

    // Seed one fake agent that asks for approval when woken on a task.
    let fake = zerohead_fake_agent::binary_path();
    let _agent: zerohead_core::rpc::AgentResult = client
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
                adapter_config: Some(serde_json::json!({
                    "command": fake.to_str().unwrap(),
                    "env": {
                        "ZEROHEAD_FAKE_SCENARIO": "ask_approval",
                        "ZEROHEAD_FAKE_APPROVAL_TITLE": "Deploy schema update"
                    },
                })),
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

    app.company_data = client
        .load_company_snapshot(&company_id, api_level, app.harnesses.as_deref())
        .await
        .unwrap();

    // 2. Create task form -> tasks.create (once, assigned to Ada so she asks for approval).
    assert_eq!(app.handle_key(key(KeyCode::Char('n'))), KeyAction::None);
    assert!(matches!(app.dialog, Some(Dialog::CreateTask(_))));
    type_into(&mut app, "Ship auth migration");
    if let Some(Dialog::CreateTask(d)) = app.dialog.as_mut() {
        d.focus = TaskCreateFocus::Assignee;
    }
    assert_eq!(app.handle_key(key(KeyCode::Right)), KeyAction::None);
    if let Some(Dialog::CreateTask(d)) = app.dialog.as_mut() {
        d.focus = TaskCreateFocus::Submit;
    }
    let create_task_params = match app.handle_key(key(KeyCode::Enter)) {
        KeyAction::CreateTask(p) => p,
        other => panic!("expected CreateTask, got {other:?}"),
    };
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);

    let created_task = client.create_task(&create_task_params).await.unwrap();
    assert_eq!(created_task.title, "Ship auth migration");
    app.apply_action_result(ActionResult::CreateTask(Ok(created_task)));
    assert!(app.dialog.is_none());

    // Wait for the fake agent's pending approval via live WS events.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if !app.company_data.approvals.is_empty() {
            break;
        }
        let msg = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("timed out waiting for approval event")
            .expect("event channel closed");
        if let ServerMessage::Event(frame) = msg {
            app.apply_event(&frame);
        }
    }
    assert_eq!(app.agents_state().unwrap().state, AgentsState::Needs);

    // 3. Approve confirmation -> approvals.decide (never on 'a', only on explicit confirm).
    assert_eq!(app.handle_key(key(KeyCode::Char('a'))), KeyAction::None);
    assert!(matches!(app.dialog, Some(Dialog::Approve(_))));
    type_into(&mut app, "Ship it");
    // Enter in Reason must not submit.
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);
    if let Some(Dialog::Approve(d)) = app.dialog.as_mut() {
        d.focus = ApproveFocus::Confirm;
    }
    let decide_params = match app.handle_key(key(KeyCode::Enter)) {
        KeyAction::DecideApproval(p) => p,
        other => panic!("expected DecideApproval, got {other:?}"),
    };
    assert_eq!(decide_params.decision, ApprovalDecision::Approved);
    assert_eq!(decide_params.reason.as_deref(), Some("Ship it"));
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);

    let decided = client.decide_approval(&decide_params).await.unwrap();
    let approval_id = decided.id.clone();
    app.apply_action_result(ActionResult::DecideApproval(Box::new(Ok(decided))));
    assert!(app.dialog.is_none());
    assert_eq!(
        app.status_notice.as_deref(),
        Some("Approved. Ada will run again once, and is shown your reason.")
    );
    let stored_approval: zerohead_core::governance::ApprovalResult = client
        .call(
            "approvals.get",
            &ApprovalsGetParams {
                company_id: company_id.clone(),
                approval_id,
            },
        )
        .await
        .unwrap();
    assert_eq!(stored_approval.approval.status, ApprovalStatus::Approved);
    assert_eq!(stored_approval.approval.reason.as_deref(), Some("Ship it"));

    // 4. Acknowledge spend fault confirmation -> budgets.acknowledge_fault.
    let fault = SpendFault {
        raised_at: 100_000,
        run_id: None,
        detail: "simulated write error".into(),
    };
    server
        .store()
        .company(&company_id)
        .unwrap()
        .raise_spend_fault(&fault)
        .unwrap();
    app.company_data = client
        .load_company_snapshot(&company_id, api_level, app.harnesses.as_deref())
        .await
        .unwrap();
    assert_eq!(
        app.agents_state().unwrap().stopped_by,
        Some(StoppedBy::SpendFault)
    );

    assert_eq!(app.handle_key(key(KeyCode::Char('k'))), KeyAction::None);
    match &app.dialog {
        Some(Dialog::AcknowledgeFault(d)) => assert_eq!(d.focus, ConfirmFocus::Cancel),
        other => panic!("expected AcknowledgeFault dialog, got {other:?}"),
    }
    assert_eq!(app.handle_key(key(KeyCode::Tab)), KeyAction::None);
    let ack_params = match app.handle_key(key(KeyCode::Enter)) {
        KeyAction::AcknowledgeFault(p) => p,
        other => panic!("expected AcknowledgeFault, got {other:?}"),
    };
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);

    client.acknowledge_spend_fault(&ack_params).await.unwrap();
    assert_eq!(
        app.apply_action_result(ActionResult::AcknowledgeFault(Ok(()))),
        ActionPostEffect::RefreshCompanySummary
    );
    app.company_data = client
        .load_company_snapshot(&company_id, api_level, app.harnesses.as_deref())
        .await
        .unwrap();
    assert!(app.company_data.budgets.fault.is_none());

    // 5. Raise budget form -> budgets.set (clears company budget hold).
    let _tight: zerohead_core::governance::BudgetResult = client
        .call(
            "budgets.set",
            &BudgetsSetParams {
                company_id: company_id.clone(),
                scope: BudgetScope::Company,
                agent_id: None,
                team_id: None,
                limit_e7: 0,
                warn_percent: Some(80),
                hard_stop: Some(true),
                reservation_e7: Some(5_000_000),
            },
        )
        .await
        .unwrap();
    app.company_data = client
        .load_company_snapshot(&company_id, api_level, app.harnesses.as_deref())
        .await
        .unwrap();
    assert_eq!(
        app.agents_state().unwrap().stopped_by,
        Some(StoppedBy::CompanyBudget)
    );

    assert_eq!(app.handle_key(key(KeyCode::Char('b'))), KeyAction::None);
    assert!(matches!(app.dialog, Some(Dialog::Budget(_))));
    assert_eq!(
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)),
        KeyAction::None
    );
    type_into(&mut app, "50.00");
    if let Some(Dialog::Budget(d)) = app.dialog.as_mut() {
        d.focus = BudgetFocus::Save;
    }
    let budget_params = match app.handle_key(key(KeyCode::Enter)) {
        KeyAction::SetBudget(p) => p,
        other => panic!("expected SetBudget, got {other:?}"),
    };
    assert_eq!(budget_params.limit_e7, 500_000_000);
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);

    let saved_budget = client.set_budget(&budget_params).await.unwrap();
    assert_eq!(
        app.apply_action_result(ActionResult::SetBudget(Ok(saved_budget))),
        ActionPostEffect::RefreshCompanySummary
    );
    let budgets_now: BudgetsListResult = client
        .call(
            "budgets.list",
            &BudgetsListParams {
                company_id: company_id.clone(),
            },
        )
        .await
        .unwrap();
    assert!(budgets_now.fault.is_none());
    assert_eq!(budgets_now.budgets.len(), 1);
    assert_eq!(budgets_now.budgets[0].limit_e7, 500_000_000);

    app.company_data = client
        .load_company_snapshot(&company_id, api_level, app.harnesses.as_deref())
        .await
        .unwrap();
    assert!(app.agents_state().unwrap().stopped_by.is_none());

    server.shutdown().await;
}

#[tokio::test]
async fn approvals_list_is_empty_and_cancel_of_a_missing_run_fails() {
    let (dir, server) = start_test_server().await;
    let home = dir.path().join("data");
    let addr = server.address();
    let (client, _login, _events, _flags) = RpcClient::connect_local(&home, addr).await.unwrap();

    let company: zerohead_core::rpc::CompanyResult = client
        .call(
            "companies.create",
            &CompaniesCreateParams {
                name: "Acme".into(),
            },
        )
        .await
        .unwrap();
    let company_id = company.company.id;

    let approvals = client
        .load_approvals(&ApprovalsListParams {
            company_id: company_id.clone(),
            status: None,
            limit: None,
        })
        .await
        .unwrap();
    assert!(approvals.is_empty());

    let cancel = client
        .cancel_run(&RunsCancelParams {
            company_id: company_id.clone(),
            run_id: RunId::from("no-such-run"),
        })
        .await;
    assert!(cancel.is_err());

    let runs: RunsListResult = client
        .call(
            "runs.list",
            &RunsListParams {
                company_id,
                agent_id: None,
                task_id: None,
                unseen_failed: None,
                limit: Some(100),
            },
        )
        .await
        .unwrap();
    assert!(runs.runs.is_empty());

    server.shutdown().await;
}

#[tokio::test]
async fn tui_m5_creates_agent_with_introduce_and_manages_projects_against_real_server() {
    let (dir, server) = start_test_server().await;
    let home = dir.path().join("data");
    let addr = server.address();

    let (client, login, _events, _flags) = RpcClient::connect_local(&home, addr).await.unwrap();
    let api_level = login.server.as_ref().map(|s| s.api_level).unwrap_or(0);
    assert!(api_level >= 6, "server should expose API level >= 6");

    let company = client
        .create_company(&CompaniesCreateParams {
            name: "Acme".into(),
        })
        .await
        .unwrap();
    let company_id = company.id.clone();
    client.subscribe_company(&company_id).await.unwrap();

    let harnesses = client.load_harnesses(api_level).await.unwrap();
    let snapshot = client
        .load_company_snapshot(&company_id, api_level, harnesses.as_deref())
        .await
        .unwrap();

    let mut app = AppState {
        device_name: Some(login.device.name),
        server_info: login.server,
        connection: ConnectionStatus::Connected,
        companies: vec![company],
        active_company_id: Some(company_id.clone()),
        company_data: snapshot,
        harnesses,
        api_level,
        ..AppState::default()
    };

    // Switch to Team (3) and run step-by-step onboarding (n).
    assert_eq!(app.handle_key(key(KeyCode::Char('3'))), KeyAction::None);
    assert_eq!(app.handle_key(key(KeyCode::Char('n'))), KeyAction::None);
    type_into(&mut app, "Ada");
    assert_eq!(app.handle_key(key(KeyCode::Tab)), KeyAction::None);
    type_into(&mut app, "Builds and tests changes");
    // Enter in the field never reaches the button; Tab does.
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);
    assert_eq!(app.handle_key(key(KeyCode::Tab)), KeyAction::None);

    // Confirm creation -> emits exactly one CreateAgent with introduce: Some(true).
    let calls = match app.handle_key(key(KeyCode::Enter)) {
        KeyAction::Calls(c) => c,
        other => panic!("expected Calls(CreateAgent), got {other:?}"),
    };
    assert_eq!(calls.len(), 1);
    let create_params = match &calls[0] {
        zerohead_tui::browse::Call::CreateAgent(p) => p.clone(),
        other => panic!("expected CreateAgent, got {other:?}"),
    };
    assert_eq!(create_params.introduce, Some(true));
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);

    let created_agent = client.create_agent(&create_params).await.unwrap();
    assert_eq!(created_agent.name, "Ada");
    app.apply_action_result(ActionResult::CreateAgent {
        company_id: company_id.clone(),
        result: Ok(created_agent.clone()),
    });
    // Pressing Enter on the "Meet Ada" screen opens Ada's detail page.
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);
    assert_eq!(
        app.team.open_agent.as_deref(),
        Some(created_agent.id.as_str())
    );

    // Verify introduction task was created on the server.
    let after = client
        .load_company_snapshot(&company_id, api_level, app.harnesses.as_deref())
        .await
        .unwrap();
    assert!(
        after
            .tasks
            .iter()
            .any(|t| t.assignee_agent_id.as_ref() == Some(&created_agent.id)),
        "introduce: true should create an introduction task for the new agent"
    );

    // Switch to Projects (6) and create a project.
    let project_dir = dir.path().join("repo");
    std::fs::create_dir_all(&project_dir).unwrap();
    let project_path = project_dir.to_str().unwrap().to_owned();

    assert_eq!(app.handle_key(key(KeyCode::Char('6'))), KeyAction::None);
    assert_eq!(app.handle_key(key(KeyCode::Char('n'))), KeyAction::None);
    type_into(&mut app, "Core");
    assert_eq!(app.handle_key(key(KeyCode::Tab)), KeyAction::None);
    type_into(&mut app, &project_path);
    assert_eq!(app.handle_key(key(KeyCode::Tab)), KeyAction::None);
    // At API level 43+ the Browse step sits between Path and Save (this server is level 50).
    assert_eq!(app.handle_key(key(KeyCode::Tab)), KeyAction::None);
    let project_calls = match app.handle_key(key(KeyCode::Enter)) {
        KeyAction::Calls(c) => c,
        other => panic!("expected Calls(CreateProject), got {other:?}"),
    };
    let proj_params = match &project_calls[0] {
        zerohead_tui::browse::Call::CreateProject(p) => p.clone(),
        other => panic!("expected CreateProject, got {other:?}"),
    };
    let created_proj = client.create_project(&proj_params).await.unwrap();
    assert_eq!(created_proj.name, "Core");
    app.apply_action_result(ActionResult::CreateProject {
        company_id: company_id.clone(),
        result: Ok(created_proj),
    });
    assert_eq!(app.company_data.projects.len(), 1);

    server.shutdown().await;
}

/// Runs one Memory call the way the event loop does, and returns what the screen is told.
async fn run_memory_call(
    client: &RpcClient,
    company_id: &zerohead_core::CompanyId,
    call: zerohead_tui::browse::Call,
) -> ActionResult {
    use zerohead_tui::browse::Call;
    fn coded(err: zerohead_tui::TuiError) -> (Option<zerohead_core::ErrorCode>, String) {
        match err {
            zerohead_tui::TuiError::Rpc { error, .. } => (Some(error.code), error.message),
            other => (None, other.to_string()),
        }
    }
    let company_id = company_id.clone();
    match call {
        Call::ReadMemoryPage(p) => ActionResult::MemoryPageRead {
            company_id,
            path: p.path.clone(),
            result: client.read_memory_page(&p).await.map_err(coded),
        },
        Call::WriteMemoryPage(p) => ActionResult::MemoryPageWritten {
            company_id,
            path: p.path.clone(),
            creating: p.base_revision.as_deref() == Some("absent"),
            result: client.write_memory_page(&p).await.map_err(coded),
        },
        Call::DeleteMemoryPage(p) => ActionResult::MemoryPageDeleted {
            company_id,
            path: p.path.clone(),
            result: client.delete_memory_page(&p).await.map_err(coded),
        },
        other => panic!("not a call this test runs: {other:?}"),
    }
}

#[tokio::test]
async fn tui_m6_creates_edits_and_deletes_a_memory_page_against_real_server() {
    let (dir, server) = start_test_server().await;
    let home = dir.path().join("data");
    let addr = server.address();

    let (client, login, _events, _flags) = RpcClient::connect_local(&home, addr).await.unwrap();
    let api_level = login.server.as_ref().map(|s| s.api_level).unwrap_or(0);
    let company = client
        .create_company(&CompaniesCreateParams {
            name: "Acme".into(),
        })
        .await
        .unwrap();
    let company_id = company.id.clone();
    client.subscribe_company(&company_id).await.unwrap();
    let harnesses = client.load_harnesses(api_level).await.unwrap();
    let snapshot = client
        .load_company_snapshot(&company_id, api_level, harnesses.as_deref())
        .await
        .unwrap();
    let mut app = AppState {
        device_name: Some(login.device.name),
        server_info: login.server,
        connection: ConnectionStatus::Connected,
        companies: vec![company],
        active_company_id: Some(company_id.clone()),
        company_data: snapshot,
        harnesses,
        api_level,
        ..AppState::default()
    };
    let read_page = |path: &str| {
        let client = client.clone();
        let company_id = company_id.clone();
        let path = path.to_owned();
        async move {
            client
                .read_memory_page(&zerohead_core::rpc::MemoryReadParams {
                    company_id,
                    path,
                    agent_id: None,
                })
                .await
        }
    };

    // Create: Memory (4), n, name it, write, add a note, Save.
    assert_eq!(app.handle_key(key(KeyCode::Char('4'))), KeyAction::None);
    assert_eq!(app.handle_key(key(KeyCode::Char('n'))), KeyAction::None);
    type_into(&mut app, "plans");
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);
    type_into(&mut app, "# Plans");
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);
    type_into(&mut app, "First draft.");
    assert_eq!(app.handle_key(key(KeyCode::Tab)), KeyAction::None);
    type_into(&mut app, "start the plans");
    assert_eq!(app.handle_key(key(KeyCode::Tab)), KeyAction::None);
    let calls = match app.handle_key(key(KeyCode::Enter)) {
        KeyAction::Calls(calls) => calls,
        other => panic!("expected the write, got {other:?}"),
    };
    assert_eq!(calls.len(), 1);
    // A held Enter sends nothing more.
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);
    let written = run_memory_call(&client, &company_id, calls.into_iter().next().unwrap()).await;
    let effect = app.apply_action_result(written);
    let ActionPostEffect::RefreshAndCalls(reads) = effect else {
        panic!("expected a refresh and a read, got {effect:?}");
    };
    for call in reads {
        let result = run_memory_call(&client, &company_id, call).await;
        app.apply_action_result(result);
    }
    assert_eq!(
        app.status_notice.as_deref(),
        Some("Created decisions/plans.md.")
    );
    assert_eq!(app.memory.open_path.as_deref(), Some("decisions/plans.md"));
    let created = read_page("decisions/plans.md").await.unwrap();
    assert_eq!(created.content, "# Plans\nFirst draft.");
    let changes = client
        .load_memory_changes(&zerohead_core::rpc::MemoryChangesParams {
            company_id: company_id.clone(),
            limit: Some(5),
            before: None,
            path: Some("decisions/plans.md".into()),
            agent_id: None,
        })
        .await
        .unwrap();
    assert_eq!(changes.changes[0].message, "start the plans");

    // Edit: e, add a line, Save. The revision sent is the one the page was read at.
    assert_eq!(app.handle_key(key(KeyCode::Char('e'))), KeyAction::None);
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);
    type_into(&mut app, "Second line.");
    assert_eq!(app.handle_key(key(KeyCode::Tab)), KeyAction::None);
    assert_eq!(app.handle_key(key(KeyCode::Tab)), KeyAction::None);
    let calls = match app.handle_key(key(KeyCode::Enter)) {
        KeyAction::Calls(calls) => calls,
        other => panic!("expected the write, got {other:?}"),
    };
    let edit = match &calls[0] {
        zerohead_tui::browse::Call::WriteMemoryPage(p) => p.clone(),
        other => panic!("expected a write, got {other:?}"),
    };
    assert_eq!(
        edit.base_revision.as_deref(),
        Some(created.revision.as_str())
    );
    // Someone else saves first, so ours is a conflict on the real server.
    client
        .write_memory_page(&zerohead_core::rpc::MemoryWriteParams {
            company_id: company_id.clone(),
            path: "decisions/plans.md".into(),
            content: "# Plans\nTheirs.".into(),
            message: None,
            base_revision: Some(created.revision.clone()),
            agent_id: None,
        })
        .await
        .unwrap();
    let result = run_memory_call(&client, &company_id, calls.into_iter().next().unwrap()).await;
    let ActionPostEffect::Calls(reads) = app.apply_action_result(result) else {
        panic!("a conflict reads the page once");
    };
    assert_eq!(reads.len(), 1);
    let result = run_memory_call(&client, &company_id, reads.into_iter().next().unwrap()).await;
    app.apply_action_result(result);
    // The text is still there, and Save anyway writes it on top of what is there now.
    let Some(zerohead_tui::memory::MemoryOverlay::Editor(editor)) = app.memory.overlay.as_ref()
    else {
        panic!("the editor stays open");
    };
    assert!(editor.content.ends_with("Second line."));
    assert!(editor.conflict.as_ref().is_some_and(|c| c.latest.is_some()));
    for _ in 0..8 {
        let Some(zerohead_tui::memory::MemoryOverlay::Editor(editor)) = app.memory.overlay.as_ref()
        else {
            panic!("the editor stays open");
        };
        if editor.focus == zerohead_tui::memory::EditorFocus::SaveAnyway {
            break;
        }
        assert_eq!(app.handle_key(key(KeyCode::Tab)), KeyAction::None);
    }
    let calls = match app.handle_key(key(KeyCode::Enter)) {
        KeyAction::Calls(calls) => calls,
        other => panic!("expected the write, got {other:?}"),
    };
    let result = run_memory_call(&client, &company_id, calls.into_iter().next().unwrap()).await;
    let effect = app.apply_action_result(result);
    let ActionPostEffect::RefreshAndCalls(reads) = effect else {
        panic!("expected a refresh and a read, got {effect:?}");
    };
    for call in reads {
        let result = run_memory_call(&client, &company_id, call).await;
        app.apply_action_result(result);
    }
    assert_eq!(app.status_notice.as_deref(), Some("Page saved."));
    let edited = read_page("decisions/plans.md").await.unwrap();
    assert!(
        edited.content.contains("Second line."),
        "{}",
        edited.content
    );

    // Delete: x asks first; Go back does nothing; Delete page sends once.
    assert_eq!(app.handle_key(key(KeyCode::Char('x'))), KeyAction::None);
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);
    assert!(
        read_page("decisions/plans.md").await.is_ok(),
        "Go back deletes nothing"
    );
    assert_eq!(app.handle_key(key(KeyCode::Char('x'))), KeyAction::None);
    assert_eq!(app.handle_key(key(KeyCode::Tab)), KeyAction::None);
    let calls = match app.handle_key(key(KeyCode::Enter)) {
        KeyAction::Calls(calls) => calls,
        other => panic!("expected the delete, got {other:?}"),
    };
    assert_eq!(calls.len(), 1);
    assert_eq!(app.handle_key(key(KeyCode::Enter)), KeyAction::None);
    let result = run_memory_call(&client, &company_id, calls.into_iter().next().unwrap()).await;
    assert_eq!(
        app.apply_action_result(result),
        ActionPostEffect::RefreshCompanySummary
    );
    assert_eq!(
        app.status_notice.as_deref(),
        Some("Deleted decisions/plans.md.")
    );
    assert!(app.memory.open_path.is_none());
    assert!(read_page("decisions/plans.md").await.is_err());
    let listed = client
        .load_company_snapshot(&company_id, api_level, app.harnesses.as_deref())
        .await
        .unwrap();
    assert!(
        listed
            .memory_pages
            .iter()
            .all(|p| p.path != "decisions/plans.md")
    );

    server.shutdown().await;
}
