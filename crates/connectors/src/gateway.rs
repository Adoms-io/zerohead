//! The gateway: which connector tools one agent sees, and what happens when it calls one.
//!
//! The order of a call is fixed. Everything that can be decided without the outside server
//! is decided first, so a refused call never leaves this computer:
//!
//! 1. the name must be a connector tool name that leads to a connector of this company;
//! 2. the connector must be switched on;
//! 3. the agent must hold a grant that covers the tool;
//! 4. the arguments must be a JSON object within the size limit, and must not repeat a
//!    credential of any of the company's connectors;
//! 5. a tool that needs approval stops here, unless the owner approved this exact call;
//! 6. an approved call is claimed: the caller marks the approval used, in one step that
//!    fails if it was already used, and the call goes no further if it fails;
//! 7. only then: connect, read the tool list, and call the tool if the server still lists it.
//!
//! Every path ends in a [`CallReport`], which always carries a [`CallRecord`].

use std::future::Future;
use std::io;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::catalog::{
    Catalog, ExposedTool, ToolOutput, arguments_digest, expose, output, summarise, summarise_text,
};
use crate::composio::ComposioClient;
use crate::config::{Access, Connector, Limits, exposed_name, split_exposed};
use crate::secret::{Redactor, Shape};
use crate::upstream::{Failure, FailureKind, Stage, Upstream};

const MAX_SHOWN_NAME: usize = 64;

#[derive(Debug, Error)]
pub enum GatewayError {
    #[error("the client for outside servers could not be set up: {0}")]
    Setup(String),
}

/// One agent's request to call a connector tool, as it arrived at the tool endpoint.
#[derive(Debug, Clone, PartialEq)]
pub struct CallRequest {
    /// Who is calling. The server takes this from the run's token, never from the agent.
    pub agent_id: String,
    /// The exposed name, `x_<slug>_<tool>`, exactly as the agent sent it.
    pub tool: String,
    /// The arguments as the agent sent them.
    pub arguments: Value,
}

/// Why a call was refused without contacting the outside server, or after finding that the
/// server does not have the tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Denial {
    /// Not a connector tool name, no such connector, or the server does not list the tool.
    UnknownTool,
    /// The owner switched the connector off.
    ConnectorOff,
    /// The owner disabled this tool on the connector.
    ToolDisabled,
    /// The agent holds no grant that covers this tool.
    NotGranted,
    /// The arguments are not a JSON object, are larger than the limit, or repeat a
    /// connector's credential.
    BadArguments,
    /// An approved call whose arguments no longer match what was approved, or which does not
    /// describe a tool of the connector it names.
    ApprovalMismatch,
    /// An approved call whose approval could not be claimed: it was already used.
    ApprovalUsed,
}

/// What the server needs to ask the owner, and later to make the call. It can be stored as
/// JSON and handed back to [`Gateway::call_approved`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub agent_id: String,
    pub connector_id: String,
    /// The connector's name, for the approval card.
    pub connector_name: String,
    /// The tool's name on the outside server.
    pub tool: String,
    /// The name the agent used.
    pub exposed_name: String,
    /// The exact arguments. Approving means approving these and no others.
    pub arguments: Value,
    /// [`arguments_digest`] of `arguments`, for matching a repeated call to an approval. No
    /// arguments, `null` and `{}` have the same digest.
    pub arguments_digest: String,
    /// A short, redacted picture of the arguments, for the approval card.
    pub arguments_summary: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CallOutcome {
    /// The outside tool ran. Its own errors are inside, as `is_error`.
    Completed(ToolOutput),
    /// The call was refused. Nothing was sent to the outside tool.
    Denied(Denial),
    /// The tool needs the owner's approval. Nothing was sent to the outside server.
    NeedsApproval(ApprovalRequest),
    /// The outside server could not be reached, did not answer properly, took too long, or
    /// the call was cancelled.
    Failed(Failure),
}

impl CallOutcome {
    /// The text to hand the agent, and whether it is an error (`isError`). The wording never
    /// tells an agent whether a tool exists but is not granted.
    pub fn for_agent(&self) -> (String, bool) {
        match self {
            Self::Completed(out) => (out.text.clone(), out.is_error),
            Self::Denied(Denial::BadArguments) => (
                "The arguments were refused: they must be a JSON object within the size limit, \
                 and must not contain a connector's credential."
                    .to_owned(),
                true,
            ),
            Self::Denied(Denial::ApprovalUsed) => (
                "The owner's approval for this call was already used, so the call was not made. \
                 If it is still needed, ask again."
                    .to_owned(),
                true,
            ),
            Self::Denied(Denial::ApprovalMismatch) => (
                "This call does not match what the owner approved, so it was not made.".to_owned(),
                true,
            ),
            Self::Denied(_) => ("That is not a tool you can use.".to_owned(), true),
            Self::NeedsApproval(_) => (
                "This call needs the owner's approval. It has not been made.".to_owned(),
                true,
            ),
            Self::Failed(failure) => {
                let text = if failure.detail.ends_with('.') {
                    format!("The connector did not complete the call: {failure}")
                } else {
                    format!("The connector did not complete the call: {failure}.")
                };
                (text, true)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallStatus {
    /// The tool ran and reported success.
    Ok,
    /// The tool ran and reported an error of its own.
    ToolError,
    Denied,
    NeedsApproval,
    Failed,
    TimedOut,
    Cancelled,
}

/// What the server stores about one attempted call. Nothing in it is a credential, and the
/// arguments and result are only summaries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallRecord {
    pub agent_id: String,
    /// The name the agent used, as one line, cut to 64 bytes.
    pub exposed_name: String,
    /// Unset when the name led to no connector.
    pub connector_id: Option<String>,
    /// The tool's name on the outside server. Unset when the name led to no connector.
    pub tool: Option<String>,
    /// Unix time in milliseconds.
    pub started_at_ms: i64,
    pub duration_ms: u64,
    pub status: CallStatus,
    /// Why it was denied or failed.
    pub detail: Option<String>,
    /// The call ran on the owner's approval.
    pub approved: bool,
    pub arguments_digest: String,
    pub arguments_summary: String,
    /// The start of the result. Unset when the tool did not run.
    pub result_summary: Option<String>,
    pub result_bytes: Option<u64>,
}

/// The answer to a call: what happened, and the record of it.
#[derive(Debug, Clone, PartialEq)]
pub struct CallReport {
    pub outcome: CallOutcome,
    pub record: CallRecord,
}

/// A connector whose tools could not be listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub connector_id: String,
    pub failure: Failure,
}

/// The connector tools one agent sees.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Listing {
    pub tools: Vec<ExposedTool>,
    /// Connectors that brought no tools this time, and why. The listing still succeeds.
    pub problems: Vec<Problem>,
    /// Tools left out because the agent already has as many as one agent may see.
    pub dropped: usize,
}

/// Connects to outside MCP servers for one install. It holds no connector, grant or
/// credential: those arrive with every request, as an [`Access`]. It owns two threads, on
/// which all the talking to outside servers happens; they stop when the last copy of the
/// gateway is dropped.
#[derive(Debug, Clone)]
pub struct Gateway {
    upstream: Upstream,
    limits: Limits,
}

impl Gateway {
    pub fn new(limits: Limits) -> Result<Self, GatewayError> {
        let upstream = Upstream::new(limits.clone()).map_err(GatewayError::Setup)?;
        Ok(Self { upstream, limits })
    }

    #[cfg(feature = "test-support")]
    pub fn with_composio_base_url(
        limits: Limits,
        composio_base_url: String,
    ) -> Result<Self, GatewayError> {
        let upstream = Upstream::with_composio_base_url(limits.clone(), composio_base_url)
            .map_err(GatewayError::Setup)?;
        Ok(Self { upstream, limits })
    }

    pub fn composio_client(&self) -> ComposioClient {
        self.upstream.composio_client()
    }

    /// The `composio` program used when a connector was signed in through the CLI.
    pub fn set_composio_cli_program(&self, path: std::path::PathBuf) {
        self.upstream.set_composio_cli_program(path);
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// Everything a connector's server offers right now, for the owner's settings screen:
    /// the tools that can be exposed, and the ones refused with the reason. It is for a
    /// connector that may not be saved yet, so it knows only that connector's credential and
    /// redacts that one; what it returns is for the owner, not for agents. Agents' listings
    /// ([`Gateway::tools_for`]) redact the credentials of all the company's connectors.
    pub async fn inspect(
        &self,
        connector: &Connector,
        cancel: &CancellationToken,
    ) -> Result<Catalog, Failure> {
        let redactor = Redactor::new(connector.credential());
        self.upstream.catalog(connector, &redactor, cancel).await
    }

    /// Lists a Composio connector's tools at its pinned version, optionally filtered by `search`.
    pub async fn inspect_search(
        &self,
        connector: &Connector,
        search: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<Catalog, Failure> {
        let redactor = Redactor::new(connector.credential());
        self.upstream
            .catalog_filtered(
                connector,
                None,
                search.map(str::to_owned),
                &redactor,
                cancel,
            )
            .await
    }

    /// The tools `agent_id` may see, from every connector it holds a grant on. Connectors
    /// are asked at the same time, each under its own time limits, so one that hangs costs
    /// its own tools and nothing else.
    pub async fn tools_for(
        &self,
        access: &Access,
        agent_id: &str,
        cancel: &CancellationToken,
    ) -> Listing {
        let redactor = access.redactor();
        let mut reachable: Vec<&Connector> = access
            .connectors()
            .iter()
            .filter(|c| c.config().enabled && access.reaches(agent_id, &c.config().id))
            .collect();
        reachable.sort_by(|a, b| a.config().slug.cmp(&b.config().slug));
        let catalogs = join_all(reachable.iter().map(|connector| {
            let filter = if connector.composio().is_some() {
                access.granted_tool_names(agent_id, &connector.config().id)
            } else {
                None
            };
            self.upstream
                .catalog_filtered(connector, filter, None, &redactor, cancel)
        }))
        .await;

        let mut listing = Listing::default();
        for (connector, catalog) in reachable.into_iter().zip(catalogs) {
            let config = connector.config();
            let catalog = match catalog {
                Ok(catalog) => catalog,
                Err(failure) => {
                    listing.problems.push(Problem {
                        connector_id: config.id.clone(),
                        failure,
                    });
                    continue;
                }
            };
            for tool in &catalog.tools {
                if !config.is_tool_enabled(&tool.name)
                    || !access.allows(agent_id, &config.id, &tool.name)
                {
                    continue;
                }
                let Some(tool) = expose(config, tool, access.outside_calls_need_approval()) else {
                    continue;
                };
                if listing.tools.len() < self.limits.max_tools_per_agent {
                    listing.tools.push(tool);
                } else {
                    listing.dropped += 1;
                }
            }
        }
        listing
    }

    /// Handles one call from an agent. See the module text for the order of checks.
    pub async fn call(
        &self,
        access: &Access,
        request: CallRequest,
        cancel: &CancellationToken,
    ) -> CallReport {
        // No arguments means an empty object, here and in everything derived from them.
        let arguments = match request.arguments {
            Value::Null => Value::Object(Map::new()),
            given => given,
        };
        let mut attempt = Attempt::start(
            access,
            &self.limits,
            &request.agent_id,
            &request.tool,
            &arguments,
        );
        // No tool is ever listed under a name that repeats a credential, so a call by such a
        // name is a guess, and nothing of it may travel further.
        if attempt.redactor.finds(&request.tool) {
            return attempt.denied(Denial::UnknownTool, "the name repeats a credential");
        }
        let Some((slug, tool)) = split_exposed(&request.tool) else {
            return attempt.denied(Denial::UnknownTool, "not a connector tool name");
        };
        let Some(connector) = access.by_slug(slug) else {
            return attempt.denied(Denial::UnknownTool, "no connector has this short name");
        };
        let call = Call {
            connector,
            agent_id: &request.agent_id,
            tool,
            exposed_name: &request.tool,
            arguments,
            approved: false,
        };
        match self.check(access, call, &mut attempt) {
            Ok(ready) => self.execute(ready, &mut attempt, cancel).await,
            Err(report) => *report,
        }
    }

    /// Makes a call the owner approved. `approved` is the [`ApprovalRequest`] that
    /// [`Gateway::call`] returned, as the server stored it. Only the approval rule is
    /// skipped: the connector must still be on, the grant must still stand, and the
    /// arguments must still match their digest. Agents never reach this: the tool endpoint
    /// only ever calls [`Gateway::call`].
    ///
    /// **An approval makes at most one call.** Once every check that needs no outside server
    /// has passed, and before the outside server is contacted, the gateway awaits `claim`.
    /// `claim` must mark the approval used in one atomic step that fails if it was already
    /// used (in SQL, `UPDATE ... SET used_at = ? WHERE id = ? AND status = 'approved' AND used_at IS NULL`, true
    /// when one row changed), and answer whether it succeeded. If it answers `false`, for
    /// any reason, nothing is sent and the report is `Denied(ApprovalUsed)`. If it answers
    /// `true` and the call then fails, the approval stays used and the agent must ask again:
    /// a call that might have reached the outside tool is never repeated. `claim` is not run
    /// when an earlier check refuses the call, so a revoked grant does not spend an approval.
    pub async fn call_approved<F, Fut>(
        &self,
        access: &Access,
        approved: &ApprovalRequest,
        claim: F,
        cancel: &CancellationToken,
    ) -> CallReport
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = bool>,
    {
        let mut attempt = Attempt::start(
            access,
            &self.limits,
            &approved.agent_id,
            &approved.exposed_name,
            &approved.arguments,
        );
        attempt.record.approved = true;
        let Some(connector) = access.by_id(&approved.connector_id) else {
            return attempt.denied(Denial::UnknownTool, "the connector no longer exists");
        };
        // The stored request is the server's, but it is checked as if it were not: it must
        // describe a tool this connector can expose, under the name an agent would use.
        let describes_a_tool = !attempt.redactor.finds(&approved.tool)
            && exposed_name(&connector.config().slug, &approved.tool).as_deref()
                == Some(approved.exposed_name.as_str());
        if !describes_a_tool {
            return attempt.denied(
                Denial::ApprovalMismatch,
                "the approval does not describe a tool of this connector",
            );
        }
        if attempt.record.arguments_digest != approved.arguments_digest {
            attempt.note(connector, &approved.tool);
            return attempt.denied(
                Denial::ApprovalMismatch,
                "the arguments are not the ones that were approved",
            );
        }
        let call = Call {
            connector,
            agent_id: &approved.agent_id,
            tool: &approved.tool,
            exposed_name: &approved.exposed_name,
            arguments: approved.arguments.clone(),
            approved: true,
        };
        let ready = match self.check(access, call, &mut attempt) {
            Ok(ready) => ready,
            Err(report) => return *report,
        };
        // A call that is already cancelled spends no approval.
        if cancel.is_cancelled() {
            return attempt.failed(Failure {
                kind: FailureKind::Cancelled,
                stage: Stage::Connect,
                detail: "the call was cancelled".to_owned(),
            });
        }
        if !claim().await {
            return attempt.denied(
                Denial::ApprovalUsed,
                "the approval was already used, or could not be claimed",
            );
        }
        self.execute(ready, &mut attempt, cancel).await
    }

    /// Everything that can be decided without the outside server (steps 2 to 5).
    fn check<'a>(
        &self,
        access: &Access,
        call: Call<'a>,
        attempt: &mut Attempt,
    ) -> Result<Ready<'a>, Box<CallReport>> {
        let config = call.connector.config();
        attempt.note(call.connector, call.tool);
        if !config.enabled {
            return Err(Box::new(
                attempt.denied(Denial::ConnectorOff, "the connector is switched off"),
            ));
        }
        if !config.is_tool_enabled(call.tool) {
            return Err(Box::new(attempt.denied(
                Denial::ToolDisabled,
                "this tool is disabled on the connector",
            )));
        }
        if !access.allows(call.agent_id, &config.id, call.tool) {
            return Err(Box::new(attempt.denied(
                Denial::NotGranted,
                "the agent holds no grant for this tool",
            )));
        }
        let Value::Object(arguments) = call.arguments else {
            return Err(Box::new(
                attempt.denied(Denial::BadArguments, "the arguments are not an object"),
            ));
        };
        if attempt.too_large {
            return Err(Box::new(
                attempt.denied(Denial::BadArguments, "the arguments are too large"),
            ));
        }
        // An agent has no business holding a credential. If one turns up in its arguments it
        // goes nowhere: not to this server, not to another connector's, not into storage.
        if attempt.carries_credential {
            return Err(Box::new(attempt.denied(
                Denial::BadArguments,
                "the arguments repeat a connector's credential",
            )));
        }
        if !call.approved
            && access.outside_calls_need_approval()
            && config.approval.needs_approval(call.tool)
        {
            let request = ApprovalRequest {
                agent_id: call.agent_id.to_owned(),
                connector_id: config.id.clone(),
                connector_name: config.name.clone(),
                tool: call.tool.to_owned(),
                exposed_name: call.exposed_name.to_owned(),
                arguments_digest: attempt.record.arguments_digest.clone(),
                arguments_summary: attempt.record.arguments_summary.clone(),
                arguments: Value::Object(arguments),
            };
            return Err(Box::new(attempt.finish(
                CallOutcome::NeedsApproval(request),
                CallStatus::NeedsApproval,
                Some("the tool needs the owner's approval".to_owned()),
            )));
        }
        Ok(Ready {
            connector: call.connector,
            tool: call.tool,
            arguments,
        })
    }

    /// Step 7: talks to the outside server.
    async fn execute(
        &self,
        ready: Ready<'_>,
        attempt: &mut Attempt,
        cancel: &CancellationToken,
    ) -> CallReport {
        let slug = &ready.connector.config().slug;
        let called = self
            .upstream
            .call(
                ready.connector,
                &attempt.redactor,
                ready.tool,
                ready.arguments,
                cancel,
            )
            .await;
        match called {
            Ok(Some(raw)) => {
                let out = output(slug, &raw, &self.limits, &attempt.redactor);
                attempt.record.result_summary = Some(summarise_text(&out.text, &attempt.redactor));
                attempt.record.result_bytes = Some(out.bytes as u64);
                let status = if out.is_error {
                    CallStatus::ToolError
                } else {
                    CallStatus::Ok
                };
                attempt.finish(CallOutcome::Completed(out), status, None)
            }
            Ok(None) => attempt.denied(Denial::UnknownTool, "the server does not list this tool"),
            Err(failure) => attempt.failed(failure),
        }
    }
}

/// A call that passed every check that needs no outside server.
struct Ready<'a> {
    connector: &'a Connector,
    tool: &'a str,
    arguments: Map<String, Value>,
}

/// A call after its name has led to a connector.
struct Call<'a> {
    connector: &'a Connector,
    agent_id: &'a str,
    tool: &'a str,
    exposed_name: &'a str,
    arguments: Value,
    approved: bool,
}

/// One call in progress: its record so far, and the clock.
struct Attempt {
    record: CallRecord,
    redactor: Redactor,
    /// The arguments contain a credential of one of the company's connectors.
    carries_credential: bool,
    /// The arguments are larger than the limit. Nothing was made of them.
    too_large: bool,
    clock: Instant,
}

impl Attempt {
    fn start(
        access: &Access,
        limits: &Limits,
        agent_id: &str,
        exposed_name: &str,
        arguments: &Value,
    ) -> Self {
        let redactor = access.redactor();
        let shown = redactor
            .show(exposed_name, Shape::Line, MAX_SHOWN_NAME)
            .text;
        let started_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as i64);
        // The size comes first, so that arguments over the limit are never copied, hashed or
        // summarised.
        let too_large = !fits(arguments, limits.max_arguments_bytes);
        let (digest, summary, carries_credential) = if too_large {
            (String::new(), "(too large to show)".to_owned(), false)
        } else {
            (
                arguments_digest(arguments),
                summarise(arguments, &redactor),
                redactor.finds_value(arguments),
            )
        };
        let record = CallRecord {
            agent_id: agent_id.to_owned(),
            exposed_name: shown,
            connector_id: None,
            tool: None,
            started_at_ms,
            duration_ms: 0,
            status: CallStatus::Failed,
            detail: None,
            approved: false,
            arguments_digest: digest,
            arguments_summary: summary,
            result_summary: None,
            result_bytes: None,
        };
        Self {
            record,
            redactor,
            carries_credential,
            too_large,
            clock: Instant::now(),
        }
    }

    /// Records which connector and tool the name led to.
    fn note(&mut self, connector: &Connector, tool: &str) {
        self.record.connector_id = Some(connector.config().id.clone());
        self.record.tool = Some(self.redactor.show(tool, Shape::Line, MAX_SHOWN_NAME).text);
    }

    fn finish(
        &mut self,
        outcome: CallOutcome,
        status: CallStatus,
        detail: Option<String>,
    ) -> CallReport {
        self.record.status = status;
        self.record.detail = detail;
        self.record.duration_ms = self.clock.elapsed().as_millis() as u64;
        CallReport {
            outcome,
            record: self.record.clone(),
        }
    }

    fn denied(&mut self, denial: Denial, why: &str) -> CallReport {
        self.finish(
            CallOutcome::Denied(denial),
            CallStatus::Denied,
            Some(why.to_owned()),
        )
    }

    fn failed(&mut self, failure: Failure) -> CallReport {
        let status = match failure.kind {
            FailureKind::TimedOut => CallStatus::TimedOut,
            FailureKind::Cancelled => CallStatus::Cancelled,
            _ => CallStatus::Failed,
        };
        let detail = Some(failure.detail.clone());
        self.finish(CallOutcome::Failed(failure), status, detail)
    }
}

/// Whether `value` written as JSON is at most `max` bytes, found without building the text.
fn fits(value: &Value, max: usize) -> bool {
    struct Counting {
        left: usize,
    }
    impl io::Write for Counting {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.left = self
                .left
                .checked_sub(buf.len())
                .ok_or_else(|| io::Error::other("over the limit"))?;
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Counting { left: max }, value).is_ok()
}
