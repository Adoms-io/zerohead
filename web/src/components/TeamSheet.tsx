import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import type { Agent, Team, TeamPlace } from "../api/types";
import { formatErrorMessage } from "../lib/errors";
import { agentAboveTeam, teamPath, teamPlaces, teamRowWords } from "../lib/teams";
import { ConfirmSheet } from "./ConfirmSheet";
import { Sheet } from "./Sheet";
import { Field, InlineAlert, Input, Select } from "./ui";

/** A place in the "Sits under" menu: `top`, `agent:<id>` or `team:<id>`. */
function placeValue(place: { parent_agent_id?: string | null; parent_team_id?: string | null }): string {
  if (place.parent_team_id) return `team:${place.parent_team_id}`;
  if (place.parent_agent_id) return `agent:${place.parent_agent_id}`;
  return "top";
}

function placeOf(value: string): TeamPlace {
  if (value.startsWith("agent:")) return { agent_id: value.slice(6) };
  if (value.startsWith("team:")) return { team_id: value.slice(5) };
  return {};
}

/**
 * New team, or one team's sheet (plan/22 §5): its name and where it sits, saved with one call per
 * press, and Delete, which asks first. `team` null is New team; `under` is where a new one starts.
 */
export function TeamSheet({
  open,
  team,
  under,
  agents,
  teams,
  onClose,
  onCreate,
  onSave,
  onDelete,
  budget,
}: {
  /** The team's budget in words ("Budget: $0.50 of $2.00 this month"), at level 20; else left out. */
  budget?: string;
  open: boolean;
  team: Team | null;
  under?: TeamPlace;
  agents: readonly Agent[];
  teams: readonly Team[];
  onClose: () => void;
  onCreate: (name: string, place: TeamPlace) => Promise<unknown>;
  onSave: (team: Team, name: string | undefined, place: TeamPlace | undefined) => Promise<unknown>;
  onDelete: (team: Team) => Promise<unknown>;
}) {
  const start = team
    ? placeValue(team)
    : placeValue({ parent_agent_id: under?.agent_id, parent_team_id: under?.team_id });
  const [name, setName] = useState(team?.name ?? "");
  const [place, setPlace] = useState(start);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const sending = useRef(false);

  useEffect(() => {
    if (!open) return;
    setName(team?.name ?? "");
    setPlace(start);
    setError(null);
    // Only when the sheet opens, or opens on another team.
  }, [open, team?.id]);

  const places = teamPlaces(team, [...agents], [...teams]);
  const members = team ? agents.filter((a) => a.team_id === team.id) : [];
  const inner = team ? teams.filter((t) => t.parent_team_id === team.id) : [];
  const above = team?.parent_agent_id ? agents.find((a) => a.id === team.parent_agent_id) : undefined;
  const aboveId = team ? agentAboveTeam(team.id, [...teams]) : null;
  const whoAbove = aboveId ? (agents.find((a) => a.id === aboveId)?.name ?? "the agent above it") : "you";

  async function submit() {
    if (sending.current) return;
    const trimmed = name.trim();
    if (!trimmed) {
      setError("A team needs a name.");
      return;
    }
    const changedName = team && trimmed !== team.name ? trimmed : undefined;
    const changedPlace = team && place !== start ? placeOf(place) : undefined;
    if (team && changedName === undefined && changedPlace === undefined) {
      onClose();
      return;
    }
    sending.current = true;
    setBusy(true);
    setError(null);
    try {
      if (team) await onSave(team, changedName, changedPlace);
      else await onCreate(trimmed, placeOf(place));
      onClose();
    } catch (err) {
      setError(formatErrorMessage(err, "That did not work."));
    } finally {
      sending.current = false;
      setBusy(false);
    }
  }

  return (
    <>
      <Sheet
        open={open && !deleting}
        onOpenChange={(next) => {
          if (!next && !sending.current) onClose();
        }}
        title={team ? team.name : "New team"}
        description={
          team
            ? teamRowWords(
                members,
                above ?? null,
                team.parent_team_id ? (teams.find((t) => t.id === team.parent_team_id) ?? null) : null,
              )
            : "Its people report to the agent it sits under."
        }
      >
        <form
          className="space-y-4"
          onSubmit={(event) => {
            event.preventDefault();
            void submit();
          }}
        >
          <Field label="Name" htmlFor="team-name">
            <Input
              id="team-name"
              value={name}
              maxLength={80}
              autoComplete="off"
              onChange={(event) => setName(event.target.value)}
            />
          </Field>
          <Field
            label="Sits under"
            htmlFor="team-place"
            hint="Everyone in it reports to the nearest agent above it."
          >
            <Select id="team-place" value={place} onChange={(event) => setPlace(event.target.value)}>
              <option value="top">You, at the top</option>
              {places.agents.length > 0 ? (
                <optgroup label="Under an agent">
                  {places.agents.map((a) => (
                    <option key={a.id} value={`agent:${a.id}`}>
                      {a.name}
                    </option>
                  ))}
                </optgroup>
              ) : null}
              {places.teams.length > 0 ? (
                <optgroup label="Inside a team">
                  {places.teams.map((t) => (
                    <option key={t.id} value={`team:${t.id}`}>
                      {teamPath(t, [...teams])}
                    </option>
                  ))}
                </optgroup>
              ) : null}
            </Select>
          </Field>
          {team && budget ? (
            <p className="text-sm text-[var(--text-secondary)]">
              <span>{budget}</span>{" "}
              <Link to="/budgets" className="font-medium text-[var(--accent-text)] underline underline-offset-2">
                {budget.startsWith("No budget") ? "Set one in Spending" : "Change it in Spending"}
              </Link>
            </p>
          ) : null}
          {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}
          <div className="slip-acts">
            <button type="submit" className="btn btn-main" disabled={busy}>
              {team ? "Save" : "Create team"}
            </button>
            <button type="button" className="btn btn-plain" disabled={busy} onClick={onClose}>
              Cancel
            </button>
            {team ? (
              <button
                type="button"
                className="btn btn-plain team-delete"
                disabled={busy}
                onClick={() => setDeleting(true)}
              >
                Delete team
              </button>
            ) : null}
          </div>
        </form>
      </Sheet>
      {team ? (
        <ConfirmSheet
          open={open && deleting}
          title={`Delete ${team.name}?`}
          body={deleteWords(team.name, members.length, inner.length, whoAbove)}
          action="Delete team"
          onConfirm={async () => {
            await onDelete(team);
            setDeleting(false);
            onClose();
          }}
          onClose={() => setDeleting(false)}
        />
      ) : null}
    </>
  );
}

/** "Its 2 agents stay, reporting to Cora. Its teams move up." */
export function deleteWords(name: string, people: number, inner: number, above: string): string {
  const stay =
    people === 0
      ? `Nobody is in ${name}.`
      : people === 1
        ? `Its one agent stays, reporting to ${above}.`
        : `Its ${people} agents stay, reporting to ${above}.`;
  const up = inner === 0 ? "" : inner === 1 ? " Its team moves up to its place." : " Its teams move up to its place.";
  return `${stay}${up}`;
}
