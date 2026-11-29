import { lazy, Suspense, useEffect } from "react";
import { Navigate, Route, Routes } from "react-router";
import { useCompanies } from "./api/hooks";
import { useApi } from "./api/provider";
import { AppShell } from "./components/AppShell";
import { Button, ErrorState, LoadingState } from "./components/ui";
import { formatErrorMessage } from "./lib/errors";
import { FirstCompanyPage } from "./pages/FirstCompanyPage";
import { PairPage } from "./pages/PairPage";

const TasksPage = lazy(() =>
  import("./pages/TasksPage").then((m) => ({ default: m.TasksPage })),
);
const TaskDetailPage = lazy(() =>
  import("./pages/TaskDetailPage").then((m) => ({ default: m.TaskDetailPage })),
);
const AgentsPage = lazy(() =>
  import("./pages/AgentsPage").then((m) => ({ default: m.AgentsPage })),
);
const AgentDetailPage = lazy(() =>
  import("./pages/AgentDetailPage").then((m) => ({ default: m.AgentDetailPage })),
);
const RunsPage = lazy(() =>
  import("./pages/RunsPage").then((m) => ({ default: m.RunsPage })),
);
const RunDetailPage = lazy(() =>
  import("./pages/RunDetailPage").then((m) => ({ default: m.RunDetailPage })),
);
const ProjectsPage = lazy(() =>
  import("./pages/ProjectsPage").then((m) => ({ default: m.ProjectsPage })),
);
const ActivityPage = lazy(() =>
  import("./pages/ActivityPage").then((m) => ({ default: m.ActivityPage })),
);
const SettingsPage = lazy(() =>
  import("./pages/SettingsPage").then((m) => ({ default: m.SettingsPage })),
);
const MemoryLayout = lazy(() =>
  import("./components/memory/MemoryLayout").then((m) => ({
    default: m.MemoryLayout,
  })),
);
const MemoryPagesPage = lazy(() =>
  import("./pages/MemoryPagesPage").then((m) => ({ default: m.MemoryPagesPage })),
);
const MemoryNewPage = lazy(() =>
  import("./pages/MemoryNewPage").then((m) => ({ default: m.MemoryNewPage })),
);
const MemoryPageViewPage = lazy(() =>
  import("./pages/MemoryPageViewPage").then((m) => ({
    default: m.MemoryPageViewPage,
  })),
);
const MemorySearchPage = lazy(() =>
  import("./pages/MemorySearchPage").then((m) => ({ default: m.MemorySearchPage })),
);
const MemoryChangesPage = lazy(() =>
  import("./pages/MemoryChangesPage").then((m) => ({
    default: m.MemoryChangesPage,
  })),
);
const MemoryProposalsPage = lazy(() =>
  import("./pages/MemoryProposalsPage").then((m) => ({
    default: m.MemoryProposalsPage,
  })),
);

function RouteFallback() {
  return <LoadingState label="Loading screen…" />;
}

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

  // Only show full-screen loading on first connect before companies are loaded;
  // subsequent reconnects keep the shell and active screen mounted.
  if (
    !companies &&
    (connection.state === "connecting" || connection.state === "authenticating")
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
            message={formatErrorMessage(
              companiesQuery.error,
              "Unexpected error while loading companies.",
            )}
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
        <Route
          path="tasks"
          element={
            <Suspense fallback={<RouteFallback />}>
              <TasksPage />
            </Suspense>
          }
        />
        <Route
          path="tasks/:taskId"
          element={
            <Suspense fallback={<RouteFallback />}>
              <TaskDetailPage />
            </Suspense>
          }
        />
        <Route
          path="agents"
          element={
            <Suspense fallback={<RouteFallback />}>
              <AgentsPage />
            </Suspense>
          }
        />
        <Route
          path="agents/:agentId"
          element={
            <Suspense fallback={<RouteFallback />}>
              <AgentDetailPage />
            </Suspense>
          }
        />
        <Route
          path="runs"
          element={
            <Suspense fallback={<RouteFallback />}>
              <RunsPage />
            </Suspense>
          }
        />
        <Route
          path="runs/:runId"
          element={
            <Suspense fallback={<RouteFallback />}>
              <RunDetailPage />
            </Suspense>
          }
        />
        <Route
          path="projects"
          element={
            <Suspense fallback={<RouteFallback />}>
              <ProjectsPage />
            </Suspense>
          }
        />
        <Route
          path="activity"
          element={
            <Suspense fallback={<RouteFallback />}>
              <ActivityPage />
            </Suspense>
          }
        />
        <Route
          path="settings"
          element={
            <Suspense fallback={<RouteFallback />}>
              <SettingsPage />
            </Suspense>
          }
        />
        <Route
          path="memory"
          element={
            <Suspense fallback={<RouteFallback />}>
              <MemoryLayout />
            </Suspense>
          }
        >
          <Route
            index
            element={
              <Suspense fallback={<RouteFallback />}>
                <MemoryPagesPage />
              </Suspense>
            }
          />
          <Route
            path="new"
            element={
              <Suspense fallback={<RouteFallback />}>
                <MemoryNewPage />
              </Suspense>
            }
          />
          <Route
            path="page/*"
            element={
              <Suspense fallback={<RouteFallback />}>
                <MemoryPageViewPage />
              </Suspense>
            }
          />
          <Route
            path="search"
            element={
              <Suspense fallback={<RouteFallback />}>
                <MemorySearchPage />
              </Suspense>
            }
          />
          <Route
            path="changes"
            element={
              <Suspense fallback={<RouteFallback />}>
                <MemoryChangesPage />
              </Suspense>
            }
          />
          <Route
            path="proposals"
            element={
              <Suspense fallback={<RouteFallback />}>
                <MemoryProposalsPage />
              </Suspense>
            }
          />
        </Route>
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
