//! Drawing for a Composio app in Connectors: the choice of apps and the app step of New
//! connector, an app's page and its triggers, the trigger forms. Words are the app's
//! (`AddConnectorForm.tsx`, `ConnectorDetailPage.tsx`, `TriggersCard.tsx`). Amber only for an
//! expired sign-in and a held trigger; text from Composio goes through `clean` and is cut.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use zerohead_core::composio::ComposioAccountStatus;
use zerohead_core::connectors::Connector;
use zerohead_core::{Agent, TaskId};

use crate::composio::{
    APP_KEY_HINT, NO_KEY, describe_account_status, describe_monthly_calls, has_newer_version,
    toolkit_needs_api_key,
};
use crate::composio_app::{Load, TypePick, triggers_off_words};
use crate::connectors::{AddFlow, AddFocus, ChooseRow, Connectors, DetailRow, choose_rows};
use crate::connectors::{cap_outside_text, describe_approval};
use crate::connectors_ui::{agent_name, call_lines, dots, form_popup, grant_lines, row_line};
use crate::memory_ui::{
    amber_style, bold, button, clean, field_label, fit, input_value, into_view, muted_line,
    muted_style, picker_value, secondary_style, text_line, text_style, wrap_plain,
};
use crate::spending_ui::paint_split;
use crate::state::{AppState, ago_words, clock_time};
use crate::theme::Palette;
use crate::triggers::{
    FieldValue, Focus, INTRO_END, INTRO_START, TriggerForm, describe_hold, describe_outcome,
    describe_rule, describe_today,
};

fn page_view(app: &AppState) -> crate::composio_app::PageView<'_> {
    crate::composio_app::PageView {
        company_id: app.active_company_id.as_ref().unwrap_or(&EMPTY_COMPANY),
        api_level: app.api_level,
        composio: app.settings.composio.data.as_ref(),
    }
}

static EMPTY_COMPANY: std::sync::LazyLock<zerohead_core::CompanyId> =
    std::sync::LazyLock::new(|| zerohead_core::CompanyId::from(""));

// ---- New connector: the choice and the app step ----------------------------------------

/// The Choose step's rows, with the line the focus is on.
pub fn choose_lines(
    flow: &AddFlow,
    c: &Connectors,
    app: &AppState,
    width: usize,
    palette: &Palette,
) -> (Vec<Line<'static>>, usize) {
    let page = page_view(app);
    let rows = choose_rows(c, &page);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut focus_row = 0;
    if page.has_composio() {
        lines.push(bold("Composio apps", palette));
        match page.composio {
            None => match app.settings.composio.error.as_deref() {
                Some(error) if !app.settings.composio.loading => {
                    for row in wrap_plain(&format!("▲ {}", clean(error)), width) {
                        lines.push(text_line(row, palette));
                    }
                    lines.push(muted_line("Press r to try again.", palette));
                }
                _ => lines.push(muted_line("Checking Composio key…", palette)),
            },
            Some(status) if !status.key.set => {
                for row in wrap_plain(NO_KEY, width) {
                    lines.push(muted_line(row, palette));
                }
            }
            Some(_) => {
                let typing = if flow.searching { "_" } else { "" };
                let hint = (flow.search.is_empty() && !flow.searching)
                    .then_some("press / (Gmail, Slack, Notion…)");
                lines.push(Line::from(vec![
                    Span::styled("Search  ", muted_style(palette)),
                    Span::styled(
                        fit(
                            &hint.map_or_else(|| format!("{}{typing}", flow.search), str::to_owned),
                            width.saturating_sub(8),
                        ),
                        if flow.searching {
                            text_style(palette).add_modifier(Modifier::BOLD)
                        } else {
                            secondary_style(palette)
                        },
                    ),
                ]));
                match c.app.toolkits.as_ref() {
                    None | Some(Load::Loading) => {
                        lines.push(muted_line("Loading Composio apps…", palette));
                    }
                    Some(Load::Failed(error)) => {
                        lines.push(text_line(
                            fit(&format!("▲ {}", clean(error)), width),
                            palette,
                        ));
                    }
                    Some(Load::Done(_)) => {
                        if !rows.iter().any(|r| matches!(r, ChooseRow::Toolkit(_))) {
                            lines.push(muted_line("No matching Composio apps.", palette));
                        }
                    }
                }
            }
        }
    }
    let mut presets_heading = false;
    for (i, row) in rows.iter().enumerate() {
        let selected = flow.choose_index == i && !flow.searching;
        if matches!(row, ChooseRow::Preset(_) | ChooseRow::Custom) && !presets_heading {
            presets_heading = true;
            lines.push(Line::raw(""));
            // The app's heading over its presets; "Any other MCP server" names itself.
            if page.has_composio() && matches!(row, ChooseRow::Preset(_)) {
                lines.push(bold("MCP presets", palette));
            }
        }
        if selected {
            focus_row = lines.len();
        }
        let (label, note) = match row {
            ChooseRow::Settings => ("Open Settings → Composio".to_owned(), String::new()),
            ChooseRow::Toolkit(toolkit) => (
                format!("Connect {}", clean(&toolkit.name)),
                cap_outside_text(&clean(&toolkit.description), 160),
            ),
            ChooseRow::Preset(preset) => (
                format!(
                    "{}{}",
                    clean(&preset.name),
                    if preset.status == zerohead_core::connectors::ConnectorPresetStatus::Ready {
                        ""
                    } else {
                        "  (waits on a sign-in zerohead does not have yet)"
                    }
                ),
                clean(&preset.status_note),
            ),
            ChooseRow::Custom => (
                "Any other MCP server".to_owned(),
                "Give its address and how to sign in.".to_owned(),
            ),
        };
        lines.push(row_line(
            selected,
            fit(&label, width.saturating_sub(2)),
            palette,
        ));
        if selected && !note.is_empty() {
            for row in wrap_plain(&note, width.saturating_sub(4)) {
                lines.push(muted_line(format!("    {row}"), palette));
            }
        }
    }
    (lines, focus_row)
}

/// The app step: its API key when it takes one, then Connect.
pub fn app_step_lines(
    flow: &AddFlow,
    width: usize,
    palette: &Palette,
) -> (Vec<Line<'static>>, usize) {
    let mut lines = Vec::new();
    let mut focus_row = 0;
    let Some(toolkit) = flow.toolkit.as_ref() else {
        return (lines, 0);
    };
    let name = clean(&toolkit.name);
    lines.push(bold(&format!("Connect {name}"), palette));
    let description = cap_outside_text(&clean(&toolkit.description), 200);
    if !description.is_empty() {
        for row in wrap_plain(&description, width) {
            lines.push(muted_line(row, palette));
        }
    }
    lines.push(Line::raw(""));
    if toolkit_needs_api_key(toolkit) {
        let focused = flow.focus == AddFocus::AppKey;
        if focused {
            focus_row = lines.len();
        }
        lines.push(field_label(&format!("{name} API key"), focused, palette));
        let shown = dots(&flow.app_key);
        lines.push(if shown.is_empty() && !focused {
            muted_line(
                if flow.app_key_sent {
                    "  Type it again."
                } else {
                    "  Paste or type it. It is hidden."
                },
                palette,
            )
        } else {
            Line::from(Span::styled(
                format!(
                    "{}{shown}{}",
                    if focused { "> " } else { "  " },
                    if focused { "_" } else { "" }
                ),
                text_style(palette),
            ))
        });
        for row in wrap_plain(APP_KEY_HINT, width) {
            lines.push(muted_line(row, palette));
        }
    } else {
        for row in wrap_plain(
            "Connect gives you a sign-in link. Open it in your browser and sign in there; the app's page follows the sign-in by itself.",
            width,
        ) {
            lines.push(muted_line(row, palette));
        }
    }
    lines.push(Line::raw(""));
    if let Some(error) = flow.error.as_deref() {
        for row in wrap_plain(&format!("▲ {}", clean(error)), width) {
            lines.push(text_line(row, palette));
        }
    } else if flow.submitting {
        lines.push(muted_line("Connecting…", palette));
    }
    if matches!(flow.focus, AddFocus::Connect | AddFocus::Back) {
        focus_row = lines.len();
    }
    lines.push(Line::from(vec![
        button(
            &format!("Connect {name}"),
            flow.focus == AddFocus::Connect,
            palette,
        ),
        Span::raw("  "),
        button("Back", flow.focus == AddFocus::Back, palette),
    ]));
    (lines, focus_row)
}

// ---- An app's page --------------------------------------------------------------------

/// The words of `i` on an app's page, by the account's state.
pub fn connect_label(status: ComposioAccountStatus) -> &'static str {
    match status {
        ComposioAccountStatus::Disconnected => "Connect",
        ComposioAccountStatus::Failed => "Start sign-in again",
        _ => "Reconnect",
    }
}

pub fn detail(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    connector: &Connector,
    now_ms: i64,
    palette: &Palette,
) {
    let Some(composio) = connector.composio.as_ref() else {
        return;
    };
    let c = &app.connectors;
    let page = page_view(app);
    let width = usize::from(area.width);
    let agents = app.company_data.known_agents();
    let name = clean(&connector.name);
    let status_style = if composio.account_status == ComposioAccountStatus::Expired {
        amber_style(palette)
    } else {
        secondary_style(palette)
    };
    let mut head = vec![
        Line::from(vec![
            Span::styled(
                name.clone(),
                text_style(palette).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  ({})  Composio", connector.slug),
                muted_style(palette),
            ),
        ]),
        Line::from(vec![
            Span::raw("  "),
            Span::styled(
                describe_account_status(composio.account_status),
                status_style,
            ),
            Span::styled(
                if connector.enabled {
                    "  ·  On"
                } else {
                    "  ·  Off"
                },
                muted_style(palette),
            ),
        ]),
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
    lines.push(kv("Toolkit", clean(&composio.toolkit)));
    lines.push(kv("Pinned version", clean(&composio.version)));
    if composio.imported {
        lines.push(kv("Source", "From your Composio project".into()));
    }
    if let Some(Load::Done(accounts)) = c.app.accounts.as_ref() {
        lines.push(kv(
            "Company usage",
            describe_monthly_calls(accounts.calls_this_month),
        ));
    }
    lines.push(Line::raw(""));
    match composio.account_status {
        ComposioAccountStatus::Pending => match c.app.link_for(&connector.id) {
            Some(link) => {
                lines.push(muted_line(
                    "Waiting for sign-in to finish. Open this link in your browser:",
                    palette,
                ));
                // Whole, on lines of their own and nothing else, so it can be copied.
                for row in wrap_plain(link.reveal(), width) {
                    lines.push(text_line(row, palette));
                }
            }
            None => lines.push(muted_line(
                "Waiting for sign-in. Press i for a new sign-in link.",
                palette,
            )),
        },
        ComposioAccountStatus::Expired => {
            for row in wrap_plain(
                &format!("Your sign-in for {name} expired. Reconnect so agents can use it again."),
                width,
            ) {
                // Plain, as the app's alert: the amber is on the state above.
                lines.push(text_line(row, palette));
            }
        }
        ComposioAccountStatus::Failed => {
            for row in wrap_plain(
                &format!("Sign-in was not finished. Start sign-in again to connect {name}."),
                width,
            ) {
                lines.push(text_line(row, palette));
            }
        }
        _ => {}
    }
    let latest = c
        .app
        .tools
        .get(&connector.id)
        .and_then(Load::done)
        .and_then(|t| t.latest_version.clone());
    let mut keys = vec![format!("i {}", connect_label(composio.account_status))];
    if matches!(
        composio.account_status,
        ComposioAccountStatus::Active
            | ComposioAccountStatus::Pending
            | ComposioAccountStatus::Expired
    ) {
        keys.push("d Disconnect (asked first)".into());
    }
    if has_newer_version(&composio.version, latest.as_deref()) {
        keys.push(format!(
            "u Update to {}",
            clean(latest.as_deref().unwrap_or(""))
        ));
    }
    keys.push(if connector.enabled {
        "o Turn off".into()
    } else {
        "o Turn on".into()
    });
    for row in wrap_plain(&keys.join("  ·  "), width) {
        lines.push(muted_line(row, palette));
    }
    lines.push(Line::raw(""));

    let rows = c.detail_rows();
    let selected_row = rows.get(c.detail_index);
    let mut selected_at = 0;
    let mut selected_rows = 1;

    // Tools
    lines.push(bold("Tools", palette));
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
    match c.app.tools.get(&connector.id) {
        None | Some(Load::Loading) => lines.push(muted_line("Loading toolkit tools…", palette)),
        Some(Load::Failed(error)) => lines.push(text_line(
            fit(&format!("▲ {}  Press t to try again.", clean(error)), width),
            palette,
        )),
        Some(Load::Done(found)) => {
            for tool in &found.tools {
                let selected = selected_row == Some(&DetailRow::Tool(tool.name.clone()));
                let before = lines.len();
                let needs = connector.approval.needs_approval(&tool.name);
                lines.push(row_line(
                    selected,
                    fit(
                        &format!(
                            "{}{}  {}",
                            clean(&tool.name),
                            if tool.read_only { "  Read-only" } else { "" },
                            if needs {
                                "asks you first"
                            } else {
                                "no approval needed"
                            }
                        ),
                        width.saturating_sub(2),
                    ),
                    palette,
                ));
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
                if selected {
                    selected_at = before;
                    selected_rows = 2;
                }
            }
            if found.skipped_total > 0 {
                let names: Vec<String> = found
                    .skipped
                    .iter()
                    .map(|s| format!("{} ({})", clean(&s.name), s.reason.replace('_', " ")))
                    .collect();
                for row in wrap_plain(
                    &format!(
                        "{} tool{} not passed on (zerohead only accepts plain names of a sensible size): {}",
                        found.skipped_total,
                        if found.skipped_total == 1 { "" } else { "s" },
                        names.join(", ")
                    ),
                    width,
                ) {
                    lines.push(muted_line(row, palette));
                }
            }
            lines.push(muted_line(
                fit(
                    "Descriptions are Composio's own words, shown here as plain text.",
                    width,
                ),
                palette,
            ));
        }
    }
    lines.push(Line::raw(""));

    // Grants
    if let Some(at) = grant_lines(&mut lines, c, connector, &agents, &rows, width, palette) {
        selected_at = at;
        selected_rows = 1;
    }
    lines.push(Line::raw(""));

    // Triggers
    if page.has_triggers() {
        if let Some((at, count)) =
            trigger_lines(&mut lines, app, connector, &agents, width, now_ms, palette)
        {
            selected_at = at;
            selected_rows = count;
        }
        lines.push(Line::raw(""));
    }

    lines.push(bold("Recent calls", palette));
    match c.calls.get(&connector.id) {
        None => lines.push(muted_line("Loading calls…", palette)),
        Some(log) => lines.extend(call_lines(log, &agents, width, now_ms, palette)),
    }
    let body_height = area
        .height
        .saturating_sub(u16::try_from(head.len()).unwrap_or(u16::MAX));
    let scroll = into_view(selected_at, body_height, selected_rows);
    paint_split(frame, area, head, lines, scroll, palette);
}

/// The triggers section; the selected trigger's first line and how many lines it takes.
fn trigger_lines(
    lines: &mut Vec<Line<'static>>,
    app: &AppState,
    connector: &Connector,
    agents: &[Agent],
    width: usize,
    now_ms: i64,
    palette: &Palette,
) -> Option<(usize, usize)> {
    let c = &app.connectors;
    let page = page_view(app);
    let rows = c.detail_rows();
    let selected_row = rows.get(c.detail_index);
    let mut selected = None;
    lines.push(bold("Triggers", palette));
    for row in wrap_plain(
        &format!("{INTRO_START}{}{INTRO_END}", clean(&connector.name)),
        width,
    ) {
        lines.push(muted_line(row, palette));
    }
    if page.composio.is_some() && !page.triggers_on() {
        for row in wrap_plain(triggers_off_words(page.composio), width) {
            lines.push(text_line(row, palette));
        }
    } else if page.triggers_on() {
        lines.push(muted_line("n Add trigger", palette));
    }
    let task_number = |id: &TaskId| {
        app.company_data
            .tasks
            .iter()
            .find(|t| &t.id == id)
            .map(|t| t.number)
    };
    match c.app.triggers.get(&connector.id) {
        None | Some(Load::Loading) => lines.push(muted_line("Loading triggers…", palette)),
        Some(Load::Failed(error)) => lines.push(text_line(
            fit(&format!("▲ {}  Press r to try again.", clean(error)), width),
            palette,
        )),
        Some(Load::Done(list)) if list.is_empty() => {
            lines.push(muted_line("No triggers yet.", palette));
        }
        Some(Load::Done(list)) => {
            for trigger in list {
                let is_selected = selected_row == Some(&DetailRow::Trigger(trigger.id.clone()));
                let before = lines.len();
                lines.push(row_line(
                    is_selected,
                    fit(
                        &format!("{}  {}", clean(&trigger.name), clean(&trigger.slug)),
                        width.saturating_sub(2),
                    ),
                    palette,
                ));
                let agent = trigger.agent_id.as_ref().map(|id| agent_name(agents, id));
                let mut parts = vec![describe_rule(trigger, agent.as_deref())];
                if trigger.rule == zerohead_core::triggers::TriggerRule::CreateTask {
                    parts.push(describe_today(trigger));
                }
                parts.push(if trigger.paused {
                    "Paused".into()
                } else {
                    match trigger.last_event_at {
                        Some(at) => format!("Last event {}", ago_words(at, now_ms)),
                        None => "No event yet".into(),
                    }
                });
                lines.push(muted_line(
                    fit(&format!("    {}", parts.join(" · ")), width),
                    palette,
                ));
                if let Some(hold) = describe_hold(trigger) {
                    for row in wrap_plain(&hold, width.saturating_sub(4)) {
                        lines.push(Line::from(Span::styled(
                            format!("    {row}"),
                            amber_style(palette),
                        )));
                    }
                }
                if c.app.events_open.as_ref() == Some(&trigger.id) {
                    match c.app.events.get(&trigger.id) {
                        None | Some(Load::Loading) => {
                            lines.push(muted_line("    Loading events…", palette));
                        }
                        Some(Load::Failed(error)) => lines.push(text_line(
                            fit(&format!("    ▲ {}", clean(error)), width),
                            palette,
                        )),
                        Some(Load::Done(events)) if events.is_empty() => {
                            lines.push(muted_line("    No events yet.", palette));
                        }
                        Some(Load::Done(events)) => {
                            for event in events {
                                lines.push(text_line(
                                    fit(
                                        &format!(
                                            "    {}  {}",
                                            cap_outside_text(&clean(&event.summary), 120),
                                            // A time, as the app's (`formatTimestamp`).
                                            clock_time(event.received_at, now_ms, &app.local_zone)
                                        ),
                                        width,
                                    ),
                                    palette,
                                ));
                                lines.push(muted_line(
                                    fit(
                                        &format!(
                                            "      {}",
                                            cap_outside_text(
                                                &clean(&describe_outcome(event, task_number)),
                                                160
                                            )
                                        ),
                                        width,
                                    ),
                                    palette,
                                ));
                            }
                        }
                    }
                }
                if is_selected {
                    selected = Some((before, lines.len() - before));
                }
            }
        }
    }
    selected
}

pub fn detail_keybar(app: &AppState, connector: &Connector) -> String {
    let page = page_view(app);
    let mut keys = vec![
        "Esc Back",
        "t Tools",
        "Space Approval",
        "g Grant",
        "i Sign in",
        "d Disconnect",
    ];
    let on_trigger = matches!(
        app.connectors
            .detail_rows()
            .get(app.connectors.detail_index),
        Some(DetailRow::Trigger(_))
    );
    if page.has_triggers() {
        if on_trigger {
            keys = vec![
                "Esc Back",
                "Enter Events",
                "e Change",
                "p Pause",
                "y Let it create tasks again",
                "x Remove",
            ];
        } else if page.triggers_on() {
            keys.push("n Trigger");
        }
    }
    let _ = connector;
    keys.join("  ")
}

// ---- Trigger overlays -------------------------------------------------------------------

pub fn render_types(frame: &mut Frame, pick: &TypePick, palette: &Palette) {
    let width = usize::from(
        frame
            .area()
            .width
            .saturating_sub(4)
            .min(68)
            .saturating_sub(4),
    )
    .max(1);
    let mut lines = vec![
        muted_line("Choose what the trigger listens for.", palette),
        Line::raw(""),
    ];
    let mut focus_row = 0;
    match pick.types.as_ref() {
        None | Some(Load::Loading) => lines.push(muted_line("Loading trigger types…", palette)),
        Some(Load::Failed(error)) => {
            for row in wrap_plain(&format!("▲ {}", clean(error)), width) {
                lines.push(text_line(row, palette));
            }
        }
        Some(Load::Done(types)) if types.is_empty() => {
            lines.push(muted_line("This app has no trigger types.", palette));
        }
        Some(Load::Done(types)) => {
            for (i, kind) in types.iter().enumerate() {
                let selected = i == pick.index;
                if selected {
                    focus_row = lines.len();
                }
                lines.push(row_line(
                    selected,
                    fit(&clean(&kind.name), width.saturating_sub(2)),
                    palette,
                ));
                if selected {
                    for row in wrap_plain(
                        &cap_outside_text(&clean(&kind.description), 200),
                        width.saturating_sub(4),
                    ) {
                        lines.push(muted_line(format!("    {row}"), palette));
                    }
                }
            }
        }
    }
    form_popup(frame, "Add a trigger", lines, focus_row, palette);
}

pub fn render_trigger_form(frame: &mut Frame, form: &TriggerForm, palette: &Palette) {
    let width = usize::from(
        frame
            .area()
            .width
            .saturating_sub(4)
            .min(68)
            .saturating_sub(4),
    )
    .max(1);
    let mut lines = Vec::new();
    let intro = cap_outside_text(&clean(&form.intro), 200);
    if !intro.is_empty() {
        for row in wrap_plain(&intro, width) {
            lines.push(muted_line(row, palette));
        }
        lines.push(Line::raw(""));
    }
    let mut focus_row = 0;
    for (i, field) in form.fields.iter().enumerate() {
        if !form.shown(i) {
            continue;
        }
        let focused = form.focus == Focus::Field(i);
        if focused {
            focus_row = lines.len();
        }
        lines.push(field_label(&clean(&field.label), focused, palette));
        lines.push(match &field.value {
            FieldValue::Text(value) => input_value(value, "", focused, palette),
            FieldValue::Choice { options, index } => picker_value(
                &clean(options.get(*index).map_or("", String::as_str)),
                focused,
                palette,
            ),
        });
        if focused && !field.hint.is_empty() {
            for row in wrap_plain(&cap_outside_text(&clean(&field.hint), 200), width) {
                lines.push(muted_line(row, palette));
            }
        }
        if field.label == "When an event comes" && form.creates_tasks() {
            for row in wrap_plain(crate::triggers::CREATE_TASK_NOTE, width) {
                lines.push(muted_line(row, palette));
            }
        }
    }
    lines.push(Line::raw(""));
    if let Some(error) = form.error.as_deref() {
        for row in wrap_plain(&format!("▲ {}", clean(error)), width) {
            lines.push(text_line(row, palette));
        }
    } else if form.submitting {
        lines.push(muted_line(form.busy_label(), palette));
    }
    if matches!(form.focus, Focus::Send | Focus::Cancel) {
        focus_row = lines.len();
    }
    lines.push(Line::from(vec![
        button(form.send_label(), form.focus == Focus::Send, palette),
        Span::raw("  "),
        button("Cancel", form.focus == Focus::Cancel, palette),
    ]));
    form_popup(frame, &form.title.clone(), lines, focus_row, palette);
}
