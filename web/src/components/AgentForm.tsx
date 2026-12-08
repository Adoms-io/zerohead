import { ChevronDown, ChevronRight, CircleAlert } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import type { FormEvent, ReactNode, SelectHTMLAttributes } from "react";
import { Link } from "react-router";
import type {
  AdapterKind,
  Agent,
  AgentStatus,
  AgentTrust,
  AgentsCreateParams,
  AgentsUpdateParams,
  CompanyId,
  JsonValue,
} from "../api/types";
import { formatErrorMessage } from "../lib/errors";
import { limitNote } from "../lib/limitNote";
import {
  KEY_VAR,
  OPENROUTER_ADAPTERS,
  OPENROUTER_SETTINGS_PATH,
  usesOpenRouter,
} from "../lib/openrouter";
import {
  ADAPTER_LABELS,
  getAdapterConfigRecord,
  getAgentSubtreeIds,
} from "../lib/format";
import {
  AVAILABLE_KINDS,
  rowsFromConfig,
  rowsToConfig,
  specFor,
  type SecretRow,
  type SettingField,
} from "../lib/agentSettings";
import { UnavailableSettings } from "./agent/AgentSettingsView";
import { SecretListEditor } from "./agent/SecretListEditor";
import { ConfirmDialog } from "./memory/ConfirmDialog";
import { ToolNotice } from "./ToolNotice";
import { useUnsavedGuard } from "./UnsavedGuard";
import { Ticked } from "./ui";

/** What the owner has typed for each setting of the chosen kind, by key. */
type Values = Record<string, string | boolean>;

function valuesFromConfig(kind: AdapterKind, config: Record<string, unknown>): Values {
  const values: Values = {};
  for (const field of specFor(kind)?.fields ?? []) {
    const stored = config[field.key];
    if (field.input === "checkbox") {
      values[field.key] = typeof stored === "boolean" ? stored : field.defaultValue;
    } else if (typeof stored === "string" || typeof stored === "number") {
      values[field.key] = String(stored);
    }
  }
  return values;
}

function fieldValue(values: Values, field: SettingField): string | boolean {
  const value = values[field.key];
  if (field.input === "checkbox") return typeof value === "boolean" ? value : field.defaultValue;
  return typeof value === "string" ? value : "";
}

/** One field: its name above it and, where it says something, a note under it. */
function Row({
  label,
  htmlFor,
  hint,
  children,
}: {
  label: string;
  htmlFor: string;
  hint?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="onboard-field">
      <label className="onboard-label" htmlFor={htmlFor}>
        {label}
      </label>
      {children}
      {hint ? <p className="onboard-note">{hint}</p> : null}
    </div>
  );
}

/** A select with the page's own chevron (the browser's arrow is switched off in form.css). */
function Pick(props: SelectHTMLAttributes<HTMLSelectElement>) {
  return (
    <span className="af-select">
      <select className="onboard-input" {...props} />
      <ChevronDown aria-hidden="true" />
    </span>
  );
}

/** A checkbox drawn as a switch, with what it means under it. */
function Toggle({
  id,
  label,
  hint,
  checked,
  onChange,
  disabled,
}: {
  id: string;
  label: string;
  hint?: ReactNode;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled: boolean;
}) {
  return (
    <div className="af-toggle">
      <label htmlFor={id} className="af-switch">
        <span>{label}</span>
        <input
          id={id}
          type="checkbox"
          checked={checked}
          onChange={(e) => onChange(e.target.checked)}
          disabled={disabled}
        />
        <span className="af-track" aria-hidden="true" />
      </label>
      {hint ? <p className="onboard-note">{hint}</p> : null}
    </div>
  );
}

function SettingInput({
  field,
  value,
  onChange,
  disabled,
}: {
  field: SettingField;
  value: string | boolean;
  onChange: (value: string | boolean) => void;
  disabled: boolean;
}) {
  const id = `agent-setting-${field.key}`;
  const hint = <Ticked text={field.hint} />;
  if (field.input === "checkbox") {
    return (
      <Toggle
        id={id}
        label={field.label}
        hint={hint}
        checked={value === true}
        onChange={onChange}
        disabled={disabled}
      />
    );
  }
  return (
    <Row label={field.label} htmlFor={id} hint={hint}>
      {field.input === "select" ? (
        <Pick
          id={id}
          value={String(value)}
          onChange={(e) => onChange(e.target.value)}
          disabled={disabled}
        >
          <option value="">{field.defaultLabel}</option>
          {field.options.map((option) => (
            <option key={option} value={option}>
              {option}
            </option>
          ))}
        </Pick>
      ) : (
        <input
          id={id}
          type={field.input === "number" ? "number" : "text"}
          min={field.input === "number" ? 1 : undefined}
          step={field.input === "number" ? 1 : undefined}
          placeholder={field.placeholder}
          className={"mono" in field && field.mono ? "onboard-input af-mono" : "onboard-input"}
          autoComplete="off"
          spellCheck={false}
          value={String(value)}
          onChange={(e) => onChange(e.target.value)}
          disabled={disabled}
        />
      )}
    </Row>
  );
}

/** The settings OpenRouter's switch rewrites: they stay beside it, outside Other settings. */
const OPENROUTER_FIELDS = ["provider", "model"];

export interface AgentFormProps {
  companyId: CompanyId;
  agents: Agent[];
  agent?: Agent;
  submitting?: boolean;
  onCreate?: (params: AgentsCreateParams) => Promise<void> | void;
  onUpdate?: (params: AgentsUpdateParams) => Promise<void> | void;
  onCancel?: () => void;
  /** Loads the agent again from the server, for when its settings changed on another device. */
  onReload?: () => Promise<Agent | undefined | void> | Agent | undefined | void;
  /** The computer knows agents that work on their own (`INDEPENDENT_API_LEVEL`): show the switch. */
  canWorkOnItsOwn?: boolean;
  /** The computer is at `OPENROUTER_API_LEVEL`: whether its OpenRouter key is set (`keySet`
   * undefined while not known). Left out below it: no Use OpenRouter switch. */
  openRouter?: { keySet: boolean | undefined } | undefined;
}

/** What the settings of the form amount to, to tell whether they were changed. */
function settingsSignature(kind: AdapterKind, values: Values, rows: SecretRow[]): string {
  return JSON.stringify([
    kind,
    values,
    rows.map((row) => [row.name, row.saved, row.replacing, row.value]),
  ]);
}

export function AgentForm({
  companyId,
  agents,
  agent,
  submitting = false,
  onCreate,
  onUpdate,
  onCancel,
  onReload,
  canWorkOnItsOwn = false,
  openRouter,
}: AgentFormProps) {
  const existingConfig = getAdapterConfigRecord(agent?.adapter_config);
  const { setUnsavedGuard, confirmLeave } = useUnsavedGuard();

  const [name, setName] = useState(agent?.name ?? "");
  const [title, setTitle] = useState(agent?.title ?? "");
  const [reportsTo, setReportsTo] = useState<string>(agent?.reports_to ?? "");
  const [adapter, setAdapter] = useState<AdapterKind>(
    agent?.adapter ?? "claude_code",
  );
  const [values, setValues] = useState<Values>(() =>
    valuesFromConfig(agent?.adapter ?? "claude_code", existingConfig),
  );
  const [rows, setRows] = useState<SecretRow[]>(() =>
    agent && specFor(agent.adapter)
      ? rowsFromConfig(existingConfig, specFor(agent.adapter)!.list.key)
      : [],
  );
  const [pendingKind, setPendingKind] = useState<AdapterKind | null>(null);
  // What the settings were when they were last loaded from the server.
  const [baseKind, setBaseKind] = useState<AdapterKind | undefined>(agent?.adapter);
  const [baseConfig, setBaseConfig] = useState(existingConfig);
  const [settingsBaseline, setSettingsBaseline] = useState(() =>
    settingsSignature(adapter, values, rows),
  );
  const [stale, setStale] = useState(false);
  const [instructions, setInstructions] = useState(agent?.instructions ?? "");
  const [heartbeatSeconds, setHeartbeatSeconds] = useState<string>(
    agent?.heartbeat_interval_s != null ? String(agent.heartbeat_interval_s) : "",
  );
  const [status, setStatus] = useState<AgentStatus>(agent?.status ?? "active");
  const [trust, setTrust] = useState<AgentTrust>(agent?.trust ?? "trusted");
  const [independent, setIndependent] = useState(Boolean(agent?.independent));
  // Only an agent that reports to the owner can work on its own (plan/14 §2).
  const onItsOwn = independent && reportsTo === "";
  const [error, setError] = useState<string | null>(null);
  // Other settings: closed until the owner opens it, or a mistake inside it has to be seen.
  // Not part of what counts as a change, and it stays as it is when the tool changes.
  const [otherOpen, setOtherOpen] = useState(false);

  // OpenRouter (plan/15): a switch over Pi's and OpenCode's own model settings, at level 13.
  const offersOpenRouter = openRouter !== undefined && OPENROUTER_ADAPTERS.includes(adapter);
  // What would be saved: an empty field is not sent.
  const onOpenRouter =
    offersOpenRouter &&
    usesOpenRouter(adapter, Object.fromEntries(Object.entries(values).filter(([, v]) => v !== "")));
  const ownKey = rows.some((row) => row.name.trim() === KEY_VAR);
  const keyMissing = onOpenRouter && !ownKey && openRouter?.keySet === false;

  function setOpenRouter(on: boolean) {
    setValues((current) => {
      const model = String(current.model ?? "").trim();
      const bare = model.startsWith("openrouter/") ? model.slice("openrouter/".length) : model;
      if (adapter === "pi") return { ...current, provider: on ? "openrouter" : "", model: bare };
      return { ...current, model: on ? `openrouter/${bare}` : bare };
    });
  }

  const spec = specFor(adapter);
  /** An agent of a kind that has no adapter yet: shown as it is, settings left alone. */
  const unavailable = !spec;
  const originalKind = baseKind;

  // What shows without opening Other settings: a setting the tool cannot run without, and the
  // ones OpenRouter's switch rewrites. Which side a setting is on never depends on what is typed.
  const isPrimary = (field: SettingField) =>
    ("required" in field && field.required === true) ||
    (offersOpenRouter && OPENROUTER_FIELDS.includes(field.key));
  const primaryFields = spec?.fields.filter(isPrimary) ?? [];
  const otherFields = spec?.fields.filter((field) => !isPrimary(field)) ?? [];

  // What a closed Other settings would hide, in a few words. Never a value.
  const count = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;
  const named = rows.filter((row) => row.name.trim() !== "").length;
  const changed = otherFields.filter((field) => {
    const value = fieldValue(values, field);
    return field.input === "checkbox" ? value !== field.defaultValue : String(value).trim() !== "";
  }).length;
  const closedLine = [
    agent && status === "paused" ? "Paused" : "",
    trust === "low" ? "Low trust" : "",
    heartbeatSeconds.trim() !== "" ? `Heartbeat ${heartbeatSeconds.trim()} s` : "",
    spec && named > 0 ? count(named, spec.list.key === "env" ? "variable" : "header") : "",
    changed > 0 ? count(changed, "setting") : "",
  ]
    .filter(Boolean)
    .join(" · ");

  const bossOptions = useMemo(() => {
    if (!agent) return agents;
    const forbidden = getAgentSubtreeIds(agents, agent.id);
    return agents.filter((other) => !forbidden.has(other.id));
  }, [agents, agent]).filter((other) => !other.independent || other.id === reportsTo);

  // Unsaved changes: everything except the row ids, compared with how the form started.
  const settingsChanged = settingsSignature(adapter, values, rows) !== settingsBaseline;
  const fieldsSignature = JSON.stringify([
    name, title, reportsTo, instructions, heartbeatSeconds, status, trust, onItsOwn,
  ]);
  const [fieldsBaseline] = useState(fieldsSignature);
  const dirty = fieldsSignature !== fieldsBaseline || settingsChanged;
  const signature = fieldsSignature + settingsSignature(adapter, values, rows);
  // A message about what was typed goes away when the form changes.
  useEffect(() => setError(null), [signature]);
  useEffect(() => {
    setUnsavedGuard(dirty);
    return () => setUnsavedGuard(false);
  }, [dirty, setUnsavedGuard]);

  function chooseKind(kind: AdapterKind) {
    if (kind === adapter) return;
    if (!agent) {
      // A new agent has nothing saved to lose. Settings that exist in both kinds stay; the
      // list is names of variables for one kind and of headers for the other, so it is cleared
      // when it changes meaning.
      if (specFor(kind)?.list.key !== spec?.list.key) setRows([]);
      setAdapter(kind);
      return;
    }
    if (kind === originalKind) {
      // Back to what was saved: restore it without asking.
      setAdapter(kind);
      setValues(valuesFromConfig(kind, baseConfig));
      setRows(specFor(kind) ? rowsFromConfig(baseConfig, specFor(kind)!.list.key) : []);
      return;
    }
    setPendingKind(kind);
  }

  function confirmKind() {
    if (!pendingKind) return;
    // Settings do not carry over to another tool.
    setAdapter(pendingKind);
    setValues(valuesFromConfig(pendingKind, {}));
    setRows([]);
    setPendingKind(null);
  }

  /** The settings of another device replace the ones in the form; the other fields stay. */
  async function reloadSettings() {
    const fresh = (await onReload?.()) ?? agent;
    if (!fresh) return;
    const config = getAdapterConfigRecord(fresh.adapter_config);
    const nextValues = valuesFromConfig(fresh.adapter, config);
    const nextRows = specFor(fresh.adapter)
      ? rowsFromConfig(config, specFor(fresh.adapter)!.list.key)
      : [];
    setBaseKind(fresh.adapter);
    setBaseConfig(config);
    setAdapter(fresh.adapter);
    setValues(nextValues);
    setRows(nextRows);
    setSettingsBaseline(settingsSignature(fresh.adapter, nextValues, nextRows));
    setStale(false);
    setError(null);
  }

  /** The settings to send, or the first mistake in them and the field to go to, if it is outside
   * Other settings. */
  function buildConfig(): { config: Record<string, JsonValue> } | { error: string; focus?: string } {
    const config: Record<string, JsonValue> = {};
    if (!spec) return { config };
    for (const field of spec.fields) {
      const value = fieldValue(values, field);
      if (field.input === "checkbox") {
        if (value !== field.defaultValue) config[field.key] = value === true;
        continue;
      }
      const text = String(value).trim();
      if (text === "") {
        if ("required" in field && field.required) {
          return { error: `${field.label} is required.`, focus: `agent-setting-${field.key}` };
        }
        continue;
      }
      if (field.input === "number") {
        const parsed = Number(text);
        if (!Number.isInteger(parsed) || parsed <= 0) {
          return { error: `${field.label} must be a positive whole number.` };
        }
        config[field.key] = parsed;
      } else {
        config[field.key] = text;
      }
    }
    const list = rowsToConfig(rows, spec.list);
    if (!list.ok) return { error: list.error };
    if (Object.keys(list.value).length > 0) config[spec.list.key] = list.value;
    return { config };
  }

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    const trimmedName = name.trim();
    const trimmedTitle = title.trim();
    if (!trimmedName) {
      setError("Name is required.");
      document.getElementById("agent-name")?.focus();
      return;
    }
    if (!trimmedTitle) {
      setError("Say what it does in a few words.");
      document.getElementById("agent-title")?.focus();
      return;
    }

    let parsedHeartbeat: number | null = null;
    if (heartbeatSeconds.trim() !== "") {
      const parsed = Number(heartbeatSeconds.trim());
      if (!Number.isInteger(parsed) || parsed <= 0) {
        setError("Heartbeat interval must be a positive whole number of seconds.");
        setOtherOpen(true);
        return;
      }
      parsedHeartbeat = parsed;
    }

    // A save that does not touch the settings does not send them, so a rename from a form that
    // is out of date cannot undo what another device changed.
    const sendSettings = !agent || (!unavailable && settingsChanged);
    let nextConfig: Record<string, JsonValue> = {};
    if (sendSettings) {
      const built = buildConfig();
      if ("error" in built) {
        setError(built.error);
        if (built.focus) document.getElementById(built.focus)?.focus();
        else setOtherOpen(true);
        return;
      }
      nextConfig = built.config;
    }

    setError(null);
    try {
      if (agent && onUpdate) {
        await onUpdate({
          company_id: companyId,
          agent_id: agent.id,
          name: trimmedName,
          title: trimmedTitle,
          reports_to: reportsTo || null,
          ...(sendSettings ? { adapter, adapter_config: nextConfig } : {}),
          status,
          trust,
          heartbeat_interval_s: parsedHeartbeat,
          instructions,
          ...(canWorkOnItsOwn ? { independent: onItsOwn } : {}),
        });
      } else if (onCreate) {
        await onCreate({
          company_id: companyId,
          name: trimmedName,
          title: trimmedTitle,
          ...(reportsTo ? { reports_to: reportsTo } : {}),
          adapter,
          adapter_config: nextConfig,
          trust,
          ...(parsedHeartbeat != null
            ? { heartbeat_interval_s: parsedHeartbeat }
            : {}),
          instructions,
          ...(canWorkOnItsOwn && onItsOwn ? { independent: true } : {}),
        });
      }
    } catch (err) {
      // Everything typed stays in the form.
      const message = formatErrorMessage(err, "Could not save agent.");
      if (message.includes("no saved value to keep")) setStale(true);
      else setError(message);
      // What the computer refuses about the settings is most often inside Other settings.
      if (message.includes("adapter_config")) setOtherOpen(true);
    }
  }

  const note = limitNote(adapter, { openrouter: onOpenRouter });
  const toolName = ADAPTER_LABELS[adapter];
  const setting = (field: SettingField) => (
    <SettingInput
      key={`${adapter}-${field.key}`}
      field={field}
      value={fieldValue(values, field)}
      onChange={(value) => setValues((current) => ({ ...current, [field.key]: value }))}
      disabled={submitting}
    />
  );

  return (
    <form onSubmit={handleSubmit} className="af" noValidate>
      <div className="af-body">
        <Row label="Name" htmlFor="agent-name">
          <input
            id="agent-name"
            className="onboard-input"
            placeholder="Ada"
            autoComplete="off"
            value={name}
            onChange={(e) => setName(e.target.value)}
            disabled={submitting}
            autoFocus
          />
        </Row>

        <Row label="What it does" htmlFor="agent-title">
          <input
            id="agent-title"
            className="onboard-input"
            placeholder="Staff engineer"
            autoComplete="off"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            disabled={submitting}
          />
        </Row>

        <Row label="Runs on" htmlFor="agent-adapter">
          <Pick
            id="agent-adapter"
            value={adapter}
            onChange={(e) => chooseKind(e.target.value as AdapterKind)}
            disabled={submitting}
          >
            {unavailable ? (
              <option value={adapter} disabled>
                {toolName} (not available yet)
              </option>
            ) : null}
            {AVAILABLE_KINDS.map((kind) => (
              <option key={kind} value={kind}>
                {ADAPTER_LABELS[kind]}
              </option>
            ))}
          </Pick>
          {note ? (
            <p className="onboard-note" data-testid="limit-note">
              {note}
            </p>
          ) : null}
          {keyMissing ? (
            <p className="onboard-note" data-testid="openrouter-key-notice">
              No OpenRouter key is set, so this agent will wait.{" "}
              <Link to={OPENROUTER_SETTINGS_PATH} className="inline-link">
                Add your OpenRouter key in Settings
              </Link>
            </p>
          ) : null}
          <ToolNotice adapter={adapter} who={name.trim() || "This agent"} />
          {unavailable ? (
            <>
              <p className="onboard-note" role="status">
                {toolName} is not available yet, so this agent cannot run and its settings cannot
                be edited here. Choose something else for it to run on to give it settings.
              </p>
              {adapter === baseKind ? <UnavailableSettings config={baseConfig} /> : null}
            </>
          ) : null}
        </Row>

        {offersOpenRouter ? (
          <Toggle
            id="agent-openrouter"
            label="Use OpenRouter"
            checked={onOpenRouter}
            onChange={setOpenRouter}
            disabled={submitting}
          />
        ) : null}

        {primaryFields.map(setting)}

        <Row label="Reports to" htmlFor="agent-reports-to">
          <Pick
            id="agent-reports-to"
            value={reportsTo}
            onChange={(e) => setReportsTo(e.target.value)}
            disabled={submitting}
          >
            <option value="">You</option>
            {bossOptions.map((boss) => (
              <option key={boss.id} value={boss.id}>
                {boss.name}, {boss.title}
              </option>
            ))}
          </Pick>
        </Row>

        {canWorkOnItsOwn && reportsTo === "" ? (
          <Toggle
            id="agent-independent"
            label="Works on its own"
            hint={
              independent
                ? "It works for you outside the team, with a memory of its own. Its memory tools do not reach company memory; it is not sandboxed."
                : "Off: it is on the team and uses company memory."
            }
            checked={independent}
            onChange={setIndependent}
            disabled={submitting}
          />
        ) : null}

        <Row
          label="Instructions"
          htmlFor="agent-instructions"
          hint="Added to its prompt on every run."
        >
          <textarea
            id="agent-instructions"
            className="onboard-input"
            rows={4}
            placeholder="Focus on clean, tested changes and leave short progress comments."
            value={instructions}
            onChange={(e) => setInstructions(e.target.value)}
            disabled={submitting}
          />
        </Row>

        <div className="af-more">
          <button
            type="button"
            className="af-more-toggle"
            aria-expanded={otherOpen}
            aria-controls="agent-form-other"
            data-testid="agent-form-more"
            onClick={() => setOtherOpen((open) => !open)}
          >
            <ChevronRight aria-hidden="true" />
            <span>Other settings</span>
            {!otherOpen && closedLine ? <span className="af-more-line">{closedLine}</span> : null}
          </button>

          {otherOpen ? (
            <div id="agent-form-other" className="af-other">
              <div className="af-group">
                <Row
                  label="Heartbeat (seconds)"
                  htmlFor="agent-heartbeat"
                  hint="Leave blank to run only when woken by a task or comment."
                >
                  <input
                    id="agent-heartbeat"
                    className="onboard-input"
                    type="number"
                    min={1}
                    step={1}
                    placeholder="Only when woken"
                    value={heartbeatSeconds}
                    onChange={(e) => setHeartbeatSeconds(e.target.value)}
                    disabled={submitting}
                  />
                </Row>

                <Row
                  label="Memory trust"
                  htmlFor="agent-trust"
                  hint={
                    trust === "trusted"
                      ? "Trusted: writes to memory directly."
                      : "Low: its changes wait for your approval."
                  }
                >
                  <Pick
                    id="agent-trust"
                    value={trust}
                    onChange={(e) => setTrust(e.target.value as AgentTrust)}
                    disabled={submitting}
                  >
                    <option value="trusted">Trusted</option>
                    <option value="low">Low</option>
                  </Pick>
                </Row>

                {agent ? (
                  <Row label="Status" htmlFor="agent-status">
                    <Pick
                      id="agent-status"
                      value={status}
                      onChange={(e) => setStatus(e.target.value as AgentStatus)}
                      disabled={submitting}
                    >
                      <option value="active">Active</option>
                      <option value="paused">Paused</option>
                    </Pick>
                  </Row>
                ) : null}
              </div>

              {spec ? (
                <div className="af-group">
                  <div className="af-group-head">
                    <p className="af-group-name">{toolName}</p>
                    <p className="onboard-note">
                      <Ticked text={spec.summary} />
                    </p>
                  </div>
                  {otherFields.map(setting)}
                  <SecretListEditor
                    key={spec.list.key}
                    spec={spec.list}
                    rows={rows}
                    onChange={setRows}
                    disabled={submitting}
                  />
                  {spec.notes.length > 0 ? (
                    <div className="af-notes" data-testid="adapter-notes">
                      {spec.notes.map((text) => (
                        <p key={text}>
                          <Ticked text={text} />
                        </p>
                      ))}
                    </div>
                  ) : null}
                </div>
              ) : null}
            </div>
          ) : null}
        </div>
      </div>

      <div className="af-foot">
        <div className="af-foot-inner">
          {stale ? (
            <div className="af-stale" role="status">
              <span>
                This agent's settings changed on another device, so a value you kept is no longer
                saved. Load the saved settings again to continue. Everything else you typed stays.
              </span>
              <button type="button" className="btn" onClick={() => void reloadSettings()}>
                Load saved settings
              </button>
            </div>
          ) : null}
          {error ? (
            <p className="af-error" role="alert">
              <CircleAlert aria-hidden="true" />
              <span>{error}</span>
            </p>
          ) : null}

          <div className="af-acts">
            {onCancel ? (
              <button
                type="button"
                className="btn btn-plain"
                onClick={() => confirmLeave(onCancel)}
                disabled={submitting}
              >
                Cancel
              </button>
            ) : null}
            <button type="submit" className="btn btn-main" disabled={submitting}>
              {submitting ? "Saving…" : agent ? "Save changes" : "Create agent"}
            </button>
          </div>
        </div>
      </div>

      <ConfirmDialog
        open={pendingKind !== null}
        onOpenChange={(open) => {
          if (!open) setPendingKind(null);
        }}
        title={`Change what ${agent?.name ?? "this agent"} runs on?`}
        description={`Settings do not carry over. Changing ${agent?.name ?? "this agent"} to ${
          pendingKind ? ADAPTER_LABELS[pendingKind] : ""
        } clears its command, model, environment and the other settings of ${toolName}. Nothing changes until you save.`}
        confirmLabel={`Change to ${pendingKind ? ADAPTER_LABELS[pendingKind] : ""}`}
        cancelLabel={`Keep ${toolName}`}
        confirmVariant="primary"
        onConfirm={confirmKind}
      />
    </form>
  );
}
