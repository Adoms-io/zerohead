import { useState } from "react";
import type { FormEvent } from "react";
import { FolderGit2, Pencil, Plus } from "lucide-react";
import {
  useCreateProject,
  useProjects,
  useUpdateProject,
} from "../api/hooks";
import { useApi } from "../api/provider";
import type { Project } from "../api/types";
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

export function ProjectsPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const projectsQuery = useProjects(activeCompanyId);
  const createProject = useCreateProject();
  const updateProject = useUpdateProject();

  const [sheetOpen, setSheetOpen] = useState(false);
  const [editing, setEditing] = useState<Project | null>(null);
  const [name, setName] = useState("");
  const [path, setPath] = useState("");
  const [formError, setFormError] = useState<string | null>(null);

  const projects = projectsQuery.data ?? [];
  const isOfflineUnloaded =
    projectsQuery.data === undefined &&
    !projectsQuery.isError &&
    connection.state !== "connected";

  function openCreate() {
    setEditing(null);
    setName("");
    setPath("");
    setFormError(null);
    setSheetOpen(true);
  }

  function openEdit(project: Project) {
    setEditing(project);
    setName(project.name);
    setPath(project.path);
    setFormError(null);
    setSheetOpen(true);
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
    try {
      if (editing) {
        await updateProject.mutateAsync({
          company_id: activeCompanyId,
          project_id: editing.id,
          name: trimmedName,
          path: trimmedPath,
        });
      } else {
        await createProject.mutateAsync({
          company_id: activeCompanyId,
          name: trimmedName,
          path: trimmedPath,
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
                    {project.environment}
                  </span>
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
            hint="Must be an absolute path on the machine running zerohead (e.g. /home/you/projects/app or C:\\dev\\app)."
          >
            <Input
              id="project-path"
              placeholder="/home/user/projects/my-app"
              className="font-mono"
              value={path}
              onChange={(e) => setPath(e.target.value)}
              disabled={submitting}
            />
          </Field>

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
    </div>
  );
}
