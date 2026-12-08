import { useRunLog } from "../../api/hooks";
import type { AdapterKind, CompanyId, RunId } from "../../api/types";
import { latestStep } from "../../lib/whatHappened";

/**
 * The second line of a row whose run is going (Tasks, Runs): its live step, in the task page's
 * own words. Only such a row mounts this, so only a running run has its log read.
 */
export function LiveStep({
  companyId,
  runId,
  adapter,
  projectPath,
  title,
}: {
  companyId: CompanyId;
  runId: RunId;
  adapter: AdapterKind | null;
  projectPath: string | null;
  title?: string;
}) {
  const log = useRunLog(companyId, runId);
  return (
    <span className="task-sub" data-now="true" title={title}>
      {latestStep(log.data, { adapter, projectPath })}
    </span>
  );
}
