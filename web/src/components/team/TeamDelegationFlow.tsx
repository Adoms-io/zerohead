import { Link } from "react-router";
import { AlertTriangle } from "lucide-react";
import type { Team } from "../../api/types";
import { AgentFace } from "../AgentFace";
import { flowSummaryParts, type FlowHandoff, type OrgFlowModel } from "../../lib/orgFlow";
import { leadsWords, roleWords } from "../../lib/team";
import { teamRowWords } from "../../lib/teams";

export interface TeamDelegationFlowProps {
  model: OrgFlowModel;
  onSelectTeam: (team: Team) => void;
}

function HandoffList({
  handoffs,
  depth,
  label,
}: {
  handoffs: readonly FlowHandoff[];
  depth: number;
  label: string;
}) {
  if (handoffs.length === 0) return null;
  return (
    <ul className="flow-handoffs" data-depth={Math.min(depth, 5)} aria-label={label}>
      {handoffs.map((item) => (
        <li key={item.task.id}>
          <Link to={`/tasks/${item.task.id}`} className="flow-handoff">
            <span className="flow-num">#{item.task.number}</span>
            <span className="flow-handoff-main">
              <span className="flow-handoff-title">{item.task.title}</span>
              {item.detail ? <span className="flow-handoff-meta">{item.detail}</span> : null}
            </span>
            <span
              className="flow-handoff-state"
              data-tone={item.tone === "you" ? "you" : undefined}
            >
              {item.alert ? (
                <AlertTriangle className="alert-icon" aria-hidden="true" />
              ) : (
                <span
                  className="dot"
                  data-tone={item.tone === "plain" ? undefined : item.tone}
                  aria-hidden="true"
                />
              )}
              {item.statusText}
            </span>
          </Link>
        </li>
      ))}
    </ul>
  );
}

/**
 * Structured hairline org-delegation flow: reporting lines, teams, and active task handoffs
 * between owner, managers, teams, and direct reports.
 */
export function TeamDelegationFlow({ model, onSelectTeam }: TeamDelegationFlowProps) {
  const summary = model.totalHandoffs > 0 ? flowSummaryParts(model) : null;

  return (
    <div className="flow-view" id="team-panel-flow" role="tabpanel" aria-labelledby="team-tab-flow">
      {summary ? (
        <p className="flow-summary">
          <span>{summary.plain}</span>
          {summary.needsYou ? (
            <>
              {" · "}
              <span className="you-text">{summary.needsYou}</span>
            </>
          ) : null}
        </p>
      ) : (
        <p className="flow-quiet" role="status">
          No active delegations right now. Reporting lines and teams are shown below.
        </p>
      )}

      {model.rows.length > 0 ? (
        <ul className="tree flow-tree" aria-label="Delegation flow">
          <li>
            <div className="tree-row">
              <span className="you-mark">You</span>
              <span className="tree-note">The owner. Approvals and budgets end with you.</span>
            </div>
          </li>
          {model.rows.map((row) =>
            row.kind === "team" ? (
              <li key={`team-${row.team.id}`} className="flow-node">
                <button
                  type="button"
                  className="tree-row team-row"
                  data-depth={Math.min(row.depth + 1, 4)}
                  aria-label={`Team ${row.team.name}: ${teamRowWords(row.members, row.underAgent, row.insideTeam)}`}
                  onClick={() => onSelectTeam(row.team)}
                >
                  <span className="team-mark" aria-hidden="true">
                    {row.team.name.charAt(0).toUpperCase()}
                  </span>
                  <span className="tree-main">
                    <b>{row.team.name}</b>
                    <span className="role">{teamRowWords(row.members, row.underAgent, row.insideTeam)}</span>
                  </span>
                  {row.handoffs.length > 0 ? (
                    <span
                      className="flow-node-count"
                      data-you={row.waitingCount > 0 ? "true" : undefined}
                    >
                      {row.waitingCount > 0
                        ? `${row.waitingCount} needs you`
                        : `${row.handoffs.length} ${row.handoffs.length === 1 ? "handoff" : "handoffs"}`}
                    </span>
                  ) : null}
                </button>
                <HandoffList
                  handoffs={row.handoffs}
                  depth={row.depth + 2}
                  label={`Active handoffs for ${row.team.name}`}
                />
              </li>
            ) : (
              <li key={row.agent.id} className="flow-node">
                <Link
                  to={`/agents/${row.agent.id}`}
                  className="tree-row"
                  data-depth={Math.min(row.depth + 1, 4)}
                >
                  <AgentFace name={row.agent.name} ring={row.line?.ring ?? null} />
                  <span className="tree-main">
                    <b>{row.agent.name}</b>
                    <span className="role">
                      {roleWords(
                        row.agent.title,
                        row.manager ? `Reports to ${row.manager.name}.` : null,
                        leadsWords(row.reports),
                      )}
                    </span>
                  </span>
                  <span className="doing" data-you={row.line?.needsYou ? "true" : undefined}>
                    {row.line?.text ?? ""}
                  </span>
                  {row.handoffs.length > 0 ? (
                    <span
                      className="flow-node-count"
                      data-you={row.waitingCount > 0 ? "true" : undefined}
                    >
                      {row.waitingCount > 0
                        ? `${row.waitingCount} needs you`
                        : `${row.handoffs.length} ${row.handoffs.length === 1 ? "handoff" : "handoffs"}`}
                    </span>
                  ) : null}
                </Link>
                <HandoffList
                  handoffs={row.handoffs}
                  depth={row.depth + 2}
                  label={`Delegated tasks for ${row.agent.name}`}
                />
              </li>
            ),
          )}
        </ul>
      ) : null}

      {model.independent.length > 0 ? (
        <section aria-labelledby="flow-own-title" data-testid="flow-on-their-own">
          <h2 className="label" id="flow-own-title">
            On their own
          </h2>
          <ul className="tree flow-tree" aria-labelledby="flow-own-title">
            {model.independent.map((node) => (
              <li key={node.agent.id} className="flow-node">
                <Link to={`/agents/${node.agent.id}`} className="tree-row">
                  <AgentFace name={node.agent.name} ring={node.line?.ring ?? null} />
                  <span className="tree-main">
                    <b>{node.agent.name}</b>
                    <span className="role">
                      {roleWords(node.agent.title, "Works for you, with its own memory.", null)}
                    </span>
                  </span>
                  <span className="doing" data-you={node.line?.needsYou ? "true" : undefined}>
                    {node.line?.text ?? ""}
                  </span>
                  {node.handoffs.length > 0 ? (
                    <span
                      className="flow-node-count"
                      data-you={node.waitingCount > 0 ? "true" : undefined}
                    >
                      {node.waitingCount > 0
                        ? `${node.waitingCount} needs you`
                        : `${node.handoffs.length} ${node.handoffs.length === 1 ? "handoff" : "handoffs"}`}
                    </span>
                  ) : null}
                </Link>
                <HandoffList
                  handoffs={node.handoffs}
                  depth={1}
                  label={`Delegated tasks for ${node.agent.name}`}
                />
              </li>
            ))}
          </ul>
        </section>
      ) : null}
    </div>
  );
}
