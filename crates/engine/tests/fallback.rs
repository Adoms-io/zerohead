//! Integration tests for Plan 32: automatic fallback models on quota, sign-out, or overload.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use tokio::sync::broadcast;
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
}

impl Rig {
    fn new(require_connected_harness: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(dir.path()).unwrap());
        let claude = Scripted::new(AdapterKind::ClaudeCode);
        let codex = Scripted::new(AdapterKind::Codex);
        let pi = Scripted::new(AdapterKind::Pi);
        let (c, x, p) = (claude.clone(), codex.clone(), pi.clone());
        let config = EngineConfig {
            require_connected_harness,
            adapters: Arc::new(move |kind| match kind {
                AdapterKind::ClaudeCode => Ok(c.clone()),
                AdapterKind::Codex => Ok(x.clone()),
                AdapterKind::Pi => Ok(p.clone()),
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
    assert_eq!(run2.effective_adapter, None);
    assert_eq!(run2.fallback_reason, None);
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
