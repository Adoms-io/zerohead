//! Terminal user interface for zerohead (`plan/09-terminal-ui.md`).

pub mod actions;
pub mod activity;
pub mod auth;
pub mod browse;
pub mod client;
pub mod computers;
pub mod confirm;
pub mod connectors;
pub mod connectors_ui;
pub mod follow;
pub mod follow_ui;
pub mod keys;
pub mod memory;
pub mod memory_ui;
pub mod problems;
pub mod screens;
pub mod settings;
pub mod settings_ui;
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
use zerohead_core::{Event, RemoteId, RpcError, RunId, RunLogEntry, now_ms};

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

    let base = AppState {
        reduce_motion: options.reduce_motion
            || std::env::var("ZEROHEAD_NO_MOTION")
                .ok()
                .is_some_and(|v| !v.is_empty() && v != "0"),
        local_zone: jiff::tz::TimeZone::system(),
        ..AppState::default()
    };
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
        data: Option<Box<CompanyData>>,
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
    mut control: RpcClient,
    control_rx: mpsc::Receiver<ServerMessage>,
    app: &mut AppState,
    mode: ColorMode,
    home: PathBuf,
    addr: SocketAddr,
) -> Result<(), TuiError> {
    let mut input = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let (mut action_tx, mut action_rx) = mpsc::unbounded_channel::<ActionResult>();
    let (mut note_tx, mut note_rx) = mpsc::unbounded_channel::<LoopNote>();
    let api_level_start = opened.api_level;
    let mut client = opened.client;
    let mut events = Some(opened.events);
    let mut flags = opened.flags;
    let mut api_level = api_level_start;
    let mut control_events = Some(control_rx);
    let mut control_retry: u32 = 0;
    let mut generation: u64 = 0;
    // Counts switches of computer. A note that carries an older one is dropped.
    let mut epoch: u64 = 0;
    let mut gate = RefreshGate {
        inflight: false,
        pending: false,
        subscribe: false,
    };
    let mut reconnecting = false;
    // One automatic reconnect per drop. A failed attempt leaves Disconnected until `r`.
    let mut auto_used = false;

    // Shows another computer. Everything of the old one is closed and its channels are replaced
    // before anything of the new one can be shown: a late answer finds no receiver.
    macro_rules! switch_to {
        ($target:expr) => {{
            let target: Option<RemoteId> = $target;
            client.close();
            events = None;
            let (atx, arx) = mpsc::unbounded_channel::<ActionResult>();
            action_tx = atx;
            action_rx = arx;
            let (ntx, nrx) = mpsc::unbounded_channel::<LoopNote>();
            note_tx = ntx;
            note_rx = nrx;
            gate = RefreshGate {
                inflight: false,
                pending: false,
                subscribe: false,
            };
            reconnecting = false;
            auto_used = false;
            generation = generation.wrapping_add(1);
            epoch = epoch.wrapping_add(1);
            let name = computer_name(app, target.as_ref());
            let next = computers::connecting_state(app, target.clone(), name);
            *app = next;
            let tx = note_tx.clone();
            let open_home = home.clone();
            let open_epoch = epoch;
            tokio::spawn(async move {
                let result =
                    Box::new(computers::open_computer(&open_home, addr, target.clone()).await);
                let note = LoopNote::Opened {
                    epoch: open_epoch,
                    target,
                    result,
                };
                // Nobody is listening any more (another switch came first): do not leave the
                // socket of a computer nobody shows open.
                if let Err(rejected) = tx.send(note)
                    && let LoopNote::Opened { result, .. } = rejected.0
                    && let Ok(opened) = *result
                {
                    opened.client.close();
                }
            });
        }};
    }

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
                        app, &flags, &mut reconnecting, &mut auto_used, &home, addr, &note_tx,
                        epoch,
                    );
                }
                if let Some(call) = app.poll_settings(now_ms()) {
                    spawn_browse_call(
                        &client, &control, call, &action_tx, &note_tx, generation,
                    );
                }
                // This computer's own socket dropped: try again every few seconds.
                if control_events.is_none() {
                    control_retry = control_retry.saturating_sub(1);
                    if control_retry == 0 {
                        control_retry = 20;
                        let tx = note_tx.clone();
                        let retry_home = home.clone();
                        tokio::spawn(async move {
                            let result = match RpcClient::connect_local(&retry_home, addr).await {
                                Ok((client, _login, events, _flags)) => Ok((client, events)),
                                Err(error) => Err(format_tui_error(error)),
                            };
                            let _ = tx.send(LoopNote::Control { result });
                        });
                    }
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
                                        &client, &control, call, &action_tx, &note_tx, generation,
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
                    LoopNote::Reconnect { epoch: note_epoch, result } => {
                        if note_epoch != epoch {
                            if let Ok((stale, _, _)) = result {
                                stale.close();
                            }
                            continue;
                        }
                        reconnecting = false;
                        match result {
                            Ok((new_client, new_events, new_flags)) => {
                                client.close();
                                client = new_client;
                                events = Some(new_events);
                                flags = new_flags;
                                app.connection = ConnectionStatus::Connected;
                                auto_used = false;
                                request_refresh(
                                    &client, app, api_level, generation, true, &note_tx, &mut gate,
                                );
                            }
                            Err(Reconnect::Words(message)) => {
                                events = None;
                                app.connection = ConnectionStatus::Disconnected(message);
                            }
                            Err(Reconnect::Problem(problem)) => {
                                events = None;
                                app.show_computer_problem(*problem);
                            }
                        }
                    }
                    LoopNote::Opened { epoch: note_epoch, target, result } => {
                        if note_epoch != epoch {
                            if let Ok(stale) = *result {
                                stale.client.close();
                            }
                            continue;
                        }
                        match *result {
                            Ok(opened) => {
                                let next = computers::state_for(app, &opened, target);
                                *app = next;
                                client = opened.client;
                                events = Some(opened.events);
                                flags = opened.flags;
                                api_level = opened.api_level;
                            }
                            Err(error) => {
                                let (name, device) = remote_facts(app, target.as_ref());
                                let problem = match error {
                                    computers::OpenError::Problem(problem) => *problem,
                                    computers::OpenError::Tui(error) => problems::Problem {
                                        message: format_tui_error(error),
                                        ..problems::problem_of(problems::ProblemKind::Protocol)
                                    },
                                };
                                let next =
                                    computers::problem_state(app, target, name, problem, device);
                                *app = next;
                            }
                        }
                    }
                    LoopNote::Control { result } => match result {
                        Ok((new_control, new_events)) => {
                            control.close();
                            control = new_control;
                            control_events = Some(new_events);
                            control_retry = 0;
                            if app.computers.supported() {
                                spawn_browse_call(
                                    &client,
                                    &control,
                                    crate::browse::Call::Computers(
                                        crate::settings::ComputersCall::List,
                                    ),
                                    &action_tx,
                                    &note_tx,
                                    generation,
                                );
                            }
                        }
                        Err(_) => control_retry = 20,
                    },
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
                                spawn_browse_call(
                                    &client, &control, call, &action_tx, &note_tx, generation,
                                );
                            }
                        }
                        ActionPostEffect::RefreshAndCalls(calls) => {
                            request_refresh(
                                &client, app, api_level, generation, false, &note_tx, &mut gate,
                            );
                            for call in calls {
                                spawn_browse_call(
                                    &client, &control, call, &action_tx, &note_tx, generation,
                                );
                            }
                        }
                        ActionPostEffect::SwitchComputer(target) => switch_to!(target),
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
                                switch_to!(target);
                            }
                        }
                        KeyAction::Refresh => match refresh_intent(&app.connection) {
                            RefreshIntent::Reload => request_refresh(
                                &client, app, api_level, generation, false, &note_tx, &mut gate,
                            ),
                            RefreshIntent::Reconnect => begin_reconnect(
                                app, &mut reconnecting, &home, addr, &note_tx, epoch,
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
                                spawn_browse_call(
                                    &client, &control, call, &action_tx, &note_tx, generation,
                                );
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
                                            &client, &control, call, &action_tx, &note_tx,
                                            generation,
                                        );
                                    }
                                }
                                RefreshIntent::Reconnect => begin_reconnect(
                                    app, &mut reconnecting, &home, addr, &note_tx, epoch,
                                ),
                                RefreshIntent::Wait => {}
                            }
                        }
                    }
                }
            }
            maybe_control = async {
                match control_events.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                match maybe_control {
                    Some(ServerMessage::InstallEvent(frame)) => {
                        if app.apply_control_event(&frame) {
                            switch_to!(None);
                        }
                    }
                    Some(ServerMessage::Event(_)) => {}
                    Some(ServerMessage::Closed) | None => {
                        control_events = None;
                        control_retry = 4;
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
                            app, &flags, &mut reconnecting, &mut auto_used, &home, addr, &note_tx,
                            epoch,
                        );
                    }
                }
            }
        }
    }

    client.close();
    control.close();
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
