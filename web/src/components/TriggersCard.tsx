import { useMemo, useRef, useState } from "react";
import { Link } from "react-router";
import { Plus, Trash2 } from "lucide-react";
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
import {
  buildTriggerConfig,
  configFields,
  describeHold,
  describeOutcome,
  describeRule,
  describeToday,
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
        A trigger takes events from {connector.name}, such as a new email. It records each one, or
        creates one task for an agent and adds later events to that task while it is open.
      </p>
      {status && !on ? (
        <p className="text-xs text-[var(--text-secondary)]" data-testid="triggers-off">
          Triggers are off.{" "}
          {status.linked ? (
            <Link to="/settings" className="underline">
              Turn them on in Settings → Composio.
            </Link>
          ) : (
            <>
              They need this computer linked to zerohead Connect, which receives events while it
              sleeps. Link it in Settings → Remote access first.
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
        <span className="font-mono text-xs break-all text-[var(--text-muted)]">{trigger.slug}</span>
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
  const [slug, setSlug] = useState("");
  const [values, setValues] = useState<Record<string, string>>({});
  const [rule, setRule] = useState<TriggerRule>("record");
  const [agentId, setAgentId] = useState("");
  const [template, setTemplate] = useState("");
  const [perHour, setPerHour] = useState("6");
  const [perDay, setPerDay] = useState("30");
  const [resume, setResume] = useState<TriggerResume>("owner");
  const [error, setError] = useState<string | null>(null);
  const lock = useRef(false);

  const types = typesQuery.data ?? [];
  const type = types.find((t) => t.slug === slug);
  const fields = useMemo(() => (type ? configFields(type.config) : []), [type]);

  function pick(next: string) {
    setSlug(next);
    const chosen = types.find((t) => t.slug === next);
    const initial: Record<string, string> = {};
    for (const f of chosen ? configFields(chosen.config) : []) initial[f.name] = f.initial;
    setValues(initial);
  }

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (lock.current || !type) return;
    const { config, missing } = buildTriggerConfig(fields, values);
    if (missing.length > 0) {
      setError(`Fill in: ${missing.join(", ")}.`);
      return;
    }
    if (rule === "create_task" && !agentId) {
      setError("Choose the agent its tasks go to.");
      return;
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
        ...(rule === "create_task"
          ? {
              agent_id: agentId,
              ...(template.trim() ? { template: template.trim() } : {}),
              per_hour: Number(perHour),
              per_day: Number(perDay),
              resume,
            }
          : {}),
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
      <Field label="Trigger" htmlFor="trigger-type">
        <Select id="trigger-type" value={slug} onChange={(e) => pick(e.target.value)}>
          <option value="">Choose…</option>
          {types.map((t) => (
            <option key={t.slug} value={t.slug}>
              {t.name}
            </option>
          ))}
        </Select>
      </Field>
      {type?.description ? (
        <p className="text-xs text-[var(--text-muted)]">{type.description}</p>
      ) : null}
      {fields.map((f) => (
        <Field
          key={f.name}
          label={f.required ? f.label : `${f.label} (optional)`}
          htmlFor={`trigger-config-${f.name}`}
          hint={f.kind === "list" ? `${f.description} Separate items with commas.`.trim() : f.description}
        >
          {f.kind === "boolean" ? (
            <Select
              id={`trigger-config-${f.name}`}
              value={values[f.name] ?? ""}
              onChange={(e) => setValues({ ...values, [f.name]: e.target.value })}
            >
              <option value="">Not set</option>
              <option value="true">Yes</option>
              <option value="false">No</option>
            </Select>
          ) : (
            <Input
              id={`trigger-config-${f.name}`}
              inputMode={f.kind === "number" ? "decimal" : undefined}
              value={values[f.name] ?? ""}
              onChange={(e) => setValues({ ...values, [f.name]: e.target.value })}
            />
          )}
        </Field>
      ))}
      <Field label="When an event comes" htmlFor="trigger-rule">
        <Select id="trigger-rule" value={rule} onChange={(e) => setRule(e.target.value as TriggerRule)}>
          <option value="record">Record it</option>
          <option value="create_task">Create a task</option>
        </Select>
      </Field>
      {rule === "create_task" ? (
        <>
          <p className="text-xs leading-relaxed text-[var(--text-secondary)]">
            An event then starts a run of the agent you choose. One task at a time: while it is
            open, later events are added to it and wake nobody. The caps below hold the trigger
            when they are reached.
          </p>
          <Field label="Agent" htmlFor="trigger-agent">
            <Select id="trigger-agent" value={agentId} onChange={(e) => setAgentId(e.target.value)}>
              <option value="">Choose…</option>
              {agents.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name}
                </option>
              ))}
            </Select>
          </Field>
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
                max={60}
                value={perHour}
                onChange={(e) => setPerHour(e.target.value)}
              />
            </Field>
            <Field label="Tasks a day, at most" htmlFor="trigger-per-day" hint="60 at most.">
              <Input
                id="trigger-per-day"
                type="number"
                min={0}
                max={60}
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
        </>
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
