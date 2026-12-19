//! This computer and the remembered ones (Milestone 8, `plan/08` §6, `web/src/api/provider.tsx`,
//! `ComputerSwitcher.tsx`, `RemoteProblemView.tsx`).
//!
//! One terminal window shows one computer at a time. The first socket, signed in as this
//! computer's own device, stays open as the control socket while another computer is shown: it
//! carries `remotes.*` and `remotes.changed`. The shown computer has its own socket, bound with
//! `remote_id` on `auth.login`; the local server dials and proxies it. A switch drops everything
//! of the old computer (state, channels, sockets) before anything of the new one is shown.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Clear;
use tokio::sync::mpsc;
use zerohead_core::connect::ServerInfo;
use zerohead_core::harness::HarnessInfo;
use zerohead_core::rpc::{ConnectStatusResult, Empty, RemotesListResult};
use zerohead_core::{Company, CompanyId, RemoteComputer, RemoteId};

use crate::TuiError;
use crate::auth;
use crate::client::{RpcClient, ServerMessage, SocketFlags};
use crate::memory_ui::{bold, clean, fit, muted_line, paint, text_line};
use crate::problems::{Problem, ProblemKind, Retry, classify_close, problem_of, remote_copy};
use crate::state::{AppState, CompanyData};
use crate::theme::Palette;

/// From this level a computer remembers others (`web/src/api/serverInfo.ts`).
pub const REMOTES_API_LEVEL: u32 = 7;

/// What the owner sees in place of the screens while a computer is not ready.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Ready,
    Connecting(String),
    Problem(Box<ProblemView>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemView {
    pub problem: Problem,
    pub name: String,
    /// The device's ID at the Connect service, to say which device to allow on that computer.
    pub connect_device_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Computers {
    /// The level of this computer's own server. The switcher and `remotes.*` are gated on it,
    /// never on the shown computer's level.
    pub local_api_level: u32,
    pub local_name: String,
    pub remotes: Vec<RemoteComputer>,
    pub loaded: bool,
    pub error: Option<String>,
    /// The remembered computer being shown, `None` for this one.
    pub active: Option<RemoteId>,
    /// True when the direct server socket targets a non-loopback host (for example via
    /// `--bind` / `ZEROHEAD_BIND` to a LAN IP).
    pub direct_remote: bool,
    pub phase: Phase,
    /// The switcher menu (`C`): the row it is on.
    pub picker: Option<usize>,
    /// Enter and Space after a switch do nothing until another key.
    pub held: bool,
    /// `r` on a problem view dialled; a held `r` does nothing until another key. It is carried
    /// into the state that replaces the shown one, which is where the next `r` would land.
    pub retry_held: bool,
}

impl Default for Computers {
    fn default() -> Self {
        Self {
            local_api_level: 0,
            local_name: "This computer".into(),
            remotes: Vec::new(),
            loaded: false,
            error: None,
            active: None,
            direct_remote: false,
            phase: Phase::Ready,
            picker: None,
            held: false,
            retry_held: false,
        }
    }
}

/// What the switcher menu asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerOutcome {
    Stay,
    Close,
    Switch(Option<RemoteId>),
    /// "Add a computer…" and "Manage computers" both open Settings → Other computers.
    OpenSettings {
        add: bool,
    },
}

impl Computers {
    pub fn supported(&self) -> bool {
        self.local_api_level >= REMOTES_API_LEVEL
    }

    /// The switcher is quiet until used: hidden below level 7, and at 0 remembered computers.
    pub fn switcher_visible(&self) -> bool {
        self.supported() && (!self.remotes.is_empty() || self.active.is_some())
    }

    pub fn active_remote(&self) -> Option<&RemoteComputer> {
        let id = self.active.as_ref()?;
        self.remotes.iter().find(|remote| &remote.id == id)
    }

    /// The name of the computer on show.
    pub fn active_name(&self) -> String {
        match (&self.active, self.active_remote()) {
            (None, _) => "This computer".into(),
            (Some(_), Some(remote)) => clean(&remote.name),
            (Some(_), None) => "Other computer".into(),
        }
    }

    pub fn is_remote(&self) -> bool {
        self.active.is_some() || self.direct_remote
    }

    pub fn blocked(&self) -> bool {
        !matches!(self.phase, Phase::Ready)
    }

    /// The list changed (`remotes.list` or `remotes.changed`). True when the computer on show is
    /// no longer in it, so the owner must be brought back to this one.
    pub fn set_list(&mut self, remotes: Vec<RemoteComputer>, local_name: Option<String>) -> bool {
        self.remotes = remotes;
        self.loaded = true;
        self.error = None;
        if let Some(name) = local_name
            && !name.trim().is_empty()
        {
            self.local_name = name;
        }
        match &self.active {
            Some(id) => !self.remotes.iter().any(|remote| &remote.id == id),
            None => false,
        }
    }

    /// Rows of the switcher: This computer, each remembered one, Add, Manage.
    pub fn picker_len(&self) -> usize {
        self.remotes.len() + 3
    }

    pub fn open_picker(&mut self) {
        if !self.switcher_visible() {
            return;
        }
        self.picker = Some(match self.active_remote() {
            Some(active) => {
                1 + self
                    .remotes
                    .iter()
                    .position(|remote| remote.id == active.id)
                    .unwrap_or(0)
            }
            None => 0,
        });
    }

    pub fn picker_key(&mut self, key: KeyEvent) -> PickerOutcome {
        let Some(row) = self.picker else {
            return PickerOutcome::Stay;
        };
        let len = self.picker_len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('C') | KeyCode::Backspace => {
                self.picker = None;
                PickerOutcome::Close
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.picker = Some((row + 1) % len);
                PickerOutcome::Stay
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.picker = Some(row.checked_sub(1).unwrap_or(len - 1));
                PickerOutcome::Stay
            }
            KeyCode::Enter => {
                if self.held {
                    return PickerOutcome::Stay;
                }
                self.picker = None;
                let remotes = self.remotes.len();
                if row == 0 {
                    PickerOutcome::Switch(None)
                } else if row <= remotes {
                    PickerOutcome::Switch(Some(self.remotes[row - 1].id.clone()))
                } else {
                    PickerOutcome::OpenSettings {
                        add: row == remotes + 1,
                    }
                }
            }
            _ => PickerOutcome::Stay,
        }
    }

    /// A held Enter or Space after a switch, or a held `r` after a retry, does nothing until
    /// another key.
    pub fn swallow_held(&mut self, code: KeyCode) -> bool {
        if self.retry_held {
            if code == KeyCode::Char('r') {
                return true;
            }
            self.retry_held = false;
        }
        if !self.held {
            return false;
        }
        if matches!(code, KeyCode::Enter | KeyCode::Char(' ')) {
            true
        } else {
            self.held = false;
            false
        }
    }
}

// ---- The computer that is not ready -------------------------------------------

/// What the keys do while a computer is connecting or has a problem. Everything else is left to
/// the shell (`q`, `?`, `C`, `m`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockedKey {
    /// Not a key of this view: the shell handles it.
    Pass,
    Handled,
    /// `s` or Esc: show this computer.
    SwitchBack,
    /// `r`: try again.
    Retry,
}

pub fn blocked_key(computers: &Computers, key: KeyEvent) -> BlockedKey {
    let Phase::Problem(view) = &computers.phase else {
        return match key.code {
            KeyCode::Esc | KeyCode::Char('s') if computers.is_remote() => BlockedKey::SwitchBack,
            _ => BlockedKey::Pass,
        };
    };
    match key.code {
        KeyCode::Esc | KeyCode::Char('s') if computers.is_remote() => BlockedKey::SwitchBack,
        KeyCode::Char('r') if view.problem.retry == Retry::Later => BlockedKey::Retry,
        KeyCode::Char('r') => BlockedKey::Handled,
        _ => BlockedKey::Pass,
    }
}

pub fn render_blocked(frame: &mut Frame, area: Rect, app: &AppState, palette: &Palette) {
    let width = usize::from(area.width);
    let computers = &app.computers;
    let mut lines: Vec<Line<'static>> = Vec::new();
    match &computers.phase {
        Phase::Ready => return,
        Phase::Connecting(name) => {
            lines.push(bold(
                &fit(&format!("Connecting to {}…", clean(name)), width),
                palette,
            ));
            lines.push(Line::raw(""));
            lines.push(muted_line(
                "Opening an encrypted channel through this computer.",
                palette,
            ));
            lines.push(Line::raw(""));
            lines.push(muted_line("s Switch back to This computer", palette));
        }
        Phase::Problem(view) => {
            let (title, message) = if view.problem.kind == ProblemKind::LocalUnreachable {
                (view.problem.title.clone(), view.problem.message.clone())
            } else {
                remote_copy(&view.problem, &view.name)
            };
            lines.push(bold(&fit(&clean(&view.name), width), palette));
            if computers.is_remote() {
                lines.push(muted_line("Reached through this computer", palette));
            }
            lines.push(Line::raw(""));
            lines.push(text_line(format!("▲ {}", clean(&title)), palette));
            for row in crate::memory_ui::wrap_plain(&clean(&message), width.max(1)) {
                lines.push(muted_line(row, palette));
            }
            if view.problem.kind == ProblemKind::Refused
                && let Some(id) = view.connect_device_id.as_deref()
            {
                lines.push(Line::raw(""));
                lines.push(muted_line(
                    format!("On {}, this brings this computer back:", clean(&view.name)),
                    palette,
                ));
                lines.push(text_line(
                    format!("  zerohead connect allow {}", clean(id)),
                    palette,
                ));
            }
            lines.push(Line::raw(""));
            let mut keys = Vec::new();
            if view.problem.retry == Retry::Later {
                keys.push("r Try again");
            }
            if computers.is_remote() {
                keys.push("s Switch back to This computer");
            }
            lines.push(muted_line(keys.join("   "), palette));
        }
    }
    paint(frame, area, lines, 0, palette);
}

/// The switcher menu, drawn over the shell like the company picker.
pub fn render_picker(frame: &mut Frame, area: Rect, computers: &Computers, palette: &Palette) {
    let Some(row) = computers.picker else {
        return;
    };
    let mark = |on: bool| if on { "✓ " } else { "  " };
    let mut items: Vec<String> = vec![format!("{}This computer", mark(computers.active.is_none()))];
    for remote in &computers.remotes {
        let on = computers.active.as_ref() == Some(&remote.id);
        items.push(format!("{}{}", mark(on), clean(&remote.name)));
    }
    items.push("  Add a computer…".into());
    items.push("  Manage computers".into());
    let height = u16::try_from(items.len() + 4)
        .unwrap_or(u16::MAX)
        .min(area.height.saturating_sub(2));
    let popup = crate::memory_ui::centered(40, height, area);
    frame.render_widget(Clear, popup);
    let block = crate::memory_ui::popup_block(" Switch computer ".into(), palette);
    let inner = crate::memory_ui::inset(block.inner(popup));
    frame.render_widget(block, popup);
    let lines: Vec<Line<'static>> = items
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let selected = i == row;
            let marker = if selected { "▸ " } else { "  " };
            let style = if selected {
                crate::memory_ui::text_style(palette)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                crate::memory_ui::secondary_style(palette)
            };
            Line::from(Span::styled(
                fit(&format!("{marker}{text}"), usize::from(inner.width)),
                style,
            ))
        })
        .collect();
    crate::memory_ui::paint_on(frame, inner, lines, 0, palette.raised_bg);
}

// ---- Opening a computer ---------------------------------------------------------

/// A computer opened and read as far as its first company's snapshot, as `run` needs it.
pub struct Opened {
    pub client: RpcClient,
    pub events: mpsc::Receiver<ServerMessage>,
    pub flags: Arc<SocketFlags>,
    pub device_name: String,
    pub device_id: zerohead_core::DeviceId,
    pub server: Option<ServerInfo>,
    pub api_level: u32,
    pub companies: Vec<Company>,
    pub harnesses: Option<Vec<HarnessInfo>>,
    pub templates: Vec<zerohead_core::TemplateSummary>,
    /// `update.status` at API level 8, so Home can say when new runs are held.
    pub update: Option<zerohead_core::update::UpdateStatus>,
    pub first: Option<(CompanyId, Box<CompanyData>)>,
    /// Set for a remembered computer: the name it answered with.
    pub remote_name: Option<String>,
    pub connect_device_id: Option<String>,
}

pub enum OpenError {
    Tui(TuiError),
    Problem(Box<Problem>),
}

impl From<TuiError> for OpenError {
    fn from(error: TuiError) -> Self {
        OpenError::Tui(error)
    }
}

fn problem_of_error(error: TuiError, flags: Option<&SocketFlags>) -> OpenError {
    match error {
        TuiError::Closed { code, reason } => {
            OpenError::Problem(Box::new(classify_close(Some(code), &reason)))
        }
        TuiError::ConnectionClosed => {
            let close = flags.and_then(SocketFlags::take_close);
            OpenError::Problem(Box::new(match close {
                Some((code, reason)) => classify_close(Some(code), &reason),
                None => classify_close(None, ""),
            }))
        }
        TuiError::ServerUnreachable { .. } => {
            OpenError::Problem(Box::new(problem_of(ProblemKind::LocalUnreachable)))
        }
        other => OpenError::Tui(other),
    }
}

/// Opens one computer and reads what the first screen needs: sign in (bound to `target` when it
/// is a remembered computer), the computer's own level, the companies, the agent tools, and the
/// first company's snapshot. `run`, a switch, a retry and the tests all go through here.
pub async fn open_computer(
    home: &Path,
    addr: SocketAddr,
    target: Option<RemoteId>,
) -> Result<Opened, OpenError> {
    let remote = target.is_some();
    let (client, login, events, flags) = match target {
        None => RpcClient::connect_local(home, addr).await?,
        Some(id) => {
            let token = auth::load_device(home)?
                .ok_or_else(|| TuiError::Protocol("this terminal is not signed in".into()))?
                .token;
            RpcClient::connect_bound(addr, &token, Some(id))
                .await
                .map_err(|error| problem_of_error(error, None))?
        }
    };
    match read_computer(&client, login, remote).await {
        Ok(read) => Ok(Opened {
            client,
            events,
            flags,
            device_name: read.device_name,
            device_id: read.device_id,
            server: read.server,
            api_level: read.api_level,
            companies: read.companies,
            harnesses: read.harnesses,
            templates: read.templates,
            update: read.update,
            first: read.first,
            remote_name: read.remote_name,
            connect_device_id: read.connect_device_id,
        }),
        Err(error) => {
            let converted = match error {
                OpenError::Tui(error) => problem_of_error(error, Some(&flags)),
                problem => problem,
            };
            client.close();
            Err(converted)
        }
    }
}

struct Read {
    device_name: String,
    device_id: zerohead_core::DeviceId,
    server: Option<ServerInfo>,
    api_level: u32,
    companies: Vec<Company>,
    harnesses: Option<Vec<HarnessInfo>>,
    templates: Vec<zerohead_core::TemplateSummary>,
    update: Option<zerohead_core::update::UpdateStatus>,
    first: Option<(CompanyId, Box<CompanyData>)>,
    remote_name: Option<String>,
    connect_device_id: Option<String>,
}

async fn read_computer(
    client: &RpcClient,
    login: zerohead_core::rpc::AuthLoginResult,
    remote: bool,
) -> Result<Read, OpenError> {
    let mut server = login.server.clone();
    if remote {
        // `server` in the answer of a bound login is this computer's. The other computer's own
        // level is what `connect.status` returns over the proxied socket (`plan/08` M5); a
        // missing one counts as level 0.
        let status: ConnectStatusResult = client.call("connect.status", &Empty {}).await?;
        server = status.server;
        let problem = match &server {
            Some(info) => crate::problems::version_problem(info.api_level, info.min_app_level),
            None => crate::problems::version_problem(0, 1),
        };
        if let Some(problem) = problem {
            return Err(OpenError::Problem(Box::new(problem)));
        }
    }
    let api_level = server.as_ref().map_or(0, |info| info.api_level);
    let companies = client.load_companies().await?;
    let harnesses = client.load_harnesses(api_level).await?;
    let templates = client.load_templates(api_level).await.unwrap_or_default();
    let update = client.load_update_status(api_level).await?;
    let first = match companies.first() {
        Some(first) => {
            client.subscribe_company(&first.id).await?;
            let data = client
                .load_company_snapshot(&first.id, api_level, harnesses.as_deref())
                .await?;
            Some((first.id.clone(), Box::new(data)))
        }
        None => None,
    };
    Ok(Read {
        device_name: login.device.name,
        device_id: login.device.id,
        server,
        api_level,
        companies,
        harnesses,
        templates,
        update,
        first,
        connect_device_id: login.remote.as_ref().map(|b| b.connect_device_id.clone()),
        remote_name: login.remote.map(|binding| binding.name),
    })
}

/// `remotes.list` on the control socket.
pub async fn load_remotes(client: &RpcClient) -> Result<RemotesListResult, TuiError> {
    client.call("remotes.list", &Empty {}).await
}

/// The state of a computer just opened. Only what is not the computer's is carried over from
/// `prev`: the zone, the motion setting, the running line's clock, and the remembered list.
pub fn state_for(prev: &AppState, opened: &Opened, target: Option<RemoteId>) -> AppState {
    let mut app = fresh(prev, target);
    app.device_name = Some(opened.device_name.clone());
    app.device_id = Some(opened.device_id.clone());
    app.own_connect_device_id = opened.connect_device_id.clone();
    app.server_info = opened.server.clone();
    app.connection = crate::state::ConnectionStatus::Connected;
    app.companies = opened.companies.clone();
    app.harnesses = opened.harnesses.clone();
    app.templates = opened.templates.clone();
    app.first_company.templates = opened.templates.clone();
    if let Some(update) = &opened.update {
        app.settings.note_update_status(update);
    }
    app.api_level = opened.api_level;
    if let Some((id, data)) = &opened.first {
        app.active_company_id = Some(id.clone());
        app.company_data = (**data).clone();
    }
    app
}

/// An empty state for the computer that is being opened: nothing of the old one is in it.
pub fn fresh(prev: &AppState, target: Option<RemoteId>) -> AppState {
    let mut computers = prev.computers.clone();
    computers.active = target;
    computers.phase = Phase::Ready;
    computers.picker = None;
    computers.held = true;
    AppState {
        reduce_motion: prev.reduce_motion,
        local_zone: prev.local_zone.clone(),
        running_line_tick: prev.running_line_tick,
        computers,
        ..AppState::default()
    }
}

/// The shell while a computer is being opened.
pub fn connecting_state(prev: &AppState, target: Option<RemoteId>, name: String) -> AppState {
    let mut app = fresh(prev, target);
    app.connection = crate::state::ConnectionStatus::Connecting;
    app.computers.phase = Phase::Connecting(name);
    app
}

/// The shell with a problem on it.
pub fn problem_state(
    prev: &AppState,
    target: Option<RemoteId>,
    name: String,
    problem: Problem,
    connect_device_id: Option<String>,
) -> AppState {
    let mut app = fresh(prev, target);
    app.connection = crate::state::ConnectionStatus::Disconnected(problem.title.clone());
    app.computers.phase = Phase::Problem(Box::new(ProblemView {
        problem,
        name,
        connect_device_id,
    }));
    app
}

/// Returns true when `addr` targets the loopback interface (`127.0.0.0/8` or `::1`).
pub fn is_loopback_addr(addr: SocketAddr) -> bool {
    addr.ip().is_loopback()
}

/// Returns true only when `host` names loopback (`127.0.0.1`, `localhost`, `::1`, `[::1]`, or any
/// loopback IP). Unspecified (`0.0.0.0`, `::`), LAN IPs, and hostnames return false.
pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    trimmed
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

/// Returns true when a server URL or `host:port` string targets a non-loopback host.
pub fn is_remote_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return true;
    }
    let after_scheme = trimmed.split_once("://").map_or(trimmed, |(_, rest)| rest);
    let authority_raw = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority_raw
        .rsplit_once('@')
        .map_or(authority_raw, |(_, h)| h);
    let host = if let Some(rest) = authority.strip_prefix('[') {
        rest.split_once(']').map_or("", |(ip, _)| ip)
    } else if authority.matches(':').count() == 1 {
        authority.split_once(':').map_or(authority, |(h, _)| h)
    } else {
        authority
    };
    !is_loopback_host(host)
}

#[cfg(test)]
mod locality_tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    #[test]
    fn loopback_and_non_loopback_addresses_and_urls_classify_accurately() {
        assert!(is_loopback_addr(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            3100
        )));
        assert!(is_loopback_addr(SocketAddr::new(
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            3100
        )));
        assert!(!is_loopback_addr(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)),
            3100
        )));
        assert!(!is_loopback_addr(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            3100
        )));

        assert!(!is_remote_url("http://127.0.0.1:3100"));
        assert!(!is_remote_url("ws://localhost:3100/ws"));
        assert!(!is_remote_url("http://[::1]:3100"));
        assert!(!is_remote_url("::1"));
        assert!(is_remote_url("http://192.168.1.50:3100"));
        assert!(is_remote_url("http://0.0.0.0:3100"));
        assert!(is_remote_url("https://my-machine.example.com"));

        let mut comps = Computers::default();
        assert!(!comps.is_remote());
        comps.direct_remote = true;
        assert!(comps.is_remote());
        comps.direct_remote = false;
        comps.active = Some(RemoteId::from("r1"));
        assert!(comps.is_remote());
    }
}
