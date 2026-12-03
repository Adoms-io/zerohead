import * as Dialog from "@radix-ui/react-dialog";
import { Check, X } from "lucide-react";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
} from "react";
import { Link, useNavigate } from "react-router";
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
import { ToolIcon } from "./agent/toolIcons";
import { AgentFace } from "./AgentFace";
import { useUnsavedGuard } from "./UnsavedGuard";

type StepId = "role" | "tool" | "manager";
type StepDir = "none" | "forward" | "back";

const STEP_TITLES: Record<StepId, string> = {
  role: "What should it do?",
  tool: "Which tool runs it?",
  manager: "Who does it report to?",
};

const STEP_SUBTITLES: Record<StepId, string> = {
  role: "Give it a name and one line so you and the team know what to hand it.",
  tool: "Each run uses the command-line tool you connected on this computer.",
  manager: "It can see tasks assigned to itself and anyone below it in the tree.",
};

const MAX_TITLE_CHARS = 200;
const STEP_TRANSITION_MS = 220;
const CLOSE_TRANSITION_MS = 150;
const PICK_SETTLE_MS = 160;

/** Follows prefers-reduced-motion so CSS and step transitions stop together. */
function useReducedMotion(): boolean {
  const [reduced, setReduced] = useState<boolean>(() =>
    typeof window !== "undefined" && typeof window.matchMedia === "function"
      ? window.matchMedia("(prefers-reduced-motion: reduce)").matches
      : false,
  );

  useEffect(() => {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
      return;
    }
    const mq = window.matchMedia("(prefers-reduced-motion: reduce)");
    setReduced(mq.matches);
    const onChange = (e: MediaQueryListEvent) => setReduced(e.matches);
    if (typeof mq.addEventListener === "function") {
      mq.addEventListener("change", onChange);
      return () => mq.removeEventListener("change", onChange);
    }
    return undefined;
  }, []);

  return reduced;
}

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
  onCreate: (params: AgentsCreateParams) => Promise<Agent>;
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
  onCreate: (params: AgentsCreateParams) => Promise<Agent>;
  onMoreSettings: () => void;
}

interface LeavingStep {
  step: StepId;
  dir: "forward" | "back";
  seq: number;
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
  const navigate = useNavigate();
  const { setUnsavedGuard, confirmLeave } = useUnsavedGuard();
  const reducedMotion = useReducedMotion();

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
  const [stepDir, setStepDir] = useState<StepDir>("none");
  const [leaving, setLeaving] = useState<LeavingStep | null>(null);
  const [closing, setClosing] = useState(false);
  const [pickedKey, setPickedKey] = useState<string | null>(null);
  const [createdAgent, setCreatedAgent] = useState<Agent | null>(null);

  const [name, setName] = useState("");
  const [roleSentence, setRoleSentence] = useState("");
  const [selectedTool, setSelectedTool] = useState<AdapterKind | null>(
    () => connectedTools[0]?.harness ?? null,
  );
  const [reportsTo, setReportsTo] = useState<string>(firstRootId);
  const [error, setError] = useState<string | null>(null);

  const activePaneRef = useRef<HTMLDivElement>(null);
  const toolGridRef = useRef<HTMLDivElement>(null);
  const seqRef = useRef(0);
  const stepTimerRef = useRef<number | null>(null);
  const closeTimerRef = useRef<number | null>(null);
  const pickTimerRef = useRef<number | null>(null);
  const mountedRef = useRef(false);

  // Clear pending timers on unmount.
  useEffect(() => {
    return () => {
      if (stepTimerRef.current !== null) window.clearTimeout(stepTimerRef.current);
      if (closeTimerRef.current !== null) window.clearTimeout(closeTimerRef.current);
      if (pickTimerRef.current !== null) window.clearTimeout(pickTimerRef.current);
    };
  }, []);

  // If reduced motion turns on mid-transition, drop any outgoing layer at once.
  useEffect(() => {
    if (!reducedMotion) return;
    if (stepTimerRef.current !== null) {
      window.clearTimeout(stepTimerRef.current);
      stepTimerRef.current = null;
    }
    setLeaving(null);
    setStepDir("none");
  }, [reducedMotion]);

  // Clamp step index if the step list shrinks while open (e.g., harnesses finish loading with 1 tool).
  const safeIndex = Math.min(stepIndex, steps.length - 1);
  const step = steps[safeIndex]!;
  const isLastStep = safeIndex === steps.length - 1;
  const activeView = createdAgent ? "meet" : step;

  // Resolve the chosen adapter: the sole connected tool when skipped, else the selected one.
  const chosenAdapter: AdapterKind | null =
    connectedTools.length === 1
      ? connectedTools[0]!.harness
      : connectedTools.some((h) => h.harness === selectedTool)
        ? selectedTool
        : (connectedTools[0]?.harness ?? null);

  const selectedToolInfo = useMemo(
    () => connectedTools.find((h) => h.harness === chosenAdapter) ?? null,
    [connectedTools, chosenAdapter],
  );

  const dirty =
    createdAgent === null &&
    (name.trim().length > 0 || roleSentence.trim().length > 0);

  useEffect(() => {
    setUnsavedGuard(dirty);
    return () => setUnsavedGuard(false);
  }, [dirty, setUnsavedGuard]);

  const focusActiveStep = useCallback(() => {
    const pane = activePaneRef.current;
    if (!pane) return;
    if (activeView === "role") {
      pane.querySelector<HTMLInputElement>("#onboard-agent-name")?.focus();
      return;
    }
    if (activeView === "tool") {
      const checked = pane.querySelector<HTMLElement>('[role="radio"][aria-checked="true"]');
      if (checked) {
        checked.focus();
        return;
      }
      const firstControl = pane.querySelector<HTMLElement>('[role="radio"], a[href]');
      firstControl?.focus();
      return;
    }
    if (activeView === "manager") {
      const checked = pane.querySelector<HTMLInputElement>('input[type="radio"]:checked');
      if (checked) {
        checked.focus();
        return;
      }
      const firstInput = pane.querySelector<HTMLElement>('input[type="radio"]');
      firstInput?.focus();
      return;
    }
    pane.querySelector<HTMLButtonElement>("button")?.focus();
  }, [activeView]);

  // Move focus to the first control whenever the active step changes (initial focus is handled by onOpenAutoFocus).
  useEffect(() => {
    if (!mountedRef.current) {
      mountedRef.current = true;
      return;
    }
    focusActiveStep();
  }, [activeView, focusActiveStep]);

  const finishClose = useCallback(() => {
    if (closing) return;
    setUnsavedGuard(false);
    if (reducedMotion) {
      onClose();
      return;
    }
    setClosing(true);
    closeTimerRef.current = window.setTimeout(() => {
      onClose();
    }, CLOSE_TRANSITION_MS);
  }, [closing, onClose, reducedMotion, setUnsavedGuard]);

  function requestClose() {
    if (submitting || closing) return;
    if (dirty) {
      confirmLeave(finishClose);
    } else {
      finishClose();
    }
  }

  function transitionTo(nextIndex: number, dir: "forward" | "back") {
    if (stepTimerRef.current !== null) {
      window.clearTimeout(stepTimerRef.current);
      stepTimerRef.current = null;
    }
    if (reducedMotion) {
      setLeaving(null);
      setStepDir("none");
      setStepIndex(nextIndex);
      return;
    }
    seqRef.current += 1;
    const seq = seqRef.current;
    setLeaving({ step, dir, seq });
    setStepDir(dir);
    setStepIndex(nextIndex);
    stepTimerRef.current = window.setTimeout(() => {
      setLeaving((cur) => (cur && cur.seq === seq ? null : cur));
    }, STEP_TRANSITION_MS);
  }

  function markPicked(key: string) {
    if (reducedMotion) return;
    if (pickTimerRef.current !== null) {
      window.clearTimeout(pickTimerRef.current);
    }
    setPickedKey(key);
    pickTimerRef.current = window.setTimeout(() => {
      setPickedKey((cur) => (cur === key ? null : cur));
    }, PICK_SETTLE_MS);
  }

  function selectTool(harness: AdapterKind) {
    setSelectedTool(harness);
    markPicked(`tool:${harness}`);
    setError(null);
  }

  function handleToolCardKeyDown(e: KeyboardEvent<HTMLButtonElement>, index: number) {
    if (submitting || connectedTools.length === 0) return;
    let nextIndex: number | null = null;
    if (e.key === "ArrowRight" || e.key === "ArrowDown") {
      nextIndex = (index + 1) % connectedTools.length;
    } else if (e.key === "ArrowLeft" || e.key === "ArrowUp") {
      nextIndex = (index - 1 + connectedTools.length) % connectedTools.length;
    } else if (e.key === "Home") {
      nextIndex = 0;
    } else if (e.key === "End") {
      nextIndex = connectedTools.length - 1;
    } else if (e.key === " " || e.key === "Enter") {
      e.preventDefault();
      selectTool(connectedTools[index]!.harness);
      return;
    }
    if (nextIndex === null) return;
    e.preventDefault();
    const nextTool = connectedTools[nextIndex]!;
    selectTool(nextTool.harness);
    const cards = toolGridRef.current?.querySelectorAll<HTMLButtonElement>('[role="radio"]');
    cards?.[nextIndex]?.focus();
  }

  function handleMoreSettings() {
    setUnsavedGuard(false);
    onMoreSettings();
  }

  function handleGoToTools() {
    setUnsavedGuard(false);
    onClose();
  }

  function handleOpenAgent() {
    if (!createdAgent) return;
    setUnsavedGuard(false);
    onClose();
    void navigate(`/agents/${createdAgent.id}`);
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
    if (submitting || closing || createdAgent) return;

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
      transitionTo(safeIndex + 1, "forward");
      return;
    }

    if (!chosenAdapter) return;

    setError(null);
    try {
      const agent = await onCreate({
        company_id: companyId,
        name: name.trim(),
        title: roleSentence.trim(),
        ...(orderedAgents.length > 0 && reportsTo ? { reports_to: reportsTo } : {}),
        adapter: chosenAdapter,
        trust: "trusted",
        introduce: true,
      });
      setUnsavedGuard(false);
      if (stepTimerRef.current !== null) {
        window.clearTimeout(stepTimerRef.current);
        stepTimerRef.current = null;
      }
      if (!reducedMotion) {
        seqRef.current += 1;
        const seq = seqRef.current;
        setLeaving({ step, dir: "forward", seq });
        setStepDir("forward");
        stepTimerRef.current = window.setTimeout(() => {
          setLeaving((cur) => (cur && cur.seq === seq ? null : cur));
        }, STEP_TRANSITION_MS);
      } else {
        setLeaving(null);
        setStepDir("none");
      }
      setCreatedAgent(agent);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not create agent."));
    }
  }

  const progressValue = createdAgent ? "done" : `${safeIndex + 1}/${steps.length}`;
  const stepLabel = createdAgent ? "Ready" : `${safeIndex + 1} of ${steps.length}`;

  function renderLeavingPreview(prev: StepId) {
    return (
      <div className="onboard-head">
        <p className="onboard-title">{STEP_TITLES[prev]}</p>
        <p className="onboard-subtitle">{STEP_SUBTITLES[prev]}</p>
      </div>
    );
  }

  return (
    <Dialog.Root
      open
      onOpenChange={(next) => {
        if (!next) requestClose();
      }}
    >
      <Dialog.Portal>
        <Dialog.Content
          className="onboard-screen"
          data-fullscreen="true"
          data-motion-state={closing ? "closing" : "open"}
          data-reduced-motion={reducedMotion ? "true" : undefined}
          onOpenAutoFocus={(e) => {
            e.preventDefault();
            focusActiveStep();
          }}
        >
          <header className="onboard-top">
            <div className="onboard-top-inner">
              <p className="onboard-step-label">{stepLabel}</p>
              <Dialog.Close asChild>
                <button
                  type="button"
                  aria-label="Close"
                  className="onboard-close"
                  disabled={submitting || closing}
                >
                  <X className="h-4 w-4" aria-hidden="true" />
                </button>
              </Dialog.Close>
            </div>
            <div className="onboard-progress" aria-hidden="true">
              <div
                className="onboard-progress-fill"
                data-testid="onboard-progress"
                data-progress={progressValue}
              />
            </div>
          </header>

          {createdAgent ? (
            <div className="onboard-scroll">
              <div className="onboard-col">
                <div className="onboard-stage">
                  {leaving ? (
                    <div
                      key={`out-${leaving.seq}`}
                      className="onboard-pane"
                      data-step-phase="out"
                      data-step-dir={leaving.dir}
                      aria-hidden="true"
                    >
                      {renderLeavingPreview(leaving.step)}
                    </div>
                  ) : null}

                  <div
                    ref={activePaneRef}
                    key="in-meet"
                    className="onboard-pane onboard-meet"
                    data-step-phase={stepDir !== "none" ? "in" : undefined}
                    data-step-dir={stepDir !== "none" ? stepDir : undefined}
                  >
                    <div className="onboard-meet-face">
                      <AgentFace name={createdAgent.name} ring="working" />
                    </div>
                    <div className="onboard-meet-text">
                      <Dialog.Title className="onboard-title">
                        Meet {createdAgent.name}
                      </Dialog.Title>
                      <Dialog.Description className="onboard-subtitle">
                        It starts by reading your company&apos;s memory and writing its own instructions.
                      </Dialog.Description>
                    </div>
                    <div className="onboard-meet-actions">
                      <button
                        type="button"
                        className="btn btn-main"
                        onClick={handleOpenAgent}
                      >
                        Open {createdAgent.name}
                      </button>
                      <button
                        type="button"
                        className="btn"
                        onClick={finishClose}
                      >
                        Done
                      </button>
                    </div>
                  </div>
                </div>
              </div>
            </div>
          ) : (
            <form className="onboard-form" onSubmit={handleSubmit} noValidate>
              <div className="onboard-scroll">
                <div className="onboard-col">
                  <div className="onboard-stage">
                    {leaving ? (
                      <div
                        key={`out-${leaving.seq}`}
                        className="onboard-pane"
                        data-step-phase="out"
                        data-step-dir={leaving.dir}
                        aria-hidden="true"
                      >
                        {renderLeavingPreview(leaving.step)}
                      </div>
                    ) : null}

                    <div
                      ref={activePaneRef}
                      key={`in-${step}`}
                      className="onboard-pane"
                      data-step-phase={stepDir !== "none" ? "in" : undefined}
                      data-step-dir={stepDir !== "none" ? stepDir : undefined}
                    >
                      <div className="onboard-head">
                        <Dialog.Title id="onboard-step-title" className="onboard-title">
                          {STEP_TITLES[step]}
                        </Dialog.Title>
                        <Dialog.Description className="onboard-subtitle">
                          {STEP_SUBTITLES[step]}
                        </Dialog.Description>
                      </div>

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
                            <Link
                              to={AGENT_TOOLS_PATH}
                              className="btn"
                              onClick={handleGoToTools}
                            >
                              Open Agent tools
                            </Link>
                          </div>
                        ) : (
                          <div className="onboard-tool-section">
                            <div
                              ref={toolGridRef}
                              role="radiogroup"
                              aria-labelledby="onboard-step-title"
                              className="onboard-tool-grid"
                            >
                              {connectedTools.map((tool, index) => {
                                const selected = chosenAdapter === tool.harness;
                                const key = `tool:${tool.harness}`;
                                return (
                                  <button
                                    key={tool.harness}
                                    type="button"
                                    role="radio"
                                    aria-checked={selected}
                                    tabIndex={selected || (!chosenAdapter && index === 0) ? 0 : -1}
                                    className="onboard-tool-card"
                                    data-selected={selected ? "true" : undefined}
                                    data-picked={pickedKey === key ? "true" : undefined}
                                    onClick={() => selectTool(tool.harness)}
                                    onKeyDown={(e) => handleToolCardKeyDown(e, index)}
                                    disabled={submitting}
                                  >
                                    <span className="onboard-tool-check" aria-hidden="true">
                                      <Check className="h-3.5 w-3.5" strokeWidth={2.25} />
                                    </span>
                                    <ToolIcon
                                      harness={tool.harness}
                                      className="onboard-tool-icon"
                                    />
                                    <span className="onboard-tool-name">{tool.label}</span>
                                  </button>
                                );
                              })}
                            </div>
                            {selectedToolInfo ? (
                              <p
                                className="onboard-tool-status"
                                data-testid="onboard-tool-status"
                              >
                                {toolLine(selectedToolInfo)}
                              </p>
                            ) : null}
                          </div>
                        )
                      ) : null}

                      {step === "manager" ? (
                        <fieldset className="onboard-choices">
                          <legend className="sr-only">Manager</legend>
                          {orderedAgents.map((agent) => {
                            const selected = reportsTo === agent.id;
                            const key = `manager:${agent.id}`;
                            return (
                              <label
                                key={agent.id}
                                className="onboard-choice"
                                data-selected={selected ? "true" : undefined}
                                data-picked={pickedKey === key ? "true" : undefined}
                              >
                                <input
                                  type="radio"
                                  name="onboard-manager"
                                  className="onboard-radio"
                                  value={agent.id}
                                  checked={selected}
                                  onChange={() => {
                                    setReportsTo(agent.id);
                                    markPicked(key);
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
                            data-picked={pickedKey === "manager:" ? "true" : undefined}
                          >
                            <input
                              type="radio"
                              name="onboard-manager"
                              className="onboard-radio"
                              value=""
                              checked={reportsTo === ""}
                              onChange={() => {
                                setReportsTo("");
                                markPicked("manager:");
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
                          It starts by reading your company&apos;s memory and writing its own
                          instructions.
                        </p>
                      ) : null}
                    </div>
                  </div>

                  {error ? (
                    <p role="alert" className="onboard-error">
                      {error}
                    </p>
                  ) : null}
                </div>
              </div>

              <div className="onboard-foot-bar">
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
                        transitionTo(safeIndex - 1, "back");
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
              </div>
            </form>
          )}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
