//! Terminal user interface for zerohead (`plan/09-terminal-ui.md`).

pub mod actions;
pub mod activity;
pub mod auth;
pub mod browse;
pub mod client;
pub mod confirm;
pub mod connectors;
pub mod connectors_ui;
pub mod follow;
pub mod follow_ui;
pub mod keys;
pub mod memory;
pub mod memory_ui;
pub mod screens;
pub mod spending;
pub mod spending_ui;
pub mod state;
pub mod tasks_model;
pub mod team;
pub mod team_ui;
pub mod theme;
pub mod ui;
pub mod what_happened;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crossterm::event::{Event as CrosstermEvent, EventStream, KeyEventKind};
use futures_util::StreamExt;
use thiserror::Error;
use tokio::sync::mpsc;
use zerohead_core::harness::HarnessInfo;
use zerohead_core::{Event, RpcError, RunId, RunLogEntry, now_ms};

use crate::client::{RpcClient, ServerMessage, SocketFlags};
use crate::state::{
    ActionPostEffect, ActionResult, AppState, CompanyData, ConnectionStatus, EventSideEffect,
    KeyAction, RefreshIntent, refresh_intent,
};
use crate::theme::ColorMode;

#[derive(Debug, Error)]
pub enum TuiError {
    #[error(
        "cannot reach the zerohead server at http://{addr}. Make sure `zerohead serve` is running."
    )]
    ServerUnreachable { addr: SocketAddr },
    #[error(
        "no zerohead data found in {path}. Start `zerohead serve` with this data directory first."
    )]
    NoDataDirectory { path: PathBuf },
    #[error("could not pair this terminal with http://{addr}: {message}")]
    PairingFailed { addr: SocketAddr, message: String },
    #[error("RPC error ({method}): {error}")]
    Rpc { method: String, error: RpcError },
    #[error("connection closed")]
    ConnectionClosed,
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("store error: {0}")]
    Store(#[from] zerohead_store::StoreError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Target server for the terminal UI. Room is left here for remote computers later.
#[derive(Debug, Clone)]
pub enum Target {
    Local { home: PathBuf, addr: SocketAddr },
}

#[derive(Debug, Clone)]
pub struct TuiOptions {
    pub target: Target,
    pub reduce_motion: bool,
}

/// Connects to the local server, enters the alternate screen and runs until the user quits.
pub async fn run(options: TuiOptions) -> Result<(), TuiError> {
    let Target::Local { home, addr } = options.target;

    // Sign in before taking over the terminal so connection/pairing errors print cleanly.
    let (client, login, server_rx, flags) = RpcClient::connect_local(&home, addr).await?;
    let api_level = login.server.as_ref().map(|s| s.api_level).unwrap_or(0);

    let companies = client.load_companies().await?;
    let harnesses = client.load_harnesses(api_level).await?;

    let mut app = AppState {
        device_name: Some(login.device.name),
        server_info: login.server,
        connection: ConnectionStatus::Connected,
        companies,
        harnesses,
        reduce_motion: options.reduce_motion
            || std::env::var("ZEROHEAD_NO_MOTION")
                .ok()
                .is_some_and(|v| !v.is_empty() && v != "0"),
        local_zone: jiff::tz::TimeZone::system(),
        api_level,
        ..AppState::default()
    };

    if let Some(first) = app.companies.first().cloned() {
        app.active_company_id = Some(first.id.clone());
        client.subscribe_company(&first.id).await?;
        app.company_data = client
            .load_company_snapshot(&first.id, api_level, app.harnesses.as_deref())
            .await?;
    }

    let mode = ColorMode::detect();
    let mut terminal = ratatui::init();
    let result = event_loop(
        &mut terminal,
        client,
        server_rx,
        flags,
        &mut app,
        api_level,
        mode,
        home,
        addr,
    )
    .await;
    ratatui::restore();
    result
}

enum LoopNote {
    Snapshot {
        generation: u64,
        harnesses: Option<Option<Vec<HarnessInfo>>>,
        data: Option<Box<CompanyData>>,
    },
    RunLog {
        generation: u64,
        run_id: RunId,
        entries: Option<Vec<RunLogEntry>>,
    },
    Reconnect {
        result: Result<(RpcClient, mpsc::Receiver<ServerMessage>, Arc<SocketFlags>), String>,
    },
}

struct RefreshGate {
    inflight: bool,
    pending: bool,
    subscribe: bool,
}

#[allow(clippy::too_many_arguments)]
async fn event_loop(
    terminal: &mut ratatui::DefaultTerminal,
    mut client: RpcClient,
    server_rx: mpsc::Receiver<ServerMessage>,
    mut flags: Arc<SocketFlags>,
    app: &mut AppState,
    api_level: u32,
    mode: ColorMode,
    home: PathBuf,
    addr: SocketAddr,
) -> Result<(), TuiError> {
    let mut input = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let (action_tx, mut action_rx) = mpsc::unbounded_channel::<ActionResult>();
    let (note_tx, mut note_rx) = mpsc::unbounded_channel::<LoopNote>();
    let mut events = Some(server_rx);
    let mut generation: u64 = 0;
    let mut gate = RefreshGate {
        inflight: false,
        pending: false,
        subscribe: false,
    };
    let mut reconnecting = false;
    // One automatic reconnect per drop. A failed attempt leaves Disconnected until `r`.
    let mut auto_used = false;

    loop {
        terminal.draw(|frame| ui::render(frame, app, now_ms(), mode))?;

        tokio::select! {
            _ = tick.tick() => {
                if !app.reduce_motion {
                    app.running_line_tick = app.running_line_tick.wrapping_add(1);
                }
                if flags.overflow.swap(false, Ordering::Relaxed) {
                    request_refresh(
                        &client, app, api_level, generation, false, &note_tx, &mut gate,
                    );
                }
                if flags.closed.swap(false, Ordering::Relaxed) {
                    on_socket_closed(
                        app, &mut reconnecting, &mut auto_used, &home, addr, &note_tx,
                    );
                }
            }
            maybe_note = note_rx.recv() => {
                let Some(note) = maybe_note else { break };
                match note {
                    LoopNote::Snapshot { generation: note_gen, harnesses, data } => {
                        gate.inflight = false;
                        if note_gen == generation {
                            if let Some(harnesses) = harnesses {
                                app.harnesses = harnesses;
                            }
                            if let Some(data) = data {
                                let mut data = *data;
                                let previous = std::mem::take(&mut app.company_data.run_logs);
                                for (run_id, entries) in previous {
                                    crate::state::merge_run_log(
                                        data.run_logs.entry(run_id).or_default(),
                                        entries,
                                    );
                                }
                                if let Some(prev_decided) = app.company_data.decided.take() {
                                    let local: Vec<_> = prev_decided
                                        .into_iter()
                                        .filter(|approval| {
                                            approval.status
                                                != zerohead_core::governance::ApprovalStatus::Pending
                                        })
                                        .collect();
                                    if !local.is_empty() {
                                        data.decided = Some(local);
                                    }
                                }
                                app.company_data = data;
                                for call in app.after_snapshot() {
                                    spawn_browse_call(
                                        &client, call, &action_tx, &note_tx, generation,
                                    );
                                }
                            }
                        }
                        if gate.pending || note_gen != generation {
                            request_refresh(
                                &client, app, api_level, generation, false, &note_tx, &mut gate,
                            );
                        }
                    }
                    LoopNote::RunLog { generation: note_gen, run_id, entries } => {
                        if note_gen == generation
                            && let Some(entries) = entries
                        {
                            let log = app.company_data.run_logs.entry(run_id).or_default();
                            crate::state::merge_run_log(log, entries);
                        }
                    }
                    LoopNote::Reconnect { result } => {
                        reconnecting = false;
                        match result {
                            Ok((new_client, new_events, new_flags)) => {
                                client = new_client;
                                events = Some(new_events);
                                flags = new_flags;
                                app.connection = ConnectionStatus::Connected;
                                auto_used = false;
                                request_refresh(
                                    &client, app, api_level, generation, true, &note_tx, &mut gate,
                                );
                            }
                            Err(message) => {
                                events = None;
                                app.connection = ConnectionStatus::Disconnected(message);
                            }
                        }
                    }
                }
            }
            maybe_action = action_rx.recv() => {
                if let Some(result) = maybe_action {
                    match app.apply_action_result(result) {
                        ActionPostEffect::None => {}
                        ActionPostEffect::SubscribeAndLoad(_) => {
                            generation = generation.wrapping_add(1);
                            request_refresh(
                                &client, app, api_level, generation, true, &note_tx, &mut gate,
                            );
                        }
                        ActionPostEffect::RefreshCompanySummary => {
                            request_refresh(
                                &client, app, api_level, generation, false, &note_tx, &mut gate,
                            );
                        }
                        ActionPostEffect::Calls(calls) => {
                            for call in calls {
                                spawn_browse_call(&client, call, &action_tx, &note_tx, generation);
                            }
                        }
                        ActionPostEffect::RefreshAndCalls(calls) => {
                            request_refresh(
                                &client, app, api_level, generation, false, &note_tx, &mut gate,
                            );
                            for call in calls {
                                spawn_browse_call(&client, call, &action_tx, &note_tx, generation);
                            }
                        }
                    }
                }
            }
            maybe_event = input.next() => {
                let Some(Ok(event)) = maybe_event else {
                    break;
                };
                if let CrosstermEvent::Key(key) = event
                    && key.kind == KeyEventKind::Press
                {
                    match app.handle_key(key) {
                        KeyAction::Quit => break,
                        KeyAction::None => {}
                        KeyAction::Refresh => match refresh_intent(&app.connection) {
                            RefreshIntent::Reload => request_refresh(
                                &client, app, api_level, generation, false, &note_tx, &mut gate,
                            ),
                            RefreshIntent::Reconnect => begin_reconnect(
                                app, &mut reconnecting, &home, addr, &note_tx,
                            ),
                            RefreshIntent::Wait => {}
                        },
                        KeyAction::SwitchCompany(next_id) => {
                            generation = generation.wrapping_add(1);
                            if let Some(prev_id) = app.active_company_id.clone() {
                                let old = client.clone();
                                tokio::spawn(async move {
                                    let _ = old.unsubscribe_company(&prev_id).await;
                                });
                            }
                            app.active_company_id = Some(next_id);
                            app.company_data = CompanyData::default();
                            app.browse = crate::browse::Browse::default();
                            app.follow = crate::follow::Follow::default();
                            app.team = crate::team::Team::default();
                            app.memory = crate::memory::Memory::default();
                            app.spending = crate::spending::Spending::default();
                            app.connectors = crate::connectors::Connectors::default();
                            app.activity = crate::activity::ActivityState::default();
                            app.scroll = 0;
                            app.selected_need = 0;
                            app.show_all_needs = false;
                            app.status_notice = None;
                            request_refresh(
                                &client, app, api_level, generation, true, &note_tx, &mut gate,
                            );
                        }
                        KeyAction::CreateCompany(params) => {
                            let c = client.clone();
                            let tx = action_tx.clone();
                            tokio::spawn(async move {
                                let res = c.create_company(&params).await.map_err(format_tui_error);
                                let _ = tx.send(ActionResult::CreateCompany(res));
                            });
                        }
                        KeyAction::DecideApproval(params) => {
                            let c = client.clone();
                            let tx = action_tx.clone();
                            tokio::spawn(async move {
                                let res = c
                                    .decide_approval(&params)
                                    .await
                                    .map_err(rpc_code_and_message);
                                let _ = tx.send(ActionResult::DecideApproval(res));
                            });
                        }
                        KeyAction::AcknowledgeFault(params) => {
                            let c = client.clone();
                            let tx = action_tx.clone();
                            tokio::spawn(async move {
                                let res = c
                                    .acknowledge_spend_fault(&params)
                                    .await
                                    .map_err(rpc_code_and_message);
                                let _ = tx.send(ActionResult::AcknowledgeFault(res));
                            });
                        }
                        KeyAction::SetBudget(params) => {
                            let c = client.clone();
                            let tx = action_tx.clone();
                            tokio::spawn(async move {
                                let res = c.set_budget(&params).await.map_err(format_tui_error);
                                let _ = tx.send(ActionResult::SetBudget(res));
                            });
                        }
                        KeyAction::CreateTask(params) => {
                            let c = client.clone();
                            let tx = action_tx.clone();
                            tokio::spawn(async move {
                                let res = c.create_task(&params).await.map_err(format_tui_error);
                                let _ = tx.send(ActionResult::CreateTask(res));
                            });
                        }
                        KeyAction::Calls(calls) => {
                            for call in calls {
                                spawn_browse_call(&client, call, &action_tx, &note_tx, generation);
                            }
                        }
                        KeyAction::ReloadWith(calls) => {
                            match refresh_intent(&app.connection) {
                                RefreshIntent::Reload => {
                                    request_refresh(
                                        &client, app, api_level, generation, false, &note_tx,
                                        &mut gate,
                                    );
                                    for call in calls {
                                        spawn_browse_call(
                                            &client, call, &action_tx, &note_tx, generation,
                                        );
                                    }
                                }
                                RefreshIntent::Reconnect => begin_reconnect(
                                    app, &mut reconnecting, &home, addr, &note_tx,
                                ),
                                RefreshIntent::Wait => {}
                            }
                        }
                    }
                }
            }
            maybe_msg = async {
                match events.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                match maybe_msg {
                    Some(ServerMessage::Event(frame)) => {
                        let effect = app.apply_event(&frame);
                        match effect {
                            EventSideEffect::None => {}
                            EventSideEffect::LoadRunLog => {
                                if let Event::RunStarted { ref run } = frame.event
                                    && let Some(company_id) = app.active_company_id.clone()
                                {
                                    let run_id = run.id.clone();
                                    let loader = client.clone();
                                    let tx = note_tx.clone();
                                    let note_gen = generation;
                                    tokio::spawn(async move {
                                        let entries = loader.load_run_log(&company_id, &run_id).await.ok();
                                        let _ = tx.send(LoopNote::RunLog {
                                            generation: note_gen,
                                            run_id,
                                            entries,
                                        });
                                    });
                                }
                            }
                            EventSideEffect::RefreshCompanySummary => {
                                request_refresh(
                                    &client, app, api_level, generation, false, &note_tx, &mut gate,
                                );
                            }
                        }
                    }
                    Some(ServerMessage::InstallEvent(frame)) => app.apply_install_event(&frame),
                    Some(ServerMessage::Closed) | None => {
                        events = None;
                        on_socket_closed(
                            app, &mut reconnecting, &mut auto_used, &home, addr, &note_tx,
                        );
                    }
                }
            }
        }
    }

    Ok(())
}

fn on_socket_closed(
    app: &mut AppState,
    reconnecting: &mut bool,
    auto_used: &mut bool,
    home: &std::path::Path,
    addr: SocketAddr,
    note_tx: &mpsc::UnboundedSender<LoopNote>,
) {
    if *reconnecting || matches!(app.connection, ConnectionStatus::Disconnected(_)) {
        return;
    }
    if *auto_used {
        app.connection = ConnectionStatus::Disconnected("the server closed the connection".into());
        return;
    }
    *auto_used = true;
    begin_reconnect(app, reconnecting, home, addr, note_tx);
}

fn begin_reconnect(
    app: &mut AppState,
    reconnecting: &mut bool,
    home: &std::path::Path,
    addr: SocketAddr,
    note_tx: &mpsc::UnboundedSender<LoopNote>,
) {
    if *reconnecting {
        return;
    }
    *reconnecting = true;
    app.connection = ConnectionStatus::Reconnecting;
    let home = home.to_path_buf();
    let tx = note_tx.clone();
    tokio::spawn(async move {
        let result = match RpcClient::connect_local(&home, addr).await {
            Ok((client, _login, events, flags)) => Ok((client, events, flags)),
            Err(error) => Err(format_tui_error(error)),
        };
        let _ = tx.send(LoopNote::Reconnect { result });
    });
}

/// One company snapshot in flight. A newer request waits and runs when this one finishes,
/// and a result from an older generation is dropped.
fn request_refresh(
    client: &RpcClient,
    app: &AppState,
    api_level: u32,
    generation: u64,
    subscribe: bool,
    note_tx: &mpsc::UnboundedSender<LoopNote>,
    gate: &mut RefreshGate,
) {
    if subscribe {
        gate.subscribe = true;
    }
    if !matches!(app.connection, ConnectionStatus::Connected) {
        gate.pending = true;
        return;
    }
    let Some(company_id) = app.active_company_id.clone() else {
        gate.pending = false;
        gate.subscribe = false;
        return;
    };
    if gate.inflight {
        gate.pending = true;
        return;
    }
    gate.inflight = true;
    gate.pending = false;
    let do_subscribe = gate.subscribe;
    gate.subscribe = false;
    let client = client.clone();
    let tx = note_tx.clone();
    tokio::spawn(async move {
        if do_subscribe {
            let _ = client.subscribe_company(&company_id).await;
        }
        let harnesses = client.load_harnesses(api_level).await.ok();
        let harness_ref = harnesses.as_ref().and_then(|list| list.as_deref());
        let data = client
            .load_company_snapshot(&company_id, api_level, harness_ref)
            .await
            .ok();
        let _ = tx.send(LoopNote::Snapshot {
            generation,
            harnesses,
            data: data.map(Box::new),
        });
    });
}

fn spawn_browse_call(
    client: &crate::client::RpcClient,
    call: crate::browse::Call,
    action_tx: &mpsc::UnboundedSender<ActionResult>,
    note_tx: &mpsc::UnboundedSender<LoopNote>,
    generation: u64,
) {
    use crate::browse::Call;
    match call {
        Call::Spending { company_id, call } => {
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = crate::spending::execute(&c, call).await;
                let _ = tx.send(ActionResult::Spending { company_id, result });
            });
        }
        Call::Connectors { company_id, call } => {
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = crate::connectors::execute(&c, call).await;
                let _ = tx.send(ActionResult::Connectors { company_id, result });
            });
        }
        Call::Activity { company_id, call } => {
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = crate::activity::execute(&c, call).await;
                let _ = tx.send(ActionResult::Activity { company_id, result });
            });
        }
        Call::LoadRunLog { company_id, run_id } => {
            let loader = client.clone();
            let tx = note_tx.clone();
            tokio::spawn(async move {
                let entries = loader.load_run_log(&company_id, &run_id).await.ok();
                let _ = tx.send(LoopNote::RunLog {
                    generation,
                    run_id,
                    entries,
                });
            });
        }
        Call::Comment(params) => {
            let company_id = params.company_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.comment_task(&params).await.map_err(format_tui_error);
                let _ = tx.send(ActionResult::Comment { company_id, result });
            });
        }
        Call::UpdateTask(params) => {
            let company_id = params.company_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.update_task(&params).await.map_err(format_tui_error);
                let _ = tx.send(ActionResult::UpdateTask { company_id, result });
            });
        }
        Call::RunNow(params) => {
            let company_id = params.company_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.run_now(&params).await.map_err(run_now_error);
                let _ = tx.send(ActionResult::RunNow { company_id, result });
            });
        }
        Call::MarkSeen(params) => {
            let company_id = params.company_id.clone();
            let run_id = params.run_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.mark_seen(&params).await.map_err(rpc_code_and_message);
                let _ = tx.send(ActionResult::MarkSeen {
                    company_id,
                    run_id,
                    result,
                });
            });
        }
        Call::LoadComments(params) => {
            let company_id = params.company_id.clone();
            let task_id = params.task_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.load_comments(&params).await.map_err(|_| ());
                let _ = tx.send(ActionResult::Comments {
                    company_id,
                    task_id,
                    result,
                });
            });
        }
        Call::Cancel(params) => {
            let company_id = params.company_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.cancel_run(&params).await.map_err(format_tui_error);
                let _ = tx.send(ActionResult::CancelRun { company_id, result });
            });
        }
        Call::LoadApprovals(params) => {
            let company_id = params.company_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.load_approvals(&params).await.map_err(|_| ());
                let _ = tx.send(ActionResult::Approvals { company_id, result });
            });
        }
        Call::CreateAgent(params) => {
            let company_id = params.company_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.create_agent(&params).await.map_err(format_tui_error);
                let _ = tx.send(ActionResult::CreateAgent { company_id, result });
            });
        }
        Call::UpdateAgent(params) => {
            let company_id = params.company_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.update_agent(&params).await.map_err(format_tui_error);
                let _ = tx.send(ActionResult::UpdateAgent { company_id, result });
            });
        }
        Call::CreateProject(params) => {
            let company_id = params.company_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.create_project(&params).await.map_err(format_tui_error);
                let _ = tx.send(ActionResult::CreateProject { company_id, result });
            });
        }
        Call::UpdateProject(params) => {
            let company_id = params.company_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.update_project(&params).await.map_err(format_tui_error);
                let _ = tx.send(ActionResult::UpdateProject { company_id, result });
            });
        }
        Call::ReadMemoryPage(params) => {
            let company_id = params.company_id.clone();
            let path = params.path.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c
                    .read_memory_page(&params)
                    .await
                    .map_err(rpc_code_and_message);
                let _ = tx.send(ActionResult::MemoryPageRead {
                    company_id,
                    path,
                    result,
                });
            });
        }
        Call::WriteMemoryPage(params) => {
            let company_id = params.company_id.clone();
            let path = params.path.clone();
            let creating = params.base_revision.as_deref() == Some("absent");
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c
                    .write_memory_page(&params)
                    .await
                    .map_err(rpc_code_and_message);
                let _ = tx.send(ActionResult::MemoryPageWritten {
                    company_id,
                    path,
                    creating,
                    result,
                });
            });
        }
        Call::DeleteMemoryPage(params) => {
            let company_id = params.company_id.clone();
            let path = params.path.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c
                    .delete_memory_page(&params)
                    .await
                    .map_err(rpc_code_and_message);
                let _ = tx.send(ActionResult::MemoryPageDeleted {
                    company_id,
                    path,
                    result,
                });
            });
        }
        Call::SearchMemory(params) => {
            let company_id = params.company_id.clone();
            let query = params.query.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.search_memory(&params).await.map_err(format_tui_error);
                let _ = tx.send(ActionResult::MemorySearchResults {
                    company_id,
                    query,
                    result,
                });
            });
        }
        Call::LoadMemoryChanges(params) => {
            let company_id = params.company_id.clone();
            let append = params.before.is_some();
            let path = params.path.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c
                    .load_memory_changes(&params)
                    .await
                    .map_err(format_tui_error);
                let _ = tx.send(ActionResult::MemoryChangesLoaded {
                    company_id,
                    append,
                    path,
                    result,
                });
            });
        }
        Call::LoadMemoryDiff(params) => {
            let company_id = params.company_id.clone();
            let change_id = params.change_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.load_memory_diff(&params).await.map_err(format_tui_error);
                let _ = tx.send(ActionResult::MemoryDiffLoaded {
                    company_id,
                    change_id,
                    result,
                });
            });
        }
        Call::UndoMemoryChange(params) => {
            let company_id = params.company_id.clone();
            let change_id = params.change_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c
                    .undo_memory_change(&params)
                    .await
                    .map_err(rpc_code_and_message);
                let _ = tx.send(ActionResult::MemoryChangeUndone {
                    company_id,
                    change_id,
                    result,
                });
            });
        }
        Call::ApproveMemoryProposal(params) => {
            let company_id = params.company_id.clone();
            let proposal_id = params.proposal_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c
                    .approve_memory_proposal(&params)
                    .await
                    .map_err(rpc_code_and_message);
                let _ = tx.send(ActionResult::MemoryProposalApproved {
                    company_id,
                    proposal_id,
                    result,
                });
            });
        }
        Call::RejectMemoryProposal(params) => {
            let company_id = params.company_id.clone();
            let proposal_id = params.proposal_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c
                    .reject_memory_proposal(&params)
                    .await
                    .map_err(format_tui_error);
                let _ = tx.send(ActionResult::MemoryProposalRejected {
                    company_id,
                    proposal_id,
                    result,
                });
            });
        }
    }
}

fn run_now_error(err: TuiError) -> String {
    if let TuiError::Rpc { error, .. } = &err
        && let Some(message) =
            crate::state::run_now_error_message(error.code, &error.message, now_ms())
    {
        return message;
    }
    format_tui_error(err)
}

pub(crate) fn format_tui_error(err: TuiError) -> String {
    match err {
        TuiError::Rpc { error, .. } => error.message,
        other => other.to_string(),
    }
}

pub(crate) fn rpc_code_and_message(err: TuiError) -> (Option<zerohead_core::ErrorCode>, String) {
    match err {
        TuiError::Rpc { error, .. } => (Some(error.code), error.message),
        other => (None, other.to_string()),
    }
}
