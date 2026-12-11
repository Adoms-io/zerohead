import { useRef, useState, type FormEvent } from "react";
import { useApi } from "../../api/provider";
import { hasInbox } from "../../api/serverInfo";
import type { Agent, AgentId, CompanyId, Routine, RoutineNotify, RoutinesCreateParams } from "../../api/types";
import { formatErrorMessage } from "../../lib/errors";
import {
  NEW_SCHEDULE,
  ROUTINE_NOTIFY_OPTIONS,
  browserZone,
  knownZones,
  scheduleOf,
  scheduleProblem,
} from "../../lib/routines";
import { Sheet } from "../Sheet";
import { Pick } from "../agent/AgentLines";
import { InlineAlert } from "../ui";
import { ScheduleField } from "./ScheduleField";

/**
 * New routine: its title, what to do, the agent, when, and the zone (the browser's to start
 * with). Create sends one `routines.create` per press and makes nothing due until its time.
 */
export function NewRoutineSheet({
  open,
  onOpenChange,
  companyId,
  agents,
  agentId,
  onCreate,
  onCreated,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  companyId: CompanyId;
  agents: Agent[];
  /** The agent chosen at first (from an agent's page). */
  agentId?: AgentId;
  onCreate: (params: RoutinesCreateParams) => Promise<{ routine: Routine }>;
  onCreated: (routine: Routine) => void;
}) {
  return (
    <Sheet open={open} onOpenChange={onOpenChange} title="New routine">
      {open ? (
        <NewRoutineForm
          companyId={companyId}
          agents={agents}
          agentId={agentId}
          onCreate={onCreate}
          onCreated={onCreated}
          onCancel={() => onOpenChange(false)}
        />
      ) : null}
    </Sheet>
  );
}

function NewRoutineForm({
  companyId,
  agents,
  agentId,
  onCreate,
  onCreated,
  onCancel,
}: {
  companyId: CompanyId;
  agents: Agent[];
  agentId?: AgentId;
  onCreate: (params: RoutinesCreateParams) => Promise<{ routine: Routine }>;
  onCreated: (routine: Routine) => void;
  onCancel: () => void;
}) {
  const { connection } = useApi();
  const inboxOn = hasInbox(connection.server);
  const [title, setTitle] = useState("");
  const [instructions, setInstructions] = useState("");
  const [agent, setAgent] = useState<string>(agentId ?? agents[0]?.id ?? "");
  const [schedule, setSchedule] = useState(NEW_SCHEDULE);
  const [zone, setZone] = useState(browserZone);
  const [notify, setNotify] = useState<RoutineNotify>("each_time");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const sending = useRef(false);
  const zones = knownZones();

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (sending.current) return;
    const problem = !title.trim()
      ? "Give the routine a title."
      : !agent
        ? "Choose the agent it gives the task to."
        : scheduleProblem(schedule) ?? (zone.trim() ? null : "Choose a time zone.");
    if (problem) {
      setError(problem);
      return;
    }
    sending.current = true;
    setBusy(true);
    setError(null);
    try {
      const { routine } = await onCreate({
        company_id: companyId,
        title: title.trim(),
        instructions,
        agent_id: agent,
        schedule: scheduleOf(schedule),
        time_zone: zone.trim(),
        ...(inboxOn ? { notify } : {}),
      });
      onCreated(routine);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not make the routine."));
    } finally {
      sending.current = false;
      setBusy(false);
    }
  }

  return (
    <form className="routine-form" onSubmit={(e) => void submit(e)}>
      <label className="routine-field">
        <span className="routine-label">Title</span>
        <input
          className="line-input"
          autoComplete="off"
          placeholder="Morning inbox check"
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          disabled={busy}
          autoFocus
        />
        <span className="routine-hint">Each task is called this, with its date.</span>
      </label>
      <label className="routine-field">
        <span className="routine-label">What to do</span>
        <textarea
          className="line-input line-long routine-long"
          rows={5}
          placeholder="Read new support email, answer what you can, and list the rest for me."
          value={instructions}
          onChange={(e) => setInstructions(e.target.value)}
          disabled={busy}
        />
        <span className="routine-hint">The description of each task it makes.</span>
      </label>
      <label className="routine-field">
        <span className="routine-label">Agent</span>
        {agents.length === 0 ? (
          <span className="routine-hint">Make an agent first: a routine gives its tasks to one.</span>
        ) : (
          <Pick value={agent} onChange={(e) => setAgent(e.target.value)} disabled={busy}>
            {agents.map((a) => (
              <option key={a.id} value={a.id}>
                {a.name}
              </option>
            ))}
          </Pick>
        )}
      </label>
      <div className="routine-field">
        <label className="routine-label" htmlFor="routine-new-when">
          When
        </label>
        <ScheduleField id="routine-new-when" draft={schedule} set={setSchedule} busy={busy} />
      </div>
      <label className="routine-field">
        <span className="routine-label">Time zone</span>
        <input
          className="line-input"
          list="routine-zones"
          autoComplete="off"
          value={zone}
          onChange={(e) => setZone(e.target.value)}
          disabled={busy}
        />
        <datalist id="routine-zones">
          {zones.map((z) => (
            <option key={z} value={z} />
          ))}
        </datalist>
        <span className="routine-hint">Its times are in this zone, summer time included.</span>
      </label>
      {inboxOn ? (
        <label className="routine-field">
          <span className="routine-label">Tell me</span>
          <Pick
            value={notify}
            onChange={(e) => setNotify(e.target.value as RoutineNotify)}
            disabled={busy}
          >
            {ROUTINE_NOTIFY_OPTIONS.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {opt.label}
              </option>
            ))}
          </Pick>
          <span className="routine-hint">
            {ROUTINE_NOTIFY_OPTIONS.find((opt) => opt.value === notify)?.hint}
          </span>
        </label>
      ) : null}
      {error ? <InlineAlert tone="error">{error}</InlineAlert> : null}
      <p className="routine-hint">
        It makes one task when it is due, never a second while the last one is open, and never more
        than one an hour.
      </p>
      <div className="routine-acts">
        <button type="button" className="btn btn-plain" onClick={onCancel} disabled={busy}>
          Cancel
        </button>
        <button type="submit" className="btn btn-main" disabled={busy || agents.length === 0}>
          Create
        </button>
      </div>
    </form>
  );
}
