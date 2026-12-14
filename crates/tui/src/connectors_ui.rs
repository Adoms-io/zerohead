//! Drawing for Connectors (Milestone 7). Text that comes from an outside server (a tool's
//! description, a call's summary) goes through `clean` and is cut; a credential is a row of
//! dots and a count, never its characters. Amber only for what needs the owner (a call that
//! waits on an approval); no red, green, blue or water.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Clear;
use zerohead_core::Agent;
use zerohead_core::connectors::{
    Connector, ConnectorApproval, ConnectorAuth, ConnectorCall, ConnectorCallStatus,
};

use crate::connectors::{
    AUTH_CHOICES, AddFlow, AddFocus, AddStep, CONNECTOR_TOOL_CONTROLS_API_LEVEL, CallLog,
    ConnOverlay, Connectors, DetailRow, GrantFocus, GrantForm, Masked, ReplaceFocus, ReplaceForm,
    TestState, call_status_label, cap_outside_text, describe_approval, describe_auth,
    describe_scope, describe_test_failure, partitioned_tools,
};
use crate::memory_ui::{
    amber_style, bold, button, centered, clean, field_label, fit, input_value, inset, into_view,
    muted_line, muted_style, paint, paint_on, picker_value, popup_block, secondary_style,
    text_line, text_style, wrap_plain,
};
use crate::spending_ui::paint_split;
use crate::state::{AppState, ConnectionStatus, ago_words};
use crate::theme::Palette;

pub fn render(frame: &mut Frame, area: Rect, app: &AppState, now_ms: i64, palette: &Palette) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let c = &app.connectors;
    let width = usize::from(area.width);
    let connected = matches!(app.connection, ConnectionStatus::Connected);
    if !app.company_data.loaded || (c.list.is_none() && c.list_error.is_none()) {
        let lines = if connected {
            vec![
                bold("One moment.", palette),
                Line::raw(""),
                muted_line("Loading connectors.", palette),
            ]
        } else {
            vec![
                bold("Connectors", palette),
                Line::raw(""),
                muted_line(
                    "Not connected to zerohead yet, so there is nothing to show.",
                    palette,
                ),
            ]
        };
        paint(frame, area, lines, 0, palette);
        return;
    }
    if let Some(connector) = c.open_connector() {
        if crate::composio_app::is_composio(connector)
            && app.api_level >= crate::composio::COMPOSIO_API_LEVEL
        {
            crate::composio_ui::detail(frame, area, app, connector, now_ms, palette);
        } else {
            detail(frame, area, app, connector, now_ms, palette);
        }
    } else {
        list(frame, area, app, width, now_ms, palette);
    }
    if let Some(overlay) = c.overlay.as_ref() {
        match overlay {
            ConnOverlay::Add(flow) => render_add(frame, flow, app, palette),
            ConnOverlay::Grant(form) => {
                render_grant(frame, form, c, &app.company_data.agents, palette)
            }
            ConnOverlay::Replace(form) => render_replace(frame, form, c, palette),
            ConnOverlay::Confirm(confirm) => crate::confirm::render(frame, confirm, palette),
            ConnOverlay::TriggerTypes(pick) => {
                crate::composio_ui::render_types(frame, pick, palette)
            }
            ConnOverlay::Trigger(form) => {
                crate::composio_ui::render_trigger_form(frame, form, palette)
            }
        }
    }
}

pub fn keybar(app: &AppState) -> String {
    let c = &app.connectors;
    match c.overlay.as_ref() {
        Some(ConnOverlay::Add(flow)) => {
            let search = app.api_level >= crate::composio::COMPOSIO_API_LEVEL
                && app
                    .settings
                    .composio
                    .data
                    .as_ref()
                    .is_some_and(|s| s.key.set);
            return match flow.step {
                AddStep::Choose if flow.searching => {
                    "Type to search  Enter Search  Esc Stop".into()
                }
                AddStep::Choose if search => {
                    "j/k Move  Enter Choose  / Search Composio apps  Esc Cancel".into()
                }
                AddStep::Choose
                    if app.api_level >= crate::composio::COMPOSIO_API_LEVEL
                        && app.settings.composio.data.is_none()
                        && app.settings.composio.error.is_some()
                        && !app.settings.composio.loading =>
                {
                    "j/k Move  Enter Choose  r Try again  Esc Cancel".into()
                }
                AddStep::Choose => "j/k Move  Enter Choose  Esc Cancel".into(),
                AddStep::Fields | AddStep::App => {
                    "Tab Next  ←/→ Change  Enter Press  Esc Back".into()
                }
            };
        }
        Some(ConnOverlay::Grant(form)) => {
            return if form.picker.is_some() && form.focus == GrantFocus::Tools {
                "↑/↓ Move  Space Pick  Ctrl-A Read-only  Ctrl-X Clear  type Filter  Tab Next".into()
            } else {
                "Tab Next  ←/→ Change  Enter Press  Esc Cancel".into()
            };
        }
        Some(ConnOverlay::TriggerTypes(_)) => return "j/k Move  Enter Choose  Esc Cancel".into(),
        Some(ConnOverlay::Trigger(_)) => {
            return "Tab Next  ←/→ Change  Enter Next field  Esc Cancel".into();
        }
        Some(ConnOverlay::Replace(_)) => {
            return "Tab Next  Enter Press  Esc Cancel".into();
        }
        Some(ConnOverlay::Confirm(_)) => return "Tab Move  Enter Press  Esc Go back".into(),
        None => {}
    }
    if let Some(connector) = c.open_connector().filter(|k| {
        crate::composio_app::is_composio(k) && app.api_level >= crate::composio::COMPOSIO_API_LEVEL
    }) {
        crate::composio_ui::detail_keybar(app, connector)
    } else if c.open.is_some() {
        let granular = app.api_level < CONNECTOR_TOOL_CONTROLS_API_LEVEL
            || app.company_data.granular_connector_access_company == Some(true);
        if app.api_level >= CONNECTOR_TOOL_CONTROLS_API_LEVEL {
            if granular {
                "Esc Back  t Test  v Descriptions  e Enable/Disable  E All on  X All off  Space Approval  g Grant  x Revoke  D Remove  L Older calls".into()
            } else {
                "Esc Back  t Test  v Descriptions  e Enable/Disable  E All on  X All off  Space Approval  D Remove  L Older calls".into()
            }
        } else {
            "Esc Back  t Test  v Descriptions  Space Approval  g Grant  x Revoke  D Remove  L Older calls".into()
        }
    } else if app.api_level >= CONNECTOR_TOOL_CONTROLS_API_LEVEL {
        if app.company_data.granular_connector_access_company == Some(true) {
            "j/k Move  Enter Open  n New connector  G Granular off  U Toggle all-agents  x Remove  r Reload".into()
        } else {
            "j/k Move  Enter Open  n New connector  G Granular on  x Remove  r Reload".into()
        }
    } else {
        "j/k Move  Enter Open  n New connector  x Remove  r Reload".into()
    }
}

pub(crate) fn row_line(selected: bool, label: String, palette: &Palette) -> Line<'static> {
    let style = if selected {
        text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        text_style(palette)
    };
    let mark = if selected { "▸ " } else { "  " };
    Line::from(vec![Span::styled(format!("{mark}{label}"), style)])
}

fn credential_words(connector: &Connector) -> &'static str {
    match (&connector.auth, connector.credential_set) {
        (zerohead_core::connectors::ConnectorAuth::None, _) => "no credential needed",
        (_, true) => "credential saved",
        (_, false) => "credential missing",
    }
}

/// "no agent may use it", "1 agent may use it" (`ConnectorsPage.tsx`).
fn who_may_use(grants: usize) -> String {
    match grants {
        0 => "no agent may use it".into(),
        1 => "1 agent may use it".into(),
        n => format!("{n} agents may use it"),
    }
}

/// The month's Composio calls, shown when the app shows them (`showMonthlyCalls`): at level 11,
/// once `composio.accounts` has answered, and when a key is set, an app is added or a call was
/// made.
fn monthly_calls(app: &AppState) -> Option<i64> {
    if app.api_level < crate::composio::COMPOSIO_API_LEVEL {
        return None;
    }
    let count = app
        .connectors
        .app
        .accounts
        .as_ref()?
        .done()?
        .calls_this_month;
    let key_set = app
        .settings
        .composio
        .data
        .as_ref()
        .is_some_and(|s| s.key.set);
    let has_app = app
        .connectors
        .list
        .iter()
        .flatten()
        .any(crate::composio_app::is_composio);
    (key_set || has_app || count > 0).then_some(count)
}

fn list(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    width: usize,
    _now_ms: i64,
    palette: &Palette,
) {
    let c = &app.connectors;
    let mut head = vec![
        bold("Connectors", palette),
        muted_line(
            fit(
                "Outside servers agents can use, only where you grant access.",
                width,
            ),
            palette,
        ),
    ];
    if let Some(count) = monthly_calls(app) {
        head.push(muted_line(
            crate::composio::describe_monthly_calls(count),
            palette,
        ));
    }
    if app.api_level >= CONNECTOR_TOOL_CONTROLS_API_LEVEL {
        let granular_line = if app.company_data.granular_connector_access_company == Some(true) {
            let all_agents = match app.company_data.use_all_connectors_company {
                Some(true) => "on",
                Some(false) => "off",
                None => "…",
            };
            format!(
                "Granular control: on (every agent: {all_agents})  ·  G off  U toggle all-agents"
            )
        } else {
            "Granular control: off (all agents)  ·  Press G to turn on".into()
        };
        head.push(muted_line(fit(&granular_line, width), palette));
    }
    if let Some(notice) = app.status_notice.as_deref() {
        head.push(text_line(fit(&clean(notice), width), palette));
    }
    head.push(Line::raw(""));
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(error) = c.list_error.as_deref() {
        lines.push(text_line(
            fit(&format!("▲ {}  Press r to try again.", clean(error)), width),
            palette,
        ));
        lines.push(Line::raw(""));
    }
    let list = c.list.as_deref().unwrap_or(&[]);
    if list.is_empty() && c.list_error.is_none() {
        lines.push(bold("No connectors yet", palette));
        for row in wrap_plain(
            "A connector lets agents use a service outside zerohead, such as GitHub. You keep the credential, choose which agents may use it, and decide which calls need your approval. Press n to add one.",
            width,
        ) {
            lines.push(muted_line(row, palette));
        }
    }
    let mut selected_at = 0;
    for (i, connector) in list.iter().enumerate() {
        let selected = i == c.index;
        if selected {
            selected_at = lines.len();
        }
        let grants = c.grant_count(&connector.id);
        let default_all_access = app.api_level >= CONNECTOR_TOOL_CONTROLS_API_LEVEL
            && app.company_data.granular_connector_access_company != Some(true);
        let access_label = if default_all_access {
            if connector.enabled {
                "all agents".to_owned()
            } else {
                "switched off".to_owned()
            }
        } else {
            who_may_use(grants)
        };
        let disabled_suffix = if !connector.disabled_tools.is_empty() {
            format!(
                "  ·  {} tool{} disabled",
                connector.disabled_tools.len(),
                if connector.disabled_tools.len() == 1 {
                    ""
                } else {
                    "s"
                }
            )
        } else {
            String::new()
        };
        let composio = connector
            .composio
            .as_ref()
            .filter(|_| app.api_level >= crate::composio::COMPOSIO_API_LEVEL);
        lines.push(row_line(
            selected,
            fit(
                &format!(
                    "{}  ({}){}",
                    clean(&connector.name),
                    connector.slug,
                    if connector.enabled {
                        ""
                    } else {
                        "  · switched off"
                    }
                ),
                width.saturating_sub(2),
            ),
            palette,
        ));
        if let Some(composio) = composio {
            // As the app: "Composio", the account's state (amber only when expired), who may
            // use it, then the toolkit and its pinned version.
            let state = crate::composio::describe_account_status(composio.account_status);
            let expired =
                composio.account_status == zerohead_core::composio::ComposioAccountStatus::Expired;
            lines.push(Line::from(vec![
                Span::styled("    Composio  ·  ", muted_style(palette)),
                Span::styled(
                    state,
                    if expired {
                        amber_style(palette)
                    } else {
                        muted_style(palette)
                    },
                ),
                Span::styled(
                    fit(
                        &format!("  ·  {access_label}{disabled_suffix}"),
                        width.saturating_sub(state.chars().count() + 17),
                    ),
                    muted_style(palette),
                ),
            ]));
            lines.push(muted_line(
                fit(
                    &format!(
                        "    Toolkit {} · pinned {}",
                        clean(&composio.toolkit),
                        clean(&composio.version)
                    ),
                    width,
                ),
                palette,
            ));
            continue;
        }
        lines.push(muted_line(
            fit(
                &format!(
                    "    {}  ·  {access_label}{disabled_suffix}",
                    credential_words(connector),
                ),
                width,
            ),
            palette,
        ));
        lines.push(muted_line(
            fit(&format!("    {}", clean(&connector.url)), width),
            palette,
        ));
    }
    if let Some(error) = c.presets_error.as_deref() {
        lines.push(Line::raw(""));
        lines.push(muted_line(
            fit(
                &format!("Presets could not be loaded: {}", clean(error)),
                width,
            ),
            palette,
        ));
    }
    let body_height = area
        .height
        .saturating_sub(u16::try_from(head.len()).unwrap_or(u16::MAX));
    let scroll = into_view(selected_at, body_height, 3);
    paint_split(frame, area, head, lines, scroll, palette);
}

fn detail(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    connector: &Connector,
    now_ms: i64,
    palette: &Palette,
) {
    let c = &app.connectors;
    let width = usize::from(area.width);
    // Grants and calls are records: an archived agent's grant stays (inert), a deleted one's calls too.
    let agents = &app.company_data.known_agents();
    let mut head = vec![
        Line::from(vec![
            Span::styled(
                clean(&connector.name),
                text_style(palette).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("  ({})", connector.slug), muted_style(palette)),
        ]),
        muted_line(fit(&format!("  {}", clean(&connector.url)), width), palette),
    ];
    if let Some(notice) = app.status_notice.as_deref() {
        head.push(text_line(fit(&clean(notice), width), palette));
    }
    head.push(Line::raw(""));
    let mut lines: Vec<Line<'static>> = Vec::new();
    let kv = |k: &str, v: String| {
        Line::from(vec![
            Span::styled(format!("{k:<15}"), muted_style(palette)),
            Span::styled(fit(&v, width.saturating_sub(15)), text_style(palette)),
        ])
    };
    lines.push(kv(
        "Sign-in",
        format!(
            "{}, {}",
            describe_auth(&connector.auth),
            credential_words(connector)
        ),
    ));
    lines.push(kv(
        "Switched on",
        if connector.enabled {
            "yes".into()
        } else {
            "no".into()
        },
    ));
    for row in wrap_plain(&describe_approval(&connector.approval), width) {
        lines.push(muted_line(row, palette));
    }
    if app.company_data.outside_calls_need_approval_company == Some(false) {
        for row in wrap_plain(
            "Outside tool calls run without asking you for approval.",
            width,
        ) {
            lines.push(muted_line(row, palette));
        }
    }
    let mut keys = vec![if connector.enabled {
        "o turns it off"
    } else {
        "o turns it on"
    }];
    if connector.auth != ConnectorAuth::None {
        keys.push("C replaces the credential");
    }
    if connector.approval != ConnectorApproval::Always {
        keys.push("A makes every tool ask first");
    }
    for row in wrap_plain(&format!("{}.", keys.join(", ")), width) {
        lines.push(muted_line(row, palette));
    }
    lines.push(Line::raw(""));

    let rows = c.detail_rows();
    let mut selected_at = 0;
    let mut selected_rows = 1;

    // Test and tools
    lines.push(bold("Tools", palette));
    match c.tests.get(&connector.id) {
        None => lines.push(muted_line(
            "Not tested yet. Press t to connect, list the tools and check the credential.",
            palette,
        )),
        Some(TestState::Running) => lines.push(muted_line(
            "Testing… this can take up to 30 seconds.",
            palette,
        )),
        Some(TestState::Failed(message)) => lines.push(text_line(
            fit(
                &format!("▲ {}  Press t to try again.", clean(message)),
                width,
            ),
            palette,
        )),
        Some(TestState::Done(result)) => {
            if let Some(error) = result.error.as_ref() {
                for row in wrap_plain(
                    &format!(
                        "▲ {}",
                        describe_test_failure(&error.kind, &cap_outside_text(&error.detail, 200))
                    ),
                    width,
                ) {
                    lines.push(text_line(row, palette));
                }
            } else {
                lines.push(muted_line(
                    format!(
                        "Connected. {} tool{}.{}",
                        result.tools.len(),
                        if result.tools.len() == 1 { "" } else { "s" },
                        if result.skipped_total > 0 {
                            format!(" {} not passed on.", result.skipped_total)
                        } else {
                            String::new()
                        }
                    ),
                    palette,
                ));
            }
            if let Some((at, span)) = tool_lines(
                &mut lines,
                app,
                connector,
                &result.tools,
                &rows,
                width,
                palette,
            ) {
                selected_at = at;
                selected_rows = span;
            }
            for skipped in &result.skipped {
                lines.push(muted_line(
                    fit(
                        &format!(
                            "  not passed on: {} ({})",
                            clean(&skipped.name),
                            cap_outside_text(&skipped.reason, 100)
                        ),
                        width,
                    ),
                    palette,
                ));
            }
        }
    }
    lines.push(Line::raw(""));

    // Grants
    if let Some(at) = grant_lines(&mut lines, app, connector, agents, &rows, width, palette) {
        selected_at = at;
        selected_rows = 1;
    }
    lines.push(Line::raw(""));

    // Calls
    lines.push(bold("Recent calls", palette));
    match c.calls.get(&connector.id) {
        None => lines.push(muted_line("Loading calls…", palette)),
        Some(log) => lines.extend(call_lines(log, agents, width, now_ms, palette)),
    }
    let body_height = area
        .height
        .saturating_sub(u16::try_from(head.len()).unwrap_or(u16::MAX));
    let scroll = into_view(selected_at, body_height, selected_rows);
    paint_split(frame, area, head, lines, scroll, palette);
}

/// Renders a connector's tools grouped under Read tools and Write tools, hiding descriptions
/// until `v` is toggled on, and showing `[disabled]` tags at API level >= 41.
pub(crate) fn tool_lines(
    lines: &mut Vec<Line<'static>>,
    app: &AppState,
    connector: &Connector,
    tools: &[zerohead_core::connectors::ConnectorToolInfo],
    rows: &[DetailRow],
    width: usize,
    palette: &Palette,
) -> Option<(usize, usize)> {
    let c = &app.connectors;
    let supports_controls = app.api_level >= CONNECTOR_TOOL_CONTROLS_API_LEVEL;
    let (read_tools, write_tools) = partitioned_tools(tools);
    let mut selected_info = None;

    let mut render_group =
        |title: &str, group: &[&zerohead_core::connectors::ConnectorToolInfo]| {
            if group.is_empty() {
                return;
            }
            let enabled_in_group = group
                .iter()
                .filter(|t| !connector.disabled_tools.contains(&t.name))
                .count();
            let heading = if supports_controls {
                format!("{title} ({enabled_in_group}/{} enabled)", group.len())
            } else {
                format!("{title} ({})", group.len())
            };
            lines.push(muted_line(heading, palette));
            for tool in group {
                let selected =
                    rows.get(c.detail_index) == Some(&DetailRow::Tool(tool.name.clone()));
                let before = lines.len();
                let disabled = supports_controls && connector.disabled_tools.contains(&tool.name);
                let needs = connector.approval.needs_approval(&tool.name);
                let status_tag = if disabled { "  [disabled]" } else { "" };
                let approval_text = if needs {
                    "asks you first"
                } else {
                    "no approval needed"
                };
                lines.push(row_line(
                    selected,
                    fit(
                        &format!("{}{status_tag}  {approval_text}", clean(&tool.name)),
                        width.saturating_sub(2),
                    ),
                    palette,
                ));
                if c.show_descriptions {
                    let description = cap_outside_text(&clean(&tool.description), 160);
                    lines.push(muted_line(
                        fit(
                            &format!(
                                "    {}",
                                if description.is_empty() {
                                    "No description."
                                } else {
                                    &description
                                }
                            ),
                            width,
                        ),
                        palette,
                    ));
                }
                if selected {
                    selected_info = Some((before, lines.len() - before));
                }
            }
        };

    render_group("Read tools", &read_tools);
    render_group("Write tools", &write_tools);
    selected_info
}

/// "Who may use it": the grants of this connector; the selected one's line, if it is one.
pub(crate) fn grant_lines(
    lines: &mut Vec<Line<'static>>,
    app: &AppState,
    connector: &Connector,
    agents: &[Agent],
    rows: &[DetailRow],
    width: usize,
    palette: &Palette,
) -> Option<usize> {
    let c = &app.connectors;
    let mut selected_at = None;
    lines.push(bold("Who may use it", palette));
    if app.api_level >= CONNECTOR_TOOL_CONTROLS_API_LEVEL
        && app.company_data.granular_connector_access_company != Some(true)
    {
        for row in wrap_plain(
            "All agents can use enabled tools · Press G on Connectors to enable granular control",
            width,
        ) {
            lines.push(muted_line(row, palette));
        }
        return None;
    }
    let grants: Vec<_> = c.grants_of(&connector.id).collect();
    if c.grants.is_none() {
        lines.push(muted_line("Loading access…", palette));
    } else if grants.is_empty() {
        lines.push(muted_line(
            "No agent has access yet. Press g to give one access.",
            palette,
        ));
    }
    for grant in &grants {
        let selected = rows.get(c.detail_index) == Some(&DetailRow::Grant(grant.agent_id.clone()));
        let name = agent_name(agents, &grant.agent_id);
        if selected {
            selected_at = Some(lines.len());
        }
        lines.push(row_line(
            selected,
            fit(
                &format!("{}  ·  {}", name, describe_scope(&grant.scope)),
                width.saturating_sub(2),
            ),
            palette,
        ));
    }
    selected_at
}

pub(crate) fn agent_name(agents: &[Agent], id: &zerohead_core::AgentId) -> String {
    agents.iter().find(|a| &a.id == id).map_or_else(
        || format!("Agent {}", id.as_str().chars().take(8).collect::<String>()),
        |a| clean(&a.name),
    )
}

pub(crate) fn call_lines(
    log: &CallLog,
    agents: &[Agent],
    width: usize,
    now_ms: i64,
    palette: &Palette,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if let Some(error) = log.error.as_deref() {
        lines.push(text_line(
            fit(&format!("▲ {}  Press r to try again.", clean(error)), width),
            palette,
        ));
    }
    if log.loading && log.items.is_empty() {
        lines.push(muted_line("Loading calls…", palette));
    } else if log.loaded && log.items.is_empty() {
        lines.push(muted_line("No calls yet.", palette));
    }
    for call in &log.items {
        lines.push(call_line(call, agents, width, now_ms, palette));
        let summary = cap_outside_text(&clean(&call.arguments_summary), 160);
        let mut detail = Vec::new();
        if !summary.is_empty() {
            detail.push(summary);
        }
        if let Some(why) = call.detail.as_deref().filter(|d| !d.is_empty()) {
            detail.push(cap_outside_text(&clean(why), 160));
        }
        if !detail.is_empty() {
            lines.push(muted_line(
                fit(&format!("    {}", detail.join(" · ")), width),
                palette,
            ));
        }
    }
    if log.next.is_some() {
        lines.push(muted_line(
            if log.loading {
                "Loading older calls…"
            } else {
                "L Load older calls"
            },
            palette,
        ));
    }
    lines
}

fn call_line(
    call: &ConnectorCall,
    agents: &[Agent],
    width: usize,
    now_ms: i64,
    palette: &Palette,
) -> Line<'static> {
    let tool = call.tool.as_deref().unwrap_or(call.exposed_name.as_str());
    let text = format!(
        "  {}  {}  {}  {}{}",
        agent_name(agents, &call.agent_id),
        clean(tool),
        call_status_label(call.status),
        ago_words(call.created_at, now_ms),
        if call.approved {
            "  (you approved it)"
        } else {
            ""
        },
    );
    // Amber only for a call that waits on the owner.
    let style = if call.status == ConnectorCallStatus::NeedsApproval {
        amber_style(palette)
    } else {
        text_style(palette)
    };
    Line::from(Span::styled(fit(&text, width), style))
}

// ---- Overlays ----------------------------------------------------------------

/// Paints a form in a box sized to its content, scrolled so the focused row shows.
pub(crate) fn form_popup(
    frame: &mut Frame,
    title: &str,
    lines: Vec<Line<'static>>,
    focus_row: usize,
    palette: &Palette,
) {
    let area = frame.area();
    let w = area.width.saturating_sub(4).min(68);
    let h = u16::try_from(lines.len() + 4)
        .unwrap_or(u16::MAX)
        .min(area.height);
    let popup = centered(w, h, area);
    frame.render_widget(Clear, popup);
    let block = popup_block(format!(" {title} "), palette);
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let scroll = into_view(focus_row, inner.height, 1);
    paint_on(frame, inner, lines, scroll, palette.raised_bg);
}

pub(crate) fn dots(secret: &Masked) -> String {
    if secret.is_empty() {
        return String::new();
    }
    format!(
        "{}  ({} characters)",
        "•".repeat(secret.len().min(24)),
        secret.len()
    )
}

fn render_add(frame: &mut Frame, flow: &AddFlow, app: &AppState, palette: &Palette) {
    let c = &app.connectors;
    let area = frame.area();
    let inner_w = usize::from(area.width.saturating_sub(4).min(68).saturating_sub(4)).max(1);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut focus_row = 0;
    match flow.step {
        AddStep::Choose => {
            lines.push(muted_line("Choose what to connect.", palette));
            lines.push(Line::raw(""));
            let (rows, at) = crate::composio_ui::choose_lines(flow, c, app, inner_w, palette);
            focus_row = lines.len() + at;
            lines.extend(rows);
        }
        AddStep::App => {
            let (rows, at) = crate::composio_ui::app_step_lines(flow, inner_w, palette);
            focus_row = at;
            lines.extend(rows);
        }
        AddStep::Fields => {
            let ring = flow.ring();
            let focused = |f: AddFocus| flow.focus == f;
            let mut push_field =
                |lines: &mut Vec<Line<'static>>, f: AddFocus, label: &str, value: Line<'static>| {
                    if focused(f) {
                        focus_row = lines.len();
                    }
                    lines.push(field_label(label, focused(f), palette));
                    lines.push(value);
                };
            match &flow.preset {
                Some(preset) => {
                    lines.push(bold(&clean(&preset.name), palette));
                    if !preset.credential.is_empty() {
                        for row in wrap_plain(&clean(&preset.credential), inner_w) {
                            lines.push(muted_line(row, palette));
                        }
                    }
                    if ring.contains(&AddFocus::Server)
                        && let Some(server) = preset.servers.get(flow.server_index)
                    {
                        push_field(
                            &mut lines,
                            AddFocus::Server,
                            "Server",
                            picker_value(&clean(&server.name), focused(AddFocus::Server), palette),
                        );
                    } else if let Some(server) = preset.servers.first() {
                        lines.push(muted_line(format!("  {}", clean(&server.url)), palette));
                    }
                }
                None => {
                    push_field(
                        &mut lines,
                        AddFocus::Name,
                        "Name",
                        input_value(
                            &flow.name,
                            "What you call it",
                            focused(AddFocus::Name),
                            palette,
                        ),
                    );
                    push_field(
                        &mut lines,
                        AddFocus::Slug,
                        "Short name (letters and digits, up to 12)",
                        input_value(
                            &flow.slug,
                            "agents see x_<short name>_<tool>",
                            focused(AddFocus::Slug),
                            palette,
                        ),
                    );
                    push_field(
                        &mut lines,
                        AddFocus::Url,
                        "Address",
                        input_value(&flow.url, "https://…/mcp", focused(AddFocus::Url), palette),
                    );
                    push_field(
                        &mut lines,
                        AddFocus::Auth,
                        "Sign-in",
                        picker_value(
                            AUTH_CHOICES[flow.auth_index],
                            focused(AddFocus::Auth),
                            palette,
                        ),
                    );
                    if ring.contains(&AddFocus::HeaderName) {
                        push_field(
                            &mut lines,
                            AddFocus::HeaderName,
                            "Header name",
                            input_value(
                                &flow.header_name,
                                "X-Api-Key",
                                focused(AddFocus::HeaderName),
                                palette,
                            ),
                        );
                    }
                }
            }
            if flow.needs_credential() {
                let shown = dots(&flow.credential);
                let value = if shown.is_empty() && !focused(AddFocus::Credential) {
                    let text = if flow.credential_sent {
                        "  Type it again."
                    } else {
                        "  Paste or type it. It is hidden and never shown again."
                    };
                    Line::from(Span::styled(text, muted_style(palette)))
                } else {
                    let (prefix, cursor) = if focused(AddFocus::Credential) {
                        ("> ", "_")
                    } else {
                        ("  ", "")
                    };
                    Line::from(Span::styled(
                        format!("{prefix}{shown}{cursor}"),
                        if focused(AddFocus::Credential) {
                            text_style(palette).add_modifier(Modifier::BOLD)
                        } else {
                            secondary_style(palette)
                        },
                    ))
                };
                push_field(&mut lines, AddFocus::Credential, "Credential", value);
            }
            lines.push(Line::raw(""));
            if let Some(error) = flow.error.as_deref() {
                for row in wrap_plain(&format!("▲ {}", clean(error)), inner_w) {
                    lines.push(text_line(row, palette));
                }
            } else if flow.submitting {
                lines.push(muted_line("Adding…", palette));
            }
            if focused(AddFocus::Add) || focused(AddFocus::Back) {
                focus_row = lines.len();
            }
            lines.push(Line::from(vec![
                button("Add connector", focused(AddFocus::Add), palette),
                Span::raw("  "),
                button("Back", focused(AddFocus::Back), palette),
            ]));
        }
    }
    if flow.step == AddStep::Choose
        && let Some(error) = flow.error.as_deref()
    {
        lines.push(Line::raw(""));
        lines.push(text_line(format!("▲ {}", clean(error)), palette));
    }
    form_popup(frame, "Add a connector", lines, focus_row, palette);
}

fn render_grant(
    frame: &mut Frame,
    form: &GrantForm,
    c: &Connectors,
    agents: &[Agent],
    palette: &Palette,
) {
    let area = frame.area();
    let inner_w = usize::from(area.width.saturating_sub(4).min(68).saturating_sub(4)).max(1);
    let name = c
        .list
        .iter()
        .flatten()
        .find(|k| k.id == form.connector_id)
        .map_or("this connector".to_owned(), |k| clean(&k.name));
    let mut lines = vec![muted_line(
        fit(&format!("Let an agent use {name}."), inner_w),
        palette,
    )];
    lines.push(Line::raw(""));
    let mut focus_row = 0;
    let focused = |f: GrantFocus| form.focus == f;
    if focused(GrantFocus::Agent) {
        focus_row = lines.len();
    }
    lines.push(field_label("Agent", focused(GrantFocus::Agent), palette));
    lines.push(picker_value(
        &form
            .agent_index
            .and_then(|i| agents.get(i))
            .map_or("— choose one with ←/→".to_owned(), |a| clean(&a.name)),
        focused(GrantFocus::Agent),
        palette,
    ));
    if focused(GrantFocus::Scope) {
        focus_row = lines.len();
    }
    lines.push(field_label(
        "What it may use",
        focused(GrantFocus::Scope),
        palette,
    ));
    lines.push(picker_value(
        match (form.whole, form.picker.is_some()) {
            (true, _) => "Every tool",
            (false, true) => "Only the tools I pick",
            (false, false) => "Only the tools I name",
        },
        focused(GrantFocus::Scope),
        palette,
    ));
    if !form.whole && form.picker.is_some() {
        if focused(GrantFocus::Tools) {
            focus_row = lines.len();
        }
        lines.push(field_label(
            &format!("Pick tools ({} selected)", form.picked.len()),
            focused(GrantFocus::Tools),
            palette,
        ));
        lines.push(input_value(
            &form.filter,
            "Filter tools…",
            focused(GrantFocus::Tools),
            palette,
        ));
        let shown = form.shown_tools();
        if shown.is_empty() {
            lines.push(muted_line("  No matching tools.", palette));
        }
        for (i, tool) in shown.iter().enumerate() {
            let on_it = focused(GrantFocus::Tools) && i == form.pick_index;
            if on_it {
                focus_row = lines.len();
            }
            let mark = if form.picked.contains(&tool.name) {
                "[x]"
            } else {
                "[ ]"
            };
            lines.push(row_line(
                on_it,
                fit(
                    &format!(
                        "{mark} {}{}",
                        clean(&tool.name),
                        if tool.read_only { "  Read-only" } else { "" }
                    ),
                    inner_w.saturating_sub(2),
                ),
                palette,
            ));
        }
    } else if !form.whole {
        if focused(GrantFocus::Tools) {
            focus_row = lines.len();
        }
        lines.push(field_label(
            "Tools (names, separated by commas)",
            focused(GrantFocus::Tools),
            palette,
        ));
        lines.push(input_value(
            &form.tools,
            "read_file, list_dir",
            focused(GrantFocus::Tools),
            palette,
        ));
    }
    lines.push(Line::raw(""));
    if let Some(error) = form.error.as_deref() {
        for row in wrap_plain(&format!("▲ {}", clean(error)), inner_w) {
            lines.push(text_line(row, palette));
        }
    } else if form.submitting {
        lines.push(muted_line("Granting…", palette));
    }
    if focused(GrantFocus::Grant) || focused(GrantFocus::Cancel) {
        focus_row = lines.len();
    }
    lines.push(Line::from(vec![
        button("Give access", focused(GrantFocus::Grant), palette),
        Span::raw("  "),
        button("Cancel", focused(GrantFocus::Cancel), palette),
    ]));
    form_popup(frame, "Give an agent access", lines, focus_row, palette);
}

fn render_replace(frame: &mut Frame, form: &ReplaceForm, c: &Connectors, palette: &Palette) {
    let area = frame.area();
    let inner_w = usize::from(area.width.saturating_sub(4).min(68).saturating_sub(4)).max(1);
    let name = c
        .list
        .iter()
        .flatten()
        .find(|k| k.id == form.connector_id)
        .map_or("this connector".to_owned(), |k| clean(&k.name));
    let focused = |f: ReplaceFocus| form.focus == f;
    let mut lines = vec![muted_line(
        fit(
            &format!(
                "A new credential for {name}. The old one is deleted, and approvals given for it stop working."
            ),
            inner_w,
        ),
        palette,
    )];
    lines.push(Line::raw(""));
    let mut focus_row = lines.len();
    lines.push(field_label(
        "New credential",
        focused(ReplaceFocus::Field),
        palette,
    ));
    let shown = dots(&form.credential);
    lines.push(if shown.is_empty() && !focused(ReplaceFocus::Field) {
        Line::from(Span::styled(
            if form.credential_sent {
                "  Type it again."
            } else {
                "  Paste or type it. It is hidden and never shown again."
            },
            muted_style(palette),
        ))
    } else {
        let (prefix, cursor) = if focused(ReplaceFocus::Field) {
            ("> ", "_")
        } else {
            ("  ", "")
        };
        Line::from(Span::styled(
            format!("{prefix}{shown}{cursor}"),
            if focused(ReplaceFocus::Field) {
                text_style(palette).add_modifier(Modifier::BOLD)
            } else {
                secondary_style(palette)
            },
        ))
    });
    lines.push(Line::raw(""));
    if let Some(error) = form.error.as_deref() {
        for row in wrap_plain(&format!("▲ {}", clean(error)), inner_w) {
            lines.push(text_line(row, palette));
        }
    } else if form.submitting {
        lines.push(muted_line("Saving…", palette));
    }
    if focused(ReplaceFocus::Save) || focused(ReplaceFocus::Cancel) {
        focus_row = lines.len();
    }
    lines.push(Line::from(vec![
        button("Save credential", focused(ReplaceFocus::Save), palette),
        Span::raw("  "),
        button("Cancel", focused(ReplaceFocus::Cancel), palette),
    ]));
    form_popup(frame, "Replace the credential", lines, focus_row, palette);
}
