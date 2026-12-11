import { useEffect, useState } from "react";
import { Link } from "react-router";
import { Sparkles, ThumbsDown, ThumbsUp, Wrench } from "lucide-react";
import {
  useAgents,
  useCreateTask,
  useRunFeedback,
  useRunSkillContext,
  useSaveSkill,
} from "../../api/hooks";
import { useApi } from "../../api/provider";
import { hasSkills } from "../../api/serverInfo";
import type { AgentId, InboxItemId, RunFeedbackRating } from "../../api/types";
import { formatErrorMessage } from "../../lib/errors";
import { Button, InlineAlert } from "../ui";

function slugFromTitle(title: string): string {
  const s = title
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
  return s || "new-skill";
}

export interface RunFeedbackBarProps {
  runId: string;
  agentId?: AgentId | null;
  agentName?: string | null;
  taskTitle?: string | null;
  resultExcerpt?: string | null;
  inboxItemId?: InboxItemId | null;
}

/**
 * Compact thumbs-up / thumbs-down feedback bar + Save as skill / Fix skill learning loop
 * (`plan/33` §4.2). Recording feedback never starts or wakes any run.
 */
export function RunFeedbackBar({
  runId,
  agentId,
  agentName,
  taskTitle,
  resultExcerpt,
  inboxItemId,
}: RunFeedbackBarProps) {
  const { activeCompanyId: companyId, connection } = useApi();
  const supported = hasSkills(connection.server);
  const agentsQuery = useAgents(companyId);
  const contextQuery = useRunSkillContext(supported ? companyId : null, supported ? runId : null);
  const submitFeedback = useRunFeedback();
  const saveSkill = useSaveSkill();
  const createTask = useCreateTask();

  const agent = agentId ? (agentsQuery.data ?? []).find((a) => a.id === agentId) : undefined;
  const isIndependent = Boolean(agent?.independent);

  const [mode, setMode] = useState<"idle" | "save" | "fix">("idle");
  const [slug, setSlug] = useState(() => slugFromTitle(taskTitle ?? "workflow"));
  const [name, setName] = useState(() => taskTitle?.trim() || "New skill");
  const [whenToUse, setWhenToUse] = useState(() =>
    taskTitle ? `When working on tasks like "${taskTitle.trim()}"` : "",
  );
  const [body, setBody] = useState(() =>
    resultExcerpt?.trim()
      ? `# ${taskTitle?.trim() || "Skill"}\n\n${resultExcerpt.trim()}\n`
      : `# ${taskTitle?.trim() || "Skill"}\n\n1. \n`,
  );
  const [fixNote, setFixNote] = useState("");
  const [selectedSkillPath, setSelectedSkillPath] = useState<string>("");
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setMode("idle");
    setSlug(slugFromTitle(taskTitle ?? "workflow"));
    setName(taskTitle?.trim() || "New skill");
    setWhenToUse(taskTitle ? `When working on tasks like "${taskTitle.trim()}"` : "");
    setBody(
      resultExcerpt?.trim()
        ? `# ${taskTitle?.trim() || "Skill"}\n\n${resultExcerpt.trim()}\n`
        : `# ${taskTitle?.trim() || "Skill"}\n\n1. \n`,
    );
    setFixNote("");
    setSelectedSkillPath("");
    setNotice(null);
    setError(null);
  }, [runId, taskTitle, resultExcerpt]);

  if (!companyId || !supported) return null;

  const feedback = contextQuery.data?.feedback ?? null;
  const usedSkills = contextQuery.data?.used_skills ?? [];
  const activeRating = feedback?.rating ?? null;
  const effectiveFixPath = selectedSkillPath || usedSkills[0]?.skill_path || "";
  const isExternalFix = effectiveFixPath.startsWith("external/");
  const skillLinkBase =
    isIndependent && agentId ? `/agents/${encodeURIComponent(agentId)}/memory/skills` : "/memory/skills";

  async function rate(rating: RunFeedbackRating) {
    if (!companyId || submitFeedback.isPending) return;
    setError(null);
    setNotice(null);
    try {
      await submitFeedback.mutateAsync({
        company_id: companyId,
        run_id: runId,
        rating,
        ...(inboxItemId ? { inbox_item_id: inboxItemId } : {}),
        ...(usedSkills[0]?.skill_path ? { skill_path: usedSkills[0].skill_path } : {}),
      });
      if (rating === "down" && usedSkills.length > 0) {
        setMode("fix");
      }
    } catch (err) {
      setError(formatErrorMessage(err, "Could not save feedback."));
    }
  }

  async function handleSaveSkill(e: React.FormEvent) {
    e.preventDefault();
    if (!companyId || saveSkill.isPending) return;
    setError(null);
    setNotice(null);
    const cleanSlug = slugFromTitle(slug);
    const path = `skills/${cleanSlug}.md`;
    try {
      await saveSkill.mutateAsync({
        company_id: companyId,
        path,
        frontmatter: {
          name: name.trim() || cleanSlug,
          when_to_use: whenToUse.trim() || undefined,
          triggers: [],
          applies_to: { teams: [], agents: [] },
          required_connectors: [],
        },
        body,
        message: `Save skill from run ${runId}`,
        ...(isIndependent && agentId ? { agent_id: agentId } : {}),
      });
      setMode("idle");
      setNotice(`Saved to ${path}.`);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not save skill."));
    }
  }

  async function handleAskAgentToDraft() {
    if (!companyId || !agentId || createTask.isPending) return;
    setError(null);
    setNotice(null);
    try {
      await createTask.mutateAsync({
        company_id: companyId,
        title: `Draft skill: ${name.trim() || taskTitle?.trim() || "workflow"}`,
        description: `Turn the workflow from run ${runId} (${taskTitle ?? "recent task"}) into a reusable skill under skills/${slugFromTitle(slug)}.md with name, when_to_use, and triggers frontmatter.`,
        assignee_agent_id: agentId,
      });
      setMode("idle");
      setNotice(`Asked ${agentName ?? "the agent"} to draft this skill.`);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not create task."));
    }
  }

  async function handleAskAgentToFix(e: React.FormEvent) {
    e.preventDefault();
    if (!companyId || !agentId || !effectiveFixPath || isExternalFix || createTask.isPending) return;
    setError(null);
    setNotice(null);
    try {
      if (fixNote.trim()) {
        await submitFeedback.mutateAsync({
          company_id: companyId,
          run_id: runId,
          rating: "down",
          note: fixNote.trim(),
          skill_path: effectiveFixPath,
          ...(inboxItemId ? { inbox_item_id: inboxItemId } : {}),
        });
      }
      await createTask.mutateAsync({
        company_id: companyId,
        title: `Update skill ${effectiveFixPath}`,
        description: `Based on run ${runId}, update \`${effectiveFixPath}\` with this correction:\n\n${fixNote.trim() || "Review what went wrong in the run and fix the skill."}`,
        assignee_agent_id: agentId,
      });
      setFixNote("");
      setMode("idle");
      setNotice(`Asked ${agentName ?? "the agent"} to update ${effectiveFixPath}.`);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not create update task."));
    }
  }

  return (
    <div className="space-y-3 border-t border-[var(--border)] pt-3" data-testid="run-feedback-bar">
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-xs text-[var(--text-muted)]">How did this run go?</span>
        <Button
          type="button"
          variant={activeRating === "up" ? "primary" : "secondary"}
          size="sm"
          aria-pressed={activeRating === "up"}
          aria-label="Thumbs up"
          disabled={submitFeedback.isPending}
          onClick={() => void rate("up")}
        >
          <ThumbsUp className="h-3.5 w-3.5" aria-hidden="true" />
          <span>Good</span>
        </Button>
        <Button
          type="button"
          variant={activeRating === "down" ? "primary" : "secondary"}
          size="sm"
          aria-pressed={activeRating === "down"}
          aria-label="Thumbs down"
          disabled={submitFeedback.isPending}
          onClick={() => void rate("down")}
        >
          <ThumbsDown className="h-3.5 w-3.5" aria-hidden="true" />
          <span>Needs work</span>
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={() => setMode(mode === "save" ? "idle" : "save")}
        >
          <Sparkles className="h-3.5 w-3.5" aria-hidden="true" />
          <span>Save as skill</span>
        </Button>
        {usedSkills.length > 0 ? (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => setMode(mode === "fix" ? "idle" : "fix")}
          >
            <Wrench className="h-3.5 w-3.5" aria-hidden="true" />
            <span>Fix skill ({usedSkills.length})</span>
          </Button>
        ) : null}
      </div>

      {error ? <InlineAlert className="text-xs">{error}</InlineAlert> : null}
      {notice ? (
        <p className="text-xs text-[var(--text-secondary)]" role="status">
          {notice}
        </p>
      ) : null}

      {mode === "save" ? (
        <form
          onSubmit={(e) => void handleSaveSkill(e)}
          className="space-y-2 rounded-lg border border-[var(--border)] bg-[var(--surface)] p-3"
        >
          <p className="text-xs font-medium text-[var(--text)]">Save as reusable company skill</p>
          <div className="grid gap-2 sm:grid-cols-2">
            <label className="space-y-1 text-xs text-[var(--text-secondary)]">
              <span>Name</span>
              <input
                type="text"
                value={name}
                onChange={(e) => setName(e.target.value)}
                className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
                required
              />
            </label>
            <label className="space-y-1 text-xs text-[var(--text-secondary)]">
              <span>Slug (skills/&lt;slug&gt;.md)</span>
              <input
                type="text"
                value={slug}
                onChange={(e) => setSlug(e.target.value)}
                className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 font-mono text-sm text-[var(--text)]"
                required
              />
            </label>
          </div>
          <label className="block space-y-1 text-xs text-[var(--text-secondary)]">
            <span>When to use</span>
            <input
              type="text"
              value={whenToUse}
              onChange={(e) => setWhenToUse(e.target.value)}
              className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
            />
          </label>
          <label className="block space-y-1 text-xs text-[var(--text-secondary)]">
            <span>Instructions (Markdown)</span>
            <textarea
              rows={5}
              value={body}
              onChange={(e) => setBody(e.target.value)}
              className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 font-mono text-xs text-[var(--text)]"
            />
          </label>
          <div className="flex flex-wrap items-center gap-2">
            <Button type="submit" variant="primary" size="sm" disabled={saveSkill.isPending}>
              {saveSkill.isPending ? "Saving…" : "Save skill"}
            </Button>
            {agentId ? (
              <Button
                type="button"
                variant="secondary"
                size="sm"
                disabled={createTask.isPending}
                onClick={() => void handleAskAgentToDraft()}
              >
                Ask {agentName ?? "agent"} to draft this skill
              </Button>
            ) : null}
            <Button type="button" variant="ghost" size="sm" onClick={() => setMode("idle")}>
              Cancel
            </Button>
          </div>
        </form>
      ) : null}

      {mode === "fix" && usedSkills.length > 0 ? (
        <form
          onSubmit={(e) => void handleAskAgentToFix(e)}
          className="space-y-2 rounded-lg border border-[var(--border)] bg-[var(--surface)] p-3"
        >
          <p className="text-xs font-medium text-[var(--text)]">
            {agentName ?? "This run"} read {usedSkills.length === 1 ? "this skill" : "these skills"}:
          </p>
          <div className="flex flex-wrap items-center gap-2">
            {usedSkills.map((u) => (
              <div key={u.id} className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => setSelectedSkillPath(u.skill_path)}
                  className={`rounded-md border px-2 py-1 font-mono text-xs ${
                    effectiveFixPath === u.skill_path
                      ? "border-[var(--text)] bg-[var(--accent-soft)] text-[var(--text)]"
                      : "border-[var(--border)] text-[var(--text-secondary)]"
                  }`}
                >
                  {u.skill_path}
                </button>
                <Link
                  to={`${skillLinkBase}/${encodeURIComponent(u.skill_path)}`}
                  className="text-xs text-[var(--text-secondary)] underline"
                >
                  {u.skill_path.startsWith("external/") ? "View skill" : "Edit inline"}
                </Link>
              </div>
            ))}
          </div>
          {isExternalFix ? (
            <div className="flex items-center justify-between gap-2">
              <p className="text-xs text-[var(--text-secondary)]">
                Linked external skills are read-only. Edit the file on disk or import it into company
                memory to customize it.
              </p>
              <Button type="button" variant="ghost" size="sm" onClick={() => setMode("idle")}>
                Close
              </Button>
            </div>
          ) : agentId ? (
            <>
              <label className="block space-y-1 text-xs text-[var(--text-secondary)]">
                <span>Correction note</span>
                <input
                  type="text"
                  placeholder="e.g. Never quote pricing in the first email"
                  value={fixNote}
                  onChange={(e) => setFixNote(e.target.value)}
                  className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
                />
              </label>
              <div className="flex items-center gap-2">
                <Button type="submit" variant="primary" size="sm" disabled={createTask.isPending}>
                  Ask {agentName ?? "agent"} to update skill
                </Button>
                <Button type="button" variant="ghost" size="sm" onClick={() => setMode("idle")}>
                  Cancel
                </Button>
              </div>
            </>
          ) : null}
        </form>
      ) : null}
    </div>
  );
}
