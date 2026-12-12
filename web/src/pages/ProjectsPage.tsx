import { useMemo, useState } from "react";
import type { FormEvent } from "react";
import { FolderGit2, FolderOpen, Pencil, Plus } from "lucide-react";
import {
  useCheckEnvironment,
  useCompanySettings,
  useCreateProject,
  useInspectProjectGit,
  useProjects,
  useUpdateProject,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasFolderPicker, hasWorktrees } from "../api/serverInfo";
import type { JsonValue, Project, SandboxMode, WorkspaceMode } from "../api/types";
import { FolderPickerSheet } from "../components/FolderPickerSheet";
import { Sheet } from "../components/Sheet";
import {
  Button,
  EmptyState,
  ErrorState,
  Field,
  InlineAlert,
  Input,
  LoadingState,
  OfflineState,
  PageHeader,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { formatRelativeTime } from "../lib/format";
import { pathBasename, pathParent } from "../lib/paths";

const SANDBOX_LABELS: Record<SandboxMode, string> = {
  local: "This computer",
  docker: "Docker container",
  ssh: "SSH machine",
};

const WORKSPACE_LABELS: Record<WorkspaceMode, string> = {
  worktree: "Worktree",
  in_place: "In place",
};

export function ProjectsPage() {
  const { activeCompanyId, connection, hosted, isRemote, reconnectNow } = useApi();
  const worktreesSupported = hasWorktrees(connection.server);
  const localOnlyBlocked = hosted || isRemote;
  const pickerSupported = hasFolderPicker(connection.server) && !localOnlyBlocked;
  const projectsQuery = useProjects(activeCompanyId);
  const companySettingsQuery = useCompanySettings(activeCompanyId);
  const defaultWorkspaceMode: WorkspaceMode =
    companySettingsQuery.data?.default_workspace_mode ?? "worktree";
  const createProject = useCreateProject();
  const updateProject = useUpdateProject();
  const inspectGit = useInspectProjectGit();
  const checkEnvironment = useCheckEnvironment();

  const [sheetOpen, setSheetOpen] = useState(false);
  const [pickerOpen, setPickerOpen] = useState(false);
  const [editing, setEditing] = useState<Project | null>(null);
  const [name, setName] = useState("");
  const [path, setPath] = useState("");
  const [workspaceMode, setWorkspaceMode] = useState<WorkspaceMode>("worktree");
  const [baseBranch, setBaseBranch] = useState("");
  const [sandboxMode, setSandboxMode] = useState<SandboxMode>("local");
  const [dockerImage, setDockerImage] = useState("zerohead-agent:latest");
  const [dockerNetwork, setDockerNetwork] = useState("bridge");
  const [sshHost, setSshHost] = useState("");
  const [sshUser, setSshUser] = useState("");
  const [sshRemotePath, setSshRemotePath] = useState("");
  const [gitHint, setGitHint] = useState<string | null>(null);
  const [envCheckMsg, setEnvCheckMsg] = useState<string | null>(null);
  const [formError, setFormError] = useState<string | null>(null);

  const projects = projectsQuery.data ?? [];
  const recentPaths = useMemo(() => {
    const seen = new Set<string>();
    const out: string[] = [];
    for (const p of projects) {
      const parent = pathParent(p.path);
      if (!parent || seen.has(parent)) continue;
      seen.add(parent);
      out.push(parent);
      if (out.length >= 4) break;
    }
    return out;
  }, [projects]);
  const isOfflineUnloaded =
    projectsQuery.data === undefined &&
    !projectsQuery.isError &&
    connection.state !== "connected";

  function openCreate() {
    setEditing(null);
    setName("");
    setPath("");
    setWorkspaceMode(defaultWorkspaceMode);
    setBaseBranch("");
    setSandboxMode("local");
    setDockerImage("zerohead-agent:latest");
    setDockerNetwork("bridge");
    setSshHost("");
    setSshUser("");
    setSshRemotePath("");
    setGitHint(null);
    setEnvCheckMsg(null);
    setFormError(null);
    setSheetOpen(true);
  }

  function openEdit(project: Project) {
    setEditing(project);
    setName(project.name);
    setPath(project.path);
    setWorkspaceMode(project.workspace_mode ?? "in_place");
    setBaseBranch(project.base_branch ?? "");
    const sb: SandboxMode = project.sandbox_mode ?? "local";
    setSandboxMode(sb);
    const cfg = (project.environment_config ?? {}) as Record<string, unknown>;
    setDockerImage(typeof cfg.image === "string" ? cfg.image : "zerohead-agent:latest");
    setDockerNetwork(typeof cfg.network === "string" ? cfg.network : "bridge");
    setSshHost(typeof cfg.host === "string" ? cfg.host : "");
    setSshUser(typeof cfg.user === "string" ? cfg.user : "");
    setSshRemotePath(typeof cfg.remote_path === "string" ? cfg.remote_path : "");
    setGitHint(null);
    setEnvCheckMsg(null);
    setFormError(null);
    setSheetOpen(true);
  }

  function buildEnvironmentConfig(): JsonValue | undefined {
    const existingCfg = (editing?.environment_config ?? {}) as Record<string, JsonValue>;
    if (sandboxMode === "docker") {
      const out: Record<string, JsonValue> = {
        image: dockerImage.trim(),
        network: dockerNetwork,
      };
      for (const key of ["memory_mb", "cpus", "pids_limit", "extra_mounts"] as const) {
        if (existingCfg[key] !== undefined && existingCfg[key] !== null) {
          out[key] = existingCfg[key]!;
        }
      }
      return out;
    }
    if (sandboxMode === "ssh") {
      const out: Record<string, JsonValue> = {
        host: sshHost.trim(),
        ...(sshUser.trim() ? { user: sshUser.trim() } : {}),
        remote_path: sshRemotePath.trim(),
      };
      for (const key of ["port", "identity_file"] as const) {
        if (existingCfg[key] !== undefined && existingCfg[key] !== null) {
          out[key] = existingCfg[key]!;
        }
      }
      return out;
    }
    return undefined;
  }

  async function handleInspectFolder(targetPath = path) {
    const trimmed = targetPath.trim();
    if (!trimmed || !worktreesSupported || localOnlyBlocked) return;
    setGitHint(null);
    try {
      const info = await inspectGit.mutateAsync({ path: trimmed });
      if (info.is_git_repo) {
        if (!editing) {
          setWorkspaceMode(defaultWorkspaceMode);
        }
        if (info.default_branch && !baseBranch.trim()) {
          setBaseBranch(info.default_branch);
        }
        setGitHint(
          info.default_branch
            ? `Git repository detected (default branch: ${info.default_branch}).`
            : "Git repository detected.",
        );
      } else {
        if (!editing) {
          setWorkspaceMode("in_place");
        }
        setGitHint("Not a git repository. Tasks will run in place.");
      }
    } catch (err) {
      setGitHint(formatErrorMessage(err, "Could not inspect folder."));
    }
  }

  function handlePickedFolder(selectedPath: string) {
    setPath(selectedPath);
    if (!editing && !name.trim()) {
      const base = pathBasename(selectedPath);
      if (base) setName(base);
    }
    void handleInspectFolder(selectedPath);
  }

  async function handleCheckEnvironment() {
    setEnvCheckMsg(null);
    try {
      const res = await checkEnvironment.mutateAsync({
        kind: sandboxMode,
        ...(buildEnvironmentConfig() ? { config: buildEnvironmentConfig() } : {}),
      });
      setEnvCheckMsg(res.detail);
    } catch (err) {
      setEnvCheckMsg(formatErrorMessage(err, "Could not check environment."));
    }
  }

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    if (!activeCompanyId) return;
    const trimmedName = name.trim();
    const trimmedPath = path.trim();
    if (!trimmedName) {
      setFormError("Project name is required.");
      return;
    }
    if (!trimmedPath) {
      setFormError("Working folder path is required.");
      return;
    }
    setFormError(null);
    const envConfig = buildEnvironmentConfig();
    try {
      if (editing) {
        await updateProject.mutateAsync({
          company_id: activeCompanyId,
          project_id: editing.id,
          name: trimmedName,
          path: trimmedPath,
          ...(worktreesSupported
            ? {
                workspace_mode: workspaceMode,
                base_branch: baseBranch.trim() || null,
                sandbox_mode: sandboxMode,
                environment_config: envConfig ?? null,
              }
            : {}),
        });
      } else {
        await createProject.mutateAsync({
          company_id: activeCompanyId,
          name: trimmedName,
          path: trimmedPath,
          ...(worktreesSupported
            ? {
                workspace_mode: workspaceMode,
                ...(baseBranch.trim() ? { base_branch: baseBranch.trim() } : {}),
                sandbox_mode: sandboxMode,
                ...(envConfig ? { environment_config: envConfig } : {}),
              }
            : {}),
        });
      }
      setSheetOpen(false);
    } catch (err) {
      setFormError(formatErrorMessage(err, "Could not save project."));
    }
  }

  const submitting = createProject.isPending || updateProject.isPending;

  return (
    <div>
      <PageHeader
        title="Projects"
        subtitle="Working folders on this machine where agents run tasks."
        actions={
          <Button variant="primary" size="sm" onClick={openCreate}>
            <Plus className="h-4 w-4" aria-hidden="true" />
            New project
          </Button>
        }
      />

      {projectsQuery.isLoading ? (
        <LoadingState label="Loading projects…" />
      ) : isOfflineUnloaded ? (
        <OfflineState resource="projects" onReconnect={reconnectNow} />
      ) : projectsQuery.isError ? (
        <ErrorState
          message={formatErrorMessage(
            projectsQuery.error,
            "Could not load projects.",
          )}
          onRetry={() => void projectsQuery.refetch()}
        />
      ) : projects.length === 0 ? (
        <EmptyState
          icon={<FolderGit2 className="h-5 w-5" aria-hidden="true" />}
          title="No projects yet"
          description="Add a working folder so tasks can run inside your repository."
          action={
            <Button variant="primary" onClick={openCreate}>
              <Plus className="h-4 w-4" aria-hidden="true" />
              Create project
            </Button>
          }
        />
      ) : (
        <div className="divide-y divide-[var(--border)] overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--surface)]">
          {projects.map((project) => (
            <div
              key={project.id}
              className="flex flex-col gap-2.5 px-4 py-3.5 sm:flex-row sm:items-center sm:justify-between"
            >
              <div className="min-w-0 space-y-1">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-sm font-semibold text-[var(--text)] break-words">
                    {project.name}
                  </span>
                  <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 text-xs text-[var(--text-muted)]">
                    {SANDBOX_LABELS[project.sandbox_mode ?? "local"]}
                  </span>
                  {worktreesSupported ? (
                    <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 text-xs text-[var(--text-muted)]">
                      {WORKSPACE_LABELS[project.workspace_mode ?? "in_place"]}
                      {project.workspace_mode === "worktree" && project.base_branch
                        ? ` (${project.base_branch})`
                        : ""}
                    </span>
                  ) : null}
                </div>
                <p className="break-all font-mono text-xs text-[var(--text-secondary)]">
                  {project.path}
                </p>
                <p className="text-xs text-[var(--text-muted)]">
                  Updated {formatRelativeTime(project.updated_at)}
                </p>
              </div>

              <div className="shrink-0">
                <Button
                  size="sm"
                  variant="secondary"
                  onClick={() => openEdit(project)}
                >
                  <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                  Edit
                </Button>
              </div>
            </div>
          ))}
        </div>
      )}

      <Sheet
        open={sheetOpen}
        onOpenChange={setSheetOpen}
        title={editing ? `Edit ${editing.name}` : "New project"}
        description="Agents run inside this folder whenever a task belongs to the project."
      >
        <form onSubmit={handleSubmit} className="space-y-4">
          <Field label="Name" htmlFor="project-name">
            <Input
              id="project-name"
              placeholder="Web app"
              value={name}
              onChange={(e) => setName(e.target.value)}
              disabled={submitting}
              autoFocus
            />
          </Field>

          <Field
            label="Working folder"
            htmlFor="project-path"
            hint={
              localOnlyBlocked
                ? "Type an absolute path on that computer (folder browsing is only available on the computer itself)."
                : "Must be an absolute path on the machine running zerohead (e.g. /home/you/projects/app or C:\\dev\\app)."
            }
          >
            <div className="flex flex-wrap sm:flex-nowrap gap-2">
              <Input
                id="project-path"
                placeholder="/home/user/projects/my-app"
                className="min-w-44 flex-1 font-mono"
                value={path}
                onChange={(e) => setPath(e.target.value)}
                onBlur={() => void handleInspectFolder()}
                disabled={submitting}
              />
              {pickerSupported ? (
                <Button
                  type="button"
                  size="md"
                  variant="secondary"
                  className="min-h-11 shrink-0"
                  disabled={submitting}
                  onClick={() => setPickerOpen(true)}
                >
                  <FolderOpen className="h-4 w-4" aria-hidden="true" />
                  <span>Browse…</span>
                </Button>
              ) : null}
              {worktreesSupported && !localOnlyBlocked ? (
                <Button
                  type="button"
                  size="md"
                  variant="secondary"
                  className="min-h-11 shrink-0"
                  disabled={inspectGit.isPending || !path.trim()}
                  onClick={() => void handleInspectFolder()}
                >
                  Check folder
                </Button>
              ) : null}
            </div>
            {gitHint ? (
              <p className="mt-1 text-xs text-[var(--text-secondary)]">{gitHint}</p>
            ) : null}
          </Field>

          {worktreesSupported ? (
            <>
              <Field
                label="Workspace mode"
                htmlFor="project-workspace-mode"
                hint="Worktree gives every task its own git branch and folder so parallel agents never collide."
              >
                <select
                  id="project-workspace-mode"
                  value={workspaceMode}
                  onChange={(e) => setWorkspaceMode(e.target.value as WorkspaceMode)}
                  disabled={submitting}
                  className="w-full rounded-lg border border-[var(--field-line)] bg-[var(--bg)] px-3 py-2 text-sm text-[var(--text)]"
                >
                  <option value="worktree">Worktree (isolated per task)</option>
                  <option value="in_place">In place (shared folder)</option>
                </select>
              </Field>

              {workspaceMode === "worktree" ? (
                <Field
                  label="Base branch"
                  htmlFor="project-base-branch"
                  hint="Leave blank to auto-detect from origin/HEAD or the current branch."
                >
                  <Input
                    id="project-base-branch"
                    placeholder="main"
                    className="font-mono"
                    value={baseBranch}
                    onChange={(e) => setBaseBranch(e.target.value)}
                    disabled={submitting}
                  />
                </Field>
              ) : null}

              <Field label="Environment" htmlFor="project-sandbox-mode">
                <select
                  id="project-sandbox-mode"
                  value={sandboxMode}
                  onChange={(e) => {
                    setSandboxMode(e.target.value as SandboxMode);
                    setEnvCheckMsg(null);
                  }}
                  disabled={submitting}
                  className="w-full rounded-lg border border-[var(--field-line)] bg-[var(--bg)] px-3 py-2 text-sm text-[var(--text)]"
                >
                  <option value="local">This computer</option>
                  <option value="docker">Docker container</option>
                  <option value="ssh">SSH machine</option>
                </select>
              </Field>

              {sandboxMode === "docker" ? (
                <div className="space-y-3 rounded-lg border border-[var(--line)] p-3">
                  <Field label="Container image" htmlFor="docker-image">
                    <Input
                      id="docker-image"
                      className="font-mono"
                      value={dockerImage}
                      onChange={(e) => setDockerImage(e.target.value)}
                      disabled={submitting}
                    />
                  </Field>
                  <Field label="Network" htmlFor="docker-network">
                    <select
                      id="docker-network"
                      value={dockerNetwork}
                      onChange={(e) => setDockerNetwork(e.target.value)}
                      disabled={submitting}
                      className="w-full rounded-lg border border-[var(--field-line)] bg-[var(--bg)] px-3 py-2 text-sm text-[var(--text)]"
                    >
                      <option value="bridge">Bridge (API access)</option>
                      <option value="none">None (offline / local model)</option>
                    </select>
                  </Field>
                </div>
              ) : null}

              {sandboxMode === "ssh" ? (
                <div className="space-y-3 rounded-lg border border-[var(--line)] p-3">
                  <Field label="SSH host" htmlFor="ssh-host">
                    <Input
                      id="ssh-host"
                      placeholder="dev.example.com"
                      className="font-mono"
                      value={sshHost}
                      onChange={(e) => setSshHost(e.target.value)}
                      disabled={submitting}
                    />
                  </Field>
                  <Field label="SSH user (optional)" htmlFor="ssh-user">
                    <Input
                      id="ssh-user"
                      placeholder="deploy"
                      className="font-mono"
                      value={sshUser}
                      onChange={(e) => setSshUser(e.target.value)}
                      disabled={submitting}
                    />
                  </Field>
                  <Field label="Remote folder path" htmlFor="ssh-remote-path">
                    <Input
                      id="ssh-remote-path"
                      placeholder="/srv/repos/my-app"
                      className="font-mono"
                      value={sshRemotePath}
                      onChange={(e) => setSshRemotePath(e.target.value)}
                      disabled={submitting}
                    />
                  </Field>
                </div>
              ) : null}

              {sandboxMode !== "local" && !localOnlyBlocked ? (
                <div className="flex flex-wrap items-center gap-2">
                  <Button
                    type="button"
                    size="sm"
                    variant="secondary"
                    disabled={checkEnvironment.isPending}
                    onClick={() => void handleCheckEnvironment()}
                  >
                    {checkEnvironment.isPending ? "Checking…" : "Test connection"}
                  </Button>
                  {envCheckMsg ? (
                    <span className="text-xs text-[var(--text-secondary)]">{envCheckMsg}</span>
                  ) : null}
                </div>
              ) : null}
            </>
          ) : null}

          {formError ? <InlineAlert>{formError}</InlineAlert> : null}

          <div className="flex justify-end gap-2 pt-2">
            <Button
              variant="ghost"
              onClick={() => setSheetOpen(false)}
              disabled={submitting}
            >
              Cancel
            </Button>
            <Button type="submit" variant="primary" disabled={submitting}>
              {submitting
                ? "Saving…"
                : editing
                  ? "Save project"
                  : "Create project"}
            </Button>
          </div>
        </form>
      </Sheet>

      <FolderPickerSheet
        open={pickerOpen}
        onOpenChange={setPickerOpen}
        initialPath={path}
        title="Choose working folder"
        recentPaths={recentPaths}
        onSelect={handlePickedFolder}
      />
    </div>
  );
}
