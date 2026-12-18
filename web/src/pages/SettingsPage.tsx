import { lazy, Suspense, useEffect, type ComponentType } from "react";
import { Link, Navigate, useLocation, useParams } from "react-router";
import {
  Bell,
  Building2,
  Cpu,
  Laptop,
  SlidersHorizontal,
} from "lucide-react";
import { useCompanies } from "../api/hooks";
import { useApi } from "../api/provider";
import {
  hasAllConnectors,
  hasComposio,
  hasComposioDirect,
  hasFallbackModels,
  hasHarnesses,
  hasHireWithoutApproval,
  hasInstanceSettings,
  hasOpenRouter,
  hasOwnInstructions,
  hasSkills,
  hasSubagentControl,
  hasTemplates,
  hasWorktrees,
} from "../api/serverInfo";
import { ChatBridgeCard } from "../components/ChatBridgeCard";
import { CompanySkillsApprovalCard } from "../components/CompanySkillsApprovalCard";
import { ComposioCard } from "../components/ComposioCard";
import { ConcurrencyCard } from "../components/ConcurrencyCard";
import { ConnectorsForAgentsCard } from "../components/ConnectorsForAgentsCard";
import { DefaultFallbackCard } from "../components/DefaultFallbackCard";
import { ExportCompanyCard } from "../components/ExportCompanyCard";
import { HiringCard } from "../components/HiringCard";
import { NotificationsCard } from "../components/NotificationsCard";
import { OpenRouterCard } from "../components/OpenRouterCard";
import { OtherComputersCard } from "../components/OtherComputersCard";
import { OutsideToolsCard } from "../components/OutsideToolsCard";
import { OwnInstructionsCard } from "../components/OwnInstructionsCard";
import { PairDeviceCard } from "../components/PairDeviceCard";
import { RemoteAccessCard } from "../components/RemoteAccessCard";
import { SubAgentControlCard } from "../components/SubAgentControlCard";
import { ThemeCard } from "../components/ThemeCard";
import { UpdatesCard } from "../components/UpdatesCard";
import { WorkspaceSettingsCard } from "../components/WorkspaceSettingsCard";
import { useHosted } from "../hosted/context";
import {
  parseSettingsSection,
  sectionForSettingsHash,
  SETTINGS_PATHS,
  SETTINGS_SECTIONS,
  settingsSectionMeta,
  type SettingsSection,
} from "../lib/settings";
import { AgentToolsSummaryCard } from "./settings/AgentToolsSummaryCard";
import {
  ConnectionCard,
  PairedDevicesCard,
  ThisDeviceCard,
} from "./settings/ConnectionCards";

// The hosted app's own card. In the build the computer serves this is `null`, and the code is not
// part of the bundle.
const NewsByEmailCard = __ZEROHEAD_HOSTED__
  ? lazy(() => import("../hosted/marketing").then((m) => ({ default: m.NewsByEmailCard })))
  : null;

const SECTION_ICONS: Record<SettingsSection, ComponentType<{ className?: string; "aria-hidden"?: boolean }>> = {
  general: SlidersHorizontal,
  company: Building2,
  tools: Cpu,
  notifications: Bell,
  devices: Laptop,
};

export interface SettingsPageProps {
  /** Overrides the URL `:section` param when mounting a specific section directly. */
  section?: SettingsSection;
}

export function SettingsPage({ section: propSection }: SettingsPageProps = {}) {
  const { connection, activeCompanyId, isRemote } = useApi();
  const hosted = useHosted();
  const companiesQuery = useCompanies();
  const params = useParams<{ section?: string }>();
  const location = useLocation();

  const legacyTarget =
    !propSection && !params.section ? sectionForSettingsHash(location.hash) : null;
  const parsedParam = params.section ? parseSettingsSection(params.section) : null;
  const activeSection: SettingsSection = propSection ?? parsedParam ?? "general";

  // Scroll anchored cards into view on deep links (e.g. /settings/tools#composio).
  // Skip while redirecting a legacy `/settings#<hash>` URL so scroll runs after mount.
  useEffect(() => {
    if (legacyTarget || !location.hash) return;
    const id = location.hash.slice(1);
    if (!id) return;
    const scrollTarget = () => {
      document.getElementById(id)?.scrollIntoView?.({ block: "start" });
    };
    scrollTarget();
    const frame =
      typeof window !== "undefined" && typeof window.requestAnimationFrame === "function"
        ? window.requestAnimationFrame(scrollTarget)
        : null;
    return () => {
      if (frame !== null && typeof window.cancelAnimationFrame === "function") {
        window.cancelAnimationFrame(frame);
      }
    };
  }, [activeSection, location.hash, legacyTarget]);

  if (legacyTarget) {
    return <Navigate to={`/settings/${legacyTarget}${location.hash}`} replace />;
  }

  if (!propSection && params.section && !parsedParam) {
    return <Navigate to={SETTINGS_PATHS.general} replace />;
  }

  const companies = companiesQuery.data;
  const hasCompanies =
    companies !== undefined ? companies.length > 0 : activeCompanyId !== null;
  const activeCompany =
    (companies ?? []).find((company) => company.id === activeCompanyId) ?? null;

  const visibleSections = hasCompanies
    ? SETTINGS_SECTIONS
    : SETTINGS_SECTIONS.filter((item) => item.id !== "company");

  const meta = settingsSectionMeta(activeSection);
  const subtitle =
    activeSection === "company" && activeCompany
      ? `Policies, defaults and bundles for ${activeCompany.name}.`
      : meta.description;

  const server = connection.server;
  const hasAutonomyCards =
    hasOwnInstructions(server) ||
    hasHireWithoutApproval(server) ||
    hasSkills(server) ||
    hasComposioDirect(server) ||
    hasAllConnectors(server) ||
    hasSubagentControl(server);
  const hasExecutionCards =
    hasWorktrees(server) || hasFallbackModels(server) || hasTemplates(server);
  const hasToolsCards =
    hasHarnesses(server) || hasOpenRouter(server) || hasComposio(server);

  return (
    <div className="settings-page" data-testid="settings-page" data-section={activeSection}>
      <div className="settings-shell">
        <header className="settings-header">
          <h1 className="say">Settings</h1>
          <p className="sub">{subtitle}</p>
        </header>

        <div className="settings-grid">
          <nav className="settings-nav" aria-label="Settings sections">
            {visibleSections.map((item) => {
              const Icon = SECTION_ICONS[item.id];
              const isActive = item.id === activeSection;
              return (
                <Link
                  key={item.id}
                  to={item.path}
                  aria-current={isActive ? "page" : undefined}
                  className="settings-nav-item"
                >
                  <Icon className="settings-nav-icon" aria-hidden={true} />
                  <span className="settings-nav-text">
                    <span className="settings-nav-label">{item.label}</span>
                    {item.id === "company" && activeCompany ? (
                      <span className="settings-nav-sub">{activeCompany.name}</span>
                    ) : null}
                  </span>
                </Link>
              );
            })}
          </nav>

          <div className="settings-content">
            {activeSection === "general" ? (
              <div className="settings-cards">
                <ThemeCard />
                {hasInstanceSettings(server) ? <ConcurrencyCard /> : null}
                <UpdatesCard />
                {/* The account's own choice, at the service: a device paired with a code has no account. */}
                {NewsByEmailCard && hosted?.account ? (
                  <Suspense fallback={null}>
                    <NewsByEmailCard />
                  </Suspense>
                ) : null}
              </div>
            ) : null}

            {activeSection === "company" ? (
              !hasCompanies ? (
                <div className="settings-empty" data-testid="settings-no-company">
                  <p>
                    Company policies apply once you create a company. Your install-wide tools,
                    notifications and devices stay available here.
                  </p>
                  <div className="settings-empty-actions">
                    <Link to={SETTINGS_PATHS.general} className="settings-empty-link">
                      Back to General
                    </Link>
                    <Link to="/" className="settings-empty-link">
                      Create a company
                    </Link>
                  </div>
                </div>
              ) : !activeCompanyId ? null : !hasAutonomyCards && !hasExecutionCards ? (
                <div className="settings-empty" data-testid="settings-company-unsupported">
                  <p>
                    This computer&apos;s zerohead is older than this app and has no company-wide
                    policy settings yet.
                  </p>
                </div>
              ) : (
                <>
                  {hasAutonomyCards ? (
                    <section className="settings-group" aria-labelledby="settings-group-autonomy">
                      <p id="settings-group-autonomy" className="settings-group-label">
                        Autonomy and approvals
                      </p>
                      <div className="settings-cards">
                        <OwnInstructionsCard />
                        <HiringCard />
                        <CompanySkillsApprovalCard />
                        <SubAgentControlCard />
                        <ConnectorsForAgentsCard />
                        <OutsideToolsCard />
                      </div>
                    </section>
                  ) : null}

                  {hasExecutionCards ? (
                    <section className="settings-group" aria-labelledby="settings-group-execution">
                      <p id="settings-group-execution" className="settings-group-label">
                        Workspaces, models and export
                      </p>
                      <div className="settings-cards">
                        <WorkspaceSettingsCard />
                        <DefaultFallbackCard />
                        <ExportCompanyCard />
                      </div>
                    </section>
                  ) : null}
                </>
              )
            ) : null}

            {activeSection === "tools" ? (
              hasToolsCards ? (
                <div className="settings-cards">
                  <AgentToolsSummaryCard />
                  <OpenRouterCard />
                  <ComposioCard />
                </div>
              ) : (
                <div className="settings-empty" data-testid="settings-tools-unsupported">
                  <p>
                    This computer&apos;s zerohead is older than this app and does not report agent
                    tools, OpenRouter or Composio settings yet.
                  </p>
                </div>
              )
            ) : null}

            {activeSection === "notifications" ? (
              <div className="settings-cards">
                <NotificationsCard />
                <ChatBridgeCard />
              </div>
            ) : null}

            {activeSection === "devices" ? (
              <div className="settings-cards">
                <ConnectionCard />
                <ThisDeviceCard />
                {hosted || isRemote ? null : <PairDeviceCard />}
                <RemoteAccessCard />
                <OtherComputersCard />
                <PairedDevicesCard />
              </div>
            ) : null}
          </div>
        </div>
      </div>
    </div>
  );
}
