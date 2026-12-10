//! Composio (`plan/11`): the install's project key, triggers on or off, and the words the app
//! uses (`web/src/lib/composio.ts`, `ComposioCard.tsx`). The screens are Settings → Composio
//! (`settings.rs`, `settings_ui.rs`), a Composio app in Connectors (`connectors.rs`) and Home's
//! lines (`state.rs`).
//!
//! The project key is typed into a masked field and moved into `composio.set_key`; it is never
//! in this state afterwards. A sign-in link (`composio.connect`'s `redirect_url`) is kept as a
//! [`SignInLink`], which prints as nothing. Only a computer of API level 11 has any of this, and
//! triggers only from level 12.

use zerohead_core::composio::{
    ComposioAccountStatus, ComposioCliInstallParams, ComposioCliStatus, ComposioSetKeyParams,
    ComposioSetKeyResult, ComposioStatus, ComposioTestKeyResult, ComposioToolkit,
};
use zerohead_core::connectors::{ConnectorToolInfo, Credential};
use zerohead_core::rpc::Empty;
use zerohead_core::triggers::{TriggersSetParams, TriggersStatus};

use crate::client::RpcClient;

/// From this level a computer keeps a Composio key (`COMPOSIO_API_LEVEL` in the app).
pub const COMPOSIO_API_LEVEL: u32 = 11;
/// From this level a computer has triggers (`TRIGGERS_API_LEVEL` in the app).
pub const TRIGGERS_API_LEVEL: u32 = 12;
/// From this level a computer can sign in through Composio's CLI (`plan/28`).
pub const COMPOSIO_CLI_API_LEVEL: u32 = 29;

// ---- Calls -----------------------------------------------------------------------

/// The call a `composio.*` press sends that is the install's, not a company's. The key is in
/// `SetKey` and nowhere else.
#[derive(Debug, Clone, PartialEq)]
pub enum ComposioCall {
    Load,
    SetKey(Credential),
    Test,
    Remove,
    /// `composio.set_triggers` (API level 12).
    SetTriggers(bool),
    /// `composio.cli_status` (API level 29).
    CliLoad,
    /// `composio.cli_login`.
    CliLogin,
    /// `composio.cli_logout`. Also cancels a sign-in that is waiting.
    CliLogout,
    /// `composio.cli_install`. `confirm` is the command that was shown.
    CliInstall(String),
}

/// What a call was, without the key, for its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposioAsked {
    Load,
    SetKey,
    Test,
    Remove,
    SetTriggers(bool),
    CliLoad,
    CliLogin,
    CliLogout,
    CliInstall,
}

impl ComposioCall {
    pub fn asked(&self) -> ComposioAsked {
        match self {
            ComposioCall::Load => ComposioAsked::Load,
            ComposioCall::SetKey(_) => ComposioAsked::SetKey,
            ComposioCall::Test => ComposioAsked::Test,
            ComposioCall::Remove => ComposioAsked::Remove,
            ComposioCall::SetTriggers(on) => ComposioAsked::SetTriggers(*on),
            ComposioCall::CliLoad => ComposioAsked::CliLoad,
            ComposioCall::CliLogin => ComposioAsked::CliLogin,
            ComposioCall::CliLogout => ComposioAsked::CliLogout,
            ComposioCall::CliInstall(_) => ComposioAsked::CliInstall,
        }
    }
}

/// Every install-level answer: the status, and for Test whether Composio took the key.
#[derive(Debug, Clone, PartialEq)]
pub struct ComposioAnswer {
    pub status: ComposioStatus,
    pub test_ok: Option<bool>,
    pub cli: Option<Box<ComposioCliStatus>>,
}

pub async fn execute(client: &RpcClient, call: ComposioCall) -> Result<ComposioAnswer, String> {
    let plain = |status: ComposioStatus| ComposioAnswer {
        status,
        test_ok: None,
        cli: None,
    };
    let cli_answer = |cli: ComposioCliStatus| ComposioAnswer {
        status: ComposioStatus::default(),
        test_ok: None,
        cli: Some(Box::new(cli)),
    };
    let answer = match call {
        ComposioCall::Load => client.call("composio.status", &Empty {}).await.map(plain),
        ComposioCall::SetKey(api_key) => client
            .call::<_, ComposioSetKeyResult>("composio.set_key", &ComposioSetKeyParams { api_key })
            .await
            .map(|r| plain(r.status)),
        ComposioCall::Test => client
            .call::<_, ComposioTestKeyResult>("composio.test_key", &Empty {})
            .await
            .map(|r| ComposioAnswer {
                status: r.status,
                test_ok: Some(r.ok),
                cli: None,
            }),
        ComposioCall::Remove => client
            .call("composio.remove_key", &Empty {})
            .await
            .map(plain),
        ComposioCall::SetTriggers(on) => client
            .call("composio.set_triggers", &TriggersSetParams { on })
            .await
            .map(plain),
        ComposioCall::CliLoad => client
            .call("composio.cli_status", &Empty {})
            .await
            .map(cli_answer),
        ComposioCall::CliLogin => client
            .call("composio.cli_login", &Empty {})
            .await
            .map(cli_answer),
        ComposioCall::CliLogout => client
            .call("composio.cli_logout", &Empty {})
            .await
            .map(cli_answer),
        ComposioCall::CliInstall(confirm) => client
            .call(
                "composio.cli_install",
                &ComposioCliInstallParams { confirm },
            )
            .await
            .map(cli_answer),
    };
    answer.map_err(crate::format_tui_error)
}

// ---- The sign-in link ----------------------------------------------------------------

/// The Connect Link `composio.connect` answered: the page where the owner signs in to the app.
/// It is drawn whole so it can be copied into a browser, and is otherwise kept out of sight: it
/// prints as nothing, and it is dropped when the sign-in ends or the owner leaves the page.
#[derive(Clone, PartialEq, Eq)]
pub struct SignInLink(String);

impl SignInLink {
    pub fn new(url: String) -> Self {
        Self(url)
    }

    /// The address, for drawing it on the app's page and nowhere else.
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SignInLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SignInLink(..)")
    }
}

// ---- Words (`web/src/lib/composio.ts`, `ComposioCard.tsx`) ---------------------------

pub fn describe_account_status(status: ComposioAccountStatus) -> &'static str {
    match status {
        ComposioAccountStatus::Active => "Connected",
        ComposioAccountStatus::Pending => "Waiting for sign-in",
        ComposioAccountStatus::Expired => "Sign-in expired",
        ComposioAccountStatus::Failed => "Sign-in not finished",
        ComposioAccountStatus::Disconnected => "Disconnected",
    }
}

pub fn has_newer_version(pinned: &str, latest: Option<&str>) -> bool {
    latest.is_some_and(|l| !l.trim().is_empty() && l.trim() != pinned.trim())
}

/// A count with the app's thousands separators: 12,345.
fn grouped(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 { format!("-{out}") } else { out }
}

pub fn describe_monthly_calls(count: i64) -> String {
    match count {
        ..=0 => "No Composio calls this month".into(),
        1 => "1 Composio call this month".into(),
        n => format!("{} Composio calls this month", grouped(n)),
    }
}

/// An app that signs in with an API key rather than Composio's own OAuth sign-in.
pub fn toolkit_needs_api_key(toolkit: &ComposioToolkit) -> bool {
    let managed_oauth = toolkit
        .managed_auth_schemes
        .iter()
        .any(|s| s.eq_ignore_ascii_case("OAUTH2") || s.eq_ignore_ascii_case("OAUTH1"));
    !managed_oauth
        && toolkit
            .auth_schemes
            .iter()
            .any(|s| s.eq_ignore_ascii_case("API_KEY"))
}

/// Read-only tools first, then by name.
pub fn sort_tools_read_only_first(tools: &[ConnectorToolInfo]) -> Vec<ConnectorToolInfo> {
    let mut sorted = tools.to_vec();
    sorted.sort_by(|a, b| b.read_only.cmp(&a.read_only).then(a.name.cmp(&b.name)));
    sorted
}

pub const COMPOSIO_DIRECT_API_LEVEL: u32 = 27;

/// The apps shown in Add connector: featured first, then the rest (`plan/26`).
pub fn shown_toolkits<'a>(
    toolkits: &'a [ComposioToolkit],
    search: &str,
) -> Vec<&'a ComposioToolkit> {
    let _ = search;
    toolkits
        .iter()
        .filter(|t| t.featured)
        .chain(toolkits.iter().filter(|t| !t.featured))
        .collect()
}

/// "Set", "Not set", or "Checking…" before the first answer.
pub fn key_state_words(status: Option<&ComposioStatus>) -> &'static str {
    match status {
        None => "Checking…",
        Some(s) if s.key.set => "Set",
        Some(_) => "Not set",
    }
}

/// The triggers paragraph of Settings → Composio.
pub fn triggers_words(triggers: &TriggersStatus) -> &'static str {
    if triggers.on {
        "Triggers are on. Composio sends events, such as a new email, to zerohead Connect, which keeps them encrypted for this computer until it takes them."
    } else if triggers.linked {
        "Triggers are off. Turned on, Composio sends events, such as a new email, to zerohead Connect, which keeps them encrypted for this computer. Add triggers on each app's page."
    } else {
        "Triggers need this computer linked to zerohead Connect, which receives events while it sleeps. Link it in Settings → Remote access first."
    }
}

pub const INTRO: &str = "Connect Gmail, Google Calendar, Slack, GitHub, Linear, Notion and other apps through your own Composio project. zerohead seals your project key on this computer and never sends it back to the app.";
pub const REMOTE_NOTE: &str = "Do this on the computer itself. You can see whether a key is set from here, and not change it.";
pub const KEY_HINT: &str =
    "Typed once. Verified with Composio, then sealed on this computer and never shown again.";
pub const REMOVE_TITLE: &str = "Remove the Composio key?";
pub const REMOVE_BODY: &str =
    "Agents will not be able to run Composio tools until you save a key again.";
pub const OFF_TITLE: &str = "Turn off triggers?";
pub const OFF_BODY: &str = "Composio stops sending events to this computer, and events waiting at zerohead Connect are dropped. Your triggers stay, and work again when you turn triggers back on.";
/// The Add connector sheet without a key.
pub const NO_KEY: &str = "Connect Gmail, Google Calendar, Slack, GitHub, Linear, Notion and other apps through your own Composio project. Save your Composio API key in Settings first.";
/// An app that takes an API key: the field's hint.
pub const APP_KEY_HINT: &str =
    "Typed once. Sent to Composio to connect this app and never stored by zerohead.";

#[cfg(test)]
mod tests {
    use super::*;

    fn toolkit(slug: &str, featured: bool, auth: &[&str], managed: &[&str]) -> ComposioToolkit {
        ComposioToolkit {
            slug: slug.into(),
            name: slug.into(),
            description: String::new(),
            auth_schemes: auth.iter().map(|s| (*s).into()).collect(),
            managed_auth_schemes: managed.iter().map(|s| (*s).into()).collect(),
            latest_version: None,
            featured,
        }
    }

    fn tool(name: &str, read_only: bool) -> ConnectorToolInfo {
        ConnectorToolInfo {
            name: name.into(),
            exposed_name: format!("x_app_{name}"),
            description: String::new(),
            needs_approval: true,
            read_only,
        }
    }

    #[test]
    fn the_words_are_the_apps() {
        assert_eq!(
            describe_account_status(ComposioAccountStatus::Failed),
            "Sign-in not finished"
        );
        assert_eq!(
            describe_account_status(ComposioAccountStatus::Expired),
            "Sign-in expired"
        );
        assert_eq!(describe_monthly_calls(0), "No Composio calls this month");
        assert_eq!(describe_monthly_calls(1), "1 Composio call this month");
        assert_eq!(
            describe_monthly_calls(1234567),
            "1,234,567 Composio calls this month"
        );
        assert_eq!(describe_monthly_calls(999), "999 Composio calls this month");
        assert!(has_newer_version("20250101", Some("20250201")));
        assert!(!has_newer_version("20250101", Some(" 20250101 ")));
        assert!(!has_newer_version("20250101", Some("  ")));
        assert!(!has_newer_version("20250101", None));
        assert_eq!(key_state_words(None), "Checking…");
    }

    #[test]
    fn an_app_takes_an_api_key_only_without_managed_oauth() {
        assert!(toolkit_needs_api_key(&toolkit(
            "x",
            false,
            &["API_KEY"],
            &[]
        )));
        assert!(!toolkit_needs_api_key(&toolkit(
            "x",
            false,
            &["API_KEY", "OAUTH2"],
            &["oauth2"]
        )));
        assert!(!toolkit_needs_api_key(&toolkit(
            "x",
            false,
            &["OAUTH2"],
            &[]
        )));
    }

    #[test]
    fn featured_apps_come_first_and_a_search_shows_every_answer() {
        let list = vec![
            toolkit("zoho", false, &[], &[]),
            toolkit("gmail", true, &[], &[]),
        ];
        let shown: Vec<_> = shown_toolkits(&list, "").iter().map(|t| &t.slug).collect();
        assert_eq!(shown, ["gmail", "zoho"]);
        assert_eq!(shown_toolkits(&list, "zo").len(), 2);
        let plain = vec![toolkit("zoho", false, &[], &[])];
        assert_eq!(shown_toolkits(&plain, "").len(), 1);
    }

    #[test]
    fn read_only_tools_come_first_then_by_name() {
        let sorted = sort_tools_read_only_first(&[
            tool("SEND", false),
            tool("LIST", true),
            tool("ADD", false),
            tool("GET", true),
        ]);
        let names: Vec<_> = sorted.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["GET", "LIST", "ADD", "SEND"]);
    }

    #[test]
    fn a_sign_in_link_prints_as_nothing() {
        let address = ["https://example.test/link", "made-up-session"].join("/");
        let link = SignInLink::new(address.clone());
        assert!(!format!("{link:?}").contains("made-up-session"));
        assert_eq!(link.reveal(), address);
    }
}
