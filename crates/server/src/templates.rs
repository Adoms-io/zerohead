//! RPC handlers for Company templates and portable export/import (`plan/36`, API level 36).

use std::path::Path;

use zerohead_core::{
    BundleSource, CompaniesExportParams, CompaniesExportResult, CompaniesImportParams,
    CompaniesImportPreviewParams, CompaniesImportPreviewResult, ImportResult,
    MAX_ARCHIVE_UPLOAD_BYTES, RpcError, TemplatesListResult,
};
use zerohead_engine::templates;

use crate::AppState;
use crate::rpc::Outcome;

pub(crate) fn templates_list() -> Outcome<TemplatesListResult> {
    Ok(TemplatesListResult {
        templates: templates::list_templates()?,
    })
}

pub(crate) fn companies_export(
    state: &AppState,
    p: CompaniesExportParams,
    remote: bool,
) -> Outcome<CompaniesExportResult> {
    if p.out_path.is_some() {
        if remote {
            return Err(RpcError::conflict("Do this on the computer itself.").into());
        }
        if let Some(out) = p.out_path.as_deref()
            && !Path::new(out.trim()).is_absolute()
        {
            return Err(RpcError::invalid("out_path must be an absolute path").into());
        }
    }
    Ok(templates::export_company(
        &state.store,
        &p.company_id,
        &p.options(),
    )?)
}

pub(crate) fn companies_import_preview(
    state: &AppState,
    p: CompaniesImportPreviewParams,
    remote: bool,
) -> Outcome<CompaniesImportPreviewResult> {
    check_bundle_source(&p.source, remote)?;
    Ok(templates::preview_import(
        &state.store,
        &p.source,
        p.mapping.as_ref(),
    )?)
}

pub(crate) fn companies_import(
    state: &AppState,
    p: CompaniesImportParams,
    remote: bool,
) -> Outcome<ImportResult> {
    check_bundle_source(&p.source, remote)?;
    Ok(templates::import_company(&state.engine, &p)?)
}

fn check_bundle_source(source: &BundleSource, remote: bool) -> Outcome<()> {
    match source {
        BundleSource::Template { .. } => Ok(()),
        BundleSource::ArchiveBase64 { data } => {
            let max_b64 = MAX_ARCHIVE_UPLOAD_BYTES.div_ceil(3) * 4 + 16;
            if data.trim().len() > max_b64 {
                return Err(RpcError::invalid(format!(
                    "uploaded archive exceeds {} byte limit",
                    MAX_ARCHIVE_UPLOAD_BYTES
                ))
                .into());
            }
            Ok(())
        }
        BundleSource::Path { path } => {
            if remote {
                return Err(RpcError::conflict("Do this on the computer itself.").into());
            }
            if !Path::new(path.trim()).is_absolute() {
                return Err(RpcError::invalid("path must be an absolute path").into());
            }
            Ok(())
        }
    }
}
