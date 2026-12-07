import * as Dialog from "@radix-ui/react-dialog";
import * as DropdownMenu from "@radix-ui/react-dropdown-menu";
import { Check, ChevronDown, Route, X } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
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
import { AGENT_TOOLS_PATH, isHarnessAdapter } from "../lib/harness";
import { limitNote } from "../lib/limitNote";
import {
  OPENROUTER_ADAPTERS,
  OPENROUTER_SETTINGS_PATH,
  configForOpenRouter,
  slugProblem,
} from "../lib/openrouter";
import { ToolIcon } from "./agent/toolIcons";
import { AgentFace } from "./AgentFace";
import { ConfirmDialog } from "./memory/ConfirmDialog";
import { useUnsavedGuard } from "./UnsavedGuard";

const MAX_TITLE_CHARS = 200;
/** What an agent sends with no tool connected: it waits for the tool, as the full form's default. */
const FALLBACK_ADAPTER: AdapterKind = "claude_code";
/** The OpenRouter chip's value among the tools' (`plan/15`). */
const OPENROUTER = "openrouter";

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
    for (const child of children.get(agent.id) ?? []) visit(child);
  };
  roots.forEach(visit);
  return ordered;
}

export interface NewAgentDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  companyId: CompanyId;
  agents: Agent[];
  harnesses: HarnessInfo[] | undefined;
  /** `harness.list` failed: the sheet says so, offers Try again, and Create still works. */
  harnessesFailed?: boolean;
  onRetryHarnesses?: () => void;
  submitting: boolean;
  onCreate: (params: AgentsCreateParams) => Promise<Agent>;
  onMoreSettings: () => void;
  /** The computer is at `INDEPENDENT_API_LEVEL`: the "Works on its own" switch shows. */
  canWorkOnItsOwn?: boolean;
  /** The computer is at `OPENROUTER_API_LEVEL`: whether its OpenRouter key is set. Left out
   * below it, and then there is no OpenRouter chip. */
  /** `keySet` is undefined while `openrouter.status` loads or when it failed. */
  openRouter?: { keySet: boolean | undefined } | undefined;
}

/**
 * New agent (`plan/13`): one small sheet. A name beside the agent's face, what it does, the
 * tool it runs on, who it reports to (You by default, with "Works on its own" under You), More
 * settings and Create. Create sends one `agents.create {introduce: true}` per press, closes the
 * sheet and opens the new agent's page.
 */
export function NewAgentDialog(props: NewAgentDialogProps) {
  if (!props.open) return null;
  return <NewAgentSheet {...props} />;
}

function NewAgentSheet({
  onOpenChange,
  companyId,
  agents,
  harnesses,
  harnessesFailed = false,
  onRetryHarnesses,
  submitting,
  onCreate,
  onMoreSettings,
  canWorkOnItsOwn = false,
  openRouter,
}: NewAgentDialogProps) {
  const navigate = useNavigate();
  const { setUnsavedGuard } = useUnsavedGuard();

  const tools = useMemo(
    () => (harnesses ?? []).filter((h) => h.state === "connected" && isHarnessAdapter(h.harness)),
    [harnesses],
  );
  // Archived agents and agents on their own take no reports (`AgentForm`'s rule).
  const managers = useMemo(
    () => orderAgentsTree(agents.filter((a) => !a.archived_at && !a.deleted_at && !a.independent)),
    [agents],
  );

  const [name, setName] = useState("");
  const [line, setLine] = useState("");
  const [picked, setPicked] = useState<string | null>(null);
  const [model, setModel] = useState("");
  const [through, setThrough] = useState<AdapterKind | null>(null);
  const [reportsTo, setReportsTo] = useState<AgentId | "">("");
  const [onItsOwn, setOnItsOwn] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [askDiscard, setAskDiscard] = useState(false);
  const sending = useRef(false);
  // The control that opened the sheet gets the focus back when the owner closes it: there is no
  // Dialog.Trigger to do it. Not when it hands over to the full form or to the new agent's page.
  const opener = useRef(document.activeElement instanceof HTMLElement ? document.activeElement : null);
  const handedOver = useRef(false);
  const chipsRef = useRef<HTMLDivElement>(null);

  // OpenRouter is a chip of its own when Pi or OpenCode is connected; it runs through one of them.
  const routers = tools.filter((t) => OPENROUTER_ADAPTERS.includes(t.harness));
  const options = [
    ...tools.map((t) => ({ value: t.harness as string, label: t.label, harness: t.harness })),
    ...(openRouter && routers.length > 0
      ? [{ value: OPENROUTER, label: "OpenRouter", harness: null }]
      : []),
  ];
  const onOpenRouter = picked === OPENROUTER && options.some((o) => o.value === OPENROUTER);
  const router = routers.find((t) => t.harness === through) ?? routers.find((t) => t.harness === "pi") ?? routers[0];
  const adapter: AdapterKind =
    onOpenRouter && router
      ? router.harness
      : (tools.find((t) => t.harness === picked)?.harness ?? tools[0]?.harness ?? FALLBACK_ADAPTER);
  const chosen = onOpenRouter ? OPENROUTER : adapter;
  const manager = managers.find((a) => a.id === reportsTo) ?? null;
  const independent = canWorkOnItsOwn && manager === null && onItsOwn;
  const note = tools.length > 0 ? limitNote(adapter, { openrouter: onOpenRouter }) : null;
  const modelProblem = onOpenRouter ? slugProblem(model.trim()) : null;

  const dirty = name.trim() !== "" || line.trim() !== "" || model.trim() !== "";
  // Not known yet: Create waits. Could not be checked: Create sends the fallback, which waits for
  // its tool when it is not connected (the engine leaves the wake-up pending).
  const toolsUnknown = harnesses === undefined && harnessesFailed;
  const ready =
    name.trim() !== "" &&
    line.trim() !== "" &&
    (harnesses !== undefined || toolsUnknown) &&
    modelProblem === null;

  useEffect(() => {
    setUnsavedGuard(dirty);
    return () => setUnsavedGuard(false);
  }, [dirty, setUnsavedGuard]);

  function close() {
    setUnsavedGuard(false);
    onOpenChange(false);
  }

  function requestClose() {
    if (sending.current) return;
    if (dirty) setAskDiscard(true);
    else close();
  }

  function pickTool(index: number) {
    const option = options[index];
    if (!option) return;
    setPicked(option.value);
    chipsRef.current?.querySelectorAll<HTMLButtonElement>('[role="radio"]')[index]?.focus();
  }

  function chipKey(e: KeyboardEvent<HTMLButtonElement>, index: number) {
    const n = options.length;
    const next =
      e.key === "ArrowRight" || e.key === "ArrowDown"
        ? (index + 1) % n
        : e.key === "ArrowLeft" || e.key === "ArrowUp"
          ? (index - 1 + n) % n
          : e.key === "Home"
            ? 0
            : e.key === "End"
              ? n - 1
              : null;
    if (next === null) return;
    e.preventDefault();
    pickTool(next);
  }

  async function create(e: FormEvent) {
    e.preventDefault();
    if (!ready || submitting || sending.current) return;
    sending.current = true;
    setError(null);
    try {
      const agent = await onCreate({
        company_id: companyId,
        name: name.trim(),
        title: line.trim(),
        ...(manager ? { reports_to: manager.id } : {}),
        adapter,
        ...(onOpenRouter ? { adapter_config: configForOpenRouter(adapter, model) } : {}),
        trust: "trusted",
        ...(independent ? { independent: true } : {}),
        introduce: true,
      });
      // The latch stays closed: the sheet is done, and nothing may send a second create.
      handedOver.current = true;
      close();
      void navigate(`/agents/${agent.id}`);
    } catch (err) {
      sending.current = false;
      setError(formatErrorMessage(err, "Could not create the agent."));
    }
  }

  const busy = submitting;
  const typedName = name.trim();

  return (
    <>
      <Dialog.Root
        open
        onOpenChange={(next) => {
          if (!next) requestClose();
        }}
      >
        <Dialog.Portal>
          <Dialog.Overlay className="new-agent-overlay" />
          <Dialog.Content
            className="new-agent"
            aria-describedby={undefined}
            onOpenAutoFocus={(e) => {
              e.preventDefault();
              document.getElementById("new-agent-name")?.focus();
            }}
            onCloseAutoFocus={(e) => {
              e.preventDefault();
              if (!handedOver.current) opener.current?.focus();
            }}
          >
            <Dialog.Title className="sr-only">New agent</Dialog.Title>
            <Dialog.Close asChild>
              <button type="button" aria-label="Close" className="new-agent-close" disabled={busy}>
                <X aria-hidden="true" />
              </button>
            </Dialog.Close>

            <form onSubmit={create} noValidate>
              <div className="new-agent-who">
                <AgentFace name={name} />
                <div className="new-agent-fields">
                  <input
                    id="new-agent-name"
                    className="new-agent-name"
                    aria-label="Name"
                    placeholder="Name"
                    autoComplete="off"
                    value={name}
                    onChange={(e) => {
                      setName(e.target.value);
                      setError(null);
                    }}
                    disabled={busy}
                  />
                  <input
                    className="new-agent-line"
                    aria-label="What it does"
                    placeholder="What it does, in a few words"
                    autoComplete="off"
                    maxLength={MAX_TITLE_CHARS}
                    value={line}
                    onChange={(e) => {
                      setLine(e.target.value);
                      setError(null);
                    }}
                    disabled={busy}
                  />
                </div>
              </div>

              <div className="new-agent-row">
                {toolsUnknown ? (
                  <>
                    <p className="new-agent-quiet">
                      Could not check your tools. A new agent runs on Claude Code, and waits if it
                      is not connected.
                    </p>
                    <button
                      type="button"
                      className="new-agent-link"
                      onClick={onRetryHarnesses}
                      disabled={busy}
                    >
                      Try again
                    </button>
                  </>
                ) : harnesses === undefined ? (
                  <p className="new-agent-quiet">Checking your tools…</p>
                ) : tools.length === 0 ? (
                  <Link
                    to={AGENT_TOOLS_PATH}
                    className="new-agent-link"
                    onClick={() => setUnsavedGuard(false)}
                  >
                    Connect a tool first
                  </Link>
                ) : options.length === 1 ? (
                  <p className="new-agent-quiet">Runs on {tools[0]!.label}</p>
                ) : (
                  <>
                    <span className="new-agent-label" id="new-agent-runs-on">
                      Runs on
                    </span>
                    <div
                      ref={chipsRef}
                      role="radiogroup"
                      aria-labelledby="new-agent-runs-on"
                      className="new-agent-chips"
                    >
                      {options.map((option, index) => {
                        const on = option.value === chosen;
                        return (
                          <button
                            key={option.value}
                            type="button"
                            role="radio"
                            aria-checked={on}
                            tabIndex={on ? 0 : -1}
                            className="new-agent-chip"
                            onClick={() => pickTool(index)}
                            onKeyDown={(e) => chipKey(e, index)}
                            disabled={busy}
                          >
                            {option.harness ? (
                              <ToolIcon harness={option.harness} />
                            ) : (
                              <Route aria-hidden="true" />
                            )}
                            {option.label}
                          </button>
                        );
                      })}
                    </div>
                  </>
                )}
              </div>
              {onOpenRouter && router ? (
                <div className="new-agent-row new-agent-openrouter">
                  <input
                    className="new-agent-line"
                    aria-label="Model"
                    placeholder="anthropic/claude-sonnet-4-5"
                    autoComplete="off"
                    spellCheck={false}
                    value={model}
                    onChange={(e) => {
                      setModel(e.target.value);
                      setError(null);
                    }}
                    aria-invalid={model.trim() !== "" && modelProblem !== null}
                    aria-describedby={model.trim() !== "" && modelProblem ? "new-agent-model-problem" : undefined}
                    disabled={busy}
                  />
                  {routers.length > 1 ? (
                    <DropdownMenu.Root>
                      <DropdownMenu.Trigger asChild disabled={busy}>
                        <button type="button" className="new-agent-reports">
                          <span className="new-agent-label">Through</span>{" "}
                          <strong>{router.label}</strong>
                          <ChevronDown aria-hidden="true" />
                        </button>
                      </DropdownMenu.Trigger>
                      <DropdownMenu.Portal>
                        <DropdownMenu.Content className="menu new-agent-menu" align="start" sideOffset={4}>
                          <DropdownMenu.RadioGroup
                            value={router.harness}
                            onValueChange={(v) => setThrough(v as AdapterKind)}
                          >
                            {routers.map((tool) => (
                              <DropdownMenu.RadioItem key={tool.harness} className="menu-item" value={tool.harness}>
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
                    <p className="new-agent-label">Through {router.label}</p>
                  )}
                </div>
              ) : null}
              {onOpenRouter && model.trim() !== "" && modelProblem ? (
                <p className="new-agent-note" id="new-agent-model-problem">
                  {modelProblem}
                </p>
              ) : null}
              {onOpenRouter && openRouter?.keySet === false ? (
                <Link
                  to={OPENROUTER_SETTINGS_PATH}
                  className="new-agent-link new-agent-key-link"
                  onClick={() => setUnsavedGuard(false)}
                >
                  Add your OpenRouter key in Settings
                </Link>
              ) : null}
              {note ? (
                <p className="new-agent-note" data-testid="limit-note">
                  {note}
                </p>
              ) : null}

              <div className="new-agent-row">
                <DropdownMenu.Root>
                  <DropdownMenu.Trigger asChild disabled={busy}>
                    <button type="button" className="new-agent-reports">
                      <span className="new-agent-label">Reports to</span>{" "}
                      <strong>{manager ? manager.name : "You"}</strong>
                      <ChevronDown aria-hidden="true" />
                    </button>
                  </DropdownMenu.Trigger>
                  <DropdownMenu.Portal>
                    <DropdownMenu.Content className="menu new-agent-menu" align="start" sideOffset={4}>
                      <DropdownMenu.RadioGroup
                        value={reportsTo}
                        onValueChange={(v) => setReportsTo(v as AgentId | "")}
                      >
                        <DropdownMenu.RadioItem className="menu-item" value="">
                          You
                          <DropdownMenu.ItemIndicator className="menu-check">
                            <Check aria-hidden="true" />
                          </DropdownMenu.ItemIndicator>
                        </DropdownMenu.RadioItem>
                        {managers.map((agent) => (
                          <DropdownMenu.RadioItem key={agent.id} className="menu-item" value={agent.id}>
                            {agent.name}
                            <DropdownMenu.ItemIndicator className="menu-check">
                              <Check aria-hidden="true" />
                            </DropdownMenu.ItemIndicator>
                          </DropdownMenu.RadioItem>
                        ))}
                      </DropdownMenu.RadioGroup>
                    </DropdownMenu.Content>
                  </DropdownMenu.Portal>
                </DropdownMenu.Root>
              </div>

              {canWorkOnItsOwn && manager === null ? (
                <button
                  type="button"
                  role="switch"
                  aria-checked={onItsOwn}
                  className="new-agent-switch"
                  onClick={() => setOnItsOwn((on) => !on)}
                  disabled={busy}
                >
                  <span className="new-agent-switch-text">
                    <span>Works on its own</span>
                    <span className="new-agent-quiet">Its own memory, outside the team</span>
                  </span>
                  <span className="new-agent-track" aria-hidden="true" />
                </button>
              ) : null}

              {error ? (
                <p role="alert" className="new-agent-error">
                  {error}
                </p>
              ) : null}

              <div className="new-agent-foot">
                <button
                  type="button"
                  className="new-agent-link"
                  onClick={() => {
                    handedOver.current = true;
                    setUnsavedGuard(false);
                    onMoreSettings();
                  }}
                  disabled={busy}
                >
                  More settings
                </button>
                <button type="submit" className="btn btn-main" disabled={!ready || busy}>
                  {busy ? "Creating…" : "Create"}
                </button>
              </div>
            </form>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>

      <ConfirmDialog
        open={askDiscard}
        onOpenChange={setAskDiscard}
        title={`Discard ${typedName || "this agent"}?`}
        description="What you typed goes."
        confirmLabel="Discard"
        cancelLabel="Keep editing"
        confirmVariant="danger"
        onConfirm={() => {
          setAskDiscard(false);
          close();
        }}
      />
    </>
  );
}
