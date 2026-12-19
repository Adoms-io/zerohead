//! What the event loop holds about the computer on show and about this computer's own socket,
//! and the steps that change it: showing another computer, a computer that finished opening, a
//! reconnect that finished, and this computer's socket opening again. It is a struct, and not
//! locals of the loop, so a test can drive the steps that keep the old computer off the new one
//! (`plan/09` decision 52: the old socket closed, the channels replaced, the epoch bumped, a late
//! answer finding no receiver).

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::mpsc;
use zerohead_core::RemoteId;

use crate::client::{RpcClient, ServerMessage, SocketFlags};
use crate::state::{ActionResult, AppState, ConnectionStatus};
use crate::{LoopNote, Reconnect, RefreshGate, computers, format_tui_error, problems};

/// Ticks (a quarter of a second each) between two tries to open this computer's own socket.
pub(crate) const CONTROL_RETRY_TICKS: u32 = 20;
/// The first retry after the socket drops comes sooner.
pub(crate) const CONTROL_FIRST_RETRY_TICKS: u32 = 4;

pub(crate) struct Session {
    /// The computer on show.
    pub client: RpcClient,
    pub events: Option<mpsc::Receiver<ServerMessage>>,
    pub flags: Arc<SocketFlags>,
    pub api_level: u32,
    pub action_tx: mpsc::UnboundedSender<ActionResult>,
    pub action_rx: mpsc::UnboundedReceiver<ActionResult>,
    pub note_tx: mpsc::UnboundedSender<LoopNote>,
    pub note_rx: mpsc::UnboundedReceiver<LoopNote>,
    pub gate: RefreshGate,
    pub reconnecting: bool,
    /// One automatic reconnect per drop. A failed attempt leaves Disconnected until `r`.
    pub auto_used: bool,
    pub generation: u64,
    /// Counts switches of computer. A note that carries an older one is dropped.
    pub epoch: u64,
    /// This computer's own socket, kept for `remotes.*` and `remotes.changed` while another
    /// computer is on show (`plan/08` §6.3).
    pub control: RpcClient,
    pub control_events: Option<mpsc::Receiver<ServerMessage>>,
    pub control_retry: u32,
    /// An attempt to open the control socket is running. The task clears it itself, so a switch
    /// of computer (which replaces the note channel) cannot leave it set.
    pub control_busy: Arc<AtomicBool>,
}

impl Session {
    pub fn new(
        opened: computers::Opened,
        control: RpcClient,
        control_events: mpsc::Receiver<ServerMessage>,
    ) -> Self {
        let (action_tx, action_rx) = mpsc::unbounded_channel();
        let (note_tx, note_rx) = mpsc::unbounded_channel();
        Self {
            api_level: opened.api_level,
            client: opened.client,
            events: Some(opened.events),
            flags: opened.flags,
            action_tx,
            action_rx,
            note_tx,
            note_rx,
            gate: RefreshGate {
                inflight: false,
                pending: false,
                subscribe: false,
            },
            reconnecting: false,
            auto_used: false,
            generation: 0,
            epoch: 0,
            control,
            control_events: Some(control_events),
            control_retry: 0,
            control_busy: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Shows another computer. Everything of the old one is closed and its channels are replaced
    /// before anything of the new one can be shown: a late answer finds no receiver.
    pub fn switch(
        &mut self,
        app: &mut AppState,
        target: Option<RemoteId>,
        home: &Path,
        addr: SocketAddr,
    ) {
        self.client.close();
        self.events = None;
        let (atx, arx) = mpsc::unbounded_channel::<ActionResult>();
        self.action_tx = atx;
        self.action_rx = arx;
        let (ntx, nrx) = mpsc::unbounded_channel::<LoopNote>();
        self.note_tx = ntx;
        self.note_rx = nrx;
        self.gate = RefreshGate {
            inflight: false,
            pending: false,
            subscribe: false,
        };
        self.reconnecting = false;
        self.auto_used = false;
        self.generation = self.generation.wrapping_add(1);
        self.epoch = self.epoch.wrapping_add(1);
        let name = crate::computer_name(app, target.as_ref());
        *app = computers::connecting_state(app, target.clone(), name);
        let tx = self.note_tx.clone();
        let open_home = home.to_path_buf();
        let open_epoch = self.epoch;
        tokio::spawn(async move {
            let result = Box::new(computers::open_computer(&open_home, addr, target.clone()).await);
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
    }

    /// A computer opened for a switch (or a retry). An answer of an older switch closes its own
    /// socket and changes nothing.
    pub fn on_opened(
        &mut self,
        app: &mut AppState,
        note_epoch: u64,
        target: Option<RemoteId>,
        result: Result<computers::Opened, computers::OpenError>,
    ) {
        if note_epoch != self.epoch {
            if let Ok(stale) = result {
                stale.client.close();
            }
            return;
        }
        match result {
            Ok(opened) => {
                *app = computers::state_for(app, &opened, target);
                self.client = opened.client;
                self.events = Some(opened.events);
                self.flags = opened.flags;
                self.api_level = opened.api_level;
            }
            Err(error) => {
                let (name, device) = crate::remote_facts(app, target.as_ref());
                let problem = match error {
                    computers::OpenError::Problem(problem) => *problem,
                    computers::OpenError::Tui(error) => problems::Problem {
                        message: format_tui_error(error),
                        ..problems::problem_of(problems::ProblemKind::Protocol)
                    },
                };
                *app = computers::problem_state(app, target, name, problem, device);
            }
        }
    }

    /// A reconnect of the computer on show finished.
    pub fn on_reconnect(
        &mut self,
        app: &mut AppState,
        note_epoch: u64,
        result: Result<(RpcClient, mpsc::Receiver<ServerMessage>, Arc<SocketFlags>), Reconnect>,
    ) {
        if note_epoch != self.epoch {
            if let Ok((stale, _, _)) = result {
                stale.close();
            }
            return;
        }
        self.reconnecting = false;
        match result {
            Ok((new_client, new_events, new_flags)) => {
                self.client.close();
                self.client = new_client;
                self.events = Some(new_events);
                self.flags = new_flags;
                app.connection = ConnectionStatus::Connected;
                self.auto_used = false;
                crate::request_refresh(
                    &self.client,
                    app,
                    self.api_level,
                    self.generation,
                    true,
                    &self.note_tx,
                    &mut self.gate,
                );
                if app.screen == crate::state::Screen::StandaloneChat
                    && self.api_level >= crate::standalone_chat::STANDALONE_CHAT_API_LEVEL
                {
                    let calls = app.standalone_chat.reload_calls();
                    for call in calls {
                        crate::spawn_browse_call(
                            &self.client,
                            &self.control,
                            crate::browse::Call::StandaloneChat(call),
                            &self.action_tx,
                            &self.note_tx,
                            self.generation,
                        );
                    }
                }
                if app.screen == crate::state::Screen::Skills
                    && crate::skills::SkillsState::is_supported(
                        self.api_level,
                        app.active_company_id.is_some(),
                    )
                {
                    let calls = app
                        .skills
                        .reload_calls(self.api_level, app.active_company_id.as_ref());
                    for call in calls {
                        crate::spawn_browse_call(
                            &self.client,
                            &self.control,
                            crate::browse::Call::Skills(call),
                            &self.action_tx,
                            &self.note_tx,
                            self.generation,
                        );
                    }
                }
            }
            Err(Reconnect::Words(message)) => {
                self.events = None;
                app.connection = ConnectionStatus::Disconnected(message);
            }
            Err(Reconnect::Problem(problem)) => {
                self.events = None;
                app.show_computer_problem(*problem);
            }
        }
    }

    /// This computer's own socket is down: count a tick and, when it is time, try to open it
    /// again. Never two attempts at once (an attempt can take 15 seconds, the next tick comes
    /// five seconds after the last), and the attempt shares the pairing lock of
    /// `RpcClient::connect_local`, so it never pairs a device a reconnect already paired.
    /// Returns whether an attempt was started.
    pub fn tick_control(&mut self, home: &Path, addr: SocketAddr) -> bool {
        self.control_retry = self.control_retry.saturating_sub(1);
        if self.control_retry > 0 {
            return false;
        }
        self.control_retry = CONTROL_RETRY_TICKS;
        if self.control_busy.swap(true, Ordering::AcqRel) {
            return false;
        }
        let busy = self.control_busy.clone();
        let tx = self.note_tx.clone();
        let home = home.to_path_buf();
        tokio::spawn(async move {
            let result = match RpcClient::connect_local(&home, addr).await {
                Ok((client, _login, events, _flags)) => Ok((client, events)),
                Err(error) => Err(format_tui_error(error)),
            };
            busy.store(false, Ordering::Release);
            let _ = tx.send(LoopNote::Control { result });
        });
        true
    }

    /// This computer's control socket opened again (or did not).
    pub fn on_control(
        &mut self,
        app: &AppState,
        result: Result<(RpcClient, mpsc::Receiver<ServerMessage>), String>,
    ) {
        match result {
            Ok((new_control, new_events)) => {
                self.control.close();
                self.control = new_control;
                self.control_events = Some(new_events);
                self.control_retry = 0;
                if app.computers.supported() {
                    crate::spawn_browse_call(
                        &self.client,
                        &self.control,
                        crate::browse::Call::Computers(crate::settings::ComputersCall::List),
                        &self.action_tx,
                        &self.note_tx,
                        self.generation,
                    );
                }
            }
            Err(_) => self.control_retry = CONTROL_RETRY_TICKS,
        }
    }

    /// The control socket closed.
    pub fn control_closed(&mut self) {
        self.control_events = None;
        self.control_retry = CONTROL_FIRST_RETRY_TICKS;
    }
}

/// The next message of a socket that may not be open. Pending while it is not, so a branch of
/// `select!` waiting on it simply never fires.
pub(crate) async fn next_message(
    events: &mut Option<mpsc::Receiver<ServerMessage>>,
) -> Option<ServerMessage> {
    match events.as_mut() {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};
    use std::time::Duration;

    use zerohead_core::rpc::{CompaniesListResult, Empty};
    use zerohead_engine::EngineConfig;
    use zerohead_server::{Config, PushMessage, PushTransport, Server};

    use super::*;
    use crate::computers::{open_computer, state_for};

    struct NoPush;

    impl PushTransport for NoPush {
        fn send(&self, _: &PushMessage) -> Result<u16, String> {
            Err("tests do not contact push services".into())
        }
    }

    /// A real server in a temporary home on a free port, and a session showing it.
    async fn session() -> (tempfile::TempDir, Server, Session, AppState) {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(Config {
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
            update: Default::default(),
            composio_cli: Default::default(),
            harness: zerohead_server::harness::HarnessOptions {
                home: Some(dir.path().join("home")),
                search: Some(Vec::new()),
                ..Default::default()
            },
        })
        .await
        .unwrap();
        let home = dir.path().join("data");
        let opened = open_computer(&home, server.address(), None)
            .await
            .ok()
            .expect("the test server opens");
        let app = state_for(&AppState::default(), &opened, None);
        let (control, _login, control_events, _flags) =
            RpcClient::connect_local(&home, server.address())
                .await
                .unwrap();
        (
            dir,
            server,
            Session::new(opened, control, control_events),
            app,
        )
    }

    /// An open socket answers at once; a closed one never does (or fails at once).
    async fn works(client: &RpcClient) -> bool {
        tokio::time::timeout(
            Duration::from_secs(2),
            client.call::<_, CompaniesListResult>("companies.list", &Empty {}),
        )
        .await
        .is_ok_and(|result| result.is_ok())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_switch_closes_the_old_socket_replaces_the_channels_and_ignores_a_late_opening() {
        let (dir, server, mut s, mut app) = session().await;
        let home = dir.path().join("data");
        let addr = server.address();
        let old_client = s.client.clone();
        let old_actions = s.action_tx.clone();
        let old_notes = s.note_tx.clone();
        let (generation, epoch) = (s.generation, s.epoch);
        assert!(works(&old_client).await);

        s.switch(&mut app, None, &home, addr);

        // Nothing of the old computer is left: its socket is closed, its channels have no
        // receiver (a late answer is dropped), and the counters moved on.
        assert!(!works(&old_client).await, "the old socket is still open");
        assert!(old_actions.is_closed());
        assert!(old_notes.is_closed());
        assert_eq!(s.epoch, epoch.wrapping_add(1));
        assert_eq!(s.generation, generation.wrapping_add(1));
        assert!(s.events.is_none());
        assert!(matches!(
            app.computers.phase,
            crate::computers::Phase::Connecting(_)
        ));

        // The answer of an older switch closes its own socket and changes nothing.
        let late = open_computer(&home, addr, None).await.ok().unwrap();
        let late_client = late.client.clone();
        s.on_opened(&mut app, epoch, None, Ok(late));
        assert!(!works(&late_client).await, "a late opening was kept open");
        assert!(matches!(
            app.computers.phase,
            crate::computers::Phase::Connecting(_)
        ));

        // The answer of this switch is shown.
        let Some(LoopNote::Opened {
            epoch: note_epoch,
            target,
            result,
        }) = s.note_rx.recv().await
        else {
            panic!("the switch never opened the computer");
        };
        assert_eq!(note_epoch, s.epoch);
        s.on_opened(&mut app, note_epoch, target, *result);
        assert!(matches!(
            app.computers.phase,
            crate::computers::Phase::Ready
        ));
        assert!(works(&s.client).await);
        assert!(s.events.is_some());
        server.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_reconnect_of_an_older_switch_closes_its_own_socket() {
        let (dir, server, mut s, mut app) = session().await;
        let home = dir.path().join("data");
        let addr = server.address();
        let before = s.epoch;
        s.switch(&mut app, None, &home, addr);
        let (late, _login, events, flags) = RpcClient::connect_local(&home, addr).await.unwrap();
        let probe = late.clone();
        s.on_reconnect(&mut app, before, Ok((late, events, flags)));
        assert!(!works(&probe).await, "a late reconnect was kept open");
        server.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_control_socket_is_retried_one_attempt_at_a_time() {
        let (dir, server, mut s, _app) = session().await;
        let home = dir.path().join("data");
        let addr = server.address();
        s.control_events = None;

        // An attempt that is still running: the next tick starts nothing.
        s.control_busy.store(true, Ordering::Release);
        s.control_retry = 1;
        assert!(!s.tick_control(&home, addr));
        s.control_busy.store(false, Ordering::Release);

        // Nothing running: the attempt starts, and says so while it runs.
        s.control_retry = 1;
        assert!(s.tick_control(&home, addr));
        assert_eq!(s.control_retry, CONTROL_RETRY_TICKS);
        // Between two retries a tick only counts down.
        assert!(!s.tick_control(&home, addr));
        // It ends by clearing the flag and sending its result, even to a note channel that a
        // switch of computer replaced in the meantime.
        let Some(LoopNote::Control { result }) = s.note_rx.recv().await else {
            panic!("the attempt sent no result");
        };
        assert!(!s.control_busy.load(Ordering::Acquire));
        assert!(result.is_ok());
        server.shutdown().await;
    }
}
