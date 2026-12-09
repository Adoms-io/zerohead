import { useState } from "react";
import { Link, useNavigate } from "react-router";
import { useAgents, useCreateRoutine, useKnownAgents, useRoutines } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasRoutines } from "../api/serverInfo";
import type { Agent, Routine } from "../api/types";
import { NewRoutineSheet } from "../components/routines/NewRoutineSheet";
import { ErrorState, OfflineState } from "../components/ui";
import { routineLine } from "../lib/routines";
import { agentDisplayName } from "../lib/team";

/** The name a routine's line gives its agent: "Bo, deleted" for one that is gone. */
export function agentNameOf(known: Agent[] | undefined, id: string): string {
  const agent = known?.find((a) => a.id === id);
  return agent ? agentDisplayName(agent) : "an agent";
}

/** The routines' sentence: "3 routines, 1 paused." */
function routinesSentence(routines: Routine[]): string {
  if (routines.length === 0) return "No routines yet.";
  const paused = routines.filter((r) => r.paused).length;
  const n = routines.length;
  return `${n} ${n === 1 ? "routine" : "routines"}${paused ? `, ${paused} paused` : ""}.`;
}

/**
 * More → Routines (`plan/20`): each routine in words, with New routine. A routine makes one task
 * for one agent when it is due; nothing here starts a run.
 */
export function RoutinesPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const routines = useRoutines(activeCompanyId);
  const agents = useAgents(activeCompanyId);
  const known = useKnownAgents(activeCompanyId);
  const create = useCreateRoutine();
  const navigate = useNavigate();
  const [creating, setCreating] = useState(false);
  const now = Date.now();

  if (!activeCompanyId) return null;
  if (connection.server && !hasRoutines(connection.server)) return <NoRoutinesHere />;
  const list = routines.data ?? null;
  const offline = list === null && connection.state !== "connected";

  return (
    <div className="home routines-page">
      <div className="home-body">
        <div className="col">
          <header className="top">
            <div className="top-text">
              <h1 className="say">{list ? routinesSentence(list) : "Routines"}</h1>
              <p className="sub">
                A routine gives an agent the same task on a schedule: one at a time, never more than one an
                hour.
              </p>
            </div>
            <div className="top-acts">
              <button type="button" className="btn btn-main" onClick={() => setCreating(true)}>
                New routine
              </button>
            </div>
          </header>

          {offline ? (
            <OfflineState resource="routines" onReconnect={reconnectNow} />
          ) : routines.isError ? (
            <ErrorState message="Could not load your routines." onRetry={() => void routines.refetch()} />
          ) : list === null ? (
            <p className="home-note">Loading your routines.</p>
          ) : list.length === 0 ? (
            <p className="home-note">
              Nothing runs on a schedule yet. New routine makes one, such as a morning check every weekday.
            </p>
          ) : (
            <ul className="task-list" aria-label="Routines">
              {list.map((routine) => (
                <li key={routine.id}>
                  <Link to={`/routines/${routine.id}`} className="task-row">
                    <span className="task-main">
                      <span className="task-title">{routine.title}</span>
                      <span className="task-sub">
                        {routineLine(routine, agentNameOf(known.data, routine.agent_id), now)}
                      </span>
                    </span>
                    <span className="task-state">{routine.last_note ?? ""}</span>
                  </Link>
                </li>
              ))}
            </ul>
          )}
        </div>
      </div>

      <NewRoutineSheet
        open={creating}
        onOpenChange={setCreating}
        companyId={activeCompanyId}
        agents={agents.data ?? []}
        onCreate={(params) => create.mutateAsync(params)}
        onCreated={(routine) => {
          setCreating(false);
          void navigate(`/routines/${routine.id}`);
        }}
      />
    </div>
  );
}

/** A computer older than routines (`ROUTINES_API_LEVEL`): said once, and nothing is asked of it. */
export function NoRoutinesHere() {
  return (
    <div className="home">
      <div className="home-body">
        <div className="col">
          <h1 className="say">Routines</h1>
          <p className="sub">This computer runs a zerohead without routines. Update it to use them.</p>
        </div>
      </div>
    </div>
  );
}
