import { useEffect, useMemo, useRef, useState } from "react";
import { Link, useLocation, useSearchParams } from "react-router";
import { FolderOpen, FolderPlus, Plus, RefreshCw, Search, Sparkles, Trash2 } from "lucide-react";
import {
  useAddPersonalSkillSource,
  useImportPersonalSkills,
  usePersonalSkills,
  usePersonalSkillSources,
  useRemovePersonalSkillSource,
  useSavePersonalSkill,
  useScanPersonalSkills,
  useSyncPersonalSkillSource,
  useListDirs,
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
import { hasFolderPicker, hasSkills, hasSlashCommands, hasPersonalSkills } from "../api/serverInfo";
import type { SkillScanEntry, SkillSummary } from "../api/types";
import { FolderPickerSheet } from "../components/FolderPickerSheet";
import { Button, Card, ErrorState, InlineAlert, LoadingState } from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { useMemoryScope } from "../lib/memoryScope";
import { joinChildPath, pathBasename } from "../lib/paths";

import { SlashFields, type SlashFieldsValue } from "../components/skills/SlashFields";
import { CommandReference } from "../components/skills/CommandReference";

const tabs = {
  all: "All",
  personal: "Personal",
  company: "Company & Teams",
  linked: "Linked",
  commands: "Slash commands",
};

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

export function SkillsPage() {
  const { activeCompanyId: companyId, connection, hosted, isRemote } = useApi();
  const scope = useMemoryScope();
  const dedicated = useLocation().pathname.startsWith("/skills");
  const unified = dedicated && hasPersonalSkills(connection.server);
  const [params, setParams] = useSearchParams();
  const requested = params.get("scope");
  const companySupported = !!companyId && hasSkills(connection.server);
  const supported = unified || (companySupported && !(dedicated && requested === "personal"));
  const filter =
    !requested ||
    (!unified && ["personal", "commands"].includes(requested)) ||
    (!companyId && requested === "company")
      ? "all"
      : requested;
  const chooseScope = unified && !!companyId && (filter === "all" || filter === "linked");
  const [targetScope, setTargetScope] = useState<"company" | "personal">("company");
  const personal =
    unified && (!companyId || filter === "personal" || (chooseScope && targetScope === "personal"));
  const personalSkills = usePersonalSkills(unified);
  const personalSources = usePersonalSkillSources(personal || (unified && filter === "linked"));
  const savePersonal = useSavePersonalSkill();
  const scanPersonal = useScanPersonalSkills();
  const importPersonal = useImportPersonalSkills();
  const addPersonal = useAddPersonalSkillSource();
  const removePersonal = useRemovePersonalSkillSource();
  const syncPersonal = useSyncPersonalSkillSource();
  const [metadata, setMetadata] = useState<SlashFieldsValue>({});
  const localOnlyBlocked = hosted || isRemote;
  const pickerSupported = hasFolderPicker(connection.server) && !localOnlyBlocked;

  const skillsQuery = useSkills(companyId, {
    agent_id: scope.agentId,
    include_external: !scope.agentId,
  });
  const companySources = useSkillSources(scope.agentId ? null : companyId);
  const sourcesQuery = personal ? personalSources : companySources;
  const teamsQuery = useTeams(companyId);
  const projectsQuery = useProjects(companyId);

  const saveSkill = useSaveSkill();
  const scanSkills = useScanSkills();
  const importSkills = useImportSkills();
  const addSource = useAddSkillSource();
  const removeSource = useRemoveSkillSource();
  const syncSources = useSyncSkillSources();

  const [search, setSearch] = useState("");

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

  const scanGeneration = useRef(0);
  useEffect(() => {
    setPanel("none");
    setTargetScope("company");
    setNewTeamId("");
  }, [filter]);

  useEffect(() => {
    scanGeneration.current++;
    setScannedEntries(null);
    setSelectedSlugs(new Set());
    setFolderPath("");
    setSourceName("");
    setFolderPickerOpen(false);
    setImportTeamId("");
    setOverwrite(false);
    setError(null);
    setNotice(null);
  }, [filter, targetScope]);

  const teamsById = useMemo(
    () => new Map((teamsQuery.data ?? []).map((t) => [t.id, t.name])),
    [teamsQuery.data],
  );

  const home = useListDirs(
    { show_hidden: false },
    personal && pickerSupported && panel === "import",
  ).data?.home;
  const suggestedFolders = useMemo(() => {
    if (personal)
      return home
        ? [".agents/skills", ".claude/skills", ".codex/skills", ".gemini/config/skills"].map(
            (folder) => ({
              label: "~/" + folder,
              path: folder.split("/").reduce(joinChildPath, home),
            }),
          )
        : [];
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
  }, [projectsQuery.data, home, personal]);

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
    return [...(unified ? (personalSkills.data ?? []) : []), ...(skillsQuery.data ?? [])].filter(
      (skill) => {
        if (filter === "linked" && !skill.read_only) return false;
        if (filter === "personal" && !skill.scope.startsWith("personal")) return false;
        if (filter === "company" && !["company", "team", "agent"].includes(skill.scope))
          return false;
        if (!q) return true;
        return (
          ("/" + (skill.slash || skill.slug)).includes(q) ||
          skill.name.toLowerCase().includes(q) ||
          skill.when_to_use.toLowerCase().includes(q) ||
          skill.description.toLowerCase().includes(q) ||
          skill.path.toLowerCase().includes(q) ||
          skill.triggers.some((t) => t.toLowerCase().includes(q))
        );
      },
    );
  }, [skillsQuery.data, personalSkills.data, unified, search, filter]);

  if (!supported) {
    return (
      <Card className="p-4 text-sm text-[var(--text-secondary)]">
        Update zerohead on this computer to manage{" "}
        {dedicated ? "personal skills" : "Company Skills"}.
      </Card>
    );
  }

  async function handleCreateSkill(e: React.FormEvent) {
    e.preventDefault();
    if ((!companyId && !personal) || saveSkill.isPending || savePersonal.isPending) return;
    setError(null);
    setNotice(null);
    const slug = slugify(newSlug.trim() || newName);
    const path =
      !personal && !scope.agentId && newTeamId
        ? `teams/${newTeamId}/skills/${slug}.md`
        : `skills/${slug}.md`;
    const triggers = newTriggers
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    const required_connectors = newConnectors
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    try {
      const data = {
        path,
        frontmatter: {
          ...metadata,
          name: newName.trim() || slug,
          description: newDesc.trim() || undefined,
          when_to_use: newWhen.trim() || undefined,
          triggers,
          applies_to: { teams: [], agents: [] },
          required_connectors,
        },
        body: newBody,
        base_revision: "absent",
        message: `Create skill ${slug}`,
      };
      if (personal) await savePersonal.mutateAsync(data);
      else
        await saveSkill.mutateAsync({
          ...data,
          company_id: companyId!,
          agent_id: scope.agentId ?? undefined,
        });
      setMetadata({});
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
    if (
      localOnlyBlocked ||
      (!companyId && !personal) ||
      !folderPath.trim() ||
      scanSkills.isPending ||
      scanPersonal.isPending
    )
      return;
    setError(null);
    setNotice(null);
    const generation = ++scanGeneration.current;
    try {
      const entries = personal
        ? (await scanPersonal.mutateAsync({ source_path: folderPath.trim() })).entries
        : await scanSkills.mutateAsync({
            company_id: companyId!,
            source_path: folderPath.trim(),
            ...(importTeamId ? { target_team_id: importTeamId } : {}),
          });
      if (generation !== scanGeneration.current) return;
      setScannedEntries(entries);
      setSelectedSlugs(new Set(entries.map((e) => e.slug)));
    } catch (err) {
      if (generation !== scanGeneration.current) return;
      setScannedEntries(null);
      setError(formatErrorMessage(err, "Could not scan folder."));
    }
  }

  async function handleImport() {
    if (
      localOnlyBlocked ||
      (!companyId && !personal) ||
      !folderPath.trim() ||
      selectedSlugs.size === 0 ||
      importSkills.isPending ||
      importPersonal.isPending
    )
      return;
    setError(null);
    setNotice(null);
    try {
      const res = personal
        ? await importPersonal.mutateAsync({
            source_path: folderPath.trim(),
            slugs: [...selectedSlugs],
            overwrite,
          })
        : await importSkills.mutateAsync({
            company_id: companyId!,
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
    if (
      localOnlyBlocked ||
      (!companyId && !personal) ||
      !folderPath.trim() ||
      addSource.isPending ||
      addPersonal.isPending
    )
      return;
    setError(null);
    setNotice(null);
    const label = sourceName.trim() || deriveSourceLabel(folderPath);
    try {
      const res = personal
        ? await addPersonal.mutateAsync({ name: label, path: folderPath.trim() })
        : await addSource.mutateAsync({
            company_id: companyId!,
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
    if (
      (!companyId && !personal) ||
      localOnlyBlocked ||
      syncSources.isPending ||
      syncPersonal.isPending
    )
      return;
    setError(null);
    setNotice(null);
    try {
      const res = personal
        ? {
            sources: await Promise.all(
              (personalSources.data ?? []).map(({ id }) => syncPersonal.mutateAsync({ id })),
            ),
          }
        : await syncSources.mutateAsync({ company_id: companyId! });
      setNotice(
        `Synced ${res.sources.length} linked folder${res.sources.length === 1 ? "" : "s"}.`,
      );
    } catch (err) {
      setError(formatErrorMessage(err, "Could not sync linked folders."));
    }
  }

  async function handleRemoveSource(sourceId: string, name: string) {
    if (
      (!companyId && !personal) ||
      localOnlyBlocked ||
      removeSource.isPending ||
      removePersonal.isPending
    )
      return;
    setError(null);
    setNotice(null);
    try {
      if (personal) await removePersonal.mutateAsync({ id: sourceId });
      else await removeSource.mutateAsync({ company_id: companyId!, source_id: sourceId });
      setNotice(`Removed linked folder "${name}".`);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not remove linked folder."));
    }
  }

  function renderSkillRow(skill: SkillSummary) {
    const href = `${dedicated ? "" : scope.base}/skills/${encodeURIComponent(skill.path)}${skill.scope.startsWith("personal") ? "?scope=personal" : ""}`;
    const scopeText =
      skill.scope === "personal"
        ? "Personal"
        : skill.scope === "external" || skill.scope === "personal_external"
          ? `Linked · ${skill.source_name ?? "external"}`
          : skill.scope === "team" && skill.team_id
            ? (teamsById.get(skill.team_id) ?? "Team")
            : skill.scope === "agent"
              ? "Own"
              : "Company";

    return (
      <li
        key={skill.scope + skill.path}
        className="border-b border-[var(--border)] last:border-b-0"
      >
        <Link
          to={href}
          className="flex flex-col gap-1 px-3 py-3 transition-colors hover:bg-[var(--surface-hover)] sm:flex-row sm:items-center sm:justify-between"
        >
          <div className="min-w-0 space-y-0.5">
            <div className="flex flex-wrap items-center gap-2">
              <code className="skill-alias">/{skill.slash || skill.slug}</code>
              {skill.argument_hint && (
                <span className="text-xs text-[var(--text-muted)]">{skill.argument_hint}</span>
              )}
              <span className="text-sm font-semibold text-[var(--text)]">{skill.name}</span>
              <span className="rounded border border-[var(--border)] px-1.5 py-0.5 text-[11px] text-[var(--text-secondary)]">
                {scopeText}
              </span>
              {skill.frontmatter_error ? (
                <span className="text-[11px] font-medium text-[var(--text-muted)]">
                  Frontmatter needs fixing
                </span>
              ) : null}
              {skill.connector_statuses.map((c) => (
                <span
                  key={c.name}
                  className={`rounded border px-1.5 py-0.5 font-mono text-[11px] ${
                    c.ready && !c.expired
                      ? "border-[var(--border)] text-[var(--text-secondary)]"
                      : "border-[var(--light)] text-[var(--light)]"
                  }`}
                >
                  {c.name}
                  {c.expired ? " (expired)" : !c.ready ? " (missing)" : ""}
                </span>
              ))}
            </div>
            {skill.when_to_use || skill.description ? (
              <p className="truncate text-xs text-[var(--text-secondary)]">
                {skill.when_to_use || skill.description}
              </p>
            ) : null}
          </div>
          <span className="shrink-0 text-xs text-[var(--text-muted)] tabular-nums">
            {statsLabel(skill)}
          </span>
        </Link>
      </li>
    );
  }

  const scopePicker = chooseScope && (
    <label className="flex items-center gap-2 text-sm">
      {panel === "import" ? "Folder scope" : "Skill scope"}
      <select
        className="rounded-control border border-[var(--field-line)] bg-[var(--raised)] px-2 py-1"
        value={targetScope}
        onChange={(e) => setTargetScope(e.target.value === "personal" ? "personal" : "company")}
      >
        <option value="company">Company</option>
        <option value="personal">Personal</option>
      </select>
    </label>
  );

  return (
    <div className="skills-workspace space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="font-serif text-2xl font-normal text-[var(--text)]">Skills</h1>
          <p className="text-sm text-[var(--text-secondary)]">
            Save instructions you can reuse with a slash command.
          </p>
        </div>
        {scope.readOnly || filter === "commands" ? null : (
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

      {!scope.agentId && (
        <div className="skill-tabs" role="group" aria-label="Filter by scope">
          {Object.entries(tabs).map(([key, label]) => {
            if (
              (key === "company" && !companyId) ||
              (key === "personal" && !unified) ||
              (key === "commands" && (!unified || !hasSlashCommands(connection.server)))
            )
              return null;
            return (
              <button
                key={key}
                type="button"
                aria-pressed={filter === key}
                onClick={() => setParams(key === "all" ? {} : { scope: key })}
              >
                {label}
              </button>
            );
          })}
        </div>
      )}

      {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}
      {notice ? (
        <p className="text-sm text-[var(--text-secondary)]" role="status">
          {notice}
        </p>
      ) : null}

      {panel === "new" ? (
        <Card className="p-4">
          <form onSubmit={(e) => void handleCreateSkill(e)} className="space-y-3">
            <h2 className="text-sm font-semibold text-[var(--text)]">
              New {personal ? "personal" : scope.agentId ? "agent" : "company"} skill
            </h2>
            {scopePicker}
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
            {!personal && !scope.agentId && (teamsQuery.data?.length ?? 0) > 0 ? (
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
            {hasPersonalSkills(connection.server) && (
              <SlashFields
                value={metadata}
                onChange={setMetadata}
                body={newBody}
                slug={slugify(newSlug || newName)}
                personal={personal}
              />
            )}
            <div className="flex items-center gap-2">
              <Button
                type="submit"
                variant="primary"
                size="sm"
                disabled={saveSkill.isPending || savePersonal.isPending}
              >
                {saveSkill.isPending || savePersonal.isPending ? "Saving…" : "Create skill"}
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
          <h2 className="text-sm font-semibold text-[var(--text)]">
            Import or link a local skill folder
          </h2>
          {scopePicker}
          <p className="text-xs text-[var(--text-secondary)]">
            Import an editable copy into {personal ? "personal skills" : "company memory"}, or link
            a read-only folder on disk.
          </p>
          {suggestedFolders.length > 0 ? (
            <div className="flex flex-wrap gap-1.5">
              {suggestedFolders.map((s) => (
                <button
                  key={s.path}
                  type="button"
                  onClick={() => {
                    setScannedEntries(null);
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
                  onChange={(e) => {
                    setScannedEntries(null);
                    setFolderPath(e.target.value);
                  }}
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
          {!personal && (teamsQuery.data?.length ?? 0) > 0 ? (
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
              disabled={!folderPath.trim() || scanSkills.isPending || scanPersonal.isPending}
              onClick={() => void handleScan()}
            >
              {scanSkills.isPending || scanPersonal.isPending ? "Scanning…" : "Scan to import"}
            </Button>
            <Button
              type="button"
              variant="primary"
              size="sm"
              disabled={!folderPath.trim() || addSource.isPending || addPersonal.isPending}
              onClick={() => void handleLinkFolder()}
            >
              {addSource.isPending || addPersonal.isPending ? "Linking…" : "Link read-only"}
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
                    disabled={
                      selectedSlugs.size === 0 || importSkills.isPending || importPersonal.isPending
                    }
                    onClick={() => void handleImport()}
                  >
                    {importSkills.isPending || importPersonal.isPending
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
                  disabled={syncSources.isPending || syncPersonal.isPending || localOnlyBlocked}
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
                      disabled={
                        removeSource.isPending || removePersonal.isPending || localOnlyBlocked
                      }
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
      </div>
      {filter === "linked" && unified && panel !== "import" && (
        <div className="space-y-1 text-sm text-[var(--text-muted)]">
          {[...(personalSources.data ?? []), ...(companySources.data ?? [])].map((source) => (
            <p key={source.id}>
              {source.name} · {source.skill_count} skills
              {source.last_error && (
                <span className="text-[var(--light)]"> {source.last_error}</span>
              )}
            </p>
          ))}
        </div>
      )}
      {filter === "commands" && unified && hasSlashCommands(connection.server) ? (
        <CommandReference search={search} />
      ) : skillsQuery.isLoading || (unified && personalSkills.isLoading) ? (
        <LoadingState label="Loading skills…" />
      ) : skillsQuery.isError || (unified && personalSkills.isError) ? (
        <ErrorState
          title="Could not load skills"
          message={formatErrorMessage(
            skillsQuery.error ?? personalSkills.error,
            "Could not load skills.",
          )}
          onRetry={() => {
            if (companyId) void skillsQuery.refetch();
            if (unified) void personalSkills.refetch();
          }}
        />
      ) : !filtered.length ? (
        <Card className="p-6 text-center text-sm text-[var(--text-secondary)]">
          <Sparkles className="mx-auto mb-2 h-5 w-5" aria-hidden="true" />
          {search
            ? "No skills match that filter."
            : "No skills yet. Create one or import from a local .agents/skills folder."}
        </Card>
      ) : (
        <ul className="rounded-card border border-[var(--line)] bg-[var(--raised)]">
          {filtered.map(renderSkillRow)}
        </ul>
      )}

      <FolderPickerSheet
        open={pickerSupported && folderPickerOpen}
        onOpenChange={setFolderPickerOpen}
        initialPath={folderPath}
        title="Choose skill folder"
        recentLabels={
          personal ? Object.fromEntries(suggestedFolders.map((s) => [s.path, s.label])) : undefined
        }
        recentPaths={personal ? suggestedFolders.map((s) => s.path) : recentSkillPickerPaths}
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
