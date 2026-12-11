import { useRef, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import {
  useAgents,
  useDeleteRoutine,
  useKnownAgents,
  usePauseRoutine,
  useResumeRoutine,
  useRoutines,
  useRunRoutineNow,
  useTasks,
  useUpdateRoutine,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasInbox, hasRoutines } from "../api/serverInfo";
import type { RoutineNotify, RoutinesUpdateParams } from "../api/types";
import { ConfirmSheet } from "../components/ConfirmSheet";
import { Line, Pick, useLineEditor } from "../components/agent/AgentLines";
import { ScheduleField } from "../components/routines/ScheduleField";
import { ErrorState, InlineAlert, OfflineState } from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { TASK_STATUS_LABELS } from "../lib/format";
import {
  ROUTINE_NOTIFY_OPTIONS,
  draftOf,
  dueWords,
  knownZones,
  nextWords,
  notifyWords,
  scheduleOf,
  scheduleProblem,
  scheduleWords,
  type ScheduleDraft,
} from "../lib/routines";
import { NoRoutinesHere, agentNameOf } from "./RoutinesPage";

const sameDraft = (a: ScheduleDraft, b: ScheduleDraft) => JSON.stringify(scheduleOf(a)) === JSON.stringify(scheduleOf(b));

/**
 * One routine (`plan/20`): its lines, each changed in place like an agent's, Pause or Resume, Run
 * now and Delete (both asked first), and the tasks it made. Run now makes one task under the same
 * rules as a due time, once per press.
 */
export function RoutineDetailPage() {
  const { routineId } = useParams<{ routineId: string }>();
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const routines = useRoutines(activeCompanyId);
  const agents = useAgents(activeCompanyId);
  const known = useKnownAgents(activeCompanyId);
  // Only a computer that keeps routines knows `routine_id`; an older one would list every task.
  const tasks = useTasks(hasRoutines(connection.server) && routineId ? activeCompanyId : null, {
    routine_id: routineId,
  });
  const update = useUpdateRoutine();
  const pause = usePauseRoutine();
  const resume = useResumeRoutine();
  const runNow = useRunRoutineNow();
  const remove = useDeleteRoutine();
  const navigate = useNavigate();
  const editor = useLineEditor(false);
  const [asking, setAsking] = useState<"run" | "delete" | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Pause and Resume are sent once per press.
  const switching = useRef(false);

  const routine = routines.data?.find((r) => r.id === routineId);
  const crumb = (
    <p className="crumb">
      <Link to="/routines">Routines</Link> / {routine?.title ?? "…"}
    </p>
  );

  if (connection.server && !hasRoutines(connection.server)) return <NoRoutinesHere />;
  if (!routine || !activeCompanyId) {
    const offline = routines.data === undefined && connection.state !== "connected";
    return (
      <div className="home">
        <div className="home-body">
          <div className="col">
            {crumb}
            <h1 className="say">
              {routines.data && !routine ? "This routine is gone." : "One moment."}
            </h1>
            {offline ? (
              <OfflineState resource="this routine" onReconnect={reconnectNow} />
            ) : routines.isError ? (
              <ErrorState message="Could not load this routine." onRetry={() => void routines.refetch()} />
            ) : routines.data ? (
              <p className="sub">
                It was deleted. Its tasks stay in <Link to="/tasks">Tasks</Link>.
              </p>
            ) : (
              <p className="sub">Loading this routine.</p>
            )}
          </div>
        </div>
      </div>
    );
  }

  const companyId = activeCompanyId;
  const agentName = agentNameOf(known.data, routine.agent_id);
  const now = Date.now();
  const save = (patch: Omit<RoutinesUpdateParams, "company_id" | "routine_id">) =>
    update.mutateAsync({ company_id: companyId, routine_id: routine.id, ...patch });
  const zones = knownZones();
  const made = tasks.data ?? [];

  async function toggle() {
    if (switching.current || !routine) return;
    switching.current = true;
    setError(null);
    setNotice(null);
    try {
      const params = { company_id: companyId, routine_id: routine.id };
      if (routine.paused) await resume.mutateAsync(params);
      else await pause.mutateAsync(params);
    } catch (err) {
      setError(formatErrorMessage(err, routine.paused ? "Could not resume it." : "Could not pause it."));
    } finally {
      switching.current = false;
    }
  }

  return (
    <div className="home routine-page">
      <div className="home-body">
        <div className="col">
          <header className="top">
            <div className="top-text">
              {crumb}
              <h1 className="say say-name">{routine.title}</h1>
              <p className="meta-row">
                <span>{scheduleWords(routine.schedule)}</span>
                <span>{agentName}</span>
                <span>{nextWords(routine, now)}</span>
              </p>
            </div>
            <div className="top-acts">
              <button type="button" className="btn" onClick={() => setAsking("run")}>
                Run now
              </button>
              <button
                type="button"
                className="btn btn-plain"
                disabled={pause.isPending || resume.isPending}
                onClick={() => void toggle()}
              >
                {routine.paused ? "Resume" : "Pause"}
              </button>
              <button type="button" className="btn btn-plain" onClick={() => setAsking("delete")}>
                Delete
              </button>
            </div>
          </header>

          {routine.last_note ? (
            <p className="home-note" role="status" data-testid="routine-last">
              {routine.last_note}
              {routine.last_at ? ` ${dueWords(routine.last_at, routine.time_zone, now)}.` : ""}
            </p>
          ) : null}
          {notice ? (
            <InlineAlert tone="success" className="mt-4">
              {notice}
            </InlineAlert>
          ) : null}
          {error ? <InlineAlert className="mt-4">{error}</InlineAlert> : null}

          <section data-testid="routine-instructions">
            <h2 className="label">What to do</h2>
            <div className="prose-box">
              <Line<string>
                editor={editor}
                readOnly={false}
                id="instructions"
                label="What to do"
                prose
                long
                shown={
                  routine.instructions ? (
                    <span className="line-text">{routine.instructions}</span>
                  ) : (
                    <span className="line-quiet">Nothing written. Each task has only its title.</span>
                  )
                }
                saved={routine.instructions}
                field={({ draft, set, id, busy }) => (
                  <textarea
                    id={id}
                    className="line-input line-long"
                    rows={6}
                    value={draft}
                    onChange={(e) => set(e.target.value)}
                    disabled={busy}
                  />
                )}
                hint={() => "The description of each task it makes."}
                save={(value) => save({ instructions: value })}
              />
            </div>
          </section>

          <section aria-labelledby="routine-settings-title">
            <h2 className="label" id="routine-settings-title">
              Settings
            </h2>
            <p className="lines-how">Press a line to change it.</p>
            <ul className="lines" data-testid="routine-lines">
              <Line<string>
                editor={editor}
                readOnly={false}
                id="title"
                label="Title"
                shown={routine.title}
                saved={routine.title}
                clean={(draft) => draft.trim()}
                check={(draft) => (draft.trim() ? null : "Give the routine a title.")}
                field={({ draft, set, id, busy }) => (
                  <input
                    id={id}
                    className="line-input"
                    autoComplete="off"
                    value={draft}
                    onChange={(e) => set(e.target.value)}
                    disabled={busy}
                  />
                )}
                hint={() => "Each task is called this, with its date."}
                save={(value) => save({ title: value })}
              />
              <Line<string>
                editor={editor}
                readOnly={false}
                id="agent"
                label="Agent"
                shown={agentName}
                saved={routine.agent_id}
                field={({ draft, set, id, busy }) => (
                  <Pick id={id} value={draft} onChange={(e) => set(e.target.value)} disabled={busy}>
                    {agents.data?.some((a) => a.id === routine.agent_id) ? null : (
                      <option value={routine.agent_id}>{agentName}</option>
                    )}
                    {(agents.data ?? []).map((a) => (
                      <option key={a.id} value={a.id}>
                        {a.name}
                      </option>
                    ))}
                  </Pick>
                )}
                hint={() => "Who gets each task it makes."}
                save={(value) => save({ agent_id: value })}
              />
              <Line<ScheduleDraft>
                editor={editor}
                readOnly={false}
                id="schedule"
                label="When"
                group
                shown={scheduleWords(routine.schedule)}
                saved={draftOf(routine.schedule)}
                clean={(draft) => (sameDraft(draft, draftOf(routine.schedule)) ? draftOf(routine.schedule) : draft)}
                check={scheduleProblem}
                field={({ draft, set, id, busy }) => (
                  <ScheduleField id={id} draft={draft} set={set} busy={busy} />
                )}
                hint={() => "It is next due at the first such time from now; missed times are not made up."}
                save={(value) => save({ schedule: scheduleOf(value) })}
              />
              <Line<string>
                editor={editor}
                readOnly={false}
                id="zone"
                label="Time zone"
                shown={routine.time_zone}
                saved={routine.time_zone}
                clean={(draft) => draft.trim()}
                check={(draft) => (draft.trim() ? null : "Choose a time zone.")}
                field={({ draft, set, id, busy }) => (
                  <>
                    <input
                      id={id}
                      className="line-input"
                      list="routine-zone-list"
                      autoComplete="off"
                      value={draft}
                      onChange={(e) => set(e.target.value)}
                      disabled={busy}
                    />
                    <datalist id="routine-zone-list">
                      {zones.map((z) => (
                        <option key={z} value={z} />
                      ))}
                    </datalist>
                  </>
                )}
                hint={() => "Its times are in this zone, summer time included."}
                save={(value) => save({ time_zone: value })}
              />
              {hasInbox(connection.server) ? (
                <Line<RoutineNotify>
                  editor={editor}
                  readOnly={false}
                  id="notify"
                  label="Tell me"
                  shown={notifyWords(routine.notify)}
                  saved={routine.notify ?? "each_time"}
                  field={({ draft, set, id, busy }) => (
                    <Pick
                      id={id}
                      value={draft}
                      onChange={(e) => set(e.target.value as RoutineNotify)}
                      disabled={busy}
                    >
                      {ROUTINE_NOTIFY_OPTIONS.map((opt) => (
                        <option key={opt.value} value={opt.value}>
                          {opt.label}
                        </option>
                      ))}
                    </Pick>
                  )}
                  hint={(draft) =>
                    ROUTINE_NOTIFY_OPTIONS.find((opt) => opt.value === draft)?.hint ??
                    "When to send a notification for this routine."
                  }
                  save={(value) => save({ notify: value })}
                />
              ) : null}
            </ul>
          </section>

          <section aria-labelledby="routine-tasks-title">
            <h2 className="label" id="routine-tasks-title">
              Tasks it made
            </h2>
            {tasks.isLoading ? (
              <p className="home-note">Loading its tasks.</p>
            ) : made.length === 0 ? (
              <p className="home-note">None yet.</p>
            ) : (
              <ul className="task-list" aria-label="Tasks it made">
                {made.map((task) => (
                  <li key={task.id}>
                    <Link to={`/tasks/${task.id}`} className="task-row">
                      <span className="task-main">
                        <span className="task-title">{task.title}</span>
                        <span className="task-sub">Task {task.number}</span>
                      </span>
                      <span className="task-state">{TASK_STATUS_LABELS[task.status]}</span>
                    </Link>
                  </li>
                ))}
              </ul>
            )}
          </section>
        </div>
      </div>

      <ConfirmSheet
        open={asking === "run"}
        title={`Give ${agentName} this task now?`}
        body={`It makes one task, "${routine.title}", and wakes ${agentName} once. Nothing is made while the last one is still open, or within an hour of it.`}
        action="Make the task"
        onClose={() => setAsking(null)}
        onConfirm={async () => {
          const { task } = await runNow.mutateAsync({ company_id: companyId, routine_id: routine.id });
          setAsking(null);
          setError(null);
          setNotice(`Made task ${task.number} for ${agentName}.`);
        }}
      />
      <ConfirmSheet
        open={asking === "delete"}
        title={`Delete "${routine.title}"?`}
        body="It makes no more tasks. The tasks it made stay."
        action="Delete"
        onClose={() => setAsking(null)}
        onConfirm={async () => {
          await remove.mutateAsync({ company_id: companyId, routine_id: routine.id });
          setAsking(null);
          void navigate("/routines");
        }}
      />
    </div>
  );
}
