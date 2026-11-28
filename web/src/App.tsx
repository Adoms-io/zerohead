import { useEffect } from "react";
import { Navigate, Route, Routes } from "react-router";
import { useCompanies } from "./api/hooks";
import { useApi } from "./api/provider";
import { AppShell } from "./components/AppShell";
import { Button, ErrorState, LoadingState } from "./components/ui";
import { ActivityPage } from "./pages/ActivityPage";
import { AgentDetailPage } from "./pages/AgentDetailPage";
import { AgentsPage } from "./pages/AgentsPage";
import { FirstCompanyPage } from "./pages/FirstCompanyPage";
import { PairPage } from "./pages/PairPage";
import { ProjectsPage } from "./pages/ProjectsPage";
import { RunDetailPage } from "./pages/RunDetailPage";
import { RunsPage } from "./pages/RunsPage";
import { SettingsPage } from "./pages/SettingsPage";
import { TaskDetailPage } from "./pages/TaskDetailPage";
import { TasksPage } from "./pages/TasksPage";

function AuthenticatedWorkspace() {
  const {
    connection,
    activeCompanyId,
    setActiveCompanyId,
    reconnectNow,
    unpairLocal,
  } = useApi();
  const companiesQuery = useCompanies();
  const companies = companiesQuery.data;

  // Ensure an active company is selected whenever companies are available
  useEffect(() => {
    if (!companies || companies.length === 0) return;
    if (!activeCompanyId || !companies.some((c) => c.id === activeCompanyId)) {
      const first = companies[0];
      if (first) {
        setActiveCompanyId(first.id);
      }
    }
  }, [companies, activeCompanyId, setActiveCompanyId]);

  if (
    connection.state === "connecting" ||
    connection.state === "authenticating"
  ) {
    return (
      <div className="flex min-h-dvh items-center justify-center bg-[var(--bg)] px-4">
        <LoadingState
          label={
            connection.state === "authenticating"
              ? "Signing in…"
              : "Connecting to zerohead…"
          }
        />
      </div>
    );
  }

  if (
    (connection.state === "reconnecting" ||
      connection.state === "disconnected") &&
    !companies
  ) {
    return (
      <div className="flex min-h-dvh items-center justify-center bg-[var(--bg)] px-4">
        <div className="w-full max-w-md space-y-3">
          <ErrorState
            title="Cannot reach the zerohead server"
            message={
              connection.state === "reconnecting"
                ? `Reconnecting (attempt ${connection.reconnectAttempt})… Make sure zerohead serve is running.`
                : "The server is currently unreachable."
            }
            onRetry={reconnectNow}
          />
          <div className="flex justify-center">
            <Button variant="ghost" size="sm" onClick={unpairLocal}>
              Use a different pairing code
            </Button>
          </div>
        </div>
      </div>
    );
  }

  if (companiesQuery.isLoading && !companies) {
    return (
      <div className="flex min-h-dvh items-center justify-center bg-[var(--bg)] px-4">
        <LoadingState label="Loading companies…" />
      </div>
    );
  }

  if (companiesQuery.isError && !companies) {
    return (
      <div className="flex min-h-dvh items-center justify-center bg-[var(--bg)] px-4">
        <div className="w-full max-w-md">
          <ErrorState
            title="Could not load companies"
            message={
              companiesQuery.error instanceof Error
                ? companiesQuery.error.message
                : "Unexpected error while loading companies."
            }
            onRetry={() => void companiesQuery.refetch()}
          />
        </div>
      </div>
    );
  }

  if (companies && companies.length === 0) {
    return <FirstCompanyPage />;
  }

  return (
    <Routes>
      <Route element={<AppShell companies={companies ?? []} />}>
        <Route index element={<Navigate to="/tasks" replace />} />
        <Route path="tasks" element={<TasksPage />} />
        <Route path="tasks/:taskId" element={<TaskDetailPage />} />
        <Route path="agents" element={<AgentsPage />} />
        <Route path="agents/:agentId" element={<AgentDetailPage />} />
        <Route path="runs" element={<RunsPage />} />
        <Route path="runs/:runId" element={<RunDetailPage />} />
        <Route path="projects" element={<ProjectsPage />} />
        <Route path="activity" element={<ActivityPage />} />
        <Route path="settings" element={<SettingsPage />} />
        <Route path="*" element={<Navigate to="/tasks" replace />} />
      </Route>
    </Routes>
  );
}

export function App() {
  const { token, connection } = useApi();

  return (
    <Routes>
      <Route path="/pair" element={<PairPage />} />
      <Route
        path="/*"
        element={
          !token || connection.state === "revoked" ? (
            <PairPage />
          ) : (
            <AuthenticatedWorkspace />
          )
        }
      />
    </Routes>
  );
}
