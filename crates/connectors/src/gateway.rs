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
//! 6. only then: connect, read the tool list, and call the tool if the server still lists it.
//!
//! Every path ends in a [`CallReport`], which always carries a [`CallRecord`].

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::catalog::{
    Catalog, ExposedTool, ToolOutput, arguments_digest, expose, output, summarise, summarise_text,
};
use crate::config::{Access, Connector, Limits, split_exposed};
use crate::secret::{Redactor, clean_line, cut};
use crate::upstream::{Failure, FailureKind, Upstream};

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
    /// The agent holds no grant that covers this tool.
    NotGranted,
    /// The arguments are not a JSON object, are larger than the limit, or repeat a
    /// connector's credential.
    BadArguments,
    /// An approved call whose arguments no longer match what was approved.
    ApprovalMismatch,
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
    /// [`arguments_digest`] of `arguments`, for matching a repeated call to an approval.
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
            Self::Denied(_) => ("That is not a tool you can use.".to_owned(), true),
            Self::NeedsApproval(_) => (
                "This call needs the owner's approval. It has not been made.".to_owned(),
                true,
            ),
            Self::Failed(failure) => (
                format!("The connector did not complete the call: {failure}."),
                true,
            ),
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

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// Everything a connector's server offers right now, for the owner's settings screen:
    /// the tools that can be exposed, and the ones refused with the reason.
    pub async fn inspect(
        &self,
        connector: &Connector,
        cancel: &CancellationToken,
    ) -> Result<Catalog, Failure> {
        let redactor = Redactor::new(connector.credential());
        self.upstream.catalog(connector, &redactor, cancel).await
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
        let catalogs = join_all(
            reachable
                .iter()
                .map(|connector| self.upstream.catalog(connector, &redactor, cancel)),
        )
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
                if !access.allows(agent_id, &config.id, &tool.name) {
                    continue;
                }
                let Some(tool) = expose(config, tool) else {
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
        let mut attempt = Attempt::start(access, &request.agent_id, &request.tool, &arguments);
        // No tool is ever listed under a name that repeats a credential, so a call by such a
        // name is a guess, and nothing of it may travel further.
        if attempt.redactor.text(&request.tool) != request.tool {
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
        self.run(access, call, &mut attempt, cancel).await
    }

    /// Makes a call the owner approved. `approved` is the [`ApprovalRequest`] that
    /// [`Gateway::call`] returned, as the server stored it. Only the approval rule is
    /// skipped: the connector must still be on, the grant must still stand, and the
    /// arguments must still match their digest. Agents never reach this: the tool endpoint
    /// only ever calls [`Gateway::call`].
    pub async fn call_approved(
        &self,
        access: &Access,
        approved: &ApprovalRequest,
        cancel: &CancellationToken,
    ) -> CallReport {
        let mut attempt = Attempt::start(
            access,
            &approved.agent_id,
            &approved.exposed_name,
            &approved.arguments,
        );
        attempt.record.approved = true;
        let Some(connector) = access.by_id(&approved.connector_id) else {
            return attempt.denied(Denial::UnknownTool, "the connector no longer exists");
        };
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
        self.run(access, call, &mut attempt, cancel).await
    }

    async fn run(
        &self,
        access: &Access,
        call: Call<'_>,
        attempt: &mut Attempt,
        cancel: &CancellationToken,
    ) -> CallReport {
        let config = call.connector.config();
        attempt.note(call.connector, call.tool);
        if !config.enabled {
            return attempt.denied(Denial::ConnectorOff, "the connector is switched off");
        }
        if !access.allows(call.agent_id, &config.id, call.tool) {
            return attempt.denied(Denial::NotGranted, "the agent holds no grant for this tool");
        }
        let Value::Object(arguments) = call.arguments else {
            return attempt.denied(Denial::BadArguments, "the arguments are not an object");
        };
        let size = serde_json::to_string(&arguments).map_or(usize::MAX, |text| text.len());
        if size > self.limits.max_arguments_bytes {
            return attempt.denied(Denial::BadArguments, "the arguments are too large");
        }
        // An agent has no business holding a credential. If one turns up in its arguments it
        // goes nowhere: not to this server, not to another connector's, not into storage.
        if attempt.carries_credential {
            return attempt.denied(
                Denial::BadArguments,
                "the arguments repeat a connector's credential",
            );
        }
        if !call.approved && config.approval.needs_approval(call.tool) {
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
            return attempt.finish(
                CallOutcome::NeedsApproval(request),
                CallStatus::NeedsApproval,
                Some("the tool needs the owner's approval".to_owned()),
            );
        }
        let called = self
            .upstream
            .call(
                call.connector,
                &attempt.redactor,
                call.tool,
                arguments,
                cancel,
            )
            .await;
        match called {
            Ok(Some(raw)) => {
                let out = output(&config.slug, &raw, &self.limits, &attempt.redactor);
                attempt.record.result_summary = Some(summarise_text(&out.text));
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
    clock: Instant,
}

impl Attempt {
    fn start(access: &Access, agent_id: &str, exposed_name: &str, arguments: &Value) -> Self {
        let redactor = access.redactor();
        let mut shown = redactor.text(&clean_line(exposed_name));
        cut(&mut shown, MAX_SHOWN_NAME);
        let started_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as i64);
        let mut redacted = arguments.clone();
        redactor.value(&mut redacted);
        let carries_credential = redacted != *arguments;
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
            arguments_digest: arguments_digest(arguments),
            arguments_summary: summarise(arguments, &redactor),
            result_summary: None,
            result_bytes: None,
        };
        Self {
            record,
            redactor,
            carries_credential,
            clock: Instant::now(),
        }
    }

    /// Records which connector and tool the name led to.
    fn note(&mut self, connector: &Connector, tool: &str) {
        self.record.connector_id = Some(connector.config().id.clone());
        self.record.tool = Some(self.redactor.text(tool));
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
