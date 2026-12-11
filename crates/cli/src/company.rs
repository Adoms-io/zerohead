//! `zerohead company templates | export | import` (`plan/36`).
//!
//! Exports work read-only against the data directory without starting or waking any agent.
//! Imports validate the bundle, remap harnesses cleanly, and create the company atomically with
//! every agent and routine paused ($0 spend).

use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, bail};
use zerohead_core::{
    AdapterKind, AdapterPair, BundleSource, CompaniesImportParams, CompanyId, ExportOptions,
    ImportMapping,
};
use zerohead_engine::templates;
use zerohead_engine::{Engine, EngineConfig};
use zerohead_store::Store;

/// Lists all built-in starter templates embedded in `zerohead`.
pub fn list_templates() -> Result<()> {
    let items = templates::list_templates()?;
    for tpl in items {
        println!(
            "{:<24} {} ({} agents, {} teams, {} routines, {} memory pages)",
            tpl.id, tpl.name, tpl.agent_count, tpl.team_count, tpl.routine_count, tpl.memory_page_count
        );
        if !tpl.description.is_empty() {
            println!("  {}", tpl.description);
        }
    }
    Ok(())
}

/// Exports an existing company to a bundle directory or `.zerohead.tar.gz` archive.
pub fn export(
    home: &Path,
    company_ref: &str,
    out: &Path,
    include_handoffs: bool,
    include_task_templates: bool,
    strict: bool,
) -> Result<()> {
    if !home.join("instance.sqlite").is_file() {
        bail!("no zerohead data found in {}", home.display());
    }
    let store = Store::open_read_only(home)?;
    let company = resolve_company(&store, company_ref)?;
    let out_str = out.to_string_lossy().into_owned();
    let result = templates::export_company(
        &store,
        &company.id,
        &ExportOptions {
            include_handoffs,
            include_task_templates,
            strict,
            dry_run: false,
            out_path: Some(out_str),
        },
    )?;

    println!(
        "Exported \"{}\" to {}",
        company.name,
        result.written_path.as_deref().unwrap_or(&result.filename)
    );
    println!(
        "Included: {} teams, {} agents, {} routines, {} budgets, {} memory pages",
        result.preview.teams.len(),
        result.preview.agents.len(),
        result.preview.routines.len(),
        result.preview.budgets.len(),
        result.preview.memory_page_count
    );
    println!(
        "Stripped: {} secret/local keys, {} connectors/triggers, {} archived/deleted agents, {} runtime rows, {} handoffs, {} pending proposals",
        result.stripped_counts.secrets_stripped,
        result.stripped_counts.connectors_stripped,
        result.stripped_counts.archived_agents_stripped,
        result.stripped_counts.runtime_rows_stripped,
        result.stripped_counts.handoffs_stripped,
        result.stripped_counts.proposals_stripped
    );
    if !result.warnings.is_empty() {
        eprintln!("\nSecret-scan warnings:");
        for w in &result.warnings {
            eprintln!("  {}:{} ({})", w.path, w.line, w.kind);
        }
    }
    Ok(())
}

/// Imports a built-in starter template, bundle directory, or `.zerohead.tar.gz` archive.
#[allow(clippy::too_many_arguments)]
pub fn import(
    home: &Path,
    source_arg: &str,
    name: Option<&str>,
    adapter: Option<AdapterKind>,
    maps: &[(AdapterKind, AdapterKind)],
    dry_run: bool,
    introduce: bool,
    yes: bool,
) -> Result<()> {
    let source = resolve_source(source_arg)?;
    let mapping = build_mapping(adapter, maps);

    let store = if dry_run && !home.join("instance.sqlite").is_file() {
        Arc::new(Store::open_read_only(home)?)
    } else if dry_run {
        Arc::new(Store::open_read_only(home)?)
    } else {
        Arc::new(Store::open(home)?)
    };

    let preview = templates::preview_import(&store, &source, mapping.as_ref())?;
    let display_name = name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&preview.preview.company_name);

    println!("Import preview: {display_name}");
    if !preview.preview.description.is_empty() {
        println!("  {}", preview.preview.description);
    }
    println!(
        "  Structure: {} teams, {} agents, {} routines, {} budgets, {} memory pages, {} projects",
        preview.preview.teams.len(),
        preview.preview.agents.len(),
        preview.preview.routines.len(),
        preview.preview.budgets.len(),
        preview.preview.memory_page_count,
        preview.preview.projects.len()
    );
    if !preview.agents.is_empty() {
        println!("  Agents (all start paused, $0 spend):");
        for a in &preview.agents {
            let model = a.target_model.as_deref().unwrap_or("default");
            let state = if a.connected {
                "connected"
            } else {
                "not connected"
            };
            println!(
                "    - {} ({}) -> {} [model: {model}, {state}]",
                a.agent_name,
                a.agent_slug,
                zerohead_core::enum_str(&a.target_adapter)
            );
        }
    }
    for w in &preview.warnings {
        eprintln!("  Warning: {w}");
    }

    if dry_run {
        return Ok(());
    }

    if !yes {
        print!("Create company \"{display_name}\"? [y/N] ");
        io::stdout().flush()?;
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        let answer = line.trim().to_ascii_lowercase();
        if answer != "y" && answer != "yes" {
            println!("Cancelled.");
            return Ok(());
        }
    }

    let engine = Engine::new(store, EngineConfig::default());
    let imported = templates::import_company(
        &engine,
        &CompaniesImportParams {
            source,
            name: name.map(str::to_owned),
            mapping,
            introduce_on_resume: introduce,
        },
    )?;

    println!(
        "Created company \"{}\" ({}) with {} agents and {} routines (all paused).",
        imported.company.name,
        imported.company.id,
        imported.agents_created,
        imported.routines_created
    );
    Ok(())
}

pub fn parse_adapter_pair(raw: &str) -> std::result::Result<(AdapterKind, AdapterKind), String> {
    let Some((from_str, to_str)) = raw.split_once('=') else {
        return Err(format!("expected `from=to`, got `{raw}`"));
    };
    let from = crate::harness::parse_name(from_str.trim())?;
    let to = crate::harness::parse_name(to_str.trim())?;
    Ok((from, to))
}

fn build_mapping(
    adapter: Option<AdapterKind>,
    maps: &[(AdapterKind, AdapterKind)],
) -> Option<ImportMapping> {
    if adapter.is_none() && maps.is_empty() {
        return None;
    }
    Some(ImportMapping {
        default_adapter: adapter,
        adapter_map: maps
            .iter()
            .map(|(from, to)| AdapterPair {
                from: *from,
                to: *to,
            })
            .collect(),
        agent_overrides: Vec::new(),
    })
}

fn resolve_source(source: &str) -> Result<BundleSource> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        bail!("source must not be empty");
    }
    let path = Path::new(trimmed);
    if path.exists() {
        return Ok(BundleSource::Path {
            path: trimmed.to_owned(),
        });
    }
    let known = templates::list_templates()?;
    if known.iter().any(|t| t.id == trimmed) {
        return Ok(BundleSource::Template {
            template_id: trimmed.to_owned(),
        });
    }
    bail!("`{trimmed}` is neither an existing path nor a built-in starter template")
}

fn resolve_company(store: &Store, company_ref: &str) -> Result<zerohead_core::Company> {
    let companies = store.list_companies()?;
    let target = company_ref.trim();
    if let Some(exact_id) = companies.iter().find(|c| c.id.as_str() == target) {
        return Ok(exact_id.clone());
    }
    let mut matches: Vec<_> = companies
        .into_iter()
        .filter(|c| c.name.eq_ignore_ascii_case(target))
        .collect();
    match matches.len() {
        0 => bail!("no company found matching `{target}`"),
        1 => Ok(matches.remove(0)),
        _ => bail!("multiple companies match `{target}`; pass the company ID instead"),
    }
}
