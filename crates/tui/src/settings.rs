//! Settings and Agent tools (Milestone 8, `plan/09` §4): this device and the devices paired
//! with this computer (Revoke), Remote access (Connect status, Refuse, Allow, Remove), Pair a
//! device, Other computers (add by pairing code, switch, rename, remove) and Agent tools
//! (`web/src/pages/SettingsPage.tsx`, `AgentToolsPage.tsx`, `PairDeviceCard.tsx`,
//! `OtherComputersCard.tsx`, `AddComputerSheet.tsx`). Every call is one the app already makes,
//! with the same arguments, and every write goes through a confirmation or a form under the
//! key rules of `keys.rs`: Enter never lands on a button that writes, and a key still held after
//! a send does nothing.
//!
//! What is typed as a secret (the pairing code of another computer, an account password) lives in
//! a buffer that is wiped when it is dropped, prints as nothing, and is moved into the one call
//! that needs it. The code that `connect.pair_start` returns lives in [`Shown`], which prints as
//! nothing and is dropped when the owner leaves its screen.

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};
use zerohead_core::connect::{ConnectStatus, PairingPhase};
use zerohead_core::connectors::Credential;
use zerohead_core::harness::{
    HarnessInfo, HarnessModels, HarnessModelsParams, HarnessModelsResult, HarnessState,
};
use zerohead_core::rpc::{
    ConnectAccountMode, ConnectDeviceParams, ConnectPairStartResult, ConnectStatusResult,
    DevicesListResult, DevicesRevokeParams, Empty, HarnessConnectParams, HarnessInstallParams,
    HarnessParams, HarnessResult, HarnessesResult, RemoteResult, RemotesListResult,
    RemotesRemoveParams, RemotesRenameParams,
};
use zerohead_core::update::{UpdateMode, UpdateStatus};
use zerohead_core::{
    AdapterKind, ChatBridgeStatus, ChatPairCode, ChatPairStartResult, ChatPlatform,
    ChatPlatformParams, ChatSetOptionsParams, ChatTestResult, ChatVoiceTarget,
    CompaniesExportParams, CompaniesExportResult, CompanyId, ComposioStatus, Device, DeviceId,
    OpenRouterStatus, RemoteComputer, RemoteId,
};

use crate::client::RpcClient;
use crate::composio::{
    COMPOSIO_API_LEVEL, ComposioAnswer, ComposioAsked, ComposioCall, TRIGGERS_API_LEVEL,
};
use crate::confirm::{Confirm, ConfirmKey};
use crate::connectors::Masked;
use crate::keys::{WritesOnPress, edit_line, held_confirm};
use crate::openrouter::{
    OPENROUTER_API_LEVEL, OpenRouterAsked, OpenRouterCall, REMOVE_BODY, REMOVE_TITLE,
};
use crate::updates::{UPDATE_API_LEVEL, UpdateCall};

/// From this level a computer can pair a device by code (`PAIR_API_LEVEL`), and from this level
/// it has agent tools (`HARNESS_API_LEVEL`).
pub const PAIR_API_LEVEL: u32 = 5;
pub const HARNESS_API_LEVEL: u32 = 4;
/// From this level `connect.account` passes "Email me news about zerohead" on (`plan/18`). Below
/// it the sign-up form has no such field and the request says nothing of it.
pub const MARKETING_API_LEVEL: u32 = 15;
/// From this level the computer supports the chat-app bridge (`chat.*` RPCs and `chat.changed`;
/// `plan/35`). Below it Settings hides Chat bridge and makes no `chat.*` calls.
pub const CHAT_BRIDGE_API_LEVEL: u32 = 40;
/// From this level the computer supports chat bridge voice-to-note routing (`voice_target`) and
/// the `/note` DM command.
pub const CHAT_VOICE_NOTES_API_LEVEL: u32 = zerohead_core::CHAT_VOICE_NOTES_API_LEVEL;

/// What the server says for a remote session that asks to pair (`plan/08` §4.4).
pub const ON_THE_COMPUTER: &str = "Do this on the computer itself.";
// ---- Secrets -------------------------------------------------------------------
//
// What the owner types that must not outlive the call (a pairing code, a password) is a
// `connectors::Masked`: one zeroizing buffer, printing as nothing, moved into the one call.

/// The code `connect.pair_start` returned, and when it stops working. It prints as nothing; the
/// link the answer also carries holds the code and is dropped at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub code: Credential,
    pub expires_at: i64,
    pub service_url: String,
}

// ---- A small form --------------------------------------------------------------

#[derive(Debug, Clone)]
pub enum FieldKind {
    Text {
        value: String,
        max: usize,
    },
    /// `reveal`: a pairing code is shown as it is typed; a password never is.
    Secret {
        buf: Masked,
        reveal: bool,
    },
    Pick {
        options: Vec<&'static str>,
        index: usize,
    },
}

#[derive(Debug, Clone)]
pub struct FormField {
    pub label: &'static str,
    pub hint: Option<&'static str>,
    pub kind: FieldKind,
}

impl FormField {
    pub fn text(label: &'static str, hint: Option<&'static str>, value: &str, max: usize) -> Self {
        Self {
            label,
            hint,
            kind: FieldKind::Text {
                value: value.to_owned(),
                max,
            },
        }
    }

    pub fn secret(label: &'static str, hint: Option<&'static str>, reveal: bool) -> Self {
        Self {
            label,
            hint,
            kind: FieldKind::Secret {
                buf: Masked::default(),
                reveal,
            },
        }
    }

    pub fn text_value(&self) -> &str {
        match &self.kind {
            FieldKind::Text { value, .. } => value,
            _ => "",
        }
    }
}

/// The focus of a form: its fields, then the button that sends, then the one that closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormFocus {
    pub index: usize,
    pub fields: usize,
}

impl WritesOnPress for FormFocus {
    fn writes(self) -> bool {
        self.index == self.fields
    }
}

#[derive(Debug, Clone)]
pub struct Form<K> {
    pub kind: K,
    pub title: String,
    pub intro: String,
    pub fields: Vec<FormField>,
    pub focus: usize,
    pub submit_label: &'static str,
    pub busy_label: &'static str,
    pub submitting: bool,
    /// The send was pressed. Enter and Space do nothing until another key.
    pub held: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormKey {
    Stay,
    Close,
    /// The owner pressed the send button, once. The caller builds the call (or rejects).
    Send,
}

impl<K> Form<K> {
    pub fn new(
        kind: K,
        title: impl Into<String>,
        intro: impl Into<String>,
        fields: Vec<FormField>,
        submit_label: &'static str,
        busy_label: &'static str,
    ) -> Self {
        Self {
            kind,
            title: title.into(),
            intro: intro.into(),
            fields,
            focus: 0,
            submit_label,
            busy_label,
            submitting: false,
            held: false,
            error: None,
        }
    }

    fn at(&self, index: usize) -> FormFocus {
        FormFocus {
            index,
            fields: self.fields.len(),
        }
    }

    /// Rings: field 0..n, send (n), close (n + 1).
    fn ring(&self) -> usize {
        self.fields.len() + 2
    }

    pub fn on_send(&self) -> bool {
        self.focus == self.fields.len()
    }

    pub fn on_close(&self) -> bool {
        self.focus == self.fields.len() + 1
    }

    pub fn key(&mut self, key: KeyEvent) -> FormKey {
        if self.submitting {
            return FormKey::Stay;
        }
        if held_confirm(&mut self.held, key.code) {
            return FormKey::Stay;
        }
        let n = self.fields.len();
        match key.code {
            KeyCode::Esc => return FormKey::Close,
            KeyCode::Tab | KeyCode::Down => {
                self.focus = (self.focus + 1) % self.ring();
                return FormKey::Stay;
            }
            KeyCode::BackTab | KeyCode::Up => {
                self.focus = self.focus.checked_sub(1).unwrap_or(self.ring() - 1);
                return FormKey::Stay;
            }
            KeyCode::Enter => {
                // Enter moves on, but never onto the button that sends (`keys::enter_next`).
                if self.focus < n {
                    let next = self.at(self.focus + 1);
                    self.focus = crate::keys::enter_next(self.at(self.focus), next).index;
                    return FormKey::Stay;
                }
                return self.press();
            }
            _ => {}
        }
        if self.focus >= n {
            if matches!(key.code, KeyCode::Char(' ')) {
                return self.press();
            }
            if matches!(key.code, KeyCode::Left | KeyCode::Right) {
                self.focus = if self.on_send() { n + 1 } else { n };
            }
            return FormKey::Stay;
        }
        match &mut self.fields[self.focus].kind {
            FieldKind::Text { value, max } => {
                edit_line(value, key, *max);
            }
            FieldKind::Secret { buf, .. } => {
                buf.type_key(key);
            }
            FieldKind::Pick { options, index } => match key.code {
                KeyCode::Left => *index = crate::keys::cycle(*index, options.len(), false),
                KeyCode::Right | KeyCode::Char(' ') => {
                    *index = crate::keys::cycle(*index, options.len(), true)
                }
                _ => {}
            },
        }
        FormKey::Stay
    }

    fn press(&mut self) -> FormKey {
        if self.on_close() {
            return FormKey::Close;
        }
        if self.on_send() {
            self.submitting = true;
            self.held = true;
            self.error = None;
            return FormKey::Send;
        }
        FormKey::Stay
    }

    /// A check that only rejects the form: say why, and let the next press send.
    pub fn reject(&mut self, message: impl Into<String>) {
        self.submitting = false;
        self.held = false;
        self.error = Some(message.into());
    }

    /// The call failed: the form stays, the secrets are already gone, and a fresh press is needed.
    pub fn fail(&mut self, message: &str, secrets_gone: bool) {
        self.submitting = false;
        let text = message.trim();
        let base = if text.is_empty() {
            "That did not work. Nothing was changed.".to_owned()
        } else {
            text.to_owned()
        };
        self.error = Some(if secrets_gone {
            format!("{base} Type it again; it is not kept here.")
        } else {
            base
        });
    }

    pub fn wipe(&mut self) {
        for field in &mut self.fields {
            if let FieldKind::Secret { buf, .. } = &mut field.kind {
                buf.wipe();
            }
        }
    }

    pub fn secret_mut(&mut self, index: usize) -> Option<&mut Masked> {
        match &mut self.fields.get_mut(index)?.kind {
            FieldKind::Secret { buf, .. } => Some(buf),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddKind {
    AddComputer,
    /// Settings → OpenRouter: the key, typed into a masked field (`plan/15`).
    OpenRouterKey,
    /// Settings → Composio: the project key, typed into a masked field (`plan/11`).
    ComposioKey,
    Rename(usize),
    Account,
    ToolPath(AdapterKind),
    ExportPath,
}

// ---- What is asked and answered -----------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum SettingsCall {
    LoadDevices,
    LoadConnect,
    Revoke {
        device_id: DeviceId,
    },
    SetAllowed {
        connect_device_id: String,
        allowed: bool,
    },
    RemoveConnectDevice {
        connect_device_id: String,
    },
    Account {
        mode: ConnectAccountMode,
        email: String,
        name: Option<String>,
        password: Credential,
        /// "Email me news about zerohead" was set to Yes on a new account.
        news: bool,
    },
    PairStart,
    PairCancel,
    LoadTools,
    CheckTool {
        harness: AdapterKind,
    },
    ConnectTool {
        harness: AdapterKind,
        path: Option<String>,
    },
    DisconnectTool {
        harness: AdapterKind,
    },
    InstallTool {
        harness: AdapterKind,
        command: String,
    },
    /// `harness.models { harness, refresh: true }` (API level 32).
    RefreshModels {
        harness: AdapterKind,
    },
    /// `update.status`, `update.check`, `update.apply` and `update.set_mode` (API level 8).
    Update(UpdateCall),
    /// `openrouter.status`, `set_key`, `test_key` and `remove_key` (API level 13).
    OpenRouter(OpenRouterCall),
    /// `composio.status`, `set_key`, `test_key`, `remove_key` (API level 11) and
    /// `set_triggers` (API level 12).
    Composio(ComposioCall),
    ExportCompany(CompaniesExportParams),
    /// `chat.status` (API level 40).
    LoadChat,
    /// `chat.set_options` (API level 40).
    ChatSetOptions(ChatSetOptionsParams),
    /// `chat.pair_start` (API level 40).
    ChatPairStart(ChatPlatform),
    /// `chat.unpair` (API level 40).
    ChatUnpair(ChatPlatform),
    /// `chat.test` (API level 40).
    ChatTest(ChatPlatform),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ComputersCall {
    List,
    Add {
        code: Credential,
        name: Option<String>,
    },
    Rename {
        remote_id: RemoteId,
        name: String,
    },
    Remove {
        remote_id: RemoteId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolAction {
    Check,
    Connect,
    Disconnect,
    Install,
}

#[derive(Debug, Clone)]
pub enum SettingsResult {
    Devices(Result<Vec<Device>, String>),
    Connect(Result<Box<ConnectStatusResult>, String>),
    Revoked {
        device_id: DeviceId,
        result: Result<(), String>,
    },
    /// `connect.refuse`, `connect.allow` and `connect.remove_device` all answer the new status.
    Access(Result<Box<ConnectStatus>, String>),
    Account(Result<Box<ConnectStatus>, String>),
    PairStarted(Result<Box<Shown>, String>),
    PairCancelled(Result<Box<ConnectStatus>, String>),
    Tools(Result<Vec<HarnessInfo>, String>),
    Tool {
        harness: AdapterKind,
        action: ToolAction,
        result: Result<Box<(HarnessInfo, Option<String>)>, String>,
    },
    /// `harness.models` refresh answer (API level 32).
    Models {
        harness: AdapterKind,
        result: Result<Vec<HarnessModels>, String>,
    },
    /// What every `update.*` call answers: the status.
    Update(UpdateCall, Result<Box<UpdateStatus>, String>),
    /// What every `openrouter.*` call answers: the status, never the key.
    OpenRouter(OpenRouterAsked, Result<OpenRouterStatus, String>),
    /// What every install-level `composio.*` call answers: the status, never the key.
    Composio(ComposioAsked, Result<ComposioAnswer, String>),
    ExportCompany {
        dry_run: bool,
        result: Result<Box<CompaniesExportResult>, String>,
    },
    ChatStatus(Result<Box<ChatBridgeStatus>, String>),
    ChatUpdated {
        notice: &'static str,
        result: Result<Box<ChatBridgeStatus>, String>,
    },
    ChatPairStarted {
        platform: ChatPlatform,
        result: Result<ChatPairCode, String>,
    },
    ChatTested(Result<String, String>),
}

#[derive(Debug, Clone)]
pub enum ComputersResult {
    Listed(Result<RemotesListResult, String>),
    Added(Result<RemoteComputer, String>),
    Renamed(Result<RemoteComputer, String>),
    Removed {
        remote_id: RemoteId,
        result: Result<(), String>,
    },
}

fn words(error: crate::TuiError) -> String {
    crate::format_tui_error(error)
}

pub async fn execute(client: &RpcClient, call: SettingsCall) -> SettingsResult {
    match call {
        SettingsCall::LoadDevices => SettingsResult::Devices(
            client
                .call::<_, DevicesListResult>("devices.list", &Empty {})
                .await
                .map(|r| r.devices)
                .map_err(words),
        ),
        SettingsCall::LoadConnect => SettingsResult::Connect(
            client
                .call::<_, ConnectStatusResult>("connect.status", &Empty {})
                .await
                .map(Box::new)
                .map_err(words),
        ),
        SettingsCall::Revoke { device_id } => SettingsResult::Revoked {
            result: client
                .call::<_, Empty>(
                    "devices.revoke",
                    &DevicesRevokeParams {
                        device_id: device_id.clone(),
                    },
                )
                .await
                .map(|_| ())
                .map_err(words),
            device_id,
        },
        SettingsCall::SetAllowed {
            connect_device_id,
            allowed,
        } => SettingsResult::Access(
            client
                .call::<_, ConnectStatusResult>(
                    if allowed {
                        "connect.allow"
                    } else {
                        "connect.refuse"
                    },
                    &ConnectDeviceParams { connect_device_id },
                )
                .await
                .map(|r| Box::new(r.status))
                .map_err(words),
        ),
        SettingsCall::RemoveConnectDevice { connect_device_id } => SettingsResult::Access(
            client
                .call::<_, ConnectStatusResult>(
                    "connect.remove_device",
                    &ConnectDeviceParams { connect_device_id },
                )
                .await
                .map(|r| Box::new(r.status))
                .map_err(words),
        ),
        SettingsCall::Account {
            mode,
            email,
            name,
            password,
            news,
        } => {
            let params = account_params(mode, &email, name.as_deref(), &password, news);
            SettingsResult::Account(
                client
                    .call::<_, ConnectStatusResult>("connect.account", &params)
                    .await
                    .map(|r| Box::new(r.status))
                    .map_err(words),
            )
        }
        SettingsCall::PairStart => SettingsResult::PairStarted(
            client
                .call::<_, ConnectPairStartResult>("connect.pair_start", &Empty {})
                .await
                .map(|answer| {
                    // `link_url` carries the code in its address; only the code itself is kept.
                    Box::new(Shown {
                        code: Credential::new(answer.code),
                        expires_at: answer.expires_at,
                        service_url: answer.service_url,
                    })
                })
                .map_err(words),
        ),
        SettingsCall::PairCancel => SettingsResult::PairCancelled(
            client
                .call::<_, ConnectStatusResult>("connect.pair_cancel", &Empty {})
                .await
                .map(|r| Box::new(r.status))
                .map_err(words),
        ),
        SettingsCall::LoadTools => SettingsResult::Tools(
            client
                .call::<_, HarnessesResult>("harness.list", &Empty {})
                .await
                .map(|r| r.harnesses)
                .map_err(words),
        ),
        SettingsCall::CheckTool { harness } => tool(
            harness,
            ToolAction::Check,
            client
                .call::<_, HarnessResult>(
                    "harness.check",
                    &HarnessConnectParams {
                        harness,
                        path: None,
                    },
                )
                .await,
        ),
        SettingsCall::ConnectTool { harness, path } => tool(
            harness,
            ToolAction::Connect,
            client
                .call::<_, HarnessResult>(
                    "harness.connect",
                    &HarnessConnectParams { harness, path },
                )
                .await,
        ),
        SettingsCall::DisconnectTool { harness } => tool(
            harness,
            ToolAction::Disconnect,
            client
                .call::<_, HarnessResult>("harness.disconnect", &HarnessParams { harness })
                .await,
        ),
        SettingsCall::Update(call) => {
            SettingsResult::Update(call.clone(), crate::updates::execute(client, call).await)
        }
        SettingsCall::OpenRouter(call) => {
            let asked = call.asked();
            SettingsResult::OpenRouter(asked, crate::openrouter::execute(client, call).await)
        }
        SettingsCall::Composio(call) => {
            let asked = call.asked();
            SettingsResult::Composio(asked, crate::composio::execute(client, call).await)
        }
        SettingsCall::ExportCompany(params) => SettingsResult::ExportCompany {
            dry_run: params.dry_run,
            result: client
                .call::<_, CompaniesExportResult>("companies.export", &params)
                .await
                .map(Box::new)
                .map_err(words),
        },
        SettingsCall::LoadChat => SettingsResult::ChatStatus(
            client
                .call::<_, ChatBridgeStatus>("chat.status", &Empty {})
                .await
                .map(Box::new)
                .map_err(words),
        ),
        SettingsCall::ChatSetOptions(params) => SettingsResult::ChatUpdated {
            notice: "Chat bridge option saved.",
            result: client
                .call::<_, ChatBridgeStatus>("chat.set_options", &params)
                .await
                .map(Box::new)
                .map_err(words),
        },
        SettingsCall::ChatPairStart(platform) => SettingsResult::ChatPairStarted {
            platform,
            result: client
                .call::<_, ChatPairStartResult>("chat.pair_start", &ChatPlatformParams { platform })
                .await
                .map(|r| r.pair)
                .map_err(words),
        },
        SettingsCall::ChatUnpair(platform) => SettingsResult::ChatUpdated {
            notice: "Chat account unpaired.",
            result: client
                .call::<_, ChatBridgeStatus>("chat.unpair", &ChatPlatformParams { platform })
                .await
                .map(Box::new)
                .map_err(words),
        },
        SettingsCall::ChatTest(platform) => SettingsResult::ChatTested(
            client
                .call::<_, ChatTestResult>("chat.test", &ChatPlatformParams { platform })
                .await
                .map(|r| r.message)
                .map_err(words),
        ),
        SettingsCall::InstallTool { harness, command } => tool(
            harness,
            ToolAction::Install,
            client
                .call::<_, HarnessResult>(
                    "harness.install",
                    &HarnessInstallParams {
                        harness,
                        confirm: Some(command),
                    },
                )
                .await,
        ),
        SettingsCall::RefreshModels { harness } => SettingsResult::Models {
            harness,
            result: client
                .call::<_, HarnessModelsResult>(
                    "harness.models",
                    &HarnessModelsParams {
                        harness: Some(harness),
                        refresh: Some(true),
                    },
                )
                .await
                .map(|r| r.catalogs)
                .map_err(words),
        },
    }
}

fn tool(
    harness: AdapterKind,
    action: ToolAction,
    result: Result<HarnessResult, crate::TuiError>,
) -> SettingsResult {
    SettingsResult::Tool {
        harness,
        action,
        result: result
            .map(|r| Box::new((r.harness, r.notice)))
            .map_err(words),
    }
}

/// `remotes.*` always goes to this computer's own control socket, never to a shown remote.
pub async fn execute_computers(control: &RpcClient, call: ComputersCall) -> ComputersResult {
    match call {
        ComputersCall::List => ComputersResult::Listed(
            control
                .call::<_, RemotesListResult>("remotes.list", &Empty {})
                .await
                .map_err(words),
        ),
        ComputersCall::Add { code, name } => {
            // The code is in this request and nowhere else; the server reads it apart.
            let mut params = json!({ "code": code.expose() });
            if let Some(name) = name {
                params["name"] = Value::String(name);
            }
            ComputersResult::Added(
                control
                    .call::<_, RemoteResult>("remotes.add_by_code", &params)
                    .await
                    .map(|r| r.remote)
                    .map_err(words),
            )
        }
        ComputersCall::Rename { remote_id, name } => ComputersResult::Renamed(
            control
                .call::<_, RemoteResult>("remotes.rename", &RemotesRenameParams { remote_id, name })
                .await
                .map(|r| r.remote)
                .map_err(words),
        ),
        ComputersCall::Remove { remote_id } => ComputersResult::Removed {
            result: control
                .call::<_, Empty>(
                    "remotes.remove",
                    &RemotesRemoveParams {
                        remote_id: remote_id.clone(),
                    },
                )
                .await
                .map(|_| ())
                .map_err(words),
            remote_id,
        },
    }
}

// ---- State ------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsGroup {
    General,
    Company,
    Tools,
    Notifications,
    Devices,
}

impl SettingsGroup {
    pub fn title(self) -> &'static str {
        match self {
            SettingsGroup::General => "General",
            SettingsGroup::Company => "Company",
            SettingsGroup::Tools => "Tools & integrations",
            SettingsGroup::Notifications => "Notifications & bridge",
            SettingsGroup::Devices => "Devices & remote",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Overview,
    Device,
    Access,
    Pair,
    Computers,
    Tools,
    Updates,
    OpenRouter,
    Composio,
    Export,
    ChatBridge,
}

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Section::Overview => "Settings",
            Section::Device => "Paired devices",
            Section::Access => "Remote access",
            Section::Pair => "Pair a device",
            Section::Computers => "Other computers",
            Section::Tools => "Agent tools",
            Section::Updates => "Updates",
            Section::OpenRouter => "OpenRouter",
            Section::Composio => "Composio",
            Section::Export => "Company bundle",
            Section::ChatBridge => "Chat bridge",
        }
    }

    pub fn group(self) -> SettingsGroup {
        match self {
            Section::Overview | Section::Updates => SettingsGroup::General,
            Section::Export => SettingsGroup::Company,
            Section::Tools | Section::OpenRouter | Section::Composio => SettingsGroup::Tools,
            Section::ChatBridge => SettingsGroup::Notifications,
            Section::Device | Section::Access | Section::Pair | Section::Computers => {
                SettingsGroup::Devices
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Load<T> {
    pub data: Option<T>,
    pub loading: bool,
    pub error: Option<String>,
    pub asked: bool,
}

impl<T> Default for Load<T> {
    fn default() -> Self {
        Self {
            data: None,
            loading: false,
            error: None,
            asked: false,
        }
    }
}

impl<T> Load<T> {
    fn begin(&mut self) {
        self.loading = true;
        self.asked = true;
        self.error = None;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn done(&mut self, result: Result<T, String>, what: &str) {
        self.loading = false;
        match result {
            Ok(data) => {
                self.data = Some(data);
                self.error = None;
            }
            Err(message) => {
                self.error = Some(if message.trim().is_empty() {
                    format!("Could not load {what}.")
                } else {
                    message
                });
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConnectData {
    pub status: ConnectStatus,
    pub default_service_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmKind {
    Revoke {
        device_id: DeviceId,
        own: bool,
    },
    Refuse {
        connect_device_id: String,
    },
    RemoveConnect {
        connect_device_id: String,
        own: bool,
    },
    RemoveComputer {
        remote_id: RemoteId,
    },
    Install {
        harness: AdapterKind,
        command: String,
    },
    Disconnect {
        harness: AdapterKind,
    },
    Update {
        version: String,
    },
    RemoveOpenRouterKey,
    RemoveComposioKey,
    TriggersOff,
    UnpairChat {
        platform: ChatPlatform,
    },
}

#[derive(Debug, Clone)]
pub enum Overlay {
    Confirm(Confirm<ConfirmKind>),
    Form(Box<Form<AddKind>>),
    NotesPopup(crate::updates::NotesPopup),
}

/// What the screen needs from the rest of the app to decide keys.
#[derive(Debug, Clone, Copy)]
pub struct SettingsView<'a> {
    /// The level of the computer on show.
    pub api_level: u32,
    /// The level of this computer's own server, for `remotes.*`.
    pub local_api_level: u32,
    /// A remembered computer is on show.
    pub remote: bool,
    pub own_device_id: Option<&'a DeviceId>,
    /// This device's ID at the Connect service, when it came through Connect.
    pub own_connect_device_id: Option<&'a str>,
    pub remotes: &'a [RemoteComputer],
    pub active_remote: Option<&'a RemoteId>,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SettingsEffect {
    Handled,
    Notice(String),
    Calls(Vec<SettingsCall>),
    Computers(Vec<ComputersCall>),
    /// Show another computer (`None`: this one).
    Switch(Option<RemoteId>),
    Reload,
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub section: Section,
    pub index: usize,
    pub devices: Load<Vec<Device>>,
    pub connect: Load<ConnectData>,
    pub tools: Load<Vec<HarnessInfo>>,
    /// `update.status` of the computer on show (API level 8), kept current by `update.changed`.
    /// Home reads it too.
    pub updates: Load<UpdateStatus>,
    /// An `update.*` call is going: Check now, Update now and a mode wait for its answer.
    pub update_busy: bool,
    /// `openrouter.status` of the computer on show (API level 13), kept current by
    /// `openrouter.changed`. Home reads it too.
    pub openrouter: Load<OpenRouterStatus>,
    /// An `openrouter.*` change is going: the next press waits for its answer.
    pub openrouter_busy: bool,
    /// `composio.status` of the computer on show (API level 11), kept current by
    /// `composio.changed`. Connectors reads it too (whether a key is set, triggers on).
    pub composio: Load<ComposioStatus>,
    /// Composio's CLI (`plan/28`), from API level 30.
    pub composio_cli: Option<zerohead_core::ComposioCliStatus>,
    composio_cli_asked: bool,
    /// A `composio.*` change is going: the next press waits for its answer.
    pub composio_busy: bool,
    /// Tools already looked at once on open. A failed check is never asked again.
    pub checked: HashSet<AdapterKind>,
    pub overlay: Option<Overlay>,
    pub shown: Option<Shown>,
    /// A single-key action was sent; the same key does nothing until another one.
    pub latch: Option<KeyCode>,
    /// A call is in flight for this tool.
    pub busy_tool: Option<AdapterKind>,
    pub pair_busy: bool,
    pub last_poll_ms: i64,
    /// An outstanding rename or add whose answer should be reported once.
    pub remotes_error: Option<String>,
    /// Active company `(id, name)` for `Section::Export`.
    pub export_company: Option<(CompanyId, String)>,
    pub export_preview: Load<CompaniesExportResult>,
    pub export_strict: bool,
    pub export_busy: bool,
    pub export_last_path: Option<String>,
    /// `chat.status` of the computer on show (API level 40), kept current by `chat.changed`.
    pub chat: Load<ChatBridgeStatus>,
    pub chat_busy: bool,
    pub chat_pair_code: Option<(ChatPlatform, ChatPairCode)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            section: Section::Overview,
            index: 0,
            devices: Load::default(),
            connect: Load::default(),
            tools: Load::default(),
            updates: Load::default(),
            update_busy: false,
            openrouter: Load::default(),
            openrouter_busy: false,
            composio: Load::default(),
            composio_cli: None,
            composio_cli_asked: false,
            composio_busy: false,
            checked: HashSet::new(),
            overlay: None,
            shown: None,
            latch: None,
            busy_tool: None,
            pair_busy: false,
            last_poll_ms: 0,
            remotes_error: None,
            export_company: None,
            export_preview: Load::default(),
            export_strict: false,
            export_busy: false,
            export_last_path: None,
            chat: Load::default(),
            chat_busy: false,
            chat_pair_code: None,
        }
    }
}

/// The rows of the overview, as (section, key) grouped to match the web Settings sections
/// (`plan/45`): General, Company, Tools & integrations, Notifications & bridge, Devices & remote.
pub fn overview_rows(view: &SettingsView<'_>) -> Vec<(Section, char)> {
    let mut rows = Vec::new();
    // General
    if view.api_level >= UPDATE_API_LEVEL {
        rows.push((Section::Updates, 'u'));
    }
    // Company
    if view.api_level >= crate::actions::TEMPLATES_API_LEVEL {
        rows.push((Section::Export, 'b'));
    }
    // Tools & integrations
    if view.api_level >= HARNESS_API_LEVEL {
        rows.push((Section::Tools, 't'));
    }
    if view.api_level >= OPENROUTER_API_LEVEL {
        // Not `k`: `walk` takes it as Up.
        rows.push((Section::OpenRouter, 'e'));
    }
    if view.api_level >= COMPOSIO_API_LEVEL {
        // Not `c` (the company picker) nor `k` (Up): compos`i`o.
        rows.push((Section::Composio, 'i'));
    }
    // Notifications & bridge
    if view.api_level >= CHAT_BRIDGE_API_LEVEL {
        rows.push((Section::ChatBridge, 'g'));
    }
    // Devices & remote
    rows.push((Section::Device, 'd'));
    rows.push((Section::Access, 'a'));
    rows.push((Section::Pair, 'p'));
    if view.local_api_level >= crate::computers::REMOTES_API_LEVEL {
        rows.push((Section::Computers, 'o'));
    }
    rows
}

impl Settings {
    pub fn is_capturing(&self) -> bool {
        self.overlay.is_some()
    }

    /// Everything typed or shown that must not outlive the screen: the code on show, what was
    /// typed in a form. Called when the owner leaves, and on a switch of computer.
    pub fn forget_secrets(&mut self) {
        self.shown = None;
        self.chat_pair_code = None;
        if let Some(Overlay::Form(form)) = self.overlay.as_mut() {
            form.wipe();
        }
        self.overlay = None;
    }

    /// The pairing code is shown only while the computer says that very code is waiting
    /// (`PairDeviceCard`'s `showing`): a status that says nothing of it, or another, hides it.
    pub fn code_on_show(&self) -> Option<&Shown> {
        let shown = self.shown.as_ref()?;
        let status = &self.connect.data.as_ref()?.status;
        let pairing = status.pairing.as_ref()?;
        (pairing.phase == PairingPhase::Waiting && pairing.expires_at == shown.expires_at)
            .then_some(shown)
    }

    fn set_connect(&mut self, status: ConnectStatus, default_service_url: Option<String>) {
        let default = default_service_url.or_else(|| {
            self.connect
                .data
                .as_ref()
                .and_then(|d| d.default_service_url.clone())
        });
        self.connect.data = Some(ConnectData {
            status,
            default_service_url: default,
        });
        self.connect.error = None;
        self.connect.loading = false;
        // The code is dropped the moment the status stops saying it waits.
        let keep = self.code_on_show().is_some();
        if !keep {
            self.shown = None;
        }
    }

    /// `update.changed`, or an answer that carries the status: it moved on.
    pub fn note_update_status(&mut self, status: &UpdateStatus) {
        self.updates.data = Some(status.clone());
        self.updates.loading = false;
        self.updates.error = None;
    }

    /// `openrouter.changed`, or an answer that carries the status.
    pub fn note_openrouter_status(&mut self, status: &OpenRouterStatus) {
        self.openrouter.data = Some(status.clone());
        self.openrouter.loading = false;
        self.openrouter.error = None;
    }

    /// `composio.changed`, or an answer that carries the status.
    pub fn note_composio_status(&mut self, status: &ComposioStatus) {
        self.composio.data = Some(status.clone());
        self.composio.loading = false;
        self.composio.error = None;
    }

    /// `composio.status` once, for a screen other than Settings that needs it (Connectors).
    pub fn composio_load(&mut self, api_level: u32) -> Option<SettingsCall> {
        if api_level < COMPOSIO_API_LEVEL || self.composio.asked {
            return None;
        }
        self.composio.begin();
        Some(SettingsCall::Composio(ComposioCall::Load))
    }

    /// `r` after `composio.status` failed: asks once more, and nothing while it is on its way.
    pub fn composio_retry(&mut self, api_level: u32) -> Option<SettingsCall> {
        if self.composio.loading {
            return None;
        }
        self.composio.asked = false;
        self.composio_cli_asked = false;
        self.composio_load(api_level)
    }

    /// A `connect.changed` event: the status moved on.
    pub fn note_connect_status(&mut self, status: &ConnectStatus) {
        let default = self
            .connect
            .data
            .as_ref()
            .and_then(|d| d.default_service_url.clone());
        self.set_connect(status.clone(), default);
    }

    /// A `chat.changed` event or `chat.*` answer: keep the bridge status current.
    pub fn note_chat_status(&mut self, status: &ChatBridgeStatus) {
        if let Some((platform, _)) = &self.chat_pair_code
            && status
                .channels
                .iter()
                .find(|c| c.platform == *platform)
                .is_some_and(|c| c.paired || !c.token_set)
        {
            self.chat_pair_code = None;
        }
        self.chat.loading = false;
        self.chat.asked = true;
        self.chat.error = None;
        self.chat.data = Some(status.clone());
    }

    /// What a section asks for when it opens, once.
    pub fn open_calls(&mut self, section: Section, view: &SettingsView<'_>) -> Vec<SettingsCall> {
        self.open_calls_for(
            section,
            view.api_level >= HARNESS_API_LEVEL,
            view.api_level >= UPDATE_API_LEVEL,
            view.api_level >= OPENROUTER_API_LEVEL,
            view.api_level >= COMPOSIO_API_LEVEL,
            view.api_level >= crate::composio::COMPOSIO_CLI_API_LEVEL,
            view.api_level >= crate::actions::TEMPLATES_API_LEVEL,
            view.api_level >= CHAT_BRIDGE_API_LEVEL,
        )
    }

    /// Asks again for the devices and the Connect status of the section on show, never the tools.
    fn reload_basic(&mut self) -> Vec<SettingsCall> {
        self.devices.asked = false;
        self.connect.asked = false;
        self.open_calls_for(
            self.section,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn open_calls_for(
        &mut self,
        section: Section,
        tools_ok: bool,
        updates_ok: bool,
        openrouter_ok: bool,
        composio_ok: bool,
        cli_ok: bool,
        export_ok: bool,
        chat_ok: bool,
    ) -> Vec<SettingsCall> {
        let mut calls = Vec::new();
        let wants_devices = matches!(section, Section::Overview | Section::Device);
        let wants_connect = matches!(section, Section::Overview | Section::Access | Section::Pair);
        let wants_tools = matches!(section, Section::Overview | Section::Tools) && tools_ok;
        if wants_devices && !self.devices.asked {
            self.devices.begin();
            calls.push(SettingsCall::LoadDevices);
        }
        if wants_connect && !self.connect.asked {
            self.connect.begin();
            calls.push(SettingsCall::LoadConnect);
        }
        if wants_tools && !self.tools.asked {
            self.tools.begin();
            calls.push(SettingsCall::LoadTools);
        }
        let wants_updates = matches!(section, Section::Overview | Section::Updates) && updates_ok;
        if wants_updates && !self.updates.asked {
            self.updates.begin();
            calls.push(SettingsCall::Update(UpdateCall::Load));
        }
        let wants_openrouter =
            matches!(section, Section::Overview | Section::OpenRouter) && openrouter_ok;
        if wants_openrouter && !self.openrouter.asked {
            self.openrouter.begin();
            calls.push(SettingsCall::OpenRouter(OpenRouterCall::Load));
        }
        let wants_composio =
            matches!(section, Section::Overview | Section::Composio) && composio_ok;
        if wants_composio && !self.composio.asked {
            self.composio.begin();
            calls.push(SettingsCall::Composio(ComposioCall::Load));
        }
        if wants_composio && cli_ok && !self.composio_cli_asked {
            self.composio_cli_asked = true;
            calls.push(SettingsCall::Composio(ComposioCall::CliLoad));
        }
        if section == Section::Export
            && export_ok
            && !self.export_preview.asked
            && let Some((company_id, _)) = &self.export_company
        {
            self.export_preview.begin();
            calls.push(SettingsCall::ExportCompany(CompaniesExportParams {
                company_id: company_id.clone(),
                include_handoffs: false,
                include_task_templates: false,
                strict: self.export_strict,
                dry_run: true,
                out_path: None,
            }));
        }
        let wants_chat = matches!(section, Section::Overview | Section::ChatBridge) && chat_ok;
        if wants_chat && !self.chat.asked {
            self.chat.begin();
            calls.push(SettingsCall::LoadChat);
        }
        calls
    }

    /// Reads the loaded sections again (`r`).
    pub fn reload_calls(&mut self, view: &SettingsView<'_>) -> Vec<SettingsCall> {
        self.devices.asked = false;
        self.connect.asked = false;
        self.tools.asked = false;
        self.updates.asked = false;
        self.openrouter.asked = false;
        self.composio.asked = false;
        self.composio_cli_asked = false;
        self.chat.asked = false;
        self.export_preview.clear();
        self.open_calls(self.section, view)
    }

    pub fn go(&mut self, section: Section, view: &SettingsView<'_>) -> Vec<SettingsCall> {
        if self.section == Section::Pair && section != Section::Pair {
            self.shown = None;
        }
        if self.section == Section::ChatBridge && section != Section::ChatBridge {
            self.chat_pair_code = None;
        }
        self.section = section;
        self.index = 0;
        self.latch = None;
        self.open_calls(section, view)
    }

    /// While an install runs, the tools are read again once a second (`useHarnesses`), only
    /// while a screen that shows them is open.
    pub fn poll(&mut self, now_ms: i64) -> Option<SettingsCall> {
        let shows_tools = matches!(self.section, Section::Overview | Section::Tools);
        let running = self.tools.data.as_ref().is_some_and(|tools| {
            tools.iter().any(|t| {
                t.install
                    .run
                    .as_ref()
                    .is_some_and(|r| r.state == zerohead_core::harness::InstallState::Running)
            })
        });
        if !shows_tools || !running || self.tools.loading || now_ms - self.last_poll_ms < 1_000 {
            return None;
        }
        self.last_poll_ms = now_ms;
        self.tools.loading = true;
        Some(SettingsCall::LoadTools)
    }

    /// The tools that are on this computer and have not been looked at yet, once each.
    fn unchecked_present(&mut self) -> Vec<SettingsCall> {
        let Some(tools) = self.tools.data.as_ref() else {
            return Vec::new();
        };
        let mut calls = Vec::new();
        for tool in tools {
            let present = tool.state != HarnessState::NotInstalled;
            let known = tool.check.is_some();
            if present && !known && self.checked.insert(tool.harness) {
                calls.push(SettingsCall::CheckTool {
                    harness: tool.harness,
                });
            }
        }
        calls
    }

    pub fn selected_tool(&self) -> Option<&HarnessInfo> {
        self.tools.data.as_ref()?.get(self.index)
    }

    // ---- Answers -----------------------------------------------------------------

    /// Applies an answer. Returns what to do next: a notice, more calls, or nothing.
    pub fn apply(&mut self, result: SettingsResult) -> SettingsApplied {
        let mut applied = SettingsApplied::default();
        match result {
            SettingsResult::Devices(result) => {
                self.devices.done(result, "paired devices");
                self.index_in_range();
            }
            SettingsResult::Connect(result) => match result {
                Ok(answer) => {
                    self.set_connect(answer.status, answer.default_service_url);
                    self.index_in_range();
                }
                Err(message) => self.connect.done(Err(message), "the Remote access status"),
            },
            SettingsResult::Revoked { device_id, result } => match result {
                Ok(()) => {
                    self.close_overlay();
                    applied.notice = Some("Device revoked.".into());
                    applied.revoked = Some(device_id);
                    applied.calls = self.reload_basic();
                }
                Err(message) => self.fail_overlay(&message),
            },
            SettingsResult::Access(result) => match result {
                Ok(status) => {
                    self.close_overlay();
                    self.set_connect(*status, None);
                    self.index_in_range();
                }
                Err(message) => {
                    if self.overlay.is_some() {
                        self.fail_overlay(&message);
                    } else {
                        applied.notice = Some(message);
                    }
                }
            },
            SettingsResult::Account(result) => match result {
                Ok(status) => {
                    self.close_overlay();
                    self.set_connect(*status, None);
                    applied.notice = Some("Signed in. This computer is linked.".into());
                }
                Err(message) => self.fail_overlay_with_secrets(&message),
            },
            SettingsResult::PairStarted(result) => {
                self.pair_busy = false;
                match result {
                    Ok(shown) => {
                        self.shown = Some(*shown);
                        // The status that follows says the code waits; ask for it once.
                        self.connect.asked = false;
                        applied.calls = self.reload_basic();
                    }
                    Err(message) => {
                        self.shown = None;
                        applied.notice = Some(if message.trim().is_empty() {
                            "Could not get a code.".into()
                        } else {
                            message
                        });
                    }
                }
            }
            SettingsResult::PairCancelled(result) => {
                self.pair_busy = false;
                match result {
                    Ok(status) => {
                        self.set_connect(*status, None);
                        self.shown = None;
                    }
                    Err(message) => {
                        applied.notice = Some(if message.trim().is_empty() {
                            "Could not take the code back.".into()
                        } else {
                            message
                        });
                    }
                }
            }
            SettingsResult::Tools(result) => {
                self.tools.done(result, "the agent tools");
                self.index_in_range();
                applied.calls = self.unchecked_present();
            }
            SettingsResult::Update(call, result) => {
                // A read that answers while a change is going must not free that change's
                // controls early.
                if call != UpdateCall::Load {
                    self.update_busy = false;
                }
                let own_overlay = matches!(
                    self.overlay,
                    Some(Overlay::Confirm(Confirm {
                        kind: ConfirmKind::Update { .. },
                        ..
                    }))
                );
                match result {
                    Ok(status) => {
                        if own_overlay && call == UpdateCall::Apply {
                            self.close_overlay();
                        }
                        self.note_update_status(&status);
                    }
                    Err(message) => {
                        let message = if message.trim().is_empty() {
                            "That did not work. Nothing was changed.".to_owned()
                        } else {
                            message
                        };
                        self.updates.loading = false;
                        if own_overlay && call == UpdateCall::Apply {
                            self.fail_overlay(&message);
                        } else {
                            if self.updates.data.is_none() {
                                self.updates.error = Some(message.clone());
                            }
                            applied.notice = Some(message);
                        }
                    }
                }
            }
            SettingsResult::OpenRouter(asked, result) => {
                if asked != OpenRouterAsked::Load {
                    self.openrouter_busy = false;
                }
                match (asked, result) {
                    (_, Ok(status)) => {
                        if matches!(asked, OpenRouterAsked::SetKey | OpenRouterAsked::Remove) {
                            self.close_overlay();
                        }
                        applied.notice = match asked {
                            OpenRouterAsked::SetKey => {
                                Some("Key saved. OpenRouter accepted it.".into())
                            }
                            OpenRouterAsked::Remove => Some("OpenRouter key removed.".into()),
                            OpenRouterAsked::Test => Some(
                                status
                                    .error
                                    .clone()
                                    .unwrap_or_else(|| "OpenRouter accepted the key.".into()),
                            ),
                            OpenRouterAsked::Load => None,
                        };
                        self.note_openrouter_status(&status);
                    }
                    (OpenRouterAsked::Load, Err(message)) => {
                        self.openrouter
                            .done(Err(message), "the OpenRouter key's state");
                    }
                    (OpenRouterAsked::SetKey, Err(message)) => {
                        self.fail_overlay_with_secrets(&message)
                    }
                    (OpenRouterAsked::Remove, Err(message)) => self.fail_overlay(&message),
                    (OpenRouterAsked::Test, Err(message)) => {
                        applied.notice = Some(if message.trim().is_empty() {
                            "That did not work.".into()
                        } else {
                            message
                        });
                    }
                }
            }
            SettingsResult::Composio(asked, result) => {
                if asked != ComposioAsked::Load {
                    self.composio_busy = false;
                }
                match (asked, result) {
                    (_, Ok(answer)) => {
                        if !matches!(asked, ComposioAsked::Load | ComposioAsked::Test) {
                            self.close_overlay();
                        }
                        applied.notice = match asked {
                            ComposioAsked::SetKey => {
                                Some("Key saved and verified with Composio.".into())
                            }
                            ComposioAsked::Remove => Some("Composio key removed.".into()),
                            ComposioAsked::Test if answer.test_ok == Some(true) => {
                                Some("Key is working.".into())
                            }
                            ComposioAsked::Test => {
                                Some(
                                    answer.status.error.clone().unwrap_or_else(|| {
                                        "Composio rejected the saved key.".into()
                                    }),
                                )
                            }
                            ComposioAsked::Load | ComposioAsked::SetTriggers(_) => None,
                            ComposioAsked::CliLoad => None,
                            ComposioAsked::CliLogin => Some("Waiting for you to sign in…".into()),
                            ComposioAsked::CliLogout => Some("Signed out of Composio.".into()),
                            ComposioAsked::CliInstall => Some("Installing Composio's CLI.".into()),
                        };
                        if let Some(cli) = &answer.cli {
                            self.composio_cli = Some((**cli).clone());
                        }
                        self.note_composio_status(&answer.status);
                    }
                    (ComposioAsked::Load, Err(message)) => {
                        self.composio.done(Err(message), "the Composio key's state");
                    }
                    (ComposioAsked::SetKey, Err(message)) => self.fail_overlay_with_secrets(
                        &or_words(message, "Could not save the Composio API key."),
                    ),
                    (ComposioAsked::Remove, Err(message)) => {
                        self.fail_overlay(&or_words(message, "Could not remove the Composio key."))
                    }
                    (ComposioAsked::SetTriggers(false), Err(message)) => {
                        self.fail_overlay(&or_words(message, "Could not turn off triggers."))
                    }
                    (ComposioAsked::SetTriggers(true), Err(message)) => {
                        applied.notice = Some(or_words(message, "Could not turn on triggers."));
                    }
                    (
                        ComposioAsked::CliLoad
                        | ComposioAsked::CliLogin
                        | ComposioAsked::CliLogout
                        | ComposioAsked::CliInstall,
                        Err(message),
                    ) => {
                        applied.notice = Some(message);
                    }
                    (ComposioAsked::Test, Err(message)) => {
                        applied.notice =
                            Some(or_words(message, "Could not test the Composio key."));
                    }
                }
            }
            SettingsResult::Tool {
                harness,
                action,
                result,
            } => {
                if self.busy_tool == Some(harness) {
                    self.busy_tool = None;
                }
                match result {
                    Ok(answer) => {
                        let (info, notice) = *answer;
                        if let Some(list) = self.tools.data.as_mut()
                            && let Some(row) = list.iter_mut().find(|t| t.harness == harness)
                        {
                            *row = info;
                        }
                        if matches!(action, ToolAction::Install | ToolAction::Disconnect) {
                            self.close_overlay();
                        }
                        applied.notice = notice;
                        applied.agents_changed = !matches!(action, ToolAction::Check);
                    }
                    Err(message) => {
                        if self.overlay.is_some() {
                            self.fail_overlay(&message);
                        } else {
                            applied.notice = Some(if message.trim().is_empty() {
                                "That did not work.".into()
                            } else {
                                message
                            });
                        }
                    }
                }
            }
            SettingsResult::Models { harness, result } => {
                if self.busy_tool == Some(harness) {
                    self.busy_tool = None;
                }
                match result {
                    Ok(catalogs) => {
                        let problem = catalogs
                            .iter()
                            .find(|c| c.harness == harness)
                            .and_then(|c| c.problem.clone());
                        applied.notice =
                            Some(problem.unwrap_or_else(|| "Models refreshed.".into()));
                    }
                    Err(message) => {
                        applied.notice = Some(if message.trim().is_empty() {
                            "Could not refresh models.".into()
                        } else {
                            message
                        });
                    }
                }
            }
            SettingsResult::ExportCompany { dry_run, result } => {
                if dry_run {
                    self.export_preview
                        .done(result.map(|boxed| *boxed), "the bundle preview");
                } else {
                    self.export_busy = false;
                    match result {
                        Ok(out) => {
                            let saved = out.written_path.clone();
                            self.export_last_path = saved.clone();
                            self.close_overlay();
                            applied.notice = Some(match saved {
                                Some(p) => format!("Exported company bundle to {p}."),
                                None => "Exported company bundle.".into(),
                            });
                        }
                        Err(message) => {
                            let msg = if message.trim().is_empty() {
                                "Export failed.".into()
                            } else {
                                message
                            };
                            if self.overlay.is_some() {
                                self.fail_overlay(&msg);
                            } else {
                                applied.notice = Some(msg);
                            }
                        }
                    }
                }
            }
            SettingsResult::ChatStatus(result) => match result {
                Ok(status) => self.note_chat_status(&status),
                Err(message) => self.chat.done(Err(message), "the chat bridge status"),
            },
            SettingsResult::ChatUpdated { notice, result } => {
                self.chat_busy = false;
                match result {
                    Ok(status) => {
                        self.close_overlay();
                        self.note_chat_status(&status);
                        applied.notice = Some(notice.into());
                    }
                    Err(message) => {
                        let msg = or_words(message, "Could not update the chat bridge.");
                        if self.overlay.is_some() {
                            self.fail_overlay(&msg);
                        } else {
                            applied.notice = Some(msg);
                        }
                    }
                }
            }
            SettingsResult::ChatPairStarted { platform, result } => {
                self.chat_busy = false;
                match result {
                    Ok(pair) => {
                        self.chat_pair_code = Some((platform, pair));
                        applied.notice = Some("Send /pair with this code in a private DM.".into());
                    }
                    Err(message) => {
                        applied.notice = Some(or_words(message, "Could not start chat pairing."));
                    }
                }
            }
            SettingsResult::ChatTested(result) => {
                self.chat_busy = false;
                match result {
                    Ok(message) => applied.notice = Some(message),
                    Err(message) => {
                        applied.notice = Some(or_words(message, "Could not send test message."));
                    }
                }
            }
        }
        applied
    }

    pub fn apply_computers(&mut self, result: &ComputersResult) -> Option<String> {
        match result {
            ComputersResult::Listed(Err(message)) => {
                self.remotes_error = Some(message.clone());
                None
            }
            ComputersResult::Listed(Ok(_)) => {
                self.remotes_error = None;
                None
            }
            ComputersResult::Added(Ok(remote)) => {
                self.close_overlay();
                Some(format!("Added {}.", crate::memory_ui::clean(&remote.name)))
            }
            ComputersResult::Renamed(Ok(remote)) => {
                self.close_overlay();
                Some(format!(
                    "Renamed to {}.",
                    crate::memory_ui::clean(&remote.name)
                ))
            }
            ComputersResult::Removed { result: Ok(()), .. } => {
                self.close_overlay();
                Some("Computer removed.".into())
            }
            ComputersResult::Added(Err(message)) => {
                self.fail_overlay_with_secrets(message);
                None
            }
            ComputersResult::Renamed(Err(message))
            | ComputersResult::Removed {
                result: Err(message),
                ..
            } => {
                self.fail_overlay(message);
                None
            }
        }
    }

    fn close_overlay(&mut self) {
        if let Some(Overlay::Form(form)) = self.overlay.as_mut() {
            form.wipe();
        }
        self.overlay = None;
    }

    fn fail_overlay(&mut self, message: &str) {
        match self.overlay.as_mut() {
            Some(Overlay::Confirm(confirm)) => confirm.fail(message),
            Some(Overlay::Form(form)) => form.fail(message, false),
            Some(Overlay::NotesPopup(_)) | None => {}
        }
    }

    fn fail_overlay_with_secrets(&mut self, message: &str) {
        if let Some(Overlay::Form(form)) = self.overlay.as_mut() {
            form.wipe();
            form.fail(message, true);
        } else {
            self.fail_overlay(message);
        }
    }

    fn index_in_range(&mut self) {
        let len = match self.section {
            Section::Device => self.devices.data.as_ref().map_or(0, Vec::len),
            Section::Access => self
                .connect
                .data
                .as_ref()
                .map_or(0, |d| d.status.devices.len()),
            Section::Tools => self.tools.data.as_ref().map_or(0, Vec::len),
            _ => return,
        };
        crate::keys::clamp_index(&mut self.index, len);
    }

    // ---- Keys --------------------------------------------------------------------

    pub fn on_key(&mut self, key: KeyEvent, view: &SettingsView<'_>) -> Option<SettingsEffect> {
        if self.overlay.is_some() {
            return Some(self.overlay_key(key, view));
        }
        if let Some(latched) = self.latch {
            // Enter and Space are one press of the same kind: a held one is swallowed whichever
            // of the two comes next.
            let pressing = |code: KeyCode| matches!(code, KeyCode::Enter | KeyCode::Char(' '));
            if latched == key.code || (pressing(latched) && pressing(key.code)) {
                return Some(SettingsEffect::Handled);
            }
            self.latch = None;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return None;
        }
        // `r` reads what the open section shows again (and is how a failed load is retried),
        // except on a connected tool at API level 32+ where `r` refreshes its discovered models.
        if key.code == KeyCode::Char('r') {
            if self.section == Section::Tools
                && let Some(effect) = self.tools_key(key, view)
            {
                return Some(effect);
            }
            self.latch = Some(key.code);
            if self.section == Section::Computers {
                return Some(SettingsEffect::Computers(vec![ComputersCall::List]));
            }
            let calls = self.reload_calls(view);
            return Some(if calls.is_empty() {
                SettingsEffect::Handled
            } else {
                SettingsEffect::Calls(calls)
            });
        }
        // Moving inside a screen never leaves it by a global key.
        match (self.section, key.code) {
            (Section::Overview, _) => self.overview_key(key, view),
            (_, KeyCode::Esc | KeyCode::Backspace) => {
                let calls = self.go(Section::Overview, view);
                Some(if calls.is_empty() {
                    SettingsEffect::Handled
                } else {
                    SettingsEffect::Calls(calls)
                })
            }
            (Section::Device, _) => self.device_key(key, view),
            (Section::Access, _) => self.access_key(key, view),
            (Section::Pair, _) => self.pair_key(key, view),
            (Section::Computers, _) => self.computers_key(key, view),
            (Section::Tools, _) => self.tools_key(key, view),
            (Section::Updates, _) => self.updates_key(key, view),
            (Section::OpenRouter, _) => self.openrouter_key(key, view),
            (Section::Composio, _) => self.composio_key(key, view),
            (Section::Export, _) => self.export_key(key, view),
            (Section::ChatBridge, _) => self.chat_key(key, view),
        }
    }

    fn walk(&mut self, key: KeyCode, len: usize) -> bool {
        match key {
            KeyCode::Char('j') | KeyCode::Down => {
                self.index = (self.index + 1).min(len.saturating_sub(1));
                true
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.index = self.index.saturating_sub(1);
                true
            }
            _ => false,
        }
    }

    fn overview_key(&mut self, key: KeyEvent, view: &SettingsView<'_>) -> Option<SettingsEffect> {
        let rows = overview_rows(view);
        if self.walk(key.code, rows.len()) {
            return Some(SettingsEffect::Handled);
        }
        let target = match key.code {
            KeyCode::Enter => rows.get(self.index).map(|(section, _)| *section),
            KeyCode::Char(ch) => rows.iter().find(|(_, k)| *k == ch).map(|(s, _)| *s),
            _ => None,
        }?;
        if target == Section::Pair && view.remote {
            return Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()));
        }
        self.latch = matches!(key.code, KeyCode::Enter).then_some(KeyCode::Enter);
        let calls = self.go(target, view);
        Some(if calls.is_empty() {
            SettingsEffect::Handled
        } else {
            SettingsEffect::Calls(calls)
        })
    }

    fn device_key(&mut self, key: KeyEvent, view: &SettingsView<'_>) -> Option<SettingsEffect> {
        let devices = self.devices.data.clone().unwrap_or_default();
        if self.walk(key.code, devices.len()) {
            return Some(SettingsEffect::Handled);
        }
        if key.code != KeyCode::Char('x') {
            return None;
        }
        let device = devices.get(self.index)?;
        let own = !view.remote && view.own_device_id == Some(&device.id);
        let mut body = format!(
            "This removes {} from this computer's paired devices. It has to be paired again to come back.",
            crate::memory_ui::clean(&device.name)
        );
        if device.connect_device_id.is_some() {
            body.push_str(" Revoking also refuses this device on the computer, so it cannot come straight back with a new pass. Only Allow, in Remote access, lets it in again.");
        }
        if own {
            body.push_str(" This is the device you are using: revoking it ends this session, and the terminal pairs again on its own with a new device.");
        }
        self.overlay = Some(Overlay::Confirm(Confirm::new(
            ConfirmKind::Revoke {
                device_id: device.id.clone(),
                own,
            },
            "Revoke device?",
            body,
            "Confirm revoke",
            "Revoking…",
        )));
        Some(SettingsEffect::Handled)
    }

    fn access_key(&mut self, key: KeyEvent, view: &SettingsView<'_>) -> Option<SettingsEffect> {
        let devices = self
            .connect
            .data
            .as_ref()
            .map(|d| d.status.devices.clone())
            .unwrap_or_default();
        if self.walk(key.code, devices.len()) {
            return Some(SettingsEffect::Handled);
        }
        let device = devices.get(self.index)?;
        let own = view.own_connect_device_id == Some(device.connect_device_id.as_str());
        match key.code {
            KeyCode::Char('f') if device.refused => {
                self.latch = Some(key.code);
                Some(SettingsEffect::Calls(vec![SettingsCall::SetAllowed {
                    connect_device_id: device.connect_device_id.clone(),
                    allowed: true,
                }]))
            }
            KeyCode::Char('f') if own => {
                self.overlay = Some(Overlay::Confirm(Confirm::new(
                    ConfirmKind::Refuse {
                        connect_device_id: device.connect_device_id.clone(),
                    },
                    "Refuse your own device?",
                    "This is the device you are using. Refusing it ends your session on this computer, and only Allow, from another device or with zerohead connect allow on the computer, lets it back in.",
                    "Refuse and end my session",
                    "Refusing…",
                )));
                Some(SettingsEffect::Handled)
            }
            KeyCode::Char('f') => {
                self.latch = Some(key.code);
                Some(SettingsEffect::Calls(vec![SettingsCall::SetAllowed {
                    connect_device_id: device.connect_device_id.clone(),
                    allowed: false,
                }]))
            }
            KeyCode::Char('x') => {
                if view.api_level < PAIR_API_LEVEL {
                    return Some(SettingsEffect::Notice(
                        "This computer runs a version of zerohead that cannot remove a device. Update it.".into(),
                    ));
                }
                let mut body = String::new();
                if own {
                    body.push_str(
                        "This is the device you are using: removing it ends your session. ",
                    );
                }
                body.push_str("Removing keeps this device out and, if it was paired with a code, deletes it at the service. To use it again it has to be paired again.");
                self.overlay = Some(Overlay::Confirm(Confirm::new(
                    ConfirmKind::RemoveConnect {
                        connect_device_id: device.connect_device_id.clone(),
                        own,
                    },
                    "Remove this device?",
                    body,
                    "Remove for good",
                    "Removing…",
                )));
                Some(SettingsEffect::Handled)
            }
            _ => None,
        }
    }

    fn pair_key(&mut self, key: KeyEvent, view: &SettingsView<'_>) -> Option<SettingsEffect> {
        if view.remote {
            return Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()));
        }
        let linked = self.connect.data.as_ref().is_some_and(|d| d.status.linked);
        match key.code {
            KeyCode::Char('l') if self.connect.data.is_some() && !linked => {
                if view.api_level < PAIR_API_LEVEL {
                    return Some(SettingsEffect::Handled);
                }
                self.overlay = Some(Overlay::Form(Box::new(account_form(
                    view.api_level >= MARKETING_API_LEVEL,
                ))));
                Some(SettingsEffect::Handled)
            }
            KeyCode::Char('g') if linked && view.api_level >= PAIR_API_LEVEL => {
                if self.pair_busy {
                    return Some(SettingsEffect::Handled);
                }
                self.pair_busy = true;
                self.latch = Some(key.code);
                self.shown = None;
                Some(SettingsEffect::Calls(vec![SettingsCall::PairStart]))
            }
            KeyCode::Char('x') | KeyCode::Char('d')
                if linked
                    && self
                        .connect
                        .data
                        .as_ref()
                        .is_some_and(|d| d.status.pairing.is_some()) =>
            {
                if self.pair_busy {
                    return Some(SettingsEffect::Handled);
                }
                self.pair_busy = true;
                self.latch = Some(key.code);
                // The code goes from the screen as the call goes out.
                self.shown = None;
                Some(SettingsEffect::Calls(vec![SettingsCall::PairCancel]))
            }
            _ => None,
        }
    }

    fn computers_key(&mut self, key: KeyEvent, view: &SettingsView<'_>) -> Option<SettingsEffect> {
        // Row 0 is this computer, then the remembered ones.
        let len = view.remotes.len() + 1;
        if self.walk(key.code, len) {
            return Some(SettingsEffect::Handled);
        }
        let remote = self.index.checked_sub(1).and_then(|i| view.remotes.get(i));
        match key.code {
            KeyCode::Char('n') => {
                self.overlay = Some(Overlay::Form(Box::new(add_form())));
                Some(SettingsEffect::Handled)
            }
            KeyCode::Enter => {
                self.latch = Some(KeyCode::Enter);
                let target = remote.map(|r| r.id.clone());
                if target.as_ref() == view.active_remote {
                    return Some(SettingsEffect::Notice(
                        "That computer is already on show.".into(),
                    ));
                }
                Some(SettingsEffect::Switch(target))
            }
            KeyCode::Char('e') => {
                let remote = remote?;
                self.overlay = Some(Overlay::Form(Box::new(rename_form(
                    self.index - 1,
                    &remote.name,
                ))));
                Some(SettingsEffect::Handled)
            }
            KeyCode::Char('x') => {
                let remote = remote?;
                self.overlay = Some(Overlay::Confirm(Confirm::new(
                    ConfirmKind::RemoveComputer {
                        remote_id: remote.id.clone(),
                    },
                    "Remove this computer?",
                    format!(
                        "This removes {} from this computer and disconnects it. To reach it again, add it with a new pairing code.",
                        crate::memory_ui::clean(&remote.name)
                    ),
                    "Confirm remove",
                    "Removing…",
                )));
                Some(SettingsEffect::Handled)
            }
            _ => None,
        }
    }

    /// `c` Check now, `u` Update now (behind a confirmation), `o` / `n` / `a` the mode. Enter and
    /// Space do nothing here, so a held key can never change anything. A remembered computer
    /// shows the state only (`plan/10` §6, remote devices).
    fn updates_key(&mut self, key: KeyEvent, view: &SettingsView<'_>) -> Option<SettingsEffect> {
        let KeyCode::Char(ch @ ('c' | 'u' | 'o' | 'n' | 'a' | 'w')) = key.code else {
            return None;
        };
        let status = self.updates.data.clone()?;
        if ch == 'w' {
            let Some((title, notes)) = crate::updates::settings_whats_new(&status, view.api_level)
            else {
                return Some(SettingsEffect::Notice(
                    "No release notes are available.".into(),
                ));
            };
            self.overlay = Some(Overlay::NotesPopup(
                crate::updates::NotesPopup::from_entries(title, notes),
            ));
            return Some(SettingsEffect::Handled);
        }
        if view.remote {
            return Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()));
        }
        if self.update_busy || crate::updates::in_progress(&status) {
            if matches!(ch, 'o' | 'n' | 'a') && crate::updates::in_progress(&status) {
                // Nothing is sent: the mode waits for the update to end.
                return Some(SettingsEffect::Notice(
                    "The mode can be changed when the update is done.".into(),
                ));
            }
            return Some(SettingsEffect::Handled);
        }
        let call = match ch {
            'c' => UpdateCall::Check,
            'u' => {
                let Some(version) = status.available.clone() else {
                    return Some(SettingsEffect::Notice(
                        "No new version is waiting. Check now looks for one.".into(),
                    ));
                };
                if !status.can_update {
                    return Some(SettingsEffect::Notice(
                        status
                            .why_not
                            .clone()
                            .unwrap_or_else(|| "This zerohead cannot update itself here.".into()),
                    ));
                }
                let mut body = format!(
                    "zerohead downloads {version} and checks it, holds new runs until the runs going end (none is cut short), then restarts. If {version} does not start, zerohead goes back to {}.",
                    crate::memory_ui::clean(&status.running)
                );
                if view.api_level >= crate::updates::UPDATE_NOTES_API_LEVEL
                    && let Some(notes) = status.available_notes.as_deref()
                    && let Some(preview) = crate::updates::confirm_notes_preview(notes, 6)
                {
                    body.push_str("\n\nWhat's new:\n");
                    body.push_str(&preview);
                }
                self.overlay = Some(Overlay::Confirm(Confirm::new(
                    ConfirmKind::Update {
                        version: version.clone(),
                    },
                    format!("Update zerohead to {version}?"),
                    body,
                    "Update now",
                    "Updating…",
                )));
                return Some(SettingsEffect::Handled);
            }
            'o' | 'n' | 'a' => {
                let mode = match ch {
                    'o' => UpdateMode::Off,
                    'n' => UpdateMode::Notify,
                    _ => UpdateMode::Auto,
                };
                if status.mode == mode {
                    return Some(SettingsEffect::Handled);
                }
                UpdateCall::SetMode(mode)
            }
            _ => return None,
        };
        self.update_busy = true;
        self.latch = Some(key.code);
        Some(SettingsEffect::Calls(vec![SettingsCall::Update(call)]))
    }

    /// `s` Set or Replace key (a form with a masked field), `t` Test key, `x` Remove key (behind a
    /// question that starts on Go back). Enter and Space do nothing here. A remembered computer
    /// shows the state only: the key is set on the computer itself.
    fn openrouter_key(&mut self, key: KeyEvent, view: &SettingsView<'_>) -> Option<SettingsEffect> {
        let KeyCode::Char(ch @ ('s' | 't' | 'x')) = key.code else {
            return None;
        };
        if view.remote {
            return Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()));
        }
        let set = self.openrouter.data.as_ref()?.key.set;
        if self.openrouter_busy {
            return Some(SettingsEffect::Handled);
        }
        match ch {
            's' => {
                self.overlay = Some(Overlay::Form(Box::new(openrouter_form(set))));
                Some(SettingsEffect::Handled)
            }
            't' if set => {
                self.openrouter_busy = true;
                self.latch = Some(key.code);
                Some(SettingsEffect::Calls(vec![SettingsCall::OpenRouter(
                    OpenRouterCall::Test,
                )]))
            }
            'x' if set => {
                self.overlay = Some(Overlay::Confirm(Confirm::new(
                    ConfirmKind::RemoveOpenRouterKey,
                    REMOVE_TITLE,
                    REMOVE_BODY,
                    "Remove key",
                    "Removing…",
                )));
                Some(SettingsEffect::Handled)
            }
            _ => Some(SettingsEffect::Notice(
                "No OpenRouter key is set. Press s to add one.".into(),
            )),
        }
    }

    /// `s` Set or Replace key, `t` Test key, `x` Remove key (behind a question), and from API
    /// level 12 `g` turns triggers on, or off behind a question (`ComposioCard.tsx`). Enter and
    /// Space do nothing here. A remembered computer shows the state only.
    fn composio_key(&mut self, key: KeyEvent, view: &SettingsView<'_>) -> Option<SettingsEffect> {
        let KeyCode::Char(ch @ ('s' | 't' | 'x' | 'g' | 'l' | 'o' | 'i')) = key.code else {
            return None;
        };
        if view.remote {
            return Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()));
        }
        let status = self.composio.data.clone()?;
        let set = status.key.set;
        if self.composio_busy {
            return Some(SettingsEffect::Handled);
        }
        if view.api_level >= crate::composio::COMPOSIO_CLI_API_LEVEL {
            if ch == 'l' {
                self.composio_busy = true;
                self.latch = Some(key.code);
                return Some(SettingsEffect::Calls(vec![SettingsCall::Composio(
                    ComposioCall::CliLogin,
                )]));
            }
            if ch == 'o' {
                self.composio_busy = true;
                self.latch = Some(key.code);
                return Some(SettingsEffect::Calls(vec![SettingsCall::Composio(
                    ComposioCall::CliLogout,
                )]));
            }
            if ch == 'i' {
                let Some(command) = self
                    .composio_cli
                    .as_ref()
                    .and_then(|cli| cli.install.command.clone())
                else {
                    return Some(SettingsEffect::Notice(
                        "Composio's CLI has no install command on this computer.".into(),
                    ));
                };
                self.composio_busy = true;
                self.latch = Some(key.code);
                return Some(SettingsEffect::Calls(vec![SettingsCall::Composio(
                    ComposioCall::CliInstall(command),
                )]));
            }
        }
        match ch {
            'l' | 'o' | 'i' => None,
            's' => {
                self.overlay = Some(Overlay::Form(Box::new(composio_form(set))));
                Some(SettingsEffect::Handled)
            }
            't' if set => {
                self.composio_busy = true;
                self.latch = Some(key.code);
                Some(SettingsEffect::Calls(vec![SettingsCall::Composio(
                    ComposioCall::Test,
                )]))
            }
            'x' if set => {
                self.overlay = Some(Overlay::Confirm(Confirm::new(
                    ConfirmKind::RemoveComposioKey,
                    crate::composio::REMOVE_TITLE,
                    crate::composio::REMOVE_BODY,
                    "Confirm remove",
                    "Removing…",
                )));
                Some(SettingsEffect::Handled)
            }
            'g' if set && view.api_level >= TRIGGERS_API_LEVEL => {
                let triggers = &status.triggers;
                if triggers.on {
                    self.overlay = Some(Overlay::Confirm(Confirm::new(
                        ConfirmKind::TriggersOff,
                        crate::composio::OFF_TITLE,
                        crate::composio::OFF_BODY,
                        "Turn them off",
                        "Turning off…",
                    )));
                    Some(SettingsEffect::Handled)
                } else if triggers.linked {
                    self.composio_busy = true;
                    self.latch = Some(key.code);
                    Some(SettingsEffect::Calls(vec![SettingsCall::Composio(
                        ComposioCall::SetTriggers(true),
                    )]))
                } else {
                    Some(SettingsEffect::Notice(
                        crate::composio::triggers_words(triggers).into(),
                    ))
                }
            }
            'g' => Some(SettingsEffect::Handled),
            _ => Some(SettingsEffect::Notice(
                "No Composio key is set. Press s to add one.".into(),
            )),
        }
    }

    fn export_key(&mut self, key: KeyEvent, view: &SettingsView<'_>) -> Option<SettingsEffect> {
        let KeyCode::Char(ch) = key.code else {
            return None;
        };
        match ch {
            's' => {
                self.export_strict = !self.export_strict;
                Some(SettingsEffect::Notice(if self.export_strict {
                    "Strict mode on: export stops if anything looks like a secret.".into()
                } else {
                    "Strict mode off: export warns if anything looks like a secret.".into()
                }))
            }
            'e' => {
                if view.remote {
                    return Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()));
                }
                if self.export_company.is_none() {
                    return Some(SettingsEffect::Notice("Pick a company first.".into()));
                }
                let default_path = default_export_path(
                    self.export_company.as_ref().map(|(_, name)| name.as_str()),
                );
                self.overlay = Some(Overlay::Form(Box::new(export_form(&default_path))));
                Some(SettingsEffect::Handled)
            }
            _ => None,
        }
    }

    fn chat_key(&mut self, key: KeyEvent, view: &SettingsView<'_>) -> Option<SettingsEffect> {
        let len = self.chat.data.as_ref().map_or(0, |s| s.channels.len());
        if self.walk(key.code, len) {
            return Some(SettingsEffect::Handled);
        }
        let KeyCode::Char(ch) = key.code else {
            return None;
        };
        if self.chat_busy {
            return Some(SettingsEffect::Handled);
        }
        let channel = self
            .chat
            .data
            .as_ref()
            .and_then(|s| s.channels.get(self.index))?
            .clone();
        match ch {
            'e' => {
                if !channel.token_set {
                    return Some(SettingsEffect::Notice(
                        "Configure credentials on the computer first (web Settings or `zerohead chat`)."
                            .into(),
                    ));
                }
                let next_enabled = !channel.config.enabled;
                if view.remote && next_enabled {
                    return Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()));
                }
                let mut config = channel.config;
                config.enabled = next_enabled;
                self.chat_busy = true;
                self.latch = Some(key.code);
                Some(SettingsEffect::Calls(vec![SettingsCall::ChatSetOptions(
                    ChatSetOptionsParams {
                        platform: channel.platform,
                        config,
                    },
                )]))
            }
            't' => {
                if view.remote {
                    return Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()));
                }
                let mut config = channel.config;
                config.titles_only = !config.titles_only;
                self.chat_busy = true;
                self.latch = Some(key.code);
                Some(SettingsEffect::Calls(vec![SettingsCall::ChatSetOptions(
                    ChatSetOptionsParams {
                        platform: channel.platform,
                        config,
                    },
                )]))
            }
            'c' if view.api_level >= CHAT_VOICE_NOTES_API_LEVEL => {
                if view.remote {
                    return Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()));
                }
                let mut config = channel.config;
                config.voice_confirm_first = !config.voice_confirm_first;
                self.chat_busy = true;
                self.latch = Some(key.code);
                Some(SettingsEffect::Calls(vec![SettingsCall::ChatSetOptions(
                    ChatSetOptionsParams {
                        platform: channel.platform,
                        config,
                    },
                )]))
            }
            'v' if view.api_level >= CHAT_VOICE_NOTES_API_LEVEL => {
                if view.remote {
                    return Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()));
                }
                let mut config = channel.config;
                config.voice_target = match config.voice_target {
                    ChatVoiceTarget::Task => ChatVoiceTarget::Note,
                    ChatVoiceTarget::Note => ChatVoiceTarget::NoteAndTask,
                    ChatVoiceTarget::NoteAndTask => ChatVoiceTarget::Task,
                };
                self.chat_busy = true;
                self.latch = Some(key.code);
                Some(SettingsEffect::Calls(vec![SettingsCall::ChatSetOptions(
                    ChatSetOptionsParams {
                        platform: channel.platform,
                        config,
                    },
                )]))
            }
            'p' => {
                if view.remote {
                    return Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()));
                }
                if !channel.token_set {
                    return Some(SettingsEffect::Notice(
                        "Save credentials for this channel first (web Settings or `zerohead chat`)."
                            .into(),
                    ));
                }
                self.chat_busy = true;
                self.latch = Some(key.code);
                Some(SettingsEffect::Calls(vec![SettingsCall::ChatPairStart(
                    channel.platform,
                )]))
            }
            'u' => {
                if !channel.paired {
                    return Some(SettingsEffect::Notice("This channel is not paired.".into()));
                }
                let label = channel
                    .paired_label
                    .as_deref()
                    .unwrap_or("the paired account");
                self.overlay = Some(Overlay::Confirm(Confirm::new(
                    ConfirmKind::UnpairChat {
                        platform: channel.platform,
                    },
                    format!("Unpair {}?", channel.platform.display_name()),
                    format!(
                        "Disconnect {} from {}. Credentials stay saved until you remove them.",
                        label,
                        channel.platform.display_name()
                    ),
                    "Unpair",
                    "Unpairing…",
                )));
                Some(SettingsEffect::Handled)
            }
            'm' => {
                if view.remote {
                    return Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()));
                }
                if !channel.paired {
                    return Some(SettingsEffect::Notice("Pair this channel first.".into()));
                }
                self.chat_busy = true;
                self.latch = Some(key.code);
                Some(SettingsEffect::Calls(vec![SettingsCall::ChatTest(
                    channel.platform,
                )]))
            }
            _ => None,
        }
    }

    fn tools_key(&mut self, key: KeyEvent, view: &SettingsView<'_>) -> Option<SettingsEffect> {
        let len = self.tools.data.as_ref().map_or(0, Vec::len);
        if self.walk(key.code, len) {
            return Some(SettingsEffect::Handled);
        }
        let tool = self.selected_tool()?.clone();
        let busy = self.busy_tool.is_some();
        let present = tool.state != HarnessState::NotInstalled;
        let running = tool
            .install
            .run
            .as_ref()
            .is_some_and(|r| r.state == zerohead_core::harness::InstallState::Running);
        match key.code {
            KeyCode::Char('c') if present => {
                if busy {
                    return Some(SettingsEffect::Handled);
                }
                self.busy_tool = Some(tool.harness);
                self.latch = Some(key.code);
                Some(SettingsEffect::Calls(vec![SettingsCall::CheckTool {
                    harness: tool.harness,
                }]))
            }
            KeyCode::Char('r')
                if tool.state == HarnessState::Connected
                    && view.api_level >= crate::models::MODEL_CATALOG_API_LEVEL =>
            {
                if busy {
                    return Some(SettingsEffect::Handled);
                }
                self.busy_tool = Some(tool.harness);
                self.latch = Some(key.code);
                Some(SettingsEffect::Calls(vec![SettingsCall::RefreshModels {
                    harness: tool.harness,
                }]))
            }
            KeyCode::Char('o') if present && tool.state != HarnessState::Connected => {
                if busy {
                    return Some(SettingsEffect::Handled);
                }
                self.busy_tool = Some(tool.harness);
                self.latch = Some(key.code);
                Some(SettingsEffect::Calls(vec![SettingsCall::ConnectTool {
                    harness: tool.harness,
                    path: None,
                }]))
            }
            KeyCode::Char('i') if !present && tool.install.supported && !running => {
                self.overlay = Some(Overlay::Confirm(Confirm::new(
                    ConfirmKind::Install {
                        harness: tool.harness,
                        command: tool.install.command.clone(),
                    },
                    format!("Install {}?", crate::memory_ui::clean(&tool.label)),
                    format!(
                        "This runs the vendor's script on this computer, for you only, without sudo. zerohead does not check it.\n\n{}",
                        crate::memory_ui::clean(&tool.install.command)
                    ),
                    "Run the installer",
                    "Installing…",
                )));
                Some(SettingsEffect::Handled)
            }
            KeyCode::Char('d') if tool.state == HarnessState::Connected => {
                self.overlay = Some(Overlay::Confirm(Confirm::new(
                    ConfirmKind::Disconnect {
                        harness: tool.harness,
                    },
                    format!("Disconnect {}?", crate::memory_ui::clean(&tool.label)),
                    format!(
                        "Agents that use {} will start no new run until you connect it again. A run that is going finishes.",
                        crate::memory_ui::clean(&tool.label)
                    ),
                    "Disconnect",
                    "Disconnecting…",
                )));
                Some(SettingsEffect::Handled)
            }
            KeyCode::Char('p') if !present => {
                self.overlay = Some(Overlay::Form(Box::new(path_form(
                    tool.harness,
                    &tool.program,
                ))));
                Some(SettingsEffect::Handled)
            }
            _ => None,
        }
    }

    fn overlay_key(&mut self, key: KeyEvent, view: &SettingsView<'_>) -> SettingsEffect {
        let Some(overlay) = self.overlay.take() else {
            return SettingsEffect::Handled;
        };
        match overlay {
            Overlay::NotesPopup(mut popup) => {
                match popup.key(key) {
                    crate::updates::NotesPopupKey::Close => {
                        self.latch = None;
                    }
                    crate::updates::NotesPopupKey::Stay => {
                        self.overlay = Some(Overlay::NotesPopup(popup));
                    }
                }
                SettingsEffect::Handled
            }
            Overlay::Confirm(mut confirm) => match confirm.key(key) {
                ConfirmKey::Stay => {
                    self.overlay = Some(Overlay::Confirm(confirm));
                    SettingsEffect::Handled
                }
                ConfirmKey::Close => {
                    self.latch = None;
                    SettingsEffect::Handled
                }
                ConfirmKey::Send => {
                    // The press that sent is the held key: when the answer closes this, it must
                    // not reach the screen under it (on Other computers Enter switches).
                    self.latch = Some(key.code);
                    let effect = match &confirm.kind {
                        ConfirmKind::Revoke { device_id, .. } => {
                            SettingsEffect::Calls(vec![SettingsCall::Revoke {
                                device_id: device_id.clone(),
                            }])
                        }
                        ConfirmKind::Refuse { connect_device_id } => {
                            SettingsEffect::Calls(vec![SettingsCall::SetAllowed {
                                connect_device_id: connect_device_id.clone(),
                                allowed: false,
                            }])
                        }
                        ConfirmKind::RemoveConnect {
                            connect_device_id, ..
                        } => SettingsEffect::Calls(vec![SettingsCall::RemoveConnectDevice {
                            connect_device_id: connect_device_id.clone(),
                        }]),
                        ConfirmKind::RemoveComputer { remote_id } => {
                            SettingsEffect::Computers(vec![ComputersCall::Remove {
                                remote_id: remote_id.clone(),
                            }])
                        }
                        ConfirmKind::Install { harness, command } => {
                            self.busy_tool = Some(*harness);
                            SettingsEffect::Calls(vec![SettingsCall::InstallTool {
                                harness: *harness,
                                command: command.clone(),
                            }])
                        }
                        ConfirmKind::Disconnect { harness } => {
                            self.busy_tool = Some(*harness);
                            SettingsEffect::Calls(vec![SettingsCall::DisconnectTool {
                                harness: *harness,
                            }])
                        }
                        ConfirmKind::Update { .. } => {
                            self.update_busy = true;
                            SettingsEffect::Calls(vec![SettingsCall::Update(UpdateCall::Apply)])
                        }
                        ConfirmKind::RemoveOpenRouterKey => {
                            self.openrouter_busy = true;
                            SettingsEffect::Calls(vec![SettingsCall::OpenRouter(
                                OpenRouterCall::Remove,
                            )])
                        }
                        ConfirmKind::RemoveComposioKey => {
                            self.composio_busy = true;
                            SettingsEffect::Calls(vec![SettingsCall::Composio(
                                ComposioCall::Remove,
                            )])
                        }
                        ConfirmKind::TriggersOff => {
                            self.composio_busy = true;
                            SettingsEffect::Calls(vec![SettingsCall::Composio(
                                ComposioCall::SetTriggers(false),
                            )])
                        }
                        ConfirmKind::UnpairChat { platform } => {
                            self.chat_busy = true;
                            SettingsEffect::Calls(vec![SettingsCall::ChatUnpair(*platform)])
                        }
                    };
                    self.overlay = Some(Overlay::Confirm(confirm));
                    effect
                }
            },
            Overlay::Form(form) => self.form_key(*form, key, view),
        }
    }

    fn form_key(
        &mut self,
        mut form: Form<AddKind>,
        key: KeyEvent,
        view: &SettingsView<'_>,
    ) -> SettingsEffect {
        match form.key(key) {
            FormKey::Stay => {
                self.overlay = Some(Overlay::Form(Box::new(form)));
                SettingsEffect::Handled
            }
            FormKey::Close => {
                form.wipe();
                self.latch = None;
                SettingsEffect::Handled
            }
            FormKey::Send => {
                let effect = match form.kind {
                    AddKind::AddComputer => {
                        let code_empty = form
                            .secret_mut(0)
                            .is_none_or(|s| s.reveal().trim().is_empty());
                        if code_empty {
                            form.reject("Type the pairing code the other computer shows.");
                            SettingsEffect::Handled
                        } else {
                            let name = form.fields[1].text_value().trim().to_owned();
                            let raw = form.secret_mut(0).map(Masked::take);
                            match raw {
                                Some(code) => SettingsEffect::Computers(vec![ComputersCall::Add {
                                    code,
                                    name: (!name.is_empty()).then_some(name),
                                }]),
                                None => SettingsEffect::Handled,
                            }
                        }
                    }
                    AddKind::OpenRouterKey => {
                        let empty = form
                            .secret_mut(0)
                            .is_none_or(|s| s.reveal().trim().is_empty());
                        if empty {
                            form.reject("Paste your OpenRouter key.");
                            SettingsEffect::Handled
                        } else {
                            match form.secret_mut(0).map(Masked::take) {
                                Some(key) => {
                                    self.openrouter_busy = true;
                                    // The server trims it; nothing else is done to it here.
                                    SettingsEffect::Calls(vec![SettingsCall::OpenRouter(
                                        OpenRouterCall::SetKey(key),
                                    )])
                                }
                                None => SettingsEffect::Handled,
                            }
                        }
                    }
                    AddKind::ComposioKey => {
                        let empty = form
                            .secret_mut(0)
                            .is_none_or(|s| s.reveal().trim().is_empty());
                        if empty {
                            form.reject("Paste your Composio API key.");
                            SettingsEffect::Handled
                        } else {
                            match form.secret_mut(0).map(Masked::take) {
                                Some(key) => {
                                    self.composio_busy = true;
                                    // The server trims it; nothing else is done to it here.
                                    SettingsEffect::Calls(vec![SettingsCall::Composio(
                                        ComposioCall::SetKey(key),
                                    )])
                                }
                                None => SettingsEffect::Handled,
                            }
                        }
                    }
                    AddKind::Rename(i) => {
                        let name = form.fields[0].text_value().trim().to_owned();
                        match (name.is_empty(), view.remotes.get(i)) {
                            (true, _) => {
                                form.reject("A computer needs a name.");
                                SettingsEffect::Handled
                            }
                            (false, None) => {
                                form.reject("That computer is gone.");
                                SettingsEffect::Handled
                            }
                            (false, Some(remote)) => {
                                SettingsEffect::Computers(vec![ComputersCall::Rename {
                                    remote_id: remote.id.clone(),
                                    name,
                                }])
                            }
                        }
                    }
                    AddKind::Account => {
                        let sign_up =
                            matches!(&form.fields[0].kind, FieldKind::Pick { index: 1, .. });
                        let email = form.fields[1].text_value().trim().to_owned();
                        let name = form.fields[2].text_value().trim().to_owned();
                        // Only a new account can ask, and only Yes asks.
                        let news = sign_up
                            && form.fields.get(4).is_some_and(|field| {
                                matches!(&field.kind, FieldKind::Pick { index: 1, .. })
                            });
                        let empty_password = form.secret_mut(3).is_none_or(|s| s.is_empty());
                        if email.is_empty() || empty_password {
                            form.reject("Type the email and the password.");
                            SettingsEffect::Handled
                        } else if sign_up && name.is_empty() {
                            form.reject("A new account needs your name.");
                            SettingsEffect::Handled
                        } else {
                            match form.secret_mut(3).map(Masked::take) {
                                Some(password) => {
                                    SettingsEffect::Calls(vec![SettingsCall::Account {
                                        mode: if sign_up {
                                            ConnectAccountMode::SignUp
                                        } else {
                                            ConnectAccountMode::SignIn
                                        },
                                        email,
                                        name: sign_up.then_some(name),
                                        password,
                                        news,
                                    }])
                                }
                                None => SettingsEffect::Handled,
                            }
                        }
                    }
                    AddKind::ToolPath(harness) => {
                        let path = form.fields[0].text_value().trim().to_owned();
                        if path.is_empty() {
                            form.reject("Type the full path to the program.");
                            SettingsEffect::Handled
                        } else if self.busy_tool.is_some() {
                            SettingsEffect::Handled
                        } else {
                            self.busy_tool = Some(harness);
                            SettingsEffect::Calls(vec![SettingsCall::ConnectTool {
                                harness,
                                path: Some(path),
                            }])
                        }
                    }
                    AddKind::ExportPath => {
                        let raw = form.fields[0].text_value().trim();
                        if raw.is_empty() {
                            form.reject("Type a path ending in .zerohead.tar.gz or a directory.");
                            SettingsEffect::Handled
                        } else if self.export_busy {
                            SettingsEffect::Handled
                        } else if let Some((company_id, _)) = &self.export_company {
                            let path = resolve_export_path(raw);
                            self.export_busy = true;
                            SettingsEffect::Calls(vec![SettingsCall::ExportCompany(
                                CompaniesExportParams {
                                    company_id: company_id.clone(),
                                    include_handoffs: false,
                                    include_task_templates: false,
                                    strict: self.export_strict,
                                    dry_run: false,
                                    out_path: Some(path),
                                },
                            )])
                        } else {
                            form.reject("Pick a company first.");
                            SettingsEffect::Handled
                        }
                    }
                };
                // As with a confirmation: the press that sent is latched, so a held Enter does
                // nothing once the form has closed. A form that only rejected sent nothing.
                if !matches!(effect, SettingsEffect::Handled) {
                    self.latch = Some(key.code);
                }
                self.overlay = Some(Overlay::Form(Box::new(form)));
                effect
            }
        }
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct SettingsApplied {
    pub notice: Option<String>,
    pub calls: Vec<SettingsCall>,
    pub revoked: Option<DeviceId>,
    /// The harness list changed; the agents' own "not connected" lines should be read again.
    pub agents_changed: bool,
}

/// The `connect.account` request. The password is in this request and nowhere else; the server
/// reads it apart. News by email is named only when it was asked for, so a computer that does
/// not know the field is never sent it.
fn account_params(
    mode: ConnectAccountMode,
    email: &str,
    name: Option<&str>,
    password: &Credential,
    news: bool,
) -> Value {
    let mut params = json!({
        "mode": match mode {
            ConnectAccountMode::SignIn => "sign_in",
            ConnectAccountMode::SignUp => "sign_up",
        },
        "email": email,
        "password": password.expose(),
    });
    if let Some(name) = name {
        params["name"] = Value::String(name.to_owned());
    }
    if news {
        params["marketing_opt_in"] = Value::Bool(true);
    }
    params
}

fn slug_hint(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in name.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        "company".to_owned()
    } else {
        trimmed
    }
}

fn default_export_path(company_name: Option<&str>) -> String {
    let filename = company_name
        .map(|name| format!("{}.zerohead.tar.gz", slug_hint(name)))
        .unwrap_or_else(|| "company.zerohead.tar.gz".into());
    match std::env::current_dir() {
        Ok(cwd) => cwd.join(&filename).display().to_string(),
        Err(_) => filename,
    }
}

fn resolve_export_path(input: &str) -> String {
    let trimmed = input.trim();
    let p = std::path::Path::new(trimmed);
    if p.is_absolute() {
        trimmed.to_owned()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(p).display().to_string()
    } else {
        trimmed.to_owned()
    }
}

pub fn export_form(default_path: &str) -> Form<AddKind> {
    Form::new(
        AddKind::ExportPath,
        "Export company bundle",
        "Secrets, keys, local paths and run history stay out. End with .zerohead.tar.gz for one archive, or name a folder.",
        vec![FormField::text("Destination path", None, default_path, 512)],
        "Exporting…",
        "Export",
    )
}

/// The sign-in form. `news` adds "Email me news about zerohead" as the last field, for a computer
/// that passes it on ([`MARKETING_API_LEVEL`]); the fields before it keep their places.
pub fn account_form(news: bool) -> Form<AddKind> {
    let mut fields = vec![
        FormField {
            label: "Account",
            hint: Some("Left or Right to change"),
            kind: FieldKind::Pick {
                options: vec!["Sign in", "Create account"],
                index: 0,
            },
        },
        FormField::text("Email", None, "", 254),
        FormField::text("Name", Some("only for a new account"), "", 80),
        FormField::secret("Password", None, false),
    ];
    if news {
        fields.push(FormField {
            label: "Email me news about zerohead",
            // The words under the app's box, short enough for two rows of an 80-column terminal.
            hint: Some(
                "for a new account · Resend sends the email · you confirm by email first · unsubscribe at any time",
            ),
            kind: FieldKind::Pick {
                options: vec!["No", "Yes"],
                index: 0,
            },
        });
    }
    Form::new(
        AddKind::Account,
        "Sign in to Connect",
        "This links this computer to your Connect account, so another device can reach it. The password goes to the service once and is not kept.",
        fields,
        "Sign in and link",
        "Signing in…",
    )
}

/// Settings → OpenRouter: Save and test key, or Replace key.
pub fn openrouter_form(replacing: bool) -> Form<AddKind> {
    Form::new(
        AddKind::OpenRouterKey,
        if replacing {
            "Replace the OpenRouter key"
        } else {
            "Add your OpenRouter key"
        },
        "Typed once. Checked with OpenRouter, then sealed on this computer and never shown again.",
        vec![FormField::secret("OpenRouter key", None, false)],
        "Save and test key",
        "Checking…",
    )
}

/// Settings → Composio: Save and test key, or Replace key (`ComposioCard.tsx`).
pub fn composio_form(replacing: bool) -> Form<AddKind> {
    Form::new(
        AddKind::ComposioKey,
        if replacing {
            "Replace the Composio key"
        } else {
            "Add your Composio API key"
        },
        crate::composio::KEY_HINT,
        vec![FormField::secret("Composio API key", None, false)],
        "Save and test key",
        "Checking…",
    )
}

/// A failure's words, or the app's own when the server said nothing.
fn or_words(message: String, fallback: &str) -> String {
    if message.trim().is_empty() {
        fallback.to_owned()
    } else {
        message
    }
}

pub fn add_form() -> Form<AddKind> {
    Form::new(
        AddKind::AddComputer,
        "Add a computer",
        "On the other computer open Settings, Pair a device, and press g for a code. Type it here. It is used once and not kept.",
        vec![
            FormField::secret("Pairing code", Some("like ABCDE-FGHJK"), true),
            FormField::text("Name", Some("optional"), "", 80),
        ],
        "Add computer",
        "Adding…",
    )
}

pub fn rename_form(index: usize, current: &str) -> Form<AddKind> {
    Form::new(
        AddKind::Rename(index),
        "Rename computer",
        "The name is kept on this computer only.",
        vec![FormField::text("Name", None, current, 80)],
        "Save name",
        "Saving…",
    )
}

pub fn path_form(harness: AdapterKind, program: &str) -> Form<AddKind> {
    let _ = program;
    Form::new(
        AddKind::ToolPath(harness),
        "Connect from a path",
        "Type the full path to the program when it is not on PATH. zerohead checks it, then connects it.",
        vec![FormField::text("Path", None, "", 1024)],
        "Connect",
        "Connecting…",
    )
}

/// Loaded Settings data for tests of the screens and of the key sweep: devices, a linked status
/// with a code waiting, tools in every state, and one remembered computer.
#[cfg(test)]
pub(crate) mod sample {
    use zerohead_core::connect::{
        ConnectAccount, ConnectDevice, ConnectStatus, PairingPhase, PairingState, RelayState,
    };
    use zerohead_core::harness::{
        HarnessCheck, HarnessInfo, HarnessInstall, HarnessInstallRun, HarnessState, InstallState,
        SignIn,
    };
    use zerohead_core::{AdapterKind, Device, DeviceId, RemoteComputer, RemoteId};

    use crate::state::AppState;

    pub fn load_into(app: &mut AppState, now_ms: i64) {
        app.api_level = 8;
        app.computers.local_api_level = 8;
        app.settings.updates.data = Some(crate::updates::sample::status());
        app.device_id = Some(DeviceId::from("dev1"));
        app.computers.remotes = vec![RemoteComputer {
            id: RemoteId::from("rem1"),
            name: "Home".into(),
            computer_id: "comp1".into(),
            device_id: "cdev1".into(),
            added_at: 1,
            last_connected_at: Some(now_ms - 3_600_000),
        }];
        app.computers.loaded = true;
        app.settings.devices.data = Some(vec![
            Device {
                id: DeviceId::from("dev1"),
                name: "terminal".into(),
                created_at: 1,
                last_seen_at: Some(now_ms - 60_000),
                connect_device_id: None,
            },
            Device {
                id: DeviceId::from("dev2"),
                name: "Phone".into(),
                created_at: 1,
                last_seen_at: Some(now_ms - 7_200_000),
                connect_device_id: Some("cd2".into()),
            },
        ]);
        app.settings.connect.data = Some(super::ConnectData {
            status: ConnectStatus {
                linked: true,
                service_url: Some("https://connect.example".into()),
                computer_id: Some("comp0".into()),
                account: Some(ConnectAccount {
                    user_id: "u1".into(),
                    email: "owner@example.com".into(),
                    name: "Owner".into(),
                }),
                relay: RelayState::Online,
                detail: None,
                retry_at: None,
                devices: vec![
                    ConnectDevice {
                        connect_device_id: "cd2".into(),
                        device_id: Some(DeviceId::from("dev2")),
                        name: "Phone".into(),
                        refused: false,
                        sessions: 1,
                        first_seen_at: 1,
                        last_seen_at: Some(now_ms),
                    },
                    ConnectDevice {
                        connect_device_id: "cd3".into(),
                        device_id: None,
                        name: "Old laptop".into(),
                        refused: true,
                        sessions: 0,
                        first_seen_at: 1,
                        last_seen_at: Some(now_ms - 86_400_000),
                    },
                ],
                pairing: Some(PairingState {
                    phase: PairingPhase::Waiting,
                    expires_at: now_ms + 540_000,
                    device_name: None,
                    connect_device_id: None,
                }),
            },
            default_service_url: Some("https://connect.example".into()),
        });
        let tool = |harness: AdapterKind, label: &str, state: HarnessState| HarnessInfo {
            harness,
            label: label.into(),
            program: label.to_lowercase(),
            state,
            path: (state != HarnessState::NotInstalled).then(|| "/opt/bin/tool".into()),
            version: (state != HarnessState::NotInstalled).then(|| "1.2.3".into()),
            connected_at: None,
            settings_file: None,
            check: (state != HarnessState::NotInstalled).then(|| HarnessCheck {
                version: Some("1.2.3".into()),
                sign_in: SignIn::SignedIn,
                note: Some("ok".into()),
                problem: None,
                checked_at: 1,
            }),
            missing: false,
            install: HarnessInstall {
                supported: true,
                command: "curl -fsSL https://vendor.example/install | sh".into(),
                vendor_url: "https://vendor.example".into(),
                run: None,
            },
        };
        let mut codex = tool(AdapterKind::Codex, "Codex", HarnessState::NotInstalled);
        codex.install.run = Some(HarnessInstallRun {
            state: InstallState::Running,
            output: vec!["downloading".into()],
            started_at: 1,
            finished_at: None,
            error: None,
        });
        app.settings.tools.data = Some(vec![
            tool(
                AdapterKind::ClaudeCode,
                "Claude Code",
                HarnessState::Connected,
            ),
            tool(AdapterKind::Cursor, "Cursor", HarnessState::NotConnected),
            codex,
        ]);
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use zerohead_core::harness::{HarnessInstall, HarnessInstallRun};
    use zerohead_core::update::UpdatePhase;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn view<'a>(remotes: &'a [RemoteComputer], local: u32, remote: bool) -> SettingsView<'a> {
        SettingsView {
            api_level: 7,
            local_api_level: local,
            remote,
            own_device_id: None,
            own_connect_device_id: None,
            remotes,
            active_remote: None,
            now_ms: 0,
        }
    }

    fn device(id: &str, name: &str) -> Device {
        Device {
            id: DeviceId::from(id),
            name: name.into(),
            created_at: 1,
            last_seen_at: None,
            connect_device_id: None,
        }
    }

    fn tool(harness: AdapterKind, state: HarnessState, checked: bool) -> HarnessInfo {
        HarnessInfo {
            harness,
            label: "Tool".into(),
            program: "tool".into(),
            state,
            path: None,
            version: None,
            connected_at: None,
            settings_file: None,
            check: checked.then_some(zerohead_core::harness::HarnessCheck {
                version: None,
                sign_in: zerohead_core::harness::SignIn::Unknown,
                note: None,
                problem: None,
                checked_at: 1,
            }),
            missing: false,
            install: HarnessInstall {
                supported: true,
                command: "installer --run".into(),
                vendor_url: String::new(),
                run: None,
            },
        }
    }

    /// Types `text` into the focused field of the open form.
    fn type_text(s: &mut Settings, text: &str, v: &SettingsView<'_>) {
        for ch in text.chars() {
            s.on_key(press(KeyCode::Char(ch)), v);
        }
    }

    fn calls_of(effect: Option<SettingsEffect>) -> Vec<SettingsCall> {
        match effect {
            Some(SettingsEffect::Calls(calls)) => calls,
            _ => Vec::new(),
        }
    }

    #[test]
    fn revoke_needs_a_confirmation_and_sends_once() {
        let v = view(&[], 7, false);
        let mut s = Settings::default();
        s.devices.data = Some(vec![device("d1", "Phone")]);
        s.section = Section::Device;
        s.on_key(press(KeyCode::Char('x')), &v);
        assert!(matches!(s.overlay, Some(Overlay::Confirm(_))));
        // It opens on Go back: Enter closes and sends nothing.
        assert_eq!(
            s.on_key(press(KeyCode::Enter), &v),
            Some(SettingsEffect::Handled)
        );
        assert!(s.overlay.is_none());
        s.on_key(press(KeyCode::Char('x')), &v);
        s.on_key(press(KeyCode::Tab), &v);
        let sent = calls_of(s.on_key(press(KeyCode::Enter), &v));
        assert_eq!(
            sent,
            vec![SettingsCall::Revoke {
                device_id: DeviceId::from("d1")
            }]
        );
        // The same press, held, sends nothing more.
        for _ in 0..30 {
            assert_eq!(
                s.on_key(press(KeyCode::Enter), &v),
                Some(SettingsEffect::Handled)
            );
            assert_eq!(
                s.on_key(press(KeyCode::Char(' ')), &v),
                Some(SettingsEffect::Handled)
            );
        }
    }

    #[test]
    fn enter_never_lands_on_the_send_button_and_a_held_send_sends_once() {
        let v = view(&[], 7, false);
        let mut s = Settings::default();
        s.section = Section::Computers;
        s.on_key(press(KeyCode::Char('n')), &v);
        let code = ["ZQXWV", "-", "98765"].join("");
        type_text(&mut s, &code, &v);
        // Enter on the last field would be the next press on the send button: it stays put.
        s.on_key(press(KeyCode::Enter), &v);
        s.on_key(press(KeyCode::Enter), &v);
        s.on_key(press(KeyCode::Enter), &v);
        let Some(Overlay::Form(form)) = s.overlay.as_ref() else {
            panic!("the form closed");
        };
        assert!(!form.on_send(), "Enter moved onto the send button");
        // Tab gets there, and one Enter sends once.
        s.on_key(press(KeyCode::Tab), &v);
        let sent = match s.on_key(press(KeyCode::Enter), &v) {
            Some(SettingsEffect::Computers(calls)) => calls,
            other => panic!("expected one add, got {other:?}"),
        };
        assert_eq!(sent.len(), 1);
        match &sent[0] {
            ComputersCall::Add { code: got, name } => {
                assert_eq!(got.expose(), code);
                assert_eq!(name, &None);
            }
            other => panic!("unexpected {other:?}"),
        }
        // The code is not in the form, the state or anything it prints any more.
        let shown = format!("{s:?} {sent:?}");
        assert!(!shown.contains(&code), "{shown}");
        for _ in 0..30 {
            assert_eq!(
                s.on_key(press(KeyCode::Enter), &v),
                Some(SettingsEffect::Handled)
            );
        }
        // A failed add says so, keeps the form and does not bring the code back.
        s.apply_computers(&ComputersResult::Added(Err(
            "That code was not accepted.".into()
        )));
        let Some(Overlay::Form(form)) = s.overlay.as_ref() else {
            panic!("the form closed on an error");
        };
        assert!(form.error.as_deref().unwrap().contains("Type it again"));
        assert!(!format!("{s:?}").contains(&code));
    }

    #[test]
    fn an_empty_code_is_refused_without_a_call() {
        let v = view(&[], 7, false);
        let mut s = Settings::default();
        s.section = Section::Computers;
        s.on_key(press(KeyCode::Char('n')), &v);
        s.on_key(press(KeyCode::Tab), &v);
        s.on_key(press(KeyCode::Tab), &v);
        assert_eq!(
            s.on_key(press(KeyCode::Enter), &v),
            Some(SettingsEffect::Handled)
        );
        let Some(Overlay::Form(form)) = s.overlay.as_ref() else {
            panic!("closed");
        };
        assert!(form.error.is_some());
        assert!(!form.submitting);
    }

    #[test]
    fn a_password_is_sent_once_and_never_printed() {
        let v = view(&[], 7, false);
        let mut s = Settings::default();
        s.connect.data = Some(ConnectData {
            status: ConnectStatus {
                linked: false,
                service_url: None,
                computer_id: None,
                account: None,
                relay: zerohead_core::connect::RelayState::NotLinked,
                detail: None,
                retry_at: None,
                devices: vec![],
                pairing: None,
            },
            default_service_url: None,
        });
        s.section = Section::Pair;
        s.on_key(press(KeyCode::Char('l')), &v);
        // Mode, email, name, password.
        s.on_key(press(KeyCode::Tab), &v);
        type_text(&mut s, "me@example.com", &v);
        s.on_key(press(KeyCode::Tab), &v);
        s.on_key(press(KeyCode::Tab), &v);
        let password = ["correct", "-horse-", "battery"].join("");
        type_text(&mut s, &password, &v);
        assert!(!format!("{s:?}").contains(&password));
        s.on_key(press(KeyCode::Tab), &v);
        let sent = calls_of(s.on_key(press(KeyCode::Enter), &v));
        assert_eq!(sent.len(), 1);
        let shown = format!("{s:?} {sent:?}");
        assert!(!shown.contains(&password), "{shown}");
        match &sent[0] {
            SettingsCall::Account {
                mode,
                email,
                name,
                password: got,
                news,
            } => {
                assert!(!*news);
                assert_eq!(*mode, ConnectAccountMode::SignIn);
                assert_eq!(email, "me@example.com");
                assert_eq!(name, &None);
                assert_eq!(got.expose(), password.as_str());
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    fn unlinked() -> Settings {
        let mut s = Settings::default();
        s.connect.data = Some(ConnectData {
            status: ConnectStatus {
                linked: false,
                service_url: None,
                computer_id: None,
                account: None,
                relay: zerohead_core::connect::RelayState::NotLinked,
                detail: None,
                retry_at: None,
                devices: vec![],
                pairing: None,
            },
            default_service_url: None,
        });
        s.section = Section::Pair;
        s
    }

    #[test]
    fn news_by_email_is_offered_only_from_api_level_15_and_starts_on_no() {
        let mut older = unlinked();
        older.on_key(press(KeyCode::Char('l')), &view_at(14, false));
        let Some(Overlay::Form(form)) = older.overlay.as_ref() else {
            panic!("no form");
        };
        assert_eq!(form.fields.len(), 4);
        assert!(form.fields.iter().all(|f| !f.label.contains("news")));

        let mut newer = unlinked();
        newer.on_key(
            press(KeyCode::Char('l')),
            &view_at(MARKETING_API_LEVEL, false),
        );
        let Some(Overlay::Form(form)) = newer.overlay.as_ref() else {
            panic!("no form");
        };
        assert_eq!(form.fields.len(), 5);
        let last = form.fields.last().unwrap();
        assert_eq!(last.label, "Email me news about zerohead");
        // The words the app's box has under it: who sends the email, and how to stop it.
        let hint = last.hint.unwrap_or_default();
        for words in [
            "for a new account",
            "Resend sends the email",
            "you confirm by email first",
            "unsubscribe at any time",
        ] {
            assert!(
                hint.contains(words),
                "the hint does not say {words:?}: {hint}"
            );
        }
        // Never chosen for anyone: No comes first.
        assert!(matches!(
            &last.kind,
            FieldKind::Pick { options, index: 0 } if options == &["No", "Yes"]
        ));
    }

    /// Fills the account form in and sends it; `news` picks Yes.
    fn send_account(level: u32, sign_up: bool, news: bool) -> SettingsCall {
        let v = view_at(level, false);
        let mut s = unlinked();
        s.on_key(press(KeyCode::Char('l')), &v);
        if sign_up {
            s.on_key(press(KeyCode::Right), &v);
        }
        s.on_key(press(KeyCode::Tab), &v);
        type_text(&mut s, "me@example.com", &v);
        s.on_key(press(KeyCode::Tab), &v);
        type_text(&mut s, "Me", &v);
        s.on_key(press(KeyCode::Tab), &v);
        type_text(&mut s, &["made", "-up-", "password"].join(""), &v);
        if level >= MARKETING_API_LEVEL {
            s.on_key(press(KeyCode::Tab), &v);
            if news {
                s.on_key(press(KeyCode::Right), &v);
            }
        }
        s.on_key(press(KeyCode::Tab), &v);
        let mut sent = calls_of(s.on_key(press(KeyCode::Enter), &v));
        assert_eq!(sent.len(), 1);
        sent.remove(0)
    }

    #[test]
    fn a_new_account_asks_for_news_only_when_yes_was_picked() {
        let wants = |call: SettingsCall| match call {
            SettingsCall::Account { news, .. } => news,
            other => panic!("unexpected {other:?}"),
        };
        assert!(wants(send_account(MARKETING_API_LEVEL, true, true)));
        assert!(!wants(send_account(MARKETING_API_LEVEL, true, false)));
        // Signing in changes nobody's choice, whatever the field says.
        assert!(!wants(send_account(MARKETING_API_LEVEL, false, true)));
        // An older computer is never told.
        assert!(!wants(send_account(MARKETING_API_LEVEL - 1, true, false)));
    }

    #[test]
    fn the_request_names_news_only_when_it_was_asked_for() {
        let password = Credential::new(["made", "-up-", "password"].join(""));
        let quiet = account_params(
            ConnectAccountMode::SignUp,
            "me@example.com",
            Some("Me"),
            &password,
            false,
        );
        assert!(quiet.get("marketing_opt_in").is_none(), "{}", quiet["mode"]);
        let asked = account_params(
            ConnectAccountMode::SignUp,
            "me@example.com",
            Some("Me"),
            &password,
            true,
        );
        assert_eq!(asked["marketing_opt_in"], true);
        assert_eq!(asked["mode"], "sign_up");
        assert_eq!(asked["name"], "Me");
    }

    fn waiting(expires_at: i64) -> ConnectStatus {
        ConnectStatus {
            linked: true,
            service_url: None,
            computer_id: None,
            account: None,
            relay: zerohead_core::connect::RelayState::Online,
            detail: None,
            retry_at: None,
            devices: vec![],
            pairing: Some(zerohead_core::connect::PairingState {
                phase: PairingPhase::Waiting,
                expires_at,
                device_name: None,
                connect_device_id: None,
            }),
        }
    }

    #[test]
    fn the_pairing_code_shows_only_while_that_code_waits_and_is_dropped_on_leaving() {
        let v = view(&[], 7, false);
        let mut s = Settings::default();
        s.section = Section::Pair;
        let code = ["QWERT", "-", "YUIOP"].join("");
        s.shown = Some(Shown {
            code: Credential::new(code.clone()),
            expires_at: 5_000,
            service_url: "https://connect.example".into(),
        });
        assert!(!format!("{s:?}").contains(&code));
        // No status yet, or one that names another code: nothing is shown.
        assert!(s.code_on_show().is_none());
        s.note_connect_status(&waiting(9_999));
        assert!(s.code_on_show().is_none());
        assert!(
            s.shown.is_none(),
            "a code the computer does not know is dropped"
        );
        s.shown = Some(Shown {
            code: Credential::new(code.clone()),
            expires_at: 5_000,
            service_url: "https://connect.example".into(),
        });
        s.note_connect_status(&waiting(5_000));
        assert!(s.code_on_show().is_some());
        // The status moving on (used, expired, gone) drops it.
        let mut gone = waiting(5_000);
        gone.pairing = None;
        s.note_connect_status(&gone);
        assert!(s.code_on_show().is_none() && s.shown.is_none());
        // Leaving the screen drops it too.
        s.shown = Some(Shown {
            code: Credential::new(code.clone()),
            expires_at: 5_000,
            service_url: String::new(),
        });
        s.go(Section::Overview, &v);
        assert!(s.shown.is_none());
    }

    #[test]
    fn each_tool_found_on_the_computer_is_checked_once() {
        let mut s = Settings::default();
        let tools = vec![
            tool(AdapterKind::ClaudeCode, HarnessState::NotConnected, false),
            tool(AdapterKind::Codex, HarnessState::NotInstalled, false),
            tool(AdapterKind::Cursor, HarnessState::Connected, true),
        ];
        let applied = s.apply(SettingsResult::Tools(Ok(tools.clone())));
        assert_eq!(
            applied.calls,
            vec![SettingsCall::CheckTool {
                harness: AdapterKind::ClaudeCode
            }]
        );
        // Reading the list again, and a failed check, ask for nothing more.
        let again = s.apply(SettingsResult::Tools(Ok(tools)));
        assert!(again.calls.is_empty());
        let failed = s.apply(SettingsResult::Tool {
            harness: AdapterKind::ClaudeCode,
            action: ToolAction::Check,
            result: Err("could not run".into()),
        });
        assert!(failed.calls.is_empty());
    }

    #[test]
    fn install_shows_the_command_first_and_sends_it_once_and_never_for_an_installed_tool() {
        let v = view(&[], 7, false);
        let mut s = Settings::default();
        s.section = Section::Tools;
        s.tools.data = Some(vec![
            tool(AdapterKind::Codex, HarnessState::NotInstalled, false),
            tool(AdapterKind::ClaudeCode, HarnessState::Connected, true),
        ]);
        s.on_key(press(KeyCode::Char('i')), &v);
        let Some(Overlay::Confirm(confirm)) = s.overlay.as_ref() else {
            panic!("no confirmation");
        };
        assert!(confirm.body.contains("installer --run"));
        s.on_key(press(KeyCode::Tab), &v);
        let sent = calls_of(s.on_key(press(KeyCode::Enter), &v));
        assert_eq!(
            sent,
            vec![SettingsCall::InstallTool {
                harness: AdapterKind::Codex,
                command: "installer --run".into()
            }]
        );
        for _ in 0..20 {
            assert!(calls_of(s.on_key(press(KeyCode::Enter), &v)).is_empty());
        }
        // An installed tool cannot be installed over.
        s.overlay = None;
        s.index = 1;
        s.on_key(press(KeyCode::Char('i')), &v);
        assert!(s.overlay.is_none());
        // Disconnect is confirmed, and connecting a connected tool does nothing.
        s.on_key(press(KeyCode::Char('d')), &v);
        assert!(matches!(s.overlay, Some(Overlay::Confirm(_))));
        s.overlay = None;
        assert!(calls_of(s.on_key(press(KeyCode::Char('o')), &v)).is_empty());
    }

    #[test]
    fn a_running_install_is_read_again_once_a_second_and_only_on_the_tools() {
        let mut s = Settings::default();
        let mut running = tool(AdapterKind::Codex, HarnessState::NotInstalled, false);
        running.install.run = Some(HarnessInstallRun {
            state: zerohead_core::harness::InstallState::Running,
            output: vec![],
            started_at: 1,
            finished_at: None,
            error: None,
        });
        s.tools.data = Some(vec![running]);
        s.section = Section::Device;
        assert_eq!(s.poll(10_000), None);
        s.section = Section::Tools;
        assert_eq!(s.poll(10_000), Some(SettingsCall::LoadTools));
        s.tools.loading = false;
        assert_eq!(s.poll(10_500), None, "once a second");
        assert_eq!(s.poll(11_100), Some(SettingsCall::LoadTools));
    }

    #[test]
    fn other_computers_are_hidden_below_level_7_and_pairing_is_for_the_computer_itself() {
        let old = view(&[], 6, false);
        assert!(
            overview_rows(&old)
                .iter()
                .all(|(sec, _)| *sec != Section::Computers)
        );
        let new = view(&[], 7, false);
        assert!(
            overview_rows(&new)
                .iter()
                .any(|(sec, _)| *sec == Section::Computers)
        );
        // On a remembered computer, Pair a device says where to do it and opens nothing.
        let remote = view(&[], 7, true);
        let mut s = Settings::default();
        let effect = s.on_key(press(KeyCode::Char('p')), &remote);
        assert_eq!(effect, Some(SettingsEffect::Notice(ON_THE_COMPUTER.into())));
        assert_eq!(s.section, Section::Overview);
    }

    #[test]
    fn switching_names_the_target_and_refuses_the_one_on_show() {
        let remotes = vec![RemoteComputer {
            id: RemoteId::from("r1"),
            name: "Home".into(),
            computer_id: "c".into(),
            device_id: "d".into(),
            added_at: 1,
            last_connected_at: None,
        }];
        let v = view(&remotes, 7, false);
        let mut s = Settings::default();
        s.section = Section::Computers;
        // Row 0 is this computer, which is already on show.
        assert!(matches!(
            s.on_key(press(KeyCode::Enter), &v),
            Some(SettingsEffect::Notice(_))
        ));
        s.latch = None;
        s.on_key(press(KeyCode::Char('j')), &v);
        assert_eq!(
            s.on_key(press(KeyCode::Enter), &v),
            Some(SettingsEffect::Switch(Some(RemoteId::from("r1"))))
        );
        // The same Enter, held, switches nothing again.
        assert_eq!(
            s.on_key(press(KeyCode::Enter), &v),
            Some(SettingsEffect::Handled)
        );
        // Remove is confirmed first.
        s.latch = None;
        s.on_key(press(KeyCode::Char('x')), &v);
        assert!(matches!(s.overlay, Some(Overlay::Confirm(_))));
    }

    #[test]
    fn r_retries_a_failed_load_and_reads_the_open_section_again() {
        let v = view(&[], 7, false);
        let mut s = Settings::default();
        s.section = Section::Device;
        let first = s.open_calls(Section::Device, &v);
        assert_eq!(first, vec![SettingsCall::LoadDevices]);
        s.apply(SettingsResult::Devices(Err("could not load".into())));
        assert!(s.devices.error.is_some());
        // Nothing is asked again by itself; `r` asks once per press.
        assert!(s.open_calls(Section::Device, &v).is_empty());
        assert_eq!(
            calls_of(s.on_key(press(KeyCode::Char('r')), &v)),
            vec![SettingsCall::LoadDevices]
        );
        assert_eq!(
            s.on_key(press(KeyCode::Char('r')), &v),
            Some(SettingsEffect::Handled),
            "a held r asks once"
        );
        s.section = Section::Computers;
        s.latch = None;
        assert_eq!(
            s.on_key(press(KeyCode::Char('r')), &v),
            Some(SettingsEffect::Computers(vec![ComputersCall::List]))
        );
    }

    #[test]
    fn taking_a_code_back_needs_a_code_to_take_back() {
        let v = view(&[], 7, false);
        let mut s = Settings::default();
        s.section = Section::Pair;
        let mut status = waiting(5_000);
        status.pairing = None;
        s.note_connect_status(&status);
        assert_eq!(s.on_key(press(KeyCode::Char('x')), &v), None);
        s.note_connect_status(&waiting(5_000));
        assert_eq!(
            calls_of(s.on_key(press(KeyCode::Char('x')), &v)),
            vec![SettingsCall::PairCancel]
        );
    }

    // ---- Updates (milestone 6b) -------------------------------------------------------

    fn view_at<'a>(level: u32, remote: bool) -> SettingsView<'a> {
        SettingsView {
            api_level: level,
            ..view(&[], 7, remote)
        }
    }

    fn updates_open(status: UpdateStatus) -> Settings {
        let mut s = Settings::default();
        s.section = Section::Updates;
        s.note_update_status(&status);
        s
    }

    #[test]
    fn updates_exist_only_from_api_level_8() {
        let at = |level| overview_rows(&view_at(level, false));
        assert!(
            at(8)
                .iter()
                .any(|(s, k)| *s == Section::Updates && *k == 'u')
        );
        assert!(at(7).iter().all(|(s, _)| *s != Section::Updates));
        // Below 8 the section asks for nothing and the overview key does nothing.
        let mut s = Settings::default();
        let calls = s.open_calls(Section::Updates, &view_at(7, false));
        assert!(!calls.contains(&SettingsCall::Update(UpdateCall::Load)));
        let mut s = Settings::default();
        s.on_key(press(KeyCode::Char('u')), &view_at(7, false));
        assert_eq!(s.section, Section::Overview);
        // At 8 it asks for the state once.
        let mut s = Settings::default();
        let calls = s.open_calls(Section::Updates, &view_at(8, false));
        assert_eq!(
            calls
                .iter()
                .filter(|c| **c == SettingsCall::Update(UpdateCall::Load))
                .count(),
            1
        );
    }

    #[test]
    fn check_now_and_a_mode_are_sent_once_per_press() {
        let v = view_at(8, false);
        let mut s = updates_open(crate::updates::sample::status());
        assert_eq!(
            calls_of(s.on_key(press(KeyCode::Char('c')), &v)),
            vec![SettingsCall::Update(UpdateCall::Check)]
        );
        // Held, and while the call is going: nothing more.
        for _ in 0..20 {
            assert_eq!(
                s.on_key(press(KeyCode::Char('c')), &v),
                Some(SettingsEffect::Handled)
            );
        }
        assert_eq!(
            s.on_key(press(KeyCode::Char('a')), &v),
            Some(SettingsEffect::Handled),
            "a call is going"
        );
        s.apply(SettingsResult::Update(
            UpdateCall::Check,
            Ok(Box::new(crate::updates::sample::status())),
        ));
        assert_eq!(
            calls_of(s.on_key(press(KeyCode::Char('a')), &v)),
            vec![SettingsCall::Update(UpdateCall::SetMode(UpdateMode::Auto))]
        );
        s.apply(SettingsResult::Update(
            UpdateCall::SetMode(UpdateMode::Auto),
            Ok(Box::new(crate::updates::sample::status())),
        ));
        // The mode it already has sends nothing.
        s.latch = None;
        assert_eq!(
            s.on_key(press(KeyCode::Char('n')), &v),
            Some(SettingsEffect::Handled)
        );
        // Enter and Space never change the mode.
        for key in [KeyCode::Enter, KeyCode::Char(' ')] {
            assert_eq!(calls_of(s.on_key(press(key), &v)), vec![]);
        }
    }

    #[test]
    fn update_now_asks_first_starts_on_go_back_and_sends_once() {
        let v = view_at(8, false);
        let mut s = updates_open(crate::updates::sample::status());
        s.on_key(press(KeyCode::Char('u')), &v);
        let Some(Overlay::Confirm(confirm)) = s.overlay.as_ref() else {
            panic!("no confirmation");
        };
        assert!(!confirm.focus_confirm, "it starts on Go back");
        assert!(confirm.title.contains("0.2.0"));
        // Enter on Go back closes and sends nothing.
        assert_eq!(calls_of(s.on_key(press(KeyCode::Enter), &v)), vec![]);
        assert!(s.overlay.is_none());
        s.on_key(press(KeyCode::Char('u')), &v);
        s.on_key(press(KeyCode::Tab), &v);
        assert_eq!(
            calls_of(s.on_key(press(KeyCode::Enter), &v)),
            vec![SettingsCall::Update(UpdateCall::Apply)]
        );
        for key in [KeyCode::Enter, KeyCode::Char(' '), KeyCode::Enter] {
            assert_eq!(calls_of(s.on_key(press(key), &v)), vec![], "{key:?}");
        }
        // The answer closes it.
        let mut going = crate::updates::sample::status();
        going.phase = UpdatePhase::Waiting {
            version: "0.2.0".into(),
        };
        going.runs_going = 1;
        s.apply(SettingsResult::Update(
            UpdateCall::Apply,
            Ok(Box::new(going)),
        ));
        assert!(s.overlay.is_none());
    }

    #[test]
    fn update_now_needs_a_version_and_a_computer_that_can_update() {
        let v = view_at(8, false);
        let none = with_status(|st| st.available = None);
        let mut s = updates_open(none);
        assert!(matches!(
            s.on_key(press(KeyCode::Char('u')), &v),
            Some(SettingsEffect::Notice(_))
        ));
        assert!(s.overlay.is_none());
        let cannot = with_status(|st| {
            st.can_update = false;
            st.why_not = Some("zerohead is in a folder this user cannot change.".into());
        });
        let mut s = updates_open(cannot);
        assert_eq!(
            s.on_key(press(KeyCode::Char('u')), &v),
            Some(SettingsEffect::Notice(
                "zerohead is in a folder this user cannot change.".into()
            ))
        );
        // While an update is going, neither Check now nor Update now.
        let going = with_status(|st| {
            st.phase = UpdatePhase::Waiting {
                version: "0.2.0".into(),
            };
            st.runs_going = 2;
        });
        let mut s = updates_open(going);
        assert_eq!(
            s.on_key(press(KeyCode::Char('c')), &v),
            Some(SettingsEffect::Handled)
        );
        assert_eq!(
            s.on_key(press(KeyCode::Char('u')), &v),
            Some(SettingsEffect::Handled)
        );
        assert!(s.overlay.is_none());
    }

    #[test]
    fn the_mode_keys_say_why_while_an_update_is_going() {
        let v = view_at(8, false);
        let going = with_status(|st| {
            st.phase = UpdatePhase::Waiting {
                version: "0.2.0".into(),
            };
            st.runs_going = 2;
        });
        for key in ['o', 'n', 'a'] {
            let mut s = updates_open(going.clone());
            assert_eq!(
                s.on_key(press(KeyCode::Char(key)), &v),
                Some(SettingsEffect::Notice(
                    "The mode can be changed when the update is done.".into()
                )),
                "{key}"
            );
            assert!(s.latch.is_none() && !s.update_busy, "{key} sent nothing");
        }
        // Check now and Update now stay quiet: the screen already says "One moment."
        let mut s = updates_open(going);
        for key in ['c', 'u'] {
            assert_eq!(
                s.on_key(press(KeyCode::Char(key)), &v),
                Some(SettingsEffect::Handled)
            );
        }
    }

    fn with_status(change: impl FnOnce(&mut UpdateStatus)) -> UpdateStatus {
        let mut status = crate::updates::sample::status();
        change(&mut status);
        status
    }

    #[test]
    fn a_remembered_computer_shows_the_state_and_changes_nothing() {
        let v = view_at(8, true);
        let mut s = updates_open(crate::updates::sample::status());
        for key in ['c', 'u', 'o', 'n', 'a'] {
            assert_eq!(
                s.on_key(press(KeyCode::Char(key)), &v),
                Some(SettingsEffect::Notice(ON_THE_COMPUTER.into())),
                "{key}"
            );
            s.latch = None;
        }
        assert!(s.overlay.is_none());
    }

    #[test]
    fn a_refusal_is_said_in_the_computers_words() {
        // The computer refuses a call that got through (a remote session behind a relay).
        let v = view_at(8, false);
        let mut s = updates_open(crate::updates::sample::status());
        s.on_key(press(KeyCode::Char('u')), &v);
        s.on_key(press(KeyCode::Tab), &v);
        s.on_key(press(KeyCode::Enter), &v);
        s.apply(SettingsResult::Update(
            UpdateCall::Apply,
            Err(ON_THE_COMPUTER.into()),
        ));
        let Some(Overlay::Confirm(confirm)) = s.overlay.as_ref() else {
            panic!("the confirmation stays");
        };
        assert_eq!(confirm.error.as_deref(), Some(ON_THE_COMPUTER));
        // Check now: a notice, and the control is free again.
        let mut s = updates_open(crate::updates::sample::status());
        s.on_key(press(KeyCode::Char('c')), &v);
        let applied = s.apply(SettingsResult::Update(
            UpdateCall::Check,
            Err(ON_THE_COMPUTER.into()),
        ));
        assert_eq!(applied.notice.as_deref(), Some(ON_THE_COMPUTER));
        s.latch = None;
        assert!(!calls_of(s.on_key(press(KeyCode::Char('c')), &v)).is_empty());
    }

    #[test]
    fn update_changed_moves_the_state_live() {
        let mut s = updates_open(crate::updates::sample::status());
        let mut going = crate::updates::sample::status();
        going.phase = UpdatePhase::Restarting {
            version: "0.2.0".into(),
        };
        s.note_update_status(&going);
        assert_eq!(s.updates.data.as_ref().unwrap().phase, going.phase);
    }

    #[test]
    fn whats_new_popup_works_remotely_and_gates_at_level_35() {
        use zerohead_core::update::ReleaseNoteEntry;
        let mut status = crate::updates::sample::status();
        status.available_notes = Some(vec![ReleaseNoteEntry {
            version: "0.2.0".into(),
            date: Some("2026-12-11".into()),
            notes: "- First\n- Second\n- Third\n- Fourth\n- Fifth\n- Sixth\n- Seventh".into(),
        }]);

        // Below UPDATE_NOTES_API_LEVEL it stays hidden.
        let mut s = updates_open(status.clone());
        let notice = s.on_key(
            press(KeyCode::Char('w')),
            &view_at(crate::updates::UPDATE_NOTES_API_LEVEL - 1, false),
        );
        assert!(matches!(notice, Some(SettingsEffect::Notice(_))));
        assert!(s.overlay.is_none());

        // Remote sessions at UPDATE_NOTES_API_LEVEL can still open and scroll What's new.
        let v_remote = view_at(crate::updates::UPDATE_NOTES_API_LEVEL, true);
        assert_eq!(
            s.on_key(press(KeyCode::Char('w')), &v_remote),
            Some(SettingsEffect::Handled)
        );
        assert!(matches!(s.overlay, Some(Overlay::NotesPopup(_))));
        s.on_key(press(KeyCode::Char('j')), &v_remote);
        let Some(Overlay::NotesPopup(popup)) = s.overlay.as_ref() else {
            panic!("popup expected");
        };
        assert_eq!(popup.scroll, 1);
        s.on_key(press(KeyCode::Esc), &v_remote);
        assert!(s.overlay.is_none());

        // Update confirmation includes the preview at UPDATE_NOTES_API_LEVEL.
        let v_local = view_at(crate::updates::UPDATE_NOTES_API_LEVEL, false);
        s.on_key(press(KeyCode::Char('u')), &v_local);
        let Some(Overlay::Confirm(confirm)) = s.overlay.as_ref() else {
            panic!("confirm expected");
        };
        assert!(confirm.body.contains("What's new:"));
        assert!(confirm.body.contains("0.2.0 (2026-12-11)"));
    }

    // ---- OpenRouter (plan/15, milestone 5) ---------------------------------------------

    fn openrouter_open(set: bool) -> Settings {
        let mut s = Settings::default();
        s.section = Section::OpenRouter;
        s.note_openrouter_status(&OpenRouterStatus {
            key: zerohead_core::OpenRouterKeyState { set },
            verified_at: None,
            error: None,
        });
        s
    }

    #[test]
    fn openrouter_exists_only_from_api_level_13() {
        let at = |level| overview_rows(&view_at(level, false));
        assert!(
            at(13)
                .iter()
                .any(|(s, k)| *s == Section::OpenRouter && *k == 'e')
        );
        let mut s = Settings::default();
        s.on_key(press(KeyCode::Char('e')), &view_at(13, false));
        assert_eq!(s.section, Section::OpenRouter);
        assert!(at(12).iter().all(|(s, _)| *s != Section::OpenRouter));
        let mut s = Settings::default();
        assert!(
            !s.open_calls(Section::OpenRouter, &view_at(12, false))
                .contains(&SettingsCall::OpenRouter(OpenRouterCall::Load))
        );
        let mut s = Settings::default();
        let calls = s.open_calls(Section::OpenRouter, &view_at(13, false));
        assert_eq!(
            calls
                .iter()
                .filter(|c| **c == SettingsCall::OpenRouter(OpenRouterCall::Load))
                .count(),
            1
        );
    }

    #[test]
    fn the_key_is_typed_masked_and_sent_once_then_gone() {
        let v = view_at(13, false);
        let mut s = openrouter_open(false);
        s.on_key(press(KeyCode::Char('s')), &v);
        let typed = ["made", "up", "key"].join("-");
        {
            let Some(Overlay::Form(form)) = s.overlay.as_mut() else {
                panic!("no form")
            };
            for ch in typed.chars() {
                form.secret_mut(0).unwrap().push_for_test(ch);
            }
            assert!(
                !format!("{form:?}").contains(&typed),
                "the form prints the key"
            );
        }
        // Enter on the field never sends; Tab reaches Save and test key, Enter sends once.
        assert_eq!(
            s.on_key(press(KeyCode::Enter), &v),
            Some(SettingsEffect::Handled)
        );
        assert!(matches!(s.overlay.as_ref(), Some(Overlay::Form(f)) if !f.submitting));
        s.on_key(press(KeyCode::Tab), &v);
        let mut sent = Vec::new();
        for _ in 0..5 {
            sent.extend(calls_of(s.on_key(press(KeyCode::Enter), &v)));
        }
        assert_eq!(sent.len(), 1);
        let SettingsCall::OpenRouter(OpenRouterCall::SetKey(key)) = &sent[0] else {
            panic!("{sent:?}")
        };
        assert_eq!(key.expose(), typed);
        let Some(Overlay::Form(form)) = s.overlay.as_mut() else {
            panic!("no form")
        };
        assert!(
            form.secret_mut(0).unwrap().is_empty(),
            "the key stays in the form"
        );
        // A refusal keeps the form, empty, and says so.
        s.apply(SettingsResult::OpenRouter(
            OpenRouterAsked::SetKey,
            Err("OpenRouter refused that key. Check the key and try again.".into()),
        ));
        let Some(Overlay::Form(form)) = s.overlay.as_ref() else {
            panic!("form gone")
        };
        assert!(
            form.error
                .as_deref()
                .unwrap()
                .starts_with("OpenRouter refused that key.")
        );
    }

    #[test]
    fn removing_the_key_asks_first_and_a_remote_session_changes_nothing() {
        let v = view_at(13, false);
        let mut s = openrouter_open(true);
        assert_eq!(
            s.on_key(press(KeyCode::Char('x')), &v),
            Some(SettingsEffect::Handled)
        );
        let Some(Overlay::Confirm(confirm)) = s.overlay.as_ref() else {
            panic!("no question")
        };
        assert_eq!(confirm.title, REMOVE_TITLE);
        // The question starts on Go back: Enter closes it and sends nothing.
        assert_eq!(
            s.on_key(press(KeyCode::Enter), &v),
            Some(SettingsEffect::Handled)
        );
        assert!(s.overlay.is_none());
        s.latch = None;
        s.on_key(press(KeyCode::Char('x')), &v);
        s.on_key(press(KeyCode::Left), &v);
        assert_eq!(
            calls_of(s.on_key(press(KeyCode::Enter), &v)),
            vec![SettingsCall::OpenRouter(OpenRouterCall::Remove)]
        );
        // `t` tests once.
        let mut s = openrouter_open(true);
        assert_eq!(
            calls_of(s.on_key(press(KeyCode::Char('t')), &v)),
            vec![SettingsCall::OpenRouter(OpenRouterCall::Test)]
        );
        assert_eq!(
            s.on_key(press(KeyCode::Char('t')), &v),
            Some(SettingsEffect::Handled)
        );

        let remote = view_at(13, true);
        let mut s = openrouter_open(true);
        for ch in ['s', 't', 'x'] {
            assert_eq!(
                s.on_key(press(KeyCode::Char(ch)), &remote),
                Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()))
            );
        }
        assert!(s.overlay.is_none());
    }

    // ---- Composio (plan/11, milestone 7) -----------------------------------------------

    fn composio_open(set: bool, on: bool, linked: bool) -> Settings {
        let mut s = Settings::default();
        s.section = Section::Composio;
        s.note_composio_status(&ComposioStatus {
            key: zerohead_core::ComposioKeyState { set },
            verified_at: None,
            error: None,
            triggers: zerohead_core::TriggersStatus {
                on,
                linked,
                since: None,
            },
        });
        s
    }

    #[test]
    fn composio_exists_only_from_api_level_11_on_i() {
        let at = |level| overview_rows(&view_at(level, false));
        assert!(
            at(11)
                .iter()
                .any(|(s, k)| *s == Section::Composio && *k == 'i')
        );
        assert!(at(10).iter().all(|(s, _)| *s != Section::Composio));
        let mut s = Settings::default();
        s.on_key(press(KeyCode::Char('i')), &view_at(11, false));
        assert_eq!(s.section, Section::Composio);
        let mut s = Settings::default();
        assert!(
            !s.open_calls(Section::Composio, &view_at(10, false))
                .contains(&SettingsCall::Composio(ComposioCall::Load))
        );
        let mut s = Settings::default();
        let calls = s.open_calls(Section::Composio, &view_at(11, false));
        assert_eq!(
            calls
                .iter()
                .filter(|c| **c == SettingsCall::Composio(ComposioCall::Load))
                .count(),
            1
        );
    }

    #[test]
    fn the_composio_key_is_typed_masked_and_sent_once_then_gone() {
        let v = view_at(11, false);
        let mut s = composio_open(false, false, false);
        s.on_key(press(KeyCode::Char('s')), &v);
        let typed = ["made", "up", "composio", "key"].join("-");
        {
            let Some(Overlay::Form(form)) = s.overlay.as_mut() else {
                panic!("no form")
            };
            for ch in typed.chars() {
                form.secret_mut(0).unwrap().push_for_test(ch);
            }
            assert!(!format!("{form:?}").contains(&typed));
        }
        assert_eq!(
            s.on_key(press(KeyCode::Enter), &v),
            Some(SettingsEffect::Handled)
        );
        s.on_key(press(KeyCode::Tab), &v);
        let mut sent = Vec::new();
        for _ in 0..5 {
            sent.extend(calls_of(s.on_key(press(KeyCode::Enter), &v)));
        }
        assert_eq!(sent.len(), 1);
        let SettingsCall::Composio(ComposioCall::SetKey(key)) = &sent[0] else {
            panic!("{sent:?}")
        };
        assert_eq!(key.expose(), typed);
        assert!(
            !format!("{s:?}").contains(&typed),
            "the state prints the key"
        );
        let Some(Overlay::Form(form)) = s.overlay.as_mut() else {
            panic!("no form")
        };
        assert!(form.secret_mut(0).unwrap().is_empty());
        // Saved: the form closes and says so in the app's words.
        let applied = s.apply(SettingsResult::Composio(
            ComposioAsked::SetKey,
            Ok(ComposioAnswer {
                status: composio_open(true, false, false).composio.data.unwrap(),
                test_ok: None,
                cli: None,
            }),
        ));
        assert!(s.overlay.is_none());
        assert_eq!(
            applied.notice.as_deref(),
            Some("Key saved and verified with Composio.")
        );
    }

    #[test]
    fn composio_test_and_remove_use_the_apps_words() {
        let v = view_at(11, false);
        let mut s = composio_open(true, false, false);
        assert_eq!(
            calls_of(s.on_key(press(KeyCode::Char('t')), &v)),
            vec![SettingsCall::Composio(ComposioCall::Test)]
        );
        assert_eq!(
            s.on_key(press(KeyCode::Char('t')), &v),
            Some(SettingsEffect::Handled)
        );
        let status = s.composio.data.clone().unwrap();
        let applied = s.apply(SettingsResult::Composio(
            ComposioAsked::Test,
            Ok(ComposioAnswer {
                status: status.clone(),
                test_ok: Some(true),
                cli: None,
            }),
        ));
        assert_eq!(applied.notice.as_deref(), Some("Key is working."));
        let applied = s.apply(SettingsResult::Composio(
            ComposioAsked::Test,
            Ok(ComposioAnswer {
                status,
                test_ok: Some(false),
                cli: None,
            }),
        ));
        assert_eq!(
            applied.notice.as_deref(),
            Some("Composio rejected the saved key.")
        );

        s.latch = None;
        s.on_key(press(KeyCode::Char('x')), &v);
        let Some(Overlay::Confirm(confirm)) = s.overlay.as_ref() else {
            panic!("no question")
        };
        assert_eq!(confirm.title, crate::composio::REMOVE_TITLE);
        assert_eq!(
            s.on_key(press(KeyCode::Enter), &v),
            Some(SettingsEffect::Handled)
        );
        assert!(s.overlay.is_none(), "Enter on Go back only closes");
        s.latch = None;
        s.on_key(press(KeyCode::Char('x')), &v);
        s.on_key(press(KeyCode::Left), &v);
        assert_eq!(
            calls_of(s.on_key(press(KeyCode::Enter), &v)),
            vec![SettingsCall::Composio(ComposioCall::Remove)]
        );
    }

    #[test]
    fn triggers_turn_on_at_once_and_off_only_after_a_question() {
        let v = view_at(12, false);
        // Off and linked: `g` turns them on, once.
        let mut s = composio_open(true, false, true);
        assert_eq!(
            calls_of(s.on_key(press(KeyCode::Char('g')), &v)),
            vec![SettingsCall::Composio(ComposioCall::SetTriggers(true))]
        );
        assert_eq!(
            s.on_key(press(KeyCode::Char('g')), &v),
            Some(SettingsEffect::Handled)
        );
        // On: `g` asks first, in the app's words, starting on Go back.
        let mut s = composio_open(true, true, true);
        s.on_key(press(KeyCode::Char('g')), &v);
        let Some(Overlay::Confirm(confirm)) = s.overlay.as_ref() else {
            panic!("no question")
        };
        assert_eq!(confirm.title, crate::composio::OFF_TITLE);
        assert_eq!(confirm.body, crate::composio::OFF_BODY);
        s.on_key(press(KeyCode::Left), &v);
        assert_eq!(
            calls_of(s.on_key(press(KeyCode::Enter), &v)),
            vec![SettingsCall::Composio(ComposioCall::SetTriggers(false))]
        );
        // Not linked: nothing to switch. Below level 12: no triggers at all.
        let mut s = composio_open(true, false, false);
        assert!(calls_of(s.on_key(press(KeyCode::Char('g')), &v)).is_empty());
        let mut s = composio_open(true, false, true);
        assert!(calls_of(s.on_key(press(KeyCode::Char('g')), &view_at(11, false))).is_empty());
        // No key: no triggers either (the app shows them only with a key).
        let mut s = composio_open(false, false, true);
        assert!(calls_of(s.on_key(press(KeyCode::Char('g')), &v)).is_empty());
    }

    #[test]
    fn a_remote_session_sees_composio_and_changes_nothing() {
        let remote = view_at(12, true);
        let mut s = composio_open(true, true, true);
        for ch in ['s', 't', 'x', 'g'] {
            assert_eq!(
                s.on_key(press(KeyCode::Char(ch)), &remote),
                Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()))
            );
        }
        assert!(s.overlay.is_none());
    }

    #[test]
    fn tools_r_refreshes_connected_models_only_at_api_level_32() {
        let mut s = Settings::default();
        s.section = Section::Tools;
        s.apply(SettingsResult::Tools(Ok(vec![
            tool(AdapterKind::ClaudeCode, HarnessState::Connected, true),
            tool(AdapterKind::Codex, HarnessState::NotConnected, false),
        ])));

        // Below API level 32: `r` falls back to reloading the tools list.
        assert_eq!(
            calls_of(s.on_key(press(KeyCode::Char('r')), &view_at(31, false))),
            vec![SettingsCall::LoadTools]
        );
        s.latch = None;

        // At API level 32 on a connected tool: `r` requests RefreshModels.
        let v32 = view_at(crate::models::MODEL_CATALOG_API_LEVEL, false);
        assert_eq!(
            calls_of(s.on_key(press(KeyCode::Char('r')), &v32)),
            vec![SettingsCall::RefreshModels {
                harness: AdapterKind::ClaudeCode
            }]
        );

        // Answer clears busy_tool and sets a notice.
        let applied = s.apply(SettingsResult::Models {
            harness: AdapterKind::ClaudeCode,
            result: Ok(vec![]),
        });
        assert!(s.busy_tool.is_none());
        assert_eq!(applied.notice.as_deref(), Some("Models refreshed."));

        // On a not-connected tool: `r` reloads the tools list rather than RefreshModels.
        s.on_key(press(KeyCode::Down), &v32);
        s.latch = None;
        assert_eq!(
            calls_of(s.on_key(press(KeyCode::Char('r')), &v32)),
            vec![SettingsCall::LoadTools]
        );
    }

    #[test]
    fn export_path_prefills_and_resolves_relative_paths_to_absolute() {
        let cwd = std::env::current_dir().unwrap();
        let prefill = default_export_path(Some("Acme SaaS"));
        let prefill_path = std::path::Path::new(&prefill);
        assert!(prefill_path.is_absolute());
        assert_eq!(prefill_path, cwd.join("acme-saas.zerohead.tar.gz"));

        let resolved_rel = resolve_export_path("out/bundle.zerohead.tar.gz");
        assert!(std::path::Path::new(&resolved_rel).is_absolute());
        assert_eq!(
            std::path::Path::new(&resolved_rel),
            cwd.join("out/bundle.zerohead.tar.gz")
        );

        let abs_input = cwd.join("already-abs.zerohead.tar.gz");
        let abs_str = abs_input.display().to_string();
        assert_eq!(resolve_export_path(&abs_str), abs_str);
    }

    #[test]
    fn chat_bridge_is_gated_at_api_level_39_and_handles_toggle_and_unpair() {
        use zerohead_core::{ChatBridgeConfig, ChatChannelStatus, ChatConnectionState};

        assert!(
            !overview_rows(&view_at(CHAT_BRIDGE_API_LEVEL - 1, false))
                .iter()
                .any(|(section, _)| *section == Section::ChatBridge)
        );
        assert!(
            overview_rows(&view_at(CHAT_BRIDGE_API_LEVEL, false))
                .iter()
                .any(|(section, _)| *section == Section::ChatBridge)
        );

        let mut s = Settings::default();
        let old = view_at(CHAT_BRIDGE_API_LEVEL - 1, false);
        assert!(
            !s.open_calls(Section::Overview, &old)
                .contains(&SettingsCall::LoadChat)
        );

        let cur = view_at(CHAT_BRIDGE_API_LEVEL, false);
        assert!(
            s.open_calls(Section::ChatBridge, &cur)
                .contains(&SettingsCall::LoadChat)
        );
        s.section = Section::ChatBridge;

        let status = ChatBridgeStatus {
            channels: vec![ChatChannelStatus {
                platform: ChatPlatform::Telegram,
                state: ChatConnectionState::Connected,
                token_set: true,
                bot_label: Some("@zerohead_bot".into()),
                paired: true,
                paired_label: Some("@alice".into()),
                config: ChatBridgeConfig::default(),
                last_connected_at: Some(1_000),
                last_error: None,
                pairing_expires_at: None,
                hook_url: None,
                voice_api_key_set: false,
            }],
        };
        s.apply(SettingsResult::ChatStatus(Ok(Box::new(status))));

        // Toggle Titles only (`t`) locally emits ChatSetOptions.
        let calls = calls_of(s.on_key(press(KeyCode::Char('t')), &cur));
        assert_eq!(calls.len(), 1);
        assert!(matches!(
            &calls[0],
            SettingsCall::ChatSetOptions(p)
                if p.platform == ChatPlatform::Telegram && p.config.titles_only
        ));
        s.chat_busy = false;
        s.latch = None;

        // Remote session cannot toggle Titles only.
        let remote = view_at(CHAT_BRIDGE_API_LEVEL, true);
        let eff = s.on_key(press(KeyCode::Char('t')), &remote);
        assert_eq!(eff, Some(SettingsEffect::Notice(ON_THE_COMPUTER.into())));

        // Unpair (`u`) opens confirmation (focused on Cancel by default), Left + Enter confirms.
        assert_eq!(
            s.on_key(press(KeyCode::Char('u')), &remote),
            Some(SettingsEffect::Handled)
        );
        assert!(matches!(s.overlay, Some(Overlay::Confirm(_))));
        s.on_key(press(KeyCode::Left), &remote);
        let confirm_calls = calls_of(s.on_key(press(KeyCode::Enter), &remote));
        assert_eq!(
            confirm_calls,
            vec![SettingsCall::ChatUnpair(ChatPlatform::Telegram)]
        );
    }

    #[test]
    fn chat_bridge_cycles_voice_target_locally_and_refuses_remotely() {
        use zerohead_core::{ChatBridgeConfig, ChatChannelStatus, ChatConnectionState};

        let make_status = |voice_target: ChatVoiceTarget| ChatBridgeStatus {
            channels: vec![ChatChannelStatus {
                platform: ChatPlatform::Telegram,
                state: ChatConnectionState::Connected,
                token_set: true,
                bot_label: Some("@zerohead_bot".into()),
                paired: true,
                paired_label: Some("@alice".into()),
                config: ChatBridgeConfig {
                    voice_target,
                    ..ChatBridgeConfig::default()
                },
                last_connected_at: Some(1_000),
                last_error: None,
                pairing_expires_at: None,
                hook_url: None,
                voice_api_key_set: false,
            }],
        };

        let mut s = Settings {
            section: Section::ChatBridge,
            ..Settings::default()
        };
        s.apply(SettingsResult::ChatStatus(Ok(Box::new(make_status(
            ChatVoiceTarget::Task,
        )))));

        // Hidden/ignored below CHAT_VOICE_NOTES_API_LEVEL.
        let old = view_at(CHAT_VOICE_NOTES_API_LEVEL - 1, false);
        assert_eq!(s.on_key(press(KeyCode::Char('v')), &old), None);
        assert_eq!(s.on_key(press(KeyCode::Char('c')), &old), None);

        // Toggle `voice_confirm_first` locally via `c`.
        let local = view_at(CHAT_VOICE_NOTES_API_LEVEL, false);
        let confirm_calls = calls_of(s.on_key(press(KeyCode::Char('c')), &local));
        assert_eq!(confirm_calls.len(), 1);
        assert!(matches!(
            &confirm_calls[0],
            SettingsCall::ChatSetOptions(p)
                if p.platform == ChatPlatform::Telegram && !p.config.voice_confirm_first
        ));
        s.chat_busy = false;
        s.latch = None;

        // Cycles Task -> Note -> NoteAndTask -> Task locally.
        for expected in [
            ChatVoiceTarget::Note,
            ChatVoiceTarget::NoteAndTask,
            ChatVoiceTarget::Task,
        ] {
            let calls = calls_of(s.on_key(press(KeyCode::Char('v')), &local));
            assert_eq!(calls.len(), 1);
            assert!(matches!(
                &calls[0],
                SettingsCall::ChatSetOptions(p)
                    if p.platform == ChatPlatform::Telegram && p.config.voice_target == expected
            ));
            s.chat_busy = false;
            s.latch = None;
            s.apply(SettingsResult::ChatStatus(Ok(Box::new(make_status(
                expected,
            )))));
        }

        // Refused remotely with ON_THE_COMPUTER notice.
        let remote = view_at(CHAT_VOICE_NOTES_API_LEVEL, true);
        assert_eq!(
            s.on_key(press(KeyCode::Char('v')), &remote),
            Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()))
        );
        assert_eq!(
            s.on_key(press(KeyCode::Char('c')), &remote),
            Some(SettingsEffect::Notice(ON_THE_COMPUTER.into()))
        );
    }

    #[test]
    fn overview_rows_are_grouped_to_match_settings_sections() {
        let v = view_at(CHAT_BRIDGE_API_LEVEL, false);
        let rows = overview_rows(&v);
        let groups: Vec<SettingsGroup> = rows.iter().map(|(s, _)| s.group()).collect();
        assert_eq!(
            groups,
            vec![
                SettingsGroup::General,
                SettingsGroup::Company,
                SettingsGroup::Tools,
                SettingsGroup::Tools,
                SettingsGroup::Tools,
                SettingsGroup::Notifications,
                SettingsGroup::Devices,
                SettingsGroup::Devices,
                SettingsGroup::Devices,
                SettingsGroup::Devices,
            ]
        );
        let keys: HashSet<char> = rows.iter().map(|(_, k)| *k).collect();
        assert_eq!(keys.len(), rows.len());
    }
}
