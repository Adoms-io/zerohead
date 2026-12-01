//! Owner methods for costs, budgets, usage windows, and approvals.

use zerohead_core::{
    ApprovalResult, ApprovalsDecideParams, ApprovalsGetParams, ApprovalsListParams,
    ApprovalsListResult, BudgetResult, BudgetsAcknowledgeFaultParams, BudgetsDeleteParams,
    BudgetsIncidentsParams, BudgetsIncidentsResult, BudgetsListParams, BudgetsListResult,
    BudgetsSetParams, CostsByTaskParams, CostsByTaskResult, CostsSummaryParams, CostsSummaryResult,
    UsageClearParams, UsageWindowsResult,
};

use crate::AppState;
use crate::rpc;

pub(crate) fn costs_summary(
    state: &AppState,
    params: CostsSummaryParams,
) -> rpc::Outcome<CostsSummaryResult> {
    let rows = state.engine.cost_summary(&params.company_id, &params)?;
    Ok(CostsSummaryResult { rows })
}

pub(crate) fn costs_by_task(
    state: &AppState,
    params: CostsByTaskParams,
) -> rpc::Outcome<CostsByTaskResult> {
    Ok(CostsByTaskResult {
        rows: state.engine.task_costs(&params.company_id)?,
    })
}

pub(crate) fn budgets_list(
    state: &AppState,
    params: BudgetsListParams,
) -> rpc::Outcome<BudgetsListResult> {
    Ok(BudgetsListResult {
        budgets: state.engine.list_budgets(&params.company_id)?,
        fault: state.engine.spend_fault(&params.company_id)?,
    })
}

pub(crate) fn budgets_set(
    state: &AppState,
    params: BudgetsSetParams,
) -> rpc::Outcome<BudgetResult> {
    let company_id = params.company_id.clone();
    Ok(BudgetResult {
        budget: state.engine.set_budget(&company_id, params)?,
    })
}

pub(crate) fn budgets_delete(
    state: &AppState,
    params: BudgetsDeleteParams,
) -> rpc::Outcome<zerohead_core::rpc::Empty> {
    state
        .engine
        .delete_budget(&params.company_id, &params.budget_id)?;
    Ok(zerohead_core::rpc::Empty {})
}

pub(crate) fn budgets_incidents(
    state: &AppState,
    params: BudgetsIncidentsParams,
) -> rpc::Outcome<BudgetsIncidentsResult> {
    let (incidents, next_before) = state.engine.list_budget_incidents(
        &params.company_id,
        rpc::limit(params.limit),
        params.before.as_ref(),
    )?;
    Ok(BudgetsIncidentsResult {
        incidents,
        next_before,
    })
}

pub(crate) fn budgets_acknowledge_fault(
    state: &AppState,
    params: BudgetsAcknowledgeFaultParams,
) -> rpc::Outcome<zerohead_core::rpc::Empty> {
    state.engine.acknowledge_spend_fault(&params.company_id)?;
    Ok(zerohead_core::rpc::Empty {})
}

pub(crate) fn usage_clear(
    state: &AppState,
    params: UsageClearParams,
) -> rpc::Outcome<UsageWindowsResult> {
    Ok(UsageWindowsResult {
        windows: state
            .engine
            .clear_usage_window(params.adapter, &params.label)?,
    })
}

pub(crate) fn usage_windows(state: &AppState) -> rpc::Outcome<UsageWindowsResult> {
    Ok(UsageWindowsResult {
        windows: state.engine.list_usage_windows()?,
    })
}

pub(crate) fn approvals_list(
    state: &AppState,
    params: ApprovalsListParams,
) -> rpc::Outcome<ApprovalsListResult> {
    Ok(ApprovalsListResult {
        approvals: state.engine.list_approvals(
            &params.company_id,
            params.status,
            rpc::limit(params.limit),
        )?,
    })
}

pub(crate) fn approvals_get(
    state: &AppState,
    params: ApprovalsGetParams,
) -> rpc::Outcome<ApprovalResult> {
    Ok(ApprovalResult {
        approval: state
            .engine
            .get_approval(&params.company_id, &params.approval_id)?,
    })
}

pub(crate) fn approvals_decide(
    state: &AppState,
    params: ApprovalsDecideParams,
) -> rpc::Outcome<ApprovalResult> {
    Ok(ApprovalResult {
        approval: state.engine.decide_approval(
            &params.company_id,
            &params.approval_id,
            params.decision,
            params.reason.as_deref(),
        )?,
    })
}
