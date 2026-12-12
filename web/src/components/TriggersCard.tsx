import { useMemo, useRef, useState } from "react";
import { Link } from "react-router";
import { ChevronDown, ChevronRight, Plus, Trash2 } from "lucide-react";
import {
  useAgents,
  useKnownAgents,
  useComposioStatus,
  useCreateTrigger,
  useDeleteTrigger,
  useTasks,
  useTriggerEvents,
  useTriggers,
  useTriggerTypes,
  useUpdateTrigger,
} from "../api/hooks";
import type {
  Agent,
  CompanyId,
  Connector,
  Trigger,
  TriggerResume,
  TriggerRule,
} from "../api/types";
import { formatErrorMessage } from "../lib/errors";
import { formatRelativeTime, formatTimestamp } from "../lib/format";
import { COMPOSIO_SETTINGS_PATH, REMOTE_ACCESS_SETTINGS_PATH } from "../lib/settings";
import {
  TRIGGER_DEFAULT_PER_DAY,
  TRIGGER_DEFAULT_PER_HOUR,
  TRIGGER_DEFAULT_RESUME,
  TRIGGER_MAX_PER_DAY,
  buildTriggerConfig,
  configFields,
  defaultConfigValues,
  describeHold,
  describeOutcome,
  describeRule,
  describeToday,
  describeTriggerDefaults,
  parseTriggerCap,
  partitionConfigFields,
  type ConfigField,
} from "../lib/triggers";
import { Button, Card, Field, InlineAlert, Input, LoadingState, Select } from "./ui";

/**
 * A Composio app's Triggers (`plan/11` §6, API level 12): the list, Add, Pause, Remove, and
 * each trigger's events. Every limit is the engine's; this screen only shows and asks.
 */
export function TriggersCard({
  companyId,
  connector,
}: {
  companyId: CompanyId;
  connector: Connector;
}) {
  const status = useComposioStatus().data?.triggers;
  const triggersQuery = useTriggers(companyId);
  const agents = useAgents(companyId).data ?? [];
  // Names of past and present agents: an archived one, or "Bo, deleted".
  const known = useKnownAgents(companyId).data ?? agents;
  const tasks = useTasks(companyId).data;
  const [adding, setAdding] = useState(false);

  const triggers = (triggersQuery.data ?? []).filter((t) => t.connector_id === connector.id);
  const taskNumber = useMemo(() => {
    const numbers = new Map((tasks ?? []).map((t) => [t.id, t.number]));
    return (id: string) => numbers.get(id);
  }, [tasks]);
  const nameOf = (id: string | undefined) => known.find((a) => a.id === id)?.name ?? null;
  const on = status?.on ?? false;

  return (
    <Card className="space-y-3 p-4" data-testid="triggers-card">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-sm font-semibold text-[var(--text)]">Triggers</h2>
        {on && !adding ? (
          <Button size="sm" variant="secondary" onClick={() => setAdding(true)}>
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            Add trigger
          </Button>
        ) : null}
      </div>
      <p className="text-xs leading-relaxed text-[var(--text-secondary)]">
        Start an agent task or record events automatically when something happens in {connector.name}.
      </p>
      {status && !on ? (
        <p className="text-xs text-[var(--text-secondary)]" data-testid="triggers-off">
          Triggers are off.{" "}
          {status.linked ? (
            <Link to={COMPOSIO_SETTINGS_PATH} className="underline">
              Turn them on in Settings → Composio.
            </Link>
          ) : (
            <>
              They need this computer linked to zerohead Connect, which receives events while it
              sleeps.{" "}
              <Link to={REMOTE_ACCESS_SETTINGS_PATH} className="underline">
                Link it in Settings → Remote access
              </Link>{" "}
              first.
            </>
          )}
        </p>
      ) : null}
      {adding ? (
        <AddTrigger
          companyId={companyId}
          connector={connector}
          agents={agents}
          onDone={() => setAdding(false)}
        />
      ) : null}
      {triggersQuery.isLoading ? (
        <LoadingState label="Loading triggers…" />
      ) : triggersQuery.isError ? (
        <InlineAlert>{formatErrorMessage(triggersQuery.error, "Could not load the triggers.")}</InlineAlert>
      ) : triggers.length === 0 ? (
        <p className="text-xs text-[var(--text-muted)]">No triggers yet.</p>
      ) : (
        <ul aria-label="Triggers of this app" className="space-y-2.5">
          {triggers.map((trigger) => (
            <TriggerRow
              key={trigger.id}
              companyId={companyId}
              trigger={trigger}
              agentName={nameOf(trigger.agent_id)}
              taskNumber={taskNumber}
            />
          ))}
        </ul>
      )}
    </Card>
  );
}

function TriggerRow({
  companyId,
  trigger,
  agentName,
  taskNumber,
}: {
  companyId: CompanyId;
  trigger: Trigger;
  agentName: string | null;
  taskNumber: (id: string) => number | undefined;
}) {
  const update = useUpdateTrigger();
  const remove = useDeleteTrigger();
  const [showEvents, setShowEvents] = useState(false);
  const [confirming, setConfirming] = useState(false);
  // The hold this row last asked to release: its button stays gone, so a second press finds nothing.
  const [released, setReleased] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const lock = useRef(false);
  const busy = update.isPending || remove.isPending;
  const hold = describeHold(trigger);

  async function send(run: () => Promise<unknown>, fallback: string) {
    if (lock.current) return;
    lock.current = true;
    setError(null);
    try {
      await run();
    } catch (err) {
      setError(formatErrorMessage(err, fallback));
    } finally {
      lock.current = false;
    }
  }

  const ids = { company_id: companyId, trigger_id: trigger.id };
  return (
    <li
      className="space-y-2 rounded-xl border border-[var(--border)] px-3 py-2.5"
      data-testid="trigger-row"
    >
      <div className="flex flex-wrap items-baseline justify-between gap-2">
        <span className="text-sm font-medium text-[var(--text)]">{trigger.name}</span>
      </div>
      <p className="text-xs text-[var(--text-secondary)]">
        {describeRule(trigger, agentName)}
        {trigger.rule === "create_task" ? ` · ${describeToday(trigger)}` : ""}
        {" · "}
        {trigger.paused
          ? "Paused"
          : trigger.last_event_at
            ? `Last event ${formatRelativeTime(trigger.last_event_at)}`
            : "No event yet"}
      </p>
      {hold ? (
        <p className="text-xs text-[var(--warning)]" data-testid="trigger-hold">
          {hold}
        </p>
      ) : null}
      {error ? <InlineAlert>{error}</InlineAlert> : null}
      <div className="flex flex-wrap gap-2">
        {hold && released !== trigger.held?.since ? (
          <Button
            size="sm"
            variant="primary"
            disabled={busy}
            onClick={() => {
              if (lock.current) return;
              const since = trigger.held?.since ?? null;
              setReleased(since);
              void send(
                () =>
                  update.mutateAsync({ ...ids, release: true }).catch((err: unknown) => {
                    setReleased(null);
                    throw err;
                  }),
                "Could not let the trigger create tasks again.",
              );
            }}
          >
            Let it create tasks again
          </Button>
        ) : null}
        <Button
          size="sm"
          variant="secondary"
          disabled={busy}
          onClick={() =>
            void send(
              () => update.mutateAsync({ ...ids, paused: !trigger.paused }),
              trigger.paused ? "Could not resume the trigger." : "Could not pause the trigger.",
            )
          }
        >
          {trigger.paused ? "Resume" : "Pause"}
        </Button>
        <Button size="sm" variant="ghost" onClick={() => setShowEvents((v) => !v)}>
          {showEvents ? "Hide events" : "Events"}
        </Button>
        {!confirming ? (
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => setConfirming(true)}>
            <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
            Remove
          </Button>
        ) : null}
      </div>
      {confirming ? (
        <div
          role="group"
          aria-label="Confirm removing the trigger"
          className="space-y-2.5 rounded-lg border border-[var(--border-strong)] bg-[var(--surface-subtle)] p-3"
        >
          <p className="text-sm text-[var(--text)]">
            Remove {trigger.name}? Composio stops sending its events. The tasks it made stay.
          </p>
          <div className="grid grid-cols-2 gap-2">
            <Button variant="ghost" disabled={busy} onClick={() => setConfirming(false)}>
              Keep it
            </Button>
            <Button
              variant="danger"
              disabled={busy}
              onClick={() =>
                void send(() => remove.mutateAsync(ids), "Could not remove the trigger.")
              }
            >
              {remove.isPending ? "Removing…" : "Remove it"}
            </Button>
          </div>
        </div>
      ) : null}
      {showEvents ? (
        <TriggerEvents companyId={companyId} triggerId={trigger.id} taskNumber={taskNumber} />
      ) : null}
    </li>
  );
}

function TriggerEvents({
  companyId,
  triggerId,
  taskNumber,
}: {
  companyId: CompanyId;
  triggerId: string;
  taskNumber: (id: string) => number | undefined;
}) {
  const events = useTriggerEvents(companyId, triggerId);
  const [open, setOpen] = useState<string | null>(null);
  if (events.isLoading) return <LoadingState label="Loading events…" />;
  if (events.isError) {
    return <InlineAlert>{formatErrorMessage(events.error, "Could not load the events.")}</InlineAlert>;
  }
  const list = events.data ?? [];
  if (list.length === 0) return <p className="text-xs text-[var(--text-muted)]">No events yet.</p>;
  return (
    <ul aria-label="Events of this trigger" className="divide-y divide-[var(--border)]">
      {list.map((event) => (
        <li key={event.id} className="space-y-1 py-2" data-testid="trigger-event">
          <div className="flex flex-wrap items-baseline justify-between gap-2 text-xs">
            <span className="text-[var(--text)] break-words">{event.summary}</span>
            <span className="tabular-nums text-[var(--text-muted)]">
              {formatTimestamp(event.received_at)}
            </span>
          </div>
          <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
            <span className="text-[var(--text-secondary)]" data-testid="trigger-outcome">
              {describeOutcome(event, taskNumber)}
            </span>
            <button
              type="button"
              className="min-h-11 text-[var(--text-muted)] underline sm:min-h-0"
              onClick={() => setOpen(open === event.id ? null : event.id)}
            >
              {open === event.id ? "Hide the event" : "Show the event"}
            </button>
          </div>
          {open === event.id ? (
            <pre className="max-h-64 overflow-auto rounded-lg bg-[var(--surface-subtle)] p-2 font-mono text-xs break-all whitespace-pre-wrap text-[var(--text-secondary)]">
              {JSON.stringify(event.payload, null, 2)}
            </pre>
          ) : null}
        </li>
      ))}
    </ul>
  );
}

function TriggerConfigField({
  field,
  value,
  onChange,
}: {
  field: ConfigField;
  value: string;
  onChange: (next: string) => void;
}) {
  return (
    <Field
      label={field.required ? field.label : `${field.label} (optional)`}
      htmlFor={`trigger-config-${field.name}`}
      hint={
        field.kind === "list"
          ? `${field.description} Separate items with commas.`.trim()
          : field.description
      }
    >
      {field.kind === "boolean" ? (
        <Select
          id={`trigger-config-${field.name}`}
          value={value}
          onChange={(e) => onChange(e.target.value)}
        >
          <option value="">Not set</option>
          <option value="true">Yes</option>
          <option value="false">No</option>
        </Select>
      ) : (
        <Input
          id={`trigger-config-${field.name}`}
          inputMode={field.kind === "number" ? "decimal" : undefined}
          value={value}
          onChange={(e) => onChange(e.target.value)}
        />
      )}
    </Field>
  );
}

function AddTrigger({
  companyId,
  connector,
  agents,
  onDone,
}: {
  companyId: CompanyId;
  connector: Connector;
  agents: Agent[];
  onDone: () => void;
}) {
  const typesQuery = useTriggerTypes(companyId, connector.id, true);
  const create = useCreateTrigger();
  const [slugChoice, setSlugChoice] = useState("");
  const [typeFilter, setTypeFilter] = useState("");
  const [customValues, setCustomValues] = useState<Record<string, string>>({});
  const [ruleChoice, setRuleChoice] = useState<TriggerRule | null>(null);
  const [agentChoice, setAgentChoice] = useState<string | null>(null);
  const [template, setTemplate] = useState("");
  const [perHour, setPerHour] = useState(String(TRIGGER_DEFAULT_PER_HOUR));
  const [perDay, setPerDay] = useState(String(TRIGGER_DEFAULT_PER_DAY));
  const [resume, setResume] = useState<TriggerResume>(TRIGGER_DEFAULT_RESUME);
  const [showMore, setShowMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const lock = useRef(false);

  const types = useMemo(() => typesQuery.data ?? [], [typesQuery.data]);
  const slug = slugChoice || (types.length === 1 ? types[0]!.slug : "");
  const type = types.find((t) => t.slug === slug);
  const fields = useMemo(() => (type ? configFields(type.config) : []), [type]);
  const { essential, optional } = useMemo(() => partitionConfigFields(fields), [fields]);
  const values = useMemo(
    () => ({ ...defaultConfigValues(fields), ...customValues }),
    [fields, customValues],
  );

  const matchingTypes = useMemo(() => {
    const q = typeFilter.trim().toLowerCase();
    if (!q) return types;
    return types.filter(
      (t) =>
        t.name.toLowerCase().includes(q) ||
        t.description.toLowerCase().includes(q),
    );
  }, [types, typeFilter]);
  const filteredTypes = useMemo(() => {
    if (!typeFilter.trim() || !type || matchingTypes.some((t) => t.slug === type.slug)) {
      return matchingTypes;
    }
    return [type, ...matchingTypes];
  }, [matchingTypes, typeFilter, type]);

  // Default to starting an agent task when at least one active agent exists; clamp to record if none.
  const rule: TriggerRule =
    agents.length === 0 ? "record" : (ruleChoice ?? "create_task");
  const effectiveAgentId = (() => {
    if (agentChoice !== null) {
      return agents.some((a) => a.id === agentChoice) ? agentChoice : "";
    }
    return agents.length === 1 ? agents[0]!.id : "";
  })();

  const hasMoreOptions = rule === "create_task" || optional.length > 0;
  const defaultsSummary = useMemo(
    () =>
      describeTriggerDefaults({
        rule,
        template,
        perHour,
        perDay,
        resume,
        optionalFields: optional,
        values,
      }),
    [rule, template, perHour, perDay, resume, optional, values],
  );

  function pick(next: string) {
    setSlugChoice(next);
    setCustomValues({});
    setError(null);
  }

  function setFieldValue(name: string, next: string) {
    setCustomValues((prev) => ({ ...prev, [name]: next }));
  }

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (lock.current || !type) return;
    const { config, missing } = buildTriggerConfig(fields, values);
    if (missing.length > 0) {
      const missingInOptional = optional.some((f) => missing.includes(f.label));
      if (missingInOptional) setShowMore(true);
      setError(`Fill in: ${missing.join(", ")}.`);
      return;
    }

    let extra: {
      agent_id?: string;
      template?: string;
      per_hour?: number;
      per_day?: number;
      resume?: TriggerResume;
    } = {};

    if (rule === "create_task") {
      if (!effectiveAgentId) {
        setError("Choose the agent its tasks go to.");
        return;
      }
      const hour = parseTriggerCap(perHour);
      const day = parseTriggerCap(perDay);
      if (hour === null || day === null) {
        setShowMore(true);
        setError(`Enter whole numbers from 0 to ${TRIGGER_MAX_PER_DAY} for the task caps.`);
        return;
      }
      extra = {
        agent_id: effectiveAgentId,
        ...(template.trim() ? { template: template.trim() } : {}),
        per_hour: hour,
        per_day: day,
        resume,
      };
    }

    lock.current = true;
    setError(null);
    try {
      await create.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        slug: type.slug,
        config,
        rule,
        ...extra,
      });
      onDone();
    } catch (err) {
      setError(formatErrorMessage(err, "Could not add the trigger."));
    } finally {
      lock.current = false;
    }
  }

  return (
    <form
      onSubmit={(event) => void submit(event)}
      aria-label="Add a trigger"
      className="space-y-3 rounded-lg border border-[var(--border-strong)] bg-[var(--surface-subtle)] p-3"
    >
      {typesQuery.isLoading ? <LoadingState label="Loading trigger types…" /> : null}
      {typesQuery.isError ? (
        <InlineAlert>{formatErrorMessage(typesQuery.error, "Could not load the trigger types.")}</InlineAlert>
      ) : null}
      {types.length > 8 ? (
        <div className="space-y-1">
          <Input
            aria-label="Filter triggers"
            placeholder="Filter triggers…"
            value={typeFilter}
            onKeyDown={(e) => {
              if (e.key === "Enter") e.preventDefault();
            }}
            onChange={(e) => setTypeFilter(e.target.value)}
          />
          {typeFilter.trim() && matchingTypes.length === 0 ? (
            <p className="text-xs text-[var(--text-muted)]">No matching triggers.</p>
          ) : null}
        </div>
      ) : null}
      <Field label="Trigger" htmlFor="trigger-type">
        <Select id="trigger-type" value={slug} onChange={(e) => pick(e.target.value)}>
          {types.length !== 1 ? <option value="">Choose…</option> : null}
          {filteredTypes.map((t) => (
            <option key={t.slug} value={t.slug}>
              {t.name}
            </option>
          ))}
        </Select>
      </Field>
      {type?.description ? (
        <p className="text-xs text-[var(--text-muted)]">{type.description}</p>
      ) : null}

      {essential.map((f) => (
        <TriggerConfigField
          key={f.name}
          field={f}
          value={values[f.name] ?? ""}
          onChange={(next) => setFieldValue(f.name, next)}
        />
      ))}

      <div className={rule === "create_task" ? "grid grid-cols-1 gap-3 sm:grid-cols-2" : undefined}>
        <Field label="When an event comes" htmlFor="trigger-rule">
          <Select
            id="trigger-rule"
            value={rule}
            onChange={(e) => setRuleChoice(e.target.value as TriggerRule)}
          >
            <option value="create_task" disabled={agents.length === 0}>
              Create a task
            </option>
            <option value="record">Record it</option>
          </Select>
        </Field>
        {rule === "create_task" ? (
          <Field label="Agent" htmlFor="trigger-agent">
            <Select
              id="trigger-agent"
              value={effectiveAgentId}
              onChange={(e) => setAgentChoice(e.target.value)}
            >
              <option value="">Choose…</option>
              {agents.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name}
                </option>
              ))}
            </Select>
          </Field>
        ) : null}
      </div>

      {hasMoreOptions ? (
        <div className="space-y-3 border-t border-[var(--border)] pt-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            {!showMore && defaultsSummary ? (
              <p className="text-xs text-[var(--text-muted)]" data-testid="trigger-defaults-summary">
                {defaultsSummary}
              </p>
            ) : (
              <span />
            )}
            <button
              type="button"
              aria-expanded={showMore}
              className="inline-flex min-h-11 items-center gap-1 text-xs font-medium text-[var(--accent-text)] hover:underline sm:min-h-0"
              onClick={() => setShowMore((v) => !v)}
            >
              {showMore ? (
                <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
              ) : (
                <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
              )}
              {showMore ? "Hide options" : "More options"}
            </button>
          </div>
          {showMore ? (
            <div className="space-y-3">
              {optional.map((f) => (
                <TriggerConfigField
                  key={f.name}
                  field={f}
                  value={values[f.name] ?? ""}
                  onChange={(next) => setFieldValue(f.name, next)}
                />
              ))}
              {rule === "create_task" ? (
                <>
                  <Field
                    label="Task title (optional)"
                    htmlFor="trigger-template"
                    hint="Use {field} for a field of the event, such as `New email from {sender}`."
                  >
                    <Input
                      id="trigger-template"
                      value={template}
                      maxLength={200}
                      onChange={(e) => setTemplate(e.target.value)}
                    />
                  </Field>
                  <div className="grid grid-cols-2 gap-2">
                    <Field label="Tasks an hour, at most" htmlFor="trigger-per-hour">
                      <Input
                        id="trigger-per-hour"
                        type="number"
                        min={0}
                        max={TRIGGER_MAX_PER_DAY}
                        value={perHour}
                        onChange={(e) => setPerHour(e.target.value)}
                      />
                    </Field>
                    <Field
                      label="Tasks a day, at most"
                      htmlFor="trigger-per-day"
                      hint={`${TRIGGER_MAX_PER_DAY} at most.`}
                    >
                      <Input
                        id="trigger-per-day"
                        type="number"
                        min={0}
                        max={TRIGGER_MAX_PER_DAY}
                        value={perDay}
                        onChange={(e) => setPerDay(e.target.value)}
                      />
                    </Field>
                  </div>
                  <Field label="At a cap" htmlFor="trigger-resume">
                    <Select
                      id="trigger-resume"
                      value={resume}
                      onChange={(e) => setResume(e.target.value as TriggerResume)}
                    >
                      <option value="owner">Wait for me</option>
                      <option value="auto">Start again when the hour or day turns</option>
                    </Select>
                  </Field>
                  <p className="text-xs leading-relaxed text-[var(--text-muted)]">
                    One task at a time: while a task is open, later events are added to it without
                    starting another run.
                  </p>
                </>
              ) : null}
            </div>
          ) : null}
        </div>
      ) : null}

      {error ? <InlineAlert>{error}</InlineAlert> : null}
      <div className="grid grid-cols-2 gap-2">
        <Button variant="ghost" disabled={create.isPending} onClick={onDone}>
          Cancel
        </Button>
        <Button type="submit" variant="primary" disabled={create.isPending || !type}>
          {create.isPending ? "Adding…" : "Add trigger"}
        </Button>
      </div>
    </form>
  );
}
