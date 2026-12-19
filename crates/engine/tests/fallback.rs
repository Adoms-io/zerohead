//! Integration tests for Plan 32: automatic fallback models on quota, sign-out, or overload.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use tokio::sync::broadcast;
use zerohead_core::model::ModelSource;
use zerohead_core::{
    AdapterKind, AgentHold, AgentTrust, BudgetScope, BudgetsSetParams, Event, FallbackMode,
    FallbackReason, FallbackTarget, Run, RunEvent, RunOutcome, RunStatus, WakeReason, now_ms,
};
use zerohead_engine::{Engine, EngineConfig, Published};
use zerohead_runner::{AgentAdapter, CancelHandle, RunHandle, RunSpec, RunnerError};
use zerohead_store::{NewAgent, RunFilter, Store};

const PATIENCE: Duration = Duration::from_secs(15);

struct Scripted {
    kind: AdapterKind,
    queue: Mutex<VecDeque<Vec<RunEvent>>>,
    specs: Mutex<Vec<RunSpec>>,
}

impl Scripted {
    fn new(kind: AdapterKind) -> Arc<Self> {
        Arc::new(Self {
            kind,
            queue: Mutex::new(VecDeque::new()),
            specs: Mutex::new(Vec::new()),
        })
    }

    fn push(&self, events: Vec<RunEvent>) {
        self.queue.lock().unwrap().push_back(events);
    }

    fn specs(&self) -> Vec<RunSpec> {
        self.specs.lock().unwrap().clone()
    }
}

#[async_trait]
impl AgentAdapter for Scripted {
    fn kind(&self) -> AdapterKind {
        self.kind
    }

    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
        self.specs.lock().unwrap().push(spec);
        let script = self
            .queue
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| ok_events(vec![]));
        let (sender, events) = tokio::sync::mpsc::channel(32);
        tokio::spawn(async move {
            for event in script {
                let _ = sender.send(event).await;
            }
        });
        Ok(RunHandle {
            events,
            cancel: CancelHandle::new(),
        })
    }
}

fn ok_events(mut extra: Vec<RunEvent>) -> Vec<RunEvent> {
    let mut events = vec![RunEvent::Started { pid: 1_000_000_001 }];
    events.append(&mut extra);
    events.push(RunEvent::Finished {
        outcome: RunOutcome::Succeeded,
        exit_code: Some(0),
        result_text: Some("done".into()),
        error: None,
    });
    events
}

fn fail_events(mut extra: Vec<RunEvent>, error: &str) -> Vec<RunEvent> {
    let mut events = vec![RunEvent::Started { pid: 1_000_000_001 }];
    events.append(&mut extra);
    events.push(RunEvent::Finished {
        outcome: RunOutcome::Failed,
        exit_code: Some(1),
        result_text: None,
        error: Some(error.to_owned()),
    });
    events
}

async fn next_finished(events: &mut broadcast::Receiver<Published>) -> Run {
    tokio::time::timeout(PATIENCE, async {
        loop {
            match events.recv().await {
                Ok(Published {
                    event: Event::RunFinished { run },
                    ..
                }) => return run,
                Ok(_) => continue,
                Err(error) => panic!("event stream closed: {error}"),
            }
        }
    })
    .await
    .expect("timed out waiting for RunFinished")
}

struct Rig {
    _dir: tempfile::TempDir,
    store: Arc<Store>,
    engine: Engine,
    claude: Arc<Scripted>,
    codex: Arc<Scripted>,
    pi: Arc<Scripted>,
    antigravity: Arc<Scripted>,
    http: Arc<Scripted>,
    process: Arc<Scripted>,
}

impl Rig {
    fn new(require_connected_harness: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(dir.path()).unwrap());
        let claude = Scripted::new(AdapterKind::ClaudeCode);
        let codex = Scripted::new(AdapterKind::Codex);
        let pi = Scripted::new(AdapterKind::Pi);
        let antigravity = Scripted::new(AdapterKind::Antigravity);
        let http = Scripted::new(AdapterKind::Http);
        let process = Scripted::new(AdapterKind::Process);
        let (c, x, p, a, h, pr) = (
            claude.clone(),
            codex.clone(),
            pi.clone(),
            antigravity.clone(),
            http.clone(),
            process.clone(),
        );
        let config = EngineConfig {
            require_connected_harness,
            adapters: Arc::new(move |kind| match kind {
                AdapterKind::ClaudeCode => Ok(c.clone()),
                AdapterKind::Codex => Ok(x.clone()),
                AdapterKind::Pi => Ok(p.clone()),
                AdapterKind::Antigravity => Ok(a.clone()),
                AdapterKind::Http => Ok(h.clone()),
                AdapterKind::Process => Ok(pr.clone()),
                other => Err(RunnerError::InvalidConfig(format!("unexpected {other:?}"))),
            }),
            openrouter_key: Arc::new(|| Ok(Some(zeroize::Zeroizing::new("or-test-key".into())))),
            ..EngineConfig::default()
        };
        let engine = Engine::new(store.clone(), config);
        Self {
            _dir: dir,
            store,
            engine,
            claude,
            codex,
            pi,
            antigravity,
            http,
            process,
        }
    }
}

fn new_claude_agent(name: &str) -> NewAgent {
    NewAgent {
        name: name.to_owned(),
        title: "Engineer".to_owned(),
        reports_to: None,
        adapter: AdapterKind::ClaudeCode,
        adapter_config: json!({"model": "claude-opus-4-6", "disallowed_tools": "Bash"}),
        trust: AgentTrust::Trusted,
        heartbeat_interval_s: None,
        instructions: String::new(),
        independent: false,
        paused: false,
        project_ids: vec![],
        default_project_id: None,
        fallback_chain: Vec::new(),
        fallback_mode: None,
        workspace_mode: None,
        full_subagent_control: None,
    }
}

#[tokio::test]
async fn usage_window_prestart_uses_fallback_and_returns_to_primary_after_reset() {
    let rig = Rig::new(false);
    let company = rig.store.create_company("Acme").unwrap();
    let db = rig.store.company(&company.id).unwrap();
    let mut agent = db.create_agent(new_claude_agent("Ada")).unwrap();
    agent.fallback_chain = vec![FallbackTarget {
        adapter: AdapterKind::Codex,
        model: Some("o3".into()),
        provider: None,
        effort: Some("high".into()),
    }];
    agent.fallback_mode = Some(FallbackMode::Custom);
    let agent = db.save_agent(&agent).unwrap();

    let now = now_ms();
    let resets_at = now + 3_600_000;
    rig.store
        .upsert_usage_window(
            AdapterKind::ClaudeCode,
            "5-hour",
            100.0,
            Some(resets_at),
            now,
        )
        .unwrap();

    let mut events = rig.engine.subscribe();
    rig.codex.push(ok_events(vec![]));
    db.add_wakeup(&agent.id, None, WakeReason::Manual).unwrap();
    rig.engine.tick_at(now).await.unwrap();

    let run = next_finished(&mut events).await;
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.effective_adapter, Some(AdapterKind::Codex));
    assert_eq!(run.effective_model.as_deref(), Some("o3"));
    assert_eq!(run.effective_effort.as_deref(), Some("high"));
    assert_eq!(run.fallback_reason, Some(FallbackReason::UsageWindow));
    assert_eq!(run.fallback_index, Some(1));
    // Zero primary runs spawned!
    assert_eq!(rig.claude.specs().len(), 0);
    assert_eq!(rig.codex.specs().len(), 1);
    // Primary-adapter-specific keys (disallowed_tools) must NOT leak onto Codex config!
    assert!(
        rig.codex.specs()[0]
            .config
            .get("disallowed_tools")
            .is_none()
    );

    // After reset time passes, next wakeup automatically returns to primary.
    rig.claude.push(ok_events(vec![]));
    db.add_wakeup(&agent.id, None, WakeReason::Manual).unwrap();
    rig.engine.tick_at(resets_at + 1_000).await.unwrap();
    let run2 = next_finished(&mut events).await;
    assert_eq!(run2.status, RunStatus::Succeeded);
    // A run always records its effective adapter now (`plan/49`); back on the primary means
    // the primary's adapter and no fallback reason.
    assert_eq!(run2.effective_adapter, Some(AdapterKind::ClaudeCode));
    assert_eq!(run2.fallback_reason, None);
    assert_eq!(run2.fallback_index, None);
    assert_eq!(run2.model_source, Some(ModelSource::AgentDefault));
    assert_eq!(rig.claude.specs().len(), 1);
}

#[tokio::test]
async fn auth_expired_with_zero_tools_hands_off_once_and_creates_deduplicated_inbox() {
    let rig = Rig::new(false);
    let company = rig.store.create_company("Acme").unwrap();
    let db = rig.store.company(&company.id).unwrap();
    let mut agent = db.create_agent(new_claude_agent("Ada")).unwrap();
    agent.fallback_chain = vec![FallbackTarget {
        adapter: AdapterKind::Codex,
        model: Some("o3".into()),
        provider: None,
        effort: None,
    }];
    let agent = db.save_agent(&agent).unwrap();

    let mut events = rig.engine.subscribe();
    rig.claude
        .push(fail_events(vec![], "Not logged in. Please run /login"));
    rig.codex.push(ok_events(vec![]));

    let now = now_ms();
    db.add_wakeup(&agent.id, None, WakeReason::Manual).unwrap();
    rig.engine.tick_at(now).await.unwrap();

    let first = next_finished(&mut events).await;
    assert_eq!(first.status, RunStatus::Failed);
    // Cooldown recorded for Claude Code (1 hour) and Inbox item created.
    let cooldowns = rig.store.list_adapter_cooldowns(now).unwrap();
    assert_eq!(cooldowns.len(), 1);
    assert_eq!(cooldowns[0].adapter, AdapterKind::ClaudeCode);
    assert_eq!(cooldowns[0].reason, FallbackReason::AuthExpired);
    let inbox = db.list_inbox_items(false, now).unwrap();
    assert!(
        inbox
            .items
            .iter()
            .any(|i| i.title.contains("Claude Code is signed out")),
        "expected auth inbox item, got {:?}",
        inbox.items
    );

    // Wakeup was re-queued with attempted_fallbacks=[0]; next tick runs Codex fallback!
    rig.engine.tick_at(now + 100).await.unwrap();
    let second = next_finished(&mut events).await;
    assert_eq!(second.status, RunStatus::Succeeded);
    assert_eq!(second.effective_adapter, Some(AdapterKind::Codex));
    assert_eq!(second.fallback_reason, Some(FallbackReason::AuthExpired));

    // Clearing auth cooldown (e.g. on harness.connect) removes cooldown and closes Inbox item.
    rig.engine
        .clear_auth_cooldown_for_adapter(AdapterKind::ClaudeCode);
    assert!(
        rig.store
            .list_adapter_cooldowns(now + 200)
            .unwrap()
            .is_empty()
    );
    let inbox_after = db.list_inbox_items(false, now + 200).unwrap();
    assert!(
        !inbox_after
            .items
            .iter()
            .any(|i| i.title.contains("Claude Code is signed out"))
    );
}

#[tokio::test]
async fn mid_run_429_after_tool_call_sets_cooldown_without_same_wakeup_retry() {
    let rig = Rig::new(false);
    let company = rig.store.create_company("Acme").unwrap();
    let db = rig.store.company(&company.id).unwrap();
    let mut agent = db.create_agent(new_claude_agent("Ada")).unwrap();
    agent.fallback_chain = vec![FallbackTarget {
        adapter: AdapterKind::Codex,
        model: Some("o3".into()),
        provider: None,
        effort: None,
    }];
    let agent = db.save_agent(&agent).unwrap();

    let mut events = rig.engine.subscribe();
    rig.claude.push(fail_events(
        vec![RunEvent::ToolResult {
            name: "bash".into(),
            ok: true,
            summary: "ok".into(),
        }],
        "HTTP 429 Too Many Requests",
    ));
    let now = now_ms();
    db.add_wakeup(&agent.id, None, WakeReason::Manual).unwrap();
    rig.engine.tick_at(now).await.unwrap();

    let first = next_finished(&mut events).await;
    assert_eq!(first.status, RunStatus::Failed);
    // Because a tool call succeeded, wakeup must NOT be re-queued!
    assert!(db.pending_wakeups().unwrap().is_empty());
    assert_eq!(rig.codex.specs().len(), 0);
    // Cooldown IS set so the NEXT wakeup uses Codex.
    assert_eq!(rig.store.list_adapter_cooldowns(now).unwrap().len(), 1);

    rig.codex.push(ok_events(vec![]));
    db.add_wakeup(&agent.id, None, WakeReason::Manual).unwrap();
    rig.engine.tick_at(now + 1000).await.unwrap();
    let second = next_finished(&mut events).await;
    assert_eq!(second.status, RunStatus::Succeeded);
    assert_eq!(second.effective_adapter, Some(AdapterKind::Codex));
    assert_eq!(
        second.fallback_reason,
        Some(FallbackReason::QuotaOverloaded)
    );
}

#[tokio::test]
async fn loop_guard_tries_each_target_at_most_once_per_wakeup() {
    let rig = Rig::new(false);
    let company = rig.store.create_company("Acme").unwrap();
    let db = rig.store.company(&company.id).unwrap();
    let mut agent = db.create_agent(new_claude_agent("Ada")).unwrap();
    agent.fallback_chain = vec![
        FallbackTarget {
            adapter: AdapterKind::Codex,
            model: Some("o3".into()),
            provider: None,
            effort: None,
        },
        FallbackTarget {
            adapter: AdapterKind::Pi,
            model: Some("openrouter/anthropic/claude-sonnet-4-5".into()),
            provider: Some("openrouter".into()),
            effort: None,
        },
    ];
    let agent = db.save_agent(&agent).unwrap();

    let mut events = rig.engine.subscribe();
    rig.claude
        .push(fail_events(vec![], "HTTP 429 Too Many Requests"));
    rig.codex.push(fail_events(vec![], "529 overloaded"));
    rig.pi
        .push(fail_events(vec![], "HTTP 429 Too Many Requests"));

    let now = now_ms();
    db.add_wakeup(&agent.id, None, WakeReason::Manual).unwrap();

    // Tick 1: primary (index 0) fails -> requeues
    rig.engine.tick_at(now).await.unwrap();
    assert_eq!(next_finished(&mut events).await.status, RunStatus::Failed);
    // Tick 2: fallback 1 (Codex, index 1) fails -> requeues
    rig.engine.tick_at(now + 10).await.unwrap();
    assert_eq!(next_finished(&mut events).await.status, RunStatus::Failed);
    // Tick 3: fallback 2 (Pi, index 2) fails -> no targets left, wakeup marked done!
    rig.engine.tick_at(now + 20).await.unwrap();
    assert_eq!(next_finished(&mut events).await.status, RunStatus::Failed);

    assert!(db.pending_wakeups().unwrap().is_empty());
    assert_eq!(rig.claude.specs().len(), 1);
    assert_eq!(rig.codex.specs().len(), 1);
    assert_eq!(rig.pi.specs().len(), 1);
    // Agent now has FallbackExhausted hold.
    let updated = db.get_agent(&agent.id).unwrap();
    assert!(
        updated
            .holds
            .iter()
            .any(|h| matches!(h, AgentHold::FallbackExhausted { .. }))
    );
}

#[tokio::test]
async fn hard_budget_blocks_before_fallback_and_fallback_attributes_costs_and_usage() {
    let rig = Rig::new(false);
    let company = rig.store.create_company("Acme").unwrap();
    let db = rig.store.company(&company.id).unwrap();
    let mut agent = db.create_agent(new_claude_agent("Ada")).unwrap();
    agent.fallback_chain = vec![FallbackTarget {
        adapter: AdapterKind::Codex,
        model: Some("o3".into()),
        provider: None,
        effort: None,
    }];
    let agent = db.save_agent(&agent).unwrap();

    let now = now_ms();
    // 1. Usage window full on Claude Code -> falls back to Codex; Codex reports usage + window.
    rig.store
        .upsert_usage_window(
            AdapterKind::ClaudeCode,
            "5-hour",
            100.0,
            Some(now + 3_600_000),
            now,
        )
        .unwrap();
    let mut events = rig.engine.subscribe();
    rig.codex.push(ok_events(vec![
        RunEvent::Usage {
            input_tokens: 100,
            output_tokens: 50,
            cost_e7: Some(1_000_000), // $0.10
        },
        RunEvent::UsageWindow {
            label: "daily".into(),
            used_pct: 42.0,
            resets_at: Some(now + 7_200_000),
        },
    ]));
    db.add_wakeup(&agent.id, None, WakeReason::Manual).unwrap();
    rig.engine.tick_at(now).await.unwrap();
    let run = next_finished(&mut events).await;
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.effective_adapter, Some(AdapterKind::Codex));

    // Verify usage window was attributed to Codex, NOT Claude Code!
    let windows = rig.store.list_usage_windows().unwrap();
    assert!(
        windows
            .iter()
            .any(|w| w.adapter == AdapterKind::Codex && w.label == "daily"),
        "expected codex daily window, got {windows:?}"
    );
    assert!(
        !windows
            .iter()
            .any(|w| w.adapter == AdapterKind::ClaudeCode && w.label == "daily")
    );

    // 2. Hard-stop budget reached ($0.05 limit, already spent $0.10) -> blocks immediately, NEVER falls back!
    rig.engine
        .set_budget(
            &company.id,
            BudgetsSetParams {
                company_id: company.id.clone(),
                scope: BudgetScope::Company,
                agent_id: None,
                team_id: None,
                limit_e7: 500_000,
                warn_percent: Some(80),
                hard_stop: Some(true),
                reservation_e7: Some(0),
            },
        )
        .unwrap();
    db.add_wakeup(&agent.id, None, WakeReason::Manual).unwrap();
    rig.engine.tick_at(now + 1000).await.unwrap();
    assert_eq!(
        rig.codex.specs().len(),
        1,
        "budget stop must block fallback"
    );
    assert_eq!(db.list_runs(&RunFilter::default(), 10).unwrap().len(), 1);
}

#[tokio::test]
async fn deliberately_disconnected_primary_never_falls_back() {
    let rig = Rig::new(true);
    let company = rig.store.create_company("Acme").unwrap();
    let db = rig.store.company(&company.id).unwrap();
    // Connect Codex (fallback), leave Claude Code (primary) disconnected!
    rig.store
        .set_harness_connection(&zerohead_core::HarnessConnection {
            harness: AdapterKind::Codex,
            path: "/usr/bin/codex".into(),
            version: "1.0.0".into(),
            settings_file: None,
            connected_at: now_ms(),
        })
        .unwrap();
    let mut agent = db.create_agent(new_claude_agent("Ada")).unwrap();
    agent.fallback_chain = vec![FallbackTarget {
        adapter: AdapterKind::Codex,
        model: Some("o3".into()),
        provider: None,
        effort: None,
    }];
    let agent = db.save_agent(&agent).unwrap();

    db.add_wakeup(&agent.id, None, WakeReason::Manual).unwrap();
    rig.engine.tick().await.unwrap();
    assert_eq!(rig.claude.specs().len(), 0);
    assert_eq!(rig.codex.specs().len(), 0);
    assert_eq!(db.pending_wakeups().unwrap().len(), 1);
}

#[tokio::test]
async fn same_tool_fallback_preserves_primary_safety_settings() {
    let rig = Rig::new(false);
    let company = rig.store.create_company("Acme").unwrap();
    let db = rig.store.company(&company.id).unwrap();

    // 1. Claude Opus (with disallowed_tools) -> Claude Sonnet keeps disallowed_tools!
    let mut claude_agent = db.create_agent(new_claude_agent("Ada")).unwrap();
    claude_agent.fallback_chain = vec![FallbackTarget {
        adapter: AdapterKind::ClaudeCode,
        model: Some("claude-sonnet-4-6".into()),
        provider: None,
        effort: Some("medium".into()),
    }];
    claude_agent.fallback_mode = Some(FallbackMode::Custom);
    let claude_agent = db.save_agent(&claude_agent).unwrap();

    let now = now_ms();
    rig.store
        .upsert_adapter_cooldown(
            AdapterKind::ClaudeCode,
            "claude-opus-4-6",
            FallbackReason::QuotaOverloaded,
            "HTTP 429",
            now + 600_000,
            now,
        )
        .unwrap();

    let mut events = rig.engine.subscribe();
    rig.claude.push(ok_events(vec![]));
    db.add_wakeup(&claude_agent.id, None, WakeReason::Manual)
        .unwrap();
    rig.engine.tick_at(now).await.unwrap();
    let run = next_finished(&mut events).await;
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.effective_adapter, Some(AdapterKind::ClaudeCode));
    assert_eq!(run.effective_model.as_deref(), Some("claude-sonnet-4-6"));
    let claude_spec = &rig.claude.specs()[0];
    assert_eq!(
        claude_spec
            .config
            .get("disallowed_tools")
            .and_then(|v| v.as_str()),
        Some("Bash"),
        "same-tool Claude fallback MUST preserve disallowed_tools"
    );
    assert_eq!(
        claude_spec.config.get("model").and_then(|v| v.as_str()),
        Some("claude-sonnet-4-6")
    );
    assert_eq!(
        claude_spec.config.get("effort").and_then(|v| v.as_str()),
        Some("medium")
    );

    // 2. Codex (with sandbox: read-only) -> Codex fallback keeps read-only!
    let mut codex_agent = db
        .create_agent(NewAgent {
            name: "Ben".to_owned(),
            title: "Reviewer".to_owned(),
            reports_to: None,
            adapter: AdapterKind::Codex,
            adapter_config: json!({"model": "gpt-5.4", "sandbox": "read-only"}),
            trust: AgentTrust::Trusted,
            heartbeat_interval_s: None,
            instructions: String::new(),
            independent: false,
            paused: false,
            project_ids: vec![],
            default_project_id: None,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
        })
        .unwrap();
    codex_agent.fallback_chain = vec![FallbackTarget {
        adapter: AdapterKind::Codex,
        model: Some("o3".into()),
        provider: None,
        effort: Some("high".into()),
    }];
    codex_agent.fallback_mode = Some(FallbackMode::Custom);
    let codex_agent = db.save_agent(&codex_agent).unwrap();

    rig.store
        .upsert_adapter_cooldown(
            AdapterKind::Codex,
            "gpt-5.4",
            FallbackReason::QuotaOverloaded,
            "HTTP 429",
            now + 600_000,
            now,
        )
        .unwrap();
    rig.codex.push(ok_events(vec![]));
    db.add_wakeup(&codex_agent.id, None, WakeReason::Manual)
        .unwrap();
    rig.engine.tick_at(now).await.unwrap();
    let run2 = next_finished(&mut events).await;
    assert_eq!(run2.status, RunStatus::Succeeded);
    let codex_spec = &rig.codex.specs()[0];
    assert_eq!(
        codex_spec.config.get("sandbox").and_then(|v| v.as_str()),
        Some("read-only"),
        "same-tool Codex fallback MUST preserve sandbox"
    );
    assert_eq!(
        codex_spec.config.get("model").and_then(|v| v.as_str()),
        Some("o3")
    );
}

#[tokio::test]
async fn http_and_process_adapters_never_create_cooldowns_or_auth_inbox_items() {
    let rig = Rig::new(false);
    let company = rig.store.create_company("Acme").unwrap();
    let db = rig.store.company(&company.id).unwrap();

    let http_agent = db
        .create_agent(NewAgent {
            name: "Hook".to_owned(),
            title: "Webhook".to_owned(),
            reports_to: None,
            adapter: AdapterKind::Http,
            adapter_config: json!({"url": "http://127.0.0.1:9/hook"}),
            trust: AgentTrust::Trusted,
            heartbeat_interval_s: None,
            instructions: String::new(),
            independent: false,
            paused: false,
            project_ids: vec![],
            default_project_id: None,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
        })
        .unwrap();
    let proc_agent = db
        .create_agent(NewAgent {
            name: "Script".to_owned(),
            title: "Worker".to_owned(),
            reports_to: None,
            adapter: AdapterKind::Process,
            adapter_config: json!({"command": "/bin/true"}),
            trust: AgentTrust::Trusted,
            heartbeat_interval_s: None,
            instructions: String::new(),
            independent: false,
            paused: false,
            project_ids: vec![],
            default_project_id: None,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
        })
        .unwrap();

    let mut events = rig.engine.subscribe();
    rig.http
        .push(fail_events(vec![], "HTTP 429 Too Many Requests"));
    rig.process
        .push(fail_events(vec![], "HTTP 401 Unauthorized: token expired"));

    let now = now_ms();
    db.add_wakeup(&http_agent.id, None, WakeReason::Manual)
        .unwrap();
    db.add_wakeup(&proc_agent.id, None, WakeReason::Manual)
        .unwrap();
    rig.engine.tick_at(now).await.unwrap();
    let _ = next_finished(&mut events).await;
    let _ = next_finished(&mut events).await;

    assert!(
        rig.store.list_adapter_cooldowns(now).unwrap().is_empty(),
        "HTTP/Process errors must never create adapter cooldowns"
    );
    let inbox = db.list_inbox_items(false, now).unwrap();
    assert!(
        !inbox.items.iter().any(|i| i.title.contains("signed out")),
        "HTTP/Process 401 must never create adapter_auth Inbox items"
    );
}

#[tokio::test]
async fn exhausted_handed_off_wakeup_releases_team_ask_and_records_inbox_and_comment() {
    let rig = Rig::new(true);
    let company = rig.store.create_company("Acme").unwrap();
    let db = rig.store.company(&company.id).unwrap();

    for harness in [AdapterKind::ClaudeCode, AdapterKind::Codex] {
        rig.store
            .set_harness_connection(&zerohead_core::HarnessConnection {
                harness,
                path: "/usr/bin/fake".into(),
                version: "1.0.0".into(),
                settings_file: None,
                connected_at: now_ms(),
            })
            .unwrap();
    }

    let mut lead = db.create_agent(new_claude_agent("Lead")).unwrap();
    lead.fallback_chain = vec![FallbackTarget {
        adapter: AdapterKind::Codex,
        model: Some("o3".into()),
        provider: None,
        effort: None,
    }];
    lead.fallback_mode = Some(FallbackMode::Custom);
    let lead = db.save_agent(&lead).unwrap();

    let team = db
        .create_team(
            "Design",
            &zerohead_core::TeamPlace {
                agent_id: Some(lead.id.clone()),
                team_id: None,
            },
        )
        .unwrap();
    let task = rig
        .engine
        .create_task(
            &company.id,
            zerohead_store::NewTask {
                title: "Pick a designer".into(),
                description: String::new(),
                project_id: None,
                status: zerohead_core::TaskStatus::Todo,
                priority: zerohead_core::TaskPriority::Medium,
                assignee_agent_id: None,
                assignee_team_id: Some(team.id.clone()),
                parent_task_id: None,
                created_by: zerohead_core::Actor::User,
                blocked_by: Vec::new(),
                kind: zerohead_core::TaskKind::Work,
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                inherit_default_project: true,
                invoked_skill_path: None,
                invocation: None,
            },
        )
        .unwrap();
    // Mark Lead as asked for this team task and wake Lead.
    let task = db.get_task(&task.id).unwrap();
    assert_eq!(task.asked_agent_id.as_ref(), Some(&lead.id));

    let mut events = rig.engine.subscribe();
    rig.claude
        .push(fail_events(vec![], "HTTP 429 Too Many Requests"));

    let now = now_ms();
    rig.engine.tick_at(now).await.unwrap();
    let first = next_finished(&mut events).await;
    assert_eq!(first.status, RunStatus::Failed);
    // Wakeup was re-queued for fallback (Codex); ask is still held during handoff.
    assert_eq!(db.pending_wakeups().unwrap().len(), 1);
    assert_eq!(
        db.get_task(&task.id).unwrap().asked_agent_id.as_ref(),
        Some(&lead.id)
    );

    // Before the next tick, disconnect Codex so the handed-off wakeup becomes Exhausted!
    rig.store
        .delete_harness_connection(AdapterKind::Codex)
        .unwrap();
    rig.engine.tick_at(now + 100).await.unwrap();

    // Wakeup must be finalized (not orphaned): team ask released, Inbox item created, comment posted!
    assert!(db.pending_wakeups().unwrap().is_empty());
    assert_eq!(
        db.get_task(&task.id).unwrap().asked_agent_id,
        None,
        "team task asked_agent_id must be released when handed-off wakeup is exhausted"
    );
    let comments = db.list_comments(&task.id).unwrap();
    assert!(
        comments.iter().any(|c| c.body.contains("Run failed:")),
        "expected failure comment on task, got {:?}",
        comments
    );
    let inbox = db.list_inbox_items(false, now + 200).unwrap();
    assert!(
        inbox
            .items
            .iter()
            .any(|i| i.kind == zerohead_core::InboxItemKind::FailedRun),
        "expected FailedRun Inbox item, got {:?}",
        inbox.items
    );
}

#[tokio::test]
async fn agent_without_fallback_chain_surfaces_visible_hold_when_on_cooldown() {
    let rig = Rig::new(false);
    let company = rig.store.create_company("Acme").unwrap();
    let db = rig.store.company(&company.id).unwrap();
    let agent = db.create_agent(new_claude_agent("Solo")).unwrap();
    // No fallback chain configured on agent or company!
    let now = now_ms();
    rig.store
        .upsert_adapter_cooldown(
            AdapterKind::ClaudeCode,
            "claude-opus-4-6",
            FallbackReason::QuotaOverloaded,
            "HTTP 429 Too Many Requests",
            now + 900_000,
            now,
        )
        .unwrap();

    db.add_wakeup(&agent.id, None, WakeReason::Manual).unwrap();
    rig.engine.tick_at(now).await.unwrap();

    // Agent must not be silently skipped: it must have a visible hold on its record.
    let updated = db.get_agent(&agent.id).unwrap();
    assert!(
        updated
            .holds
            .iter()
            .any(|h| matches!(h, AgentHold::FallbackExhausted { .. })),
        "expected visible hold on agent without fallback chain, got {:?}",
        updated.holds
    );
    assert!(updated.usage_limited_until.is_some());
    assert!(updated.hold_reason.is_some());
}

#[tokio::test]
async fn antigravity_five_hour_limit_falls_back_to_same_tool_different_model() {
    let rig = Rig::new(false);
    let company = rig.store.create_company("Acme").unwrap();
    let db = rig.store.company(&company.id).unwrap();

    let mut agent = db
        .create_agent(NewAgent {
            name: "Neon".into(),
            title: "Engineer".into(),
            reports_to: None,
            adapter: AdapterKind::Antigravity,
            adapter_config: json!({"model": "claude-opus-5-5", "mode": "auto"}),
            instructions: String::new(),
            heartbeat_interval_s: None,
            trust: AgentTrust::Trusted,
            independent: false,
            paused: false,
            project_ids: vec![],
            default_project_id: None,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
        })
        .unwrap();
    agent.fallback_chain = vec![FallbackTarget {
        adapter: AdapterKind::Antigravity,
        model: Some("gemini-4-neon".into()),
        provider: None,
        effort: Some("medium".into()),
    }];
    agent.fallback_mode = Some(FallbackMode::Custom);
    let agent = db.save_agent(&agent).unwrap();

    let mut events = rig.engine.subscribe();
    rig.antigravity.push(fail_events(
        vec![],
        "RESOURCE_EXHAUSTED: 5-hour third-party usage limit reached",
    ));
    rig.antigravity.push(ok_events(vec![]));

    db.add_wakeup(&agent.id, None, WakeReason::Manual).unwrap();
    let now = now_ms();
    rig.engine.tick_at(now).await.unwrap();
    let first = next_finished(&mut events).await;
    assert_eq!(first.status, RunStatus::Failed);

    // Next tick runs the handed-off wakeup on Antigravity(gemini-4-neon) instead of holding all of Antigravity.
    rig.engine.tick_at(now + 100).await.unwrap();
    let second = next_finished(&mut events).await;
    assert_eq!(second.status, RunStatus::Succeeded);
    assert_eq!(second.effective_adapter, Some(AdapterKind::Antigravity));
    assert_eq!(second.effective_model.as_deref(), Some("gemini-4-neon"));
    assert_eq!(
        second.fallback_reason,
        Some(FallbackReason::QuotaOverloaded)
    );
    assert_eq!(second.fallback_index, Some(1));

    // Cooldown must be scoped to claude-opus-5-5, NOT adapter-wide.
    let cooldowns = rig.store.list_adapter_cooldowns(now + 100).unwrap();
    assert_eq!(cooldowns.len(), 1);
    assert_eq!(cooldowns[0].adapter, AdapterKind::Antigravity);
    assert_eq!(cooldowns[0].model_key, "claude-opus-5-5");
    assert_eq!(cooldowns[0].reason, FallbackReason::QuotaOverloaded);
}

#[tokio::test]
async fn task_model_and_effort_overrides_do_not_mutate_agent_and_isolate_cooldowns() {
    let rig = Rig::new(false);
    let company = rig.store.create_company("Acme").unwrap();
    let db = rig.store.company(&company.id).unwrap();

    let mut agent = db
        .create_agent(NewAgent {
            name: "Ada".into(),
            title: "Engineer".into(),
            reports_to: None,
            adapter: AdapterKind::ClaudeCode,
            adapter_config: json!({"model": "claude-sonnet-4-5", "effort": "medium"}),
            instructions: String::new(),
            heartbeat_interval_s: None,
            trust: AgentTrust::Trusted,
            independent: false,
            paused: false,
            project_ids: vec![],
            default_project_id: None,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
        })
        .unwrap();
    agent.fallback_chain = vec![
        FallbackTarget {
            adapter: AdapterKind::ClaudeCode,
            model: Some("claude-opus-4-6".into()),
            provider: None,
            effort: Some("high".into()),
        },
        FallbackTarget {
            adapter: AdapterKind::Codex,
            model: Some("o3".into()),
            provider: None,
            effort: None,
        },
    ];
    agent.fallback_mode = Some(FallbackMode::Custom);
    let agent = db.save_agent(&agent).unwrap();
    let original_config = agent.adapter_config.clone();

    // Reject empty strings, invalid effort, and overrides on HTTP agents.
    let err_empty = rig
        .engine
        .create_task(
            &company.id,
            zerohead_store::NewTask {
                title: "Bad empty".into(),
                description: String::new(),
                project_id: None,
                status: zerohead_core::TaskStatus::Todo,
                priority: zerohead_core::TaskPriority::Medium,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: zerohead_core::Actor::User,
                blocked_by: Vec::new(),
                kind: zerohead_core::TaskKind::Work,
                workspace_mode: None,
                model_override: Some("   ".into()),
                effort_override: None,
                model_override_set_by: None,
                inherit_default_project: true,
                invoked_skill_path: None,
                invocation: None,
            },
        )
        .unwrap_err();
    assert!(
        err_empty.to_string().contains("cannot be empty"),
        "{err_empty}"
    );

    let err_effort = rig
        .engine
        .create_task(
            &company.id,
            zerohead_store::NewTask {
                title: "Bad effort".into(),
                description: String::new(),
                project_id: None,
                status: zerohead_core::TaskStatus::Todo,
                priority: zerohead_core::TaskPriority::Medium,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: zerohead_core::Actor::User,
                blocked_by: Vec::new(),
                kind: zerohead_core::TaskKind::Work,
                workspace_mode: None,
                model_override: None,
                effort_override: Some("super-duper".into()),
                model_override_set_by: None,
                inherit_default_project: true,
                invoked_skill_path: None,
                invocation: None,
            },
        )
        .unwrap_err();
    assert!(
        err_effort.to_string().contains("unknown effort"),
        "{err_effort}"
    );

    // 1. Effort-only override keeps the agent's default model and sets TaskOverride.
    let effort_only = rig
        .engine
        .create_task(
            &company.id,
            zerohead_store::NewTask {
                title: "Quick triage".into(),
                description: String::new(),
                project_id: None,
                status: zerohead_core::TaskStatus::Todo,
                priority: zerohead_core::TaskPriority::Medium,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: zerohead_core::Actor::User,
                blocked_by: Vec::new(),
                kind: zerohead_core::TaskKind::Work,
                workspace_mode: None,
                model_override: None,
                effort_override: Some("low".into()),
                model_override_set_by: None,
                inherit_default_project: true,
                invoked_skill_path: None,
                invocation: None,
            },
        )
        .unwrap();

    let mut events = rig.engine.subscribe();
    rig.claude.push(ok_events(vec![RunEvent::Usage {
        input_tokens: 100,
        output_tokens: 50,
        cost_e7: Some(10_000),
    }]));

    let now = now_ms();
    rig.engine.tick_at(now).await.unwrap();
    let run1 = next_finished(&mut events).await;
    assert_eq!(run1.status, RunStatus::Succeeded);
    assert_eq!(run1.effective_adapter, Some(AdapterKind::ClaudeCode));
    assert_eq!(run1.effective_model.as_deref(), Some("claude-sonnet-4-5"));
    assert_eq!(run1.effective_effort.as_deref(), Some("low"));
    assert_eq!(run1.model_source, Some(ModelSource::TaskOverride));
    assert_eq!(run1.fallback_index, None);
    let spec1 = rig.claude.specs().pop().unwrap();
    assert_eq!(spec1.config["model"], "claude-sonnet-4-5");
    assert_eq!(spec1.config["effort"], "low");
    // Stored agent config is byte-identical.
    assert_eq!(
        db.get_agent(&agent.id).unwrap().adapter_config,
        original_config
    );
    let _ = db.update_task_with_side_effects(
        &effort_only.id,
        zerohead_store::TaskPatch {
            status: Some(zerohead_core::TaskStatus::Done),
            ..Default::default()
        },
        &zerohead_core::Actor::User,
    );

    // 2. Model-only override preserves agent's default effort ("medium"), cools down only the
    // overridden model on 429, and fallback skips the matching claude-opus-4-6 entry to reach Codex(o3).
    let _model_task = rig
        .engine
        .create_task(
            &company.id,
            zerohead_store::NewTask {
                title: "Deep design".into(),
                description: String::new(),
                project_id: None,
                status: zerohead_core::TaskStatus::Todo,
                priority: zerohead_core::TaskPriority::Medium,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: zerohead_core::Actor::User,
                blocked_by: Vec::new(),
                kind: zerohead_core::TaskKind::Work,
                workspace_mode: None,
                model_override: Some("claude-opus-4-6".into()),
                effort_override: None,
                model_override_set_by: None,
                inherit_default_project: true,
                invoked_skill_path: None,
                invocation: None,
            },
        )
        .unwrap();

    rig.claude
        .push(fail_events(vec![], "HTTP 429 Too Many Requests"));
    rig.codex.push(ok_events(vec![]));

    rig.engine.tick_at(now + 1_000).await.unwrap();
    let run2 = next_finished(&mut events).await;
    assert_eq!(run2.status, RunStatus::Failed);
    assert_eq!(run2.effective_model.as_deref(), Some("claude-opus-4-6"));
    assert_eq!(run2.effective_effort.as_deref(), Some("medium"));
    assert_eq!(run2.model_source, Some(ModelSource::TaskOverride));

    // Cooldown must isolate claude-opus-4-6, NOT claude-sonnet-4-5.
    let cooldowns = rig.store.list_adapter_cooldowns(now + 1_100).unwrap();
    assert_eq!(cooldowns.len(), 1);
    assert_eq!(cooldowns[0].model_key, "claude-opus-4-6");

    // Next tick skips fallback #1 (claude-opus-4-6, already tried / same as override) and runs #2 Codex(o3).
    rig.engine.tick_at(now + 1_200).await.unwrap();
    let run3 = next_finished(&mut events).await;
    assert_eq!(run3.status, RunStatus::Succeeded);
    assert_eq!(run3.effective_adapter, Some(AdapterKind::Codex));
    assert_eq!(run3.effective_model.as_deref(), Some("o3"));
    assert_eq!(run3.fallback_index, Some(2));
    assert_eq!(run3.model_source, Some(ModelSource::Fallback));
    assert_eq!(
        db.get_agent(&agent.id).unwrap().adapter_config,
        original_config
    );
}
