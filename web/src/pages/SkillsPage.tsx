import { useMemo, useState } from "react";
import { Link } from "react-router";
import { FolderOpen, FolderPlus, Plus, RefreshCw, Search, Sparkles, Trash2 } from "lucide-react";
import {
  useAddSkillSource,
  useImportSkills,
  useProjects,
  useRemoveSkillSource,
  useSaveSkill,
  useScanSkills,
  useSkills,
  useSkillSources,
  useSyncSkillSources,
  useTeams,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasFolderPicker, hasSkills } from "../api/serverInfo";
import type { SkillScanEntry, SkillSummary } from "../api/types";
import { FolderPickerSheet } from "../components/FolderPickerSheet";
import { Button, Card, ErrorState, InlineAlert, LoadingState } from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { useMemoryScope } from "../lib/memoryScope";
import { joinChildPath, pathBasename } from "../lib/paths";

type ScopeFilter = "all" | "company" | "team" | "external";

function deriveSourceLabel(folderPath: string): string {
  const trimmed = folderPath.trim();
  const withoutDrive = trimmed.replace(/^[A-Za-z]:/, "");
  const parts = withoutDrive.split(/[\\/]+/).filter(Boolean);
  if (parts.length >= 2) return parts.slice(-2).join(" ");
  return pathBasename(trimmed) || "Linked skills";
}

function slugify(input: string): string {
  return (
    input
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 64) || "skill"
  );
}

function statsLabel(skill: SkillSummary): string {
  const { runs_used, thumbs_up, thumbs_down } = skill.stats;
  const parts: string[] = [];
  parts.push(runs_used === 0 ? "No runs yet" : `${runs_used} run${runs_used === 1 ? "" : "s"}`);
  if (thumbs_up > 0 || thumbs_down > 0) {
    const ratings: string[] = [];
    if (thumbs_up > 0) ratings.push(`${thumbs_up} 👍`);
    if (thumbs_down > 0) ratings.push(`${thumbs_down} 👎`);
    parts.push(ratings.join(" "));
  }
  return parts.join(" · ");
}

/**
 * Memory → Skills tab (`plan/33` §6): lists Company, Team, and Linked external skills with
 * search, scope filter, New skill drawer, and Import / Link folder sheet.
 */
export function SkillsPage() {
  const { activeCompanyId: companyId, connection, hosted, isRemote } = useApi();
  const scope = useMemoryScope();
  const supported = hasSkills(connection.server);
  const localOnlyBlocked = hosted || isRemote;
  const pickerSupported = hasFolderPicker(connection.server) && !localOnlyBlocked;

  const skillsQuery = useSkills(companyId, {
    agent_id: scope.agentId,
    include_external: !scope.agentId,
  });
  const sourcesQuery = useSkillSources(scope.agentId ? null : companyId);
  const teamsQuery = useTeams(companyId);
  const projectsQuery = useProjects(companyId);

  const saveSkill = useSaveSkill();
  const scanSkills = useScanSkills();
  const importSkills = useImportSkills();
  const addSource = useAddSkillSource();
  const removeSource = useRemoveSkillSource();
  const syncSources = useSyncSkillSources();

  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState<ScopeFilter>("all");
  const [panel, setPanel] = useState<"none" | "new" | "import">("none");
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  // New skill form state
  const [newName, setNewName] = useState("");
  const [newSlug, setNewSlug] = useState("");
  const [newTeamId, setNewTeamId] = useState("");
  const [newDesc, setNewDesc] = useState("");
  const [newWhen, setNewWhen] = useState("");
  const [newTriggers, setNewTriggers] = useState("");
  const [newConnectors, setNewConnectors] = useState("");
  const [newBody, setNewBody] = useState("# New skill\n\n1. \n");

  // Import / Link folder state
  const [folderPath, setFolderPath] = useState("");
  const [folderPickerOpen, setFolderPickerOpen] = useState(false);
  const [sourceName, setSourceName] = useState("");
  const [importTeamId, setImportTeamId] = useState("");
  const [overwrite, setOverwrite] = useState(false);
  const [scannedEntries, setScannedEntries] = useState<SkillScanEntry[] | null>(null);
  const [selectedSlugs, setSelectedSlugs] = useState<Set<string>>(new Set());

  const teamsById = useMemo(
    () => new Map((teamsQuery.data ?? []).map((t) => [t.id, t.name])),
    [teamsQuery.data],
  );

  const suggestedFolders = useMemo(() => {
    const out: Array<{ label: string; path: string; projectId: string }> = [];
    for (const p of projectsQuery.data ?? []) {
      out.push({
        label: `${p.name} (.agents/skills)`,
        path: joinChildPath(joinChildPath(p.path, ".agents"), "skills"),
        projectId: p.id,
      });
      out.push({
        label: `${p.name} (.claude/skills)`,
        path: joinChildPath(joinChildPath(p.path, ".claude"), "skills"),
        projectId: p.id,
      });
    }
    return out;
  }, [projectsQuery.data]);

  const recentSkillPickerPaths = useMemo(() => {
    const seen = new Set<string>();
    const out: string[] = [];
    for (const p of projectsQuery.data ?? []) {
      if (!p.path || seen.has(p.path)) continue;
      seen.add(p.path);
      out.push(p.path);
      if (out.length >= 4) break;
    }
    return out;
  }, [projectsQuery.data]);

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    return (skillsQuery.data ?? []).filter((skill) => {
      if (filter !== "all" && skill.scope !== filter) return false;
      if (!q) return true;
      return (
        skill.name.toLowerCase().includes(q) ||
        skill.when_to_use.toLowerCase().includes(q) ||
        skill.description.toLowerCase().includes(q) ||
        skill.path.toLowerCase().includes(q) ||
        skill.triggers.some((t) => t.toLowerCase().includes(q))
      );
    });
  }, [skillsQuery.data, search, filter]);

  const grouped = useMemo(() => {
    const company: SkillSummary[] = [];
    const byTeam = new Map<string, SkillSummary[]>();
    const external: SkillSummary[] = [];
    for (const s of filtered) {
      if (s.scope === "external") {
        external.push(s);
      } else if (s.scope === "team" && s.team_id) {
        const list = byTeam.get(s.team_id) ?? [];
        list.push(s);
        byTeam.set(s.team_id, list);
      } else {
        company.push(s);
      }
    }
    return { company, byTeam, external };
  }, [filtered]);

  if (!companyId) return null;
  if (!supported) {
    return (
      <Card className="p-4 text-sm text-[var(--text-secondary)]">
        Update zerohead on this computer to manage Company Skills.
      </Card>
    );
  }

  async function handleCreateSkill(e: React.FormEvent) {
    e.preventDefault();
    if (!companyId || saveSkill.isPending) return;
    setError(null);
    setNotice(null);
    const slug = slugify(newSlug.trim() || newName);
    const path =
      !scope.agentId && newTeamId ? `teams/${newTeamId}/skills/${slug}.md` : `skills/${slug}.md`;
    const triggers = newTriggers
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    const required_connectors = newConnectors
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    try {
      await saveSkill.mutateAsync({
        company_id: companyId,
        path,
        frontmatter: {
          name: newName.trim() || slug,
          description: newDesc.trim() || undefined,
          when_to_use: newWhen.trim() || undefined,
          triggers,
          applies_to: { teams: [], agents: [] },
          required_connectors,
        },
        body: newBody,
        message: `Create skill ${slug}`,
        ...(scope.agentId ? { agent_id: scope.agentId } : {}),
      });
      setPanel("none");
      setNewName("");
      setNewSlug("");
      setNewDesc("");
      setNewWhen("");
      setNewTriggers("");
      setNewConnectors("");
      setNewBody("# New skill\n\n1. \n");
      setNotice(`Created ${path}.`);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not create skill."));
    }
  }

  async function handleScan() {
    if (!companyId || !folderPath.trim() || scanSkills.isPending) return;
    setError(null);
    setNotice(null);
    try {
      const entries = await scanSkills.mutateAsync({
        company_id: companyId,
        source_path: folderPath.trim(),
        ...(importTeamId ? { target_team_id: importTeamId } : {}),
      });
      setScannedEntries(entries);
      setSelectedSlugs(new Set(entries.map((e) => e.slug)));
    } catch (err) {
      setScannedEntries(null);
      setError(formatErrorMessage(err, "Could not scan folder."));
    }
  }

  async function handleImport() {
    if (!companyId || !folderPath.trim() || selectedSlugs.size === 0 || importSkills.isPending) return;
    setError(null);
    setNotice(null);
    try {
      const res = await importSkills.mutateAsync({
        company_id: companyId,
        source_path: folderPath.trim(),
        ...(importTeamId ? { target_team_id: importTeamId } : {}),
        slugs: Array.from(selectedSlugs),
        overwrite,
      });
      setNotice(
        `Imported ${res.imported.length} skill${res.imported.length === 1 ? "" : "s"}${
          res.skipped.length > 0 ? ` (${res.skipped.length} skipped)` : ""
        }.`,
      );
      setScannedEntries(null);
      setPanel("none");
    } catch (err) {
      setError(formatErrorMessage(err, "Could not import skills."));
    }
  }

  async function handleLinkFolder() {
    if (!companyId || !folderPath.trim() || addSource.isPending) return;
    setError(null);
    setNotice(null);
    const label = sourceName.trim() || deriveSourceLabel(folderPath);
    try {
      const res = await addSource.mutateAsync({
        company_id: companyId,
        name: label,
        path: folderPath.trim(),
        ...(importTeamId ? { team_id: importTeamId } : {}),
      });
      setNotice(`Linked "${res.source.name}" (${res.source.skill_count} skills).`);
      setFolderPath("");
      setSourceName("");
      setScannedEntries(null);
      setPanel("none");
    } catch (err) {
      setError(formatErrorMessage(err, "Could not link folder."));
    }
  }

  async function handleSyncSources() {
    if (!companyId || localOnlyBlocked || syncSources.isPending) return;
    setError(null);
    setNotice(null);
    try {
      const res = await syncSources.mutateAsync({ company_id: companyId });
      setNotice(`Synced ${res.sources.length} linked folder${res.sources.length === 1 ? "" : "s"}.`);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not sync linked folders."));
    }
  }

  async function handleRemoveSource(sourceId: string, name: string) {
    if (!companyId || localOnlyBlocked || removeSource.isPending) return;
    setError(null);
    setNotice(null);
    try {
      await removeSource.mutateAsync({ company_id: companyId, source_id: sourceId });
      setNotice(`Removed linked folder "${name}".`);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not remove linked folder."));
    }
  }

  function renderSkillRow(skill: SkillSummary) {
    const href = `${scope.base}/skills/${encodeURIComponent(skill.path)}`;
    const scopeText =
      skill.scope === "external"
        ? `Linked · ${skill.source_name ?? "external"}`
        : skill.scope === "team" && skill.team_id
          ? teamsById.get(skill.team_id) ?? "Team"
          : skill.scope === "agent"
            ? "Own"
            : "Company";

    return (
      <li key={skill.path} className="border-b border-[var(--border)] last:border-b-0">
        <Link
          to={href}
          className="flex flex-col gap-1 px-3 py-3 transition-colors hover:bg-[var(--surface-hover)] sm:flex-row sm:items-center sm:justify-between"
        >
          <div className="min-w-0 space-y-0.5">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-sm font-semibold text-[var(--text)]">{skill.name}</span>
              <span className="rounded border border-[var(--border)] px-1.5 py-0.5 text-[11px] text-[var(--text-secondary)]">
                {scopeText}
              </span>
              {skill.frontmatter_error ? (
                <span className="text-[11px] font-medium text-[var(--light)]">
                  Frontmatter needs fixing
                </span>
              ) : null}
              {skill.connector_statuses.map((c) => (
                <span
                  key={c.name}
                  className={`rounded border px-1.5 py-0.5 font-mono text-[11px] ${
                    c.ready
                      ? "border-[var(--border)] text-[var(--text-secondary)]"
                      : "border-[var(--light)] text-[var(--light)]"
                  }`}
                >
                  {c.name}
                  {c.expired ? " (expired)" : !c.ready ? " (missing)" : ""}
                </span>
              ))}
            </div>
            {skill.when_to_use ? (
              <p className="truncate text-xs text-[var(--text-secondary)]">{skill.when_to_use}</p>
            ) : null}
          </div>
          <span className="shrink-0 text-xs text-[var(--text-muted)] tabular-nums">
            {statsLabel(skill)}
          </span>
        </Link>
      </li>
    );
  }

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="font-serif text-2xl font-normal text-[var(--text)]">Skills</h1>
          <p className="text-sm text-[var(--text-secondary)]">
            Playbooks your agents see when relevant and read in full before following.
          </p>
        </div>
        {scope.readOnly ? null : (
          <div className="flex flex-wrap items-center gap-2">
            {!scope.agentId && !localOnlyBlocked ? (
              <Button
                type="button"
                variant="secondary"
                size="sm"
                onClick={() => setPanel(panel === "import" ? "none" : "import")}
              >
                <FolderPlus className="h-4 w-4" aria-hidden="true" />
                <span>Import / Link folder</span>
              </Button>
            ) : null}
            <Button
              type="button"
              variant="primary"
              size="sm"
              onClick={() => setPanel(panel === "new" ? "none" : "new")}
            >
              <Plus className="h-4 w-4" aria-hidden="true" />
              <span>New skill</span>
            </Button>
          </div>
        )}
      </div>

      {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}
      {notice ? (
        <p className="text-sm text-[var(--text-secondary)]" role="status">
          {notice}
        </p>
      ) : null}

      {panel === "new" ? (
        <Card className="p-4">
          <form onSubmit={(e) => void handleCreateSkill(e)} className="space-y-3">
            <h2 className="text-sm font-semibold text-[var(--text)]">New skill</h2>
            <div className="grid gap-3 sm:grid-cols-2">
              <label className="space-y-1 text-xs text-[var(--text-secondary)]">
                <span>Name</span>
                <input
                  type="text"
                  value={newName}
                  onChange={(e) => setNewName(e.target.value)}
                  placeholder="Cold outreach follow-up"
                  className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
                  required
                />
              </label>
              <label className="space-y-1 text-xs text-[var(--text-secondary)]">
                <span>Slug (optional)</span>
                <input
                  type="text"
                  value={newSlug}
                  onChange={(e) => setNewSlug(e.target.value)}
                  placeholder={newName ? slugify(newName) : "cold-outreach"}
                  className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 font-mono text-sm text-[var(--text)]"
                />
              </label>
            </div>
            {!scope.agentId && (teamsQuery.data?.length ?? 0) > 0 ? (
              <label className="block space-y-1 text-xs text-[var(--text-secondary)]">
                <span>Scope</span>
                <select
                  value={newTeamId}
                  onChange={(e) => setNewTeamId(e.target.value)}
                  className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
                >
                  <option value="">Company-wide (skills/)</option>
                  {(teamsQuery.data ?? []).map((team) => (
                    <option key={team.id} value={team.id}>
                      Team: {team.name}
                    </option>
                  ))}
                </select>
              </label>
            ) : null}
            <label className="block space-y-1 text-xs text-[var(--text-secondary)]">
              <span>When to use (shown in agent prompts)</span>
              <input
                type="text"
                value={newWhen}
                onChange={(e) => setNewWhen(e.target.value)}
                placeholder="When drafting, reviewing, or sending sponsor outreach emails"
                className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
              />
            </label>
            <div className="grid gap-3 sm:grid-cols-2">
              <label className="space-y-1 text-xs text-[var(--text-secondary)]">
                <span>Triggers (comma-separated)</span>
                <input
                  type="text"
                  value={newTriggers}
                  onChange={(e) => setNewTriggers(e.target.value)}
                  placeholder="cold email, sponsor outreach"
                  className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
                />
              </label>
              <label className="space-y-1 text-xs text-[var(--text-secondary)]">
                <span>Required connectors (comma-separated)</span>
                <input
                  type="text"
                  value={newConnectors}
                  onChange={(e) => setNewConnectors(e.target.value)}
                  placeholder="gmail, github"
                  className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 font-mono text-sm text-[var(--text)]"
                />
              </label>
            </div>
            <label className="block space-y-1 text-xs text-[var(--text-secondary)]">
              <span>Description (optional)</span>
              <input
                type="text"
                value={newDesc}
                onChange={(e) => setNewDesc(e.target.value)}
                className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
              />
            </label>
            <label className="block space-y-1 text-xs text-[var(--text-secondary)]">
              <span>Instructions (Markdown)</span>
              <textarea
                rows={6}
                value={newBody}
                onChange={(e) => setNewBody(e.target.value)}
                className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 font-mono text-xs text-[var(--text)]"
              />
            </label>
            <div className="flex items-center gap-2">
              <Button type="submit" variant="primary" size="sm" disabled={saveSkill.isPending}>
                {saveSkill.isPending ? "Saving…" : "Create skill"}
              </Button>
              <Button type="button" variant="ghost" size="sm" onClick={() => setPanel("none")}>
                Cancel
              </Button>
            </div>
          </form>
        </Card>
      ) : null}

      {panel === "import" && !scope.agentId && !localOnlyBlocked ? (
        <Card className="space-y-3 p-4">
          <h2 className="text-sm font-semibold text-[var(--text)]">Import or link a local skill folder</h2>
          <p className="text-xs text-[var(--text-secondary)]">
            Import copies Markdown skills into company memory so you can edit them here. Link keeps a
            read-only folder synced from disk without committing it to company memory.
          </p>
          {suggestedFolders.length > 0 ? (
            <div className="flex flex-wrap gap-1.5">
              {suggestedFolders.map((s) => (
                <button
                  key={s.path}
                  type="button"
                  onClick={() => {
                    setFolderPath(s.path);
                    setSourceName(s.label);
                  }}
                  className="rounded border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
                >
                  {s.label}
                </button>
              ))}
            </div>
          ) : null}
          <div className="grid gap-3 sm:grid-cols-2">
            <div className="space-y-1 text-xs text-[var(--text-secondary)]">
              <label htmlFor="skills-local-folder-path" className="block">
                Local folder path
              </label>
              <div className="flex flex-wrap sm:flex-nowrap gap-2">
                <input
                  id="skills-local-folder-path"
                  type="text"
                  value={folderPath}
                  onChange={(e) => setFolderPath(e.target.value)}
                  placeholder="/path/to/repo/.agents/skills"
                  className="min-w-40 flex-1 rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 font-mono text-sm text-[var(--text)]"
                />
                {pickerSupported ? (
                  <Button
                    type="button"
                    variant="secondary"
                    size="sm"
                    className="shrink-0"
                    onClick={() => setFolderPickerOpen(true)}
                  >
                    <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                    <span>Browse…</span>
                  </Button>
                ) : null}
              </div>
            </div>
            <label className="space-y-1 text-xs text-[var(--text-secondary)]">
              <span>Name (when linking)</span>
              <input
                type="text"
                value={sourceName}
                onChange={(e) => setSourceName(e.target.value)}
                placeholder="Repo skills"
                className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
              />
            </label>
          </div>
          {(teamsQuery.data?.length ?? 0) > 0 ? (
            <label className="block space-y-1 text-xs text-[var(--text-secondary)]">
              <span>Target scope</span>
              <select
                value={importTeamId}
                onChange={(e) => setImportTeamId(e.target.value)}
                className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
              >
                <option value="">Company-wide</option>
                {(teamsQuery.data ?? []).map((team) => (
                  <option key={team.id} value={team.id}>
                    Team: {team.name}
                  </option>
                ))}
              </select>
            </label>
          ) : null}
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              variant="secondary"
              size="sm"
              disabled={!folderPath.trim() || scanSkills.isPending}
              onClick={() => void handleScan()}
            >
              {scanSkills.isPending ? "Scanning…" : "Scan to import"}
            </Button>
            <Button
              type="button"
              variant="primary"
              size="sm"
              disabled={!folderPath.trim() || addSource.isPending}
              onClick={() => void handleLinkFolder()}
            >
              {addSource.isPending ? "Linking…" : "Link read-only"}
            </Button>
            <Button type="button" variant="ghost" size="sm" onClick={() => setPanel("none")}>
              Close
            </Button>
          </div>

          {scannedEntries ? (
            <div className="space-y-2 border-t border-[var(--border)] pt-3">
              <p className="text-xs font-medium text-[var(--text)]">
                Found {scannedEntries.length} skill{scannedEntries.length === 1 ? "" : "s"}
              </p>
              {scannedEntries.length === 0 ? (
                <p className="text-xs text-[var(--text-muted)]">
                  No `.md` or `SKILL.md` files found in that folder.
                </p>
              ) : (
                <>
                  <ul className="max-h-48 space-y-1 overflow-y-auto">
                    {scannedEntries.map((entry) => (
                      <li key={entry.slug} className="flex items-center gap-2 text-xs">
                        <input
                          type="checkbox"
                          checked={selectedSlugs.has(entry.slug)}
                          onChange={(e) => {
                            const next = new Set(selectedSlugs);
                            if (e.target.checked) next.add(entry.slug);
                            else next.delete(entry.slug);
                            setSelectedSlugs(next);
                          }}
                        />
                        <span className="font-medium text-[var(--text)]">{entry.name}</span>
                        <span className="font-mono text-[var(--text-muted)]">{entry.slug}</span>
                        {entry.exists ? (
                          <span className="text-[var(--light)]">already exists</span>
                        ) : null}
                      </li>
                    ))}
                  </ul>
                  <label className="flex items-center gap-2 text-xs text-[var(--text-secondary)]">
                    <input
                      type="checkbox"
                      checked={overwrite}
                      onChange={(e) => setOverwrite(e.target.checked)}
                    />
                    <span>Overwrite existing skills with the same slug</span>
                  </label>
                  <Button
                    type="button"
                    variant="primary"
                    size="sm"
                    disabled={selectedSlugs.size === 0 || importSkills.isPending}
                    onClick={() => void handleImport()}
                  >
                    {importSkills.isPending
                      ? "Importing…"
                      : `Import ${selectedSlugs.size} selected`}
                  </Button>
                </>
              )}
            </div>
          ) : null}

          {(sourcesQuery.data?.length ?? 0) > 0 ? (
            <div className="space-y-2 border-t border-[var(--border)] pt-3">
              <div className="flex items-center justify-between">
                <span className="text-xs font-semibold text-[var(--text)]">Linked folders</span>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  disabled={syncSources.isPending || localOnlyBlocked}
                  onClick={() => void handleSyncSources()}
                >
                  <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>Sync all</span>
                </Button>
              </div>
              <ul className="divide-y divide-[var(--border)]">
                {(sourcesQuery.data ?? []).map((src) => (
                  <li key={src.id} className="flex items-center justify-between gap-2 py-2 text-xs">
                    <div className="min-w-0">
                      <p className="font-medium text-[var(--text)]">
                        {src.name} ({src.skill_count})
                      </p>
                      <p className="truncate font-mono text-[var(--text-muted)]">{src.path}</p>
                      {src.last_error ? (
                        <p className="text-[var(--light)]">{src.last_error}</p>
                      ) : null}
                    </div>
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      aria-label={`Remove ${src.name}`}
                      disabled={removeSource.isPending || localOnlyBlocked}
                      onClick={() => void handleRemoveSource(src.id, src.name)}
                    >
                      <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                    </Button>
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
        </Card>
      ) : null}

      <div className="flex flex-wrap items-center gap-2">
        <div className="relative min-w-48 flex-1">
          <Search
            className="pointer-events-none absolute top-1/2 left-2.5 h-4 w-4 -translate-y-1/2 text-[var(--text-muted)]"
            aria-hidden="true"
          />
          <input
            type="search"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Filter skills by name, trigger, or path…"
            aria-label="Filter skills"
            className="w-full rounded-lg border border-[var(--border)] bg-[var(--surface)] py-1.5 pr-3 pl-8 text-sm text-[var(--text)]"
          />
        </div>
        {!scope.agentId ? (
          <div className="flex items-center gap-1" role="group" aria-label="Filter by scope">
            {(
              [
                ["all", "All"],
                ["company", "Company"],
                ["team", "Teams"],
                ["external", "Linked"],
              ] as const
            ).map(([key, label]) => (
              <button
                key={key}
                type="button"
                onClick={() => setFilter(key)}
                aria-pressed={filter === key}
                className={`rounded-md px-2.5 py-1.5 text-xs font-medium ${
                  filter === key
                    ? "bg-[var(--accent-soft)] text-[var(--accent-text)]"
                    : "text-[var(--text-secondary)] hover:bg-[var(--surface-hover)]"
                }`}
              >
                {label}
              </button>
            ))}
          </div>
        ) : null}
      </div>

      {skillsQuery.isLoading ? (
        <LoadingState label="Loading skills…" />
      ) : skillsQuery.isError ? (
        <ErrorState
          title="Could not load skills"
          message={formatErrorMessage(skillsQuery.error, "Could not load skills.")}
          onRetry={() => void skillsQuery.refetch()}
        />
      ) : filtered.length === 0 ? (
        <Card className="p-6 text-center text-sm text-[var(--text-secondary)]">
          <Sparkles className="mx-auto mb-2 h-5 w-5 text-[var(--text-muted)]" aria-hidden="true" />
          {(skillsQuery.data?.length ?? 0) === 0
            ? "No skills yet. Create one or import from a local .agents/skills folder."
            : "No skills match that filter."}
        </Card>
      ) : (
        <div className="space-y-4">
          {grouped.company.length > 0 ? (
            <section className="space-y-1.5">
              <h2 className="text-xs font-semibold text-[var(--text-muted)]">
                {scope.agentId ? "Own skills" : "Company"}
              </h2>
              <ul className="rounded-lg border border-[var(--border)] bg-[var(--surface)]">
                {grouped.company.map(renderSkillRow)}
              </ul>
            </section>
          ) : null}

          {Array.from(grouped.byTeam.entries()).map(([teamId, list]) => (
            <section key={teamId} className="space-y-1.5">
              <h2 className="text-xs font-semibold text-[var(--text-muted)]">
                {teamsById.get(teamId) ?? teamId}
              </h2>
              <ul className="rounded-lg border border-[var(--border)] bg-[var(--surface)]">
                {list.map(renderSkillRow)}
              </ul>
            </section>
          ))}

          {grouped.external.length > 0 ? (
            <section className="space-y-1.5">
              <h2 className="text-xs font-semibold text-[var(--text-muted)]">Linked folders</h2>
              <ul className="rounded-lg border border-[var(--border)] bg-[var(--surface)]">
                {grouped.external.map(renderSkillRow)}
              </ul>
            </section>
          ) : null}
        </div>
      )}

      <FolderPickerSheet
        open={folderPickerOpen}
        onOpenChange={setFolderPickerOpen}
        initialPath={folderPath}
        title="Choose skill folder"
        recentPaths={recentSkillPickerPaths}
        onSelect={(selectedPath) => {
          setFolderPath(selectedPath);
          setScannedEntries(null);
          setSelectedSlugs(new Set());
          if (!sourceName.trim()) {
            setSourceName(deriveSourceLabel(selectedPath));
          }
        }}
      />
    </div>
  );
}
