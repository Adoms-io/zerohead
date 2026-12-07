import { useEffect, useMemo, useState } from "react";
import type { FormEvent } from "react";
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
import { Button, Field, InlineAlert, Input, Select, Textarea, Ticked } from "./ui";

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
  if (field.input === "checkbox") {
    return (
      <div className="space-y-1">
        <label
          htmlFor={id}
          className="flex min-h-11 cursor-pointer items-center gap-2.5 text-sm font-medium text-[var(--text)]"
        >
          <input
            id={id}
            type="checkbox"
            className="h-4 w-4 shrink-0"
            checked={value === true}
            onChange={(e) => onChange(e.target.checked)}
            disabled={disabled}
          />
          <span>{field.label}</span>
        </label>
        <p className="-mt-2 pl-[26px] text-xs text-[var(--text-muted)]">
          <Ticked text={field.hint} />
        </p>
      </div>
    );
  }
  return (
    <Field label={field.label} htmlFor={id} hint={field.hint}>
      {field.input === "select" ? (
        <Select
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
        </Select>
      ) : (
        <Input
          id={id}
          type={field.input === "number" ? "number" : "text"}
          min={field.input === "number" ? 1 : undefined}
          step={field.input === "number" ? 1 : undefined}
          placeholder={field.placeholder}
          className={"mono" in field && field.mono ? "font-mono" : ""}
          autoComplete="off"
          spellCheck={false}
          value={String(value)}
          onChange={(e) => onChange(e.target.value)}
          disabled={disabled}
        />
      )}
    </Field>
  );
}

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
    // Settings do not carry over to another adapter.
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

  function buildConfig(): Record<string, JsonValue> | string {
    const config: Record<string, JsonValue> = {};
    if (!spec) return config;
    for (const field of spec.fields) {
      const value = fieldValue(values, field);
      if (field.input === "checkbox") {
        if (value !== field.defaultValue) config[field.key] = value === true;
        continue;
      }
      const text = String(value).trim();
      if (text === "") {
        if ("required" in field && field.required) return `${field.label} is required.`;
        continue;
      }
      if (field.input === "number") {
        const parsed = Number(text);
        if (!Number.isInteger(parsed) || parsed <= 0) {
          return `${field.label} must be a positive whole number.`;
        }
        config[field.key] = parsed;
      } else {
        config[field.key] = text;
      }
    }
    const list = rowsToConfig(rows, spec.list);
    if (!list.ok) return list.error;
    if (Object.keys(list.value).length > 0) config[spec.list.key] = list.value;
    return config;
  }

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    const trimmedName = name.trim();
    const trimmedTitle = title.trim();
    if (!trimmedName) {
      setError("Name is required.");
      return;
    }
    if (!trimmedTitle) {
      setError("Title is required.");
      return;
    }

    let parsedHeartbeat: number | null = null;
    if (heartbeatSeconds.trim() !== "") {
      const parsed = Number(heartbeatSeconds.trim());
      if (!Number.isInteger(parsed) || parsed <= 0) {
        setError("Heartbeat interval must be a positive whole number of seconds.");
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
      if (typeof built === "string") {
        setError(built);
        return;
      }
      nextConfig = built;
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
    }
  }

  return (
    <form onSubmit={handleSubmit} className="space-y-4">
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Field label="Name" htmlFor="agent-name">
          <Input
            id="agent-name"
            placeholder="Ada"
            value={name}
            onChange={(e) => setName(e.target.value)}
            disabled={submitting}
            autoFocus
          />
        </Field>

        <Field label="Title" htmlFor="agent-title">
          <Input
            id="agent-title"
            placeholder="Staff Engineer"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            disabled={submitting}
          />
        </Field>
      </div>

      <Field label="Reports to" htmlFor="agent-reports-to">
        <Select
          id="agent-reports-to"
          value={reportsTo}
          onChange={(e) => setReportsTo(e.target.value)}
          disabled={submitting}
        >
          <option value="">Top of org (no manager)</option>
          {bossOptions.map((boss) => (
            <option key={boss.id} value={boss.id}>
              {boss.name} — {boss.title}
            </option>
          ))}
        </Select>
      </Field>

      {canWorkOnItsOwn && reportsTo === "" ? (
        <div className="space-y-1">
          <label
            htmlFor="agent-independent"
            className="flex min-h-11 cursor-pointer items-center gap-2.5 text-sm font-medium text-[var(--text)]"
          >
            <input
              id="agent-independent"
              type="checkbox"
              className="h-4 w-4 shrink-0"
              checked={independent}
              onChange={(e) => setIndependent(e.target.checked)}
              disabled={submitting}
            />
            <span>Works on its own</span>
          </label>
          <p className="-mt-2 pl-[26px] text-xs text-[var(--text-muted)]">
            {independent
              ? "It works for you outside the team, with a memory of its own. Its memory tools do not reach company memory; it is not sandboxed."
              : "Off: it is on the team and uses company memory."}
          </p>
        </div>
      ) : null}

      <section
        className="space-y-4 rounded-xl border border-[var(--border)] p-3.5"
      >
        <Field
          label="Adapter"
          htmlFor="agent-adapter"
          hint={spec?.summary}
        >
          <Select
            id="agent-adapter"
            value={adapter}
            onChange={(e) => chooseKind(e.target.value as AdapterKind)}
            disabled={submitting}
          >
            {unavailable ? (
              <option value={adapter} disabled>
                {ADAPTER_LABELS[adapter]} (not available yet)
              </option>
            ) : null}
            {AVAILABLE_KINDS.map((kind) => (
              <option key={kind} value={kind}>
                {ADAPTER_LABELS[kind]}
              </option>
            ))}
          </Select>
        </Field>

        {offersOpenRouter ? (
          <label
            htmlFor="agent-openrouter"
            className="flex min-h-11 cursor-pointer items-center gap-2.5 text-sm font-medium text-[var(--text)]"
          >
            <input
              id="agent-openrouter"
              type="checkbox"
              className="h-4 w-4 shrink-0"
              checked={onOpenRouter}
              onChange={(e) => setOpenRouter(e.target.checked)}
              disabled={submitting}
            />
            <span>Use OpenRouter</span>
          </label>
        ) : null}

        {limitNote(adapter, { openrouter: onOpenRouter }) ? (
          <p className="-mt-2 text-xs text-[var(--text-muted)]" data-testid="limit-note">
            {limitNote(adapter, { openrouter: onOpenRouter })}
          </p>
        ) : null}

        {keyMissing ? (
          <p className="text-xs text-[var(--text-secondary)]" data-testid="openrouter-key-notice">
            No OpenRouter key is set, so this agent will wait.{" "}
            <Link to={OPENROUTER_SETTINGS_PATH} className="underline underline-offset-2">
              Add your OpenRouter key in Settings
            </Link>
          </p>
        ) : null}

        <ToolNotice adapter={adapter} who={name.trim() || "This agent"} />

        {spec ? (
          <>
            {spec.fields.map((field) => (
              <SettingInput
                key={`${adapter}-${field.key}`}
                field={field}
                value={fieldValue(values, field)}
                onChange={(value) =>
                  setValues((current) => ({ ...current, [field.key]: value }))
                }
                disabled={submitting}
              />
            ))}
            <SecretListEditor
              key={spec.list.key}
              spec={spec.list}
              rows={rows}
              onChange={setRows}
              disabled={submitting}
            />
            {spec.notes.length > 0 ? (
              <div
                className="space-y-1.5 rounded-lg bg-[var(--surface-subtle)] px-3 py-2.5 text-xs text-[var(--text-secondary)]"
                data-testid="adapter-notes"
              >
                {spec.notes.map((note) => (
                  <p key={note}>
                    <Ticked text={note} />
                  </p>
                ))}
              </div>
            ) : null}
          </>
        ) : (
          <>
            <InlineAlert tone="warning">
              {ADAPTER_LABELS[adapter]} is not available yet, so this agent cannot run and its
              settings cannot be edited here. Choose another adapter to give it settings.
            </InlineAlert>
            {adapter === baseKind ? <UnavailableSettings config={baseConfig} /> : null}
          </>
        )}
      </section>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Field
          label="Memory trust"
          htmlFor="agent-trust"
          hint={
            trust === "trusted"
              ? "Trusted: writes to memory directly."
              : "Low: its changes wait for your approval."
          }
        >
          <Select
            id="agent-trust"
            value={trust}
            onChange={(e) => setTrust(e.target.value as AgentTrust)}
            disabled={submitting}
          >
            <option value="trusted">Trusted — writes to memory directly</option>
            <option value="low">Low — its changes wait for your approval</option>
          </Select>
        </Field>

        <Field
          label="Heartbeat interval (seconds)"
          htmlFor="agent-heartbeat"
          hint="Leave blank to run only when woken by a task or comment."
        >
          <Input
            id="agent-heartbeat"
            type="number"
            min={1}
            step={1}
            placeholder="Only when woken"
            value={heartbeatSeconds}
            onChange={(e) => setHeartbeatSeconds(e.target.value)}
            disabled={submitting}
          />
        </Field>

        {agent ? (
          <Field label="Status" htmlFor="agent-status">
            <Select
              id="agent-status"
              value={status}
              onChange={(e) => setStatus(e.target.value as AgentStatus)}
              disabled={submitting}
            >
              <option value="active">Active</option>
              <option value="paused">Paused</option>
            </Select>
          </Field>
        ) : null}
      </div>

      <Field
        label="Instructions"
        htmlFor="agent-instructions"
        hint="Appended to the agent's prompt on every run."
      >
        <Textarea
          id="agent-instructions"
          rows={4}
          placeholder="Focus on clean, tested changes and leave concise progress comments."
          value={instructions}
          onChange={(e) => setInstructions(e.target.value)}
          disabled={submitting}
        />
      </Field>

      {stale ? (
        <InlineAlert tone="warning">
          <span className="block">
            This agent's settings changed on another device, so a value you kept is no longer
            saved. Load the saved settings again to continue. Everything else you typed stays.
          </span>
          <Button
            size="sm"
            variant="secondary"
            className="mt-2"
            onClick={() => void reloadSettings()}
          >
            Load saved settings
          </Button>
        </InlineAlert>
      ) : null}
      {error ? <InlineAlert>{error}</InlineAlert> : null}

      <div className="flex justify-end gap-2 pt-2">
        {onCancel ? (
          <Button
            variant="ghost"
            onClick={() => confirmLeave(onCancel)}
            disabled={submitting}
          >
            Cancel
          </Button>
        ) : null}
        <Button type="submit" variant="primary" disabled={submitting}>
          {submitting
            ? "Saving…"
            : agent
              ? "Save changes"
              : "Create agent"}
        </Button>
      </div>

      <ConfirmDialog
        open={pendingKind !== null}
        onOpenChange={(open) => {
          if (!open) setPendingKind(null);
        }}
        title="Change the adapter?"
        description={`Settings do not carry over to another adapter. Changing ${agent?.name ?? "this agent"} to ${
          pendingKind ? ADAPTER_LABELS[pendingKind] : ""
        } clears its command, model, environment and the other settings of ${ADAPTER_LABELS[adapter]}. Nothing changes until you save.`}
        confirmLabel="Change adapter"
        cancelLabel="Keep current"
        confirmVariant="primary"
        onConfirm={confirmKind}
      />
    </form>
  );
}
