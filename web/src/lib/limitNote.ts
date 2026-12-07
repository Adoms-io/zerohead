import type { AdapterKind } from "../api/types";

/**
 * Which limit applies to a tool's runs, in one quiet line under the tool choice (the New agent
 * sheet and the agent form). The words follow the parsers in `crates/runner` and the budgets
 * page of the docs: only a reported price counts toward a dollar budget, and a run that ends
 * with no usage report is charged an estimate. Scripts and HTTP get no line.
 */
export function limitNote(adapter: AdapterKind): string | null {
  switch (adapter) {
    case "claude_code":
      return "Its price counts toward your budgets. Claude Code's five-hour and seven-day windows also apply.";
    case "codex":
      return "Codex reports no price, so its usage never counts toward a dollar budget. A run that reports no usage is charged an estimate.";
    case "cursor":
      return "Cursor reports no usage, so each run is charged an estimate against your budgets.";
    case "pi":
      return "Counts toward your budgets when Pi reports a price.";
    case "opencode":
      return "Counts toward your budgets when OpenCode reports a price.";
    case "http":
    case "process":
      return null;
  }
}
