import * as Dialog from "@radix-ui/react-dialog";
import * as DropdownMenu from "@radix-ui/react-dropdown-menu";
import { Check, ChevronDown, Route, X } from "lucide-react";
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
  OpenRouterModelsResult,
  Project,
} from "../api/types";
import { formatErrorMessage } from "../lib/errors";
import { ADAPTER_LABELS } from "../lib/format";
import { AGENT_TOOLS_PATH, HARNESS_ADAPTERS, isHarnessAdapter, toolLine } from "../lib/harness";
import { limitNote } from "../lib/limitNote";
import {
  OPENROUTER_ADAPTERS,
  OPENROUTER_SETTINGS_PATH,
  configForOpenRouter,
  slugProblem,
} from "../lib/openrouter";
import { fallbackOpenRouterCatalog, openRouterCatalogCaption } from "../lib/models";
import { ModelPicker } from "./agent/ModelPicker";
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
  tool: "An agent tool you connected on this computer.",
  manager: "It can see tasks assigned to itself and anyone below it in the tree.",
};

const MAX_TITLE_CHARS = 200;
const STEP_TRANSITION_MS = 220;
const CLOSE_TRANSITION_MS = 150;
const PICK_SETTLE_MS = 160;
/** What is sent when the tools could not be checked: the agent waits for the tool. */
const FALLBACK_ADAPTER: AdapterKind = "claude_code";
/** The OpenRouter card's value among the tools' (`plan/15`). */
const OPENROUTER = "openrouter";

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

/** What the new agent does first, or what it waits for: only what is true is said. */
function firstWords(onItsOwn: boolean, waits: string | null): string {
  const memory = onItsOwn ? "its own memory" : "your company's memory";
  return waits
    ? `${waits} Then it reads ${memory} and writes its own instructions.`
    : `It starts by reading ${memory} and writing its own instructions.`;
}

export interface NewAgentDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  companyId: CompanyId;
  agents: Agent[];
  harnesses: HarnessInfo[] | undefined;
  /** `harness.list` failed: the tool step says so, offers Try again, and Create still works. */
  harnessesFailed?: boolean;
  onRetryHarnesses?: () => void;
  submitting: boolean;
  onCreate: (params: AgentsCreateParams) => Promise<Agent>;
  /** The computer is at `ONBOARD_API_LEVEL`: Create sends `introduce: true`. Below it the agent
   * is made with no first task. */
  introduces?: boolean;
  /** The computer is at `PAUSED_CREATE_API_LEVEL`: "Wait before its first run" shows. */
  canWait?: boolean;
  /** The computer is below `HARNESS_API_LEVEL`: it has no list of connected tools, so every
   * tool can be chosen. */
  everyTool?: boolean;
  /** The computer is at `INDEPENDENT_API_LEVEL`: the "Works on its own" switch shows. */
  canWorkOnItsOwn?: boolean;
  /** The company's projects (API level 50, `AGENT_PROJECTS_API_LEVEL`). With them and at least
   * one project, the last step offers the projects to attach. Left out below it or with no
   * project, and then there is no projects picker. */
  projects?: Project[] | undefined;
  /** The computer is at `OPENROUTER_API_LEVEL`: whether its OpenRouter key is set (`keySet` is
   * undefined while `openrouter.status` loads or when it failed). Left out below it, and then
   * there is no OpenRouter card. */
  openRouter?: { keySet: boolean | undefined } | undefined;
  /** OpenRouter model catalog (`plan/30`, API level 32). */
  openRouterCatalog?: OpenRouterModelsResult | undefined;
  onRefreshOpenRouterModels?: (() => void) | undefined;
  refreshingOpenRouterModels?: boolean | undefined;
}

/**
 * New agent: a full-screen flow of up to three steps (what it does, which tool runs it, who it
 * reports to), then "Meet <name>". Create sends one `agents.create {introduce: true}` per press.
 * `plan/13` tells how the steps came back; `plan/16` §3 and §4 what they took over from the full
 * form (waiting before the first run) and why they make agents only for a connected tool.
 */
export function NewAgentDialog(props: NewAgentDialogProps) {
  if (!props.open) return null;
  return <NewAgentDialogBody {...props} />;
}

interface LeavingStep {
  step: StepId;
  dir: "forward" | "back";
  seq: number;
}

function NewAgentDialogBody({
  onOpenChange,
  companyId,
  agents,
  harnesses,
  harnessesFailed = false,
  onRetryHarnesses,
  submitting,
  onCreate,
  introduces = true,
  canWait = false,
  everyTool = false,
  canWorkOnItsOwn = false,
  projects,
  openRouter,
  openRouterCatalog,
  onRefreshOpenRouterModels,
  refreshingOpenRouterModels = false,
}: NewAgentDialogProps) {
  const navigate = useNavigate();
  const { setUnsavedGuard, confirmLeave } = useUnsavedGuard();
  const reducedMotion = useReducedMotion();
  const onClose = useCallback(() => onOpenChange(false), [onOpenChange]);

  const connectedTools = useMemo(
    () =>
      (harnesses ?? []).filter(
        (h) => h.state === "connected" && isHarnessAdapter(h.harness),
      ),
    [harnesses],
  );
  // Archived agents and agents on their own take no reports.
  const managers = useMemo(
    () => orderAgentsTree(agents.filter((a) => !a.archived_at && !a.deleted_at && !a.independent)),
    [agents],
  );
  const firstRootId = managers[0]?.id ?? "";

  // The tools an agent can run on: the connected ones, or every one on a computer too old to
  // connect them (below HARNESS_API_LEVEL, which is also below ANTIGRAVITY_API_LEVEL).
  const tools: { harness: AdapterKind; label: string }[] = everyTool
    ? HARNESS_ADAPTERS.filter((kind) => kind !== "antigravity").map((kind) => ({
        harness: kind,
        label: ADAPTER_LABELS[kind],
      }))
    : connectedTools;
  // OpenRouter is a card of its own when Pi or OpenCode is connected; it runs through one of them.
  const routers = tools.filter((t) => OPENROUTER_ADAPTERS.includes(t.harness));
  const options: { value: string; label: string; harness: AdapterKind | null }[] = [
    ...tools.map((t) => ({ value: t.harness as string, label: t.label, harness: t.harness })),
    ...(openRouter && routers.length > 0
      ? [{ value: OPENROUTER, label: "OpenRouter", harness: null }]
      : []),
  ];
  const optionCount = options.length;
  // `harness.list` failed: the tools are not known, and the agent is made on the fallback.
  const toolsUnknown = !everyTool && harnesses === undefined && harnessesFailed;

  // The tool step is always there: it says which tool runs the agent and the limit that applies.
  const steps = useMemo<StepId[]>(
    () => (managers.length > 0 ? ["role", "tool", "manager"] : ["role", "tool"]),
    [managers.length],
  );

  const [stepIndex, setStepIndex] = useState(0);
  const [stepDir, setStepDir] = useState<StepDir>("none");
  const [leaving, setLeaving] = useState<LeavingStep | null>(null);
  const [closing, setClosing] = useState(false);
  const [pickedKey, setPickedKey] = useState<string | null>(null);
  const [createdAgent, setCreatedAgent] = useState<Agent | null>(null);

  const [name, setName] = useState("");
  const [roleSentence, setRoleSentence] = useState("");
  const [picked, setPicked] = useState<string | null>(null);
  const [model, setModel] = useState("");
  const [modelOther, setModelOther] = useState<string | null>(null);
  const [waitFirst, setWaitFirst] = useState(false);
  const [through, setThrough] = useState<AdapterKind | null>(null);
  const [reportsTo, setReportsTo] = useState<string>(firstRootId);
  const [onItsOwn, setOnItsOwn] = useState(false);
  const [projectIds, setProjectIds] = useState<string[]>([]);
  const [defaultProjectId, setDefaultProjectId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const activePaneRef = useRef<HTMLDivElement>(null);
  const toolGridRef = useRef<HTMLDivElement>(null);
  const seqRef = useRef(0);
  const stepTimerRef = useRef<number | null>(null);
  const closeTimerRef = useRef<number | null>(null);
  const pickTimerRef = useRef<number | null>(null);
  const mountedRef = useRef(false);
  // One press, one `agents.create`: `submitting` arrives a render late. It stays closed after a
  // create that worked.
  const sending = useRef(false);
  // The control that opened the flow gets the focus back when the owner closes it: there is no
  // Dialog.Trigger to do it. Not when it hands over to another screen.
  const opener = useRef(document.activeElement instanceof HTMLElement ? document.activeElement : null);
  const handedOver = useRef(false);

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

  // The chosen tool: OpenRouter through Pi or OpenCode, else the picked one, else the first.
  const onOpenRouter = picked === OPENROUTER && options.some((o) => o.value === OPENROUTER);
  const router =
    routers.find((t) => t.harness === through) ?? routers.find((t) => t.harness === "pi") ?? routers[0];
  const chosenAdapter: AdapterKind | null =
    onOpenRouter && router
      ? router.harness
      : (tools.find((t) => t.harness === picked)?.harness ??
        tools[0]?.harness ??
        (toolsUnknown ? FALLBACK_ADAPTER : null));
  const chosen = onOpenRouter ? OPENROUTER : chosenAdapter;
  // Nothing connected, or the tools are still being checked.
  const noToolAvailable = chosenAdapter === null;
  const selectedToolInfo = onOpenRouter
    ? null
    : (connectedTools.find((h) => h.harness === chosenAdapter) ?? null);
  const effectiveOpenRouterCatalog = openRouterCatalog ?? fallbackOpenRouterCatalog();
  const effectiveModel = modelOther !== null ? modelOther : model;
  const modelProblem = onOpenRouter ? slugProblem(effectiveModel.trim()) : null;
  // Only a tool on the list has a limit line: not the fallback.
  const note =
    chosenAdapter && tools.some((t) => t.harness === chosenAdapter)
      ? limitNote(chosenAdapter, { openrouter: onOpenRouter })
      : null;
  // Made paused, with its introduction waiting for Resume (`plan/16` §4).
  const paused = canWait && waitFirst;

  // Only an agent that reports to the owner can work on its own (`plan/14`).
  const manager = managers.find((a) => a.id === reportsTo) ?? null;
  const independent = canWorkOnItsOwn && manager === null && onItsOwn;
  // The switch sits under "You" on the manager step; with nobody to report to yet, that step is
  // not shown and the switch is on the last one. Not before a tool is chosen: that screen only
  // asks to connect one.
  const offersOwnWay =
    canWorkOnItsOwn &&
    !noToolAvailable &&
    manager === null &&
    (step === "manager" || (!steps.includes("manager") && isLastStep));
  // The projects to attach: the picker on the last step (`plan/50`, API level 50).
  const canAttachProjects =
    projects !== undefined && projects.length > 0 && !noToolAvailable && isLastStep;
  // Why its first run does not start at once, when that is so.
  const waits = toolsUnknown
    ? "It waits if Claude Code is not connected."
    : onOpenRouter && openRouter?.keySet === false
      ? "It waits for your OpenRouter key."
      : null;

  const dirty =
    createdAgent === null &&
    (name.trim().length > 0 || roleSentence.trim().length > 0 || effectiveModel.trim().length > 0);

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
      const firstControl = pane.querySelector<HTMLElement>('[role="radio"], a[href], button');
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
    // `submitting` arrives a render after the press, so the latch counts too; once the agent
    // exists ("Meet <name>") the latch stays closed and closing is what is left to do.
    if (submitting || closing || (sending.current && !createdAgent)) return;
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

  function selectTool(value: string) {
    setPicked(value);
    markPicked(`tool:${value}`);
    setError(null);
  }

  function handleToolCardKeyDown(e: KeyboardEvent<HTMLButtonElement>, index: number) {
    if (submitting || optionCount === 0) return;
    let nextIndex: number | null = null;
    if (e.key === "ArrowRight" || e.key === "ArrowDown") {
      nextIndex = (index + 1) % optionCount;
    } else if (e.key === "ArrowLeft" || e.key === "ArrowUp") {
      nextIndex = (index - 1 + optionCount) % optionCount;
    } else if (e.key === "Home") {
      nextIndex = 0;
    } else if (e.key === "End") {
      nextIndex = optionCount - 1;
    } else if (e.key === " " || e.key === "Enter") {
      e.preventDefault();
      selectTool(options[index]!.value);
      return;
    }
    if (nextIndex === null) return;
    e.preventDefault();
    selectTool(options[nextIndex]!.value);
    const cards = toolGridRef.current?.querySelectorAll<HTMLButtonElement>('[role="radio"]');
    cards?.[nextIndex]?.focus();
  }

  /** A link out of the flow (Agent tools, the OpenRouter key): the flow closes behind it. */
  function handleLeaveByLink() {
    handedOver.current = true;
    setUnsavedGuard(false);
    onClose();
  }

  function handleOpenAgent() {
    if (!createdAgent) return;
    handedOver.current = true;
    setUnsavedGuard(false);
    onClose();
    void navigate(`/agents/${createdAgent.id}`);
  }

  const toolReady = !noToolAvailable && modelProblem === null;
  const canProceed = step === "tool" || isLastStep ? toolReady : true;

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    if (submitting || closing || createdAgent || sending.current) return;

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
      if (step === "tool" && !toolReady) return;
      setError(null);
      transitionTo(safeIndex + 1, "forward");
      return;
    }

    if (!chosenAdapter || !toolReady) return;

    sending.current = true;
    setError(null);
    try {
      const agent = await onCreate({
        company_id: companyId,
        name: name.trim(),
        title: roleSentence.trim(),
        ...(manager ? { reports_to: manager.id } : {}),
        adapter: chosenAdapter,
        ...(onOpenRouter ? { adapter_config: configForOpenRouter(chosenAdapter, effectiveModel) } : {}),
        trust: "trusted",
        ...(independent ? { independent: true } : {}),
        ...(introduces ? { introduce: true } : {}),
        ...(paused ? { paused: true } : {}),
        ...(canAttachProjects && projectIds.length > 0
          ? { project_ids: projectIds, default_project_id: defaultProjectId ?? undefined }
          : {}),
      });
      // The latch stays closed: the agent exists, and nothing may send a second create.
      setUnsavedGuard(false);
      if (paused) {
        // Nothing is working yet, so there is nobody to meet: its page says what Resume starts.
        handedOver.current = true;
        onClose();
        void navigate(`/agents/${agent.id}`);
        return;
      }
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
      sending.current = false;
      setError(formatErrorMessage(err, "Could not create agent."));
    }
  }

  const progressValue = createdAgent ? "done" : `${safeIndex + 1}/${steps.length}`;
  const stepLabel = createdAgent ? "Ready" : `${safeIndex + 1} of ${steps.length}`;
  const typedModel = effectiveModel.trim() !== "";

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
          onCloseAutoFocus={(e) => {
            e.preventDefault();
            if (!handedOver.current) opener.current?.focus();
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
                      <AgentFace
                        name={createdAgent.name}
                        ring={waits || !introduces ? null : "working"}
                      />
                    </div>
                    <div className="onboard-meet-text">
                      <Dialog.Title className="onboard-title">
                        Meet {createdAgent.name}
                      </Dialog.Title>
                      <Dialog.Description className="onboard-subtitle">
                        {introduces
                          ? firstWords(independent, waits)
                          : "Give it a task when you are ready."}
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
                        <>
                          {toolsUnknown ? (
                            <div className="onboard-empty">
                              <p className="onboard-empty-text">
                                Could not check your tools. A new agent runs on Claude Code, and
                                waits if it is not connected.
                              </p>
                              <button
                                type="button"
                                className="btn"
                                onClick={onRetryHarnesses}
                                disabled={submitting}
                              >
                                Try again
                              </button>
                            </div>
                          ) : !everyTool && harnesses === undefined ? (
                            <p className="onboard-note">Checking connected agent tools…</p>
                          ) : tools.length === 0 ? (
                            <div className="onboard-empty">
                              <p className="onboard-empty-text">
                                No agent tool is connected yet. Connect one first so this agent can
                                run.
                              </p>
                              <Link to={AGENT_TOOLS_PATH} className="btn" onClick={handleLeaveByLink}>
                                Open Agent tools
                              </Link>
                            </div>
                          ) : null}
                          {/* No card, no group: the lines above say what to do. */}
                          {optionCount === 0 ? null : (
                            <div className="onboard-tool-section">
                              <div
                                ref={toolGridRef}
                                role="radiogroup"
                                aria-labelledby="onboard-step-title"
                                className="onboard-tool-grid"
                              >
                                {options.map((option, index) => {
                                  const selected = chosen === option.value;
                                  const key = `tool:${option.value}`;
                                  return (
                                    <button
                                      key={option.value}
                                      type="button"
                                      role="radio"
                                      aria-checked={selected}
                                      // One stop for the group: the chosen card.
                                      tabIndex={selected ? 0 : -1}
                                      className="onboard-tool-card"
                                      data-selected={selected ? "true" : undefined}
                                      data-picked={pickedKey === key ? "true" : undefined}
                                      onClick={() => selectTool(option.value)}
                                      onKeyDown={(e) => handleToolCardKeyDown(e, index)}
                                      disabled={submitting}
                                    >
                                      <span className="onboard-tool-check" aria-hidden="true">
                                        <Check className="h-3.5 w-3.5" strokeWidth={2.25} />
                                      </span>
                                      {option.harness ? (
                                        <ToolIcon
                                          harness={option.harness}
                                          className="onboard-tool-icon"
                                        />
                                      ) : (
                                        <Route className="onboard-tool-icon" aria-hidden="true" />
                                      )}
                                      <span className="onboard-tool-name">{option.label}</span>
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
                              {onOpenRouter && router ? (
                                <div className="onboard-field onboard-openrouter">
                                  <label htmlFor="onboard-agent-model" className="onboard-label">
                                    Model
                                  </label>
                                  <ModelPicker
                                    id="onboard-agent-model"
                                    label="Model"
                                    models={effectiveOpenRouterCatalog.models}
                                    draft={{ value: model, other: modelOther }}
                                    onChange={(next) => {
                                      setModel(next.value);
                                      setModelOther(next.other);
                                      setError(null);
                                    }}
                                    allowDefault={false}
                                    placeholder="anthropic/claude-sonnet-4-5"
                                    disabled={submitting}
                                    caption={openRouterCatalogCaption(effectiveOpenRouterCatalog)}
                                    onRefresh={onRefreshOpenRouterModels}
                                    refreshing={refreshingOpenRouterModels}
                                    ariaInvalid={typedModel && modelProblem !== null}
                                    ariaDescribedBy={
                                      typedModel && modelProblem ? "onboard-model-problem" : undefined
                                    }
                                  />
                                  {typedModel && modelProblem ? (
                                    <p className="onboard-note" id="onboard-model-problem">
                                      {modelProblem}
                                    </p>
                                  ) : null}
                                  {routers.length > 1 ? (
                                    <DropdownMenu.Root>
                                      <DropdownMenu.Trigger asChild disabled={submitting}>
                                        <button type="button" className="onboard-through">
                                          Through <strong>{router.label}</strong>
                                          <ChevronDown aria-hidden="true" />
                                        </button>
                                      </DropdownMenu.Trigger>
                                      <DropdownMenu.Portal>
                                        <DropdownMenu.Content
                                          className="menu onboard-menu"
                                          align="start"
                                          sideOffset={4}
                                        >
                                          <DropdownMenu.RadioGroup
                                            value={router.harness}
                                            onValueChange={(v) => setThrough(v as AdapterKind)}
                                          >
                                            {routers.map((tool) => (
                                              <DropdownMenu.RadioItem
                                                key={tool.harness}
                                                className="menu-item"
                                                value={tool.harness}
                                              >
                                                {tool.label}
                                                <DropdownMenu.ItemIndicator className="menu-check">
                                                  <Check aria-hidden="true" />
                                                </DropdownMenu.ItemIndicator>
                                              </DropdownMenu.RadioItem>
                                            ))}
                                          </DropdownMenu.RadioGroup>
                                        </DropdownMenu.Content>
                                      </DropdownMenu.Portal>
                                    </DropdownMenu.Root>
                                  ) : (
                                    <p className="onboard-tool-status">Through {router.label}</p>
                                  )}
                                  {openRouter?.keySet === false ? (
                                    <Link
                                      to={OPENROUTER_SETTINGS_PATH}
                                      className="onboard-more"
                                      onClick={handleLeaveByLink}
                                    >
                                      Add your OpenRouter key in Settings
                                    </Link>
                                  ) : null}
                                </div>
                              ) : null}
                              {note ? (
                                <p className="onboard-note" data-testid="limit-note">
                                  {note}
                                </p>
                              ) : null}
                            </div>
                          )}
                        </>
                      ) : null}

                      {step === "manager" ? (
                        <fieldset className="onboard-choices">
                          <legend className="sr-only">Manager</legend>
                          {managers.map((agent) => {
                            const selected = manager?.id === agent.id;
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
                            data-selected={manager === null ? "true" : undefined}
                            data-picked={pickedKey === "manager:" ? "true" : undefined}
                          >
                            <input
                              type="radio"
                              name="onboard-manager"
                              className="onboard-radio"
                              value=""
                              checked={manager === null}
                              onChange={() => {
                                setReportsTo("");
                                markPicked("manager:");
                                setError(null);
                              }}
                              disabled={submitting}
                            />
                            <span className="onboard-dot" aria-hidden="true" />
                            <span className="onboard-choice-body">
                              <span className="onboard-choice-name">You</span>
                              <span className="onboard-choice-meta">No manager, top of the org</span>
                            </span>
                          </label>
                        </fieldset>
                      ) : null}

                      {canAttachProjects ? (
                        <div className="onboard-projects">
                          <p className="onboard-projects-label">Projects</p>
                          <fieldset className="onboard-ticks">
                            <legend className="sr-only">Projects</legend>
                            {projects!.map((project) => {
                              const checked = projectIds.includes(project.id);
                              return (
                                <label
                                  key={project.id}
                                  className="onboard-tick"
                                  data-selected={checked ? "true" : undefined}
                                >
                                  <input
                                    type="checkbox"
                                    className="sr-only"
                                    checked={checked}
                                    onChange={() => {
                                      setProjectIds((ids) =>
                                        checked
                                          ? ids.filter((id) => id !== project.id)
                                          : [...ids, project.id],
                                      );
                                      setDefaultProjectId((current) =>
                                        checked && current === project.id ? null : current,
                                      );
                                    }}
                                    disabled={submitting}
                                  />
                                  <span className="onboard-tick-box" aria-hidden="true">
                                    <Check />
                                  </span>
                                  <span className="onboard-tick-name">{project.name}</span>
                                  {projectIds.length > 1 ? (
                                    <button
                                      type="button"
                                      role="radio"
                                      aria-checked={defaultProjectId === project.id}
                                      aria-label={`Make ${project.name} the default project`}
                                      className="onboard-tick-default"
                                      onClick={(e) => {
                                        e.preventDefault();
                                        setDefaultProjectId((current) =>
                                          current === project.id ? null : project.id,
                                        );
                                      }}
                                      disabled={submitting}
                                    >
                                      Default
                                    </button>
                                  ) : null}
                                </label>
                              );
                            })}
                          </fieldset>
                          {projectIds.length === 1 ? (
                            <p className="onboard-note">
                              It is the default project: a task without a project of its own joins
                              it.
                            </p>
                          ) : null}
                        </div>
                      ) : null}

                      {offersOwnWay ? (
                        <button
                          type="button"
                          role="switch"
                          aria-checked={onItsOwn}
                          className="onboard-switch"
                          onClick={() => setOnItsOwn((on) => !on)}
                          disabled={submitting}
                        >
                          <span className="onboard-switch-text">
                            <span>Works on its own</span>
                            <span className="onboard-note">Its own memory, outside the team</span>
                          </span>
                          <span className="onboard-track" aria-hidden="true" />
                        </button>
                      ) : null}

                      {isLastStep && canWait && !noToolAvailable ? (
                        <button
                          type="button"
                          role="switch"
                          aria-checked={waitFirst}
                          className="onboard-switch"
                          onClick={() => setWaitFirst((on) => !on)}
                          disabled={submitting}
                        >
                          <span className="onboard-switch-text">
                            <span>Wait before its first run</span>
                            <span className="onboard-note">
                              It is made paused. Its introduction starts when you resume it.
                            </span>
                          </span>
                          <span className="onboard-track" aria-hidden="true" />
                        </button>
                      ) : null}

                      {isLastStep && !noToolAvailable && introduces && !paused ? (
                        <p className="onboard-note">
                          {firstWords(independent, waits)}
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
                  {safeIndex === 0 ? null : (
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
