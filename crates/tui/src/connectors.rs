//! Connectors (Milestone 7): the list, one connector, adding one, testing it, per-tool approval,
//! grants and the call log. Pure state, rules and key handling, with the calls it asks for; no
//! drawing (`connectors_ui.rs`). Every call is one the web app makes
//! (`web/src/pages/ConnectorsPage.tsx`, `ConnectorDetailPage.tsx`, `AddConnectorForm.tsx`).
//!
//! A credential is typed into a masked field, moved into the call when the owner sends it, and
//! is not in this state afterwards. It never prints (`Masked`, `Credential`), is never drawn
//! (a dot per character), and is never returned by the server.

use std::collections::{BTreeSet, HashMap};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use zerohead_core::composio::{ComposioConnectParams, ComposioStatus, ComposioToolkit};
use zerohead_core::connectors::{
    Connector, ConnectorApproval, ConnectorAuth, ConnectorCall, ConnectorCallStatus,
    ConnectorGrant, ConnectorGrantResult, ConnectorGrantScope, ConnectorPreset,
    ConnectorPresetStatus, ConnectorResult, ConnectorTestResult, ConnectorToolInfo,
    ConnectorsCallsParams, ConnectorsCallsResult, ConnectorsCreateParams, ConnectorsDeleteParams,
    ConnectorsGrantParams, ConnectorsGrantsParams, ConnectorsGrantsResult, ConnectorsListParams,
    ConnectorsListResult, ConnectorsPresetsResult, ConnectorsRevokeParams,
    ConnectorsSetCredentialParams, ConnectorsSetToolApprovalParams, ConnectorsTestParams,
    ConnectorsUpdateParams, Credential,
};
use zerohead_core::rpc::{CompanySettingsResult, CompanySettingsUpdateParams, Empty};
use zerohead_core::{
    Agent, AgentId, CompanyId, CompanySettings, ConnectorCallId, ConnectorId, ErrorCode, Event,
    TriggerId,
};
use zeroize::{Zeroize, Zeroizing};

use crate::client::RpcClient;
use crate::composio::toolkit_needs_api_key;
use crate::composio_app::{AppCall, AppResult, AppState, Load, PageView, TypePick, is_composio};
use crate::confirm::{Confirm, ConfirmKey};
use crate::keys::{WritesOnPress, cycle, edit_line as edit_text, enter_next};
use crate::triggers::TriggerForm;

/// The calls page of the app.
pub const CALLS_PAGE: u32 = 20;
/// Compact connector tools, per-tool enable/disable, and granular access control (`plan/41`).
pub const CONNECTOR_TOOL_CONTROLS_API_LEVEL: u32 = 41;
const MAX_TEXT: usize = 200;

// ---- The credential --------------------------------------------------------

/// The most a credential may hold, in bytes. The buffer is reserved once at this size, so typing
/// never moves the text to a new buffer and leaves an old one behind.
const SECRET_BYTES: usize = 8192;

/// What the owner types as a credential. It prints as nothing, is wiped when dropped, and
/// leaves only through [`Masked::take`], into the call.
#[derive(Clone)]
pub struct Masked(Zeroizing<String>);

impl Default for Masked {
    fn default() -> Self {
        Self(Zeroizing::new(String::with_capacity(SECRET_BYTES)))
    }
}

impl Masked {
    pub fn len(&self) -> usize {
        self.0.chars().count()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Types one key into the buffer: a character, Backspace, Ctrl-U (clear). `false` when the
    /// key is not an editing key.
    pub fn type_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            if key.code == KeyCode::Char('u') {
                self.wipe();
                return true;
            }
            return false;
        }
        if key.modifiers.contains(KeyModifiers::ALT) {
            return false;
        }
        match key.code {
            KeyCode::Backspace => {
                self.0.pop();
                true
            }
            KeyCode::Char(ch) if !ch.is_control() => {
                if self.0.len() + ch.len_utf8() <= SECRET_BYTES {
                    self.0.push(ch);
                }
                true
            }
            _ => false,
        }
    }

    /// The characters, for a field that shows what is typed (a pairing code shown on the other
    /// computer's own screen). Never for a password.
    pub fn reveal(&self) -> &str {
        self.0.as_str()
    }

    pub fn wipe(&mut self) {
        self.0.zeroize();
    }

    #[cfg(test)]
    pub fn push_for_test(&mut self, ch: char) -> bool {
        self.type_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE))
    }

    /// Moves the text out and leaves the field empty, with a fresh buffer.
    pub(crate) fn take(&mut self) -> Credential {
        Credential::new(std::mem::replace(
            &mut *self.0,
            String::with_capacity(SECRET_BYTES),
        ))
    }
}

impl std::fmt::Debug for Masked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Masked({} characters)", self.len())
    }
}

// ---- Words (`web/src/lib/connectors.ts`) -------------------------------------

pub fn describe_auth(auth: &ConnectorAuth) -> String {
    match auth {
        ConnectorAuth::None => "No credential".into(),
        ConnectorAuth::Bearer => "Bearer token".into(),
        ConnectorAuth::Header { name } => format!("Header {name}"),
    }
}

pub fn describe_approval(rule: &ConnectorApproval) -> String {
    match rule {
        ConnectorApproval::Always => "Every call needs your approval.".into(),
        ConnectorApproval::Never => "No call needs your approval.".into(),
        ConnectorApproval::Only(tools) if tools.is_empty() => "No call needs your approval.".into(),
        ConnectorApproval::Only(tools) => format!(
            "Only these need your approval: {}.",
            tools.iter().cloned().collect::<Vec<_>>().join(", ")
        ),
        ConnectorApproval::AllExcept(tools) if tools.is_empty() => {
            "Every call needs your approval.".into()
        }
        ConnectorApproval::AllExcept(tools) => format!(
            "Everything needs your approval except: {}.",
            tools.iter().cloned().collect::<Vec<_>>().join(", ")
        ),
    }
}

pub fn describe_scope(scope: &ConnectorGrantScope) -> String {
    match scope {
        ConnectorGrantScope::Connector => "Every tool".into(),
        ConnectorGrantScope::Tools(tools) => format!(
            "Only {}",
            tools.iter().cloned().collect::<Vec<_>>().join(", ")
        ),
    }
}

pub fn call_status_label(status: ConnectorCallStatus) -> &'static str {
    match status {
        ConnectorCallStatus::Ok => "Done",
        ConnectorCallStatus::ToolError => "The tool reported an error",
        ConnectorCallStatus::Denied => "Refused",
        ConnectorCallStatus::NeedsApproval => "Waiting for your approval",
        ConnectorCallStatus::Failed => "Failed",
        ConnectorCallStatus::TimedOut => "Timed out",
        ConnectorCallStatus::Cancelled => "Cancelled",
    }
}

/// The failure in zerohead's words, then the detail the gateway wrote (never a secret).
pub fn describe_test_failure(kind: &str, detail: &str) -> String {
    let lead = match kind {
        "timed_out" => "The server took too long.",
        "cancelled" => "The test was cancelled.",
        "unauthorized" => "The server refused the credential.",
        "not_found" => "The server could not find that resource.",
        "unreachable" => "The server could not be reached.",
        "protocol" => "The server did not answer the way an MCP server does.",
        "too_large" => "The server sent more than zerohead accepts.",
        "unsupported" => "The server asked for something this version cannot do.",
        _ => "The test failed.",
    };
    if detail.is_empty() {
        lead.into()
    } else {
        format!("{lead} {detail}")
    }
}

/// Text from an outside server, on one line and cut (`capOutsideText`).
pub fn cap_outside_text(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max {
        let cut: String = flat.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    } else {
        flat
    }
}

/// `My GitHub Server` becomes `mygithubserv`: lowercase letters and digits, 12 at most, and no
/// leading digit.
pub fn suggest_slug(name: &str) -> String {
    let slug: String = name
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .collect();
    slug.trim_start_matches(|c: char| c.is_ascii_digit())
        .chars()
        .take(12)
        .collect()
}

/// Tool names typed as a list: commas or spaces, no empty entries, no repeats.
pub fn parse_tool_names(text: &str) -> BTreeSet<String> {
    text.split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn valid_slug(slug: &str) -> bool {
    let mut chars = slug.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && slug.len() <= 12
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

// ---- Editing helpers -------------------------------------------------------

fn is_cycle_key(code: KeyCode) -> Option<bool> {
    match code {
        KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => Some(true),
        KeyCode::Left | KeyCode::Char('h') => Some(false),
        _ => None,
    }
}

// ---- Add a connector ---------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddStep {
    Choose,
    Fields,
    /// A Composio app was chosen: its API key when it takes one, then Connect.
    App,
}

/// One row of the Choose step: Composio's apps first, as in the app, then the presets, then
/// any other MCP server.
#[derive(Debug, Clone, PartialEq)]
pub enum ChooseRow {
    /// No Composio key yet: this row opens Settings → Composio.
    Settings,
    Toolkit(ComposioToolkit),
    Preset(ConnectorPreset),
    Custom,
}

pub fn choose_rows(c: &Connectors, page: &PageView<'_>) -> Vec<ChooseRow> {
    let mut rows = Vec::new();
    if page.has_composio() {
        match page.composio {
            Some(status) if !status.key.set => rows.push(ChooseRow::Settings),
            Some(_) => {
                if let Some(Load::Done(list)) = c.app.toolkits.as_ref() {
                    rows.extend(
                        crate::composio::shown_toolkits(list, &c.app.toolkits_search)
                            .into_iter()
                            .cloned()
                            .map(ChooseRow::Toolkit),
                    );
                }
            }
            None => {}
        }
    }
    rows.extend(c.presets.iter().flatten().cloned().map(ChooseRow::Preset));
    rows.push(ChooseRow::Custom);
    rows
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddFocus {
    Server,
    Name,
    Slug,
    Url,
    Auth,
    HeaderName,
    Credential,
    /// A Composio app's own API key.
    AppKey,
    Add,
    /// "Connect <app>".
    Connect,
    Back,
}

impl WritesOnPress for AddFocus {
    fn writes(self) -> bool {
        matches!(self, Self::Add | Self::Connect)
    }
}

/// Bearer token, a header of its own, or none (`AddConnectorForm.tsx`).
pub const AUTH_CHOICES: [&str; 3] = ["Bearer token", "A header of its own", "None"];

#[derive(Debug, Clone)]
pub struct AddFlow {
    pub step: AddStep,
    /// Choose: the presets, then "Any other MCP server".
    pub choose_index: usize,
    /// `None` is a custom server.
    pub preset: Option<ConnectorPreset>,
    pub server_index: usize,
    pub name: String,
    pub slug: String,
    pub slug_touched: bool,
    pub url: String,
    pub auth_index: usize,
    pub header_name: String,
    pub credential: Masked,
    /// The credential was sent and is no longer here: type it again after a failure.
    pub credential_sent: bool,
    pub focus: AddFocus,
    pub error: Option<String>,
    pub submitting: bool,
    pub held: bool,
    /// `/` on the Choose step: the search of Composio's apps being typed.
    pub searching: bool,
    pub search: String,
    /// The Composio app chosen (`AddStep::App`).
    pub toolkit: Option<ComposioToolkit>,
    /// Its API key, when it takes one. Gone once sent, as the credential is.
    pub app_key: Masked,
    pub app_key_sent: bool,
}

impl Default for AddFlow {
    fn default() -> Self {
        Self::new()
    }
}

impl AddFlow {
    fn new() -> Self {
        Self {
            searching: false,
            search: String::new(),
            toolkit: None,
            app_key: Masked::default(),
            app_key_sent: false,
            step: AddStep::Choose,
            choose_index: 0,
            preset: None,
            server_index: 0,
            name: String::new(),
            slug: String::new(),
            slug_touched: false,
            url: String::new(),
            auth_index: 0,
            header_name: String::new(),
            credential: Masked::default(),
            credential_sent: false,
            focus: AddFocus::Name,
            error: None,
            submitting: false,
            held: false,
        }
    }

    pub fn needs_credential(&self) -> bool {
        match &self.preset {
            Some(preset) => preset.auth != ConnectorAuth::None,
            None => self.auth_index != 2,
        }
    }

    pub fn app_needs_key(&self) -> bool {
        self.toolkit.as_ref().is_some_and(toolkit_needs_api_key)
    }

    pub fn ring(&self) -> Vec<AddFocus> {
        let mut ring = Vec::new();
        if self.step == AddStep::App {
            if self.app_needs_key() {
                ring.push(AddFocus::AppKey);
            }
            ring.extend([AddFocus::Connect, AddFocus::Back]);
            return ring;
        }
        match &self.preset {
            Some(preset) => {
                if preset.servers.len() > 1 {
                    ring.push(AddFocus::Server);
                }
            }
            None => {
                ring.extend([
                    AddFocus::Name,
                    AddFocus::Slug,
                    AddFocus::Url,
                    AddFocus::Auth,
                ]);
                if self.auth_index == 1 {
                    ring.push(AddFocus::HeaderName);
                }
            }
        }
        if self.needs_credential() {
            ring.push(AddFocus::Credential);
        }
        ring.extend([AddFocus::Add, AddFocus::Back]);
        ring
    }

    fn move_focus(&mut self, forward: bool) {
        let ring = self.ring();
        let at = ring.iter().position(|f| *f == self.focus).unwrap_or(0);
        self.focus = ring[cycle(at, ring.len(), forward)];
    }

    /// Enter: on to the next field, never onto Add (Tab reaches it).
    fn enter_next(&mut self) {
        let ring = self.ring();
        let at = ring.iter().position(|f| *f == self.focus).unwrap_or(0);
        self.focus = enter_next(self.focus, ring[cycle(at, ring.len(), true)]);
    }

    fn open_fields(&mut self, preset: Option<ConnectorPreset>) {
        self.step = AddStep::Fields;
        self.preset = preset;
        self.server_index = 0;
        self.error = None;
        self.credential.wipe();
        self.credential_sent = false;
        self.focus = self.ring()[0];
    }

    fn back(&mut self) {
        self.step = AddStep::Choose;
        self.error = None;
        self.credential.wipe();
        self.credential_sent = false;
        self.toolkit = None;
        self.app_key.wipe();
        self.app_key_sent = false;
    }

    /// A Composio app was chosen. The focus starts on its key, or on Back: Tab reaches Connect.
    fn open_app(&mut self, toolkit: ComposioToolkit) {
        self.step = AddStep::App;
        self.toolkit = Some(toolkit);
        self.error = None;
        self.app_key.wipe();
        self.app_key_sent = false;
        self.focus = if self.app_needs_key() {
            AddFocus::AppKey
        } else {
            AddFocus::Back
        };
    }

    /// Moves an API-key app's key into the call; the field is empty afterwards.
    fn submit_app(&mut self, company_id: &CompanyId) -> Option<ComposioConnectParams> {
        self.error = None;
        let toolkit = self.toolkit.clone()?;
        let needs = self.app_needs_key();
        if needs && self.app_key.reveal().trim().is_empty() {
            self.error = Some(format!(
                "Type the {} API key.",
                crate::memory_ui::clean(&toolkit.name)
            ));
            return None;
        }
        let api_key = needs.then(|| self.app_key.take());
        self.app_key_sent = needs;
        self.submitting = true;
        self.held = true;
        Some(ComposioConnectParams {
            company_id: company_id.clone(),
            toolkit: toolkit.slug,
            connector_id: None,
            name: Some(toolkit.name),
            slug: None,
            api_key,
        })
    }

    pub fn fail_app(&mut self, message: &str) {
        self.submitting = false;
        self.error = Some(if self.app_key_sent {
            format!("{message} The API key is not kept here; type it again.")
        } else {
            message.to_owned()
        });
    }

    pub fn fail(&mut self, message: &str) {
        self.submitting = false;
        let text = message.trim();
        self.error = Some(format!(
            "{} Nothing was added. The credential is not kept here; type it again.",
            if text.is_empty() {
                "Could not add the connector."
            } else {
                text
            }
        ));
    }

    /// Checks the fields as the web form does, then moves the credential into the call. The
    /// field is empty afterwards.
    fn submit(&mut self, company_id: &CompanyId) -> Option<ConnectorsCreateParams> {
        self.error = None;
        let params = match &self.preset {
            Some(preset) => {
                let server = preset
                    .servers
                    .get(self.server_index)
                    .map(|s| s.slug.clone());
                ConnectorsCreateParams {
                    company_id: company_id.clone(),
                    preset_id: Some(preset.id.clone()),
                    preset_server: server,
                    slug: None,
                    name: None,
                    url: None,
                    auth: None,
                    credential: None,
                    headers: None,
                    approval: None,
                }
            }
            None => {
                let name = self.name.trim().to_owned();
                if name.is_empty() {
                    self.error = Some("Give the connector a name.".into());
                    return None;
                }
                if !valid_slug(&self.slug) {
                    self.error = Some(
                        "The short name is 1 to 12 lowercase letters and digits, starting with a letter."
                            .into(),
                    );
                    return None;
                }
                let url = self.url.trim().to_owned();
                if url.is_empty() {
                    self.error = Some("Give the server's address.".into());
                    return None;
                }
                let auth = match self.auth_index {
                    0 => ConnectorAuth::Bearer,
                    1 => {
                        let header = self.header_name.trim().to_owned();
                        if header.is_empty() {
                            self.error = Some("Give the header's name.".into());
                            return None;
                        }
                        ConnectorAuth::Header { name: header }
                    }
                    _ => ConnectorAuth::None,
                };
                ConnectorsCreateParams {
                    company_id: company_id.clone(),
                    preset_id: None,
                    preset_server: None,
                    slug: Some(self.slug.clone()),
                    name: Some(name),
                    url: Some(url),
                    auth: Some(auth),
                    credential: None,
                    headers: None,
                    approval: None,
                }
            }
        };
        let mut params = params;
        if self.needs_credential() && self.credential.is_empty() {
            self.error = Some("Type the credential.".into());
            return None;
        }
        if self.needs_credential() {
            params.credential = Some(self.credential.take());
            self.credential_sent = true;
        }
        self.submitting = true;
        self.held = true;
        Some(params)
    }
}

// ---- Grant access ----------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantFocus {
    Agent,
    Scope,
    Tools,
    Grant,
    Cancel,
}

#[derive(Debug, Clone)]
pub struct GrantForm {
    pub connector_id: ConnectorId,
    /// `None` until the owner picks one, as in the app: nothing is granted by default.
    pub agent_index: Option<usize>,
    /// Every tool of the connector, or only the named ones.
    pub whole: bool,
    pub tools: String,
    /// A Composio app's tools, read-only first: the owner picks from them instead of typing.
    pub picker: Option<Vec<ConnectorToolInfo>>,
    pub picked: BTreeSet<String>,
    pub filter: String,
    pub pick_index: usize,
    pub focus: GrantFocus,
    pub error: Option<String>,
    pub submitting: bool,
    pub held: bool,
}

impl WritesOnPress for GrantFocus {
    fn writes(self) -> bool {
        self == Self::Grant
    }
}

impl GrantForm {
    /// A Composio app's grant starts on the tools the owner names, as in the app, even while
    /// its tools load (then they are typed): it never starts on every tool.
    pub(crate) fn new(
        connector_id: ConnectorId,
        is_composio: bool,
        picker: Option<Vec<ConnectorToolInfo>>,
    ) -> Self {
        Self {
            connector_id,
            agent_index: None,
            whole: !is_composio,
            tools: String::new(),
            picker,
            picked: BTreeSet::new(),
            filter: String::new(),
            pick_index: 0,
            focus: GrantFocus::Agent,
            error: None,
            submitting: false,
            held: false,
        }
    }

    /// The picker's tools that match what is typed, by name or description.
    pub fn shown_tools(&self) -> Vec<&ConnectorToolInfo> {
        let q = self.filter.trim().to_lowercase();
        self.picker
            .iter()
            .flatten()
            .filter(|t| {
                q.is_empty()
                    || t.name.to_lowercase().contains(&q)
                    || t.description.to_lowercase().contains(&q)
            })
            .collect()
    }

    /// Up and Down move in the list, Space picks, Ctrl-A takes the read-only tools, Ctrl-X
    /// clears, any other character filters. `false` leaves the key to the form.
    fn picker_key(&mut self, key: KeyEvent) -> bool {
        if self.focus != GrantFocus::Tools || self.picker.is_none() {
            return false;
        }
        let count = self.shown_tools().len();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Up => self.pick_index = self.pick_index.saturating_sub(1),
            KeyCode::Down => self.pick_index = (self.pick_index + 1).min(count.saturating_sub(1)),
            KeyCode::Char(' ') => {
                if let Some(name) = self
                    .shown_tools()
                    .get(self.pick_index)
                    .map(|t| t.name.clone())
                    && !self.picked.remove(&name)
                {
                    self.picked.insert(name);
                }
            }
            KeyCode::Char('a') if ctrl => {
                self.picked = self
                    .picker
                    .iter()
                    .flatten()
                    .filter(|t| t.read_only)
                    .map(|t| t.name.clone())
                    .collect();
            }
            KeyCode::Char('x') if ctrl => self.picked.clear(),
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Enter | KeyCode::Esc => return false,
            _ => {
                if !edit_text(&mut self.filter, key, 64) {
                    return false;
                }
                self.pick_index = 0;
            }
        }
        self.error = None;
        true
    }

    fn ring(&self) -> Vec<GrantFocus> {
        let mut ring = vec![GrantFocus::Agent, GrantFocus::Scope];
        if !self.whole {
            ring.push(GrantFocus::Tools);
        }
        ring.extend([GrantFocus::Grant, GrantFocus::Cancel]);
        ring
    }

    fn move_focus(&mut self, forward: bool) {
        let ring = self.ring();
        let at = ring.iter().position(|f| *f == self.focus).unwrap_or(0);
        self.focus = ring[cycle(at, ring.len(), forward)];
    }

    /// Enter: on to the next field, never onto Give access (Tab reaches it).
    fn enter_next(&mut self) {
        let ring = self.ring();
        let at = ring.iter().position(|f| *f == self.focus).unwrap_or(0);
        self.focus = enter_next(self.focus, ring[cycle(at, ring.len(), true)]);
    }

    fn pick_agent(&mut self, len: usize, forward: bool) {
        if len == 0 {
            return;
        }
        self.agent_index = Some(match self.agent_index {
            None if forward => 0,
            None => len - 1,
            Some(i) => cycle(i, len, forward),
        });
        self.error = None;
    }

    fn submit(
        &mut self,
        company_id: &CompanyId,
        agents: &[Agent],
    ) -> Option<ConnectorsGrantParams> {
        self.error = None;
        let Some(agent) = self.agent_index.and_then(|i| agents.get(i)) else {
            self.error = Some("Choose an agent.".into());
            return None;
        };
        let scope = if self.whole {
            ConnectorGrantScope::Connector
        } else {
            let tools = if self.picker.is_some() {
                self.picked.clone()
            } else {
                parse_tool_names(&self.tools)
            };
            if tools.is_empty() {
                self.error = Some(if self.picker.is_some() {
                    "Pick at least one tool, or grant the whole connector.".into()
                } else {
                    "Name at least one tool, or grant the whole connector.".into()
                });
                return None;
            }
            ConnectorGrantScope::Tools(tools)
        };
        self.submitting = true;
        self.held = true;
        Some(ConnectorsGrantParams {
            company_id: company_id.clone(),
            connector_id: self.connector_id.clone(),
            agent_id: agent.id.clone(),
            scope,
        })
    }

    pub fn fail(&mut self, message: &str) {
        self.submitting = false;
        let text = message.trim();
        self.error = Some(if text.is_empty() {
            "Could not grant access.".into()
        } else {
            text.to_owned()
        });
    }
}

// ---- Replace the credential ----------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaceFocus {
    Field,
    Save,
    Cancel,
}

impl WritesOnPress for ReplaceFocus {
    fn writes(self) -> bool {
        self == Self::Save
    }
}

/// `ConnectorDetailPage.tsx`'s "Replace": a new credential, typed once into a masked field.
#[derive(Debug, Clone)]
pub struct ReplaceForm {
    pub connector_id: ConnectorId,
    pub credential: Masked,
    /// The credential was sent and is no longer here: type it again after a failure.
    pub credential_sent: bool,
    pub focus: ReplaceFocus,
    pub error: Option<String>,
    pub submitting: bool,
    pub held: bool,
}

impl ReplaceForm {
    fn new(connector_id: ConnectorId) -> Self {
        Self {
            connector_id,
            credential: Masked::default(),
            credential_sent: false,
            focus: ReplaceFocus::Field,
            error: None,
            submitting: false,
            held: false,
        }
    }

    fn move_focus(&mut self, forward: bool) {
        let ring = [
            ReplaceFocus::Field,
            ReplaceFocus::Save,
            ReplaceFocus::Cancel,
        ];
        let at = ring.iter().position(|f| *f == self.focus).unwrap_or(0);
        self.focus = ring[cycle(at, ring.len(), forward)];
    }

    /// Checks, then moves the credential into the call. The field is empty afterwards.
    fn submit(&mut self, company_id: &CompanyId) -> Option<ConnectorsSetCredentialParams> {
        self.error = None;
        if self.credential.is_empty() {
            self.error = Some("Type the new credential.".into());
            return None;
        }
        self.submitting = true;
        self.held = true;
        self.credential_sent = true;
        Some(ConnectorsSetCredentialParams {
            company_id: company_id.clone(),
            connector_id: self.connector_id.clone(),
            credential: self.credential.take(),
        })
    }

    pub fn fail(&mut self, message: &str) {
        self.submitting = false;
        let text = message.trim();
        self.error = Some(format!(
            "{} The old credential is unchanged. The new one is not kept here; type it again.",
            if text.is_empty() {
                "Could not replace the credential."
            } else {
                text
            }
        ));
    }
}

// ---- State -----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnConfirm {
    Delete {
        connector_id: ConnectorId,
        name: String,
    },
    Revoke {
        connector_id: ConnectorId,
        agent_id: AgentId,
    },
    /// Switching a tool's approval off lets agents call it without asking.
    ApprovalOff {
        connector_id: ConnectorId,
        tool: String,
    },
    /// A Composio app's account (`composio.disconnect`).
    Disconnect {
        connector_id: ConnectorId,
    },
    DeleteTrigger {
        trigger_id: TriggerId,
    },
    DisableAllTools {
        connector_id: ConnectorId,
        name: String,
        tools: Vec<String>,
    },
}

#[derive(Debug, Clone)]
pub enum ConnOverlay {
    Add(Box<AddFlow>),
    Grant(Box<GrantForm>),
    Replace(Box<ReplaceForm>),
    Confirm(Confirm<ConnConfirm>),
    TriggerTypes(TypePick),
    Trigger(Box<TriggerForm>),
}

#[derive(Debug, Clone)]
pub enum TestState {
    Running,
    Failed(String),
    Done(Box<ConnectorTestResult>),
}

#[derive(Debug, Clone, Default)]
pub struct CallLog {
    pub items: Vec<ConnectorCall>,
    pub next: Option<ConnectorCallId>,
    pub loaded: bool,
    pub loading: bool,
    pub error: Option<String>,
}

/// One selectable row on a connector's page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetailRow {
    Tool(String),
    Grant(AgentId),
    Trigger(TriggerId),
}

#[derive(Debug, Clone, Default)]
pub struct Connectors {
    pub list: Option<Vec<Connector>>,
    pub list_loading: bool,
    pub list_error: Option<String>,
    pub presets: Option<Vec<ConnectorPreset>>,
    pub presets_loading: bool,
    pub presets_error: Option<String>,
    pub grants: Option<Vec<ConnectorGrant>>,
    pub index: usize,
    pub open: Option<ConnectorId>,
    pub detail_index: usize,
    pub tests: HashMap<ConnectorId, TestState>,
    pub calls: HashMap<ConnectorId, CallLog>,
    pub overlay: Option<ConnOverlay>,
    /// The key that sent the last call. The same key is ignored until another one arrives.
    pub latch: Option<KeyCode>,
    /// Whether tool descriptions are shown inline on a connector's detail screen (`v`).
    pub show_descriptions: bool,
    /// True when granular control is off at API level >= 41 so `detail_rows()` omits `Grant` rows.
    pub hide_grants: bool,
    /// True while a `connectors.update` call for tool controls is in flight.
    pub update_pending: bool,
    /// Composio's apps, their pages and triggers (`composio_app.rs`).
    pub app: AppState,
}

/// Partitions a connector's tools into `(read_tools, write_tools)` while keeping each group's
/// relative order. Both `detail_rows()` and the UI renderers call this so cursor navigation
/// never drifts from what is drawn.
pub fn partitioned_tools(
    tools: &[ConnectorToolInfo],
) -> (Vec<&ConnectorToolInfo>, Vec<&ConnectorToolInfo>) {
    let mut read = Vec::new();
    let mut write = Vec::new();
    for tool in tools {
        if tool.read_only {
            read.push(tool);
        } else {
            write.push(tool);
        }
    }
    (read, write)
}

impl Connectors {
    pub fn is_capturing(&self) -> bool {
        self.overlay.is_some()
    }

    pub fn is_viewing_detail(&self) -> bool {
        self.open.is_some() && self.overlay.is_none()
    }

    pub fn open_connector(&self) -> Option<&Connector> {
        let id = self.open.as_ref()?;
        self.list.as_ref()?.iter().find(|c| &c.id == id)
    }

    pub fn grants_of<'a>(
        &'a self,
        id: &'a ConnectorId,
    ) -> impl Iterator<Item = &'a ConnectorGrant> {
        self.grants
            .iter()
            .flatten()
            .filter(move |g| &g.connector_id == id)
    }

    pub fn grant_count(&self, id: &ConnectorId) -> usize {
        self.grants_of(id).count()
    }

    pub fn detail_tools(&self) -> Vec<String> {
        let Some(id) = self.open.as_ref() else {
            return Vec::new();
        };
        let slice: &[ConnectorToolInfo] = if self.open_connector().is_some_and(is_composio) {
            match self.app.tools.get(id) {
                Some(Load::Done(found)) => &found.tools,
                _ => &[],
            }
        } else {
            match self.tests.get(id) {
                Some(TestState::Done(result)) => &result.tools,
                _ => &[],
            }
        };
        let (read, write) = partitioned_tools(slice);
        read.into_iter()
            .chain(write)
            .map(|t| t.name.clone())
            .collect()
    }

    pub fn detail_rows(&self) -> Vec<DetailRow> {
        let Some(id) = self.open.as_ref() else {
            return Vec::new();
        };
        let mut rows: Vec<DetailRow> = self
            .detail_tools()
            .into_iter()
            .map(DetailRow::Tool)
            .collect();
        if !self.hide_grants {
            rows.extend(
                self.grants_of(id)
                    .map(|g| DetailRow::Grant(g.agent_id.clone())),
            );
        }
        rows.extend(
            self.app
                .triggers_of(id)
                .iter()
                .map(|t| DetailRow::Trigger(t.id.clone())),
        );
        rows
    }

    /// What one connector's page asks for when it opens: its call log, and an app's tools,
    /// the month's calls and its triggers.
    pub fn open_calls(&mut self, page: &PageView<'_>, id: &ConnectorId) -> Vec<ConnCall> {
        let mut calls = self.ensure_calls(page.company_id, id);
        if let Some(connector) = self.list.iter().flatten().find(|k| &k.id == id).cloned() {
            calls.extend(crate::composio_app::page_calls(self, page, &connector));
        }
        calls
    }

    /// Opens one connector's page from elsewhere (Home). `connector` is what the caller knows
    /// of it while the list is not loaded yet; the page's own reads go at once.
    pub fn open_page(
        &mut self,
        page: &PageView<'_>,
        id: &ConnectorId,
        connector: Option<&Connector>,
    ) -> Vec<ConnCall> {
        self.overlay = None;
        self.app.forget_link();
        self.open = Some(id.clone());
        self.detail_index = 0;
        if let Some(i) = self.list.iter().flatten().position(|k| &k.id == id) {
            self.index = i;
        }
        let mut calls = self.ensure_calls(page.company_id, id);
        if let Some(connector) = connector {
            calls.extend(crate::composio_app::page_calls(self, page, connector));
        }
        calls
    }

    /// What the screen needs when it opens: the list, the grants and the presets, once each.
    pub fn ensure_loaded(&mut self, company_id: &CompanyId) -> Vec<ConnCall> {
        let mut calls = Vec::new();
        if self.list.is_none() && !self.list_loading {
            self.list_loading = true;
            self.list_error = None;
            calls.push(ConnCall::List(ConnectorsListParams {
                company_id: company_id.clone(),
            }));
            calls.push(ConnCall::Grants(ConnectorsGrantsParams {
                company_id: company_id.clone(),
                connector_id: None,
                agent_id: None,
            }));
        }
        if self.presets.is_none() && !self.presets_loading {
            self.presets_loading = true;
            self.presets_error = None;
            calls.push(ConnCall::Presets);
        }
        calls
    }

    fn ensure_calls(&mut self, company_id: &CompanyId, id: &ConnectorId) -> Vec<ConnCall> {
        let log = self.calls.entry(id.clone()).or_default();
        if log.loaded || log.loading {
            return Vec::new();
        }
        log.loading = true;
        log.error = None;
        vec![ConnCall::Calls(calls_params(company_id, id, None))]
    }

    /// `r`: ask again for what the page shows.
    pub fn reload(&mut self, page: &PageView<'_>) -> Vec<ConnCall> {
        let company_id = page.company_id;
        let open = self.open_connector().cloned();
        self.list = None;
        self.list_loading = false;
        self.grants = None;
        self.presets = None;
        self.presets_loading = false;
        crate::composio_app::forget_loaded(self);
        let mut calls = self.ensure_loaded(company_id);
        if let Some(connector) = open {
            self.calls.remove(&connector.id);
            calls.extend(self.ensure_calls(company_id, &connector.id));
            calls.extend(crate::composio_app::page_calls(self, page, &connector));
        }
        calls.extend(crate::composio_app::ensure_accounts(self, page));
        if matches!(self.overlay, Some(ConnOverlay::Add(_))) {
            calls.extend(crate::composio_app::ensure_toolkits(self, page));
        }
        calls
    }

    /// Keeps what is on screen honest from the server's events, without asking again.
    pub fn note_event(&mut self, event: &Event) {
        self.app.note_event(event);
        match event {
            Event::ConnectorCreated { connector } | Event::ConnectorUpdated { connector } => {
                if let Some(list) = self.list.as_mut() {
                    upsert(list, connector.clone(), |c| &c.id);
                }
            }
            Event::ConnectorDeleted { connector_id } => {
                if let Some(list) = self.list.as_mut() {
                    list.retain(|c| &c.id != connector_id);
                }
                if let Some(grants) = self.grants.as_mut() {
                    grants.retain(|g| &g.connector_id != connector_id);
                }
                self.tests.remove(connector_id);
                self.calls.remove(connector_id);
                if self.open.as_ref() == Some(connector_id) {
                    self.close_detail();
                }
                if let Some(ConnOverlay::Confirm(c)) = self.overlay.as_ref()
                    && matches!(&c.kind, ConnConfirm::Delete { connector_id: id, .. } if id == connector_id)
                {
                    self.overlay = None;
                }
            }
            Event::ConnectorGranted { grant } => {
                if let Some(grants) = self.grants.as_mut() {
                    grants.retain(|g| {
                        !(g.connector_id == grant.connector_id && g.agent_id == grant.agent_id)
                    });
                    grants.push(grant.clone());
                }
            }
            Event::ConnectorRevoked {
                connector_id,
                agent_id,
            } => {
                if let Some(grants) = self.grants.as_mut() {
                    grants
                        .retain(|g| !(&g.connector_id == connector_id && &g.agent_id == agent_id));
                }
            }
            Event::ConnectorCall { call } => {
                if let Some(id) = call.connector_id.as_ref()
                    && let Some(log) = self.calls.get_mut(id)
                    && log.loaded
                {
                    log.items.retain(|c| c.id != call.id);
                    log.items.insert(0, call.clone());
                }
            }
            _ => {}
        }
        self.clamp();
    }

    fn close_detail(&mut self) {
        self.open = None;
        self.detail_index = 0;
        self.overlay = None;
        // A sign-in link is only on its app's page.
        self.app.forget_link();
        self.app.events_open = None;
    }

    pub fn leave(&mut self) {
        self.close_detail();
        self.latch = None;
    }

    pub(crate) fn clamp_rows(&mut self) {
        self.clamp();
    }

    fn clamp(&mut self) {
        let count = self.list.as_ref().map_or(0, Vec::len);
        self.index = self.index.min(count.saturating_sub(1));
        let rows = self.detail_rows().len();
        self.detail_index = self.detail_index.min(rows.saturating_sub(1));
        if self.open.is_some() && self.open_connector().is_none() && self.list.is_some() {
            self.close_detail();
        }
    }
}

fn upsert<T, K: PartialEq>(list: &mut Vec<T>, item: T, key: impl Fn(&T) -> &K) {
    if let Some(existing) = list.iter_mut().find(|e| key(e) == key(&item)) {
        *existing = item;
    } else {
        list.push(item);
    }
}

fn calls_params(
    company_id: &CompanyId,
    id: &ConnectorId,
    before: Option<ConnectorCallId>,
) -> ConnectorsCallsParams {
    ConnectorsCallsParams {
        company_id: company_id.clone(),
        connector_id: Some(id.clone()),
        agent_id: None,
        limit: Some(CALLS_PAGE),
        before,
    }
}

// ---- Calls and their answers -------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum ConnCall {
    List(ConnectorsListParams),
    Presets,
    Grants(ConnectorsGrantsParams),
    Calls(ConnectorsCallsParams),
    Create(Box<ConnectorsCreateParams>),
    Test(ConnectorsTestParams),
    SetToolApproval(ConnectorsSetToolApprovalParams),
    /// Switch on or off, or require approval for every tool (`connectors.update`).
    Update(ConnectorsUpdateParams),
    SetCredential(Box<ConnectorsSetCredentialParams>),
    Grant(ConnectorsGrantParams),
    Revoke(ConnectorsRevokeParams),
    Delete(ConnectorsDeleteParams),
    /// Toggle `granular_connector_access` or `agents_use_all_connectors` (`companies.update_settings`).
    UpdateCompanySettings(Box<CompanySettingsUpdateParams>),
    /// `composio.*` and `triggers.*` for a company (`composio_app.rs`).
    App(AppCall),
}

impl ConnCall {
    /// A call that changes something, which a held key must not send twice.
    pub fn writes(&self) -> bool {
        match self {
            ConnCall::List(_) | ConnCall::Presets | ConnCall::Grants(_) | ConnCall::Calls(_) => {
                false
            }
            ConnCall::App(call) => call.writes(),
            _ => true,
        }
    }
}

type Coded = (Option<ErrorCode>, String);

#[derive(Debug, Clone)]
pub enum ConnResult {
    List(Result<Vec<Connector>, String>),
    Presets(Result<Vec<ConnectorPreset>, String>),
    Grants(Result<Vec<ConnectorGrant>, String>),
    Calls {
        connector_id: ConnectorId,
        append: bool,
        result: Result<ConnectorsCallsResult, String>,
    },
    Created(Result<Connector, String>),
    Tested {
        connector_id: ConnectorId,
        result: Result<ConnectorTestResult, String>,
    },
    ApprovalSet {
        tool: String,
        result: Result<Connector, String>,
    },
    Updated {
        result: Result<Connector, String>,
    },
    CredentialSet(Result<Connector, String>),
    Granted(Result<ConnectorGrant, String>),
    Revoked {
        connector_id: ConnectorId,
        agent_id: AgentId,
        result: Result<(), Coded>,
    },
    Deleted {
        connector_id: ConnectorId,
        result: Result<(), Coded>,
    },
    SettingsUpdated(Result<CompanySettings, String>),
    App(AppResult),
}

pub async fn execute(client: &RpcClient, call: ConnCall) -> ConnResult {
    use crate::{format_tui_error as fe, rpc_code_and_message as coded};
    match call {
        ConnCall::App(call) => ConnResult::App(crate::composio_app::execute(client, call).await),
        ConnCall::List(p) => ConnResult::List(
            client
                .call::<_, ConnectorsListResult>("connectors.list", &p)
                .await
                .map(|r| r.connectors)
                .map_err(fe),
        ),
        ConnCall::Presets => ConnResult::Presets(
            client
                .call::<_, ConnectorsPresetsResult>("connectors.presets", &Empty {})
                .await
                .map(|r| r.presets)
                .map_err(fe),
        ),
        ConnCall::Grants(p) => ConnResult::Grants(
            client
                .call::<_, ConnectorsGrantsResult>("connectors.grants", &p)
                .await
                .map(|r| r.grants)
                .map_err(fe),
        ),
        ConnCall::Calls(p) => ConnResult::Calls {
            connector_id: p
                .connector_id
                .clone()
                .unwrap_or_else(|| ConnectorId::from("")),
            append: p.before.is_some(),
            result: client.call("connectors.calls", &p).await.map_err(fe),
        },
        ConnCall::Create(p) => ConnResult::Created(
            client
                .call::<_, ConnectorResult>("connectors.create", &*p)
                .await
                .map(|r| r.connector)
                .map_err(fe),
        ),
        ConnCall::Test(p) => ConnResult::Tested {
            connector_id: p.connector_id.clone(),
            result: client.call_slow("connectors.test", &p).await.map_err(fe),
        },
        ConnCall::SetToolApproval(p) => ConnResult::ApprovalSet {
            tool: p.tool.clone(),
            result: client
                .call::<_, ConnectorResult>("connectors.set_tool_approval", &p)
                .await
                .map(|r| r.connector)
                .map_err(fe),
        },
        ConnCall::Update(p) => ConnResult::Updated {
            result: client
                .call::<_, ConnectorResult>("connectors.update", &p)
                .await
                .map(|r| r.connector)
                .map_err(fe),
        },
        ConnCall::SetCredential(p) => ConnResult::CredentialSet(
            client
                .call::<_, ConnectorResult>("connectors.set_credential", &*p)
                .await
                .map(|r| r.connector)
                .map_err(fe),
        ),
        ConnCall::Grant(p) => ConnResult::Granted(
            client
                .call::<_, ConnectorGrantResult>("connectors.grant", &p)
                .await
                .map(|r| r.grant)
                .map_err(fe),
        ),
        ConnCall::Revoke(p) => ConnResult::Revoked {
            connector_id: p.connector_id.clone(),
            agent_id: p.agent_id.clone(),
            result: client
                .call::<_, Empty>("connectors.revoke", &p)
                .await
                .map(|_| ())
                .map_err(coded),
        },
        ConnCall::Delete(p) => ConnResult::Deleted {
            connector_id: p.connector_id.clone(),
            result: client
                .call::<_, Empty>("connectors.delete", &p)
                .await
                .map(|_| ())
                .map_err(coded),
        },
        ConnCall::UpdateCompanySettings(p) => ConnResult::SettingsUpdated(
            client
                .call::<_, CompanySettingsResult>("companies.update_settings", &*p)
                .await
                .map(|r| r.settings)
                .map_err(fe),
        ),
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Applied {
    pub notice: Option<String>,
    /// Calls to send next (the call log of a connector that was just added).
    pub calls: Vec<ConnCall>,
    /// Updated company settings when `G` or `U` toggled granular/all-connectors access.
    pub settings: Option<CompanySettings>,
}

fn message_or(message: &str, fallback: &str) -> String {
    if message.trim().is_empty() {
        fallback.to_owned()
    } else {
        message.trim().to_owned()
    }
}

pub fn apply(c: &mut Connectors, page: &PageView<'_>, result: ConnResult) -> Applied {
    let company_id = page.company_id;
    let mut applied = Applied::default();
    match result {
        ConnResult::App(result) => return crate::composio_app::apply(c, page, result),
        ConnResult::List(result) => {
            c.list_loading = false;
            match result {
                Ok(list) => {
                    if let Some(i) = c
                        .open
                        .as_ref()
                        .and_then(|id| list.iter().position(|k| &k.id == id))
                    {
                        c.index = i;
                    }
                    c.list = Some(list);
                    c.list_error = None;
                    c.clamp();
                }
                Err(message) => {
                    c.list_error = Some(message_or(&message, "Could not load connectors."));
                }
            }
        }
        ConnResult::Presets(result) => {
            c.presets_loading = false;
            match result {
                Ok(list) => {
                    c.presets = Some(list);
                    c.presets_error = None;
                }
                Err(message) => {
                    c.presets_error = Some(message_or(&message, "Could not load presets."));
                }
            }
        }
        ConnResult::Grants(result) => {
            if let Ok(list) = result {
                c.grants = Some(list);
                c.clamp();
            }
        }
        ConnResult::Calls {
            connector_id,
            append,
            result,
        } => {
            let log = c.calls.entry(connector_id).or_default();
            log.loading = false;
            match result {
                Ok(page) => {
                    if append {
                        for call in page.calls {
                            if !log.items.iter().any(|i| i.id == call.id) {
                                log.items.push(call);
                            }
                        }
                    } else {
                        log.items = page.calls;
                    }
                    log.next = page.next_before;
                    log.loaded = true;
                    log.error = None;
                }
                Err(message) => {
                    log.error = Some(message_or(&message, "Could not load the calls."));
                }
            }
        }
        ConnResult::Created(result) => match result {
            Ok(connector) => {
                c.overlay = None;
                let id = connector.id.clone();
                if let Some(list) = c.list.as_mut() {
                    upsert(list, connector.clone(), |x| &x.id);
                }
                c.index = c
                    .list
                    .as_ref()
                    .and_then(|l| l.iter().position(|x| x.id == id))
                    .unwrap_or(0);
                c.open = Some(id.clone());
                c.detail_index = 0;
                applied.notice = Some(format!(
                    "Added {}. No agent may use it until you grant access.",
                    crate::memory_ui::clean(&connector.name)
                ));
                applied.calls = c.ensure_calls(company_id, &id);
            }
            Err(message) => {
                if let Some(ConnOverlay::Add(flow)) = c.overlay.as_mut() {
                    flow.fail(&message);
                }
            }
        },
        ConnResult::Tested {
            connector_id,
            result,
        } => {
            c.tests.insert(
                connector_id,
                match result {
                    Ok(done) => TestState::Done(Box::new(done)),
                    Err(message) => {
                        TestState::Failed(message_or(&message, "Could not test the connector."))
                    }
                },
            );
            c.clamp();
        }
        ConnResult::ApprovalSet { tool, result } => match result {
            Ok(connector) => {
                if let Some(ConnOverlay::Confirm(confirm)) = c.overlay.as_ref()
                    && matches!(&confirm.kind, ConnConfirm::ApprovalOff { .. })
                {
                    c.overlay = None;
                }
                let needs = connector.approval.needs_approval(&tool);
                if let Some(list) = c.list.as_mut() {
                    upsert(list, connector, |x| &x.id);
                }
                applied.notice = Some(format!(
                    "{tool}: {}.",
                    if needs {
                        "needs your approval"
                    } else {
                        "no approval needed"
                    }
                ));
            }
            Err(message) => {
                let text = format!(
                    "{} The setting is unchanged.",
                    message_or(&message, "Could not change the approval setting.")
                );
                if let Some(ConnOverlay::Confirm(confirm)) = c.overlay.as_mut() {
                    confirm.fail(&text);
                } else {
                    applied.notice = Some(text);
                }
            }
        },
        ConnResult::Updated { result } => {
            c.update_pending = false;
            match result {
                Ok(connector) => {
                    if let Some(ConnOverlay::Confirm(confirm)) = c.overlay.as_ref()
                        && matches!(&confirm.kind, ConnConfirm::DisableAllTools { .. })
                    {
                        c.overlay = None;
                    }
                    let disabled_note = if connector.disabled_tools.is_empty() {
                        String::new()
                    } else {
                        format!(
                            " {} tool{} disabled.",
                            connector.disabled_tools.len(),
                            if connector.disabled_tools.len() == 1 {
                                ""
                            } else {
                                "s"
                            }
                        )
                    };
                    applied.notice = Some(format!(
                        "{} is {}. {}{disabled_note}",
                        crate::memory_ui::clean(&connector.name),
                        if connector.enabled { "on" } else { "off" },
                        describe_approval(&connector.approval)
                    ));
                    if let Some(list) = c.list.as_mut() {
                        upsert(list, connector, |x| &x.id);
                    }
                }
                Err(message) => {
                    let text = format!(
                        "{} Nothing changed.",
                        message_or(&message, "Could not change the connector.")
                    );
                    if let Some(ConnOverlay::Confirm(confirm)) = c.overlay.as_mut()
                        && matches!(&confirm.kind, ConnConfirm::DisableAllTools { .. })
                    {
                        confirm.fail(&text);
                    } else {
                        applied.notice = Some(text);
                    }
                }
            }
        }
        ConnResult::SettingsUpdated(result) => match result {
            Ok(settings) => {
                applied.notice = Some(if settings.granular_connector_access {
                    format!(
                        "Granular connector control is on (every agent: {}).",
                        if settings.agents_use_all_connectors {
                            "on"
                        } else {
                            "off"
                        }
                    )
                } else {
                    "Granular connector control is off (all agents can use enabled tools).".into()
                });
                applied.settings = Some(settings);
            }
            Err(message) => {
                applied.notice = Some(format!(
                    "{} Nothing changed.",
                    message_or(&message, "Could not save the setting.")
                ));
            }
        },
        ConnResult::CredentialSet(result) => match result {
            Ok(connector) => {
                c.overlay = None;
                if let Some(list) = c.list.as_mut() {
                    upsert(list, connector, |x| &x.id);
                }
                applied.notice = Some(
                    "Credential replaced. Approvals given before are no longer usable.".into(),
                );
            }
            Err(message) => {
                if let Some(ConnOverlay::Replace(form)) = c.overlay.as_mut() {
                    form.fail(&message);
                }
            }
        },
        ConnResult::Granted(result) => match result {
            Ok(grant) => {
                c.overlay = None;
                if let Some(grants) = c.grants.as_mut() {
                    grants.retain(|g| {
                        !(g.connector_id == grant.connector_id && g.agent_id == grant.agent_id)
                    });
                    grants.push(grant);
                }
                applied.notice = Some("Access granted.".into());
            }
            Err(message) => {
                if let Some(ConnOverlay::Grant(form)) = c.overlay.as_mut() {
                    form.fail(&message);
                }
            }
        },
        ConnResult::Revoked {
            connector_id,
            agent_id,
            result,
        } => match result {
            Ok(()) => {
                c.overlay = None;
                if let Some(grants) = c.grants.as_mut() {
                    grants.retain(|g| !(g.connector_id == connector_id && g.agent_id == agent_id));
                }
                applied.notice = Some("Access taken away.".into());
                c.clamp();
            }
            Err((_, message)) => {
                if let Some(ConnOverlay::Confirm(confirm)) = c.overlay.as_mut() {
                    confirm.fail(&message_or(&message, "Could not take the access away."));
                }
            }
        },
        ConnResult::Deleted {
            connector_id,
            result,
        } => match result {
            Ok(()) => {
                c.overlay = None;
                if let Some(list) = c.list.as_mut() {
                    list.retain(|x| x.id != connector_id);
                }
                if let Some(grants) = c.grants.as_mut() {
                    grants.retain(|g| g.connector_id != connector_id);
                }
                c.tests.remove(&connector_id);
                c.calls.remove(&connector_id);
                if c.open.as_ref() == Some(&connector_id) {
                    c.close_detail();
                }
                c.clamp();
                applied.notice = Some("Connector removed. The history of its calls stays.".into());
            }
            Err((code, message)) => {
                if let Some(ConnOverlay::Confirm(confirm)) = c.overlay.as_mut() {
                    confirm.fail(&if code == Some(ErrorCode::NotFound) {
                        "This connector was already removed.".to_owned()
                    } else {
                        message_or(&message, "Could not remove the connector.")
                    });
                }
            }
        },
    }
    applied
}

// ---- Keys ------------------------------------------------------------------

pub struct ConnView<'a> {
    pub company_id: &'a CompanyId,
    /// The live team: the agents a grant may be given to.
    pub agents: &'a [Agent],
    /// Every agent a record may name (an archived agent's grant stays, inert).
    pub known: &'a [Agent],
    pub api_level: u32,
    /// `composio.status`, once it has come (Settings keeps it).
    pub composio: Option<&'a ComposioStatus>,
    /// `CompanySettings.granular_connector_access` at API level >= 41.
    pub granular_connector_access: Option<bool>,
    /// `CompanySettings.agents_use_all_connectors` at API level >= 26.
    pub use_all_connectors: Option<bool>,
}

impl ConnView<'_> {
    pub fn page(&self) -> PageView<'_> {
        PageView {
            company_id: self.company_id,
            api_level: self.api_level,
            composio: self.composio,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConnEffect {
    Handled,
    Notice(String),
    Calls(Vec<ConnCall>),
    /// `r`: reload the company snapshot and these.
    Reload(Vec<ConnCall>),
    /// No Composio key yet: open Settings → Composio.
    OpenComposioSettings,
    /// `composio.status` failed: ask for it once more.
    RetryComposioStatus,
}

pub fn on_key(c: &mut Connectors, key: KeyEvent, view: &ConnView<'_>) -> Option<ConnEffect> {
    c.hide_grants = view.api_level >= CONNECTOR_TOOL_CONTROLS_API_LEVEL
        && view.granular_connector_access != Some(true);
    // A key that sent a call is ignored while it is held; any other key frees it. This holds
    // after a form or a question that sent the call has closed, so the same held key cannot
    // land on the screen underneath it.
    if let Some(latched) = c.latch {
        if latched == key.code {
            return Some(ConnEffect::Handled);
        }
        c.latch = None;
    }
    if c.overlay.is_some() {
        let effect = overlay_key(c, key, view);
        if matches!(&effect, ConnEffect::Calls(calls) if calls.iter().any(ConnCall::writes))
            && matches!(key.code, KeyCode::Enter | KeyCode::Char(' '))
        {
            c.latch = Some(key.code);
        }
        return Some(effect);
    }
    if c.open.is_some() {
        detail_key(c, key, view)
    } else {
        list_key(c, key, view)
    }
}

pub(crate) fn send(c: &mut Connectors, key: KeyEvent, calls: Vec<ConnCall>) -> ConnEffect {
    c.latch = Some(key.code);
    ConnEffect::Calls(calls)
}

fn open_add(c: &mut Connectors, view: &ConnView<'_>) -> ConnEffect {
    if c.presets.is_none() {
        return ConnEffect::Notice(match c.presets_error.as_deref() {
            Some(error) => format!("{error} Press r to try again."),
            None => "The presets are still loading.".into(),
        });
    }
    c.overlay = Some(ConnOverlay::Add(Box::default()));
    let calls = crate::composio_app::ensure_toolkits(c, &view.page());
    if calls.is_empty() {
        ConnEffect::Handled
    } else {
        ConnEffect::Calls(calls)
    }
}

fn list_key(c: &mut Connectors, key: KeyEvent, view: &ConnView<'_>) -> Option<ConnEffect> {
    let count = c.list.as_ref().map_or(0, Vec::len);
    match key.code {
        KeyCode::Char('r') => Some(ConnEffect::Reload(c.reload(&view.page()))),
        KeyCode::Char('j') | KeyCode::Down => {
            c.index = (c.index + 1).min(count.saturating_sub(1));
            Some(ConnEffect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            c.index = c.index.saturating_sub(1);
            Some(ConnEffect::Handled)
        }
        KeyCode::Char('n') => Some(open_add(c, view)),
        KeyCode::Enter => {
            let connector = c.list.as_ref()?.get(c.index)?.clone();
            c.open = Some(connector.id.clone());
            c.detail_index = 0;
            let calls = c.open_calls(&view.page(), &connector.id);
            Some(if calls.is_empty() {
                ConnEffect::Handled
            } else {
                ConnEffect::Calls(calls)
            })
        }
        KeyCode::Char('x') => {
            let connector = c.list.as_ref()?.get(c.index)?.clone();
            c.overlay = Some(ConnOverlay::Confirm(delete_confirm(&connector)));
            Some(ConnEffect::Handled)
        }
        KeyCode::Char('G') if view.api_level >= CONNECTOR_TOOL_CONTROLS_API_LEVEL => {
            let next = !view.granular_connector_access.unwrap_or(false);
            Some(send(
                c,
                key,
                vec![ConnCall::UpdateCompanySettings(Box::new(
                    company_settings_update(view.company_id, Some(next), None),
                ))],
            ))
        }
        KeyCode::Char('U')
            if view.api_level >= CONNECTOR_TOOL_CONTROLS_API_LEVEL
                && view.granular_connector_access == Some(true) =>
        {
            let next = !view.use_all_connectors.unwrap_or(true);
            Some(send(
                c,
                key,
                vec![ConnCall::UpdateCompanySettings(Box::new(
                    company_settings_update(view.company_id, None, Some(next)),
                ))],
            ))
        }
        _ => None,
    }
}

fn delete_confirm(connector: &Connector) -> Confirm<ConnConfirm> {
    Confirm::new(
        ConnConfirm::Delete {
            connector_id: connector.id.clone(),
            name: connector.name.clone(),
        },
        "Remove this connector?",
        format!(
            "Remove {}? Its credential and every grant are deleted, and approvals waiting on it stop working. The history of its calls stays.",
            crate::memory_ui::clean(&connector.name)
        ),
        "Remove connector",
        "Removing…",
    )
}

fn detail_key(c: &mut Connectors, key: KeyEvent, view: &ConnView<'_>) -> Option<ConnEffect> {
    let id = c.open.clone()?;
    if let Some(connector) = c.open_connector().filter(|k| is_composio(k)).cloned()
        && view.api_level >= crate::composio::COMPOSIO_API_LEVEL
        && let Some(effect) = crate::composio_app::page_key(c, key, view, &connector)
    {
        return Some(effect);
    }
    let rows = c.detail_rows();
    match key.code {
        KeyCode::Esc | KeyCode::Backspace => {
            c.close_detail();
            Some(ConnEffect::Handled)
        }
        KeyCode::Char('r') => Some(ConnEffect::Reload(c.reload(&view.page()))),
        KeyCode::Char('j') | KeyCode::Down => {
            c.detail_index = (c.detail_index + 1).min(rows.len().saturating_sub(1));
            Some(ConnEffect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            c.detail_index = c.detail_index.saturating_sub(1);
            Some(ConnEffect::Handled)
        }
        KeyCode::Char('v') => {
            c.show_descriptions = !c.show_descriptions;
            Some(ConnEffect::Handled)
        }
        KeyCode::Char('e') if view.api_level >= CONNECTOR_TOOL_CONTROLS_API_LEVEL => {
            if c.update_pending {
                return Some(ConnEffect::Notice("Saving tool changes…".into()));
            }
            let Some(DetailRow::Tool(tool)) = rows.get(c.detail_index) else {
                return Some(ConnEffect::Notice(
                    "Select a tool, then press e to enable or disable it.".into(),
                ));
            };
            let connector = c.open_connector()?.clone();
            let mut next = connector.disabled_tools.clone();
            if !next.remove(tool) {
                next.insert(tool.clone());
            }
            c.update_pending = true;
            Some(send(
                c,
                key,
                vec![ConnCall::Update(ConnectorsUpdateParams {
                    disabled_tools: Some(next.into_iter().collect()),
                    ..update_params(view.company_id, &id)
                })],
            ))
        }
        KeyCode::Char('E') if view.api_level >= CONNECTOR_TOOL_CONTROLS_API_LEVEL => {
            if c.update_pending {
                return Some(ConnEffect::Notice("Saving tool changes…".into()));
            }
            let connector = c.open_connector()?.clone();
            if connector.disabled_tools.is_empty() {
                return Some(ConnEffect::Notice("All tools are already enabled.".into()));
            }
            c.update_pending = true;
            Some(send(
                c,
                key,
                vec![ConnCall::Update(ConnectorsUpdateParams {
                    disabled_tools: Some(Vec::new()),
                    ..update_params(view.company_id, &id)
                })],
            ))
        }
        KeyCode::Char('X') if view.api_level >= CONNECTOR_TOOL_CONTROLS_API_LEVEL => {
            if c.update_pending {
                return Some(ConnEffect::Notice("Saving tool changes…".into()));
            }
            let connector = c.open_connector()?.clone();
            let tools = c.detail_tools();
            if tools.is_empty() {
                return Some(ConnEffect::Notice(
                    "No tools loaded yet. Test or refresh the connector first.".into(),
                ));
            }
            if tools.iter().all(|t| connector.disabled_tools.contains(t)) {
                return Some(ConnEffect::Notice("All tools are already disabled.".into()));
            }
            c.overlay = Some(ConnOverlay::Confirm(Confirm::new(
                ConnConfirm::DisableAllTools {
                    connector_id: id,
                    name: connector.name.clone(),
                    tools,
                },
                "Disable all tools?",
                format!(
                    "Disable every tool on {}? Agents will not see or call any of its tools until you re-enable them.",
                    crate::memory_ui::clean(&connector.name)
                ),
                "Disable all tools",
                "Saving…",
            )));
            Some(ConnEffect::Handled)
        }
        KeyCode::Char('t') => {
            if matches!(c.tests.get(&id), Some(TestState::Running)) {
                return Some(ConnEffect::Handled);
            }
            c.tests.insert(id.clone(), TestState::Running);
            Some(send(
                c,
                key,
                vec![ConnCall::Test(ConnectorsTestParams {
                    company_id: view.company_id.clone(),
                    connector_id: id,
                })],
            ))
        }
        KeyCode::Char(' ') | KeyCode::Enter => {
            let Some(DetailRow::Tool(tool)) = rows.get(c.detail_index) else {
                return Some(ConnEffect::Handled);
            };
            let connector = c.open_connector()?.clone();
            let needs = connector.approval.needs_approval(tool);
            if needs {
                // Switching approval off lets agents call the tool without asking: confirm.
                c.overlay = Some(ConnOverlay::Confirm(Confirm::new(
                    ConnConfirm::ApprovalOff {
                        connector_id: id,
                        tool: tool.clone(),
                    },
                    "Stop asking for approval?",
                    format!(
                        "After this, an agent that may use {} can call {} without asking you first.",
                        crate::memory_ui::clean(&connector.name),
                        crate::memory_ui::clean(tool)
                    ),
                    "Stop asking",
                    "Saving…",
                )));
                return Some(ConnEffect::Handled);
            }
            Some(send(
                c,
                key,
                vec![ConnCall::SetToolApproval(approval_params(
                    view.company_id,
                    &id,
                    tool,
                    true,
                ))],
            ))
        }
        KeyCode::Char('o') => {
            let connector = c.open_connector()?.clone();
            Some(send(
                c,
                key,
                vec![ConnCall::Update(ConnectorsUpdateParams {
                    enabled: Some(!connector.enabled),
                    ..update_params(view.company_id, &id)
                })],
            ))
        }
        KeyCode::Char('A') => {
            let connector = c.open_connector()?.clone();
            if connector.approval == ConnectorApproval::Always {
                return Some(ConnEffect::Notice(
                    "Every tool already asks for your approval.".into(),
                ));
            }
            Some(send(
                c,
                key,
                vec![ConnCall::Update(ConnectorsUpdateParams {
                    approval: Some(ConnectorApproval::Always),
                    ..update_params(view.company_id, &id)
                })],
            ))
        }
        KeyCode::Char('C') => {
            let connector = c.open_connector()?.clone();
            if connector.auth == ConnectorAuth::None {
                return Some(ConnEffect::Notice(
                    "This connector has no sign-in, so there is no credential to replace.".into(),
                ));
            }
            c.overlay = Some(ConnOverlay::Replace(Box::new(ReplaceForm::new(id))));
            Some(ConnEffect::Handled)
        }
        KeyCode::Char('g') => {
            if view.api_level >= CONNECTOR_TOOL_CONTROLS_API_LEVEL
                && view.granular_connector_access != Some(true)
            {
                return Some(ConnEffect::Notice(
                    "All agents can use enabled tools. Press G on Connectors to enable granular control."
                        .into(),
                ));
            }
            if view.agents.is_empty() {
                return Some(ConnEffect::Notice(
                    "There is no agent to give access to yet.".into(),
                ));
            }
            // A Composio app's tools, once loaded, are picked from a list.
            let composio = c.open_connector().is_some_and(is_composio);
            let picker = composio
                .then(|| c.app.tools.get(&id))
                .flatten()
                .and_then(Load::done)
                .map(|found| found.tools.clone())
                .filter(|tools| !tools.is_empty());
            c.overlay = Some(ConnOverlay::Grant(Box::new(GrantForm::new(
                id, composio, picker,
            ))));
            Some(ConnEffect::Handled)
        }
        KeyCode::Char('x') => {
            if view.api_level >= CONNECTOR_TOOL_CONTROLS_API_LEVEL
                && view.granular_connector_access != Some(true)
            {
                return Some(ConnEffect::Notice(
                    "All agents can use enabled tools. Press G on Connectors to enable granular control."
                        .into(),
                ));
            }
            let Some(DetailRow::Grant(agent_id)) = rows.get(c.detail_index) else {
                return Some(ConnEffect::Notice(
                    "Select an agent under Who may use it, then press x to take its access away."
                        .into(),
                ));
            };
            let name = view
                .known
                .iter()
                .find(|a| &a.id == agent_id)
                .map_or("this agent".to_owned(), |a| {
                    crate::memory_ui::clean(&a.name)
                });
            c.overlay = Some(ConnOverlay::Confirm(Confirm::new(
                ConnConfirm::Revoke {
                    connector_id: id,
                    agent_id: agent_id.clone(),
                },
                "Take this access away?",
                format!("{name} will no longer see or call this connector's tools."),
                "Take access away",
                "Revoking…",
            )));
            Some(ConnEffect::Handled)
        }
        KeyCode::Char('D') => {
            let connector = c.open_connector()?.clone();
            c.overlay = Some(ConnOverlay::Confirm(delete_confirm(&connector)));
            Some(ConnEffect::Handled)
        }
        KeyCode::Char('L') => {
            let log = c.calls.get_mut(&id)?;
            let next = log.next.clone()?;
            if log.loading {
                return Some(ConnEffect::Handled);
            }
            log.loading = true;
            Some(ConnEffect::Calls(vec![ConnCall::Calls(calls_params(
                view.company_id,
                &id,
                Some(next),
            ))]))
        }
        _ => None,
    }
}

fn update_params(company_id: &CompanyId, connector_id: &ConnectorId) -> ConnectorsUpdateParams {
    ConnectorsUpdateParams {
        company_id: company_id.clone(),
        connector_id: connector_id.clone(),
        name: None,
        url: None,
        auth: None,
        credential: None,
        headers: None,
        enabled: None,
        approval: None,
        disabled_tools: None,
    }
}

fn company_settings_update(
    company_id: &CompanyId,
    granular_connector_access: Option<bool>,
    agents_use_all_connectors: Option<bool>,
) -> CompanySettingsUpdateParams {
    CompanySettingsUpdateParams {
        company_id: company_id.clone(),
        agents_edit_own_instructions: None,
        agents_hire_without_approval: None,
        agents_use_all_connectors,
        outside_calls_need_approval: None,
        agents_delete_without_approval: None,
        default_fallback_chain: None,
        company_skills_need_approval: None,
        default_workspace_mode: None,
        low_trust_requires_sandbox: None,
        granular_connector_access,
        agents_full_subagent_control: None,
    }
}

fn approval_params(
    company_id: &CompanyId,
    connector_id: &ConnectorId,
    tool: &str,
    needs_approval: bool,
) -> ConnectorsSetToolApprovalParams {
    ConnectorsSetToolApprovalParams {
        company_id: company_id.clone(),
        connector_id: connector_id.clone(),
        tool: tool.to_owned(),
        needs_approval,
    }
}

fn overlay_key(c: &mut Connectors, key: KeyEvent, view: &ConnView<'_>) -> ConnEffect {
    let Some(overlay) = c.overlay.take() else {
        return ConnEffect::Handled;
    };
    match overlay {
        ConnOverlay::Confirm(mut confirm) => match confirm.key(key) {
            ConfirmKey::Stay => {
                c.overlay = Some(ConnOverlay::Confirm(confirm));
                ConnEffect::Handled
            }
            ConfirmKey::Close => ConnEffect::Handled,
            ConfirmKey::Send => {
                if let Some(call) =
                    crate::composio_app::confirmed_call(&confirm.kind, view.company_id)
                {
                    if matches!(confirm.kind, ConnConfirm::Disconnect { .. }) {
                        c.app.busy = true;
                    }
                    c.overlay = Some(ConnOverlay::Confirm(confirm));
                    return ConnEffect::Calls(vec![call]);
                }
                let call = match &confirm.kind {
                    ConnConfirm::Disconnect { .. } | ConnConfirm::DeleteTrigger { .. } => {
                        return ConnEffect::Handled;
                    }
                    ConnConfirm::Delete { connector_id, .. } => {
                        ConnCall::Delete(ConnectorsDeleteParams {
                            company_id: view.company_id.clone(),
                            connector_id: connector_id.clone(),
                        })
                    }
                    ConnConfirm::Revoke {
                        connector_id,
                        agent_id,
                    } => ConnCall::Revoke(ConnectorsRevokeParams {
                        company_id: view.company_id.clone(),
                        connector_id: connector_id.clone(),
                        agent_id: agent_id.clone(),
                    }),
                    ConnConfirm::ApprovalOff { connector_id, tool } => ConnCall::SetToolApproval(
                        approval_params(view.company_id, connector_id, tool, false),
                    ),
                    ConnConfirm::DisableAllTools {
                        connector_id,
                        tools,
                        ..
                    } => {
                        c.update_pending = true;
                        ConnCall::Update(ConnectorsUpdateParams {
                            disabled_tools: Some(tools.clone()),
                            ..update_params(view.company_id, connector_id)
                        })
                    }
                };
                c.overlay = Some(ConnOverlay::Confirm(confirm));
                ConnEffect::Calls(vec![call])
            }
        },
        ConnOverlay::Add(flow) => add_key(c, *flow, key, view),
        ConnOverlay::Grant(form) => grant_key(c, *form, key, view),
        ConnOverlay::Replace(form) => replace_key(c, *form, key, view),
        ConnOverlay::TriggerTypes(pick) => crate::composio_app::types_key(c, pick, key, view),
        ConnOverlay::Trigger(form) => crate::composio_app::form_key(c, *form, key, view),
    }
}

fn replace_key(
    c: &mut Connectors,
    mut form: ReplaceForm,
    key: KeyEvent,
    view: &ConnView<'_>,
) -> ConnEffect {
    if form.submitting {
        c.overlay = Some(ConnOverlay::Replace(Box::new(form)));
        return ConnEffect::Handled;
    }
    if form.held {
        if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
            c.overlay = Some(ConnOverlay::Replace(Box::new(form)));
            return ConnEffect::Handled;
        }
        form.held = false;
    }
    let mut effect = ConnEffect::Handled;
    match key.code {
        // The form is dropped, and what was typed is wiped with it.
        KeyCode::Esc => return ConnEffect::Handled,
        KeyCode::Tab | KeyCode::Down => form.move_focus(true),
        KeyCode::BackTab | KeyCode::Up => form.move_focus(false),
        _ => match form.focus {
            ReplaceFocus::Field => {
                if key.code == KeyCode::Enter {
                    // Never onto Save: Tab reaches it.
                    form.focus = enter_next(form.focus, ReplaceFocus::Save);
                } else if form.credential.type_key(key) {
                    form.credential_sent = false;
                    form.error = None;
                }
            }
            ReplaceFocus::Save => {
                if matches!(key.code, KeyCode::Enter | KeyCode::Char(' '))
                    && let Some(params) = form.submit(view.company_id)
                {
                    effect = ConnEffect::Calls(vec![ConnCall::SetCredential(Box::new(params))]);
                }
            }
            ReplaceFocus::Cancel => {
                if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                    return ConnEffect::Handled;
                }
            }
        },
    }
    c.overlay = Some(ConnOverlay::Replace(Box::new(form)));
    effect
}

fn add_key(
    c: &mut Connectors,
    mut flow: AddFlow,
    key: KeyEvent,
    view: &ConnView<'_>,
) -> ConnEffect {
    if flow.submitting {
        c.overlay = Some(ConnOverlay::Add(Box::new(flow)));
        return ConnEffect::Handled;
    }
    if flow.held {
        if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
            c.overlay = Some(ConnOverlay::Add(Box::new(flow)));
            return ConnEffect::Handled;
        }
        flow.held = false;
    }
    let page = view.page();
    let mut effect = ConnEffect::Handled;
    match flow.step {
        AddStep::Choose if flow.searching => match key.code {
            KeyCode::Esc => flow.searching = false,
            KeyCode::Enter => {
                flow.searching = false;
                let search = flow.search.trim().to_owned();
                c.app.toolkits = Some(Load::Loading);
                effect = ConnEffect::Calls(vec![ConnCall::App(AppCall::Toolkits(
                    zerohead_core::composio::ComposioToolkitsParams {
                        search: (!search.is_empty()).then_some(search),
                    },
                ))]);
            }
            _ => {
                edit_text(&mut flow.search, key, 64);
            }
        },
        AddStep::Choose => {
            let rows = choose_rows(c, &page);
            match key.code {
                KeyCode::Esc => return ConnEffect::Handled,
                KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab => {
                    flow.choose_index = cycle(flow.choose_index, rows.len(), true);
                }
                KeyCode::Char('k') | KeyCode::Up | KeyCode::BackTab => {
                    flow.choose_index = cycle(flow.choose_index, rows.len(), false);
                }
                KeyCode::Char('/') if page.key_set() => flow.searching = true,
                // `composio.status` has not come: r asks again (Settings says whether it failed).
                KeyCode::Char('r') if page.has_composio() && page.composio.is_none() => {
                    effect = ConnEffect::RetryComposioStatus;
                }
                KeyCode::Enter => match rows.get(flow.choose_index).cloned() {
                    Some(ChooseRow::Settings) => return ConnEffect::OpenComposioSettings,
                    Some(ChooseRow::Toolkit(toolkit)) => flow.open_app(toolkit),
                    Some(ChooseRow::Preset(preset))
                        if preset.status == ConnectorPresetStatus::Ready =>
                    {
                        flow.open_fields(Some(preset));
                    }
                    Some(ChooseRow::Preset(_)) => {
                        flow.error = Some("This one cannot be added yet.".into());
                    }
                    Some(ChooseRow::Custom) | None => flow.open_fields(None),
                },
                _ => {}
            }
            // The key may have become known since the form opened: ask for the apps once.
            let calls = crate::composio_app::ensure_toolkits(c, &page);
            if !calls.is_empty() {
                effect = ConnEffect::Calls(calls);
            }
        }
        AddStep::App => match key.code {
            KeyCode::Esc => flow.back(),
            KeyCode::Tab | KeyCode::Down => flow.move_focus(true),
            KeyCode::BackTab | KeyCode::Up => flow.move_focus(false),
            // Connect and Back sit side by side: ←/→ move between them, never from the key.
            KeyCode::Left | KeyCode::Right
                if matches!(flow.focus, AddFocus::Connect | AddFocus::Back) =>
            {
                flow.focus = if flow.focus == AddFocus::Connect {
                    AddFocus::Back
                } else {
                    AddFocus::Connect
                };
            }
            _ => match flow.focus {
                AddFocus::AppKey => {
                    if key.code == KeyCode::Enter {
                        flow.enter_next();
                    } else if flow.app_key.type_key(key) {
                        flow.app_key_sent = false;
                        flow.error = None;
                    }
                }
                AddFocus::Connect => {
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' '))
                        && let Some(params) = flow.submit_app(view.company_id)
                    {
                        effect = ConnEffect::Calls(vec![ConnCall::App(AppCall::Connect(
                            Box::new(params),
                        ))]);
                    }
                }
                _ => {
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                        flow.back();
                    }
                }
            },
        },
        AddStep::Fields => match key.code {
            KeyCode::Esc => flow.back(),
            KeyCode::Tab | KeyCode::Down => flow.move_focus(true),
            KeyCode::BackTab | KeyCode::Up => flow.move_focus(false),
            _ => match flow.focus {
                AddFocus::Server => {
                    if let (Some(forward), Some(preset)) = (is_cycle_key(key.code), &flow.preset) {
                        flow.server_index = cycle(flow.server_index, preset.servers.len(), forward);
                    } else if key.code == KeyCode::Enter {
                        flow.enter_next();
                    }
                }
                AddFocus::Auth => {
                    if let Some(forward) = is_cycle_key(key.code) {
                        flow.auth_index = cycle(flow.auth_index, AUTH_CHOICES.len(), forward);
                        flow.error = None;
                    } else if key.code == KeyCode::Enter {
                        flow.enter_next();
                    }
                }
                AddFocus::Name | AddFocus::Slug | AddFocus::Url | AddFocus::HeaderName => {
                    if key.code == KeyCode::Enter {
                        flow.enter_next();
                    } else {
                        match flow.focus {
                            AddFocus::Name => {
                                if edit_text(&mut flow.name, key, 64) && !flow.slug_touched {
                                    flow.slug = suggest_slug(&flow.name);
                                }
                            }
                            AddFocus::Slug => {
                                if edit_text(&mut flow.slug, key, 12) {
                                    flow.slug.make_ascii_lowercase();
                                    flow.slug_touched = true;
                                }
                            }
                            AddFocus::Url => {
                                edit_text(&mut flow.url, key, MAX_TEXT);
                            }
                            _ => {
                                edit_text(&mut flow.header_name, key, 64);
                            }
                        }
                        flow.error = None;
                    }
                }
                AddFocus::Credential => {
                    if key.code == KeyCode::Enter {
                        flow.enter_next();
                    } else if flow.credential.type_key(key) {
                        flow.credential_sent = false;
                        flow.error = None;
                    }
                }
                AddFocus::Add => {
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' '))
                        && let Some(params) = flow.submit(view.company_id)
                    {
                        effect = ConnEffect::Calls(vec![ConnCall::Create(Box::new(params))]);
                    }
                }
                AddFocus::Back => {
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                        flow.back();
                    }
                }
                AddFocus::AppKey | AddFocus::Connect => {}
            },
        },
    }
    c.overlay = Some(ConnOverlay::Add(Box::new(flow)));
    effect
}

fn grant_key(
    c: &mut Connectors,
    mut form: GrantForm,
    key: KeyEvent,
    view: &ConnView<'_>,
) -> ConnEffect {
    if form.submitting {
        c.overlay = Some(ConnOverlay::Grant(Box::new(form)));
        return ConnEffect::Handled;
    }
    if form.held {
        if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
            c.overlay = Some(ConnOverlay::Grant(Box::new(form)));
            return ConnEffect::Handled;
        }
        form.held = false;
    }
    if form.picker_key(key) {
        c.overlay = Some(ConnOverlay::Grant(Box::new(form)));
        return ConnEffect::Handled;
    }
    let mut effect = ConnEffect::Handled;
    match key.code {
        KeyCode::Esc => return ConnEffect::Handled,
        KeyCode::Tab | KeyCode::Down => form.move_focus(true),
        KeyCode::BackTab | KeyCode::Up => form.move_focus(false),
        _ => match form.focus {
            GrantFocus::Agent => {
                if let Some(forward) = is_cycle_key(key.code) {
                    form.pick_agent(view.agents.len(), forward);
                } else if key.code == KeyCode::Enter {
                    form.enter_next();
                }
            }
            GrantFocus::Scope => {
                if is_cycle_key(key.code).is_some() {
                    form.whole = !form.whole;
                } else if key.code == KeyCode::Enter {
                    form.enter_next();
                }
            }
            GrantFocus::Tools => {
                if key.code == KeyCode::Enter {
                    form.enter_next();
                } else if edit_text(&mut form.tools, key, MAX_TEXT) {
                    form.error = None;
                }
            }
            GrantFocus::Grant => {
                if matches!(key.code, KeyCode::Enter | KeyCode::Char(' '))
                    && let Some(params) = form.submit(view.company_id, view.agents)
                {
                    effect = ConnEffect::Calls(vec![ConnCall::Grant(params)]);
                }
            }
            GrantFocus::Cancel => {
                if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                    return ConnEffect::Handled;
                }
            }
        },
    }
    c.overlay = Some(ConnOverlay::Grant(Box::new(form)));
    effect
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use zerohead_core::connectors::ConnectorPresetServer;
    use zerohead_core::{AdapterKind, AgentStatus, AgentTrust};

    fn page(company: &CompanyId) -> PageView<'_> {
        PageView {
            company_id: company,
            api_level: 13,
            composio: None,
        }
    }

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_text(c: &mut Connectors, view: &ConnView<'_>, text: &str) {
        for ch in text.chars() {
            on_key(c, press(KeyCode::Char(ch)), view);
        }
    }

    pub(crate) fn agent(id: &str, name: &str) -> Agent {
        Agent {
            project_ids: Vec::new(),
            default_project_id: None,
            id: AgentId::from(id),
            name: name.into(),
            title: "Engineer".into(),
            reports_to: None,
            adapter: AdapterKind::ClaudeCode,
            adapter_config: serde_json::json!({}),
            status: AgentStatus::Active,
            trust: AgentTrust::Trusted,
            heartbeat_interval_s: None,
            limited_until: None,
            budget_blocked: false,
            usage_limited_until: None,
            hold_reason: None,
            holds: vec![],
            instructions: String::new(),
            instructions_author: None,
            instructions_updated_at: None,
            independent: false,
            can_edit_own_instructions: None,
            use_all_connectors: None,
            team_id: None,
            archived_at: None,
            deleted_at: None,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    pub(crate) fn connector(id: &str, name: &str, approval: ConnectorApproval) -> Connector {
        Connector {
            id: ConnectorId::from(id),
            kind: zerohead_core::ConnectorKind::Mcp,
            slug: suggest_slug(name),
            name: name.into(),
            url: "http://127.0.0.1:9/mcp".into(),
            auth: ConnectorAuth::Bearer,
            headers: BTreeMap::new(),
            enabled: true,
            approval,
            disabled_tools: BTreeSet::new(),
            preset: None,
            credential_set: true,
            composio: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn preset(id: &str, status: ConnectorPresetStatus) -> ConnectorPreset {
        ConnectorPreset {
            id: id.into(),
            name: "GitHub".into(),
            status,
            status_note: "Works with a token.".into(),
            servers: vec![ConnectorPresetServer {
                slug: "github".into(),
                name: "GitHub".into(),
                url: "https://example.test/mcp/".into(),
            }],
            auth: ConnectorAuth::Bearer,
            credential: "A token.".into(),
            headers: BTreeMap::new(),
            read_tools: vec![],
            write_tools: vec![],
            docs: vec![],
            unconfirmed: vec![],
        }
    }

    fn tested(tools: &[&str]) -> ConnectorTestResult {
        ConnectorTestResult {
            ok: true,
            error: None,
            tools: tools
                .iter()
                .map(|t| zerohead_core::connectors::ConnectorToolInfo {
                    name: (*t).into(),
                    exposed_name: format!("x_demo_{t}"),
                    description: "does a thing".into(),
                    needs_approval: true,
                    read_only: false,
                })
                .collect(),
            skipped: vec![],
            skipped_total: 0,
        }
    }

    fn loaded(approval: ConnectorApproval) -> Connectors {
        Connectors {
            list: Some(vec![connector("k1", "Demo", approval)]),
            grants: Some(vec![]),
            presets: Some(vec![preset("github", ConnectorPresetStatus::Ready)]),
            ..Connectors::default()
        }
    }

    #[test]
    fn slugs_and_tool_lists_follow_the_web_forms() {
        assert_eq!(suggest_slug("My GitHub Server"), "mygithubserv");
        assert_eq!(suggest_slug("123 abc"), "abc");
        assert_eq!(suggest_slug("!!!"), "");
        assert!(valid_slug("abc12"));
        assert!(!valid_slug("1abc") && !valid_slug("") && !valid_slug("ABC") && !valid_slug("a_b"));
        let tools = parse_tool_names("a, b  a,,c");
        assert_eq!(tools.into_iter().collect::<Vec<_>>(), vec!["a", "b", "c"]);
        assert_eq!(cap_outside_text("a  b\n c", 280), "a b c");
        assert_eq!(cap_outside_text("abcdef", 4), "abc…");
    }

    #[test]
    fn the_screen_loads_the_list_grants_and_presets_once() {
        let company = CompanyId::from("c1");
        let mut c = Connectors::default();
        let calls = c.ensure_loaded(&company);
        assert_eq!(calls.len(), 3);
        assert!(matches!(calls[0], ConnCall::List(_)));
        assert!(matches!(calls[1], ConnCall::Grants(_)));
        assert!(matches!(calls[2], ConnCall::Presets));
        assert!(c.ensure_loaded(&company).is_empty());
    }

    #[test]
    fn a_credential_goes_into_the_call_once_and_is_not_in_the_state_after() {
        // Made up when the test runs, so no source line looks like a secret.
        let secret = ["made", "up", "1"].join("-");
        let company = CompanyId::from("c1");
        let agents: Vec<Agent> = vec![];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('n')), &view),
            Some(ConnEffect::Handled)
        );
        // Choose the preset, then the fields: the credential, then Add.
        on_key(&mut c, press(KeyCode::Enter), &view);
        type_text(&mut c, &view, &secret);
        {
            let Some(ConnOverlay::Add(flow)) = c.overlay.as_ref() else {
                panic!("the add form should be open");
            };
            assert_eq!(flow.credential.len(), secret.chars().count());
            // It never prints, not even in a debug dump of everything.
            assert!(!format!("{c:?}").contains(&secret));
        }
        on_key(&mut c, press(KeyCode::Tab), &view); // Add
        let sent = on_key(&mut c, press(KeyCode::Enter), &view);
        let Some(ConnEffect::Calls(calls)) = sent else {
            panic!("the form should send one call");
        };
        assert_eq!(calls.len(), 1);
        let ConnCall::Create(params) = &calls[0] else {
            panic!("expected a create call");
        };
        assert_eq!(params.preset_id.as_deref(), Some("github"));
        assert_eq!(params.preset_server.as_deref(), Some("github"));
        assert_eq!(
            params.credential.as_ref().map(Credential::expose),
            Some(secret.as_str())
        );
        // The call's own debug output hides it too.
        assert!(!format!("{calls:?}").contains(&secret));
        // After sending, the state holds none of it, and a held Enter sends nothing more.
        assert!(!format!("{c:?}").contains(&secret));
        for code in [KeyCode::Enter, KeyCode::Char(' '), KeyCode::Enter] {
            assert_eq!(
                on_key(&mut c, press(code), &view),
                Some(ConnEffect::Handled)
            );
        }
        let Some(ConnOverlay::Add(flow)) = c.overlay.as_ref() else {
            panic!("the form stays while the call is in flight");
        };
        assert!(flow.credential.is_empty() && flow.credential_sent && flow.submitting);
        // A failure keeps the form, says to type the credential again, and sends nothing itself.
        let applied = apply(
            &mut c,
            &page(&company),
            ConnResult::Created(Err("The address was refused.".into())),
        );
        assert_eq!(applied, Applied::default());
        let Some(ConnOverlay::Add(flow)) = c.overlay.as_ref() else {
            panic!("the form stays after a failure");
        };
        assert!(!flow.submitting);
        assert!(flow.error.as_deref().unwrap().contains("type it again"));
        assert!(flow.credential.is_empty());
        assert_eq!(
            on_key(&mut c, press(KeyCode::Enter), &view),
            Some(ConnEffect::Handled)
        );
    }

    #[test]
    fn a_custom_connector_is_checked_before_anything_is_sent() {
        let company = CompanyId::from("c1");
        let agents: Vec<Agent> = vec![];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        c.presets = Some(vec![preset("github", ConnectorPresetStatus::Ready)]);
        on_key(&mut c, press(KeyCode::Char('n')), &view);
        on_key(&mut c, press(KeyCode::Down), &view); // Any other MCP server
        on_key(&mut c, press(KeyCode::Enter), &view);
        // Name types the short name by itself.
        type_text(&mut c, &view, "My Demo");
        {
            let Some(ConnOverlay::Add(flow)) = c.overlay.as_ref() else {
                panic!("form")
            };
            assert_eq!(flow.slug, "mydemo");
        }
        // Skip ahead to Add with nothing else filled in: nothing is sent, and it says why.
        for _ in 0..5 {
            on_key(&mut c, press(KeyCode::Tab), &view);
        }
        let Some(ConnOverlay::Add(flow)) = c.overlay.as_ref() else {
            panic!("form")
        };
        assert_eq!(flow.focus, AddFocus::Add);
        let effect = on_key(&mut c, press(KeyCode::Enter), &view);
        assert_eq!(effect, Some(ConnEffect::Handled));
        let Some(ConnOverlay::Add(flow)) = c.overlay.as_ref() else {
            panic!("form")
        };
        assert_eq!(flow.error.as_deref(), Some("Give the server's address."));
        assert!(!flow.submitting);
    }

    #[test]
    fn a_preset_that_waits_on_a_sign_in_cannot_be_added() {
        let company = CompanyId::from("c1");
        let agents: Vec<Agent> = vec![];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        c.presets = Some(vec![preset("slack", ConnectorPresetStatus::WaitingOnOauth)]);
        on_key(&mut c, press(KeyCode::Char('n')), &view);
        on_key(&mut c, press(KeyCode::Enter), &view);
        let Some(ConnOverlay::Add(flow)) = c.overlay.as_ref() else {
            panic!("form")
        };
        assert_eq!(flow.step, AddStep::Choose);
        assert!(flow.error.is_some());
    }

    #[test]
    fn test_sends_once_while_held_and_not_while_running() {
        let company = CompanyId::from("c1");
        let agents: Vec<Agent> = vec![];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        on_key(&mut c, press(KeyCode::Enter), &view); // open
        c.calls.insert(
            ConnectorId::from("k1"),
            CallLog {
                loaded: true,
                ..CallLog::default()
            },
        );
        let first = on_key(&mut c, press(KeyCode::Char('t')), &view);
        assert_eq!(
            first,
            Some(ConnEffect::Calls(vec![ConnCall::Test(
                ConnectorsTestParams {
                    company_id: company.clone(),
                    connector_id: ConnectorId::from("k1"),
                }
            )]))
        );
        // A held key repeats `t`: nothing more is sent, running or not.
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('t')), &view),
            Some(ConnEffect::Handled)
        );
        apply(
            &mut c,
            &page(&company),
            ConnResult::Tested {
                connector_id: ConnectorId::from("k1"),
                result: Ok(tested(&["alpha"])),
            },
        );
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('t')), &view),
            Some(ConnEffect::Handled)
        );
        // Another key frees it, and a deliberate press tests again.
        on_key(&mut c, press(KeyCode::Char('j')), &view);
        assert!(matches!(
            on_key(&mut c, press(KeyCode::Char('t')), &view),
            Some(ConnEffect::Calls(_))
        ));
    }

    #[test]
    fn approval_on_is_one_call_and_off_asks_first() {
        let company = CompanyId::from("c1");
        let agents: Vec<Agent> = vec![];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        on_key(&mut c, press(KeyCode::Enter), &view);
        c.calls.insert(
            ConnectorId::from("k1"),
            CallLog {
                loaded: true,
                ..CallLog::default()
            },
        );
        c.tests.insert(
            ConnectorId::from("k1"),
            TestState::Done(Box::new(tested(&["alpha", "beta"]))),
        );
        // The rule is "every call": turning it off is a confirmation first.
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char(' ')), &view),
            Some(ConnEffect::Handled)
        );
        assert!(matches!(c.overlay, Some(ConnOverlay::Confirm(_))));
        // Enter on Go back closes and sends nothing.
        assert_eq!(
            on_key(&mut c, press(KeyCode::Enter), &view),
            Some(ConnEffect::Handled)
        );
        assert!(c.overlay.is_none());
        on_key(&mut c, press(KeyCode::Char(' ')), &view);
        on_key(&mut c, press(KeyCode::Tab), &view);
        let sent = on_key(&mut c, press(KeyCode::Enter), &view);
        assert_eq!(
            sent,
            Some(ConnEffect::Calls(vec![ConnCall::SetToolApproval(
                ConnectorsSetToolApprovalParams {
                    company_id: company.clone(),
                    connector_id: ConnectorId::from("k1"),
                    tool: "alpha".into(),
                    needs_approval: false,
                }
            )]))
        );
        assert_eq!(
            on_key(&mut c, press(KeyCode::Enter), &view),
            Some(ConnEffect::Handled)
        );
        // The answer closes the dialog and the rule now exempts alpha only.
        let mut updated = connector(
            "k1",
            "Demo",
            ConnectorApproval::Always.with_tool("alpha", false),
        );
        updated.updated_at = 2;
        apply(
            &mut c,
            &page(&company),
            ConnResult::ApprovalSet {
                tool: "alpha".into(),
                result: Ok(updated),
            },
        );
        assert!(c.overlay.is_none());
        let rule = &c.open_connector().unwrap().approval;
        assert!(!rule.needs_approval("alpha") && rule.needs_approval("beta"));
        // Turning it back on is a single call with no confirmation, once per press.
        c.latch = None;
        let on = on_key(&mut c, press(KeyCode::Char(' ')), &view);
        assert_eq!(
            on,
            Some(ConnEffect::Calls(vec![ConnCall::SetToolApproval(
                ConnectorsSetToolApprovalParams {
                    company_id: company.clone(),
                    connector_id: ConnectorId::from("k1"),
                    tool: "alpha".into(),
                    needs_approval: true,
                }
            )]))
        );
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char(' ')), &view),
            Some(ConnEffect::Handled)
        );
    }

    #[test]
    fn grant_and_revoke_are_one_call_per_press_and_revoke_asks_first() {
        let company = CompanyId::from("c1");
        let agents = vec![agent("a1", "Ada"), agent("a2", "Bob")];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        on_key(&mut c, press(KeyCode::Enter), &view);
        c.calls.insert(
            ConnectorId::from("k1"),
            CallLog {
                loaded: true,
                ..CallLog::default()
            },
        );
        on_key(&mut c, press(KeyCode::Char('g')), &view);
        // Nobody is chosen at first: two steps right pick Bob. Name two tools.
        on_key(&mut c, press(KeyCode::Right), &view);
        on_key(&mut c, press(KeyCode::Right), &view);
        on_key(&mut c, press(KeyCode::Tab), &view); // scope
        on_key(&mut c, press(KeyCode::Char(' ')), &view); // only named tools
        on_key(&mut c, press(KeyCode::Tab), &view); // tools
        // No tool named: nothing is sent.
        on_key(&mut c, press(KeyCode::Tab), &view); // Grant
        assert_eq!(
            on_key(&mut c, press(KeyCode::Enter), &view),
            Some(ConnEffect::Handled)
        );
        let Some(ConnOverlay::Grant(form)) = c.overlay.as_ref() else {
            panic!("form")
        };
        assert!(form.error.is_some() && !form.submitting);
        on_key(&mut c, press(KeyCode::BackTab), &view);
        type_text(&mut c, &view, "read_file, list_dir");
        on_key(&mut c, press(KeyCode::Tab), &view);
        let sent = on_key(&mut c, press(KeyCode::Enter), &view);
        let Some(ConnEffect::Calls(calls)) = sent else {
            panic!("one grant call")
        };
        assert_eq!(
            calls,
            vec![ConnCall::Grant(ConnectorsGrantParams {
                company_id: company.clone(),
                connector_id: ConnectorId::from("k1"),
                agent_id: AgentId::from("a2"),
                scope: ConnectorGrantScope::Tools(parse_tool_names("read_file list_dir")),
            })]
        );
        for code in [KeyCode::Enter, KeyCode::Char(' ')] {
            assert_eq!(
                on_key(&mut c, press(code), &view),
                Some(ConnEffect::Handled)
            );
        }
        let grant = ConnectorGrant {
            agent_id: AgentId::from("a2"),
            connector_id: ConnectorId::from("k1"),
            scope: ConnectorGrantScope::Connector,
            created_at: 1,
        };
        apply(&mut c, &page(&company), ConnResult::Granted(Ok(grant)));
        assert!(c.overlay.is_none());
        assert_eq!(c.grant_count(&ConnectorId::from("k1")), 1);

        // Revoke: x on the grant row asks, then sends once.
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('x')), &view),
            Some(ConnEffect::Handled)
        );
        assert!(matches!(c.overlay, Some(ConnOverlay::Confirm(_))));
        on_key(&mut c, press(KeyCode::Tab), &view);
        let revoke = on_key(&mut c, press(KeyCode::Enter), &view);
        assert_eq!(
            revoke,
            Some(ConnEffect::Calls(vec![ConnCall::Revoke(
                ConnectorsRevokeParams {
                    company_id: company.clone(),
                    connector_id: ConnectorId::from("k1"),
                    agent_id: AgentId::from("a2"),
                }
            )]))
        );
        assert_eq!(
            on_key(&mut c, press(KeyCode::Enter), &view),
            Some(ConnEffect::Handled)
        );
    }

    #[test]
    fn revoking_an_archived_agents_grant_names_it() {
        // plan/12: an archived agent's grant stays (inert) and keeps its name; it is not on the team.
        let company = CompanyId::from("c1");
        let team: Vec<Agent> = vec![];
        let known = vec![agent("a3", "Cy")];
        let view = ConnView {
            company_id: &company,
            agents: &team,
            known: &known,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        on_key(&mut c, press(KeyCode::Enter), &view);
        c.calls.insert(
            ConnectorId::from("k1"),
            CallLog {
                loaded: true,
                ..CallLog::default()
            },
        );
        apply(
            &mut c,
            &page(&company),
            ConnResult::Granted(Ok(ConnectorGrant {
                agent_id: AgentId::from("a3"),
                connector_id: ConnectorId::from("k1"),
                scope: ConnectorGrantScope::Connector,
                created_at: 1,
            })),
        );
        on_key(&mut c, press(KeyCode::Char('x')), &view);
        let Some(ConnOverlay::Confirm(ask)) = c.overlay.as_ref() else {
            panic!("the revoke question")
        };
        assert_eq!(
            ask.body,
            "Cy will no longer see or call this connector's tools."
        );
    }

    #[test]
    fn removing_a_connector_asks_first_and_sends_one_delete() {
        let company = CompanyId::from("c1");
        let agents: Vec<Agent> = vec![];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('x')), &view),
            Some(ConnEffect::Handled)
        );
        // Esc closes: nothing was sent.
        assert_eq!(
            on_key(&mut c, press(KeyCode::Esc), &view),
            Some(ConnEffect::Handled)
        );
        assert!(c.overlay.is_none());
        on_key(&mut c, press(KeyCode::Char('x')), &view);
        on_key(&mut c, press(KeyCode::Tab), &view);
        let sent = on_key(&mut c, press(KeyCode::Enter), &view);
        assert_eq!(
            sent,
            Some(ConnEffect::Calls(vec![ConnCall::Delete(
                ConnectorsDeleteParams {
                    company_id: company.clone(),
                    connector_id: ConnectorId::from("k1"),
                }
            )]))
        );
        for code in [KeyCode::Enter, KeyCode::Char(' ')] {
            assert_eq!(
                on_key(&mut c, press(code), &view),
                Some(ConnEffect::Handled)
            );
        }
        apply(
            &mut c,
            &page(&company),
            ConnResult::Deleted {
                connector_id: ConnectorId::from("k1"),
                result: Ok(()),
            },
        );
        assert!(c.overlay.is_none());
        assert!(c.list.as_ref().unwrap().is_empty());
    }

    #[test]
    fn events_keep_the_list_the_grants_and_the_call_log_in_step() {
        let company = CompanyId::from("c1");
        let mut c = loaded(ConnectorApproval::Always);
        c.open = Some(ConnectorId::from("k1"));
        c.calls.insert(
            ConnectorId::from("k1"),
            CallLog {
                loaded: true,
                ..CallLog::default()
            },
        );
        c.note_event(&Event::ConnectorCreated {
            connector: connector("k2", "Other", ConnectorApproval::Never),
        });
        assert_eq!(c.list.as_ref().unwrap().len(), 2);
        c.note_event(&Event::ConnectorGranted {
            grant: ConnectorGrant {
                agent_id: AgentId::from("a1"),
                connector_id: ConnectorId::from("k1"),
                scope: ConnectorGrantScope::Connector,
                created_at: 1,
            },
        });
        assert_eq!(c.grant_count(&ConnectorId::from("k1")), 1);
        c.note_event(&Event::ConnectorRevoked {
            connector_id: ConnectorId::from("k1"),
            agent_id: AgentId::from("a1"),
        });
        assert_eq!(c.grant_count(&ConnectorId::from("k1")), 0);
        // Deleting the open connector closes its page.
        c.note_event(&Event::ConnectorDeleted {
            connector_id: ConnectorId::from("k1"),
        });
        assert!(c.open.is_none());
        let _ = company;
    }

    // ---- Fix round for review 61: a held key never writes -----------------------

    /// Anything that is not a read of the screen's own lists.
    fn writes(effect: &Option<ConnEffect>) -> bool {
        match effect {
            Some(ConnEffect::Calls(calls)) | Some(ConnEffect::Reload(calls)) => {
                calls.iter().any(|c| {
                    !matches!(
                        c,
                        ConnCall::List(_)
                            | ConnCall::Presets
                            | ConnCall::Grants(_)
                            | ConnCall::Calls(_)
                    )
                })
            }
            _ => false,
        }
    }

    fn open_detail(c: &mut Connectors, view: &ConnView<'_>, tools: &[&str]) {
        on_key(c, press(KeyCode::Enter), view);
        c.calls.insert(
            ConnectorId::from("k1"),
            CallLog {
                loaded: true,
                ..CallLog::default()
            },
        );
        if !tools.is_empty() {
            c.tests.insert(
                ConnectorId::from("k1"),
                TestState::Done(Box::new(tested(tools))),
            );
        }
    }

    #[test]
    fn a_held_enter_never_walks_the_grant_form_onto_give_access() {
        let company = CompanyId::from("c1");
        let agents = vec![agent("a1", "Ada"), agent("a2", "Bob")];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        open_detail(&mut c, &view, &[]);
        on_key(&mut c, press(KeyCode::Char('g')), &view);
        for repeat in 0..40 {
            let effect = on_key(&mut c, press(KeyCode::Enter), &view);
            assert!(!writes(&effect), "repeat {repeat} sent {effect:?}");
        }
        // The form starts with no agent chosen, as the app's does: Give access, reached with
        // Tab, still sends nothing and says so.
        on_key(&mut c, press(KeyCode::Tab), &view);
        let effect = on_key(&mut c, press(KeyCode::Enter), &view);
        assert!(!writes(&effect), "{effect:?}");
        let Some(ConnOverlay::Grant(form)) = c.overlay.as_ref() else {
            panic!("the form stays open");
        };
        assert_eq!(form.error.as_deref(), Some("Choose an agent."));
    }

    #[test]
    fn a_held_enter_never_walks_the_add_form_onto_add() {
        let secret = ["made", "up", "4"].join("-");
        let company = CompanyId::from("c1");
        let agents: Vec<Agent> = vec![];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        on_key(&mut c, press(KeyCode::Char('n')), &view);
        on_key(&mut c, press(KeyCode::Enter), &view); // the preset
        type_text(&mut c, &view, &secret);
        for repeat in 0..40 {
            let effect = on_key(&mut c, press(KeyCode::Enter), &view);
            assert!(!writes(&effect), "repeat {repeat} sent {effect:?}");
        }
        // Tab reaches Add; that press, and only that one, sends.
        on_key(&mut c, press(KeyCode::Tab), &view);
        assert!(writes(&on_key(&mut c, press(KeyCode::Enter), &view)));
        assert!(!writes(&on_key(&mut c, press(KeyCode::Enter), &view)));
    }

    #[test]
    fn a_held_key_after_stop_asking_is_confirmed_sends_nothing_more() {
        for held in [KeyCode::Enter, KeyCode::Char(' ')] {
            let company = CompanyId::from("c1");
            let agents: Vec<Agent> = vec![];
            let view = ConnView {
                company_id: &company,
                agents: &agents,
                known: &agents,
                api_level: 13,
                composio: None,
                granular_connector_access: None,
                use_all_connectors: None,
            };
            let mut c = loaded(ConnectorApproval::Always);
            open_detail(&mut c, &view, &["alpha", "beta"]);
            on_key(&mut c, press(KeyCode::Char(' ')), &view); // asks first
            on_key(&mut c, press(KeyCode::Tab), &view); // Stop asking
            assert!(writes(&on_key(&mut c, press(held), &view)));
            let updated = connector(
                "k1",
                "Demo",
                ConnectorApproval::Always.with_tool("alpha", false),
            );
            apply(
                &mut c,
                &page(&company),
                ConnResult::ApprovalSet {
                    tool: "alpha".into(),
                    result: Ok(updated),
                },
            );
            assert!(c.overlay.is_none());
            // The key is still held: nothing turns the approval back on.
            for repeat in 0..40 {
                let effect = on_key(&mut c, press(held), &view);
                assert!(!writes(&effect), "{held:?} repeat {repeat} sent {effect:?}");
            }
            // Another key frees it, and the next deliberate press works again.
            on_key(&mut c, press(KeyCode::Char('j')), &view);
            on_key(&mut c, press(KeyCode::Char('k')), &view);
            assert!(writes(&on_key(&mut c, press(held), &view)));
        }
    }

    #[test]
    fn a_held_key_after_a_grant_or_a_revoke_sends_nothing_more() {
        let company = CompanyId::from("c1");
        let agents = vec![agent("a1", "Ada")];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        // Every tool is switched off already, so a stray Enter on the tool row would write.
        let mut c = loaded(ConnectorApproval::Never);
        open_detail(&mut c, &view, &["alpha"]);
        on_key(&mut c, press(KeyCode::Char('g')), &view);
        on_key(&mut c, press(KeyCode::Right), &view); // Ada
        on_key(&mut c, press(KeyCode::Tab), &view); // scope
        on_key(&mut c, press(KeyCode::Tab), &view); // Give access
        assert!(writes(&on_key(&mut c, press(KeyCode::Enter), &view)));
        let grant = ConnectorGrant {
            agent_id: AgentId::from("a1"),
            connector_id: ConnectorId::from("k1"),
            scope: ConnectorGrantScope::Connector,
            created_at: 1,
        };
        apply(&mut c, &page(&company), ConnResult::Granted(Ok(grant)));
        for repeat in 0..40 {
            let effect = on_key(&mut c, press(KeyCode::Enter), &view);
            assert!(!writes(&effect), "repeat {repeat} sent {effect:?}");
        }
        // Revoke: the same.
        on_key(&mut c, press(KeyCode::Char('j')), &view); // the grant row
        on_key(&mut c, press(KeyCode::Char('x')), &view);
        on_key(&mut c, press(KeyCode::Tab), &view);
        assert!(writes(&on_key(&mut c, press(KeyCode::Enter), &view)));
        apply(
            &mut c,
            &page(&company),
            ConnResult::Revoked {
                connector_id: ConnectorId::from("k1"),
                agent_id: AgentId::from("a1"),
                result: Ok(()),
            },
        );
        for repeat in 0..40 {
            let effect = on_key(&mut c, press(KeyCode::Enter), &view);
            assert!(!writes(&effect), "repeat {repeat} sent {effect:?}");
        }
    }

    #[test]
    fn a_held_enter_after_a_confirmed_removal_opens_nothing_and_sends_nothing() {
        let company = CompanyId::from("c1");
        let agents: Vec<Agent> = vec![];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        c.list
            .as_mut()
            .unwrap()
            .push(connector("k2", "Second", ConnectorApproval::Always));
        on_key(&mut c, press(KeyCode::Char('x')), &view);
        on_key(&mut c, press(KeyCode::Tab), &view);
        assert!(writes(&on_key(&mut c, press(KeyCode::Enter), &view)));
        apply(
            &mut c,
            &page(&company),
            ConnResult::Deleted {
                connector_id: ConnectorId::from("k1"),
                result: Ok(()),
            },
        );
        for _ in 0..40 {
            let effect = on_key(&mut c, press(KeyCode::Enter), &view);
            assert!(!writes(&effect), "{effect:?}");
        }
        assert!(c.open.is_none(), "the held Enter opened the next connector");
    }

    #[test]
    fn the_latch_of_a_confirmation_does_not_swallow_the_next_deliberate_press() {
        let company = CompanyId::from("c1");
        let agents: Vec<Agent> = vec![];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        open_detail(&mut c, &view, &["alpha"]);
        on_key(&mut c, press(KeyCode::Char(' ')), &view);
        on_key(&mut c, press(KeyCode::Tab), &view);
        assert!(writes(&on_key(&mut c, press(KeyCode::Enter), &view)));
        // It fails; the owner closes the box with Esc, then presses Enter on the tool again.
        apply(
            &mut c,
            &page(&company),
            ConnResult::ApprovalSet {
                tool: "alpha".into(),
                result: Err("no".into()),
            },
        );
        on_key(&mut c, press(KeyCode::Esc), &view);
        assert!(c.overlay.is_none());
        on_key(&mut c, press(KeyCode::Enter), &view);
        assert!(matches!(c.overlay, Some(ConnOverlay::Confirm(_))));
    }

    // ---- The connector page's other controls: on/off, credential, require approval ----

    fn update_params(company: &CompanyId) -> ConnectorsUpdateParams {
        ConnectorsUpdateParams {
            company_id: company.clone(),
            connector_id: ConnectorId::from("k1"),
            name: None,
            url: None,
            auth: None,
            credential: None,
            headers: None,
            enabled: None,
            approval: None,
            disabled_tools: None,
        }
    }

    #[test]
    fn turning_a_connector_on_or_off_is_one_update_per_press() {
        let company = CompanyId::from("c1");
        let agents: Vec<Agent> = vec![];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        open_detail(&mut c, &view, &[]);
        let off = on_key(&mut c, press(KeyCode::Char('o')), &view);
        assert_eq!(
            off,
            Some(ConnEffect::Calls(vec![ConnCall::Update(
                ConnectorsUpdateParams {
                    enabled: Some(false),
                    ..update_params(&company)
                }
            )]))
        );
        for _ in 0..20 {
            assert_eq!(
                on_key(&mut c, press(KeyCode::Char('o')), &view),
                Some(ConnEffect::Handled)
            );
        }
        let mut updated = connector("k1", "Demo", ConnectorApproval::Always);
        updated.enabled = false;
        let applied = apply(
            &mut c,
            &page(&company),
            ConnResult::Updated {
                result: Ok(updated),
            },
        );
        assert!(!c.open_connector().unwrap().enabled);
        assert!(applied.notice.unwrap().contains("off"));
        // Another key frees it, and the next press turns it on again.
        on_key(&mut c, press(KeyCode::Char('j')), &view);
        let on = on_key(&mut c, press(KeyCode::Char('o')), &view);
        assert_eq!(
            on,
            Some(ConnEffect::Calls(vec![ConnCall::Update(
                ConnectorsUpdateParams {
                    enabled: Some(true),
                    ..update_params(&company)
                }
            )]))
        );
    }

    #[test]
    fn requiring_approval_for_every_tool_is_one_update_and_only_when_it_is_not_already() {
        let company = CompanyId::from("c1");
        let agents: Vec<Agent> = vec![];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        open_detail(&mut c, &view, &[]);
        assert!(matches!(
            on_key(&mut c, press(KeyCode::Char('A')), &view),
            Some(ConnEffect::Notice(_))
        ));
        let mut c = loaded(ConnectorApproval::Never);
        open_detail(&mut c, &view, &[]);
        let sent = on_key(&mut c, press(KeyCode::Char('A')), &view);
        assert_eq!(
            sent,
            Some(ConnEffect::Calls(vec![ConnCall::Update(
                ConnectorsUpdateParams {
                    approval: Some(ConnectorApproval::Always),
                    ..update_params(&company)
                }
            )]))
        );
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('A')), &view),
            Some(ConnEffect::Handled)
        );
        apply(
            &mut c,
            &page(&company),
            ConnResult::Updated {
                result: Ok(connector("k1", "Demo", ConnectorApproval::Always)),
            },
        );
        assert_eq!(
            c.open_connector().unwrap().approval,
            ConnectorApproval::Always
        );
    }

    #[test]
    fn replacing_a_credential_is_masked_sent_once_and_gone_from_the_state() {
        let secret = ["made", "up", "5"].join("-");
        let company = CompanyId::from("c1");
        let agents: Vec<Agent> = vec![];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        open_detail(&mut c, &view, &[]);
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('C')), &view),
            Some(ConnEffect::Handled)
        );
        type_text(&mut c, &view, &secret);
        assert!(!format!("{c:?}").contains(&secret));
        // A held Enter never reaches Save; Tab does, and then one press sends.
        for _ in 0..30 {
            let effect = on_key(&mut c, press(KeyCode::Enter), &view);
            assert!(!writes(&effect), "{effect:?}");
        }
        on_key(&mut c, press(KeyCode::Tab), &view);
        let sent = on_key(&mut c, press(KeyCode::Enter), &view);
        let Some(ConnEffect::Calls(calls)) = sent else {
            panic!("one call");
        };
        let [ConnCall::SetCredential(params)] = calls.as_slice() else {
            panic!("expected set_credential, got {calls:?}");
        };
        assert_eq!(params.connector_id, ConnectorId::from("k1"));
        assert_eq!(params.credential.expose(), secret);
        assert!(!format!("{calls:?}").contains(&secret));
        assert!(!format!("{c:?}").contains(&secret));
        for code in [KeyCode::Enter, KeyCode::Char(' ')] {
            assert_eq!(
                on_key(&mut c, press(code), &view),
                Some(ConnEffect::Handled)
            );
        }
        // A failure keeps the form, says to type it again, and holds none of it.
        apply(
            &mut c,
            &page(&company),
            ConnResult::CredentialSet(Err("The server refused it.".into())),
        );
        let Some(ConnOverlay::Replace(form)) = c.overlay.as_ref() else {
            panic!("the form stays after a failure");
        };
        assert!(form.credential.is_empty() && !form.submitting);
        assert!(form.error.as_deref().unwrap().contains("type it again"));
        // Empty: Save sends nothing.
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('z')), &view),
            Some(ConnEffect::Handled)
        );
        on_key(&mut c, press(KeyCode::Backspace), &view);
        assert!(!writes(&on_key(&mut c, press(KeyCode::Tab), &view)));
        assert!(!writes(&on_key(&mut c, press(KeyCode::Enter), &view)));
        // Success closes it and says approvals given before no longer work.
        let applied = apply(
            &mut c,
            &page(&company),
            ConnResult::CredentialSet(Ok(connector("k1", "Demo", ConnectorApproval::Always))),
        );
        assert!(c.overlay.is_none());
        assert!(applied.notice.unwrap().contains("Approvals given before"));
    }

    #[test]
    fn a_connector_with_no_sign_in_has_no_credential_to_replace() {
        let company = CompanyId::from("c1");
        let agents: Vec<Agent> = vec![];
        let view = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let mut c = loaded(ConnectorApproval::Always);
        c.list.as_mut().unwrap()[0].auth = ConnectorAuth::None;
        open_detail(&mut c, &view, &[]);
        assert!(matches!(
            on_key(&mut c, press(KeyCode::Char('C')), &view),
            Some(ConnEffect::Notice(_))
        ));
        assert!(c.overlay.is_none());
    }

    #[test]
    fn tool_controls_toggle_descriptions_disabled_tools_and_granular_access() {
        let company = CompanyId::from("c1");
        let agents = vec![agent("a1", "Ada")];
        let view_off = ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: CONNECTOR_TOOL_CONTROLS_API_LEVEL,
            composio: None,
            granular_connector_access: Some(false),
            use_all_connectors: Some(true),
        };
        let mut c = loaded(ConnectorApproval::Always);

        // On list screen, G toggles granular_connector_access via companies.update_settings.
        let effect = on_key(&mut c, press(KeyCode::Char('G')), &view_off);
        assert!(matches!(
            effect,
            Some(ConnEffect::Calls(ref calls))
                if matches!(
                    calls.as_slice(),
                    [ConnCall::UpdateCompanySettings(p)] if p.granular_connector_access == Some(true)
                )
        ));
        c.latch = None;

        // Open detail with one read tool and one write tool.
        open_detail(&mut c, &view_off, &["write_one", "read_one"]);
        if let Some(TestState::Done(res)) = c.tests.get_mut(&ConnectorId::from("k1")) {
            res.tools[1].read_only = true;
        }
        // Read tools sort before write tools in detail_rows.
        assert_eq!(
            c.detail_rows(),
            vec![
                DetailRow::Tool("read_one".into()),
                DetailRow::Tool("write_one".into()),
            ]
        );

        // Descriptions are hidden by default and toggled with `v`.
        assert!(!c.show_descriptions);
        on_key(&mut c, press(KeyCode::Char('v')), &view_off);
        assert!(c.show_descriptions);
        on_key(&mut c, press(KeyCode::Char('v')), &view_off);
        assert!(!c.show_descriptions);

        // `g` is guarded while granular control is off.
        assert!(matches!(
            on_key(&mut c, press(KeyCode::Char('g')), &view_off),
            Some(ConnEffect::Notice(msg)) if msg.contains("Press G")
        ));
        assert!(c.overlay.is_none());

        // `e` disables the selected tool (`read_one`).
        let effect = on_key(&mut c, press(KeyCode::Char('e')), &view_off);
        assert!(matches!(
            effect,
            Some(ConnEffect::Calls(ref calls))
                if matches!(
                    calls.as_slice(),
                    [ConnCall::Update(p)] if p.disabled_tools == Some(vec!["read_one".to_owned()])
                )
        ));
        c.latch = None;

        // While the update is in flight, moving with `j` and pressing `e` does not overwrite.
        on_key(&mut c, press(KeyCode::Char('j')), &view_off);
        assert!(matches!(
            on_key(&mut c, press(KeyCode::Char('e')), &view_off),
            Some(ConnEffect::Notice(msg)) if msg.contains("Saving")
        ));

        // Simulate server update with read_one disabled, then `E` enables all tools.
        let mut with_read_disabled = c.list.as_ref().unwrap()[0].clone();
        with_read_disabled.disabled_tools.insert("read_one".into());
        apply(
            &mut c,
            &page(&company),
            ConnResult::Updated {
                result: Ok(with_read_disabled),
            },
        );
        let effect = on_key(&mut c, press(KeyCode::Char('E')), &view_off);
        assert!(matches!(
            effect,
            Some(ConnEffect::Calls(ref calls))
                if matches!(
                    calls.as_slice(),
                    [ConnCall::Update(p)] if p.disabled_tools == Some(vec![])
                )
        ));
        c.latch = None;
        let current_conn = c.list.as_ref().unwrap()[0].clone();
        apply(
            &mut c,
            &page(&company),
            ConnResult::Updated {
                result: Ok(current_conn),
            },
        );

        // `X` opens a confirmation overlay before disabling all tools; confirming sends them.
        assert_eq!(
            on_key(&mut c, press(KeyCode::Char('X')), &view_off),
            Some(ConnEffect::Handled)
        );
        assert!(matches!(
            c.overlay.as_ref(),
            Some(ConnOverlay::Confirm(confirm))
                if matches!(confirm.kind, ConnConfirm::DisableAllTools { .. })
        ));
        on_key(&mut c, press(KeyCode::Tab), &view_off);
        let confirm_effect = on_key(&mut c, press(KeyCode::Enter), &view_off);
        assert!(matches!(
            confirm_effect,
            Some(ConnEffect::Calls(ref calls))
                if matches!(
                    calls.as_slice(),
                    [ConnCall::Update(p)]
                        if p.disabled_tools == Some(vec!["read_one".to_owned(), "write_one".to_owned()])
                )
        ));
        c.latch = None;

        // Once all tools are disabled, `X` shows a no-op notice instead of opening Confirm.
        let mut all_disabled = c.list.as_ref().unwrap()[0].clone();
        all_disabled.disabled_tools = ["read_one".to_owned(), "write_one".to_owned()]
            .into_iter()
            .collect();
        apply(
            &mut c,
            &page(&company),
            ConnResult::Updated {
                result: Ok(all_disabled),
            },
        );
        assert!(matches!(
            on_key(&mut c, press(KeyCode::Char('X')), &view_off),
            Some(ConnEffect::Notice(msg)) if msg.contains("already disabled")
        ));
        assert!(c.overlay.is_none());
    }

    #[test]
    fn detail_rows_omits_hidden_grants_while_granular_control_is_off() {
        let company = CompanyId::from("co1".to_owned());
        let mut c = loaded(ConnectorApproval::Always);
        c.grants = Some(vec![ConnectorGrant {
            agent_id: AgentId::from("a1".to_owned()),
            connector_id: ConnectorId::from("k1".to_owned()),
            scope: ConnectorGrantScope::Connector,
            created_at: 1,
        }]);
        let view_off = ConnView {
            company_id: &company,
            api_level: CONNECTOR_TOOL_CONTROLS_API_LEVEL,
            agents: &[],
            known: &[],
            composio: None,
            use_all_connectors: Some(false),
            granular_connector_access: Some(false),
        };
        open_detail(&mut c, &view_off, &[]);
        c.tests.insert(
            ConnectorId::from("k1".to_owned()),
            TestState::Done(Box::new(ConnectorTestResult {
                ok: true,
                tools: vec![ConnectorToolInfo {
                    name: "read_one".into(),
                    exposed_name: "x_k1_read_one".into(),
                    description: String::new(),
                    needs_approval: false,
                    read_only: true,
                }],
                skipped: vec![],
                skipped_total: 0,
                error: None,
            })),
        );

        // Press `j` repeatedly: cursor stays on the single tool and never lands on DetailRow::Grant.
        for _ in 0..5 {
            on_key(&mut c, press(KeyCode::Char('j')), &view_off);
            let rows = c.detail_rows();
            assert!(!rows.iter().any(|r| matches!(r, DetailRow::Grant(_))));
            assert_eq!(
                rows.get(c.detail_index),
                Some(&DetailRow::Tool("read_one".into()))
            );
        }
        on_key(&mut c, press(KeyCode::Char('k')), &view_off);
        assert_eq!(
            c.detail_rows().get(c.detail_index),
            Some(&DetailRow::Tool("read_one".into()))
        );
    }
}
