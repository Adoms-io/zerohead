//! Resolve names against current server-side visibility on every invocation. A dispatch
//! describes one requested action. It never starts a run or grants a caller new tools.
mod controls;

use std::collections::HashSet;
use std::path::Path;
use zerohead_core::{
    AdapterKind, Agent, CompanyId, Connector, HarnessCommandEntry, HarnessCommandSource, RpcError,
    SkillScope, SkillSource, SlashCatalogParams, SlashCatalogResult, SlashEntry,
    SlashExecuteParams, SlashExecuteResult, SlashExecutionMode, SlashInvocation, SlashKind,
    SlashOutcome, SlashSurface, StandaloneChat, Task, TaskId, TeamId, enum_str,
};
use zerohead_engine::memory::{MemoryScope, TeamMemory};
use zerohead_engine::skills::{
    applies_to_agent, render_invoked_skill, scan_external_folder, scan_registered_folder, slugify,
};
use zerohead_memory::{
    ParsedSkill, SkillMeta, is_personal_skill_path, is_reserved_bridge_command,
    is_reserved_slash_command, parse_skill_document, skill_team_id,
};
use zerohead_runner::commands::tty_only;

use crate::AppState;
use crate::composio::blocking;
use crate::personal_skills::with_repo;
use crate::rpc::{self, Outcome};
use crate::skills::connector_statuses;
use crate::standalone_chat::CompactionOutcome;

struct Context {
    surface: SlashSurface,
    company: Option<CompanyId>,
    agent: Option<Agent>,
    task: Option<Task>,
    chat: Option<StandaloneChat>,
    adapter: Option<AdapterKind>,
    teams: TeamMemory,
    team_ids: HashSet<String>,
}

impl Context {
    fn load(state: &AppState, p: SlashCatalogParams, task_id: Option<&TaskId>) -> Outcome<Self> {
        let mut company = p.company_id;
        let mut agent_id = p.agent_id;
        let surface = p.surface;
        if (surface == SlashSurface::Chat && agent_id.is_some())
            || (surface != SlashSurface::Chat && p.chat_id.is_some())
            || (task_id.is_some()
                && !matches!(surface, SlashSurface::Tasks | SlashSurface::Assistants))
        {
            return Err(RpcError::invalid("The target does not match this surface.").into());
        }
        let chat = if let Some(id) = p.chat_id {
            let chat = state.store.get_standalone_chat_internal(&id)?.chat;
            if company.is_some() && company != chat.company_id {
                return Err(RpcError::invalid("Company does not match the chat.").into());
            }
            company.clone_from(&chat.company_id);
            Some(chat)
        } else {
            None
        };
        let db = company
            .as_ref()
            .map(|id| state.store.company(id))
            .transpose()?;
        let require_db = || {
            db.as_ref()
                .ok_or_else(|| RpcError::invalid("Choose a company first."))
        };
        let task = if let Some(id) = task_id {
            let task = require_db()?.get_task(id)?;
            if agent_id.is_some() && agent_id != task.assignee_agent_id {
                return Err(RpcError::invalid("Agent does not match the current assignee.").into());
            }
            agent_id.clone_from(&task.assignee_agent_id);
            Some(task)
        } else {
            None
        };
        let mut teams = TeamMemory::default();
        let agent = if let Some(id) = agent_id {
            let db = require_db()?;
            let agent = db.get_agent(&id)?;
            if agent.archived_at.is_some() || agent.deleted_at.is_some() {
                return Err(RpcError::not_found("Agent unavailable.").into());
            }
            teams = TeamMemory::for_agent(db, &agent)?;
            Some(agent)
        } else {
            None
        };
        let team_ids = teams.teams.iter().map(|t| t.id.to_string()).collect();
        let adapter = chat
            .as_ref()
            .map(|c| c.adapter)
            .or_else(|| agent.as_ref().map(|a| a.adapter))
            .or(p.adapter);
        Ok(Self {
            surface,
            company,
            agent,
            task,
            chat,
            adapter,
            teams,
            team_ids,
        })
    }

    fn visible(&self, meta: &SkillMeta) -> bool {
        let surface = if self.surface == SlashSurface::HomeDock {
            "tasks".to_owned()
        } else {
            enum_str(&self.surface)
        };
        meta.frontmatter_error.is_none()
            && meta.user_invocable
            && !meta.slash.is_empty()
            && !meta.slash.contains([':', '/'])
            && !meta
                .slash
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
            && (meta.surfaces.is_empty()
                || meta.surfaces.iter().any(|s| s == "all" || s == &surface))
            && self.teams.reaches(&meta.path)
            && (meta.applies_to.is_all()
                || self
                    .agent
                    .as_ref()
                    .is_some_and(|agent| applies_to_agent(&meta.applies_to, agent, &self.team_ids)))
    }

    fn skill(
        &self,
        meta: &SkillMeta,
        scope: SkillScope,
        source: Option<&SkillSource>,
        connectors: &[Connector],
    ) -> Option<SlashEntry> {
        if !self.visible(meta) {
            return None;
        }
        let team = source
            .and_then(|s| s.team_id.clone())
            .or_else(|| skill_team_id(&meta.path).map(TeamId::from));
        let ns = match scope {
            SkillScope::Personal => "personal".to_owned(),
            SkillScope::Company => "company".to_owned(),
            SkillScope::Agent => "agent".to_owned(),
            SkillScope::Team => {
                let t = self
                    .teams
                    .teams
                    .iter()
                    .find(|t| Some(&t.id) == team.as_ref())?;
                format!("team:{}", slugify(&t.name))
            }
            SkillScope::External | SkillScope::PersonalExternal => format!("ext:{}", source?.slug),
        };
        let mut entry = basic(
            &meta.slash,
            SlashKind::Skill,
            SlashExecutionMode::SkillExpansion,
        );
        entry.qualified_name = format!("{ns}:{}", meta.slash);
        entry.label = line(&meta.name);
        entry.description = line(if self.surface == SlashSurface::Bridge {
            &meta.description
        } else if meta.description.is_empty() {
            &meta.when_to_use
        } else {
            &meta.description
        });
        entry.skill_path = Some(if let Some(s) = source {
            let prefix = if scope == SkillScope::External {
                "external"
            } else {
                "personal-external"
            };
            format!("{prefix}/{}/{}.md", s.slug, meta.slug)
        } else {
            meta.path.clone()
        });
        entry.skill_scope = Some(scope);
        entry.argument_hint = meta.argument_hint.as_deref().map(line);
        entry.runs_without_args = !meta
            .arguments
            .iter()
            .any(|a| a.required && a.default.is_none());
        entry.team_id = team;
        entry.connector_statuses = connector_statuses(&meta.required_connectors, connectors);
        for status in &mut entry.connector_statuses {
            status.name = line(&status.name);
        }
        Some(entry)
    }

    fn skills(&self, state: &AppState, wanted: Option<&str>) -> Outcome<Vec<Candidate>> {
        let mut out = Vec::new();
        let mut sources = Vec::new();
        let mut connectors = Vec::new();
        if let Some(id) = &self.company {
            let scope = self
                .agent
                .as_ref()
                .map(MemoryScope::for_agent)
                .unwrap_or(MemoryScope::Company);
            let db = state.store.company(id)?;
            if scope == MemoryScope::Company {
                connectors = db.list_connectors()?;
                sources = db.list_skill_sources()?;
            }
            let repo = state.engine.memory_in(id, &scope)?;
            for meta in repo.list_skills_meta()? {
                let kind = match &scope {
                    MemoryScope::Agent(_) => SkillScope::Agent,
                    MemoryScope::Company if skill_team_id(&meta.path).is_some() => SkillScope::Team,
                    MemoryScope::Company => SkillScope::Company,
                };
                if let Some(entry) = self.skill(&meta, kind, None, &connectors) {
                    let explicit_description =
                        (!meta.description.is_empty()).then(|| line(&meta.description));
                    out.push(Candidate {
                        explicit_description,
                        ..Candidate::new(entry)
                    });
                }
            }
        }
        if self.surface != SlashSurface::Bridge {
            if state.store.root().join("skills").is_dir() {
                let metas = with_repo(state, |repo| Ok(repo.list_skills_meta()?))?;
                for meta in metas {
                    if is_personal_skill_path(&meta.path)
                        && let Some(entry) =
                            self.skill(&meta, SkillScope::Personal, None, &connectors)
                    {
                        let explicit_description =
                            (!meta.description.is_empty()).then(|| line(&meta.description));
                        out.push(Candidate {
                            explicit_description,
                            ..Candidate::new(entry)
                        });
                    }
                }
            }
            self.linked(
                state.store.list_personal_skill_sources()?,
                SkillScope::PersonalExternal,
                &connectors,
                wanted,
                &mut out,
            );
        }
        self.linked(sources, SkillScope::External, &connectors, wanted, &mut out);
        Ok(out)
    }

    fn linked(
        &self,
        sources: Vec<SkillSource>,
        scope: SkillScope,
        connectors: &[Connector],
        wanted: Option<&str>,
        out: &mut Vec<Candidate>,
    ) {
        for source in sources {
            if source
                .team_id
                .as_ref()
                .is_some_and(|id| !self.team_ids.contains(id.as_str()))
            {
                continue;
            }
            let scan = if scope == SkillScope::PersonalExternal {
                scan_registered_folder
            } else {
                scan_external_folder
            };
            let Ok(files) = scan(Path::new(&source.path)) else {
                continue;
            };
            for file in files {
                if let Some(entry) = self.skill(&file.parsed.meta, scope, Some(&source), connectors)
                {
                    let explicit_description = (!file.parsed.meta.description.is_empty())
                        .then(|| line(&file.parsed.meta.description));
                    // Keep the exact bytes whose frontmatter was authorized, only for the requested alias.
                    let linked = wanted
                        .filter(|name| name.split(':').any(|part| part == entry.name))
                        .map(|_| Box::new(file.parsed));
                    out.push(Candidate {
                        linked,
                        explicit_description,
                        ..Candidate::new(entry)
                    });
                }
            }
        }
    }

    fn candidates(&self, state: &AppState, wanted: Option<&str>) -> Outcome<Vec<Candidate>> {
        let mut all: Vec<_> = controls::entries(self.surface)
            .into_iter()
            .map(Candidate::new)
            .collect();
        all.extend(self.skills(state, wanted)?);
        if self.surface != SlashSurface::Bridge
            && let Some(adapter) = self.adapter
            && let Some(ns) = namespace(adapter)
        {
            for cmd in state.harnesses.cached_commands(adapter)?.commands {
                if self.surface == SlashSurface::Chat {
                    if !cmd.chat_safe {
                        continue;
                    }
                } else if cmd.execution_mode == SlashExecutionMode::NativePassthrough {
                    continue;
                }
                let mut entry = basic(&cmd.name, SlashKind::HarnessCommand, cmd.execution_mode);
                entry.qualified_name = format!("{ns}:{}", cmd.name);
                entry.description = line(&cmd.description);
                entry.harness = Some(adapter);
                all.push(Candidate {
                    harness_source: Some(cmd.source),
                    ..Candidate::new(entry)
                });
            }
        }
        qualify(
            &mut all,
            self.surface,
            self.agent.as_ref().and_then(|a| a.team_id.as_ref()),
        );
        Ok(all)
    }

    fn load_skill(&self, state: &AppState, candidate: &mut Candidate) -> Outcome<ParsedSkill> {
        if let Some(parsed) = candidate.linked.take() {
            return Ok(*parsed);
        }
        let entry = &candidate.entry;
        let missing = || RpcError::conflict("Skill unavailable. Refresh the command list.");
        let path = entry.skill_path.as_deref().ok_or_else(missing)?;
        let page = match entry.skill_scope {
            Some(SkillScope::Personal) => with_repo(state, |repo| Ok(repo.read(path)?))?,
            Some(SkillScope::Company | SkillScope::Team | SkillScope::Agent) => {
                let scope = self
                    .agent
                    .as_ref()
                    .map(MemoryScope::for_agent)
                    .unwrap_or(MemoryScope::Company);
                state
                    .engine
                    .memory_in(self.company.as_ref().ok_or_else(missing)?, &scope)?
                    .read(path)?
            }
            _ => return Err(missing().into()),
        };
        let parsed = parse_skill_document(path, &page.content);
        if parsed.meta.slash != entry.name || !self.visible(&parsed.meta) {
            return Err(missing().into());
        }
        Ok(parsed)
    }
}

struct Candidate {
    entry: SlashEntry,
    linked: Option<Box<ParsedSkill>>,
    harness_source: Option<HarnessCommandSource>,
    explicit_description: Option<String>,
}
impl Candidate {
    fn new(entry: SlashEntry) -> Self {
        Self {
            entry,
            linked: None,
            harness_source: None,
            explicit_description: None,
        }
    }

    fn recheck_harness(
        &self,
        commands: Vec<HarnessCommandEntry>,
        surface: SlashSurface,
    ) -> Result<HarnessCommandEntry, RpcError> {
        commands
            .into_iter()
            .find(|c| {
                c.name == self.entry.name
                    && c.execution_mode == self.entry.execution_mode
                    && Some(c.source) == self.harness_source
                    && if surface == SlashSurface::Chat {
                        c.chat_safe
                    } else {
                        c.execution_mode != SlashExecutionMode::NativePassthrough
                    }
            })
            .ok_or_else(|| RpcError::conflict("Command unavailable. Refresh the command list."))
    }
}

fn line(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(240)
        .collect()
}

fn namespace(adapter: AdapterKind) -> Option<&'static str> {
    Some(match adapter {
        AdapterKind::ClaudeCode => "claude",
        AdapterKind::Antigravity => "agy",
        AdapterKind::Codex => "codex",
        AdapterKind::Opencode => "opencode",
        AdapterKind::Cursor => "cursor",
        _ => return None,
    })
}

fn basic(name: &str, kind: SlashKind, execution_mode: SlashExecutionMode) -> SlashEntry {
    SlashEntry {
        name: name.into(),
        qualified_name: name.into(),
        requires_qualification: false,
        kind,
        execution_mode,
        label: name.into(),
        description: String::new(),
        argument_hint: None,
        picker: None,
        skill_scope: None,
        skill_path: None,
        team_id: None,
        connector_statuses: vec![],
        harness: None,
        runs_without_args: true,
    }
}

fn reserved(name: &str, surface: SlashSurface) -> bool {
    if surface == SlashSurface::Bridge {
        is_reserved_bridge_command(name)
    } else {
        is_reserved_slash_command(name)
    }
}

fn qualify(all: &mut [Candidate], surface: SlashSurface, active: Option<&TeamId>) {
    all.sort_by_cached_key(|c| {
        let e = &c.entry;
        let rank = match e.skill_scope {
            None if e.execution_mode == SlashExecutionMode::ControlPlane => 0,
            Some(SkillScope::Agent) => 1,
            Some(SkillScope::Team) if e.team_id.as_ref() == active => 2,
            Some(SkillScope::Team) => 3,
            Some(SkillScope::Company) => 4,
            Some(SkillScope::Personal) => 5,
            Some(SkillScope::External) => 6,
            Some(SkillScope::PersonalExternal) => 7,
            None => 8,
        };
        (rank, e.qualified_name.clone(), e.skill_path.clone())
    });
    let mut bare = HashSet::new();
    let mut qualified = HashSet::new();
    for c in all {
        let e = &mut c.entry;
        e.requires_qualification = e.execution_mode != SlashExecutionMode::ControlPlane
            && (reserved(&e.name, surface) || e.name.contains(':') || !bare.insert(e.name.clone()));
        // Duplicate team slugs, linked source slugs, and aliases within a scope are legal.
        let base = e.qualified_name.clone();
        let mut suffix = 2;
        while !qualified.insert(e.qualified_name.clone()) {
            e.qualified_name = format!("{base}:{suffix}");
            suffix += 1;
        }
    }
}

pub(crate) fn catalog(state: &AppState, p: SlashCatalogParams) -> Outcome<SlashCatalogResult> {
    let ctx = Context::load(state, p, None)?;
    Ok(SlashCatalogResult {
        entries: ctx
            .candidates(state, None)?
            .into_iter()
            .map(|c| c.entry)
            .collect(),
    })
}

fn literal(input: String) -> SlashExecuteResult {
    SlashExecuteResult {
        outcome: SlashOutcome::DispatchReady {
            invocation: None,
            expanded_prompt_preview: Some(input),
        },
    }
}

/// Runtime chat configuration captured during slash resolution so turn reservation can reject
/// concurrent `/company`, `/harness`, `/model`, or `/effort` updates atomically.
#[derive(Debug, Clone)]
pub(crate) struct ChatConfigSnapshot {
    pub adapter: AdapterKind,
    pub model: Option<String>,
    pub effort: Option<zerohead_core::EffortLevel>,
    pub company_id: Option<CompanyId>,
}

enum ExecuteStep {
    Ready {
        result: SlashExecuteResult,
        chat_snapshot: Option<ChatConfigSnapshot>,
    },
    CompactChat {
        chat_id: zerohead_core::StandaloneChatId,
        focus: Option<String>,
        invocation: SlashInvocation,
    },
}

/// Resolution returned to `standalone_chat` so `send` and `create` can run `/compact` directly
/// and return the actual `(user_message, assistant_message)` pair while binding turn reservation
/// to the exact chat config used during slash resolution.
pub(crate) enum ChatSlashResolution {
    Ready {
        result: SlashExecuteResult,
        chat_snapshot: Option<ChatConfigSnapshot>,
    },
    CompactChat {
        chat_id: zerohead_core::StandaloneChatId,
        focus: Option<String>,
        invocation: SlashInvocation,
    },
}

/// Resolves a leading `/` Standalone Chat input without collapsing `/compact` into a single notice.
pub(crate) async fn resolve_chat_input(
    state: &AppState,
    p: SlashExecuteParams,
    remote: bool,
) -> Outcome<ChatSlashResolution> {
    let state_for_sync = state.clone();
    match blocking(move || execute_inner(&state_for_sync, p, remote, true)).await? {
        ExecuteStep::Ready {
            result,
            chat_snapshot,
        } => Ok(ChatSlashResolution::Ready {
            result,
            chat_snapshot,
        }),
        ExecuteStep::CompactChat {
            chat_id,
            focus,
            invocation,
        } => Ok(ChatSlashResolution::CompactChat {
            chat_id,
            focus,
            invocation,
        }),
    }
}

/// Async WebSocket entry point for `slash.execute` (supports spawning `/compact`).
pub(crate) async fn dispatch(
    state: &AppState,
    raw: serde_json::Value,
    remote: bool,
) -> Outcome<serde_json::Value> {
    let p: SlashExecuteParams = rpc::params(raw)?;
    rpc::result(execute(state, p, remote).await?)
}

/// Async slash execution supporting both synchronous control commands and `/compact`.
pub(crate) async fn execute(
    state: &AppState,
    p: SlashExecuteParams,
    remote: bool,
) -> Outcome<SlashExecuteResult> {
    let state_for_sync = state.clone();
    match blocking(move || execute_inner(&state_for_sync, p, remote, true)).await? {
        ExecuteStep::Ready { result, .. } => Ok(result),
        ExecuteStep::CompactChat {
            chat_id,
            focus,
            invocation,
        } => {
            let outcome =
                match crate::standalone_chat::start_compaction(state, chat_id, focus, invocation)
                    .await?
                {
                    CompactionOutcome::Empty { summary, message } => SlashOutcome::ControlNotice {
                        notice: message.content.clone(),
                        updated_chat: Some(Box::new(summary)),
                        message: Some(message),
                        created_thread_id: None,
                    },
                    CompactionOutcome::Started {
                        summary,
                        assistant_message,
                        compacted_count,
                        ..
                    } => {
                        let noun = if compacted_count == 1 {
                            "message"
                        } else {
                            "messages"
                        };
                        SlashOutcome::ControlNotice {
                            notice: format!("Compacting {compacted_count} earlier {noun}…"),
                            updated_chat: Some(Box::new(summary)),
                            message: Some(assistant_message),
                            created_thread_id: None,
                        }
                    }
                };
            Ok(SlashExecuteResult { outcome })
        }
    }
}

/// Synchronous slash execution for `rpc::dispatch`, tasks/assistants handlers, and Chat Bridge.
pub(crate) fn execute_sync(
    state: &AppState,
    p: SlashExecuteParams,
    remote: bool,
) -> Outcome<SlashExecuteResult> {
    match execute_inner(state, p, remote, true)? {
        ExecuteStep::Ready { result, .. } => Ok(result),
        ExecuteStep::CompactChat { .. } => Err(RpcError::invalid(
            "Use WebSocket slash.execute or standalone_chat.send to compact a chat.",
        )
        .into()),
    }
}

/// Creation-safe synchronous slash resolution (`tasks.create`, `assistants.create_thread`):
/// rejects control-plane commands before any side effect can execute.
pub(crate) fn execute_sync_for_creation(
    state: &AppState,
    p: SlashExecuteParams,
    remote: bool,
) -> Outcome<SlashExecuteResult> {
    match execute_inner(state, p, remote, false)? {
        ExecuteStep::Ready { result, .. } => Ok(result),
        ExecuteStep::CompactChat { .. } => Err(RpcError::invalid(
            "Use slash.execute or an existing thread or task to run control commands.",
        )
        .into()),
    }
}

fn execute_inner(
    state: &AppState,
    p: SlashExecuteParams,
    remote: bool,
    allow_controls: bool,
) -> Outcome<ExecuteStep> {
    let ctx = Context::load(
        state,
        SlashCatalogParams {
            surface: p.surface,
            company_id: p.company_id.clone(),
            agent_id: p.agent_id.clone(),
            chat_id: p.chat_id.clone(),
            adapter: None,
        },
        p.task_id.as_ref(),
    )?;
    let chat_snapshot = ctx.chat.as_ref().map(|c| ChatConfigSnapshot {
        adapter: c.adapter,
        model: c.model.clone(),
        effort: c.effort,
        company_id: c.company_id.clone(),
    });
    let Some(rest) = p.input.strip_prefix('/') else {
        return Ok(ExecuteStep::Ready {
            result: literal(p.input),
            chat_snapshot,
        });
    };
    let (name, args) = rest
        .split_once(char::is_whitespace)
        .map(|(n, a)| (n, a.trim()))
        .unwrap_or((rest, ""));
    if name.is_empty() || name.contains('/') {
        return Ok(ExecuteStep::Ready {
            result: literal(p.input),
            chat_snapshot,
        });
    }
    let mut candidate = if reserved(name, p.surface) {
        let control = controls::entries(p.surface)
            .into_iter()
            .find(|e| e.name == name)
            .ok_or_else(|| RpcError::invalid("This command is unavailable here."))?;
        Candidate::new(control)
    } else {
        let found = ctx.candidates(state, Some(name))?.into_iter().find(|c| {
            let e = &c.entry;
            e.qualified_name == name || (!e.requires_qualification && e.name == name)
        });
        let Some(c) = found else {
            let blocked = match ctx.adapter {
                Some(adapter) if namespace(adapter).is_some() => match p.surface {
                    SlashSurface::Chat => state
                        .harnesses
                        .cached_commands(adapter)?
                        .commands
                        .iter()
                        .any(|c| c.name == name && !c.chat_safe),
                    SlashSurface::Bridge => false,
                    SlashSurface::Tasks | SlashSurface::Assistants | SlashSurface::HomeDock => {
                        state
                            .harnesses
                            .cached_commands(adapter)?
                            .commands
                            .iter()
                            .any(|c| {
                                c.name == name
                                    && c.execution_mode == SlashExecutionMode::NativePassthrough
                            })
                    }
                },
                _ => false,
            };
            if name.split_once(':').is_some_and(|(ns, _)| {
                matches!(
                    ns,
                    "personal"
                        | "company"
                        | "team"
                        | "agent"
                        | "ext"
                        | "claude"
                        | "agy"
                        | "codex"
                        | "opencode"
                        | "cursor"
                )
            }) || (ctx.adapter == Some(AdapterKind::ClaudeCode)
                && tty_only(&name.to_ascii_lowercase()))
                || blocked
            {
                return Err(RpcError::invalid("Command unavailable in this context.").into());
            }
            return Ok(ExecuteStep::Ready {
                result: literal(p.input),
                chat_snapshot,
            });
        };
        c
    };
    let e = &candidate.entry;
    if !e.runs_without_args && args.is_empty() {
        return Err(RpcError::invalid("This command requires arguments.").into());
    }
    let invocation = SlashInvocation {
        kind: e.kind,
        execution_mode: e.execution_mode,
        command: format!("/{name}"),
        label: e.label.clone(),
        surface: Some(p.surface),
        args: (!args.is_empty()).then(|| args.to_owned()),
        skill_path: e.skill_path.clone(),
        skill_scope: e.skill_scope,
        scope_agent_id: (e.skill_scope == Some(SkillScope::Agent))
            .then(|| ctx.agent.as_ref().map(|a| a.id.clone()))
            .flatten(),
        harness: e.harness,
    };
    let preview = match e.kind {
        SlashKind::ModelCommand | SlashKind::SessionCommand => {
            if !allow_controls {
                return Err(RpcError::invalid(
                    "Use slash.execute or an existing thread or task to run control commands.",
                )
                .into());
            }
            match controls::resolve(state, &ctx, &p, name, args, remote, &invocation)? {
                controls::ControlStep::Done(outcome) => {
                    return Ok(ExecuteStep::Ready {
                        result: SlashExecuteResult { outcome },
                        chat_snapshot,
                    });
                }
                controls::ControlStep::CompactChat {
                    chat_id,
                    focus,
                    invocation,
                } => {
                    return Ok(ExecuteStep::CompactChat {
                        chat_id,
                        focus,
                        invocation,
                    });
                }
                controls::ControlStep::DispatchReady => None,
            }
        }
        SlashKind::Skill => {
            let parsed = ctx.load_skill(state, &mut candidate)?;
            Some(render_invoked_skill(
                &invocation.label,
                &parsed.body,
                args,
                &parsed.frontmatter.arguments,
            ))
        }
        SlashKind::HarnessCommand => {
            let adapter = e
                .harness
                .ok_or_else(|| RpcError::invalid("Choose a harness."))?;
            let commands = state.harnesses.cached_commands(adapter)?.commands;
            let cmd = candidate.recheck_harness(commands, ctx.surface)?;
            Some(match cmd.source {
                HarnessCommandSource::Disk => {
                    let raw = state.harnesses.command_prompt(adapter, &cmd.name)?;
                    let body = zerohead_memory::split_frontmatter(&raw)
                        .ok()
                        .flatten()
                        .map(|(_, body)| body)
                        .unwrap_or(&raw);
                    render_invoked_skill(&e.label, body, args, &[])
                }
                HarnessCommandSource::Builtin if adapter == AdapterKind::Codex => {
                    render_invoked_skill(
                        &e.label,
                        zerohead_engine::skills::CODEX_REVIEW_PROMPT,
                        args,
                        &[],
                    )
                }
                _ => format!(
                    "/{}{}{}",
                    e.name,
                    if args.is_empty() { "" } else { " " },
                    args
                ),
            })
        }
    };
    Ok(ExecuteStep::Ready {
        result: SlashExecuteResult {
            outcome: SlashOutcome::DispatchReady {
                invocation: Some(invocation),
                expanded_prompt_preview: preview,
            },
        },
        chat_snapshot,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refreshed_builtin_cannot_replace_selected_disk_command() {
        let mut candidate = Candidate::new(basic(
            "review",
            SlashKind::HarnessCommand,
            SlashExecutionMode::SkillExpansion,
        ));
        candidate.harness_source = Some(HarnessCommandSource::Disk);
        let refreshed = zerohead_runner::commands::builtins(AdapterKind::Codex);
        let error = candidate
            .recheck_harness(refreshed, SlashSurface::Chat)
            .unwrap_err();
        assert_eq!(error.code, zerohead_core::ErrorCode::Conflict);
    }
}
