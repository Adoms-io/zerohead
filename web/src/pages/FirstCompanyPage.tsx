import { useState } from "react";
import type { FormEvent } from "react";
import { ArrowLeft, ArrowRight, Building2 } from "lucide-react";
import { useLocation, useNavigate } from "react-router";
import { useCreateCompany } from "../api/hooks";
import { useApi } from "../api/provider";
import { Button, Card, Field, Input } from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { listRouteForDetailPath } from "../lib/routes";

export function FirstCompanyPage() {
  const { setActiveCompanyId, connection, isRemote, activeRemote, selectComputer } = useApi();
  const location = useLocation();
  const navigate = useNavigate();
  const createCompany = useCreateCompany();
  const [name, setName] = useState("");
  const [error, setError] = useState<string | null>(null);

  function handleSwitchBack() {
    selectComputer(null);
    const listRoute = listRouteForDetailPath(location.pathname);
    if (listRoute) {
      void navigate(listRoute);
    }
  }

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    const trimmed = name.trim();
    if (!trimmed) {
      setError("Enter a name for your company.");
      return;
    }
    setError(null);
    try {
      const company = await createCompany.mutateAsync({ name: trimmed });
      setActiveCompanyId(company.id);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not create the company."));
    }
  }

  return (
    <div className="flex min-h-dvh items-center justify-center bg-[var(--bg)] px-4 py-8">
      <div className="w-full max-w-md space-y-4">
        <div className="flex items-center gap-2.5">
          <span className="flex h-9 w-9 items-center justify-center rounded-xl bg-[var(--accent-solid)] text-base font-bold text-[var(--accent-solid-text)]">
            z
          </span>
          <div>
            <h1 className="text-lg font-semibold text-[var(--text)]">
              Welcome to zerohead
            </h1>
            <p className="text-xs text-[var(--text-muted)]">
              {connection.device
                ? `Connected as ${connection.device.name}`
                : "Connected"}
            </p>
          </div>
        </div>

        <Card className="p-5">
          <div className="mb-4 flex items-center gap-2.5">
            <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-[var(--accent-soft)] text-[var(--accent-text)]">
              <Building2 className="h-5 w-5" aria-hidden="true" />
            </div>
            <div>
              <h2 className="text-base font-semibold text-[var(--text)]">
                Create your first company
              </h2>
              <p className="text-xs text-[var(--text-muted)]">
                Organise your agents, tasks, projects and runs under one roof.
              </p>
            </div>
          </div>

          <form onSubmit={handleSubmit} className="space-y-4">
            <Field label="Company name" htmlFor="first-company-name" error={error}>
              <Input
                id="first-company-name"
                placeholder="Acme Labs"
                value={name}
                onChange={(e) => setName(e.target.value)}
                autoFocus
                disabled={createCompany.isPending}
              />
            </Field>
            <Button
              type="submit"
              variant="primary"
              className="w-full"
              disabled={createCompany.isPending}
            >
              <span>
                {createCompany.isPending ? "Creating…" : "Create company"}
              </span>
              <ArrowRight className="h-4 w-4" aria-hidden="true" />
            </Button>
          </form>
        </Card>

        {isRemote ? (
          <div className="flex items-center justify-between gap-2 text-xs text-[var(--text-muted)]">
            <span>On {activeRemote?.name ?? connection.remote?.name ?? "another computer"}</span>
            <Button size="sm" variant="secondary" onClick={handleSwitchBack}>
              <ArrowLeft className="h-3.5 w-3.5" aria-hidden="true" />
              Switch back to This computer
            </Button>
          </div>
        ) : null}
      </div>
    </div>
  );
}
