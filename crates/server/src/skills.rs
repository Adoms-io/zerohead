//! RPC handlers for Company Skills, run feedback, and external skill folders (`plan/33`,
//! API level 35).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use zerohead_core::rpc::Empty;
use zerohead_core::{
    Actor, ComposioAccountStatus, Connector, Event, RunFeedback, SkillAppliesTo,
    SkillConnectorStatus, SkillDetail, SkillFrontmatter, SkillScanEntry, SkillScope, SkillSource,
    SkillSourcesAddParams, SkillSourcesAddResult, SkillSourcesListParams, SkillSourcesListResult,
    SkillSourcesRemoveParams, SkillSourcesSyncParams, SkillSourcesSyncResult, SkillStats,
    SkillSummary, SkillsFeedbackParams, SkillsFeedbackResult, SkillsGetParams, SkillsGetResult,
    SkillsImportParams, SkillsImportResult, SkillsListParams, SkillsListResult,
    SkillsRunContextParams, SkillsRunContextResult, SkillsSaveParams, SkillsSaveResult,
    SkillsScanParams, SkillsScanResult, TeamId,
};
use zerohead_engine::memory::{MemoryScope, author_for_user, to_core_change};
use zerohead_engine::skills::{
    ExternalSkillAccess, read_external_skill, scan_external_folder, slugify,
};
use zerohead_memory::{
    SkillAppliesTo as MemAppliesTo, SkillFrontmatter as MemFrontmatter, is_skill_path,
    parse_skill_document, render_skill_document, revision_for, skill_team_id, validate_path,
};
use zerohead_store::{NewRunFeedback, NewSkillSource};

use crate::AppState;
use crate::rpc::{
    Access, Outcome, log_memory_activity, memory_details, memory_err, memory_message, open_memory,
};
use zerohead_core::RpcError;

fn to_core_applies_to(applies: &MemAppliesTo) -> SkillAppliesTo {
    match applies {
        MemAppliesTo::All => SkillAppliesTo::default(),
        MemAppliesTo::Scoped { teams, agents } => SkillAppliesTo {
            teams: teams.clone(),
            agents: agents.clone(),
        },
    }
}

fn to_mem_applies_to(applies: &SkillAppliesTo) -> MemAppliesTo {
    if applies.teams.is_empty() && applies.agents.is_empty() {
        MemAppliesTo::All
    } else {
        MemAppliesTo::Scoped {
            teams: applies.teams.clone(),
            agents: applies.agents.clone(),
        }
    }
}

fn to_core_frontmatter(fm: &MemFrontmatter) -> SkillFrontmatter {
    SkillFrontmatter {
        name: fm.name.clone(),
        description: fm.description.clone(),
        when_to_use: fm.when_to_use.clone(),
        triggers: fm.triggers.clone(),
        applies_to: to_core_applies_to(&fm.applies_to),
        required_connectors: fm.required_connectors.clone(),
    }
}

fn to_mem_frontmatter(fm: &SkillFrontmatter) -> MemFrontmatter {
    MemFrontmatter {
        name: fm.name.clone(),
        description: fm.description.clone(),
        when_to_use: fm.when_to_use.clone(),
        triggers: fm.triggers.clone(),
        applies_to: to_mem_applies_to(&fm.applies_to),
        required_connectors: fm.required_connectors.clone(),
    }
}

pub(crate) fn connector_statuses(
    required: &[String],
    connectors: &[Connector],
) -> Vec<SkillConnectorStatus> {
    required
        .iter()
        .map(|req| {
            let needle = req.trim().to_ascii_lowercase();
            let mut ready = false;
            let mut expired = false;
            for conn in connectors {
                let name_matches = conn.name.to_ascii_lowercase() == needle;
                let toolkit_matches = conn
                    .composio
                    .as_ref()
                    .is_some_and(|c| c.toolkit.to_ascii_lowercase() == needle);
                if !name_matches && !toolkit_matches {
                    continue;
                }
                if let Some(composio) = &conn.composio
                    && composio.account_status == ComposioAccountStatus::Expired
                {
                    expired = true;
                    continue;
                }
                if conn.enabled {
                    ready = true;
                }
            }
            SkillConnectorStatus {
                name: req.clone(),
                ready,
                expired: !ready && expired,
            }
        })
        .collect()
}

pub(crate) fn skills_list(state: &AppState, p: SkillsListParams) -> Outcome<SkillsListResult> {
    let db = state.store.company(&p.company_id)?;
    let (repo, scope) = open_memory(state, &p.company_id, p.agent_id.as_ref(), Access::Read)?;
    let read_only_agent = match &scope {
        MemoryScope::Agent(aid) => db.get_agent(aid)?.archived_at.is_some(),
        MemoryScope::Company => false,
    };
    let connectors = db.list_connectors()?;
    let stats_map = db.skill_stats_map(p.agent_id.as_ref())?;
    let page_times: HashMap<String, Option<i64>> = repo
        .list(None)
        .unwrap_or_default()
        .into_iter()
        .map(|info| (info.path, info.changed_at))
        .collect();

    let mut skills = Vec::new();
    for meta in repo.list_skills_meta().map_err(memory_err(&repo))? {
        let team_id = skill_team_id(&meta.path).map(TeamId::from);
        if let Some(filter_team) = &p.team_id
            && team_id.as_ref() != Some(filter_team)
        {
            continue;
        }
        let skill_scope = match scope {
            MemoryScope::Agent(_) => SkillScope::Agent,
            MemoryScope::Company if team_id.is_some() => SkillScope::Team,
            MemoryScope::Company => SkillScope::Company,
        };
        let stats = stats_map.get(&meta.path).cloned().unwrap_or_default();
        let statuses = connector_statuses(&meta.required_connectors, &connectors);
        let changed_at = page_times.get(&meta.path).copied().flatten();
        skills.push(SkillSummary {
            path: meta.path,
            slug: meta.slug,
            scope: skill_scope,
            team_id,
            source_id: None,
            source_name: None,
            name: meta.name,
            description: meta.description,
            when_to_use: meta.when_to_use,
            triggers: meta.triggers,
            applies_to: to_core_applies_to(&meta.applies_to),
            required_connectors: meta.required_connectors,
            connector_statuses: statuses,
            stats,
            read_only: read_only_agent,
            frontmatter_error: meta.frontmatter_error,
            changed_at,
        });
    }

    if scope == MemoryScope::Company && p.include_external.unwrap_or(true) {
        for source in db.list_skill_sources()? {
            if let Some(filter_team) = &p.team_id
                && source.team_id.as_ref() != Some(filter_team)
            {
                continue;
            }
            if let Ok(files) = scan_external_folder(Path::new(&source.path)) {
                for file in files {
                    let ext_path = format!("external/{}/{}.md", source.slug, file.slug);
                    let meta = file.parsed.meta;
                    let stats = stats_map.get(&ext_path).cloned().unwrap_or_default();
                    let statuses = connector_statuses(&meta.required_connectors, &connectors);
                    skills.push(SkillSummary {
                        path: ext_path,
                        slug: file.slug,
                        scope: SkillScope::External,
                        team_id: source.team_id.clone(),
                        source_id: Some(source.id.clone()),
                        source_name: Some(source.name.clone()),
                        name: meta.name,
                        description: meta.description,
                        when_to_use: meta.when_to_use,
                        triggers: meta.triggers,
                        applies_to: to_core_applies_to(&meta.applies_to),
                        required_connectors: meta.required_connectors,
                        connector_statuses: statuses,
                        stats,
                        read_only: true,
                        frontmatter_error: meta.frontmatter_error,
                        changed_at: file.modified_at,
                    });
                }
            }
        }
    }

    skills.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(SkillsListResult { skills })
}

pub(crate) fn skills_get(state: &AppState, p: SkillsGetParams) -> Outcome<SkillsGetResult> {
    let db = state.store.company(&p.company_id)?;
    let connectors = db.list_connectors()?;
    let stats_map = db.skill_stats_map(p.agent_id.as_ref())?;

    if p.path.starts_with("external/") {
        if p.agent_id.is_some() {
            return Err(RpcError::not_found(format!("skill not found: {}", p.path)).into());
        }
        let found = read_external_skill(&db, &p.path, ExternalSkillAccess::Owner)
            .map_err(RpcError::invalid)?
            .ok_or_else(|| RpcError::not_found(format!("skill not found: {}", p.path)))?;
        let (source, file) = found;
        let meta = file.parsed.meta;
        let stats = stats_map.get(&p.path).cloned().unwrap_or_default();
        let statuses = connector_statuses(&meta.required_connectors, &connectors);
        let summary = SkillSummary {
            path: p.path.clone(),
            slug: file.slug,
            scope: SkillScope::External,
            team_id: source.team_id.clone(),
            source_id: Some(source.id.clone()),
            source_name: Some(source.name.clone()),
            name: meta.name,
            description: meta.description,
            when_to_use: meta.when_to_use,
            triggers: meta.triggers,
            applies_to: to_core_applies_to(&meta.applies_to),
            required_connectors: meta.required_connectors,
            connector_statuses: statuses,
            stats,
            read_only: true,
            frontmatter_error: meta.frontmatter_error,
            changed_at: file.modified_at,
        };
        let revision = revision_for(file.raw.as_bytes());
        let recent_uses = db.list_skill_uses_for_path(&p.path, None, 20)?;
        let recent_feedback = db.list_feedback_for_skill(&p.path, None, 20)?;
        return Ok(SkillsGetResult {
            skill: SkillDetail {
                summary,
                frontmatter: to_core_frontmatter(&file.parsed.frontmatter),
                body: file.parsed.body,
                raw: file.raw,
                revision,
                recent_changes: Vec::new(),
                recent_uses,
                recent_feedback,
            },
        });
    }

    let path = validate_path(&p.path).map_err(|e| RpcError::invalid(e.to_string()))?;
    if !is_skill_path(&path) {
        return Err(RpcError::invalid(
            "Skill path must be under skills/<slug>.md or teams/<team id>/skills/<slug>.md",
        )
        .into());
    }
    let (repo, scope) = open_memory(state, &p.company_id, p.agent_id.as_ref(), Access::Read)?;
    let detail = build_repo_skill_detail(&db, &repo, &scope, &path, &connectors, &stats_map)?;
    Ok(SkillsGetResult { skill: detail })
}

fn build_repo_skill_detail(
    db: &zerohead_store::CompanyDb,
    repo: &zerohead_memory::MemoryRepo,
    scope: &MemoryScope,
    path: &str,
    connectors: &[Connector],
    stats_map: &HashMap<String, SkillStats>,
) -> Outcome<SkillDetail> {
    let page = repo.read(path).map_err(memory_err(repo))?;
    let parsed = parse_skill_document(&page.path, &page.content);
    let meta = parsed.meta;
    let team_id = skill_team_id(&page.path).map(TeamId::from);
    let (skill_scope, scope_agent_id, read_only) = match scope {
        MemoryScope::Agent(aid) => (
            SkillScope::Agent,
            Some(aid),
            db.get_agent(aid)?.archived_at.is_some(),
        ),
        MemoryScope::Company if team_id.is_some() => (SkillScope::Team, None, false),
        MemoryScope::Company => (SkillScope::Company, None, false),
    };
    let stats = stats_map.get(&page.path).cloned().unwrap_or_default();
    let statuses = connector_statuses(&meta.required_connectors, connectors);
    let summary = SkillSummary {
        path: page.path.clone(),
        slug: meta.slug,
        scope: skill_scope,
        team_id,
        source_id: None,
        source_name: None,
        name: meta.name,
        description: meta.description,
        when_to_use: meta.when_to_use,
        triggers: meta.triggers,
        applies_to: to_core_applies_to(&meta.applies_to),
        required_connectors: meta.required_connectors,
        connector_statuses: statuses,
        stats,
        read_only,
        frontmatter_error: meta.frontmatter_error,
        changed_at: page.changed_at,
    };
    let recent_changes = repo
        .changes_for_path(20, None, Some(&page.path))
        .map_err(memory_err(repo))?
        .into_iter()
        .map(to_core_change)
        .collect();
    let recent_uses = db.list_skill_uses_for_path(&page.path, scope_agent_id, 20)?;
    let recent_feedback = db.list_feedback_for_skill(&page.path, scope_agent_id, 20)?;
    Ok(SkillDetail {
        summary,
        frontmatter: to_core_frontmatter(&parsed.frontmatter),
        body: parsed.body,
        raw: page.content,
        revision: page.revision,
        recent_changes,
        recent_uses,
        recent_feedback,
    })
}

pub(crate) fn skills_save(state: &AppState, p: SkillsSaveParams) -> Outcome<SkillsSaveResult> {
    if p.path.starts_with("external/") {
        return Err(RpcError::invalid(
            "Linked external skills are read-only. Copy the skill into skills/ to edit it.",
        )
        .into());
    }
    let path = validate_path(&p.path).map_err(|e| RpcError::invalid(e.to_string()))?;
    if !is_skill_path(&path) {
        return Err(RpcError::invalid(
            "Skill path must be under skills/<slug>.md or teams/<team id>/skills/<slug>.md",
        )
        .into());
    }
    let mem_fm = to_mem_frontmatter(&p.frontmatter);
    let rendered = render_skill_document(&mem_fm, &p.body).map_err(RpcError::invalid)?;

    let db = state.store.company(&p.company_id)?;
    let (repo, scope) = open_memory(state, &p.company_id, p.agent_id.as_ref(), Access::Write)?;
    let message = memory_message(p.message.as_deref(), format!("Update skill {path}"));
    let written = repo
        .write_checked(
            &path,
            &rendered,
            &author_for_user(),
            &message,
            p.base_revision.as_deref(),
        )
        .map_err(memory_err(&repo))?;
    let change = to_core_change(written.change);
    if change.changed {
        log_memory_activity(
            &db,
            &Actor::User,
            "memory.written",
            "memory",
            &path,
            memory_details(&change.id, &scope),
        );
        state
            .engine
            .publish(&p.company_id, scope.changed(change.clone()));
    }
    let connectors = db.list_connectors()?;
    let stats_map = db.skill_stats_map(p.agent_id.as_ref())?;
    let skill = build_repo_skill_detail(&db, &repo, &scope, &path, &connectors, &stats_map)?;
    Ok(SkillsSaveResult {
        change,
        revision: written.revision,
        skill,
    })
}

pub(crate) fn skills_feedback(
    state: &AppState,
    p: SkillsFeedbackParams,
) -> Outcome<SkillsFeedbackResult> {
    let db = state.store.company(&p.company_id)?;
    let feedback: RunFeedback = db.upsert_run_feedback(NewRunFeedback {
        run_id: p.run_id,
        rating: p.rating,
        note: p.note.unwrap_or_default(),
        skill_path: p.skill_path,
        inbox_item_id: p.inbox_item_id,
    })?;
    state.engine.publish(
        &p.company_id,
        Event::SkillFeedbackUpdated {
            feedback: Box::new(feedback.clone()),
        },
    );
    Ok(SkillsFeedbackResult { feedback })
}

pub(crate) fn skills_run_context(
    state: &AppState,
    p: SkillsRunContextParams,
) -> Outcome<SkillsRunContextResult> {
    let db = state.store.company(&p.company_id)?;
    let feedback = db.get_run_feedback(&p.run_id)?;
    let used_skills = db.list_skill_uses_for_run(&p.run_id)?;
    Ok(SkillsRunContextResult {
        feedback,
        used_skills,
    })
}

fn target_skill_path(slug: &str, target_team_id: Option<&TeamId>) -> String {
    match target_team_id {
        Some(team_id) => format!("teams/{team_id}/skills/{slug}.md"),
        None => format!("skills/{slug}.md"),
    }
}

pub(crate) fn skills_scan(state: &AppState, p: SkillsScanParams) -> Outcome<SkillsScanResult> {
    let source_path = Path::new(p.source_path.trim());
    if !source_path.is_absolute() {
        return Err(RpcError::invalid("source_path must be an absolute folder path").into());
    }
    let db = state.store.company(&p.company_id)?;
    if let Some(team_id) = &p.target_team_id {
        db.get_team(team_id)?;
    }
    let (repo, _) = open_memory(state, &p.company_id, None, Access::Read)?;
    let existing: HashSet<String> = repo
        .list_skills_meta()
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.path)
        .collect();
    let files = scan_external_folder(source_path).map_err(RpcError::invalid)?;
    let entries = files
        .into_iter()
        .map(|f| {
            let dest = target_skill_path(&f.slug, p.target_team_id.as_ref());
            SkillScanEntry {
                slug: f.slug,
                name: f.parsed.meta.name,
                when_to_use: f.parsed.meta.when_to_use,
                relative_path: f.relative_path,
                exists: existing.contains(&dest),
            }
        })
        .collect();
    Ok(SkillsScanResult { entries })
}

pub(crate) fn skills_import(
    state: &AppState,
    p: SkillsImportParams,
) -> Outcome<SkillsImportResult> {
    let source_path = Path::new(p.source_path.trim());
    if !source_path.is_absolute() {
        return Err(RpcError::invalid("source_path must be an absolute folder path").into());
    }
    let db = state.store.company(&p.company_id)?;
    if let Some(team_id) = &p.target_team_id {
        db.get_team(team_id)?;
    }
    let (repo, scope) = open_memory(state, &p.company_id, None, Access::Write)?;
    let existing: HashSet<String> = repo
        .list_skills_meta()
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.path)
        .collect();

    let files = scan_external_folder(source_path).map_err(RpcError::invalid)?;
    let wanted: HashSet<&str> = p.slugs.iter().map(String::as_str).collect();
    let mut to_write: Vec<(String, String)> = Vec::new();
    let mut imported = Vec::new();
    let mut skipped = Vec::new();

    for file in files {
        if !wanted.contains(file.slug.as_str()) {
            continue;
        }
        let dest = target_skill_path(&file.slug, p.target_team_id.as_ref());
        if existing.contains(&dest) && !p.overwrite {
            skipped.push(file.slug);
            continue;
        }
        to_write.push((dest.clone(), file.raw));
        imported.push(dest);
    }

    if to_write.is_empty() {
        return Ok(SkillsImportResult {
            imported,
            skipped,
            change: None,
        });
    }

    let message = format!(
        "Import {} skill{} from {}",
        to_write.len(),
        if to_write.len() == 1 { "" } else { "s" },
        source_path.display()
    );
    let change = to_core_change(
        repo.write_many(&to_write, &author_for_user(), &message)
            .map_err(memory_err(&repo))?,
    );
    if change.changed {
        log_memory_activity(
            &db,
            &Actor::User,
            "skills.imported",
            "memory",
            &source_path.display().to_string(),
            memory_details(&change.id, &scope),
        );
        state
            .engine
            .publish(&p.company_id, scope.changed(change.clone()));
    }
    Ok(SkillsImportResult {
        imported,
        skipped,
        change: Some(change),
    })
}

fn populate_source_count(mut source: SkillSource) -> SkillSource {
    if let Ok(files) = scan_external_folder(Path::new(&source.path)) {
        source.skill_count = files.len() as u32;
    }
    source
}

pub(crate) fn skills_sources_list(
    state: &AppState,
    p: SkillSourcesListParams,
) -> Outcome<SkillSourcesListResult> {
    let db = state.store.company(&p.company_id)?;
    let sources = db
        .list_skill_sources()?
        .into_iter()
        .map(populate_source_count)
        .collect();
    Ok(SkillSourcesListResult { sources })
}

pub(crate) fn skills_sources_add(
    state: &AppState,
    p: SkillSourcesAddParams,
) -> Outcome<SkillSourcesAddResult> {
    let name = p.name.trim();
    if name.is_empty() {
        return Err(RpcError::invalid("Give the skill source a name.").into());
    }
    let path_str = p.path.trim();
    let folder = Path::new(path_str);
    if !folder.is_absolute() {
        return Err(RpcError::invalid("path must be an absolute folder path").into());
    }
    let files = scan_external_folder(folder).map_err(RpcError::invalid)?;
    let db = state.store.company(&p.company_id)?;
    if let Some(team_id) = &p.team_id {
        db.get_team(team_id)?;
    }
    if let Some(project_id) = &p.project_id {
        db.get_project(project_id)?;
    }
    let base_slug = slugify(name);
    let mut slug = base_slug.clone();
    let mut suffix = 2u32;
    while db.get_skill_source_by_slug(&slug)?.is_some() {
        slug = format!("{base_slug}-{suffix}");
        suffix += 1;
    }
    let created = db.add_skill_source(NewSkillSource {
        slug,
        name: name.to_owned(),
        path: path_str.to_owned(),
        project_id: p.project_id,
        team_id: p.team_id,
    })?;
    let mut synced = db.mark_skill_source_synced(&created.id, None)?;
    synced.skill_count = files.len() as u32;
    state
        .engine
        .publish(&p.company_id, Event::SkillSourcesUpdated {});
    Ok(SkillSourcesAddResult { source: synced })
}

pub(crate) fn skills_sources_remove(
    state: &AppState,
    p: SkillSourcesRemoveParams,
) -> Outcome<Empty> {
    let db = state.store.company(&p.company_id)?;
    db.remove_skill_source(&p.source_id)?;
    state
        .engine
        .publish(&p.company_id, Event::SkillSourcesUpdated {});
    Ok(Empty {})
}

pub(crate) fn skills_sources_sync(
    state: &AppState,
    p: SkillSourcesSyncParams,
) -> Outcome<SkillSourcesSyncResult> {
    let db = state.store.company(&p.company_id)?;
    let targets = match &p.source_id {
        Some(id) => vec![db.get_skill_source(id)?],
        None => db.list_skill_sources()?,
    };
    let mut synced_list = Vec::with_capacity(targets.len());
    for source in targets {
        match scan_external_folder(Path::new(&source.path)) {
            Ok(files) => {
                let mut updated = db.mark_skill_source_synced(&source.id, None)?;
                updated.skill_count = files.len() as u32;
                synced_list.push(updated);
            }
            Err(err) => {
                let updated = db.mark_skill_source_synced(&source.id, Some(&err))?;
                synced_list.push(updated);
            }
        }
    }
    state
        .engine
        .publish(&p.company_id, Event::SkillSourcesUpdated {});
    Ok(SkillSourcesSyncResult {
        sources: synced_list,
    })
}
