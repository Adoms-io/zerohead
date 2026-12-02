import { useEffect, useMemo, useState, type FormEvent } from "react";
import { Link } from "react-router";
import type {
  AdapterKind,
  Agent,
  AgentId,
  AgentsCreateParams,
  CompanyId,
  HarnessInfo,
} from "../api/types";
import { formatErrorMessage } from "../lib/errors";
import { AGENT_TOOLS_PATH, isHarnessAdapter, toolLine } from "../lib/harness";
import { CenterDialog } from "./CenterDialog";
import { useUnsavedGuard } from "./UnsavedGuard";

type StepId = "role" | "tool" | "manager";

const STEP_TITLES: Record<StepId, string> = {
  role: "What should it do?",
  tool: "Which tool runs it?",
  manager: "Who does it report to?",
};

const MAX_TITLE_CHARS = 200;

/** Orders agents in org-tree order (roots first, then their reports). */
function orderAgentsTree(agents: readonly Agent[]): Agent[] {
  const byId = new Map<AgentId, Agent>(agents.map((a) => [a.id, a]));
  const children = new Map<AgentId, Agent[]>();
  const roots: Agent[] = [];
  for (const agent of agents) {
    if (agent.reports_to && byId.has(agent.reports_to)) {
      const list = children.get(agent.reports_to) ?? [];
      list.push(agent);
      children.set(agent.reports_to, list);
    } else {
      roots.push(agent);
    }
  }
  const ordered: Agent[] = [];
  const visit = (agent: Agent) => {
    ordered.push(agent);
    for (const child of children.get(agent.id) ?? []) {
      visit(child);
    }
  };
  for (const root of roots) {
    visit(root);
  }
  return ordered;
}

export interface NewAgentDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  companyId: CompanyId;
  agents: Agent[];
  harnesses: HarnessInfo[] | undefined;
  submitting: boolean;
  onCreate: (params: AgentsCreateParams) => Promise<void>;
  onMoreSettings: () => void;
}

export function NewAgentDialog({
  open,
  onOpenChange,
  companyId,
  agents,
  harnesses,
  submitting,
  onCreate,
  onMoreSettings,
}: NewAgentDialogProps) {
  if (!open) return null;
  return (
    <NewAgentDialogBody
      onClose={() => onOpenChange(false)}
      companyId={companyId}
      agents={agents}
      harnesses={harnesses}
      submitting={submitting}
      onCreate={onCreate}
      onMoreSettings={onMoreSettings}
    />
  );
}

interface BodyProps {
  onClose: () => void;
  companyId: CompanyId;
  agents: Agent[];
  harnesses: HarnessInfo[] | undefined;
  submitting: boolean;
  onCreate: (params: AgentsCreateParams) => Promise<void>;
  onMoreSettings: () => void;
}

function NewAgentDialogBody({
  onClose,
  companyId,
  agents,
  harnesses,
  submitting,
  onCreate,
  onMoreSettings,
}: BodyProps) {
  const { setUnsavedGuard, confirmLeave } = useUnsavedGuard();

  const connectedTools = useMemo(
    () =>
      (harnesses ?? []).filter(
        (h) => h.state === "connected" && isHarnessAdapter(h.harness),
      ),
    [harnesses],
  );
  const orderedAgents = useMemo(() => orderAgentsTree(agents), [agents]);
  const firstRootId = orderedAgents[0]?.id ?? "";

  const steps = useMemo<StepId[]>(() => {
    const list: StepId[] = ["role"];
    if (harnesses === undefined || connectedTools.length !== 1) {
      list.push("tool");
    }
    if (orderedAgents.length > 0) {
      list.push("manager");
    }
    return list;
  }, [harnesses, connectedTools.length, orderedAgents.length]);

  const [stepIndex, setStepIndex] = useState(0);
  const [name, setName] = useState("");
  const [roleSentence, setRoleSentence] = useState("");
  const [selectedTool, setSelectedTool] = useState<AdapterKind | null>(
    () => connectedTools[0]?.harness ?? null,
  );
  const [reportsTo, setReportsTo] = useState<string>(firstRootId);
  const [error, setError] = useState<string | null>(null);

  // Clamp step index if the step list shrinks while open (e.g., harnesses finish loading with 1 tool).
  const safeIndex = Math.min(stepIndex, steps.length - 1);
  const step = steps[safeIndex]!;
  const isLastStep = safeIndex === steps.length - 1;

  // Resolve the chosen adapter: the sole connected tool when skipped, else the selected one.
  const chosenAdapter: AdapterKind | null =
    connectedTools.length === 1
      ? connectedTools[0]!.harness
      : connectedTools.some((h) => h.harness === selectedTool)
        ? selectedTool
        : (connectedTools[0]?.harness ?? null);

  const dirty = name.trim().length > 0 || roleSentence.trim().length > 0;

  useEffect(() => {
    setUnsavedGuard(dirty);
    return () => setUnsavedGuard(false);
  }, [dirty, setUnsavedGuard]);

  function requestClose() {
    if (submitting) return;
    if (dirty) {
      confirmLeave(onClose);
    } else {
      onClose();
    }
  }

  function handleMoreSettings() {
    setUnsavedGuard(false);
    onMoreSettings();
  }

  function handleGoToTools() {
    setUnsavedGuard(false);
    onClose();
  }

  const noToolAvailable =
    harnesses === undefined || connectedTools.length === 0 || chosenAdapter === null;
  const canProceed =
    step === "tool"
      ? !noToolAvailable
      : isLastStep
        ? !noToolAvailable
        : true;

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    if (submitting) return;

    if (step === "role") {
      if (!name.trim()) {
        setError("Give the agent a name.");
        return;
      }
      if (!roleSentence.trim()) {
        setError("Say what the agent does in one sentence.");
        return;
      }
    }

    if (!isLastStep) {
      if (step === "tool" && noToolAvailable) return;
      setError(null);
      setStepIndex(safeIndex + 1);
      return;
    }

    if (!chosenAdapter) return;

    setError(null);
    try {
      await onCreate({
        company_id: companyId,
        name: name.trim(),
        title: roleSentence.trim(),
        ...(orderedAgents.length > 0 && reportsTo ? { reports_to: reportsTo } : {}),
        adapter: chosenAdapter,
        trust: "trusted",
        introduce: true,
      });
      setUnsavedGuard(false);
      onClose();
    } catch (err) {
      setError(formatErrorMessage(err, "Could not create agent."));
    }
  }

  return (
    <CenterDialog
      open
      onOpenChange={(next) => {
        if (!next) requestClose();
      }}
      title={STEP_TITLES[step]}
      stepLabel={`${safeIndex + 1} of ${steps.length}`}
    >
      <form className="onboard-form" onSubmit={handleSubmit} noValidate>
        {step === "role" ? (
          <div className="onboard-fields">
            <div className="onboard-field">
              <label htmlFor="onboard-agent-name" className="onboard-label">
                Name
              </label>
              <input
                id="onboard-agent-name"
                className="onboard-input"
                type="text"
                placeholder="Ada"
                value={name}
                onChange={(e) => {
                  setName(e.target.value);
                  setError(null);
                }}
                disabled={submitting}
                required
                autoFocus
              />
            </div>

            <div className="onboard-field">
              <label htmlFor="onboard-agent-title" className="onboard-label">
                What it does
              </label>
              <input
                id="onboard-agent-title"
                className="onboard-input"
                type="text"
                placeholder="Builds and tests changes in the main repo"
                maxLength={MAX_TITLE_CHARS}
                value={roleSentence}
                onChange={(e) => {
                  setRoleSentence(e.target.value);
                  setError(null);
                }}
                disabled={submitting}
                required
              />
            </div>
          </div>
        ) : null}

        {step === "tool" ? (
          harnesses === undefined ? (
            <p className="onboard-note">Checking connected agent tools…</p>
          ) : connectedTools.length === 0 ? (
            <div className="onboard-empty">
              <p className="onboard-empty-text">
                No agent tool is connected yet. Connect one first so this agent can run.
              </p>
              <Link to={AGENT_TOOLS_PATH} className="btn" onClick={handleGoToTools}>
                Open Agent tools
              </Link>
            </div>
          ) : (
            <fieldset className="onboard-choices">
              <legend className="sr-only">Connected agent tools</legend>
              {connectedTools.map((tool) => {
                const selected = chosenAdapter === tool.harness;
                return (
                  <label
                    key={tool.harness}
                    className="onboard-choice"
                    data-selected={selected ? "true" : undefined}
                  >
                    <input
                      type="radio"
                      name="onboard-tool"
                      className="onboard-radio"
                      value={tool.harness}
                      checked={selected}
                      onChange={() => {
                        setSelectedTool(tool.harness);
                        setError(null);
                      }}
                      disabled={submitting}
                    />
                    <span className="onboard-dot" aria-hidden="true" />
                    <span className="onboard-choice-body">
                      <span className="onboard-choice-name">{tool.label}</span>
                      <span className="onboard-choice-meta">{toolLine(tool)}</span>
                    </span>
                  </label>
                );
              })}
            </fieldset>
          )
        ) : null}

        {step === "manager" ? (
          <fieldset className="onboard-choices">
            <legend className="sr-only">Manager</legend>
            {orderedAgents.map((agent) => {
              const selected = reportsTo === agent.id;
              return (
                <label
                  key={agent.id}
                  className="onboard-choice"
                  data-selected={selected ? "true" : undefined}
                >
                  <input
                    type="radio"
                    name="onboard-manager"
                    className="onboard-radio"
                    value={agent.id}
                    checked={selected}
                    onChange={() => {
                      setReportsTo(agent.id);
                      setError(null);
                    }}
                    disabled={submitting}
                  />
                  <span className="onboard-dot" aria-hidden="true" />
                  <span className="onboard-choice-body">
                    <span className="onboard-choice-name">{agent.name}</span>
                    <span className="onboard-choice-meta">{agent.title}</span>
                  </span>
                </label>
              );
            })}
            <label
              className="onboard-choice"
              data-selected={reportsTo === "" ? "true" : undefined}
            >
              <input
                type="radio"
                name="onboard-manager"
                className="onboard-radio"
                value=""
                checked={reportsTo === ""}
                onChange={() => {
                  setReportsTo("");
                  setError(null);
                }}
                disabled={submitting}
              />
              <span className="onboard-dot" aria-hidden="true" />
              <span className="onboard-choice-body">
                <span className="onboard-choice-name">No manager</span>
                <span className="onboard-choice-meta">Top of the org</span>
              </span>
            </label>
          </fieldset>
        ) : null}

        {isLastStep && !noToolAvailable ? (
          <p className="onboard-note">
            It starts by reading your company&apos;s memory and writing its own instructions.
          </p>
        ) : null}

        {error ? (
          <p role="alert" className="onboard-error">
            {error}
          </p>
        ) : null}

        <div className="onboard-foot">
          {safeIndex === 0 ? (
            <button
              type="button"
              className="onboard-more"
              onClick={handleMoreSettings}
              disabled={submitting}
            >
              More settings
            </button>
          ) : (
            <button
              type="button"
              className="btn"
              onClick={() => {
                setError(null);
                setStepIndex(safeIndex - 1);
              }}
              disabled={submitting}
            >
              Back
            </button>
          )}

          <div className="onboard-foot-actions">
            <button
              type="button"
              className="btn btn-plain"
              onClick={requestClose}
              disabled={submitting}
            >
              Cancel
            </button>
            <button
              type="submit"
              className="btn btn-main"
              disabled={submitting || !canProceed}
            >
              {isLastStep ? (submitting ? "Creating…" : "Create") : "Next"}
            </button>
          </div>
        </div>
      </form>
    </CenterDialog>
  );
}
