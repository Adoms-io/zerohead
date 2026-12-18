//! Drawing for Settings and Agent tools (Milestone 8). Everything that comes from a computer
//! (a device's name, a tool's note, the installer's output) goes through `clean` and is cut.
//! A pairing code is drawn only here and only while the computer says that very code waits; a
//! secret field is a row of dots, never its characters. Amber is for what needs the owner (a
//! tool that is not connected, a refused device); no red, green or blue; water is not used.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Clear;
use zerohead_core::connect::{PairingPhase, RelayState};
use zerohead_core::harness::{HarnessInfo, HarnessState, InstallState, SignIn};
use zerohead_core::update::UpdateMode;

use crate::computers::Computers;
use crate::memory_ui::{
    amber_style, bold, button, centered, clean, field_label, fit, input_value, inset, muted_line,
    muted_style, paint, paint_on, picker_value, popup_block, secondary_style, text_line,
    text_style, wrap_plain,
};
use crate::settings::{
    AddKind, CHAT_VOICE_NOTES_API_LEVEL, FieldKind, Form, Load, ON_THE_COMPUTER, Overlay, Section,
    Settings, SettingsView, overview_rows,
};
use crate::state::{AppState, ConnectionStatus, ago_words};
use crate::theme::Palette;
use zerohead_core::DeviceId;

/// The view the keys and the screen share, built from the parts so a key can change
/// `app.settings` while it holds the others.
pub fn view_from<'a>(
    api_level: u32,
    computers: &'a Computers,
    device_id: Option<&'a DeviceId>,
    own_connect_device_id: Option<&'a str>,
    now_ms: i64,
) -> SettingsView<'a> {
    SettingsView {
        api_level,
        local_api_level: computers.local_api_level,
        remote: computers.is_remote(),
        own_device_id: device_id,
        own_connect_device_id,
        remotes: &computers.remotes,
        active_remote: computers.active.as_ref(),
        now_ms,
    }
}

pub fn view_of(app: &AppState, now_ms: i64) -> SettingsView<'_> {
    view_from(
        app.api_level,
        &app.computers,
        app.device_id.as_ref(),
        app.own_connect_device_id.as_deref(),
        now_ms,
    )
}

pub fn render(frame: &mut Frame, area: Rect, app: &AppState, now_ms: i64, palette: &Palette) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let s = &app.settings;
    let view = view_of(app, now_ms);
    let width = usize::from(area.width);
    let mut lines = vec![bold(s.section.title(), palette)];
    lines.push(muted_line(
        fit(&format!("On {}", app.computers.active_name()), width),
        palette,
    ));
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(text_line(fit(&clean(notice), width), palette));
    }
    lines.push(Line::raw(""));
    if !matches!(app.connection, ConnectionStatus::Connected) {
        lines.push(muted_line(
            "Not connected to zerohead yet, so there is nothing to show.",
            palette,
        ));
        paint(frame, area, lines, 0, palette);
        return;
    }
    let selected_row = match s.section {
        Section::Overview => overview(&mut lines, s, &view, width, palette),
        Section::Device => devices(&mut lines, s, &view, width, now_ms, palette),
        Section::Access => access(&mut lines, s, &view, width, now_ms, palette),
        Section::Pair => pair(&mut lines, s, &view, width, now_ms, palette),
        Section::Computers => computers(&mut lines, s, &view, width, now_ms, palette),
        Section::Tools => tools(&mut lines, s, &app.model_catalogs, &view, width, palette),
        Section::Updates => updates(
            &mut lines,
            s,
            &view,
            width,
            now_ms,
            &app.local_zone,
            palette,
        ),
        Section::OpenRouter => openrouter(&mut lines, s, &view, width, now_ms, app, palette),
        Section::Composio => composio(&mut lines, s, &view, width, now_ms, palette),
        Section::Export => export_bundle(&mut lines, s, &view, width, palette),
        Section::ChatBridge => chat_bridge(&mut lines, s, &view, width, palette),
    };
    paint_scrolled(frame, area, lines, selected_row, palette);
    match s.overlay.as_ref() {
        Some(Overlay::Confirm(confirm)) => crate::confirm::render(frame, confirm, palette),
        Some(Overlay::Form(form)) => render_form(frame, form, palette),
        Some(Overlay::NotesPopup(popup)) => {
            crate::updates::render_notes_popup(frame, popup, palette)
        }
        None => {}
    }
}

/// Keeps the selected line in view: every list row is one screen row (rows are cut, never
/// wrapped), so the line index is the screen row.
fn paint_scrolled(
    frame: &mut Frame,
    area: Rect,
    lines: Vec<Line<'static>>,
    selected_line: usize,
    palette: &Palette,
) {
    let scroll = crate::memory_ui::into_view(selected_line, area.height, 1);
    paint(frame, area, lines, scroll, palette);
}

pub fn keybar(app: &AppState) -> String {
    let s = &app.settings;
    match s.overlay.as_ref() {
        Some(Overlay::Confirm(_)) => return "Tab Move  Enter Press  Esc Go back".into(),
        Some(Overlay::Form(_)) => return "Tab Next  ←/→ Change  Enter Press  Esc Cancel".into(),
        Some(Overlay::NotesPopup(_)) => return "j/k Scroll  PgUp/PgDn Page  Esc Close".into(),
        None => {}
    }
    match s.section {
        Section::Overview => "j/k Move  Enter Open  r Reload".into(),
        Section::Device => "j/k Move  x Revoke  r Reload  Esc Back".into(),
        Section::Access => "j/k Move  f Refuse or allow  x Remove  r Reload  Esc Back".into(),
        Section::Pair => "g Get a code  x Take it back  l Sign in  r Reload  Esc Back".into(),
        Section::Computers => {
            "j/k Move  Enter Switch  n Add  e Rename  x Remove  r Reload  Esc Back".into()
        }
        Section::Tools => {
            "j/k Move  c Check  o Connect  d Disconnect  i Install  p Path  r Reload  Esc Back"
                .into()
        }
        Section::Updates => {
            let has_notes = s
                .updates
                .data
                .as_ref()
                .and_then(|st| crate::updates::settings_whats_new(st, app.api_level))
                .is_some();
            if has_notes {
                "w What's new  c Check now  u Update now  o Off  n Notify  a Automatic  r Reload  Esc Back".into()
            } else {
                "c Check now  u Update now  o Off  n Notify  a Automatic  r Reload  Esc Back".into()
            }
        }
        // The key is set, tested and removed only on the computer itself.
        Section::OpenRouter if app.computers.is_remote() => "r Reload  Esc Back".into(),
        Section::OpenRouter => {
            "s Set or replace key  t Test key  x Remove key  r Reload  Esc Back".into()
        }
        Section::Composio if app.computers.is_remote() => "r Reload  Esc Back".into(),
        Section::Composio => {
            let triggers = app.api_level >= crate::composio::TRIGGERS_API_LEVEL
                && s.composio.data.as_ref().is_some_and(|c| c.key.set);
            if triggers {
                "s Set or replace key  t Test key  x Remove key  g Triggers on or off  r Reload  Esc Back"
                    .into()
            } else {
                "s Set or replace key  t Test key  x Remove key  r Reload  Esc Back".into()
            }
        }
        Section::Export if app.computers.is_remote() => "r Reload  Esc Back".into(),
        Section::Export => "e Export bundle  s Strict secret check  r Reload  Esc Back".into(),
        Section::ChatBridge if app.computers.is_remote() => {
            "j/k Pick  e Pause  u Unpair  r Reload  Esc Back".into()
        }
        Section::ChatBridge if app.api_level >= CHAT_VOICE_NOTES_API_LEVEL => {
            "j/k Pick  e On/Off  t Titles only  c Confirm voice  v Voice target  p Pair code  u Unpair  m Test  r Reload  Esc Back"
                .into()
        }
        Section::ChatBridge => {
            "j/k Pick  e On/Off  t Titles only  p Pair code  u Unpair  m Test  r Reload  Esc Back"
                .into()
        }
    }
}

fn row(selected: bool, label: String, palette: &Palette) -> Line<'static> {
    let style = if selected {
        text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        text_style(palette)
    };
    let mark = if selected { "▸ " } else { "  " };
    Line::from(Span::styled(format!("{mark}{label}"), style))
}

fn load_note<T>(
    lines: &mut Vec<Line<'static>>,
    load: &Load<T>,
    what: &str,
    palette: &Palette,
) -> bool {
    if let Some(error) = load.error.as_deref() {
        lines.push(Line::from(Span::styled(
            format!("▲ {}", clean(error)),
            amber_style(palette),
        )));
        lines.push(muted_line("r Try again", palette));
        return load.data.is_none();
    }
    if load.data.is_none() {
        lines.push(muted_line(format!("Loading {what}."), palette));
        return true;
    }
    false
}

fn overview(
    lines: &mut Vec<Line<'static>>,
    s: &Settings,
    view: &SettingsView<'_>,
    width: usize,
    palette: &Palette,
) -> usize {
    let rows = overview_rows(view);
    let mut selected = lines.len();
    let mut last_group = None;
    for (i, (section, key)) in rows.iter().enumerate() {
        let group = section.group();
        if last_group != Some(group) {
            if last_group.is_some() {
                lines.push(Line::raw(""));
            }
            lines.push(muted_line(fit(group.title(), width), palette));
            last_group = Some(group);
        }
        let detail = match section {
            Section::Device => s
                .devices
                .data
                .as_ref()
                .map(|d| format!("{} paired", d.len()))
                .unwrap_or_default(),
            Section::Access => s
                .connect
                .data
                .as_ref()
                .map(|c| {
                    if c.status.linked {
                        match &c.status.account {
                            Some(a) => format!("linked as {}", clean(&a.email)),
                            None => "linked".into(),
                        }
                    } else {
                        "not linked".into()
                    }
                })
                .unwrap_or_default(),
            Section::Pair => {
                if view.remote {
                    "on the computer itself".into()
                } else {
                    String::new()
                }
            }
            Section::Computers => format!("{} remembered", view.remotes.len()),
            Section::Tools => s
                .tools
                .data
                .as_ref()
                .map(|t| {
                    let n = t
                        .iter()
                        .filter(|h| h.state == HarnessState::Connected)
                        .count();
                    format!("{n} of {} connected", t.len())
                })
                .unwrap_or_default(),
            Section::Updates => s
                .updates
                .data
                .as_ref()
                .map(|u| match &u.available {
                    Some(version) => format!("{version} available"),
                    None => crate::updates::mode_words(u.mode).to_lowercase(),
                })
                .unwrap_or_default(),
            Section::OpenRouter => s
                .openrouter
                .data
                .as_ref()
                .map(|o| crate::openrouter::state_words(o).to_lowercase())
                .unwrap_or_default(),
            Section::Composio => s
                .composio
                .data
                .as_ref()
                .map(|c| crate::composio::key_state_words(Some(c)).to_lowercase())
                .unwrap_or_default(),
            Section::Export => s
                .export_company
                .as_ref()
                .map(|(_, name)| clean(name))
                .unwrap_or_default(),
            Section::ChatBridge => s
                .chat
                .data
                .as_ref()
                .map(|status| {
                    let connected = status
                        .channels
                        .iter()
                        .filter(|c| c.state == zerohead_core::ChatConnectionState::Connected)
                        .count();
                    let awaiting = status
                        .channels
                        .iter()
                        .filter(|c| c.state == zerohead_core::ChatConnectionState::AwaitingPair)
                        .count();
                    if connected > 0 {
                        format!("{connected} connected")
                    } else if awaiting > 0 {
                        "awaiting pair".into()
                    } else {
                        "not set up".into()
                    }
                })
                .unwrap_or_default(),
            Section::Overview => String::new(),
        };
        if i == s.index {
            selected = lines.len();
        }
        let label = format!("{key}  {:<18} {}", section.title(), detail);
        lines.push(row(
            i == s.index,
            fit(label.trim_end(), width.saturating_sub(2)),
            palette,
        ));
    }
    if view.api_level < crate::settings::HARNESS_API_LEVEL {
        lines.push(Line::raw(""));
        lines.push(muted_line(
            "This computer runs a version of zerohead without agent tools. Update it.",
            palette,
        ));
    }
    selected
}

fn devices(
    lines: &mut Vec<Line<'static>>,
    s: &Settings,
    view: &SettingsView<'_>,
    width: usize,
    now_ms: i64,
    palette: &Palette,
) -> usize {
    lines.push(muted_line(
        fit(
            "Devices paired with this computer. Revoking one ends its session.",
            width,
        ),
        palette,
    ));
    lines.push(Line::raw(""));
    if load_note(lines, &s.devices, "paired devices", palette) {
        return 0;
    }
    let devices = s.devices.data.clone().unwrap_or_default();
    if devices.is_empty() {
        lines.push(muted_line("No devices.", palette));
        return 0;
    }
    let mut selected = lines.len();
    for (i, device) in devices.iter().enumerate() {
        let own = !view.remote && view.own_device_id == Some(&device.id);
        let mut label = clean(&device.name);
        if own {
            label.push_str("  (this terminal)");
        }
        if device.connect_device_id.is_some() {
            label.push_str("  via Connect");
        }
        let seen = device
            .last_seen_at
            .map(|at| format!("  seen {}", ago_words(at, now_ms)))
            .unwrap_or_default();
        if i == s.index {
            selected = lines.len();
        }
        lines.push(row(
            i == s.index,
            fit(&format!("{label}{seen}"), width),
            palette,
        ));
    }
    selected
}

fn relay_words(state: RelayState) -> &'static str {
    match state {
        RelayState::NotLinked => "not linked",
        RelayState::Connecting => "connecting",
        RelayState::Online => "online",
        RelayState::Offline => "offline, trying again",
        RelayState::Replaced => "replaced by another computer",
        RelayState::Unlinked => "unlinked at the service",
        RelayState::Failed => "could not use the stored link",
    }
}

fn access(
    lines: &mut Vec<Line<'static>>,
    s: &Settings,
    view: &SettingsView<'_>,
    width: usize,
    now_ms: i64,
    palette: &Palette,
) -> usize {
    if load_note(lines, &s.connect, "the Remote access status", palette) {
        return 0;
    }
    let Some(data) = s.connect.data.as_ref() else {
        return 0;
    };
    let status = &data.status;
    if !status.linked {
        lines.push(text_line(
            "This computer is not linked to Connect.",
            palette,
        ));
        lines.push(muted_line(
            "Link it in Pair a device, or with zerohead connect on the computer.",
            palette,
        ));
        return 0;
    }
    if let Some(url) = status.service_url.as_deref() {
        lines.push(muted_line(
            fit(&format!("Service  {}", clean(url)), width),
            palette,
        ));
    }
    if let Some(account) = status.account.as_ref() {
        lines.push(muted_line(
            fit(&format!("Account  {}", clean(&account.email)), width),
            palette,
        ));
    }
    lines.push(muted_line(
        format!("Relay    {}", relay_words(status.relay)),
        palette,
    ));
    if let Some(detail) = status.detail.as_deref() {
        lines.push(muted_line(fit(&clean(detail), width), palette));
    }
    lines.push(Line::raw(""));
    if status.devices.is_empty() {
        lines.push(muted_line("No device has reached this computer.", palette));
        return 0;
    }
    let mut selected = lines.len();
    for (i, device) in status.devices.iter().enumerate() {
        let own = view.own_connect_device_id == Some(device.connect_device_id.as_str());
        let mut label = clean(&device.name);
        if own {
            label.push_str("  (this terminal)");
        }
        let state = if device.refused {
            "  refused".to_owned()
        } else if device.sessions > 0 {
            format!("  {} open", device.sessions)
        } else {
            device
                .last_seen_at
                .map(|at| format!("  seen {}", ago_words(at, now_ms)))
                .unwrap_or_default()
        };
        if i == s.index {
            selected = lines.len();
        }
        let line = row(
            i == s.index,
            fit(&format!("{label}{state}"), width),
            palette,
        );
        lines.push(if device.refused && i != s.index {
            Line::from(Span::styled(
                format!(
                    "  {}",
                    fit(&format!("{label}{state}"), width.saturating_sub(2))
                ),
                amber_style(palette),
            ))
        } else {
            line
        });
    }
    selected
}

fn pair(
    lines: &mut Vec<Line<'static>>,
    s: &Settings,
    view: &SettingsView<'_>,
    width: usize,
    now_ms: i64,
    palette: &Palette,
) -> usize {
    if view.remote {
        lines.push(text_line(ON_THE_COMPUTER, palette));
        return 0;
    }
    if view.api_level < crate::settings::PAIR_API_LEVEL {
        lines.push(muted_line(
            "This computer runs a version of zerohead that cannot pair by code. Update it.",
            palette,
        ));
        return 0;
    }
    if load_note(lines, &s.connect, "the Remote access status", palette) {
        return 0;
    }
    let Some(data) = s.connect.data.as_ref() else {
        return 0;
    };
    let status = &data.status;
    if !status.linked {
        lines.push(text_line(
            "Sign in to Connect to pair a device with this computer.",
            palette,
        ));
        lines.push(muted_line(
            "l  Sign in or create an account. The password goes to the service once.",
            palette,
        ));
        if let Some(url) = data.default_service_url.as_deref() {
            lines.push(muted_line(
                fit(&format!("Service  {}", clean(url)), width),
                palette,
            ));
        }
        return 0;
    }
    lines.push(muted_line(
        fit(
            "A device with no account types the code at the service's address and is in.",
            width,
        ),
        palette,
    ));
    lines.push(Line::raw(""));
    match status.pairing.as_ref() {
        Some(pairing) if pairing.phase == PairingPhase::Paired => {
            let name = pairing
                .device_name
                .as_deref()
                .map(clean)
                .unwrap_or_else(|| "a device".into());
            lines.push(text_line(format!("Paired: {name}"), palette));
            lines.push(muted_line("g  Get another code", palette));
        }
        Some(pairing) if pairing.phase == PairingPhase::Expired => {
            lines.push(text_line("The code expired.", palette));
            lines.push(muted_line("g  Get a new code", palette));
        }
        Some(pairing) => match s.code_on_show() {
            Some(shown) => {
                lines.push(muted_line("Code", palette));
                lines.push(bold(shown.code.expose(), palette));
                lines.push(Line::raw(""));
                lines.push(text_line(
                    fit(&format!("Type it at {}", clean(&shown.service_url)), width),
                    palette,
                ));
                let minutes = ((pairing.expires_at - now_ms).max(0) + 59_999) / 60_000;
                lines.push(muted_line(
                    format!("It works once, for {minutes} more minutes."),
                    palette,
                ));
                lines.push(muted_line("x  Take it back", palette));
            }
            None => {
                lines.push(text_line(
                    "A code is waiting, but it is not shown again after you leave.",
                    palette,
                ));
                lines.push(muted_line("x  Take it back, then g for a new one", palette));
            }
        },
        None => lines.push(muted_line("g  Get a code", palette)),
    }
    if s.pair_busy {
        lines.push(muted_line("One moment.", palette));
    }
    0
}

fn computers(
    lines: &mut Vec<Line<'static>>,
    s: &Settings,
    view: &SettingsView<'_>,
    width: usize,
    now_ms: i64,
    palette: &Palette,
) -> usize {
    lines.push(muted_line(
        fit(
            "Computers this one can show in this window. They are reached through Connect.",
            width,
        ),
        palette,
    ));
    lines.push(Line::raw(""));
    if let Some(error) = s.remotes_error.as_deref() {
        lines.push(Line::from(Span::styled(
            format!("▲ {}", clean(error)),
            amber_style(palette),
        )));
    }
    let mut selected = lines.len();
    let mark = |on: bool| if on { "✓ " } else { "  " };
    let this = format!("{}This computer", mark(view.active_remote.is_none()));
    if s.index == 0 {
        selected = lines.len();
    }
    lines.push(row(s.index == 0, fit(&this, width), palette));
    for (i, remote) in view.remotes.iter().enumerate() {
        let on = view.active_remote == Some(&remote.id);
        let seen = remote
            .last_connected_at
            .map(|at| format!("  last opened {}", ago_words(at, now_ms)))
            .unwrap_or_default();
        if s.index == i + 1 {
            selected = lines.len();
        }
        lines.push(row(
            s.index == i + 1,
            fit(&format!("{}{}{seen}", mark(on), clean(&remote.name)), width),
            palette,
        ));
    }
    if view.remotes.is_empty() {
        lines.push(Line::raw(""));
        lines.push(muted_line(
            "None yet. n adds one with the pairing code it shows.",
            palette,
        ));
    }
    selected
}

/// Settings → Updates: one line of state, then the mode and the two buttons. Plain text: an update
/// never needs the owner, so nothing here is amber.
fn updates(
    lines: &mut Vec<Line<'static>>,
    s: &Settings,
    view: &SettingsView<'_>,
    width: usize,
    now_ms: i64,
    zone: &jiff::tz::TimeZone,
    palette: &Palette,
) -> usize {
    if load_note(lines, &s.updates, "the update state", palette) {
        return 0;
    }
    let Some(status) = s.updates.data.as_ref() else {
        return 0;
    };
    for part in wrap_plain(
        &clean(&crate::updates::state_line(status, now_ms, zone)),
        width.max(1),
    ) {
        lines.push(text_line(part, palette));
    }
    if !status.can_update {
        let why = status
            .why_not
            .as_deref()
            .unwrap_or("It cannot update itself here.");
        for part in wrap_plain(&clean(why), width.max(1)) {
            lines.push(muted_line(part, palette));
        }
    }
    lines.push(Line::raw(""));
    lines.push(bold("Mode", palette));
    for (mode, key) in [
        (UpdateMode::Off, 'o'),
        (UpdateMode::Notify, 'n'),
        (UpdateMode::Auto, 'a'),
    ] {
        let current = if status.mode == mode { "(current)" } else { "" };
        lines.push(text_line(
            fit(
                &format!(
                    "  {key}  {:<10} {:<9} {}",
                    crate::updates::mode_words(mode),
                    current,
                    crate::updates::mode_help(mode)
                ),
                width,
            ),
            palette,
        ));
    }
    lines.push(Line::raw(""));
    if let Some((heading, _)) = crate::updates::settings_whats_new(status, view.api_level) {
        lines.push(text_line(format!("w  {heading}"), palette));
    }
    if view.remote {
        lines.push(muted_line(ON_THE_COMPUTER, palette));
    } else if crate::updates::in_progress(status) || s.update_busy {
        lines.push(muted_line("One moment.", palette));
    } else {
        lines.push(text_line("c  Check now", palette));
        if status.available.is_some() && status.can_update {
            lines.push(text_line("u  Update now. You are asked first.", palette));
        }
    }
    0
}

/// Settings → OpenRouter (`plan/15`): the state in a plain word, no amber, the error as plain text.
fn openrouter(
    lines: &mut Vec<Line<'static>>,
    s: &Settings,
    view: &SettingsView<'_>,
    width: usize,
    now_ms: i64,
    app: &AppState,
    palette: &Palette,
) -> usize {
    use crate::openrouter::{INTRO, OPENCODE_FIRST, state_words};
    for part in wrap_plain(INTRO, width.max(1)) {
        lines.push(muted_line(part, palette));
    }
    lines.push(Line::raw(""));
    if load_note(lines, &s.openrouter, "the OpenRouter key's state", palette) {
        return 0;
    }
    let Some(status) = s.openrouter.data.as_ref() else {
        return 0;
    };
    lines.push(text_line(format!("Key  {}", state_words(status)), palette));
    if let Some(at) = status.verified_at {
        lines.push(muted_line(
            format!("Last verified {}.", crate::state::ago_words(at, now_ms)),
            palette,
        ));
    }
    if let Some(error) = status.error.as_deref() {
        for part in wrap_plain(&clean(error), width.max(1)) {
            lines.push(text_line(part, palette));
        }
    }
    lines.push(Line::raw(""));
    if view.remote {
        lines.push(muted_line(
            "Do this on the computer itself. You can see whether a key is set from here, and not change it.",
            palette,
        ));
    } else if s.openrouter_busy {
        lines.push(muted_line("One moment.", palette));
    } else if status.key.set {
        lines.push(text_line("t  Test key", palette));
        lines.push(text_line("s  Replace key", palette));
        lines.push(text_line("x  Remove key. You are asked first.", palette));
    } else {
        lines.push(text_line("s  Add your key", palette));
    }
    let routes = app.settings.tools.data.as_ref().is_some_and(|tools| {
        tools
            .iter()
            .any(|t| crate::openrouter::routes(t.harness) && t.state == HarnessState::Connected)
    });
    if !view.remote && app.settings.tools.data.is_some() && !routes {
        lines.push(Line::raw(""));
        lines.push(muted_line(
            fit(
                "Connect Pi or OpenCode in Agent tools to run agents on OpenRouter.",
                width,
            ),
            palette,
        ));
    }
    lines.push(Line::raw(""));
    for part in wrap_plain(OPENCODE_FIRST, width.max(1)) {
        lines.push(muted_line(part, palette));
    }
    0
}

/// Settings → Composio (`ComposioCard.tsx`): the key's state in a plain word, the error as plain
/// text, and from API level 12 whether triggers are on. A remembered computer shows the state.
fn composio(
    lines: &mut Vec<Line<'static>>,
    s: &Settings,
    view: &SettingsView<'_>,
    width: usize,
    now_ms: i64,
    palette: &Palette,
) -> usize {
    use crate::composio::{
        INTRO, REMOTE_NOTE, TRIGGERS_API_LEVEL, key_state_words, triggers_words,
    };
    for part in wrap_plain(INTRO, width.max(1)) {
        lines.push(muted_line(part, palette));
    }
    lines.push(Line::raw(""));
    if load_note(lines, &s.composio, "the Composio key's state", palette) {
        return 0;
    }
    let Some(status) = s.composio.data.as_ref() else {
        return 0;
    };
    lines.push(text_line(
        format!("Key  {}", key_state_words(Some(status))),
        palette,
    ));
    if let Some(at) = status.verified_at {
        lines.push(muted_line(
            format!("Last verified {}.", ago_words(at, now_ms)),
            palette,
        ));
    }
    if let Some(error) = status.error.as_deref() {
        for part in wrap_plain(&clean(error), width.max(1)) {
            lines.push(text_line(part, palette));
        }
    }
    lines.push(Line::raw(""));
    if view.remote {
        for part in wrap_plain(REMOTE_NOTE, width.max(1)) {
            lines.push(muted_line(part, palette));
        }
    } else if s.composio_busy {
        lines.push(muted_line("One moment.", palette));
    } else if status.key.set {
        lines.push(text_line("t  Test key", palette));
        lines.push(text_line("s  Replace key", palette));
        lines.push(text_line("x  Remove key. You are asked first.", palette));
    } else if view.api_level >= crate::composio::COMPOSIO_CLI_API_LEVEL
        && s.composio_cli.as_ref().is_some_and(|cli| cli.offered)
    {
        lines.push(text_line("s  Use a project key instead", palette));
        lines.push(muted_line(
            "   CLI sign-in connects one account per app for tools. Triggers and multiple accounts per app need a project key.",
            palette,
        ));
    } else {
        lines.push(text_line("s  Add your Composio API key", palette));
    }
    if view.api_level >= crate::composio::COMPOSIO_CLI_API_LEVEL
        && let Some(cli) = &s.composio_cli
    {
        lines.push(Line::raw(""));
        let line = match cli.phase {
            zerohead_core::ComposioCliPhase::SignedIn => {
                format!(
                    "Signed in as {}.",
                    cli.email.as_deref().unwrap_or("your Composio account")
                )
            }
            zerohead_core::ComposioCliPhase::Waiting => "Waiting for you to sign in…".to_owned(),
            zerohead_core::ComposioCliPhase::Missing => {
                "Composio's CLI is not installed.".to_owned()
            }
            zerohead_core::ComposioCliPhase::WrongVersion => cli
                .error
                .clone()
                .unwrap_or_else(|| "Composio's CLI is the wrong version.".to_owned()),
            zerohead_core::ComposioCliPhase::Unsupported => {
                "On Windows, Composio uses a project key.".to_owned()
            }
            zerohead_core::ComposioCliPhase::Installing => "Installing Composio's CLI.".to_owned(),
            zerohead_core::ComposioCliPhase::SignedOut => "Not signed in to Composio.".to_owned(),
        };
        for part in wrap_plain(&line, width.max(1)) {
            lines.push(text_line(part, palette));
        }
        if let Some(notice) = &cli.consumer_notice {
            for part in wrap_plain(notice, width.max(1)) {
                lines.push(muted_line(part, palette));
            }
        }
        if !view.remote && cli.offered {
            if cli.phase == zerohead_core::ComposioCliPhase::Missing {
                lines.push(text_line("i  Turn on Composio", palette));
            }
            if matches!(
                cli.phase,
                zerohead_core::ComposioCliPhase::SignedOut
                    | zerohead_core::ComposioCliPhase::WrongVersion
            ) {
                lines.push(text_line("l  Sign in", palette));
            }
            if cli.phase == zerohead_core::ComposioCliPhase::Waiting {
                lines.push(text_line("o  Cancel", palette));
            }
            if cli.phase == zerohead_core::ComposioCliPhase::SignedIn {
                lines.push(text_line("o  Sign out", palette));
            }
        }
    }
    if view.api_level >= TRIGGERS_API_LEVEL && status.key.set {
        let triggers = &status.triggers;
        lines.push(Line::raw(""));
        lines.push(text_line("Triggers", palette));
        for part in wrap_plain(triggers_words(triggers), width.max(1)) {
            lines.push(muted_line(part, palette));
        }
        if !view.remote && !s.composio_busy {
            if triggers.on {
                lines.push(text_line(
                    "g  Turn off triggers. You are asked first.",
                    palette,
                ));
            } else if triggers.linked {
                lines.push(text_line("g  Turn on triggers", palette));
            }
        }
    }
    0
}

fn state_words(tool: &HarnessInfo) -> &'static str {
    match tool.state {
        HarnessState::Connected if tool.missing => "connected, program missing",
        HarnessState::Connected => "connected",
        HarnessState::NotConnected => "not connected",
        HarnessState::NotInstalled => "not installed",
    }
}

fn tools(
    lines: &mut Vec<Line<'static>>,
    s: &Settings,
    catalogs: &crate::models::ModelCatalogs,
    view: &SettingsView<'_>,
    width: usize,
    palette: &Palette,
) -> usize {
    lines.push(muted_line(
        fit(
            "Only a connected tool runs agents. Install, then connect it on purpose.",
            width,
        ),
        palette,
    ));
    lines.push(Line::raw(""));
    if load_note(lines, &s.tools, "the agent tools", palette) {
        return 0;
    }
    let tools = s.tools.data.clone().unwrap_or_default();
    let mut selected = lines.len();
    for (i, tool) in tools.iter().enumerate() {
        let version = tool
            .version
            .as_deref()
            .map(|v| format!("  {}", clean(v)))
            .unwrap_or_default();
        if i == s.index {
            selected = lines.len();
        }
        let label = format!("{:<12} {}{version}", clean(&tool.label), state_words(tool));
        let line = if tool.state != HarnessState::Connected && i != s.index {
            Line::from(Span::styled(
                format!("  {}", fit(&label, width.saturating_sub(2))),
                amber_style(palette),
            ))
        } else {
            row(i == s.index, fit(&label, width), palette)
        };
        lines.push(line);
    }
    if let Some(tool) = s.selected_tool() {
        lines.push(Line::raw(""));
        lines.push(bold(&clean(&tool.label), palette));
        if let Some(path) = tool.path.as_deref() {
            lines.push(muted_line(
                fit(&format!("Program  {}", clean(path)), width),
                palette,
            ));
        }
        if let Some(check) = tool.check.as_ref() {
            let sign = match check.sign_in {
                SignIn::SignedIn => "signed in",
                SignIn::NotSignedIn => "not signed in",
                SignIn::Unknown => "sign-in not known",
            };
            lines.push(muted_line(format!("Last check  {sign}"), palette));
            if let Some(note) = check.note.as_deref() {
                lines.push(muted_line(fit(&clean(note), width), palette));
            }
            if let Some(problem) = check.problem.as_deref() {
                lines.push(Line::from(Span::styled(
                    format!("▲ {}", fit(&clean(problem), width.saturating_sub(2))),
                    amber_style(palette),
                )));
            }
        }
        match tool.state {
            HarnessState::NotInstalled => {
                if tool.install.supported {
                    lines.push(muted_line(
                        "i  Install. You see the command first.",
                        palette,
                    ));
                } else {
                    lines.push(muted_line(
                        "zerohead cannot run this installer here. Install it yourself, then p.",
                        palette,
                    ));
                }
                lines.push(muted_line("p  Connect a program from its path", palette));
            }
            HarnessState::NotConnected => lines.push(text_line(
                "No agent runs through it until you connect it. o connects.",
                palette,
            )),
            HarnessState::Connected => {
                if let Some(summary) = catalogs.tier_summary(tool.harness) {
                    lines.push(muted_line(
                        fit(&format!("Models  {}", clean(&summary)), width),
                        palette,
                    ));
                }
                if let Some(problem) = catalogs.catalog_problem(tool.harness) {
                    lines.push(Line::from(Span::styled(
                        format!("▲ {}", fit(&clean(problem), width.saturating_sub(2))),
                        amber_style(palette),
                    )));
                }
                if view.api_level >= crate::models::MODEL_CATALOG_API_LEVEL {
                    lines.push(muted_line(
                        "c  Check   r  Refresh models   d  Disconnect",
                        palette,
                    ));
                }
            }
        }
        if let Some(run) = tool.install.run.as_ref() {
            let words = match run.state {
                InstallState::Running => "Installing…",
                InstallState::Succeeded => "Installed.",
                InstallState::Failed => "The install failed.",
            };
            lines.push(text_line(words, palette));
            if let Some(error) = run.error.as_deref() {
                for part in wrap_plain(&clean(error), width.max(1)) {
                    lines.push(muted_line(part, palette));
                }
            }
            for out in run.output.iter().rev().take(4).rev() {
                lines.push(muted_line(fit(&clean(out), width), palette));
            }
        }
        if s.busy_tool == Some(tool.harness) {
            lines.push(muted_line("One moment.", palette));
        }
    }
    selected
}

fn export_bundle(
    lines: &mut Vec<Line<'static>>,
    s: &Settings,
    view: &SettingsView<'_>,
    width: usize,
    palette: &Palette,
) -> usize {
    let Some((_, company_name)) = &s.export_company else {
        lines.push(muted_line(
            "Open or create a company first to export it as a portable bundle.",
            palette,
        ));
        return 0;
    };
    lines.push(text_line(
        fit(&format!("Company  {}", clean(company_name)), width),
        palette,
    ));
    lines.push(muted_line(
        "Exports structure, instructions, routines, teams, skills and memory.",
        palette,
    ));
    lines.push(muted_line(
        "Strips API keys, connectors, triggers, project paths, runs and spend.",
        palette,
    ));
    lines.push(Line::raw(""));
    if !load_note(lines, &s.export_preview, "the bundle preview", palette)
        && let Some(out) = s.export_preview.data.as_ref()
    {
        let p = &out.preview;
        lines.push(text_line(
            format!(
                "Includes  {} agents · {} teams · {} routines · {} memory pages",
                p.agents.len(),
                p.teams.len(),
                p.routines.len(),
                p.memory_page_count
            ),
            palette,
        ));
        lines.push(muted_line(
            format!(
                "Stripped  {} secrets · {} connectors · {} archived · {} runtime rows",
                out.stripped_counts.secrets_stripped,
                out.stripped_counts.connectors_stripped,
                out.stripped_counts.archived_agents_stripped,
                out.stripped_counts.runtime_rows_stripped
            ),
            palette,
        ));
        if !out.warnings.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled(
                format!(
                    "▲ {} potential secret pattern(s) found:",
                    out.warnings.len()
                ),
                amber_style(palette),
            )));
            for w in out.warnings.iter().take(6) {
                lines.push(muted_line(
                    fit(&format!("  {} line {} ({})", w.path, w.line, w.kind), width),
                    palette,
                ));
            }
        }
    }
    lines.push(Line::raw(""));
    lines.push(text_line(
        format!(
            "Strict check  {}  (s to toggle)",
            if s.export_strict {
                "on — block on secret warnings"
            } else {
                "off — warn only"
            }
        ),
        palette,
    ));
    if let Some(path) = s.export_last_path.as_deref() {
        lines.push(muted_line(
            fit(&format!("Last exported  {}", clean(path)), width),
            palette,
        ));
    }
    lines.push(Line::raw(""));
    if view.remote {
        for part in wrap_plain(crate::settings::ON_THE_COMPUTER, width.max(1)) {
            lines.push(muted_line(part, palette));
        }
    } else if s.export_busy {
        lines.push(muted_line("Exporting…", palette));
    } else {
        lines.push(text_line("e  Export .zerohead.tar.gz or folder", palette));
    }
    0
}

fn chat_bridge(
    lines: &mut Vec<Line<'static>>,
    s: &Settings,
    view: &SettingsView<'_>,
    width: usize,
    palette: &Palette,
) -> usize {
    for part in wrap_plain(
        "Messages sent over Telegram, Slack, or WhatsApp are readable by those platforms (not end-to-end encrypted like Connect). Turn on Titles only to omit body snippets.",
        width.max(1),
    ) {
        lines.push(muted_line(part, palette));
    }
    lines.push(Line::raw(""));
    if let Some(error) = s.chat.error.as_deref() {
        lines.push(Line::from(Span::styled(
            fit(&clean(error), width),
            amber_style(palette),
        )));
        return 0;
    }
    let Some(status) = s.chat.data.as_ref() else {
        lines.push(muted_line("Loading chat bridge status…", palette));
        return 0;
    };
    let mut selected = lines.len();
    for (i, ch) in status.channels.iter().enumerate() {
        let state = match ch.state {
            zerohead_core::ChatConnectionState::Connected => match ch.paired_label.as_deref() {
                Some(peer) => format!("connected ({})", clean(peer)),
                None => "connected".into(),
            },
            zerohead_core::ChatConnectionState::AwaitingPair => "awaiting pair".into(),
            zerohead_core::ChatConnectionState::Error => "error".into(),
            zerohead_core::ChatConnectionState::Disconnected => {
                if ch.token_set {
                    "paused".into()
                } else {
                    "not set up".into()
                }
            }
        };
        let privacy = if ch.config.titles_only {
            "titles only"
        } else {
            "snippets"
        };
        let label = format!(
            "{:<10} {:<24} {}",
            ch.platform.display_name(),
            state,
            privacy
        );
        if i == s.index {
            selected = lines.len();
        }
        lines.push(row(i == s.index, fit(&label, width), palette));
        if let Some(err) = ch.last_error.as_deref() {
            lines.push(Line::from(Span::styled(
                fit(&format!("    {}", clean(err)), width),
                amber_style(palette),
            )));
        }
    }
    if view.api_level >= CHAT_VOICE_NOTES_API_LEVEL {
        lines.push(Line::raw(""));
        if let Some(ch) = status.channels.get(s.index) {
            let confirm = if ch.config.voice_confirm_first {
                "On"
            } else {
                "Off"
            };
            let target = match ch.config.voice_target {
                zerohead_core::ChatVoiceTarget::Task => "Task",
                zerohead_core::ChatVoiceTarget::Note => "Note",
                zerohead_core::ChatVoiceTarget::NoteAndTask => "Note + task",
            };
            lines.push(text_line(
                fit(&format!("Confirm voice notes: {confirm}"), width),
                palette,
            ));
            lines.push(text_line(
                fit(&format!("Voice notes target: {target}"), width),
                palette,
            ));
        }
        for part in wrap_plain(
            "Voice notes target applies when confirmation is off. Voice transcription mode and API key are configured in Settings → Tools & integrations → Voice.",
            width.max(1),
        ) {
            lines.push(muted_line(part, palette));
        }
    }
    if let Some((platform, pair)) = s.chat_pair_code.as_ref() {
        lines.push(Line::raw(""));
        lines.push(bold(
            &format!("{} pairing code", platform.display_name()),
            palette,
        ));
        lines.push(text_line(
            fit(&format!("Send in a private DM: /pair {}", pair.code), width),
            palette,
        ));
    }
    if view.remote {
        lines.push(Line::raw(""));
        for part in wrap_plain(
            "You can pause or unpair a channel remotely. Saving tokens, starting pairing, or changing options must be done on the computer itself.",
            width.max(1),
        ) {
            lines.push(muted_line(part, palette));
        }
    } else if s.chat_busy {
        lines.push(Line::raw(""));
        lines.push(muted_line("Working…", palette));
    }
    selected
}

// ---- A form ------------------------------------------------------------------------

pub fn render_form(frame: &mut Frame, form: &Form<AddKind>, palette: &Palette) {
    let area = frame.area();
    let width = area.width.saturating_sub(4).clamp(30, 70);
    let intro_rows = wrap_plain(&clean(&form.intro), usize::from(width.saturating_sub(4))).len();
    let height = u16::try_from(intro_rows + form.fields.len() * 3 + 7)
        .unwrap_or(u16::MAX)
        .min(area.height.saturating_sub(2));
    let popup = centered(width, height, area);
    frame.render_widget(Clear, popup);
    let block = popup_block(format!(" {} ", clean(&form.title)), palette);
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    let w = usize::from(inner.width);
    let mut lines: Vec<Line<'static>> = Vec::new();
    for part in wrap_plain(&clean(&form.intro), w.max(1)) {
        lines.push(muted_line(part, palette));
    }
    lines.push(Line::raw(""));
    for (i, field) in form.fields.iter().enumerate() {
        let focused = form.focus == i;
        let label = match field.hint {
            Some(hint) => format!("{} ({hint})", field.label),
            None => field.label.to_owned(),
        };
        // Wrapped here, so the rows of the form are counted as they are drawn.
        for part in wrap_plain(&label, w.max(1)) {
            lines.push(field_label(&part, focused, palette));
        }
        lines.push(match &field.kind {
            FieldKind::Text { value, .. } => {
                input_value(&fit(value, w.saturating_sub(4)), "", focused, palette)
            }
            FieldKind::Secret { buf, reveal } => {
                let shown = if *reveal {
                    buf.reveal().to_owned()
                } else {
                    "•".repeat(buf.len().min(w.saturating_sub(4)))
                };
                input_value(&shown, "", focused, palette)
            }
            FieldKind::Pick { options, index } => {
                picker_value(options.get(*index).copied().unwrap_or(""), focused, palette)
            }
        });
    }
    lines.push(Line::raw(""));
    let label = if form.submitting {
        form.busy_label
    } else {
        form.submit_label
    };
    lines.push(Line::from(vec![
        button(label, form.on_send(), palette),
        Span::raw("  "),
        button("Cancel", form.on_close(), palette),
    ]));
    if let Some(error) = form.error.as_deref() {
        lines.push(Line::raw(""));
        for part in wrap_plain(&clean(error), w.max(1)) {
            lines.push(Line::from(Span::styled(part, amber_style(palette))));
        }
    }
    let _ = (muted_style, secondary_style);
    // What the service answered is the last thing in the form. On a terminal too short for all
    // of it the top rows give way, so the answer is never the part that is cut off.
    let over = lines.len().saturating_sub(usize::from(inner.height));
    let scroll = if form.error.is_some() {
        u16::try_from(over).unwrap_or(u16::MAX)
    } else {
        0
    };
    paint_on(frame, inner, lines, scroll, palette.raised_bg);
}
