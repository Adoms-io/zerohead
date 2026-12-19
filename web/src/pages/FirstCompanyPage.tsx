import { ArrowLeft, ArrowRight, Building2 } from "lucide-react";
import { Link, useLocation, useNavigate } from "react-router";
import { useApi } from "../api/provider";
import { hasPersonalSkills, hasStandaloneChat, hasTemplates } from "../api/serverInfo";
import { NewCompanyFlow } from "../components/NewCompanyFlow";
import { Button, Card } from "../components/ui";
import { listRouteForDetailPath } from "../lib/routes";

export function FirstCompanyPage() {
  const { setActiveCompanyId, connection, isRemote, activeRemote, selectComputer } = useApi();
  const location = useLocation();
  const navigate = useNavigate();

  function handleSwitchBack() {
    selectComputer(null);
    const listRoute = listRouteForDetailPath(location.pathname);
    if (listRoute) {
      void navigate(listRoute);
    }
  }

  return (
    <div className="flex min-h-dvh items-center justify-center bg-[var(--bg)] px-4 py-8">
      <div className="w-full max-w-lg space-y-4">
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
                {hasTemplates(connection.server)
                  ? "Start blank, pick a starter template, or import a portable bundle."
                  : "Create a company to organize your agents, tasks, and projects."}
              </p>
            </div>
          </div>

          <NewCompanyFlow onCreated={(id) => setActiveCompanyId(id)} />
        </Card>

        {hasStandaloneChat(connection.server) ? (
          <div className="flex flex-wrap items-center justify-center gap-x-5">
            {hasPersonalSkills(connection.server) && <Link to="/skills" className="inline-flex min-h-11 items-center gap-1.5 text-sm text-[var(--text-secondary)] hover:text-[var(--text)]">
              Personal skills <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
            </Link>}
            <Link
              to="/chat"
              className="inline-flex items-center gap-1.5 text-sm text-[var(--text-secondary)] hover:text-[var(--text)] transition-colors"
            >
              Just chat without a company
              <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
            </Link>
          </div>
        ) : null}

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
