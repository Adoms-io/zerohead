//! Install-owned skill library. No company, agent, or run context is needed.

use std::path::{Path, PathBuf};

use serde_json::Value;
use zerohead_core::rpc::{Empty, MemoryChangeResult};
use zerohead_core::{
    InstallEvent, PersonalSkillsDeleteParams, PersonalSkillsGetParams, PersonalSkillsImportParams,
    PersonalSkillsListParams, PersonalSkillsSaveParams, PersonalSkillsScanParams,
    PersonalSkillsSourceParams, PersonalSkillsSourcesAddParams, PersonalSkillsUndoParams, RpcError,
    SkillDetail, SkillScope, SkillSourcesAddResult, SkillSourcesListResult, SkillSourcesSyncResult,
    SkillsGetResult, SkillsListResult, SkillsSaveResult,
};
use zerohead_engine::memory::{author_for_user, to_core_change};
use zerohead_engine::skills::{parse_external_skill_path, scan_registered_folder, slugify};
use zerohead_memory::{
    MemoryRepo, is_personal_skill_path, parse_skill_document, render_skill_document, revision_for,
    validate_skill_document,
};

use crate::AppState;
use crate::rpc::{Outcome, memory_message, params, result};
use crate::skills::{
    import_into, scan_into, skill_summary, to_core_frontmatter, to_mem_frontmatter,
};

fn changed(state: &AppState) {
    let _ = state
        .install_events
        .send(InstallEvent::PersonalSkillsChanged {});
}

fn check_path(path: &str) -> Outcome<()> {
    if !is_personal_skill_path(path) {
        return Err(RpcError::invalid(
            "Use skills/<slug>.md or skills/<slug>/SKILL.md. Linked skills are read-only.",
        )
        .into());
    }
    Ok(())
}

fn folder(path: &str) -> Outcome<PathBuf> {
    let path = Path::new(path.trim());
    if !path.is_absolute() || !path.is_dir() {
        return Err(RpcError::invalid("Choose an existing folder with an absolute path.").into());
    }
    Ok(path
        .canonicalize()
        .map_err(|_| RpcError::invalid("Could not open this folder."))?)
}

fn list(
    state: &AppState,
    repo: &MemoryRepo,
    p: PersonalSkillsListParams,
) -> Outcome<SkillsListResult> {
    repo.sync_external()?;
    let stats = state.store.personal_skill_stats_map()?;
    let times = repo.page_change_times()?;
    let mut skills = Vec::new();
    for meta in repo.list_skills_meta()? {
        if is_personal_skill_path(&meta.path) {
            let time = times.get(&meta.path).copied();
            skills.push(skill_summary(
                meta,
                SkillScope::Personal,
                None,
                &stats,
                None,
                time,
                false,
            ));
        }
    }
    if p.include_external.unwrap_or(false) {
        for source in state.store.list_personal_skill_sources()? {
            if let Ok(files) = scan_registered_folder(Path::new(&source.path)) {
                for file in files {
                    skills.push(skill_summary(
                        file.parsed.meta,
                        SkillScope::PersonalExternal,
                        Some(&source),
                        &stats,
                        None,
                        file.modified_at,
                        true,
                    ));
                }
            }
        }
    }
    skills.sort_by_cached_key(|s| (s.name.to_ascii_lowercase(), s.path.clone()));
    Ok(SkillsListResult { skills })
}

fn detail(state: &AppState, repo: &MemoryRepo, path: &str, remote: bool) -> Outcome<SkillDetail> {
    let stats = state.store.personal_skill_stats_map()?;
    if let Some(virtual_path) = path.strip_prefix("personal-") {
        let (source_slug, slug) = parse_external_skill_path(virtual_path)
            .ok_or_else(|| RpcError::invalid("Invalid linked skill path."))?;
        let missing = || RpcError::not_found("Linked personal skill not found.");
        let source = state
            .store
            .personal_skill_source_by_slug(source_slug)?
            .ok_or_else(missing)?;
        let file = scan_registered_folder(Path::new(&source.path))
            .map_err(|error| {
                if remote {
                    tracing::warn!(%error, source_id = %source.id, "linked skill source is unavailable");
                    RpcError::invalid("Linked skill source is unavailable.")
                } else {
                    RpcError::invalid(error)
                }
            })?
            .into_iter()
            .find(|file| file.slug == slug)
            .ok_or_else(missing)?;
        return Ok(SkillDetail {
            summary: skill_summary(
                file.parsed.meta,
                SkillScope::PersonalExternal,
                Some(&source),
                &stats,
                None,
                file.modified_at,
                true,
            ),
            frontmatter: to_core_frontmatter(&file.parsed.frontmatter),
            body: file.parsed.body,
            revision: revision_for(file.raw.as_bytes()),
            raw: file.raw,
            recent_changes: vec![],
            recent_uses: vec![],
            recent_feedback: vec![],
        });
    }
    check_path(path)?;
    let page = repo.read(path)?;
    let parsed = parse_skill_document(path, &page.content);
    let recent_changes = repo
        .changes_for_path(20, None, Some(path))?
        .into_iter()
        .filter(|change| change.paths.iter().all(|p| is_personal_skill_path(&p.path)))
        .map(to_core_change)
        .collect();
    Ok(SkillDetail {
        summary: skill_summary(
            parsed.meta,
            SkillScope::Personal,
            None,
            &stats,
            None,
            page.changed_at,
            false,
        ),
        frontmatter: to_core_frontmatter(&parsed.frontmatter),
        body: parsed.body,
        revision: page.revision,
        raw: page.content,
        recent_changes,
        recent_uses: vec![],
        recent_feedback: vec![],
    })
}

fn save(
    state: &AppState,
    repo: &MemoryRepo,
    p: PersonalSkillsSaveParams,
    remote: bool,
) -> Outcome<SkillsSaveResult> {
    check_path(&p.path)?;
    let raw = render_skill_document(&to_mem_frontmatter(&p.frontmatter), &p.body)
        .map_err(RpcError::invalid)?;
    // A plain Markdown body can itself start with a frontmatter fence.
    validate_skill_document(&raw).map_err(RpcError::invalid)?;
    let message = memory_message(p.message.as_deref(), format!("Update skill {}", p.path));
    let written = repo.write_checked(
        &p.path,
        &raw,
        &author_for_user(),
        &message,
        p.base_revision.as_deref(),
    )?;
    if written.change.changed {
        changed(state);
    }
    Ok(SkillsSaveResult {
        change: to_core_change(written.change),
        revision: written.revision,
        skill: detail(state, repo, &p.path, remote)?,
    })
}

fn add_source(
    state: &AppState,
    p: PersonalSkillsSourcesAddParams,
) -> Outcome<SkillSourcesAddResult> {
    let name = p.name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(RpcError::invalid("Give the skill source a single-line name.").into());
    }
    let slug = p.slug.unwrap_or_else(|| slugify(name));
    if slug.is_empty()
        || !slug.bytes().enumerate().all(|(i, b)| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || (i > 0 && matches!(b, b'-' | b'_'))
        })
    {
        return Err(RpcError::invalid(
            "Use a lowercase source slug starting with a letter or digit.",
        )
        .into());
    }
    let root = folder(&p.path)?;
    let files = scan_registered_folder(&root).map_err(RpcError::invalid)?;
    let path = root
        .to_str()
        .ok_or_else(|| RpcError::invalid("Folder path is not valid UTF-8."))?;
    let created = state.store.add_personal_skill_source(&slug, name, path)?;
    let mut source = state
        .store
        .mark_personal_skill_source_synced(&created.id, None)?;
    source.skill_count = files.len() as u32;
    changed(state);
    Ok(SkillSourcesAddResult { source })
}

pub(crate) fn dispatch(state: &AppState, method: &str, raw: Value, remote: bool) -> Outcome<Value> {
    match method {
        "scan" | "import" | "sources.add" | "sources.remove" | "sources.sync" if remote => {
            return Err(RpcError::conflict("Do this on the computer itself.").into());
        }
        "sources.list" => {
            let _: Empty = params(raw)?;
            let sources = state
                .store
                .list_personal_skill_sources()?
                .into_iter()
                .map(|mut source| {
                    if let Ok(files) = scan_registered_folder(Path::new(&source.path)) {
                        source.skill_count = files.len() as u32;
                    }
                    source
                })
                .collect();
            return result(SkillSourcesListResult { sources });
        }
        "sources.add" => return result(add_source(state, params(raw)?)?),
        "sources.remove" => {
            let p: PersonalSkillsSourceParams = params(raw)?;
            state.store.remove_personal_skill_source(&p.id)?;
            changed(state);
            return result(Empty {});
        }
        "sources.sync" => {
            let p: PersonalSkillsSourceParams = params(raw)?;
            let source = state.store.get_personal_skill_source(&p.id)?;
            let scan = scan_registered_folder(Path::new(&source.path));
            let mut updated = state.store.mark_personal_skill_source_synced(
                &p.id,
                scan.as_ref().err().map(String::as_str),
            )?;
            if let Ok(files) = scan {
                updated.skill_count = files.len() as u32;
            }
            changed(state);
            return result(SkillSourcesSyncResult {
                sources: vec![updated],
            });
        }
        "list" | "get" | "save" | "delete" | "undo" | "scan" | "import" => {}
        _ => return Err(RpcError::invalid("unknown method").into()),
    }

    with_repo(state, |repo| match method {
        "list" => result(list(state, repo, params(raw)?)?),
        "get" => {
            let p: PersonalSkillsGetParams = params(raw)?;
            result(SkillsGetResult {
                skill: detail(state, repo, &p.path, remote)?,
            })
        }
        "save" => result(save(state, repo, params(raw)?, remote)?),
        "delete" => {
            let p: PersonalSkillsDeleteParams = params(raw)?;
            check_path(&p.path)?;
            let change = repo.delete_checked(
                &p.path,
                &author_for_user(),
                &format!("Delete skill {}", p.path),
                p.base_revision.as_deref(),
            )?;
            if change.changed {
                changed(state);
            }
            result(MemoryChangeResult {
                change: to_core_change(change),
            })
        }
        "undo" => {
            let p: PersonalSkillsUndoParams = params(raw)?;
            let change = repo.undo(&p.commit, &author_for_user())?;
            if change.changed {
                changed(state);
            }
            result(MemoryChangeResult {
                change: to_core_change(change),
            })
        }
        "scan" => {
            let p: PersonalSkillsScanParams = params(raw)?;
            repo.sync_external()?;
            result(scan_into(repo, &folder(&p.source_path)?, None)?)
        }
        "import" => {
            let p: PersonalSkillsImportParams = params(raw)?;
            repo.sync_external()?;
            let imported =
                import_into(repo, &folder(&p.source_path)?, None, &p.slugs, p.overwrite)?;
            if imported
                .change
                .as_ref()
                .is_some_and(|change| change.changed)
            {
                changed(state);
            }
            result(imported)
        }
        _ => unreachable!(),
    })
}

pub(crate) fn with_repo<T>(
    state: &AppState,
    f: impl FnOnce(&MemoryRepo) -> Outcome<T>,
) -> Outcome<T> {
    // Initialize lazily so a missing git installation cannot prevent server startup.
    // Serialize compound operations such as checking import conflicts and writing the batch.
    let mut slot = state
        .personal_skills
        .lock()
        .map_err(|_| RpcError::internal("Skill library unavailable."))?;
    let repo = match slot.as_ref() {
        Some(repo) => repo,
        None => slot.insert(MemoryRepo::open_personal_skills(state.store.root())?),
    };
    f(repo)
}
