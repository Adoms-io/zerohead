import { useState } from "react";
import type { FormEvent } from "react";
import * as DropdownMenu from "@radix-ui/react-dropdown-menu";
import { Building2, Check, ChevronsUpDown, Pencil, Plus } from "lucide-react";
import { useLocation, useNavigate } from "react-router";
import { useCreateCompany, useUpdateCompany } from "../api/hooks";
import { useApi } from "../api/provider";
import type { Company, CompanyId } from "../api/types";
import { formatErrorMessage } from "../lib/errors";
import { Sheet } from "./Sheet";
import { useUnsavedGuard } from "./UnsavedGuard";
import { Button, Field, Input } from "./ui";

function listRouteForDetailPath(pathname: string): string | null {
  if (pathname.startsWith("/tasks/")) return "/tasks";
  if (pathname.startsWith("/agents/")) return "/agents";
  if (pathname.startsWith("/runs/")) return "/runs";
  if (pathname.startsWith("/memory/page/") || pathname === "/memory/new") {
    return "/memory";
  }
  return null;
}

export function CompanySwitcher({ companies }: { companies: Company[] }) {
  const { activeCompanyId, setActiveCompanyId } = useApi();
  const { confirmLeave } = useUnsavedGuard();
  const createCompany = useCreateCompany();
  const updateCompany = useUpdateCompany();
  const location = useLocation();
  const navigate = useNavigate();

  const active =
    companies.find((c) => c.id === activeCompanyId) ?? companies[0] ?? null;

  const [menuOpen, setMenuOpen] = useState(false);
  const [createOpen, setCreateOpen] = useState(false);
  const [newName, setNewName] = useState("");
  const [createError, setCreateError] = useState<string | null>(null);

  const [renameOpen, setRenameOpen] = useState(false);
  const [renameValue, setRenameValue] = useState("");
  const [renameError, setRenameError] = useState<string | null>(null);

  function selectCompany(companyId: CompanyId) {
    if (companyId === activeCompanyId) return;
    setMenuOpen(false);
    confirmLeave(() => {
      setActiveCompanyId(companyId);
      const listRoute = listRouteForDetailPath(location.pathname);
      if (listRoute) {
        void navigate(listRoute);
      }
    });
  }

  async function handleCreate(e: FormEvent) {
    e.preventDefault();
    const trimmed = newName.trim();
    if (!trimmed) {
      setCreateError("Company name is required.");
      return;
    }
    setCreateError(null);
    try {
      const company = await createCompany.mutateAsync({ name: trimmed });
      setActiveCompanyId(company.id);
      const listRoute = listRouteForDetailPath(location.pathname);
      if (listRoute) {
        navigate(listRoute);
      }
      setNewName("");
      setCreateOpen(false);
    } catch (error) {
      setCreateError(formatErrorMessage(error, "Could not create company."));
    }
  }

  async function handleRename(e: FormEvent) {
    e.preventDefault();
    if (!active) return;
    const trimmed = renameValue.trim();
    if (!trimmed) {
      setRenameError("Company name is required.");
      return;
    }
    setRenameError(null);
    try {
      await updateCompany.mutateAsync({ company_id: active.id, name: trimmed });
      setRenameOpen(false);
    } catch (error) {
      setRenameError(formatErrorMessage(error, "Could not rename company."));
    }
  }

  return (
    <>
      <DropdownMenu.Root
        open={menuOpen}
        onOpenChange={setMenuOpen}
        modal={false}
      >
        <DropdownMenu.Trigger asChild>
          <button
            type="button"
            aria-label="Switch company"
            className="flex min-h-11 w-full max-w-[220px] items-center gap-2 rounded-lg border border-[var(--border-strong)] bg-[var(--surface)] px-2.5 py-1.5 text-left text-sm font-medium text-[var(--text)] hover:bg-[var(--surface-hover)] cursor-pointer sm:max-w-full"
          >
            <Building2
              className="h-4 w-4 shrink-0 text-[var(--accent)]"
              aria-hidden="true"
            />
            <span className="min-w-0 flex-1 truncate">
              {active ? active.name : "Select company"}
            </span>
            <ChevronsUpDown
              className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]"
              aria-hidden="true"
            />
          </button>
        </DropdownMenu.Trigger>

        <DropdownMenu.Portal>
          <DropdownMenu.Content
            align="start"
            sideOffset={6}
            className="z-50 min-w-[220px] max-w-[90vw] rounded-xl border border-[var(--border)] bg-[var(--surface)] p-1.5 shadow-lg"
          >
            <DropdownMenu.Label className="px-2 py-1 text-xs font-medium text-[var(--text-muted)]">
              Companies
            </DropdownMenu.Label>
            {companies.map((company) => {
              const selected = company.id === active?.id;
              return (
                <DropdownMenu.Item
                  key={company.id}
                  onSelect={() => selectCompany(company.id)}
                  className="flex min-h-10 items-center justify-between gap-2 rounded-lg px-2.5 py-2 text-sm text-[var(--text)] outline-none hover:bg-[var(--surface-hover)] focus:bg-[var(--surface-hover)] cursor-pointer"
                >
                  <span className="truncate">{company.name}</span>
                  {selected ? (
                    <Check
                      className="h-4 w-4 shrink-0 text-[var(--accent)]"
                      aria-hidden="true"
                    />
                  ) : null}
                </DropdownMenu.Item>
              );
            })}

            <DropdownMenu.Separator className="my-1 h-px bg-[var(--border)]" />

            {active ? (
              <DropdownMenu.Item
                onSelect={() => {
                  setMenuOpen(false);
                  setRenameValue(active.name);
                  setRenameError(null);
                  setRenameOpen(true);
                }}
                className="flex min-h-10 items-center gap-2 rounded-lg px-2.5 py-2 text-sm text-[var(--text-secondary)] outline-none hover:bg-[var(--surface-hover)] focus:bg-[var(--surface-hover)] cursor-pointer"
              >
                <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                Rename company
              </DropdownMenu.Item>
            ) : null}

            <DropdownMenu.Item
              onSelect={() => {
                setMenuOpen(false);
                confirmLeave(() => {
                  setNewName("");
                  setCreateError(null);
                  setCreateOpen(true);
                });
              }}
              className="flex min-h-10 items-center gap-2 rounded-lg px-2.5 py-2 text-sm font-medium text-[var(--accent-text)] outline-none hover:bg-[var(--accent-soft)] focus:bg-[var(--accent-soft)] cursor-pointer"
            >
              <Plus className="h-4 w-4" aria-hidden="true" />
              New company
            </DropdownMenu.Item>
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu.Root>

      <Sheet
        open={createOpen}
        onOpenChange={setCreateOpen}
        title="New company"
        description="Each company has its own tasks, agents, projects and activity log."
      >
        <form onSubmit={handleCreate} className="space-y-4">
          <Field label="Company name" htmlFor="new-company-name" error={createError}>
            <Input
              id="new-company-name"
              placeholder="Acme Labs"
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              autoFocus
            />
          </Field>
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={() => setCreateOpen(false)}>
              Cancel
            </Button>
            <Button
              type="submit"
              variant="primary"
              disabled={createCompany.isPending}
            >
              {createCompany.isPending ? "Creating…" : "Create company"}
            </Button>
          </div>
        </form>
      </Sheet>

      <Sheet
        open={renameOpen}
        onOpenChange={setRenameOpen}
        title="Rename company"
      >
        <form onSubmit={handleRename} className="space-y-4">
          <Field label="Company name" htmlFor="rename-company-name" error={renameError}>
            <Input
              id="rename-company-name"
              value={renameValue}
              onChange={(e) => setRenameValue(e.target.value)}
              autoFocus
            />
          </Field>
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={() => setRenameOpen(false)}>
              Cancel
            </Button>
            <Button
              type="submit"
              variant="primary"
              disabled={updateCompany.isPending}
            >
              {updateCompany.isPending ? "Saving…" : "Save name"}
            </Button>
          </div>
        </form>
      </Sheet>
    </>
  );
}
