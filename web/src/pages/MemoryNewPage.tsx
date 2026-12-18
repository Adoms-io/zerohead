import { useEffect, useState } from "react";
import type { FormEvent } from "react";
import { Link, useNavigate } from "react-router";
import { ArrowLeft, Eye, Pencil, Save } from "lucide-react";
import { useTeams, useWriteMemoryPage } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasQuickCapture, hasTeamMemory } from "../api/serverInfo";
import { isApiError } from "../api/types";
import { useUnsavedGuard } from "../components/UnsavedGuard";
import { SafeMarkdown } from "../components/memory/SafeMarkdown";
import {
  Button,
  Card,
  Field,
  InlineAlert,
  Input,
  PageHeader,
  Select,
  Textarea,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import {
  WRITABLE_MEMORY_FOLDERS,
  memoryPageHref,
  normalizeNewMemoryPath,
} from "../lib/memory";
import { scopeParams, useMemoryScope } from "../lib/memoryScope";
import { teamPath } from "../lib/teams";
import { useMemoryPathWords } from "../lib/useMemoryPathWords";

export function MemoryNewPage() {
  const navigate = useNavigate();
  const { activeCompanyId, connection } = useApi();
  const scope = useMemoryScope();
  // A team's folder (plan/22, level 22), in company memory only: the owner writes there under the
  // same rules as any other page. An agent's own memory has no teams.
  const teams =
    useTeams(hasTeamMemory(connection.server) && !scope.agentId ? activeCompanyId : null).data ?? [];
  const pathWords = useMemoryPathWords();
  const { setUnsavedGuard } = useUnsavedGuard();
  const writePage = useWriteMemoryPage();

  const [folder, setFolder] = useState<string>("decisions");
  const [fileName, setFileName] = useState("");
  const [content, setContent] = useState("");
  const [note, setNote] = useState("");
  const [editorMode, setEditorMode] = useState<"write" | "preview">("write");
  const [error, setError] = useState<string | null>(null);
  const [conflictPath, setConflictPath] = useState<string | null>(null);

  const isDirty =
    fileName.trim().length > 0 ||
    content.trim().length > 0 ||
    note.trim().length > 0;

  useEffect(() => {
    setUnsavedGuard(isDirty);
    return () => {
      setUnsavedGuard(false);
    };
  }, [isDirty, setUnsavedGuard]);

  const normalized = fileName.trim()
    ? normalizeNewMemoryPath(folder, fileName)
    : null;

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    if (!activeCompanyId) return;
    const check = normalizeNewMemoryPath(folder, fileName);
    if (check.error || !check.path) {
      setError(check.error ?? "Invalid file name.");
      setConflictPath(null);
      return;
    }
    setError(null);
    setConflictPath(null);
    try {
      await writePage.mutateAsync({
        company_id: activeCompanyId,
        ...scopeParams(scope.agentId),
        path: check.path,
        content,
        base_revision: "absent",
        ...(note.trim() ? { message: note.trim() } : {}),
      });
      setUnsavedGuard(false);
      void navigate(memoryPageHref(check.path, scope.base));
    } catch (err) {
      if (isApiError(err) && err.code === "conflict") {
        setConflictPath(check.path);
        setError(
          `A page already exists at ${pathWords(check.path)}. Choose a different file name, or open the existing page to edit it.`,
        );
      } else {
        setError(formatErrorMessage(err, "Could not create page."));
      }
    }
  }

  // An archived agent's memory (`plan/12`): the layout above says so; there is nothing to write.
  if (scope.readOnly) return null;

  return (
    <div className="space-y-4">
      <div>
        <Link
          to={scope.base}
          className="inline-flex min-h-11 items-center gap-1.5 rounded-lg px-1 text-sm font-medium text-[var(--text-muted)] hover:text-[var(--text)]"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Pages
        </Link>
      </div>

      <PageHeader
        title="New memory page"
        subtitle="Write a Markdown page that agents can read and build on."
      />

      <Card className="p-4">
        <form onSubmit={handleSubmit} className="space-y-4">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <Field label="Folder" htmlFor="memory-new-folder">
              <Select
                id="memory-new-folder"
                value={folder}
                onChange={(e) => {
                  setFolder(e.target.value);
                  setConflictPath(null);
                }}
                disabled={writePage.isPending}
              >
                {WRITABLE_MEMORY_FOLDERS.filter(
                  ({ id }) => (id !== "notes" && id !== "people") || hasQuickCapture(connection.server),
                ).map((item) => (
                  <option key={item.id} value={item.id}>
                    {item.label} — {item.title}
                  </option>
                ))}
                {[...teams]
                  .sort((a, b) => teamPath(a, teams).localeCompare(teamPath(b, teams)))
                  .map((team) => (
                  <option key={team.id} value={`teams/${team.id}`}>
                    teams/{team.name}/ — {teamPath(team, teams)}&rsquo;s memory
                  </option>
                ))}
              </Select>
            </Field>

            <Field
              label="File name"
              htmlFor="memory-new-filename"
              hint={
                normalized?.path
                  ? `Will be saved as ${pathWords(normalized.path)}`
                  : "Ends with .md (added automatically if omitted)."
              }
            >
              <Input
                id="memory-new-filename"
                placeholder="stack-choices.md"
                className="font-mono"
                value={fileName}
                onChange={(e) => {
                  setFileName(e.target.value);
                  setConflictPath(null);
                }}
                disabled={writePage.isPending}
                autoFocus
              />
            </Field>
          </div>

          <div className="space-y-2">
            <div className="flex items-center justify-between gap-2">
              <span className="text-sm font-medium text-[var(--text)]">Content</span>
              <div
                role="group"
                aria-label="Editor view"
                className="inline-flex rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-0.5"
              >
                <button
                  type="button"
                  aria-pressed={editorMode === "write"}
                  onClick={() => setEditorMode("write")}
                  className={`inline-flex min-h-11 sm:min-h-9 items-center gap-1.5 rounded-md px-3 text-xs font-medium cursor-pointer ${
                    editorMode === "write"
                      ? "bg-[var(--surface)] text-[var(--text)] shadow-xs"
                      : "text-[var(--text-secondary)] hover:text-[var(--text)]"
                  }`}
                >
                  <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                  Write
                </button>
                <button
                  type="button"
                  aria-pressed={editorMode === "preview"}
                  onClick={() => setEditorMode("preview")}
                  className={`inline-flex min-h-11 sm:min-h-9 items-center gap-1.5 rounded-md px-3 text-xs font-medium cursor-pointer ${
                    editorMode === "preview"
                      ? "bg-[var(--surface)] text-[var(--text)] shadow-xs"
                      : "text-[var(--text-secondary)] hover:text-[var(--text)]"
                  }`}
                >
                  <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                  Preview
                </button>
              </div>
            </div>

            {editorMode === "write" ? (
              <Field label="Markdown content" htmlFor="memory-new-content">
                <Textarea
                  id="memory-new-content"
                  rows={12}
                  className="font-mono text-base leading-relaxed"
                  placeholder={"# Title\n\nWrite Markdown notes here…"}
                  value={content}
                  onChange={(e) => setContent(e.target.value)}
                  disabled={writePage.isPending}
                />
              </Field>
            ) : (
              <div
                aria-label="Markdown preview"
                className="min-h-[220px] rounded-lg border border-[var(--border)] bg-[var(--bg)] p-4"
              >
                {content.trim() ? (
                  <SafeMarkdown content={content} />
                ) : (
                  <p className="text-sm text-[var(--text-muted)]">Nothing to preview yet.</p>
                )}
              </div>
            )}
          </div>

          <Field
            label="Change note (optional)"
            htmlFor="memory-new-note"
            hint="Recorded in the memory change feed."
          >
            <Input
              id="memory-new-note"
              placeholder="Initial notes"
              value={note}
              onChange={(e) => setNote(e.target.value)}
              disabled={writePage.isPending}
            />
          </Field>

          {error ? (
            <InlineAlert>
              <div className="space-y-1.5">
                <p>{error}</p>
                {conflictPath ? (
                  <Link
                    to={memoryPageHref(conflictPath, scope.base)}
                    className="inline-block font-medium underline underline-offset-2"
                  >
                    Open {pathWords(conflictPath)}
                  </Link>
                ) : null}
              </div>
            </InlineAlert>
          ) : null}

          <div className="flex flex-wrap justify-end gap-2 pt-1">
            <Button
              variant="ghost"
              disabled={writePage.isPending}
              onClick={() => void navigate(scope.base)}
            >
              Cancel
            </Button>
            <Button
              type="submit"
              variant="primary"
              disabled={writePage.isPending}
            >
              <Save className="h-4 w-4" aria-hidden="true" />
              {writePage.isPending ? "Creating…" : "Create page"}
            </Button>
          </div>
        </form>
      </Card>
    </div>
  );
}
