//! Terminal user interface for zerohead (`plan/09-terminal-ui.md`).

pub mod actions;
pub mod activity;
pub mod assistants;
pub mod attachments;
pub mod auth;
pub mod browse;
pub mod client;
pub mod composio;
pub mod composio_app;
pub mod composio_ui;
pub mod computers;
pub mod confirm;
pub mod connectors;
pub mod connectors_ui;
pub mod fallback;
pub mod follow;
pub mod follow_ui;
pub mod inbox;
pub mod keys;
pub mod memory;
pub mod memory_ui;
pub mod models;
pub mod openrouter;
pub mod problems;
pub mod screens;
mod session;
pub mod settings;
pub mod settings_ui;
pub mod skills;
pub mod skills_ui;
pub mod slash;
pub mod spending;
pub mod spending_ui;
pub mod standalone_chat;
pub mod state;
pub mod tasks_model;
pub mod team;
pub mod team_ui;
pub mod teams;
pub mod theme;
pub mod triggers;
pub mod ui;
pub mod updates;
pub mod what_happened;
pub mod worktrees;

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
use zerohead_core::{Event, RemoteId, RpcError, RunId, RunLogEntry, now_ms};

use crate::client::{RpcClient, ServerMessage, SocketFlags};
use crate::session::Session;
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
    /// The server closed the socket with this code and reason (a remembered computer that could
    /// not be reached, `plan/08` §4.3).
    #[error("connection closed ({code} {reason})")]
    Closed { code: u16, reason: String },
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
    let opened = match computers::open_computer(&home, addr, None).await {
        Ok(opened) => opened,
        Err(computers::OpenError::Tui(error)) => return Err(error),
        Err(computers::OpenError::Problem(problem)) => {
            return Err(TuiError::Protocol(format!(
                "{}. {}",
                problem.title, problem.message
            )));
        }
    };
    // This computer's own socket, kept for `remotes.*` and `remotes.changed` while another
    // computer is on show (`plan/08` §6.3).
    let (control, _login, control_rx, _control_flags) =
        RpcClient::connect_local(&home, addr).await?;

    let mut base = AppState {
        reduce_motion: options.reduce_motion
            || std::env::var("ZEROHEAD_NO_MOTION")
                .ok()
                .is_some_and(|v| !v.is_empty() && v != "0"),
        local_zone: jiff::tz::TimeZone::system(),
        ..AppState::default()
    };
    base.computers.direct_remote = !computers::is_loopback_addr(addr);
    let mut app = computers::state_for(&base, &opened, None);
    app.computers.local_api_level = opened.api_level;
    app.computers.held = false;
    if opened.api_level >= computers::REMOTES_API_LEVEL
        && let Ok(list) = computers::load_remotes(&control).await
    {
        app.computers.set_list(list.remotes, Some(list.local_name));
    }

    let mode = ColorMode::detect();
    let mut terminal = ratatui::init();
    let result = event_loop(
        &mut terminal,
        opened,
        control,
        control_rx,
        &mut app,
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
        harness_models: Option<Vec<zerohead_core::harness::HarnessModels>>,
        openrouter_models: Option<Box<zerohead_core::harness::OpenRouterModelsResult>>,
        /// `update.status`, read with the snapshot at API level 8, so Home can say when new runs
        /// are held without Settings having been opened.
        update: Option<Box<zerohead_core::update::UpdateStatus>>,
        data: Option<Box<CompanyData>>,
    },
    HarnessModels {
        generation: u64,
        catalogs: Vec<zerohead_core::harness::HarnessModels>,
    },
    OpenRouterModels {
        generation: u64,
        result: zerohead_core::harness::OpenRouterModelsResult,
    },
    RunLog {
        generation: u64,
        run_id: RunId,
        entries: Option<Vec<RunLogEntry>>,
    },
    Reconnect {
        epoch: u64,
        result: Result<(RpcClient, mpsc::Receiver<ServerMessage>, Arc<SocketFlags>), Reconnect>,
    },
    /// A computer opened for a switch (or a retry), read as far as its first screen.
    Opened {
        epoch: u64,
        target: Option<RemoteId>,
        result: Box<Result<computers::Opened, computers::OpenError>>,
    },
    /// This computer's control socket opened again.
    Control {
        result: Result<(RpcClient, mpsc::Receiver<ServerMessage>), String>,
    },
}

/// Why a reconnect failed: in words, or as a problem a remembered computer's close code names.
enum Reconnect {
    Words(String),
    Problem(Box<problems::Problem>),
}

struct RefreshGate {
    inflight: bool,
    pending: bool,
    subscribe: bool,
}

#[allow(clippy::too_many_arguments)]
async fn event_loop(
    terminal: &mut ratatui::DefaultTerminal,
    opened: computers::Opened,
    control: RpcClient,
    control_rx: mpsc::Receiver<ServerMessage>,
    app: &mut AppState,
    mode: ColorMode,
    home: PathBuf,
    addr: SocketAddr,
) -> Result<(), TuiError> {
    let mut input = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut s = Session::new(opened, control, control_rx);

    loop {
        terminal.draw(|frame| ui::render(frame, app, now_ms(), mode))?;

        tokio::select! {
            _ = tick.tick() => {
                if !app.reduce_motion {
                    app.running_line_tick = app.running_line_tick.wrapping_add(1);
                }
                if s.flags.overflow.swap(false, Ordering::Relaxed) {
                    request_refresh(
                        &s.client, app, s.api_level, s.generation, false, &s.note_tx, &mut s.gate,
                    );
                }
                if s.flags.closed.swap(false, Ordering::Relaxed) {
                    on_socket_closed(
                        app, &s.flags, &mut s.reconnecting, &mut s.auto_used, &home, addr, &s.note_tx,
                        s.epoch,
                    );
                }
                if let Some(call) = app.poll_settings(now_ms()) {
                    spawn_browse_call(
                        &s.client, &s.control, call, &s.action_tx, &s.note_tx, s.generation,
                    );
                }
                // This computer's own socket dropped: try again every few seconds.
                if s.control_events.is_none() {
                    s.tick_control(&home, addr);
                }
            }
            maybe_note = s.note_rx.recv() => {
                let Some(note) = maybe_note else { break };
                match note {
                    LoopNote::Snapshot {
                        generation: note_gen,
                        harnesses,
                        harness_models,
                        openrouter_models,
                        update,
                        data,
                    } => {
                        s.gate.inflight = false;
                        if note_gen == s.generation {
                            if let Some(harnesses) = harnesses {
                                app.harnesses = harnesses;
                            }
                            if let Some(catalogs) = harness_models {
                                for catalog in catalogs {
                                    app.model_catalogs.harnesses.insert(catalog.harness, catalog);
                                }
                            }
                            if let Some(result) = openrouter_models {
                                app.model_catalogs.openrouter = Some(*result);
                            }
                            if let Some(update) = update {
                                app.settings.note_update_status(&update);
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
                                        &s.client, &s.control, call, &s.action_tx, &s.note_tx, s.generation,
                                    );
                                }
                            }
                        }
                        if s.gate.pending || note_gen != s.generation {
                            request_refresh(
                                &s.client, app, s.api_level, s.generation, false, &s.note_tx, &mut s.gate,
                            );
                        }
                    }
                    LoopNote::RunLog { generation: note_gen, run_id, entries } => {
                        if note_gen == s.generation
                            && let Some(entries) = entries
                        {
                            let log = app.company_data.run_logs.entry(run_id).or_default();
                            crate::state::merge_run_log(log, entries);
                        }
                    }
                    LoopNote::HarnessModels { generation: note_gen, catalogs } => {
                        if note_gen == s.generation {
                            for catalog in catalogs {
                                app.model_catalogs.harnesses.insert(catalog.harness, catalog);
                            }
                        }
                    }
                    LoopNote::OpenRouterModels { generation: note_gen, result } => {
                        if note_gen == s.generation {
                            app.model_catalogs.openrouter = Some(result);
                        }
                    }
                    LoopNote::Reconnect { epoch: note_epoch, result } => {
                        s.on_reconnect(app, note_epoch, result);
                    }
                    LoopNote::Opened { epoch: note_epoch, target, result } => {
                        s.on_opened(app, note_epoch, target, *result);
                    }
                    LoopNote::Control { result } => s.on_control(app, result),
                }
            }
            maybe_action = s.action_rx.recv() => {
                if let Some(result) = maybe_action {
                    match app.apply_action_result(result) {
                        ActionPostEffect::None => {}
                        ActionPostEffect::SubscribeAndLoad(_) => {
                            s.generation = s.generation.wrapping_add(1);
                            request_refresh(
                                &s.client, app, s.api_level, s.generation, true, &s.note_tx, &mut s.gate,
                            );
                        }
                        ActionPostEffect::RefreshCompanySummary => {
                            request_refresh(
                                &s.client, app, s.api_level, s.generation, false, &s.note_tx, &mut s.gate,
                            );
                        }
                        ActionPostEffect::Calls(calls) => {
                            for call in calls {
                                spawn_browse_call(
                                    &s.client, &s.control, call, &s.action_tx, &s.note_tx, s.generation,
                                );
                            }
                        }
                        ActionPostEffect::RefreshAndCalls(calls) => {
                            request_refresh(
                                &s.client, app, s.api_level, s.generation, false, &s.note_tx, &mut s.gate,
                            );
                            for call in calls {
                                spawn_browse_call(
                                    &s.client, &s.control, call, &s.action_tx, &s.note_tx, s.generation,
                                );
                            }
                        }
                        ActionPostEffect::SwitchComputer(target) => s.switch(app, target, &home, addr),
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
                        KeyAction::SwitchComputer(target) => {
                            if target != app.computers.active || app.computers.blocked() {
                                s.switch(app, target, &home, addr);
                            }
                        }
                        KeyAction::Refresh => match refresh_intent(&app.connection) {
                            RefreshIntent::Reload => request_refresh(
                                &s.client, app, s.api_level, s.generation, false, &s.note_tx, &mut s.gate,
                            ),
                            RefreshIntent::Reconnect => begin_reconnect(
                                app, &mut s.reconnecting, &home, addr, &s.note_tx, s.epoch,
                            ),
                            RefreshIntent::Wait => {}
                        },
                        KeyAction::SwitchCompany(next_id) => {
                            s.generation = s.generation.wrapping_add(1);
                            if let Some(prev_id) = app.active_company_id.clone() {
                                let old = s.client.clone();
                                tokio::spawn(async move {
                                    let _ = old.unsubscribe_company(&prev_id).await;
                                });
                            }
                            app.active_company_id = Some(next_id);
                            app.sync_export_company();
                            app.company_data = CompanyData::default();
                            app.browse = crate::browse::Browse::default();
                            app.follow = crate::follow::Follow::default();
                            app.team = crate::team::Team::default();
                            app.memory = crate::memory::Memory::default();
                            app.spending = crate::spending::Spending::default();
                            app.connectors = crate::connectors::Connectors::default();
                            app.activity = crate::activity::ActivityState::default();
                            app.inbox = crate::inbox::InboxState::default();
                            app.assistants = crate::assistants::AssistantsState::default();
                            app.skills.reset_company();
                            app.slash.invalidate();
                            app.scroll = 0;
                            app.selected_need = 0;
                            app.show_all_needs = false;
                            app.status_notice = None;
                            request_refresh(
                                &s.client, app, s.api_level, s.generation, true, &s.note_tx, &mut s.gate,
                            );
                        }
                        KeyAction::CreateCompany(params) => {
                            let c = s.client.clone();
                            let tx = s.action_tx.clone();
                            tokio::spawn(async move {
                                let res = c.create_company(&params).await.map_err(format_tui_error);
                                let _ = tx.send(ActionResult::CreateCompany(res));
                            });
                        }
                        KeyAction::ImportCompany(params) => {
                            let c = s.client.clone();
                            let tx = s.action_tx.clone();
                            tokio::spawn(async move {
                                let res = c.import_company(&params).await.map_err(format_tui_error);
                                let _ = tx.send(ActionResult::ImportCompany(res));
                            });
                        }
                        KeyAction::DecideApproval(params) => {
                            let c = s.client.clone();
                            let tx = s.action_tx.clone();
                            tokio::spawn(async move {
                                let res = c
                                    .decide_approval(&params)
                                    .await
                                    .map_err(rpc_code_and_message);
                                let _ = tx.send(ActionResult::DecideApproval(Box::new(res)));
                            });
                        }
                        KeyAction::AcknowledgeFault(params) => {
                            let c = s.client.clone();
                            let tx = s.action_tx.clone();
                            tokio::spawn(async move {
                                let res = c
                                    .acknowledge_spend_fault(&params)
                                    .await
                                    .map_err(rpc_code_and_message);
                                let _ = tx.send(ActionResult::AcknowledgeFault(res));
                            });
                        }
                        KeyAction::SetBudget(params) => {
                            let c = s.client.clone();
                            let tx = s.action_tx.clone();
                            tokio::spawn(async move {
                                let res = c.set_budget(&params).await.map_err(format_tui_error);
                                let _ = tx.send(ActionResult::SetBudget(res));
                            });
                        }
                        KeyAction::CreateTask(params) => {
                            let c = s.client.clone();
                            let tx = s.action_tx.clone();
                            tokio::spawn(async move {
                                let res = c.create_task(&params).await.map_err(format_tui_error);
                                let _ = tx.send(ActionResult::CreateTask(res));
                            });
                        }
                        KeyAction::Calls(calls) => {
                            for call in calls {
                                spawn_browse_call(
                                    &s.client, &s.control, call, &s.action_tx, &s.note_tx, s.generation,
                                );
                            }
                        }
                        KeyAction::ReloadWith(calls) => {
                            match refresh_intent(&app.connection) {
                                RefreshIntent::Reload => {
                                    request_refresh(
                                        &s.client, app, s.api_level, s.generation, false, &s.note_tx,
                                        &mut s.gate,
                                    );
                                    for call in calls {
                                        spawn_browse_call(
                                            &s.client, &s.control, call, &s.action_tx, &s.note_tx,
                                            s.generation,
                                        );
                                    }
                                }
                                RefreshIntent::Reconnect => begin_reconnect(
                                    app, &mut s.reconnecting, &home, addr, &s.note_tx, s.epoch,
                                ),
                                RefreshIntent::Wait => {}
                            }
                        }
                    }
                }
            }
            maybe_control = session::next_message(&mut s.control_events) => {
                match maybe_control {
                    Some(ServerMessage::InstallEvent(frame)) => {
                        if app.apply_control_event(&frame) {
                            s.switch(app, None, &home, addr);
                        }
                    }
                    Some(ServerMessage::Event(_)) => {}
                    Some(ServerMessage::Closed) | None => s.control_closed(),
                }
            }
            maybe_msg = session::next_message(&mut s.events) => {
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
                                    let loader = s.client.clone();
                                    let tx = s.note_tx.clone();
                                    let note_gen = s.generation;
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
                            EventSideEffect::LoadTaskAttachments {
                                company_id,
                                task_id,
                            } => {
                                spawn_browse_call(
                                    &s.client,
                                    &s.control,
                                    browse::Call::LoadAttachments(
                                        zerohead_core::AttachmentsListParams {
                                            company_id,
                                            task_id,
                                            run_id: None,
                                        },
                                    ),
                                    &s.action_tx,
                                    &s.note_tx,
                                    s.generation,
                                );
                            }
                            EventSideEffect::RefreshCompanySummary => {
                                request_refresh(
                                    &s.client, app, s.api_level, s.generation, false, &s.note_tx, &mut s.gate,
                                );
                            }
                            EventSideEffect::RefreshHarnessModels(harness) => {
                                let loader = s.client.clone();
                                let tx = s.note_tx.clone();
                                let note_gen = s.generation;
                                let api_level = s.api_level;
                                tokio::spawn(async move {
                                    if let Ok(Some(catalogs)) =
                                        loader.load_harness_models(api_level, Some(harness), false).await
                                    {
                                        let _ = tx.send(LoopNote::HarnessModels {
                                            generation: note_gen,
                                            catalogs,
                                        });
                                    }
                                });
                            }
                            EventSideEffect::RefreshOpenRouterModels => {
                                let loader = s.client.clone();
                                let tx = s.note_tx.clone();
                                let note_gen = s.generation;
                                let api_level = s.api_level;
                                tokio::spawn(async move {
                                    if let Ok(Some(result)) =
                                        loader.load_openrouter_models(api_level, false).await
                                    {
                                        let _ = tx.send(LoopNote::OpenRouterModels {
                                            generation: note_gen,
                                            result,
                                        });
                                    }
                                });
                            }
                            EventSideEffect::Calls(calls) => {
                                for call in calls {
                                    spawn_browse_call(
                                        &s.client,
                                        &s.control,
                                        call,
                                        &s.action_tx,
                                        &s.note_tx,
                                        s.generation,
                                    );
                                }
                            }
                            EventSideEffect::RefreshCompanyAndCalls(calls) => {
                                request_refresh(
                                    &s.client, app, s.api_level, s.generation, false, &s.note_tx,
                                    &mut s.gate,
                                );
                                for call in calls {
                                    spawn_browse_call(
                                        &s.client,
                                        &s.control,
                                        call,
                                        &s.action_tx,
                                        &s.note_tx,
                                        s.generation,
                                    );
                                }
                            }
                        }
                    }
                    Some(ServerMessage::InstallEvent(frame)) => {
                        for call in app.apply_install_event(&frame) {
                            spawn_browse_call(
                                &s.client, &s.control, call, &s.action_tx, &s.note_tx, s.generation,
                            );
                        }
                    }
                    Some(ServerMessage::Closed) | None => {
                        s.events = None;
                        on_socket_closed(
                            app, &s.flags, &mut s.reconnecting, &mut s.auto_used, &home, addr, &s.note_tx,
                            s.epoch,
                        );
                    }
                }
            }
        }
    }

    s.client.close();
    s.control.close();
    Ok(())
}

/// The name a computer is shown under while it opens.
fn computer_name(app: &AppState, target: Option<&RemoteId>) -> String {
    match target {
        None => "This computer".into(),
        Some(id) => app
            .computers
            .remotes
            .iter()
            .find(|remote| &remote.id == id)
            .map_or_else(|| "that computer".into(), |remote| remote.name.clone()),
    }
}

/// What a problem view names: the computer, and the device ID `zerohead connect allow` needs.
fn remote_facts(app: &AppState, target: Option<&RemoteId>) -> (String, Option<String>) {
    let name = computer_name(app, target);
    let device = target.and_then(|id| {
        app.computers
            .remotes
            .iter()
            .find(|remote| &remote.id == id)
            .map(|remote| remote.device_id.clone())
    });
    (name, device)
}

#[allow(clippy::too_many_arguments)]
fn on_socket_closed(
    app: &mut AppState,
    flags: &SocketFlags,
    reconnecting: &mut bool,
    auto_used: &mut bool,
    home: &std::path::Path,
    addr: SocketAddr,
    note_tx: &mpsc::UnboundedSender<LoopNote>,
    epoch: u64,
) {
    if app.computers.blocked() {
        return;
    }
    // A remembered computer says why in the close frame: show that, and let the owner choose.
    if app.computers.is_remote() {
        let problem = match flags.take_close() {
            Some((code, reason)) => problems::classify_close(Some(code), &reason),
            None => problems::classify_close(None, ""),
        };
        app.show_computer_problem(problem);
        return;
    }
    if *reconnecting || matches!(app.connection, ConnectionStatus::Disconnected(_)) {
        return;
    }
    // The computer is swapping its program in: it is down for a few seconds on purpose. Say so,
    // and let `r` reconnect, as for any closed socket.
    if app.update_restarting() {
        app.connection = ConnectionStatus::Disconnected(updates::RESTARTING.into());
        return;
    }
    if *auto_used {
        app.connection = ConnectionStatus::Disconnected("the server closed the connection".into());
        return;
    }
    *auto_used = true;
    begin_reconnect(app, reconnecting, home, addr, note_tx, epoch);
}

fn begin_reconnect(
    app: &mut AppState,
    reconnecting: &mut bool,
    home: &std::path::Path,
    addr: SocketAddr,
    note_tx: &mpsc::UnboundedSender<LoopNote>,
    epoch: u64,
) {
    if *reconnecting {
        return;
    }
    *reconnecting = true;
    app.connection = ConnectionStatus::Reconnecting;
    let home = home.to_path_buf();
    let target = app.computers.active.clone();
    let tx = note_tx.clone();
    tokio::spawn(async move {
        let result = match target {
            None => RpcClient::connect_local(&home, addr)
                .await
                .map(|(client, _login, events, flags)| (client, events, flags))
                .map_err(|error| Reconnect::Words(format_tui_error(error))),
            Some(id) => reconnect_bound(&home, addr, id).await,
        };
        let _ = tx.send(LoopNote::Reconnect { epoch, result });
    });
}

async fn reconnect_bound(
    home: &std::path::Path,
    addr: SocketAddr,
    id: RemoteId,
) -> Result<(RpcClient, mpsc::Receiver<ServerMessage>, Arc<SocketFlags>), Reconnect> {
    let token = match auth::load_device(home) {
        Ok(Some(device)) => device.token,
        Ok(None) => return Err(Reconnect::Words("this terminal is not signed in".into())),
        Err(error) => return Err(Reconnect::Words(format_tui_error(error))),
    };
    match RpcClient::connect_bound(addr, &token, Some(id)).await {
        Ok((client, _login, events, flags)) => Ok((client, events, flags)),
        Err(TuiError::Closed { code, reason }) => Err(Reconnect::Problem(Box::new(
            problems::classify_close(Some(code), &reason),
        ))),
        Err(error) => Err(Reconnect::Words(format_tui_error(error))),
    }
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
    let company_id = app.active_company_id.clone();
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
        if do_subscribe && let Some(ref cid) = company_id {
            let _ = client.subscribe_company(cid).await;
        }
        let (harnesses_res, harness_models_res, openrouter_models_res, update_res) = tokio::join!(
            client.load_harnesses(api_level),
            client.load_harness_models(api_level, None, false),
            client.load_openrouter_models(api_level, false),
            client.load_update_status(api_level),
        );
        let harnesses = harnesses_res.ok();
        let harness_models = harness_models_res.ok().flatten();
        let openrouter_models = openrouter_models_res.ok().flatten();
        let update = update_res.ok().flatten();
        let harness_ref = harnesses.as_ref().and_then(|list| list.as_deref());
        let data = match company_id {
            Some(ref cid) => client
                .load_company_snapshot(cid, api_level, harness_ref)
                .await
                .ok(),
            None => None,
        };
        let _ = tx.send(LoopNote::Snapshot {
            generation,
            harnesses,
            harness_models,
            openrouter_models: openrouter_models.map(Box::new),
            update: update.map(Box::new),
            data: data.map(Box::new),
        });
    });
}

pub(crate) fn spawn_browse_call(
    client: &crate::client::RpcClient,
    control: &crate::client::RpcClient,
    call: crate::browse::Call,
    action_tx: &mpsc::UnboundedSender<ActionResult>,
    note_tx: &mpsc::UnboundedSender<LoopNote>,
    generation: u64,
) {
    use crate::browse::Call;
    match call {
        Call::Settings(call) => {
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = crate::settings::execute(&c, call).await;
                let _ = tx.send(ActionResult::Settings(Box::new(result)));
            });
        }
        Call::Computers(call) => {
            let c = control.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = crate::settings::execute_computers(&c, call).await;
                let _ = tx.send(ActionResult::Computers(Box::new(result)));
            });
        }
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
        Call::Inbox { company_id, call } => {
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = crate::inbox::execute(&c, call).await;
                let _ = tx.send(ActionResult::Inbox { company_id, result });
            });
        }
        Call::Assistants { company_id, call } => {
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = crate::assistants::execute(&c, call).await;
                let _ = tx.send(ActionResult::Assistants { company_id, result });
            });
        }
        Call::StandaloneChat(call) => {
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = crate::standalone_chat::execute(&c, call).await;
                let _ = tx.send(ActionResult::StandaloneChat(Box::new(result)));
            });
        }
        Call::Skills(call) => {
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = crate::skills::execute(&c, call).await;
                let _ = tx.send(ActionResult::Skills(Box::new(result)));
            });
        }
        Call::Slash(call) => {
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = crate::slash::execute(&c, call).await;
                let _ = tx.send(ActionResult::Slash(Box::new(result)));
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
        Call::Comment { params, reopen } => {
            let company_id = params.company_id.clone();
            let task_id = params.task_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                match c.comment_task(&params).await {
                    Ok(comment) => {
                        let reopened = if reopen {
                            let patch = zerohead_core::rpc::TasksUpdateParams {
                                company_id: params.company_id.clone(),
                                task_id: params.task_id.clone(),
                                title: None,
                                description: None,
                                status: Some(zerohead_core::TaskStatus::Todo),
                                priority: None,
                                project_id: None,
                                assignee_agent_id: None,
                                assignee_team_id: None,
                                parent_task_id: None,
                                blocked_by: None,
                                workspace_mode: None,
                                model_override: None,
                                effort_override: None,
                                include_subtasks: false,
                            };
                            Some(c.update_task(&patch).await.map_err(|err| {
                                format!(
                                    "Comment saved, but could not reopen the task: {} Press d for Details to reopen it.",
                                    format_tui_error(err)
                                )
                            }))
                        } else {
                            None
                        };
                        let _ = tx.send(ActionResult::Comment {
                            company_id,
                            task_id,
                            result: Ok(comment),
                            reopened,
                        });
                    }
                    Err(err) => {
                        let _ = tx.send(ActionResult::Comment {
                            company_id,
                            task_id,
                            result: Err(format_tui_error(err)),
                            reopened: None,
                        });
                    }
                }
            });
        }
        Call::Worktree(rpc) => {
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                match rpc {
                    crate::worktrees::WorktreeRpc::Diff {
                        company_id,
                        task_id,
                    } => {
                        let params = zerohead_core::TasksWorktreeDiffParams {
                            company_id: company_id.clone(),
                            task_id: task_id.clone(),
                        };
                        let result = c.worktree_diff(&params).await.map_err(format_tui_error);
                        let _ = tx.send(ActionResult::WorktreeDiff {
                            company_id,
                            task_id,
                            result,
                        });
                    }
                    crate::worktrees::WorktreeRpc::Merge {
                        company_id,
                        task_id,
                        strategy,
                        cleanup,
                    } => {
                        let params = zerohead_core::TasksWorktreeMergeParams {
                            company_id: company_id.clone(),
                            task_id: task_id.clone(),
                            strategy: Some(strategy),
                            commit_message: None,
                            cleanup: Some(cleanup),
                        };
                        let result = c.worktree_merge(&params).await.map_err(format_tui_error);
                        let _ = tx.send(ActionResult::WorktreeMerge {
                            company_id,
                            task_id,
                            result,
                        });
                    }
                    crate::worktrees::WorktreeRpc::Discard {
                        company_id,
                        task_id,
                        force,
                    } => {
                        let params = zerohead_core::TasksWorktreeDiscardParams {
                            company_id: company_id.clone(),
                            task_id: task_id.clone(),
                            force,
                        };
                        let result = c.worktree_discard(&params).await.map_err(format_tui_error);
                        let _ = tx.send(ActionResult::WorktreeDiscard {
                            company_id,
                            task_id,
                            result,
                        });
                    }
                }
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
        Call::LoadAttachments(params) => {
            let company_id = params.company_id.clone();
            let task_id = params.task_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.load_attachments(&params).await.map_err(|_| ());
                let _ = tx.send(ActionResult::Attachments {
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
        Call::AgentLifecycle { action, params } => {
            let company_id = params.company_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c
                    .agent_lifecycle(action, &params)
                    .await
                    .map_err(format_tui_error);
                let _ = tx.send(ActionResult::AgentLifecycle {
                    company_id,
                    agent_id: params.agent_id,
                    action,
                    result,
                });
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
        Call::ListDirs { request_id, params } => {
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.list_dirs(&params).await.map_err(format_tui_error);
                let _ = tx.send(ActionResult::ListDirs { request_id, result });
            });
        }
        Call::CreateDir { request_id, params } => {
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c.create_dir(&params).await.map_err(format_tui_error);
                let _ = tx.send(ActionResult::CreateDir { request_id, result });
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
        Call::LoadSkills(params) => {
            let company_id = params.company_id.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c
                    .call::<_, zerohead_core::SkillsListResult>("skills.list", &params)
                    .await
                    .map(|r| r.skills)
                    .map_err(format_tui_error);
                let _ = tx.send(ActionResult::SkillsLoaded { company_id, result });
            });
        }
        Call::ReadSkill(params) => {
            let company_id = params.company_id.clone();
            let path = params.path.clone();
            let c = client.clone();
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let result = c
                    .call::<_, zerohead_core::SkillsGetResult>("skills.get", &params)
                    .await
                    .map(|r| zerohead_core::MemoryPage {
                        path: r.skill.summary.path,
                        title: r.skill.summary.name,
                        content: r.skill.raw,
                        revision: r.skill.revision,
                        changed_at: r.skill.summary.changed_at,
                        changed_by: None,
                    })
                    .map_err(rpc_code_and_message);
                let _ = tx.send(ActionResult::MemoryPageRead {
                    company_id,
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

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::update::UpdatePhase;

    fn closed(app: &mut AppState) -> bool {
        let (tx, _rx) = mpsc::unbounded_channel();
        let flags = SocketFlags::default();
        let (mut reconnecting, mut auto_used) = (false, false);
        on_socket_closed(
            app,
            &flags,
            &mut reconnecting,
            &mut auto_used,
            std::path::Path::new("/nonexistent"),
            SocketAddr::from(([127, 0, 0, 1], 9)),
            &tx,
            0,
        );
        reconnecting
    }

    #[test]
    fn a_socket_closed_by_an_update_says_so_and_waits_for_r_instead_of_dialling() {
        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            ..AppState::default()
        };
        let mut status = updates::sample::status();
        status.phase = UpdatePhase::Restarting {
            version: "0.2.0".into(),
        };
        app.settings.note_update_status(&status);
        assert!(app.update_restarting());
        assert!(!closed(&mut app), "no dial while the program is swapped");
        assert_eq!(
            app.connection,
            ConnectionStatus::Disconnected("Restarting to finish the update".into())
        );
        // `r` reconnects, as for any closed socket.
        assert_eq!(
            state::refresh_intent(&app.connection),
            state::RefreshIntent::Reconnect
        );
    }

    #[test]
    fn a_socket_closed_with_no_update_going_still_reconnects_by_itself() {
        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            ..AppState::default()
        };
        app.settings.note_update_status(&updates::sample::status());
        assert!(!app.update_restarting());
        // (The dial runs on a task, so this needs a runtime.)
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        assert!(closed(&mut app));
        assert_eq!(app.connection, ConnectionStatus::Reconnecting);
    }
}
