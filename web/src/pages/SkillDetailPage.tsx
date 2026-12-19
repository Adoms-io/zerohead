import { useEffect, useRef, useState } from "react";
import { Link, useParams, useLocation, useNavigate, useSearchParams } from "react-router";
import { ArrowLeft, Code, RotateCcw } from "lucide-react";
import {
  useAgents,
  usePersonalSkill,
  useSavePersonalSkill,
  useUndoPersonalSkill,
  useDeletePersonalSkill,
  useSaveSkill,
  useSkillDetail,
  useTeams,
  useUndoMemoryChange,
  useWriteMemoryPage,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { SlashFields, type SlashFieldsValue } from "../components/skills/SlashFields";
import { hasPersonalSkills, hasSkills } from "../api/serverInfo";
import { ConfirmSheet } from "../components/ConfirmSheet";
import { Button, Card, ErrorState, InlineAlert, LoadingState } from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { decodeMemoryPageSplat } from "../lib/memory";
import { useMemoryScope } from "../lib/memoryScope";

/**
 * Structured editor for personal and scoped memory skills.
 */
export function SkillDetailPage() {
  const { activeCompanyId: companyId, connection } = useApi();
  const scope = useMemoryScope();
  const dedicated = useLocation().pathname.startsWith("/skills/");
  const [query] = useSearchParams();
  const navigate = useNavigate();
  const personal = dedicated && (query.get("scope") === "personal" || !companyId);
  const back = dedicated
    ? personal
      ? "/skills?scope=personal"
      : "/skills"
    : scope.base + "/skills";
  const supported = personal ? hasPersonalSkills(connection.server) : hasSkills(connection.server);
  const [metadata, setMetadata] = useState<SlashFieldsValue>({});
  const [deleting, setDeleting] = useState(false);
  const savePersonal = useSavePersonalSkill();
  const deletePersonal = useDeletePersonalSkill();
  const undoPersonal = useUndoPersonalSkill();
  const params = useParams();
  const skillPath = decodeMemoryPageSplat(params["*"]) ?? "";

  const personalQuery = usePersonalSkill(personal ? skillPath : null);
  const companyQuery = useSkillDetail(
    supported && !personal ? companyId : null,
    supported && skillPath ? skillPath : null,
    scope.agentId,
  );
  const detailQuery = personal ? personalQuery : companyQuery;
  const teamsQuery = useTeams(companyId);
  const agentsQuery = useAgents(companyId);
  const saveSkill = useSaveSkill();
  const writeRaw = useWriteMemoryPage();
  const undoChange = useUndoMemoryChange();

  const [rawMode, setRawMode] = useState(false);
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [whenToUse, setWhenToUse] = useState("");
  const [triggersText, setTriggersText] = useState("");
  const [connectorsText, setConnectorsText] = useState("");
  const [appliesTeams, setAppliesTeams] = useState<string[]>([]);
  const [appliesAgents, setAppliesAgents] = useState<string[]>([]);
  const [body, setBody] = useState("");
  const [rawContent, setRawContent] = useState("");
  const [commitMessage, setCommitMessage] = useState("");
  const [dirty, setDirty] = useState(false);
  const [undoTarget, setUndoTarget] = useState<{ id: string; message: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const revision = useRef<string | undefined>(undefined);
  const hydratedPathRef = useRef<string | null>(null);

  const skill = detailQuery.data;
  useEffect(() => {
    setDirty(false);
    setError(null);
    setNotice(null);
    hydratedPathRef.current = null;
    setRawMode(false);
  }, [skillPath, scope.agentId, personal]);

  useEffect(() => {
    if (!skill) return;
    const pathChanged = hydratedPathRef.current !== skill.summary.path;
    if (!pathChanged && dirty) return;
    hydratedPathRef.current = skill.summary.path;
    revision.current = skill.revision;
    setMetadata(skill.frontmatter);
    setName(skill.frontmatter.name ?? skill.summary.name);
    setDescription(skill.frontmatter.description ?? "");
    setWhenToUse(skill.frontmatter.when_to_use ?? "");
    setTriggersText(skill.frontmatter.triggers.join(", "));
    setConnectorsText(skill.frontmatter.required_connectors.join(", "));
    setAppliesTeams(skill.frontmatter.applies_to.teams);
    setAppliesAgents(skill.frontmatter.applies_to.agents);
    setBody(skill.body);
    setRawContent(skill.raw);
  }, [skill, dirty]);

  if (!companyId && !personal) return null;
  if (!supported) {
    return (
      <Card className="p-4 text-sm text-[var(--text-secondary)]">
        Update zerohead on this computer to manage {personal ? "personal skills" : "company skills"}.
      </Card>
    );
  }
  if (detailQuery.isLoading) return <LoadingState label="Loading skill…" />;
  if (detailQuery.isError || !skill) {
    return (
      <ErrorState
        title="Could not load skill"
        message={formatErrorMessage(detailQuery.error, "Skill not found.")}
        onRetry={() => void detailQuery.refetch()}
      />
    );
  }

  const readOnly =
    scope.readOnly || skill.summary.read_only || skill.summary.scope === "personal_external";

  async function handleSave(e: React.FormEvent) {
    e.preventDefault();
    if ((!personal && !companyId) || !skill || readOnly) return;
    setError(null);
    setNotice(null);
    try {
      if (rawMode && companyId && !personal) {
        await writeRaw.mutateAsync({
          company_id: companyId,
          path: skill.summary.path,
          content: rawContent,
          message: commitMessage.trim() || `Update ${skill.summary.path}`,
          base_revision: revision.current,
          ...(scope.agentId ? { agent_id: scope.agentId } : {}),
        });
      } else {
        const data = {
          path: skill.summary.path,
          frontmatter: {
            ...metadata,
            name: name.trim() || undefined,
            description: description.trim() || undefined,
            when_to_use: whenToUse.trim() || undefined,
            triggers: triggersText
              .split(",")
              .map((s) => s.trim())
              .filter(Boolean),
            applies_to: {
              teams: appliesTeams,
              agents: appliesAgents,
            },
            required_connectors: connectorsText
              .split(",")
              .map((s) => s.trim())
              .filter(Boolean),
          },
          body,
          message: commitMessage.trim() || `Update ${skill.summary.path}`,
          base_revision: revision.current,
        };
        if (personal) await savePersonal.mutateAsync(data);
        else
          await saveSkill.mutateAsync({
            ...data,
            company_id: companyId!,
            agent_id: scope.agentId ?? undefined,
          });
      }
      setCommitMessage("");
      setDirty(false);
      setNotice("Saved.");
      void detailQuery.refetch();
    } catch (err) {
      setError(formatErrorMessage(err, "Could not save skill."));
    }
  }

  async function handleUndo(changeId: string) {
    if ((!personal && !companyId) || readOnly || undoChange.isPending || undoPersonal.isPending)
      return;
    setError(null);
    setNotice(null);
    try {
      if (personal) await undoPersonal.mutateAsync({ commit: changeId });
      else
        await undoChange.mutateAsync({
          company_id: companyId!,
          change_id: changeId,
          ...(scope.agentId ? { agent_id: scope.agentId } : {}),
        });
      setDirty(false);
      setNotice("Change undone.");
      setUndoTarget(null);
      void detailQuery.refetch();
    } catch (err) {
      setError(formatErrorMessage(err, "Could not undo change."));
    }
  }

  return (
    <div className="skills-workspace space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="space-y-1">
          <Link
            to={back}
            className="inline-flex items-center gap-1 text-xs text-[var(--text-secondary)] hover:text-[var(--text)]"
          >
            <ArrowLeft className="h-3.5 w-3.5" aria-hidden="true" />
            <span>Back to Skills</span>
          </Link>
          <h1 className="font-serif text-2xl font-normal text-[var(--text)]">
            {skill.summary.name}
          </h1>
          <p className="font-mono text-xs text-[var(--text-muted)]">{skill.summary.path}</p>
        </div>
        {personal && skill.summary.scope === "personal_external" && (
          <Button
            size="sm"
            disabled={savePersonal.isPending}
            onClick={async () => {
              const path = "skills/" + skill.summary.slug + ".md";
              try {
                await savePersonal.mutateAsync({
                  path,
                  frontmatter: skill.frontmatter,
                  body: skill.body,
                  base_revision: "absent",
                });
                void navigate("/skills/" + encodeURIComponent(path) + "?scope=personal");
              } catch (err) {
                setError(formatErrorMessage(err, "Could not copy skill."));
              }
            }}
          >
            Copy to Personal
          </Button>
        )}
        {personal && !readOnly && (
          <Button size="sm" variant="secondary" onClick={() => setDeleting(true)}>
            Delete skill
          </Button>
        )}
        {!readOnly && !personal ? (
          <Button type="button" variant="secondary" size="sm" onClick={() => setRawMode((v) => !v)}>
            <Code className="h-3.5 w-3.5" aria-hidden="true" />
            <span>{rawMode ? "Structured editor" : "Raw Markdown"}</span>
          </Button>
        ) : null}
      </div>

      {skill.summary.read_only || skill.summary.scope === "personal_external" ? (
        <p className="text-xs text-[var(--text-secondary)]" role="note">
          This skill is linked read-only from {skill.summary.source_name ?? "an external folder"}.
          Edit the file on disk or make an editable copy.
        </p>
      ) : null}
      {skill.summary.frontmatter_error ? (
        <InlineAlert className="text-xs">
          Frontmatter issue on disk: {skill.summary.frontmatter_error}
        </InlineAlert>
      ) : null}
      {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}
      {notice ? (
        <p className="text-sm text-[var(--text-secondary)]" role="status">
          {notice}
        </p>
      ) : null}

      <Card className="p-4">
        <form onSubmit={(e) => void handleSave(e)} className="space-y-3">
          {rawMode ? (
            <label className="block space-y-1 text-xs text-[var(--text-secondary)]">
              <span>Raw Markdown (including frontmatter)</span>
              <textarea
                rows={16}
                value={rawContent}
                readOnly={readOnly}
                onChange={(e) => {
                  setRawContent(e.target.value);
                  setDirty(true);
                }}
                className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-2 font-mono text-xs text-[var(--text)]"
              />
            </label>
          ) : (
            <>
              <div className="grid gap-3 sm:grid-cols-2">
                <label className="space-y-1 text-xs text-[var(--text-secondary)]">
                  <span>Name</span>
                  <input
                    type="text"
                    value={name}
                    readOnly={readOnly}
                    onChange={(e) => {
                      setName(e.target.value);
                      setDirty(true);
                    }}
                    className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
                  />
                </label>
                <label className="space-y-1 text-xs text-[var(--text-secondary)]">
                  <span>Description</span>
                  <input
                    type="text"
                    value={description}
                    readOnly={readOnly}
                    onChange={(e) => {
                      setDescription(e.target.value);
                      setDirty(true);
                    }}
                    className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
                  />
                </label>
              </div>
              <label className="block space-y-1 text-xs text-[var(--text-secondary)]">
                <span>When to use</span>
                <input
                  type="text"
                  value={whenToUse}
                  readOnly={readOnly}
                  onChange={(e) => {
                    setWhenToUse(e.target.value);
                    setDirty(true);
                  }}
                  className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
                />
              </label>
              <div className="grid gap-3 sm:grid-cols-2">
                <label className="space-y-1 text-xs text-[var(--text-secondary)]">
                  <span>Triggers (comma-separated)</span>
                  <input
                    type="text"
                    value={triggersText}
                    readOnly={readOnly}
                    onChange={(e) => {
                      setTriggersText(e.target.value);
                      setDirty(true);
                    }}
                    className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
                  />
                </label>
                <label className="space-y-1 text-xs text-[var(--text-secondary)]">
                  <span>Required connectors (comma-separated)</span>
                  <input
                    type="text"
                    value={connectorsText}
                    readOnly={readOnly}
                    onChange={(e) => {
                      setConnectorsText(e.target.value);
                      setDirty(true);
                    }}
                    className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 font-mono text-sm text-[var(--text)]"
                  />
                </label>
              </div>
              {!personal &&
              !readOnly &&
              ((teamsQuery.data?.length ?? 0) > 0 || (agentsQuery.data?.length ?? 0) > 0) ? (
                <div className="space-y-1 text-xs text-[var(--text-secondary)]">
                  <span>Applies to (leave all unchecked for everyone)</span>
                  <div className="flex flex-wrap gap-2 pt-1">
                    {(teamsQuery.data ?? []).map((team) => (
                      <label key={team.id} className="inline-flex items-center gap-1.5">
                        <input
                          type="checkbox"
                          checked={appliesTeams.includes(team.id)}
                          onChange={(e) => {
                            setAppliesTeams((prev) =>
                              e.target.checked
                                ? [...prev, team.id]
                                : prev.filter((id) => id !== team.id),
                            );
                            setDirty(true);
                          }}
                        />
                        <span>Team: {team.name}</span>
                      </label>
                    ))}
                    {(agentsQuery.data ?? []).map((agent) => (
                      <label key={agent.id} className="inline-flex items-center gap-1.5">
                        <input
                          type="checkbox"
                          checked={appliesAgents.includes(agent.id)}
                          onChange={(e) => {
                            setAppliesAgents((prev) =>
                              e.target.checked
                                ? [...prev, agent.id]
                                : prev.filter((id) => id !== agent.id),
                            );
                            setDirty(true);
                          }}
                        />
                        <span>{agent.name}</span>
                      </label>
                    ))}
                  </div>
                </div>
              ) : null}
              {hasPersonalSkills(connection.server) && (
                <SlashFields
                  value={metadata}
                  slug={skill.summary.slug}
                  body={body}
                  readOnly={readOnly}
                  personal={personal}
                  onChange={(next) => {
                    setMetadata(next);
                    setDirty(true);
                  }}
                />
              )}
              <label className="block space-y-1 text-xs text-[var(--text-secondary)]">
                <span>Instructions (Markdown)</span>
                <textarea
                  rows={12}
                  value={body}
                  readOnly={readOnly}
                  onChange={(e) => {
                    setBody(e.target.value);
                    setDirty(true);
                  }}
                  className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-2 font-mono text-xs text-[var(--text)]"
                />
              </label>
            </>
          )}

          {!readOnly ? (
            <div className="flex flex-wrap items-center gap-2 pt-1">
              <input
                type="text"
                value={commitMessage}
                onChange={(e) => setCommitMessage(e.target.value)}
                placeholder="Short change note (optional)"
                className="min-w-48 flex-1 rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
              />
              <Button
                type="submit"
                variant="primary"
                size="sm"
                disabled={saveSkill.isPending || savePersonal.isPending || writeRaw.isPending}
              >
                {saveSkill.isPending || savePersonal.isPending || writeRaw.isPending
                  ? "Saving…"
                  : "Save"}
              </Button>
            </div>
          ) : null}
        </form>
      </Card>

      <div className="grid gap-4 sm:grid-cols-2">
        <Card className="space-y-2 p-4">
          <h2 className="text-xs font-semibold text-[var(--text-muted)]">
            Recent runs ({skill.summary.stats.runs_used})
          </h2>
          {skill.recent_uses.length === 0 ? (
            <p className="text-xs text-[var(--text-secondary)]">
              No runs have read this skill yet.
            </p>
          ) : (
            <ul className="divide-y divide-[var(--border)] text-xs">
              {skill.recent_uses.map((u) => (
                <li key={u.id} className="flex items-center justify-between py-1.5">
                  <Link
                    to={`/runs/${encodeURIComponent(u.run_id)}`}
                    className="font-mono text-[var(--text)] underline"
                  >
                    {u.run_id.slice(0, 8)}
                  </Link>
                  <span className="text-[var(--text-muted)]">
                    {new Date(u.created_at).toLocaleDateString()}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </Card>

        <Card className="space-y-2 p-4">
          <h2 className="text-xs font-semibold text-[var(--text-muted)]">
            Feedback ({skill.summary.stats.thumbs_up} 👍 · {skill.summary.stats.thumbs_down} 👎)
          </h2>
          {skill.recent_feedback.length === 0 ? (
            <p className="text-xs text-[var(--text-secondary)]">No feedback recorded yet.</p>
          ) : (
            <ul className="divide-y divide-[var(--border)] text-xs">
              {skill.recent_feedback.map((fb) => (
                <li key={fb.id} className="space-y-0.5 py-1.5">
                  <div className="flex items-center justify-between">
                    <span>{fb.rating === "up" ? "👍 Good" : "👎 Needs work"}</span>
                    <Link
                      to={`/runs/${encodeURIComponent(fb.run_id)}`}
                      className="font-mono text-[var(--text-muted)] underline"
                    >
                      Run {fb.run_id.slice(0, 8)}
                    </Link>
                  </div>
                  {fb.note ? <p className="text-[var(--text-secondary)]">{fb.note}</p> : null}
                </li>
              ))}
            </ul>
          )}
        </Card>
      </div>

      {skill.recent_changes.length > 0 ? (
        <Card className="space-y-2 p-4">
          <h2 className="text-xs font-semibold text-[var(--text-muted)]">History</h2>
          <ul className="divide-y divide-[var(--border)] text-xs">
            {skill.recent_changes.map((ch) => (
              <li key={ch.id} className="flex items-center justify-between gap-2 py-2">
                <div className="min-w-0">
                  <p className="truncate font-medium text-[var(--text)]">{ch.message}</p>
                  <p className="text-[var(--text-muted)]">
                    {ch.author_name} · {new Date(ch.changed_at).toLocaleString()}
                  </p>
                </div>
                {!readOnly ? (
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    disabled={undoChange.isPending || undoPersonal.isPending}
                    onClick={() => setUndoTarget({ id: ch.id, message: ch.message })}
                  >
                    <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
                    <span>Undo</span>
                  </Button>
                ) : null}
              </li>
            ))}
          </ul>
        </Card>
      ) : null}

      <ConfirmSheet
        open={deleting}
        title="Delete personal skill?"
        body={skill.summary.name}
        action="Delete skill"
        onClose={() => setDeleting(false)}
        onConfirm={async () => {
          try {
            await deletePersonal.mutateAsync({ path: skillPath, base_revision: revision.current });
            void navigate(back);
          } catch (err) {
            setDeleting(false);
            setError(formatErrorMessage(err, "Could not delete skill."));
          }
        }}
      />
      <ConfirmSheet
        open={undoTarget !== null}
        title="Undo this change?"
        body={
          undoTarget
            ? `Revert "${undoTarget.message}" and restore the previous version of ${skill.summary.path}.`
            : ""
        }
        action="Undo change"
        onConfirm={async () => {
          if (undoTarget) {
            await handleUndo(undoTarget.id);
          }
        }}
        onClose={() => setUndoTarget(null)}
      />
    </div>
  );
}
