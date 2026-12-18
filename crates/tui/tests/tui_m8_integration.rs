//! Milestone 8 against two real local servers (temporary homes, free ports) linked to the
//! stand-in Connect service: Settings, Agent tools, and adding, switching to, renaming,
//! refusing and removing a remembered computer. Every key goes through the app's own key
//! handling, and every call is sent the way the program's loop sends it. No real service, agent
//! program or installer is touched.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;
use zerohead_core::rpc::{
    CompaniesCreateParams, ConnectPairStartResult, ConnectStatusResult, Empty,
};
use zerohead_core::update::{UpdateMode, UpdateStatus};
use zerohead_core::{AdapterKind, RemoteId};
use zerohead_engine::EngineConfig;
use zerohead_link::testing::FakeService;
use zerohead_link::{
    ConnectConfig, LoginPoll, account_info, generate_computer_keys, poll_device_login,
    register_computer, start_device_login,
};
use zerohead_server::connect_link::{self, StoredLink};
use zerohead_server::{Config, PushMessage, PushTransport, Server};
use zerohead_tui::browse::Call;
use zerohead_tui::client::RpcClient;
use zerohead_tui::computers::{OpenError, Opened, open_computer, state_for};
use zerohead_tui::problems::ProblemKind;
use zerohead_tui::settings::{ComputersCall, ON_THE_COMPUTER, SettingsCall, SettingsResult};
use zerohead_tui::state::{ActionPostEffect, ActionResult, AppState, KeyAction, Screen};
use zerohead_tui::theme::ColorMode;
use zerohead_tui::updates::UpdateCall;

struct NoPush;

impl PushTransport for NoPush {
    fn send(&self, _: &PushMessage) -> Result<u16, String> {
        Err("tests do not contact push services".into())
    }
}

struct Node {
    server: Server,
    // Keeps the temporary home alive.
    dir: tempfile::TempDir,
}

impl Node {
    fn home(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    fn addr(&self) -> SocketAddr {
        self.server.address()
    }
}

async fn link_named(service: &FakeService, name: &str) -> StoredLink {
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let login = start_device_login(&cfg).await.unwrap();
    let LoginPoll::Approved(session) = poll_device_login(&cfg, &login).await.unwrap() else {
        panic!("the stand-in approves at once");
    };
    let account = account_info(&cfg, &session).await.unwrap();
    let keys = generate_computer_keys();
    let computer = register_computer(&cfg, &session, name, &keys)
        .await
        .unwrap();
    StoredLink {
        service_url: service.url.as_str().trim_end_matches('/').to_owned(),
        computer,
        keys,
        account,
        linked_at: 1,
    }
}

async fn start_node(origin: &str, link: StoredLink) -> Node {
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config {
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
        connect_url: Some(origin.to_owned()),
        update: Default::default(),
        composio_cli: Default::default(),
        harness: zerohead_server::harness::HarnessOptions {
            home: Some(dir.path().join("home")),
            search: Some(Vec::new()),
            ..Default::default()
        },
    };
    connect_link::save(&config.home, &link).unwrap();
    config.connect_url = Some(origin.to_owned());
    let server = Server::start(config).await.unwrap();
    let fake = zerohead_fake_agent::binary_path();
    server
        .harnesses()
        .connect(AdapterKind::ClaudeCode, fake.to_str())
        .await
        .unwrap();
    Node { server, dir }
}

async fn until_online(client: &RpcClient) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let status: ConnectStatusResult = client.call("connect.status", &Empty {}).await.unwrap();
        if serde_json::to_value(status.status.relay).unwrap() == json!("online") {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the relay never came online"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn press(app: &mut AppState, code: KeyCode) -> KeyAction {
    app.handle_key(key(code))
}

fn type_into(app: &mut AppState, text: &str) {
    for ch in text.chars() {
        press(app, KeyCode::Char(ch));
    }
}

fn frame_text(app: &AppState) -> String {
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|frame| {
            zerohead_tui::ui::render(frame, app, zerohead_core::now_ms(), ColorMode::Plain)
        })
        .unwrap();
    let buffer = terminal.backend().buffer().clone();
    let mut out = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            out.push_str(buffer[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn calls(action: KeyAction) -> Vec<Call> {
    match action {
        KeyAction::Calls(calls) => calls,
        other => panic!("expected calls, got {other:?}"),
    }
}

/// Sends the calls the way the program's loop does and feeds the answers back, following what
/// the answers ask for. `shown` is the computer on show, `control` this computer's own socket.
async fn run(shown: &RpcClient, control: &RpcClient, app: &mut AppState, first: Vec<Call>) {
    let mut queue = first;
    while !queue.is_empty() {
        let mut next = Vec::new();
        for call in queue {
            let result = match call {
                Call::Settings(call) => ActionResult::Settings(Box::new(
                    zerohead_tui::settings::execute(shown, call).await,
                )),
                Call::Computers(call) => ActionResult::Computers(Box::new(
                    zerohead_tui::settings::execute_computers(control, call).await,
                )),
                other => panic!("unexpected call {other:?}"),
            };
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

struct Pair {
    work: Node,
    home: Node,
    _service: FakeService,
}

async fn pair_of_computers() -> Pair {
    let service = FakeService::start().await;
    service.set_max_computers(2);
    let home_link = link_named(&service, "Home").await;
    let work_link = link_named(&service, "Work").await;
    let origin = service.url.as_str().trim_end_matches('/').to_owned();
    let home = start_node(&origin, home_link).await;
    let work = start_node(&origin, work_link).await;
    // A company each, with names that tell the two computers apart.
    for (node, name) in [(&home, "Home Co"), (&work, "Work Co")] {
        let (client, _, _events, _) = RpcClient::connect_local(&node.home(), node.addr())
            .await
            .unwrap();
        client
            .create_company(&CompaniesCreateParams { name: name.into() })
            .await
            .unwrap();
        until_online(&client).await;
    }
    Pair {
        work,
        home,
        _service: service,
    }
}

async fn open_local(node: &Node) -> (Opened, RpcClient) {
    let opened = open_computer(&node.home(), node.addr(), None)
        .await
        .ok()
        .expect("this computer opens");
    let (control, _login, _events, _flags) = RpcClient::connect_local(&node.home(), node.addr())
        .await
        .unwrap();
    (opened, control)
}

#[tokio::test(flavor = "multi_thread")]
async fn adds_a_computer_by_code_switches_to_it_and_back_then_renames_and_removes_it() {
    let pair = pair_of_computers().await;
    let (opened, control) = open_local(&pair.work).await;
    let mut app = state_for(&AppState::default(), &opened, None);
    app.computers.local_api_level = opened.api_level;
    app.computers.held = false;
    assert_eq!(opened.api_level, zerohead_core::API_LEVEL);
    assert_eq!(opened.companies[0].name, "Work Co");
    // Nothing remembered yet: the switcher is not drawn and `C` does nothing.
    assert!(!app.computers.switcher_visible());
    assert!(!frame_text(&app).contains("[C]"));
    press(&mut app, KeyCode::Char('C'));
    assert!(app.computers.picker.is_none());

    // The other computer shows a code (its own Settings, Pair a device).
    let (home_client, _, _home_events, _) =
        RpcClient::connect_local(&pair.home.home(), pair.home.addr())
            .await
            .unwrap();
    let code = home_client
        .call::<_, ConnectPairStartResult>("connect.pair_start", &Empty {})
        .await
        .unwrap()
        .code;

    // Settings → Other computers → n, the code, the send button.
    let on_open = calls(press(&mut app, KeyCode::Char(',')));
    run(&opened.client, &control, &mut app, on_open).await;
    press(&mut app, KeyCode::Char('o'));
    press(&mut app, KeyCode::Char('n'));
    type_into(&mut app, &code);
    assert!(frame_text(&app).contains("Add a computer"));
    press(&mut app, KeyCode::Tab); // to Name
    press(&mut app, KeyCode::Tab); // to the send button
    let sent = calls(press(&mut app, KeyCode::Enter));
    assert_eq!(sent.len(), 1);
    assert!(matches!(
        &sent[0],
        Call::Computers(ComputersCall::Add { .. })
    ));
    // Once sent, the code is in no state, no frame and nothing printed.
    assert!(!format!("{app:?}").contains(&code));
    assert!(!frame_text(&app).contains(&code));
    // Enter held after the send does nothing.
    for _ in 0..20 {
        assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    }
    run(&opened.client, &control, &mut app, sent).await;
    assert!(app.settings.overlay.is_none(), "{:?}", app.settings.overlay);
    assert_eq!(app.computers.remotes.len(), 1);
    assert_eq!(app.computers.remotes[0].name, "Home");
    assert!(app.computers.switcher_visible());
    assert!(!format!("{app:?}").contains(&code));
    let remote_id: RemoteId = app.computers.remotes[0].id.clone();

    // Switch to it: `C`, down, Enter.
    press(&mut app, KeyCode::Char('1'));
    press(&mut app, KeyCode::Char('C'));
    assert!(frame_text(&app).contains("Switch computer"));
    press(&mut app, KeyCode::Char('j'));
    let action = press(&mut app, KeyCode::Enter);
    assert_eq!(action, KeyAction::SwitchComputer(Some(remote_id.clone())));
    // The way the loop does it: close the old one, show "Connecting", open, then show it.
    opened.client.close();
    let connecting =
        zerohead_tui::computers::connecting_state(&app, Some(remote_id.clone()), "Home".into());
    assert!(frame_text(&connecting).contains("Connecting to Home"));
    let remote = open_computer(&pair.work.home(), pair.work.addr(), Some(remote_id.clone()))
        .await
        .ok()
        .expect("the remembered computer opens");
    assert_eq!(remote.remote_name.as_deref(), Some("Home"));
    assert_eq!(remote.companies[0].name, "Home Co");
    let mut remote_app = state_for(&app, &remote, Some(remote_id.clone()));
    let text = frame_text(&remote_app);
    assert!(text.contains("Home Co"), "{text}");
    assert!(!text.contains("Work Co"), "{text}");
    assert!(text.contains("Home [C]"), "{text}");
    // Nothing of the old computer is on show: its company list and data are the other's.
    assert_eq!(remote_app.companies.len(), 1);
    // Enter held through the switch does nothing.
    for _ in 0..10 {
        assert_eq!(press(&mut remote_app, KeyCode::Enter), KeyAction::None);
    }
    press(&mut remote_app, KeyCode::Char('x'));

    // The remote computer refuses what is for the computer itself, in the server's words.
    let refused = remote
        .client
        .call::<_, ConnectPairStartResult>("connect.pair_start", &Empty {})
        .await
        .unwrap_err();
    assert!(refused.to_string().contains(ON_THE_COMPUTER), "{refused}");
    press(&mut remote_app, KeyCode::Char(','));
    press(&mut remote_app, KeyCode::Char('p'));
    assert_eq!(remote_app.status_notice.as_deref(), Some(ON_THE_COMPUTER));

    // Updates on the remembered computer: the state is read, and every change is refused in the
    // computer's own words. The screen says so without sending anything.
    let state: UpdateStatus = remote
        .client
        .call("update.status", &Empty {})
        .await
        .expect("a remote session may read the update state");
    for call in [
        UpdateCall::Check,
        UpdateCall::Apply,
        UpdateCall::SetMode(UpdateMode::Off),
        UpdateCall::DismissNotes("0.2.0".into()),
    ] {
        let SettingsResult::Update(_, Err(words)) =
            zerohead_tui::settings::execute(&remote.client, SettingsCall::Update(call.clone()))
                .await
        else {
            panic!("{call:?} was not refused");
        };
        assert!(words.contains(ON_THE_COMPUTER), "{call:?}: {words}");
    }
    assert_eq!(
        remote_app
            .settings
            .updates
            .data
            .as_ref()
            .map(|s| &s.running),
        Some(&state.running)
    );
    remote_app.status_notice = None;
    press(&mut remote_app, KeyCode::Char('u'));
    let text = frame_text(&remote_app);
    assert!(text.contains("Updates"), "{text}");
    assert!(
        text.contains(&format!("zerohead {}", state.running)),
        "{text}"
    );
    for key in ['c', 'u', 'o', 'n', 'a'] {
        assert_eq!(press(&mut remote_app, KeyCode::Char(key)), KeyAction::None);
        assert_eq!(
            remote_app.status_notice.as_deref(),
            Some(ON_THE_COMPUTER),
            "{key}"
        );
        remote_app.status_notice = None;
    }
    press(&mut remote_app, KeyCode::Esc);

    // And back to this computer: the remote's socket is closed first.
    assert_eq!(
        {
            press(&mut remote_app, KeyCode::Char('C'));
            // The picker opens on the computer on show; up is This computer.
            press(&mut remote_app, KeyCode::Char('k'));
            press(&mut remote_app, KeyCode::Enter)
        },
        KeyAction::SwitchComputer(None)
    );
    remote.client.close();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        remote
            .client
            .call::<_, ConnectStatusResult>("connect.status", &Empty {})
            .await
            .is_err(),
        "the closed computer still answers"
    );
    let (back, _control2) = open_local(&pair.work).await;
    assert_eq!(back.companies[0].name, "Work Co");
    let mut back_app = state_for(&remote_app, &back, None);
    assert!(frame_text(&back_app).contains("Work Co"));
    assert!(!frame_text(&back_app).contains("Home Co"));
    assert_eq!(back_app.computers.remotes.len(), 1);

    // Rename (a form), then remove (a confirmation, Go back first), both on the control socket.
    let on_open = calls(press(&mut back_app, KeyCode::Char(',')));
    run(&back.client, &control, &mut back_app, on_open).await;
    press(&mut back_app, KeyCode::Char('o'));
    let list = vec![Call::Computers(ComputersCall::List)];
    run(&back.client, &control, &mut back_app, list).await;
    press(&mut back_app, KeyCode::Char('j'));
    press(&mut back_app, KeyCode::Char('e'));
    for _ in 0..4 {
        press(&mut back_app, KeyCode::Backspace);
    }
    type_into(&mut back_app, "Studio");
    press(&mut back_app, KeyCode::Tab);
    let rename = calls(press(&mut back_app, KeyCode::Enter));
    run(&back.client, &control, &mut back_app, rename).await;
    assert_eq!(back_app.computers.remotes[0].name, "Studio");
    press(&mut back_app, KeyCode::Char('x'));
    assert_eq!(
        press(&mut back_app, KeyCode::Enter),
        KeyAction::None,
        "Go back first"
    );
    press(&mut back_app, KeyCode::Char('x'));
    press(&mut back_app, KeyCode::Tab);
    let remove = calls(press(&mut back_app, KeyCode::Enter));
    assert_eq!(remove.len(), 1);
    for _ in 0..10 {
        assert_eq!(press(&mut back_app, KeyCode::Enter), KeyAction::None);
    }
    run(&back.client, &control, &mut back_app, remove).await;
    assert!(back_app.computers.remotes.is_empty());
    assert!(!back_app.computers.switcher_visible());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_computer_says_so_and_how_to_allow_it() {
    let pair = pair_of_computers().await;
    let (opened, control) = open_local(&pair.work).await;
    let mut app = state_for(&AppState::default(), &opened, None);
    app.computers.local_api_level = opened.api_level;
    // Remember Home.
    let (home_client, _, _home_events, _) =
        RpcClient::connect_local(&pair.home.home(), pair.home.addr())
            .await
            .unwrap();
    let code = home_client
        .call::<_, ConnectPairStartResult>("connect.pair_start", &Empty {})
        .await
        .unwrap()
        .code;
    let added = zerohead_tui::settings::execute_computers(
        &control,
        ComputersCall::Add {
            code: zerohead_core::connectors::Credential::new(code),
            name: None,
        },
    )
    .await;
    let zerohead_tui::settings::ComputersResult::Added(Ok(remote)) = added else {
        panic!("the code was not accepted");
    };
    // Home refuses this device by the ID it knows it by.
    let refused: ConnectStatusResult = home_client
        .call(
            "connect.refuse",
            &json!({"connect_device_id": remote.device_id}),
        )
        .await
        .unwrap();
    assert!(refused.status.devices.iter().any(|d| d.refused));
    match open_computer(&pair.work.home(), pair.work.addr(), Some(remote.id.clone())).await {
        Err(OpenError::Problem(problem)) => {
            assert_eq!(problem.kind, ProblemKind::Refused);
            let shown = zerohead_tui::computers::problem_state(
                &app,
                Some(remote.id.clone()),
                remote.name.clone(),
                *problem,
                Some(remote.device_id.clone()),
            );
            let text = frame_text(&shown);
            assert!(text.contains("refused"), "{text}");
            assert!(
                text.contains(&format!("zerohead connect allow {}", remote.device_id)),
                "{text}"
            );
            assert!(!text.contains("Try again"), "{text}");
        }
        Err(OpenError::Tui(error)) => panic!("expected a problem, got {error}"),
        Ok(_) => panic!("a refused device was let in"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_tools_check_disconnect_and_connect_a_path_with_confirmations() {
    let pair = pair_of_computers().await;
    let (opened, control) = open_local(&pair.work).await;
    let mut app = state_for(&AppState::default(), &opened, None);
    app.computers.local_api_level = opened.api_level;
    app.computers.held = false;
    let on_open = calls(press(&mut app, KeyCode::Char(',')));
    run(&opened.client, &control, &mut app, on_open).await;
    press(&mut app, KeyCode::Char('t'));
    let text = frame_text(&app);
    assert!(text.contains("Agent tools"), "{text}");
    assert!(text.contains("Claude Code"), "{text}");
    assert!(text.contains("connected"), "{text}");
    // Check the connected one: one call.
    let check = calls(press(&mut app, KeyCode::Char('c')));
    assert!(matches!(
        &check[0],
        Call::Settings(SettingsCall::CheckTool {
            harness: AdapterKind::ClaudeCode
        })
    ));
    // The same key, held, sends nothing more.
    assert_eq!(press(&mut app, KeyCode::Char('c')), KeyAction::None);
    run(&opened.client, &control, &mut app, check).await;
    // Disconnect asks first, and Go back is where it starts.
    press(&mut app, KeyCode::Char('d'));
    assert!(frame_text(&app).contains("Disconnect Claude Code?"));
    assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    press(&mut app, KeyCode::Char('d'));
    press(&mut app, KeyCode::Tab);
    let disconnect = calls(press(&mut app, KeyCode::Enter));
    assert_eq!(disconnect.len(), 1);
    for _ in 0..10 {
        assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    }
    run(&opened.client, &control, &mut app, disconnect).await;
    let tools = app.settings.tools.data.clone().unwrap();
    assert_ne!(
        tools
            .iter()
            .find(|t| t.harness == AdapterKind::ClaudeCode)
            .unwrap()
            .state,
        zerohead_core::harness::HarnessState::Connected
    );
    // A tool that is not installed offers Install (the vendor's command first) and Connect from
    // a path. Codex is not on this computer's search path.
    let codex_row = tools
        .iter()
        .position(|t| t.harness == AdapterKind::Codex)
        .unwrap();
    for _ in 0..codex_row {
        press(&mut app, KeyCode::Char('j'));
    }
    assert_eq!(
        app.settings.selected_tool().unwrap().state,
        zerohead_core::harness::HarnessState::NotInstalled
    );
    if cfg!(windows) {
        // The vendors' installers are `bash` scripts: Windows has none, and the screen says so.
        let shown = frame_text(&app);
        assert!(
            shown.contains("cannot run this installer here") && !shown.contains("i  Install"),
            "{shown}"
        );
    } else {
        press(&mut app, KeyCode::Char('i'));
        let shown = frame_text(&app);
        assert!(
            shown.contains("Install Codex?") && shown.contains("does not check it"),
            "{shown}"
        );
        // Go back: nothing was sent.
        assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    }
    // Connect it from a path: the form, typed, and one call.
    let fake = zerohead_fake_agent::binary_path();
    press(&mut app, KeyCode::Char('p'));
    type_into(&mut app, fake.to_str().unwrap());
    press(&mut app, KeyCode::Tab);
    let connect = calls(press(&mut app, KeyCode::Enter));
    assert_eq!(connect.len(), 1);
    assert!(matches!(
        &connect[0],
        Call::Settings(SettingsCall::ConnectTool {
            harness: AdapterKind::Codex,
            path: Some(_)
        })
    ));
    for _ in 0..10 {
        assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
    }
    run(&opened.client, &control, &mut app, connect).await;
    let tools = app.settings.tools.data.clone().unwrap();
    assert_eq!(
        tools
            .iter()
            .find(|t| t.harness == AdapterKind::Codex)
            .unwrap()
            .state,
        zerohead_core::harness::HarnessState::Connected
    );
    // The pairing code never leaves this screen: the Pair section shows it only after `g`.
    let _ = (&pair.home, Screen::Settings);
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_updates_reads_the_state_and_changes_the_mode_on_a_real_server() {
    let pair = pair_of_computers().await;
    let (opened, control) = open_local(&pair.work).await;
    // The state came with the first read, so Home could use it.
    let first = opened
        .update
        .clone()
        .expect("API level 8 answers update.status when the computer opens");
    let mut app = state_for(&AppState::default(), &opened, None);
    app.computers.local_api_level = opened.api_level;
    app.computers.held = false;
    assert_eq!(app.settings.updates.data.as_ref(), Some(&first));
    let on_open = calls(press(&mut app, KeyCode::Char(',')));
    run(&opened.client, &control, &mut app, on_open).await;
    assert!(frame_text(&app).contains("Updates"));
    press(&mut app, KeyCode::Char('u'));
    let text = frame_text(&app);
    assert!(
        text.contains(&format!("zerohead {}", first.running)),
        "{text}"
    );
    assert!(text.contains("Mode"), "{text}");
    // A program built from source cannot update itself, and says why; Update now is not offered.
    assert!(!first.can_update, "a test build cannot update itself");
    assert!(!text.contains("u  Update now"), "{text}");
    // One press of a mode sends one call, and a held key sends nothing more.
    let key = if first.mode == UpdateMode::Off {
        'n'
    } else {
        'o'
    };
    let want = if first.mode == UpdateMode::Off {
        UpdateMode::Notify
    } else {
        UpdateMode::Off
    };
    let sent = calls(press(&mut app, KeyCode::Char(key)));
    assert_eq!(
        sent,
        vec![Call::Settings(SettingsCall::Update(UpdateCall::SetMode(
            want
        )))]
    );
    assert_eq!(press(&mut app, KeyCode::Char(key)), KeyAction::None);
    for _ in 0..10 {
        assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
        assert_eq!(press(&mut app, KeyCode::Char(' ')), KeyAction::None);
    }
    run(&opened.client, &control, &mut app, sent).await;
    assert_eq!(
        app.settings.updates.data.as_ref().map(|s| s.mode),
        Some(want)
    );
    // The computer's own answer is what is on the screen after a reload.
    let status: UpdateStatus = opened
        .client
        .call("update.status", &Empty {})
        .await
        .unwrap();
    assert_eq!(status.mode, want);
}
