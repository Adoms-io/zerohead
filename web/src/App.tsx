import { lazy, Suspense, useEffect } from "react";
import { Navigate, useLocation, useNavigate, type RouteObject } from "react-router";
import { useCompanies } from "./api/hooks";
import { useApi } from "./api/provider";
import { hasPersonalSkills, hasStandaloneChat } from "./api/serverInfo";
import { AppShell } from "./components/AppShell";
import { RemoteProblemView } from "./components/RemoteProblemView";
import { Button, ErrorState, LoadingState } from "./components/ui";
import { formatErrorMessage } from "./lib/errors";
import { listRouteForDetailPath } from "./lib/routes";
import { FirstCompanyPage } from "./pages/FirstCompanyPage";
import { PairPage } from "./pages/PairPage";

// The hosted app's own screen. In the build served by the computer this is `null`, and the code
// is not part of the bundle.
const HostedProblemScreen = __ZEROHEAD_HOSTED__
  ? lazy(() => import("./hosted/ProblemScreen"))
  : null;

const HomePage = lazy(() =>
  import("./pages/HomePage").then((m) => ({ default: m.HomePage })),
);
const InboxPage = lazy(() =>
  import("./pages/InboxPage").then((m) => ({ default: m.InboxPage })),
);
const StandaloneChatPage = lazy(() =>
  import("./pages/StandaloneChatPage").then((m) => ({ default: m.StandaloneChatPage })),
);
const AssistantsPage = lazy(() =>
  import("./pages/AssistantsPage").then((m) => ({ default: m.AssistantsPage })),
);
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
const MediaPage = lazy(() =>
  import("./pages/MediaPage").then((m) => ({ default: m.MediaPage })),
);
const ProjectsPage = lazy(() =>
  import("./pages/ProjectsPage").then((m) => ({ default: m.ProjectsPage })),
);
const RoutinesPage = lazy(() =>
  import("./pages/RoutinesPage").then((m) => ({ default: m.RoutinesPage })),
);
const RoutineDetailPage = lazy(() =>
  import("./pages/RoutineDetailPage").then((m) => ({ default: m.RoutineDetailPage })),
);
const ActivityPage = lazy(() =>
  import("./pages/ActivityPage").then((m) => ({ default: m.ActivityPage })),
);
const SettingsPage = lazy(() =>
  import("./pages/SettingsPage").then((m) => ({ default: m.SettingsPage })),
);
const AgentToolsPage = lazy(() =>
  import("./pages/AgentToolsPage").then((m) => ({ default: m.AgentToolsPage })),
);
const MemoryLayout = lazy(() =>
  import("./components/memory/MemoryLayout").then((m) => ({
    default: m.MemoryLayout,
  })),
);
const AgentMemoryScope = lazy(() =>
  import("./components/memory/AgentMemoryScope").then((m) => ({
    default: m.AgentMemoryScope,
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
const SkillsPage = lazy(() =>
  import("./pages/SkillsPage").then((m) => ({
    default: m.SkillsPage,
  })),
);
const SkillDetailPage = lazy(() =>
  import("./pages/SkillDetailPage").then((m) => ({
    default: m.SkillDetailPage,
  })),
);

const ApprovalsPage = lazy(() =>
  import("./pages/ApprovalsPage").then((m) => ({ default: m.ApprovalsPage })),
);
const ApprovalDetailPage = lazy(() =>
  import("./pages/ApprovalDetailPage").then((m) => ({
    default: m.ApprovalDetailPage,
  })),
);
const ConnectorsPage = lazy(() =>
  import("./pages/ConnectorsPage").then((m) => ({ default: m.ConnectorsPage })),
);
const ConnectorDetailPage = lazy(() =>
  import("./pages/ConnectorDetailPage").then((m) => ({
    default: m.ConnectorDetailPage,
  })),
);
const SpendLayout = lazy(() =>
  import("./components/spending/SpendLayout").then((m) => ({
    default: m.SpendLayout,
  })),
);
const BudgetsPage = lazy(() =>
  import("./pages/BudgetsPage").then((m) => ({ default: m.BudgetsPage })),
);
const CostsPage = lazy(() =>
  import("./pages/CostsPage").then((m) => ({ default: m.CostsPage })),
);
const UsagePage = lazy(() =>
  import("./pages/UsagePage").then((m) => ({ default: m.UsagePage })),
);

/** The memory screens, under /memory and under an agent's own memory (`plan/14`). */
const memoryScreens = [
  {
    index: true,
    element: (
      <Suspense fallback={<RouteFallback />}>
        <MemoryPagesPage />
      </Suspense>
    ),
  },
  {
    path: "new",
    element: (
      <Suspense fallback={<RouteFallback />}>
        <MemoryNewPage />
      </Suspense>
    ),
  },
  {
    path: "page/*",
    element: (
      <Suspense fallback={<RouteFallback />}>
        <MemoryPageViewPage />
      </Suspense>
    ),
  },
  {
    path: "search",
    element: (
      <Suspense fallback={<RouteFallback />}>
        <MemorySearchPage />
      </Suspense>
    ),
  },
  {
    path: "changes",
    element: (
      <Suspense fallback={<RouteFallback />}>
        <MemoryChangesPage />
      </Suspense>
    ),
  },
  {
    path: "proposals",
    element: (
      <Suspense fallback={<RouteFallback />}>
        <MemoryProposalsPage />
      </Suspense>
    ),
  },
  {
    path: "skills",
    element: (
      <Suspense fallback={<RouteFallback />}>
        <SkillsPage />
      </Suspense>
    ),
  },
  {
    path: "skills/*",
    element: (
      <Suspense fallback={<RouteFallback />}>
        <SkillDetailPage />
      </Suspense>
    ),
  },
];

function RouteFallback() {
  return <LoadingState label="Loading screen…" />;
}

function AuthenticatedShell() {
  const {
    connection,
    activeCompanyId,
    setActiveCompanyId,
    reconnectNow,
    unpairLocal,
    hosted,
    isRemote,
    selectComputer,
  } = useApi();
  const location = useLocation();
  const navigate = useNavigate();
  const companiesQuery = useCompanies();
  const companies = companiesQuery.data;

  // Ensure an active company is selected whenever companies are available
  useEffect(() => {
    if (!companies) return;
    if (!companies.length) {
      if (activeCompanyId) setActiveCompanyId(null);
      return;
    }
    if (!activeCompanyId || !companies.some((c) => c.id === activeCompanyId)) {
      const first = companies[0];
      if (first) {
        setActiveCompanyId(first.id);
      }
    }
  }, [companies, activeCompanyId, setActiveCompanyId]);

  // Through Connect, until the computer answers: say what is happening, and why when it fails.
  // A stop (refused, unlinked, ...) always gets the whole screen, with what to do about it.
  if (
    HostedProblemScreen &&
    hosted &&
    (connection.state === "blocked" || (!companies && connection.state !== "connected"))
  ) {
    return (
      <Suspense fallback={<RouteFallback />}>
        <HostedProblemScreen />
      </Suspense>
    );
  }

  // Viewing a remembered remote computer through this computer's proxy: same rule, with
  // "Switch back to This computer" always available.
  if (
    isRemote &&
    (connection.state === "blocked" || (!companies && connection.state !== "connected"))
  ) {
    return <RemoteProblemView />;
  }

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
        <div className="w-full max-w-md space-y-3">
          <ErrorState
            title="Could not load companies"
            message={formatErrorMessage(
              companiesQuery.error,
              "Unexpected error while loading companies.",
            )}
            onRetry={() => void companiesQuery.refetch()}
          />
          {isRemote ? (
            <div className="flex justify-center">
              <Button
                variant="secondary"
                size="sm"
                onClick={() => {
                  selectComputer(null);
                  const listRoute = listRouteForDetailPath(location.pathname);
                  if (listRoute) void navigate(listRoute);
                }}
              >
                Switch back to This computer
              </Button>
            </div>
          ) : null}
        </div>
      </div>
    );
  }

  const zeroCompanyShellRoute =
    (hasPersonalSkills(connection.server) && /^\/skills(?:\/|$)/.test(location.pathname)) ||
    (hasStandaloneChat(connection.server) &&
      (location.pathname === "/chat" ||
        location.pathname.startsWith("/chat/") ||
        location.pathname === "/settings" ||
        location.pathname.startsWith("/settings/")));

  if (companies && companies.length === 0 && !zeroCompanyShellRoute) {
    return <FirstCompanyPage />;
  }

  return <AppShell companies={companies ?? []} />;
}

function AuthGate() {
  const { paired, connection, localConnection, activeRemoteId } = useApi();
  if (!paired || localConnection.state === "revoked" || connection.state === "revoked") {
    return <PairPage />;
  }
  return <AuthenticatedShell key={activeRemoteId ?? "local"} />;
}

export const appRoutes: RouteObject[] = [
  {
    path: "/pair",
    element: __ZEROHEAD_HOSTED__ ? <Navigate to="/" replace /> : <PairPage />,
  },
  {
    path: "/",
    element: <AuthGate />,
    children: [
      {
        index: true,
        element: (
          <Suspense fallback={<RouteFallback />}>
            <HomePage />
          </Suspense>
        ),
      },
      {
        path: "inbox",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <InboxPage />
          </Suspense>
        ),
      },
      {
        path: "skills",
        element: <Suspense fallback={<RouteFallback />}><SkillsPage /></Suspense>,
      },
      {
        path: "skills/*",
        element: <Suspense fallback={<RouteFallback />}><SkillDetailPage /></Suspense>,
      },
      {
        path: "chat",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <StandaloneChatPage />
          </Suspense>
        ),
      },
      {
        path: "chat/:chatId",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <StandaloneChatPage />
          </Suspense>
        ),
      },
      {
        path: "assistants",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <AssistantsPage />
          </Suspense>
        ),
      },
      {
        path: "assistants/:agentId",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <AssistantsPage />
          </Suspense>
        ),
      },
      {
        path: "assistants/:agentId/:threadId",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <AssistantsPage />
          </Suspense>
        ),
      },
      {
        path: "tasks",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <TasksPage />
          </Suspense>
        ),
      },
      {
        path: "tasks/:taskId",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <TaskDetailPage />
          </Suspense>
        ),
      },
      {
        path: "agents",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <AgentsPage />
          </Suspense>
        ),
      },
      {
        path: "agents/:agentId/memory",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <AgentMemoryScope />
          </Suspense>
        ),
        children: memoryScreens,
      },
      {
        path: "agents/:agentId",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <AgentDetailPage />
          </Suspense>
        ),
      },
      {
        path: "runs",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <RunsPage />
          </Suspense>
        ),
      },
      {
        path: "runs/:runId",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <RunDetailPage />
          </Suspense>
        ),
      },
      {
        path: "media",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <MediaPage />
          </Suspense>
        ),
      },
      {
        path: "projects",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <ProjectsPage />
          </Suspense>
        ),
      },
      {
        path: "routines",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <RoutinesPage />
          </Suspense>
        ),
      },
      {
        path: "routines/:routineId",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <RoutineDetailPage />
          </Suspense>
        ),
      },
      {
        path: "activity",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <ActivityPage />
          </Suspense>
        ),
      },
      {
        path: "settings",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <SettingsPage />
          </Suspense>
        ),
      },
      {
        path: "settings/agent-tools",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <AgentToolsPage />
          </Suspense>
        ),
      },
      {
        path: "settings/:section",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <SettingsPage />
          </Suspense>
        ),
      },
      {
        path: "memory",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <MemoryLayout />
          </Suspense>
        ),
        children: memoryScreens,
      },
      {
        path: "approvals",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <ApprovalsPage />
          </Suspense>
        ),
      },
      {
        path: "approvals/:approvalId",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <ApprovalDetailPage />
          </Suspense>
        ),
      },
      {
        path: "connectors",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <ConnectorsPage />
          </Suspense>
        ),
      },
      {
        path: "connectors/:connectorId",
        element: (
          <Suspense fallback={<RouteFallback />}>
            <ConnectorDetailPage />
          </Suspense>
        ),
      },
      {
        element: (
          <Suspense fallback={<RouteFallback />}>
            <SpendLayout />
          </Suspense>
        ),
        children: [
          {
            path: "budgets",
            element: (
              <Suspense fallback={<RouteFallback />}>
                <BudgetsPage />
              </Suspense>
            ),
          },
          {
            path: "budgets/costs",
            element: (
              <Suspense fallback={<RouteFallback />}>
                <CostsPage />
              </Suspense>
            ),
          },
          {
            path: "usage",
            element: (
              <Suspense fallback={<RouteFallback />}>
                <UsagePage />
              </Suspense>
            ),
          },
        ],
      },
      { path: "*", element: <Navigate to="/" replace /> },
    ],
  },
];
