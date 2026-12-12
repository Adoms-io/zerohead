//! A Composio app in Connectors (`plan/11`, API level 11; triggers from 12): adding one from the
//! featured apps or a search, its page (the account, its tools read-only first, the pinned
//! version, the month's calls) and its triggers. The web app's `AddConnectorForm.tsx`,
//! `ConnectorDetailPage.tsx` and `TriggersCard.tsx` hold the same calls and words.
//!
//! Sign-in happens in the owner's own browser: the page draws the Connect Link whole so it can
//! be copied, never opens a browser, and follows the account's state through `connector.updated`
//! (the server's own poller sends it). Nothing here asks again on a timer.

use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent};
use zerohead_core::composio::{
    ComposioAccountStatus, ComposioAccountsParams, ComposioAccountsResult, ComposioConnectParams,
    ComposioConnectResult, ComposioDisconnectParams, ComposioStatus, ComposioToolkit,
    ComposioToolkitToolsParams, ComposioToolkitToolsResult, ComposioToolkitsParams,
    ComposioToolkitsResult, ComposioUpdateVersionParams,
};
use zerohead_core::connectors::{Connector, ConnectorResult};
use zerohead_core::rpc::Empty;
use zerohead_core::triggers::{
    Trigger, TriggerEvent, TriggerResult, TriggerType, TriggersCreateParams, TriggersDeleteParams,
    TriggersEventsParams, TriggersEventsResult, TriggersListParams, TriggersListResult,
    TriggersTypesParams, TriggersTypesResult, TriggersUpdateParams,
};
use zerohead_core::{CompanyId, ConnectorId, ConnectorKind, Event, TriggerId};

use crate::client::RpcClient;
use crate::composio::{
    COMPOSIO_API_LEVEL, SignInLink, TRIGGERS_API_LEVEL, has_newer_version,
    sort_tools_read_only_first,
};
use crate::confirm::Confirm;
use crate::connectors::{
    Applied, ConnCall, ConnConfirm, ConnEffect, ConnOverlay, ConnView, Connectors, DetailRow, send,
};
use crate::keys::cycle;
use crate::memory_ui::clean;
use crate::triggers::{TriggerForm, shows_hold};

/// How many events a trigger's page shows.
pub const EVENTS_PAGE: u32 = 20;

/// Something asked once and kept: still on its way, failed, or here.
#[derive(Debug, Clone, PartialEq)]
pub enum Load<T> {
    Loading,
    Failed(String),
    Done(T),
}

impl<T> Load<T> {
    pub fn done(&self) -> Option<&T> {
        match self {
            Load::Done(value) => Some(value),
            _ => None,
        }
    }
}

/// What Connectors keeps of Composio.
#[derive(Debug, Clone, Default)]
pub struct AppState {
    /// `composio.toolkits` and the search it answered.
    pub toolkits: Option<Load<Vec<ComposioToolkit>>>,
    pub toolkits_search: String,
    /// The tools of each app, read-only first.
    pub tools: HashMap<ConnectorId, Load<ComposioToolkitToolsResult>>,
    /// `composio.accounts`: only the month's call count is shown.
    pub accounts: Option<Load<ComposioAccountsResult>>,
    pub triggers: HashMap<ConnectorId, Load<Vec<Trigger>>>,
    pub events: HashMap<TriggerId, Load<Vec<TriggerEvent>>>,
    /// The trigger whose events are shown under it.
    pub events_open: Option<TriggerId>,
    /// The Connect Link of the app whose sign-in is under way, while it is.
    pub link: Option<(ConnectorId, SignInLink)>,
    /// A `composio.connect`, `disconnect` or `update_version` is on its way.
    pub busy: bool,
    /// Each hold the owner asked to release (`held.since`), so one hold is released once.
    pub released: HashSet<(TriggerId, i64)>,
    /// The triggers whose pause or resume is on its way: the next `p` waits for its answer.
    pub pausing: HashSet<TriggerId>,
}

impl AppState {
    /// The page is left, the computer changed or the app was removed: the link goes.
    pub fn forget_link(&mut self) {
        self.link = None;
    }

    pub fn link_for(&self, id: &ConnectorId) -> Option<&SignInLink> {
        self.link
            .as_ref()
            .filter(|(of, _)| of == id)
            .map(|(_, link)| link)
    }

    pub fn triggers_of(&self, id: &ConnectorId) -> &[Trigger] {
        self.triggers
            .get(id)
            .and_then(Load::done)
            .map_or(&[], Vec::as_slice)
    }

    pub fn trigger(&self, id: &TriggerId) -> Option<&Trigger> {
        self.triggers
            .values()
            .filter_map(Load::done)
            .flatten()
            .find(|t| &t.id == id)
    }

    /// Keeps what is on screen honest from the server's events.
    pub fn note_event(&mut self, event: &Event) {
        match event {
            Event::ConnectorUpdated { connector } | Event::ConnectorCreated { connector } => {
                let pending = connector
                    .composio
                    .as_ref()
                    .is_some_and(|c| c.account_status == ComposioAccountStatus::Pending);
                if !pending && self.link_for(&connector.id).is_some() {
                    self.link = None;
                }
            }
            Event::ConnectorDeleted { connector_id } => {
                if self.link_for(connector_id).is_some() {
                    self.link = None;
                }
                self.tools.remove(connector_id);
                if let Some(Load::Done(list)) = self.triggers.remove(connector_id) {
                    for t in list {
                        self.events.remove(&t.id);
                    }
                }
            }
            Event::TriggerUpdated { trigger } => self.upsert_trigger((**trigger).clone()),
            Event::TriggerDeleted { trigger_id } => self.remove_trigger(trigger_id),
            Event::TriggerEvent { event } => {
                if let Some(id) = event.trigger_id.as_ref()
                    && let Some(Load::Done(list)) = self.events.get_mut(id)
                {
                    list.retain(|e| e.id != event.id);
                    list.insert(0, (**event).clone());
                    list.truncate(EVENTS_PAGE as usize);
                }
            }
            _ => {}
        }
    }

    fn upsert_trigger(&mut self, trigger: Trigger) {
        if let Some(Load::Done(list)) = self.triggers.get_mut(&trigger.connector_id) {
            match list.iter_mut().find(|t| t.id == trigger.id) {
                Some(existing) => *existing = trigger,
                None => list.push(trigger),
            }
        }
    }

    fn remove_trigger(&mut self, id: &TriggerId) {
        for list in self.triggers.values_mut() {
            if let Load::Done(list) = list {
                list.retain(|t| &t.id != id);
            }
        }
        self.events.remove(id);
        self.pausing.remove(id);
        self.released.retain(|(of, _)| of != id);
        if self.events_open.as_ref() == Some(id) {
            self.events_open = None;
        }
    }
}

pub fn is_composio(connector: &Connector) -> bool {
    connector.kind == ConnectorKind::Composio && connector.composio.is_some()
}

// ---- Calls and answers -------------------------------------------------------------

/// What a trigger write was, for its words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerWrite {
    Create,
    Change,
    Pause(bool),
    Release,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AppCall {
    Toolkits(ComposioToolkitsParams),
    /// `composio.connect`; an API-key app's key is in it and nowhere else.
    Connect(Box<ComposioConnectParams>),
    Accounts(ComposioAccountsParams),
    Disconnect(ComposioDisconnectParams),
    Tools(ComposioToolkitToolsParams),
    UpdateVersion(ComposioUpdateVersionParams),
    Triggers(TriggersListParams),
    Types(TriggersTypesParams),
    CreateTrigger(Box<TriggersCreateParams>),
    UpdateTrigger {
        params: Box<TriggersUpdateParams>,
        what: TriggerWrite,
    },
    DeleteTrigger(TriggersDeleteParams),
    Events(TriggersEventsParams),
}

impl AppCall {
    /// A call that changes something, which a held key must not send twice.
    pub fn writes(&self) -> bool {
        !matches!(
            self,
            AppCall::Toolkits(_)
                | AppCall::Accounts(_)
                | AppCall::Tools(_)
                | AppCall::Triggers(_)
                | AppCall::Types(_)
                | AppCall::Events(_)
        )
    }
}

#[derive(Debug, Clone)]
pub enum AppResult {
    Toolkits {
        search: String,
        result: Result<Vec<ComposioToolkit>, String>,
    },
    Connected {
        name: String,
        result: Result<(Connector, Option<SignInLink>), String>,
    },
    Accounts(Result<ComposioAccountsResult, String>),
    Disconnected(Result<Connector, String>),
    Tools {
        connector_id: ConnectorId,
        result: Result<ComposioToolkitToolsResult, String>,
    },
    VersionUpdated(Result<Connector, String>),
    Triggers {
        connector_id: ConnectorId,
        result: Result<Vec<Trigger>, String>,
    },
    Types(Result<Vec<TriggerType>, String>),
    TriggerSaved {
        what: TriggerWrite,
        /// The trigger a change was for; `None` for a new one.
        trigger_id: Option<TriggerId>,
        result: Result<Trigger, String>,
    },
    TriggerDeleted {
        trigger_id: TriggerId,
        result: Result<(), String>,
    },
    Events {
        trigger_id: TriggerId,
        result: Result<Vec<TriggerEvent>, String>,
    },
}

pub async fn execute(client: &RpcClient, call: AppCall) -> AppResult {
    use crate::format_tui_error as fe;
    match call {
        AppCall::Toolkits(p) => AppResult::Toolkits {
            search: p.search.clone().unwrap_or_default(),
            result: client
                .call::<_, ComposioToolkitsResult>("composio.toolkits", &p)
                .await
                .map(|r| r.toolkits)
                .map_err(fe),
        },
        AppCall::Connect(p) => AppResult::Connected {
            name: p.name.clone().unwrap_or_else(|| p.toolkit.clone()),
            result: client
                .call_slow::<_, ComposioConnectResult>("composio.connect", &*p)
                .await
                .map(|r| (r.connector, r.redirect_url.map(SignInLink::new)))
                .map_err(fe),
        },
        AppCall::Accounts(p) => AppResult::Accounts(
            client
                .call::<_, ComposioAccountsResult>("composio.accounts", &p)
                .await
                .map_err(fe),
        ),
        AppCall::Disconnect(p) => AppResult::Disconnected(
            client
                .call::<_, ConnectorResult>("composio.disconnect", &p)
                .await
                .map(|r| r.connector)
                .map_err(fe),
        ),
        AppCall::Tools(p) => AppResult::Tools {
            connector_id: p.connector_id.clone(),
            result: client
                .call_slow("composio.toolkit_tools", &p)
                .await
                .map_err(fe),
        },
        AppCall::UpdateVersion(p) => AppResult::VersionUpdated(
            client
                .call_slow::<_, ConnectorResult>("composio.update_version", &p)
                .await
                .map(|r| r.connector)
                .map_err(fe),
        ),
        AppCall::Triggers(p) => AppResult::Triggers {
            connector_id: p
                .connector_id
                .clone()
                .unwrap_or_else(|| ConnectorId::from("")),
            result: client
                .call::<_, TriggersListResult>("triggers.list", &p)
                .await
                .map(|r| r.triggers)
                .map_err(fe),
        },
        AppCall::Types(p) => AppResult::Types(
            client
                .call_slow::<_, TriggersTypesResult>("triggers.types", &p)
                .await
                .map(|r| r.types)
                .map_err(fe),
        ),
        AppCall::CreateTrigger(p) => AppResult::TriggerSaved {
            what: TriggerWrite::Create,
            trigger_id: None,
            result: client
                .call_slow::<_, TriggerResult>("triggers.create", &*p)
                .await
                .map(|r| r.trigger)
                .map_err(fe),
        },
        AppCall::UpdateTrigger { params, what } => AppResult::TriggerSaved {
            what,
            trigger_id: Some(params.trigger_id.clone()),
            result: client
                .call_slow::<_, TriggerResult>("triggers.update", &*params)
                .await
                .map(|r| r.trigger)
                .map_err(fe),
        },
        AppCall::DeleteTrigger(p) => AppResult::TriggerDeleted {
            trigger_id: p.trigger_id.clone(),
            result: client
                .call_slow::<_, Empty>("triggers.delete", &p)
                .await
                .map(|_| ())
                .map_err(fe),
        },
        AppCall::Events(p) => AppResult::Events {
            trigger_id: p.trigger_id.clone().unwrap_or_else(|| TriggerId::from("")),
            result: client
                .call::<_, TriggersEventsResult>("triggers.events", &p)
                .await
                .map(|r| r.events)
                .map_err(fe),
        },
    }
}

fn or_words(message: &str, fallback: &str) -> String {
    if message.trim().is_empty() {
        fallback.to_owned()
    } else {
        message.trim().to_owned()
    }
}

fn upsert_connector(c: &mut Connectors, connector: Connector) {
    if let Some(list) = c.list.as_mut() {
        match list.iter_mut().find(|k| k.id == connector.id) {
            Some(existing) => *existing = connector,
            None => list.push(connector),
        }
    }
}

pub fn apply(c: &mut Connectors, view: &PageView<'_>, result: AppResult) -> Applied {
    let mut applied = Applied::default();
    match result {
        AppResult::Toolkits { search, result } => {
            c.app.toolkits_search = search;
            c.app.toolkits = Some(match result {
                Ok(list) => Load::Done(list),
                Err(message) => Load::Failed(or_words(&message, "Could not load Composio apps.")),
            });
            if let Some(ConnOverlay::Add(flow)) = c.overlay.as_mut() {
                flow.choose_index = 0;
            }
        }
        AppResult::Connected { name, result } => {
            c.app.busy = false;
            match result {
                Ok((connector, link)) => {
                    if matches!(c.overlay, Some(ConnOverlay::Add(_))) {
                        c.overlay = None;
                    }
                    let id = connector.id.clone();
                    let pending = connector
                        .composio
                        .as_ref()
                        .is_some_and(|k| k.account_status == ComposioAccountStatus::Pending);
                    upsert_connector(c, connector);
                    c.index = c
                        .list
                        .as_ref()
                        .and_then(|l| l.iter().position(|x| x.id == id))
                        .unwrap_or(0);
                    c.open = Some(id.clone());
                    c.detail_index = 0;
                    c.app.link = link.filter(|_| pending).map(|l| (id.clone(), l));
                    applied.notice = Some(if c.app.link.is_some() {
                        "Open the sign-in link below in your browser and finish there. This page follows it by itself.".into()
                    } else {
                        "Account connected.".into()
                    });
                    applied.calls = c.open_calls(view, &id);
                }
                Err(message) => {
                    let fallback = format!("Could not connect {}.", clean(&name));
                    if let Some(ConnOverlay::Add(flow)) = c.overlay.as_mut() {
                        flow.fail_app(&or_words(&message, &fallback));
                    } else {
                        applied.notice = Some(or_words(&message, "Could not start sign-in."));
                    }
                }
            }
        }
        AppResult::Accounts(result) => {
            c.app.accounts = Some(match result {
                Ok(accounts) => Load::Done(accounts),
                Err(message) => Load::Failed(message),
            });
        }
        AppResult::Disconnected(result) => {
            c.app.busy = false;
            match result {
                Ok(connector) => {
                    if matches!(c.overlay, Some(ConnOverlay::Confirm(_))) {
                        c.overlay = None;
                    }
                    if c.app.link_for(&connector.id).is_some() {
                        c.app.link = None;
                    }
                    upsert_connector(c, connector);
                    applied.notice = Some(
                        "Account disconnected. Approvals given before are no longer usable.".into(),
                    );
                }
                Err(message) => {
                    let text = or_words(&message, "Could not disconnect the account.");
                    if let Some(ConnOverlay::Confirm(confirm)) = c.overlay.as_mut() {
                        confirm.fail(&text);
                    } else {
                        applied.notice = Some(text);
                    }
                }
            }
        }
        AppResult::Tools {
            connector_id,
            result,
        } => {
            let load = match result {
                Ok(mut found) => {
                    found.tools = sort_tools_read_only_first(&found.tools);
                    Load::Done(found)
                }
                Err(message) => {
                    Load::Failed(or_words(&message, "Could not load tools from Composio."))
                }
            };
            c.app.tools.insert(connector_id, load);
            c.clamp_rows();
        }
        AppResult::VersionUpdated(result) => {
            c.app.busy = false;
            match result {
                Ok(connector) => {
                    let id = connector.id.clone();
                    let version = connector
                        .composio
                        .as_ref()
                        .map(|k| k.version.clone())
                        .unwrap_or_default();
                    upsert_connector(c, connector);
                    applied.notice = Some(format!(
                        "Updated to {}. Approvals given before are no longer usable.",
                        clean(&version)
                    ));
                    c.app.tools.insert(id.clone(), Load::Loading);
                    applied.calls = vec![tools_call(view.company_id, &id)];
                }
                Err(message) => {
                    applied.notice =
                        Some(or_words(&message, "Could not update the toolkit version."));
                }
            }
        }
        AppResult::Triggers {
            connector_id,
            result,
        } => {
            c.app.triggers.insert(
                connector_id,
                match result {
                    Ok(list) => Load::Done(list),
                    Err(message) => {
                        Load::Failed(or_words(&message, "Could not load the triggers."))
                    }
                },
            );
            c.clamp_rows();
        }
        AppResult::Types(result) => {
            if let Some(ConnOverlay::TriggerTypes(pick)) = c.overlay.as_mut() {
                pick.types = Some(match result {
                    Ok(types) => Load::Done(types),
                    Err(message) => {
                        Load::Failed(or_words(&message, "Could not load the trigger types."))
                    }
                });
            }
        }
        AppResult::TriggerSaved {
            what,
            trigger_id,
            result,
        } => {
            if let (TriggerWrite::Pause(_), Some(id)) = (what, trigger_id.as_ref()) {
                c.app.pausing.remove(id);
            }
            match result {
                Ok(trigger) => {
                    if matches!(what, TriggerWrite::Create | TriggerWrite::Change)
                        && matches!(c.overlay, Some(ConnOverlay::Trigger(_)))
                    {
                        c.overlay = None;
                    }
                    let name = clean(&trigger.name);
                    let id = trigger.id.clone();
                    let connector_id = trigger.connector_id.clone();
                    c.app.upsert_trigger(trigger);
                    applied.notice = Some(match what {
                        TriggerWrite::Create => format!("Added {name}."),
                        TriggerWrite::Change => format!("{name} is saved."),
                        TriggerWrite::Pause(true) => format!("{name} is paused."),
                        TriggerWrite::Pause(false) => format!("{name} is on again."),
                        TriggerWrite::Release => format!("{name} can create tasks again."),
                    });
                    if what == TriggerWrite::Create && c.open.as_ref() == Some(&connector_id) {
                        let rows = c.detail_rows();
                        let target = DetailRow::Trigger(id);
                        if let Some(at) = rows.iter().position(|r| r == &target) {
                            c.detail_index = at;
                        }
                    }
                    c.clamp_rows();
                }
                Err(message) => {
                    let fallback = match what {
                        TriggerWrite::Create => "Could not add the trigger.",
                        TriggerWrite::Change => "Could not save the trigger.",
                        TriggerWrite::Pause(true) => "Could not pause the trigger.",
                        TriggerWrite::Pause(false) => "Could not resume the trigger.",
                        TriggerWrite::Release => "Could not let the trigger create tasks again.",
                    };
                    if what == TriggerWrite::Release
                        && let Some(id) = trigger_id.as_ref()
                    {
                        c.app.released.retain(|(of, _)| of != id);
                    }
                    match c.overlay.as_mut() {
                        Some(ConnOverlay::Trigger(form))
                            if matches!(what, TriggerWrite::Create | TriggerWrite::Change) =>
                        {
                            form.fail(&message, fallback);
                        }
                        _ => applied.notice = Some(or_words(&message, fallback)),
                    }
                }
            }
        }
        AppResult::TriggerDeleted { trigger_id, result } => match result {
            Ok(()) => {
                if matches!(c.overlay, Some(ConnOverlay::Confirm(_))) {
                    c.overlay = None;
                }
                c.app.remove_trigger(&trigger_id);
                c.clamp_rows();
                applied.notice = Some("Trigger removed. The tasks it made stay.".into());
            }
            Err(message) => {
                let text = or_words(&message, "Could not remove the trigger.");
                if let Some(ConnOverlay::Confirm(confirm)) = c.overlay.as_mut() {
                    confirm.fail(&text);
                } else {
                    applied.notice = Some(text);
                }
            }
        },
        AppResult::Events { trigger_id, result } => {
            c.app.events.insert(
                trigger_id,
                match result {
                    Ok(list) => Load::Done(list),
                    Err(message) => Load::Failed(or_words(&message, "Could not load the events.")),
                },
            );
        }
    }
    applied
}

// ---- What a page needs -------------------------------------------------------------

/// What the Composio side of Connectors reads from the rest of the app.
pub struct PageView<'a> {
    pub company_id: &'a CompanyId,
    pub api_level: u32,
    /// `composio.status`, once it has come.
    pub composio: Option<&'a ComposioStatus>,
}

impl PageView<'_> {
    pub fn has_composio(&self) -> bool {
        self.api_level >= COMPOSIO_API_LEVEL
    }

    pub fn has_triggers(&self) -> bool {
        self.api_level >= TRIGGERS_API_LEVEL
    }

    pub fn key_set(&self) -> bool {
        self.has_composio() && self.composio.is_some_and(|s| s.key.set)
    }

    pub fn triggers_on(&self) -> bool {
        self.has_triggers() && self.composio.is_some_and(|s| s.triggers.on)
    }
}

fn tools_call(company_id: &CompanyId, id: &ConnectorId) -> ConnCall {
    ConnCall::App(AppCall::Tools(ComposioToolkitToolsParams {
        company_id: company_id.clone(),
        connector_id: id.clone(),
        search: None,
    }))
}

/// `composio.toolkits` for the featured apps, once, when the key is set.
pub fn ensure_toolkits(c: &mut Connectors, view: &PageView<'_>) -> Vec<ConnCall> {
    if !view.key_set() || c.app.toolkits.is_some() {
        return Vec::new();
    }
    c.app.toolkits = Some(Load::Loading);
    vec![ConnCall::App(AppCall::Toolkits(ComposioToolkitsParams {
        search: None,
    }))]
}

/// `composio.accounts`, once: the month's Composio calls, which the list and an app's page
/// show. Without `refresh` it reads only this computer's records.
pub fn ensure_accounts(c: &mut Connectors, view: &PageView<'_>) -> Vec<ConnCall> {
    if !view.has_composio() || c.app.accounts.is_some() {
        return Vec::new();
    }
    c.app.accounts = Some(Load::Loading);
    vec![ConnCall::App(AppCall::Accounts(ComposioAccountsParams {
        company_id: view.company_id.clone(),
        refresh: None,
    }))]
}

/// What an app's page asks for when it opens: its tools, the month's calls and its triggers,
/// each once. An MCP connector asks for none of these.
pub fn page_calls(c: &mut Connectors, view: &PageView<'_>, connector: &Connector) -> Vec<ConnCall> {
    if !is_composio(connector) || !view.has_composio() {
        return Vec::new();
    }
    let id = &connector.id;
    let mut calls = Vec::new();
    if !c.app.tools.contains_key(id) {
        c.app.tools.insert(id.clone(), Load::Loading);
        calls.push(tools_call(view.company_id, id));
    }
    calls.extend(ensure_accounts(c, view));
    if view.has_triggers() && !c.app.triggers.contains_key(id) {
        c.app.triggers.insert(id.clone(), Load::Loading);
        calls.push(ConnCall::App(AppCall::Triggers(TriggersListParams {
            company_id: view.company_id.clone(),
            connector_id: Some(id.clone()),
        })));
    }
    calls
}

/// `r`: everything Composio on the page is asked for again.
pub fn forget_loaded(c: &mut Connectors) {
    c.app.toolkits = None;
    c.app.tools.clear();
    c.app.accounts = None;
    c.app.triggers.clear();
    c.app.events.clear();
}

// ---- Keys on an app's page ------------------------------------------------------------

/// The pick of a trigger type before the form.
#[derive(Debug, Clone)]
pub struct TypePick {
    pub connector_id: ConnectorId,
    pub types: Option<Load<Vec<TriggerType>>>,
    pub index: usize,
}

fn selected_trigger(c: &Connectors) -> Option<Trigger> {
    match c.detail_rows().get(c.detail_index)? {
        DetailRow::Trigger(id) => c.app.trigger(id).cloned(),
        _ => None,
    }
}

fn update_params(view: &ConnView<'_>, trigger: &Trigger) -> TriggersUpdateParams {
    TriggersUpdateParams {
        company_id: view.company_id.clone(),
        trigger_id: trigger.id.clone(),
        paused: None,
        rule: None,
        agent_id: None,
        template: None,
        per_hour: None,
        per_day: None,
        resume: None,
        release: None,
    }
}

/// A key on a Composio app's page. `None` hands it to the keys every connector shares.
pub fn page_key(
    c: &mut Connectors,
    key: KeyEvent,
    view: &ConnView<'_>,
    connector: &Connector,
) -> Option<ConnEffect> {
    let composio = connector.composio.as_ref()?;
    let id = connector.id.clone();
    let page = view.page();
    match key.code {
        KeyCode::Char('t') => {
            if matches!(c.app.tools.get(&id), Some(Load::Loading)) {
                return Some(ConnEffect::Handled);
            }
            c.app.tools.insert(id.clone(), Load::Loading);
            Some(ConnEffect::Calls(vec![tools_call(view.company_id, &id)]))
        }
        KeyCode::Char('C') => Some(ConnEffect::Notice(
            "A Composio app has no credential here. Press i to sign in to its account again."
                .into(),
        )),
        KeyCode::Char('i') => {
            if c.app.busy {
                return Some(ConnEffect::Handled);
            }
            c.app.busy = true;
            Some(send(
                c,
                key,
                vec![ConnCall::App(AppCall::Connect(Box::new(
                    ComposioConnectParams {
                        company_id: view.company_id.clone(),
                        toolkit: composio.toolkit.clone(),
                        connector_id: Some(connector.id.clone()),
                        name: Some(connector.name.clone()),
                        slug: None,
                        api_key: None,
                    },
                )))],
            ))
        }
        KeyCode::Char('d') => {
            let can = matches!(
                composio.account_status,
                ComposioAccountStatus::Active
                    | ComposioAccountStatus::Pending
                    | ComposioAccountStatus::Expired
            );
            if !can {
                return Some(ConnEffect::Notice(
                    "No account is connected to disconnect.".into(),
                ));
            }
            if c.app.busy {
                return Some(ConnEffect::Handled);
            }
            c.overlay = Some(ConnOverlay::Confirm(Confirm::new(
                ConnConfirm::Disconnect { connector_id: id },
                "Disconnect this account?",
                format!(
                    "Disconnect {}? Agents will no longer be able to call its tools until you sign in again, and approvals given before stop working.",
                    clean(&connector.name)
                ),
                "Confirm disconnect",
                "Disconnecting…",
            )));
            Some(ConnEffect::Handled)
        }
        KeyCode::Char('u') => {
            let latest = c
                .app
                .tools
                .get(&id)
                .and_then(Load::done)
                .and_then(|t| t.latest_version.clone());
            if !has_newer_version(&composio.version, latest.as_deref()) {
                return Some(ConnEffect::Notice(
                    "This app is on the newest version Composio has.".into(),
                ));
            }
            if c.app.busy {
                return Some(ConnEffect::Handled);
            }
            c.app.busy = true;
            Some(send(
                c,
                key,
                vec![ConnCall::App(AppCall::UpdateVersion(
                    ComposioUpdateVersionParams {
                        company_id: view.company_id.clone(),
                        connector_id: id,
                        version: latest,
                    },
                ))],
            ))
        }
        KeyCode::Char('n') if page.has_triggers() => {
            if !page.triggers_on() {
                return Some(ConnEffect::Notice(triggers_off_words(view.composio).into()));
            }
            c.overlay = Some(ConnOverlay::TriggerTypes(TypePick {
                connector_id: id.clone(),
                types: Some(Load::Loading),
                index: 0,
            }));
            Some(ConnEffect::Calls(vec![ConnCall::App(AppCall::Types(
                TriggersTypesParams {
                    company_id: view.company_id.clone(),
                    connector_id: id,
                },
            ))]))
        }
        KeyCode::Char('e' | 'p' | 'y' | 'x' | ' ') | KeyCode::Enter => {
            let trigger = selected_trigger(c)?;
            trigger_key(c, key, view, &trigger)
        }
        _ => None,
    }
}

fn trigger_key(
    c: &mut Connectors,
    key: KeyEvent,
    view: &ConnView<'_>,
    trigger: &Trigger,
) -> Option<ConnEffect> {
    match key.code {
        KeyCode::Enter | KeyCode::Char(' ') => {
            if c.app.events_open.as_ref() == Some(&trigger.id) {
                c.app.events_open = None;
                return Some(ConnEffect::Handled);
            }
            c.app.events_open = Some(trigger.id.clone());
            if c.app.events.contains_key(&trigger.id) {
                return Some(ConnEffect::Handled);
            }
            c.app.events.insert(trigger.id.clone(), Load::Loading);
            Some(ConnEffect::Calls(vec![ConnCall::App(AppCall::Events(
                TriggersEventsParams {
                    company_id: view.company_id.clone(),
                    trigger_id: Some(trigger.id.clone()),
                    limit: Some(EVENTS_PAGE),
                },
            ))]))
        }
        KeyCode::Char('e') => {
            c.overlay = Some(ConnOverlay::Trigger(Box::new(TriggerForm::change(
                trigger,
                view.agents,
            ))));
            Some(ConnEffect::Handled)
        }
        KeyCode::Char('p') => {
            if !c.app.pausing.insert(trigger.id.clone()) {
                return Some(ConnEffect::Handled);
            }
            let paused = !trigger.paused;
            Some(send(
                c,
                key,
                vec![ConnCall::App(AppCall::UpdateTrigger {
                    params: Box::new(TriggersUpdateParams {
                        paused: Some(paused),
                        ..update_params(view, trigger)
                    }),
                    what: TriggerWrite::Pause(paused),
                })],
            ))
        }
        KeyCode::Char('y') => {
            let since = trigger.held.as_ref().map(|h| h.since);
            let Some(since) = since.filter(|_| shows_hold(trigger)) else {
                return Some(ConnEffect::Notice(
                    "This trigger is not held, so it can already create tasks.".into(),
                ));
            };
            if !c.app.released.insert((trigger.id.clone(), since)) {
                return Some(ConnEffect::Handled);
            }
            Some(send(
                c,
                key,
                vec![ConnCall::App(AppCall::UpdateTrigger {
                    params: Box::new(TriggersUpdateParams {
                        release: Some(true),
                        ..update_params(view, trigger)
                    }),
                    what: TriggerWrite::Release,
                })],
            ))
        }
        KeyCode::Char('x') => {
            c.overlay = Some(ConnOverlay::Confirm(Confirm::new(
                ConnConfirm::DeleteTrigger {
                    trigger_id: trigger.id.clone(),
                },
                "Remove this trigger?",
                format!(
                    "Remove {}? Composio stops sending its events. The tasks it made stay.",
                    clean(&trigger.name)
                ),
                "Remove it",
                "Removing…",
            )));
            Some(ConnEffect::Handled)
        }
        _ => None,
    }
}

/// "Triggers are off." and what turns them on (`TriggersCard.tsx`).
pub fn triggers_off_words(status: Option<&ComposioStatus>) -> &'static str {
    if status.is_some_and(|s| s.triggers.linked) {
        "Triggers are off. Turn them on in Settings → Composio."
    } else {
        "Triggers are off. They need this computer linked to zerohead Connect, which receives events while it sleeps. Link it in Settings → Remote access first."
    }
}

/// The call a confirmed question of an app's page sends.
pub fn confirmed_call(kind: &ConnConfirm, company_id: &CompanyId) -> Option<ConnCall> {
    Some(match kind {
        ConnConfirm::Disconnect { connector_id } => {
            ConnCall::App(AppCall::Disconnect(ComposioDisconnectParams {
                company_id: company_id.clone(),
                connector_id: connector_id.clone(),
            }))
        }
        ConnConfirm::DeleteTrigger { trigger_id } => {
            ConnCall::App(AppCall::DeleteTrigger(TriggersDeleteParams {
                company_id: company_id.clone(),
                trigger_id: trigger_id.clone(),
            }))
        }
        _ => return None,
    })
}

/// Keys on the list of trigger types.
pub fn types_key(
    c: &mut Connectors,
    mut pick: TypePick,
    key: KeyEvent,
    view: &ConnView<'_>,
) -> ConnEffect {
    let count = match pick.types.as_ref() {
        Some(Load::Done(types)) => types.len(),
        _ => 0,
    };
    match key.code {
        KeyCode::Esc => return ConnEffect::Handled,
        KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab if count > 0 => {
            pick.index = cycle(pick.index, count, true);
        }
        KeyCode::Char('k') | KeyCode::Up | KeyCode::BackTab if count > 0 => {
            pick.index = cycle(pick.index, count, false);
        }
        KeyCode::Enter => {
            if let Some(Load::Done(types)) = pick.types.as_ref()
                && let Some(kind) = types.get(pick.index)
            {
                let mut form = TriggerForm::add(pick.connector_id.clone(), kind, view.agents);
                // The Enter that chose the type must not walk on in the form.
                form.held = true;
                c.overlay = Some(ConnOverlay::Trigger(Box::new(form)));
                return ConnEffect::Handled;
            }
        }
        _ => {}
    }
    c.overlay = Some(ConnOverlay::TriggerTypes(pick));
    ConnEffect::Handled
}

/// Keys in the trigger form.
pub fn form_key(
    c: &mut Connectors,
    mut form: TriggerForm,
    key: KeyEvent,
    view: &ConnView<'_>,
) -> ConnEffect {
    use crate::triggers::FormOutcome;
    let outcome = form.key(key, view.company_id);
    let effect = match outcome {
        FormOutcome::Close => return ConnEffect::Handled,
        FormOutcome::Stay => ConnEffect::Handled,
        FormOutcome::Create(params) => {
            ConnEffect::Calls(vec![ConnCall::App(AppCall::CreateTrigger(params))])
        }
        FormOutcome::Update(params) => {
            ConnEffect::Calls(vec![ConnCall::App(AppCall::UpdateTrigger {
                params,
                what: TriggerWrite::Change,
            })])
        }
    };
    c.overlay = Some(ConnOverlay::Trigger(Box::new(form)));
    effect
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::connectors::tests::{agent, connector};
    use crate::connectors::{AddFocus, AddStep, ChooseRow, choose_rows, on_key};
    use crossterm::event::KeyModifiers;
    use zerohead_core::composio::{ComposioKeyState, ConnectorComposio};
    use zerohead_core::connectors::{ConnectorApproval, ConnectorToolInfo};
    use zerohead_core::triggers::{TriggerOutcome, TriggersStatus};
    use zerohead_core::{Agent, TaskId};

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn status(set: bool, on: bool) -> ComposioStatus {
        ComposioStatus {
            key: ComposioKeyState { set },
            verified_at: None,
            error: None,
            triggers: TriggersStatus {
                on,
                linked: true,
                since: None,
            },
        }
    }

    struct World {
        company: CompanyId,
        agents: Vec<Agent>,
        status: Option<ComposioStatus>,
        api_level: u32,
    }

    impl World {
        fn new(api_level: u32, status: Option<ComposioStatus>) -> Self {
            Self {
                company: CompanyId::from("c1"),
                agents: vec![agent("a1", "Ada")],
                status,
                api_level,
            }
        }

        fn view(&self) -> ConnView<'_> {
            ConnView {
                company_id: &self.company,
                agents: &self.agents,
                known: &self.agents,
                api_level: self.api_level,
                composio: self.status.as_ref(),
                granular_connector_access: None,
                use_all_connectors: None,
            }
        }
    }

    fn toolkit(slug: &str, name: &str, featured: bool, api_key: bool) -> ComposioToolkit {
        ComposioToolkit {
            slug: slug.into(),
            name: name.into(),
            description: format!("{name} for agents"),
            auth_schemes: vec![if api_key { "API_KEY" } else { "OAUTH2" }.into()],
            managed_auth_schemes: if api_key {
                vec![]
            } else {
                vec!["OAUTH2".into()]
            },
            latest_version: None,
            featured,
        }
    }

    pub(crate) fn app_connector(id: &str, name: &str, status: ComposioAccountStatus) -> Connector {
        Connector {
            kind: ConnectorKind::Composio,
            composio: Some(ConnectorComposio {
                toolkit: name.to_lowercase(),
                version: "20250101_00".into(),
                account_id: None,
                account_status: status,
                user_id: None,
                imported: false,
            }),
            ..connector(id, name, ConnectorApproval::Never)
        }
    }

    fn tool(name: &str, read_only: bool) -> ConnectorToolInfo {
        ConnectorToolInfo {
            name: name.into(),
            exposed_name: format!("x_gmail_{name}"),
            description: "does a thing".into(),
            needs_approval: false,
            read_only,
        }
    }

    fn tools(list: Vec<ConnectorToolInfo>, latest: Option<&str>) -> ComposioToolkitToolsResult {
        ComposioToolkitToolsResult {
            tools: list,
            skipped: vec![],
            skipped_total: 0,
            pinned_version: "20250101_00".into(),
            latest_version: latest.map(str::to_owned),
        }
    }

    fn calls(effect: Option<ConnEffect>) -> Vec<ConnCall> {
        match effect {
            Some(ConnEffect::Calls(calls)) => calls,
            other => panic!("expected calls, got {other:?}"),
        }
    }

    fn base() -> Connectors {
        Connectors {
            list: Some(vec![]),
            grants: Some(vec![]),
            presets: Some(vec![]),
            ..Connectors::default()
        }
    }

    /// The app's page open, its tools and triggers known.
    fn on_page(world: &World, status: ComposioAccountStatus) -> Connectors {
        let mut c = base();
        c.list = Some(vec![app_connector("k1", "Gmail", status)]);
        c.open = Some(ConnectorId::from("k1"));
        c.app.tools.insert(
            ConnectorId::from("k1"),
            Load::Done(tools(
                vec![tool("send_email", false), tool("list_emails", true)],
                None,
            )),
        );
        if world.api_level >= TRIGGERS_API_LEVEL {
            c.app
                .triggers
                .insert(ConnectorId::from("k1"), Load::Done(vec![]));
        }
        c
    }

    #[test]
    fn new_connector_offers_featured_apps_first_and_a_search_asks_composio() {
        let world = World::new(11, Some(status(true, false)));
        let mut c = base();
        let sent = calls(on_key(&mut c, press(KeyCode::Char('n')), &world.view()));
        assert_eq!(
            sent,
            vec![ConnCall::App(AppCall::Toolkits(ComposioToolkitsParams {
                search: None
            }))]
        );
        apply(
            &mut c,
            &world.view().page(),
            AppResult::Toolkits {
                search: String::new(),
                result: Ok(vec![
                    toolkit("gmail", "Gmail", true, false),
                    toolkit("zendesk", "Zendesk", false, false),
                ]),
            },
        );
        let rows = choose_rows(&c, &world.view().page());
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert!(matches!(&rows[0], ChooseRow::Toolkit(t) if t.slug == "gmail"));
        assert!(matches!(&rows[1], ChooseRow::Toolkit(t) if t.slug == "zendesk"));
        assert_eq!(rows[2], ChooseRow::Custom);
        // `/` types a search; Enter asks Composio once and is not held as a write.
        on_key(&mut c, press(KeyCode::Char('/')), &world.view());
        for ch in "zen".chars() {
            on_key(&mut c, press(KeyCode::Char(ch)), &world.view());
        }
        let sent = calls(on_key(&mut c, press(KeyCode::Enter), &world.view()));
        assert_eq!(
            sent,
            vec![ConnCall::App(AppCall::Toolkits(ComposioToolkitsParams {
                search: Some("zen".into())
            }))]
        );
        assert_eq!(c.latch, None);
        apply(
            &mut c,
            &world.view().page(),
            AppResult::Toolkits {
                search: "zen".into(),
                result: Ok(vec![toolkit("zendesk", "Zendesk", false, false)]),
            },
        );
        let rows = choose_rows(&c, &world.view().page());
        assert!(matches!(&rows[0], ChooseRow::Toolkit(t) if t.slug == "zendesk"));
    }

    #[test]
    fn without_a_key_new_connector_points_to_settings_and_asks_composio_nothing() {
        let world = World::new(11, Some(status(false, false)));
        let mut c = base();
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('n')), &world.view()),
            Some(ConnEffect::Handled)
        );
        assert_eq!(
            choose_rows(&c, &world.view().page())[0],
            ChooseRow::Settings
        );
        // `/` does nothing without a key.
        on_key(&mut c, press(KeyCode::Char('/')), &world.view());
        assert!(matches!(&c.overlay, Some(ConnOverlay::Add(f)) if !f.searching));
        assert_eq!(
            on_key(&mut c, press(KeyCode::Enter), &world.view()),
            Some(ConnEffect::OpenComposioSettings)
        );
        assert!(c.overlay.is_none());
    }

    #[test]
    fn below_level_11_new_connector_has_no_composio() {
        let world = World::new(10, Some(status(true, true)));
        let mut c = base();
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('n')), &world.view()),
            Some(ConnEffect::Handled)
        );
        assert_eq!(
            choose_rows(&c, &world.view().page()),
            vec![ChooseRow::Custom]
        );
        assert!(c.app.toolkits.is_none());
    }

    #[test]
    fn an_app_connects_once_and_its_sign_in_link_never_prints() {
        let world = World::new(12, Some(status(true, true)));
        let mut c = base();
        on_key(&mut c, press(KeyCode::Char('n')), &world.view());
        c.app.toolkits = Some(Load::Done(vec![toolkit("gmail", "Gmail", true, false)]));
        // Enter on the app opens its step on Back: a held Enter goes back and sends nothing.
        on_key(&mut c, press(KeyCode::Enter), &world.view());
        assert!(
            matches!(&c.overlay, Some(ConnOverlay::Add(f)) if f.step == AddStep::App && f.focus == AddFocus::Back)
        );
        on_key(&mut c, press(KeyCode::Enter), &world.view());
        assert!(matches!(&c.overlay, Some(ConnOverlay::Add(f)) if f.step == AddStep::Choose));
        on_key(&mut c, press(KeyCode::Enter), &world.view());
        on_key(&mut c, press(KeyCode::Tab), &world.view());
        let sent = calls(on_key(&mut c, press(KeyCode::Enter), &world.view()));
        let [ConnCall::App(AppCall::Connect(params))] = sent.as_slice() else {
            panic!("{sent:?}")
        };
        assert_eq!(params.toolkit, "gmail");
        assert!(params.api_key.is_none());
        for _ in 0..3 {
            assert_eq!(
                on_key(&mut c, press(KeyCode::Enter), &world.view()),
                Some(ConnEffect::Handled)
            );
        }
        let link = ["https://", "connect.example.test/", "made-up-link"].concat();
        let applied = apply(
            &mut c,
            &world.view().page(),
            AppResult::Connected {
                name: "Gmail".into(),
                result: Ok((
                    app_connector("k1", "Gmail", ComposioAccountStatus::Pending),
                    Some(SignInLink::new(link.clone())),
                )),
            },
        );
        assert!(c.overlay.is_none());
        assert_eq!(c.open, Some(ConnectorId::from("k1")));
        assert_eq!(
            c.app
                .link_for(&ConnectorId::from("k1"))
                .map(SignInLink::reveal),
            Some(link.as_str())
        );
        assert!(!format!("{c:?}").contains(&link));
        assert!(!format!("{applied:?}").contains(&link));
        // The page asks for its call log, tools, the month's calls and triggers, once each.
        let names: Vec<&str> = applied
            .calls
            .iter()
            .map(|call| match call {
                ConnCall::Calls(_) => "calls",
                ConnCall::App(AppCall::Tools(_)) => "tools",
                ConnCall::App(AppCall::Accounts(_)) => "accounts",
                ConnCall::App(AppCall::Triggers(_)) => "triggers",
                _ => "other",
            })
            .collect();
        assert_eq!(names, ["calls", "tools", "accounts", "triggers"]);
    }

    #[test]
    fn an_api_key_app_takes_its_key_masked_and_it_is_gone_once_sent() {
        let world = World::new(11, Some(status(true, false)));
        let mut c = base();
        on_key(&mut c, press(KeyCode::Char('n')), &world.view());
        c.app.toolkits = Some(Load::Done(vec![toolkit("brevo", "Brevo", true, true)]));
        on_key(&mut c, press(KeyCode::Enter), &world.view());
        assert!(matches!(&c.overlay, Some(ConnOverlay::Add(f)) if f.focus == AddFocus::AppKey));
        let key = ["made", "up", "key"].join("-");
        for ch in key.chars() {
            on_key(&mut c, press(KeyCode::Char(ch)), &world.view());
        }
        // Enter never lands on Connect.
        on_key(&mut c, press(KeyCode::Enter), &world.view());
        assert!(matches!(&c.overlay, Some(ConnOverlay::Add(f)) if f.focus == AddFocus::AppKey));
        assert!(!format!("{c:?}").contains(&key));
        on_key(&mut c, press(KeyCode::Tab), &world.view());
        let sent = calls(on_key(&mut c, press(KeyCode::Enter), &world.view()));
        let [ConnCall::App(AppCall::Connect(params))] = sent.as_slice() else {
            panic!("{sent:?}")
        };
        assert_eq!(
            params.api_key.as_ref().map(|k| k.expose()),
            Some(key.as_str())
        );
        assert!(!format!("{sent:?}").contains(&key));
        let Some(ConnOverlay::Add(flow)) = c.overlay.as_ref() else {
            panic!("the form closed")
        };
        assert!(flow.app_key.is_empty(), "the buffer still holds the key");
        apply(
            &mut c,
            &world.view().page(),
            AppResult::Connected {
                name: "Brevo".into(),
                result: Err(String::new()),
            },
        );
        let Some(ConnOverlay::Add(flow)) = c.overlay.as_ref() else {
            panic!("the form closed")
        };
        assert_eq!(
            flow.error.as_deref(),
            Some("Could not connect Brevo. The API key is not kept here; type it again.")
        );
    }

    #[test]
    fn a_key_of_spaces_is_not_sent_and_left_right_move_between_connect_and_back() {
        let world = World::new(11, Some(status(true, false)));
        let mut c = base();
        on_key(&mut c, press(KeyCode::Char('n')), &world.view());
        c.app.toolkits = Some(Load::Done(vec![toolkit("brevo", "Brevo", true, true)]));
        on_key(&mut c, press(KeyCode::Enter), &world.view());
        let focus = |c: &Connectors| match &c.overlay {
            Some(ConnOverlay::Add(f)) => f.focus,
            other => panic!("{other:?}"),
        };
        // ←/→ in the key field do not leave it.
        on_key(&mut c, press(KeyCode::Right), &world.view());
        assert_eq!(focus(&c), AddFocus::AppKey);
        for _ in 0..3 {
            on_key(&mut c, press(KeyCode::Char(' ')), &world.view());
        }
        on_key(&mut c, press(KeyCode::Tab), &world.view());
        assert_eq!(focus(&c), AddFocus::Connect);
        // Only spaces: the app's words, and nothing goes.
        assert_eq!(
            on_key(&mut c, press(KeyCode::Enter), &world.view()),
            Some(ConnEffect::Handled)
        );
        let Some(ConnOverlay::Add(flow)) = c.overlay.as_ref() else {
            panic!("the form closed")
        };
        assert_eq!(flow.error.as_deref(), Some("Type the Brevo API key."));
        // The two buttons sit side by side: → and ← move between them.
        on_key(&mut c, press(KeyCode::Right), &world.view());
        assert_eq!(focus(&c), AddFocus::Back);
        on_key(&mut c, press(KeyCode::Left), &world.view());
        assert_eq!(focus(&c), AddFocus::Connect);
    }

    #[test]
    fn the_sign_in_is_followed_by_events_and_its_link_goes_when_it_ends() {
        let world = World::new(11, Some(status(true, false)));
        let mut c = on_page(&world, ComposioAccountStatus::Pending);
        let link = || SignInLink::new(["https://", "connect.example.test/x"].concat());
        c.app.link = Some((ConnectorId::from("k1"), link()));
        // Still pending: the link stays.
        c.note_event(&Event::ConnectorUpdated {
            connector: app_connector("k1", "Gmail", ComposioAccountStatus::Pending),
        });
        assert!(c.app.link.is_some());
        c.note_event(&Event::ConnectorUpdated {
            connector: app_connector("k1", "Gmail", ComposioAccountStatus::Active),
        });
        assert!(c.app.link.is_none());
        assert_eq!(
            c.open_connector()
                .and_then(|k| k.composio.as_ref())
                .map(|k| k.account_status),
            Some(ComposioAccountStatus::Active)
        );
        // Leaving the page drops it too.
        c.app.link = Some((ConnectorId::from("k1"), link()));
        on_key(&mut c, press(KeyCode::Esc), &world.view());
        assert!(c.app.link.is_none());
    }

    #[test]
    fn an_apps_page_puts_read_only_tools_first_and_t_asks_for_them_again() {
        let world = World::new(11, Some(status(true, false)));
        let mut c = on_page(&world, ComposioAccountStatus::Active);
        apply(
            &mut c,
            &world.view().page(),
            AppResult::Tools {
                connector_id: ConnectorId::from("k1"),
                result: Ok(tools(
                    vec![tool("send_email", false), tool("list_emails", true)],
                    None,
                )),
            },
        );
        assert_eq!(
            c.detail_rows()[..2],
            [
                DetailRow::Tool("list_emails".into()),
                DetailRow::Tool("send_email".into())
            ]
        );
        let sent = calls(on_key(&mut c, press(KeyCode::Char('t')), &world.view()));
        assert!(matches!(
            sent.as_slice(),
            [ConnCall::App(AppCall::Tools(_))]
        ));
        // While they load, t asks nothing more.
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('t')), &world.view()),
            Some(ConnEffect::Handled)
        );
        // An app has no credential to replace.
        assert!(matches!(
            on_key(&mut c, press(KeyCode::Char('C')), &world.view()),
            Some(ConnEffect::Notice(_))
        ));
        assert!(c.overlay.is_none());
    }

    #[test]
    fn reconnect_disconnect_and_update_are_one_call_per_press() {
        let world = World::new(11, Some(status(true, false)));
        let mut c = on_page(&world, ComposioAccountStatus::Expired);
        let sent = calls(on_key(&mut c, press(KeyCode::Char('i')), &world.view()));
        assert!(
            matches!(sent.as_slice(), [ConnCall::App(AppCall::Connect(p))] if p.api_key.is_none() && p.toolkit == "gmail")
        );
        // Held, and while it goes, i sends nothing more.
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('i')), &world.view()),
            Some(ConnEffect::Handled)
        );
        on_key(&mut c, press(KeyCode::Char('j')), &world.view());
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('i')), &world.view()),
            Some(ConnEffect::Handled)
        );
        apply(
            &mut c,
            &world.view().page(),
            AppResult::Connected {
                name: "Gmail".into(),
                result: Ok((
                    app_connector("k1", "Gmail", ComposioAccountStatus::Active),
                    None,
                )),
            },
        );
        // d asks first; Go back is where it starts.
        on_key(&mut c, press(KeyCode::Char('d')), &world.view());
        let Some(ConnOverlay::Confirm(confirm)) = c.overlay.as_ref() else {
            panic!("no question")
        };
        assert!(
            confirm
                .body
                .contains("Agents will no longer be able to call its tools")
        );
        assert_eq!(
            on_key(&mut c, press(KeyCode::Enter), &world.view()),
            Some(ConnEffect::Handled)
        );
        assert!(c.overlay.is_none());
        on_key(&mut c, press(KeyCode::Char('d')), &world.view());
        on_key(&mut c, press(KeyCode::Tab), &world.view());
        let sent = calls(on_key(&mut c, press(KeyCode::Enter), &world.view()));
        assert!(matches!(
            sent.as_slice(),
            [ConnCall::App(AppCall::Disconnect(_))]
        ));
        let applied = apply(
            &mut c,
            &world.view().page(),
            AppResult::Disconnected(Ok(app_connector(
                "k1",
                "Gmail",
                ComposioAccountStatus::Disconnected,
            ))),
        );
        assert_eq!(
            applied.notice.as_deref(),
            Some("Account disconnected. Approvals given before are no longer usable.")
        );
        // u only when Composio has a newer version.
        on_key(&mut c, press(KeyCode::Char('j')), &world.view());
        assert!(matches!(
            on_key(&mut c, press(KeyCode::Char('u')), &world.view()),
            Some(ConnEffect::Notice(_))
        ));
        c.app.tools.insert(
            ConnectorId::from("k1"),
            Load::Done(tools(vec![tool("list_emails", true)], Some("20250601_00"))),
        );
        let sent = calls(on_key(&mut c, press(KeyCode::Char('u')), &world.view()));
        assert!(
            matches!(sent.as_slice(), [ConnCall::App(AppCall::UpdateVersion(p))] if p.version.as_deref() == Some("20250601_00"))
        );
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('u')), &world.view()),
            Some(ConnEffect::Handled)
        );
    }

    #[test]
    fn the_grant_picker_sends_only_the_tools_picked() {
        let world = World::new(11, Some(status(true, false)));
        let mut c = on_page(&world, ComposioAccountStatus::Active);
        c.app.tools.insert(
            ConnectorId::from("k1"),
            Load::Done(tools(
                sort_tools_read_only_first(&[tool("send_email", false), tool("list_emails", true)]),
                None,
            )),
        );
        on_key(&mut c, press(KeyCode::Char('g')), &world.view());
        let Some(ConnOverlay::Grant(form)) = c.overlay.as_ref() else {
            panic!("no grant form")
        };
        assert!(!form.whole && form.picker.is_some());
        on_key(&mut c, press(KeyCode::Right), &world.view()); // Ada
        on_key(&mut c, press(KeyCode::Tab), &world.view());
        on_key(&mut c, press(KeyCode::Tab), &world.view()); // the picker
        // Nothing picked: the app's words.
        on_key(&mut c, press(KeyCode::Tab), &world.view()); // Give access
        on_key(&mut c, press(KeyCode::Enter), &world.view());
        let Some(ConnOverlay::Grant(form)) = c.overlay.as_ref() else {
            panic!("no grant form")
        };
        assert_eq!(
            form.error.as_deref(),
            Some("Pick at least one tool, or grant the whole connector.")
        );
        // Back to the picker: Ctrl-A takes the read-only ones; typing filters; Space picks.
        on_key(&mut c, press(KeyCode::BackTab), &world.view());
        on_key(
            &mut c,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
            &world.view(),
        );
        for ch in "send".chars() {
            on_key(&mut c, press(KeyCode::Char(ch)), &world.view());
        }
        on_key(&mut c, press(KeyCode::Char(' ')), &world.view());
        let Some(ConnOverlay::Grant(form)) = c.overlay.as_ref() else {
            panic!("no grant form")
        };
        assert_eq!(
            form.picked.iter().map(String::as_str).collect::<Vec<_>>(),
            ["list_emails", "send_email"]
        );
        on_key(&mut c, press(KeyCode::Tab), &world.view());
        let sent = calls(on_key(&mut c, press(KeyCode::Enter), &world.view()));
        let [ConnCall::Grant(params)] = sent.as_slice() else {
            panic!("{sent:?}")
        };
        assert_eq!(
            params.scope,
            zerohead_core::connectors::ConnectorGrantScope::Tools(
                ["list_emails", "send_email"].map(String::from).into()
            )
        );
    }

    /// `plan/11` §5: an app's grant never starts on every tool, even before its tools come.
    #[test]
    fn a_grant_on_an_app_starts_on_named_tools_while_its_tools_load() {
        let world = World::new(11, Some(status(true, false)));
        let mut c = on_page(&world, ComposioAccountStatus::Active);
        c.app.tools.insert(ConnectorId::from("k1"), Load::Loading);
        on_key(&mut c, press(KeyCode::Char('g')), &world.view());
        let Some(ConnOverlay::Grant(form)) = c.overlay.as_ref() else {
            panic!("no grant form")
        };
        assert!(!form.whole && form.picker.is_none());
        c.overlay = None;
        c.app
            .tools
            .insert(ConnectorId::from("k1"), Load::Failed("down".into()));
        on_key(&mut c, press(KeyCode::Char('g')), &world.view());
        assert!(matches!(&c.overlay, Some(ConnOverlay::Grant(f)) if !f.whole));
    }

    fn held_trigger() -> Trigger {
        crate::triggers::sample::trigger("g1", "k1")
    }

    #[test]
    fn triggers_add_change_pause_release_and_remove_one_call_per_press() {
        let world = World::new(12, Some(status(true, true)));
        let mut c = on_page(&world, ComposioAccountStatus::Active);
        // n asks for the types, Enter on one opens the form.
        let sent = calls(on_key(&mut c, press(KeyCode::Char('n')), &world.view()));
        assert!(matches!(
            sent.as_slice(),
            [ConnCall::App(AppCall::Types(_))]
        ));
        apply(
            &mut c,
            &world.view().page(),
            AppResult::Types(Ok(vec![TriggerType {
                slug: "GMAIL_NEW".into(),
                name: "New email".into(),
                description: "A new email arrives.".into(),
                config: serde_json::json!({}),
            }])),
        );
        on_key(&mut c, press(KeyCode::Enter), &world.view());
        assert!(matches!(c.overlay, Some(ConnOverlay::Trigger(_))));
        // The Enter that chose the type is held; Esc leaves.
        assert_eq!(
            on_key(&mut c, press(KeyCode::Enter), &world.view()),
            Some(ConnEffect::Handled)
        );
        on_key(&mut c, press(KeyCode::Esc), &world.view());
        assert!(c.overlay.is_none());

        // A held trigger on the page.
        apply(
            &mut c,
            &world.view().page(),
            AppResult::Triggers {
                connector_id: ConnectorId::from("k1"),
                result: Ok(vec![held_trigger()]),
            },
        );
        let at = c
            .detail_rows()
            .iter()
            .position(|r| r == &DetailRow::Trigger(TriggerId::from("g1")))
            .unwrap();
        c.detail_index = at;
        let sent = calls(on_key(&mut c, press(KeyCode::Char('p')), &world.view()));
        assert!(
            matches!(sent.as_slice(), [ConnCall::App(AppCall::UpdateTrigger { params, what: TriggerWrite::Pause(true) })] if params.paused == Some(true))
        );
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('p')), &world.view()),
            Some(ConnEffect::Handled)
        );
        // y lets one hold go once.
        let sent = calls(on_key(&mut c, press(KeyCode::Char('y')), &world.view()));
        assert!(
            matches!(sent.as_slice(), [ConnCall::App(AppCall::UpdateTrigger { params, what: TriggerWrite::Release })] if params.release == Some(true))
        );
        on_key(&mut c, press(KeyCode::Char('j')), &world.view());
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('y')), &world.view()),
            Some(ConnEffect::Handled)
        );
        // e opens the change form with the trigger's own values.
        on_key(&mut c, press(KeyCode::Char('e')), &world.view());
        assert!(matches!(&c.overlay, Some(ConnOverlay::Trigger(f)) if f.creates_tasks()));
        on_key(&mut c, press(KeyCode::Esc), &world.view());
        // x asks first, then sends one delete.
        on_key(&mut c, press(KeyCode::Char('x')), &world.view());
        let Some(ConnOverlay::Confirm(confirm)) = c.overlay.as_ref() else {
            panic!("no question")
        };
        assert_eq!(
            confirm.body,
            "Remove New email? Composio stops sending its events. The tasks it made stay."
        );
        on_key(&mut c, press(KeyCode::Tab), &world.view());
        let sent = calls(on_key(&mut c, press(KeyCode::Enter), &world.view()));
        assert!(matches!(
            sent.as_slice(),
            [ConnCall::App(AppCall::DeleteTrigger(_))]
        ));
        assert_eq!(
            on_key(&mut c, press(KeyCode::Enter), &world.view()),
            Some(ConnEffect::Handled)
        );
        apply(
            &mut c,
            &world.view().page(),
            AppResult::TriggerDeleted {
                trigger_id: TriggerId::from("g1"),
                result: Ok(()),
            },
        );
        assert!(c.app.triggers_of(&ConnectorId::from("k1")).is_empty());
    }

    /// The review's sequences: two held triggers, and a pause pressed again while it goes.
    #[test]
    fn each_hold_is_released_once_and_a_pause_waits_for_its_answer() {
        let world = World::new(12, Some(status(true, true)));
        let mut c = on_page(&world, ComposioAccountStatus::Active);
        let mut g2 = crate::triggers::sample::trigger("g2", "k1");
        g2.name = "Other email".into();
        apply(
            &mut c,
            &world.view().page(),
            AppResult::Triggers {
                connector_id: ConnectorId::from("k1"),
                result: Ok(vec![held_trigger(), g2]),
            },
        );
        let row = |c: &Connectors, id: &str| {
            c.detail_rows()
                .iter()
                .position(|r| r == &DetailRow::Trigger(TriggerId::from(id)))
                .unwrap()
        };
        // Selects a trigger with a key the latch does not hold, as the owner would.
        let select = |c: &mut Connectors, id: &str| {
            on_key(c, press(KeyCode::Char('j')), &world.view());
            c.detail_index = row(c, id);
        };
        let release_of = |sent: &[ConnCall]| match sent {
            [
                ConnCall::App(AppCall::UpdateTrigger {
                    params,
                    what: TriggerWrite::Release,
                }),
            ] if params.release == Some(true) => params.trigger_id.to_string(),
            other => panic!("{other:?}"),
        };
        select(&mut c, "g1");
        let sent = calls(on_key(&mut c, press(KeyCode::Char('y')), &world.view()));
        assert_eq!(release_of(&sent), "g1");
        select(&mut c, "g2");
        let sent = calls(on_key(&mut c, press(KeyCode::Char('y')), &world.view()));
        assert_eq!(release_of(&sent), "g2");
        // Back on g1: its hold was released once already.
        select(&mut c, "g1");
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('y')), &world.view()),
            Some(ConnEffect::Handled)
        );
        // g2's release fails: only g2's guard goes.
        apply(
            &mut c,
            &world.view().page(),
            AppResult::TriggerSaved {
                what: TriggerWrite::Release,
                trigger_id: Some(TriggerId::from("g2")),
                result: Err(String::new()),
            },
        );
        select(&mut c, "g1");
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('y')), &world.view()),
            Some(ConnEffect::Handled)
        );
        select(&mut c, "g2");
        let sent = calls(on_key(&mut c, press(KeyCode::Char('y')), &world.view()));
        assert_eq!(release_of(&sent), "g2");

        // p, move away and back, p: the first pause is still on its way, so nothing more goes.
        select(&mut c, "g1");
        let sent = calls(on_key(&mut c, press(KeyCode::Char('p')), &world.view()));
        assert!(matches!(
            sent.as_slice(),
            [ConnCall::App(AppCall::UpdateTrigger {
                what: TriggerWrite::Pause(true),
                ..
            })]
        ));
        on_key(&mut c, press(KeyCode::Char('j')), &world.view());
        on_key(&mut c, press(KeyCode::Char('k')), &world.view());
        c.detail_index = row(&c, "g1");
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('p')), &world.view()),
            Some(ConnEffect::Handled)
        );
        // Its answer frees it: the next p resumes the trigger it paused.
        let mut paused = held_trigger();
        paused.paused = true;
        apply(
            &mut c,
            &world.view().page(),
            AppResult::TriggerSaved {
                what: TriggerWrite::Pause(true),
                trigger_id: Some(TriggerId::from("g1")),
                result: Ok(paused),
            },
        );
        select(&mut c, "g1");
        let sent = calls(on_key(&mut c, press(KeyCode::Char('p')), &world.view()));
        assert!(matches!(
            sent.as_slice(),
            [ConnCall::App(AppCall::UpdateTrigger {
                what: TriggerWrite::Pause(false),
                ..
            })]
        ));
        // A failure frees it too.
        apply(
            &mut c,
            &world.view().page(),
            AppResult::TriggerSaved {
                what: TriggerWrite::Pause(false),
                trigger_id: Some(TriggerId::from("g1")),
                result: Err(String::new()),
            },
        );
        select(&mut c, "g1");
        assert!(matches!(
            on_key(&mut c, press(KeyCode::Char('p')), &world.view()),
            Some(ConnEffect::Calls(_))
        ));
    }

    #[test]
    fn triggers_that_are_off_say_so_and_below_level_12_n_is_nothing() {
        let world = World::new(12, Some(status(true, false)));
        let mut c = on_page(&world, ComposioAccountStatus::Active);
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('n')), &world.view()),
            Some(ConnEffect::Notice(
                "Triggers are off. Turn them on in Settings → Composio.".into()
            ))
        );
        let world = World::new(11, Some(status(true, true)));
        let mut c = on_page(&world, ComposioAccountStatus::Active);
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('n')), &world.view()),
            None
        );
        assert!(c.app.triggers.is_empty());
    }

    #[test]
    fn events_load_once_and_the_servers_events_keep_them_current() {
        let world = World::new(12, Some(status(true, true)));
        let mut c = on_page(&world, ComposioAccountStatus::Active);
        c.app
            .triggers
            .insert(ConnectorId::from("k1"), Load::Done(vec![held_trigger()]));
        c.detail_index = c.detail_rows().len() - 1;
        let sent = calls(on_key(&mut c, press(KeyCode::Enter), &world.view()));
        assert!(
            matches!(sent.as_slice(), [ConnCall::App(AppCall::Events(p))] if p.limit == Some(EVENTS_PAGE))
        );
        // Closing and opening again asks nothing.
        on_key(&mut c, press(KeyCode::Enter), &world.view());
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char(' ')), &world.view()),
            Some(ConnEffect::Handled)
        );
        apply(
            &mut c,
            &world.view().page(),
            AppResult::Events {
                trigger_id: TriggerId::from("g1"),
                result: Ok(vec![]),
            },
        );
        let event = TriggerEvent {
            id: zerohead_core::TriggerEventId::from("e1"),
            trigger_id: Some(TriggerId::from("g1")),
            event_type: "x".into(),
            received_at: 1,
            summary: "A new email".into(),
            outcome: TriggerOutcome::CreatedTask,
            task_id: Some(TaskId::from("t1")),
            detail: None,
            payload: serde_json::json!({}),
        };
        c.note_event(&Event::TriggerEvent {
            event: Box::new(event),
        });
        assert_eq!(
            c.app.events[&TriggerId::from("g1")].done().map(Vec::len),
            Some(1)
        );
        let mut released = held_trigger();
        released.held = None;
        c.note_event(&Event::TriggerUpdated {
            trigger: Box::new(released),
        });
        assert!(
            c.app.triggers_of(&ConnectorId::from("k1"))[0]
                .held
                .is_none()
        );
        c.note_event(&Event::TriggerDeleted {
            trigger_id: TriggerId::from("g1"),
        });
        assert!(c.app.triggers_of(&ConnectorId::from("k1")).is_empty());
        assert!(c.app.events_open.is_none());
    }
}
