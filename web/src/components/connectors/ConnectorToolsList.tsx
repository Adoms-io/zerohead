import { useMemo, useState } from "react";
import { Info } from "lucide-react";
import type { Connector, ConnectorToolInfo } from "../../api/types";
import { sortToolsReadOnlyFirst } from "../../lib/composio";
import { capOutsideText, needsApproval } from "../../lib/connectors";
import { Button, Input } from "../ui";

export const TOOLS_PREVIEW_LIMIT = 12;

export interface ConnectorToolsListProps {
  connector: Connector;
  tools: readonly ConnectorToolInfo[];
  supportsToolControls: boolean;
  outsideCallsOff: boolean;
  approvalPending: boolean;
  updatePending: boolean;
  onToggleApproval: (tool: string, next: boolean) => void | Promise<void>;
  onRequireAllApproval: () => void | Promise<void>;
  onSetDisabledTools: (disabledTools: string[]) => void | Promise<void>;
  filterLabel?: string;
}

export function ConnectorToolsList({
  connector,
  tools,
  supportsToolControls,
  outsideCallsOff,
  approvalPending,
  updatePending,
  onToggleApproval,
  onRequireAllApproval,
  onSetDisabledTools,
  filterLabel = "Filter tools",
}: ConnectorToolsListProps) {
  const [filter, setFilter] = useState("");
  const [showAllDescriptions, setShowAllDescriptions] = useState(false);
  const [expandedTools, setExpandedTools] = useState<ReadonlySet<string>>(() => new Set());
  const [showAllRead, setShowAllRead] = useState(false);
  const [showAllWrite, setShowAllWrite] = useState(false);

  const sorted = useMemo(() => sortToolsReadOnlyFirst(tools), [tools]);
  const disabledSet = useMemo(
    () => new Set(connector.disabled_tools ?? []),
    [connector.disabled_tools],
  );

  const allReadTools = useMemo(() => sorted.filter((t) => t.read_only === true), [sorted]);
  const allWriteTools = useMemo(() => sorted.filter((t) => t.read_only !== true), [sorted]);

  const query = filter.trim().toLowerCase();
  const filteredRead = useMemo(() => {
    if (!query) return allReadTools;
    return allReadTools.filter(
      (t) => t.name.toLowerCase().includes(query) || t.description.toLowerCase().includes(query),
    );
  }, [allReadTools, query]);

  const filteredWrite = useMemo(() => {
    if (!query) return allWriteTools;
    return allWriteTools.filter(
      (t) => t.name.toLowerCase().includes(query) || t.description.toLowerCase().includes(query),
    );
  }, [allWriteTools, query]);

  const allToolNames = useMemo(() => sorted.map((t) => t.name), [sorted]);
  const disabledInCatalogCount = useMemo(
    () => sorted.filter((t) => disabledSet.has(t.name)).length,
    [sorted, disabledSet],
  );
  const enabledCount = sorted.length - disabledInCatalogCount;

  function toggleDescription(name: string) {
    setExpandedTools((prev) => {
      const next = new Set(prev);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return next;
    });
  }

  function setSingleToolEnabled(name: string, enabled: boolean) {
    const next = new Set(disabledSet);
    if (enabled) next.delete(name);
    else next.add(name);
    void onSetDisabledTools(Array.from(next).sort());
  }

  function setSectionEnabled(sectionTools: readonly ConnectorToolInfo[], enabled: boolean) {
    const next = new Set(disabledSet);
    for (const tool of sectionTools) {
      if (enabled) next.delete(tool.name);
      else next.add(tool.name);
    }
    void onSetDisabledTools(Array.from(next).sort());
  }

  const hasReadSection = allReadTools.length > 0 && filteredRead.length > 0;
  const hasWriteSection = allWriteTools.length > 0 && filteredWrite.length > 0;
  const hasAnyVisible = hasReadSection || hasWriteSection;

  const renderSection = (
    kind: "read" | "write",
    title: string,
    allSectionTools: readonly ConnectorToolInfo[],
    filteredSectionTools: readonly ConnectorToolInfo[],
    showAll: boolean,
    setShowAll: React.Dispatch<React.SetStateAction<boolean>>,
  ) => {
    const isCollapsed = !query && !showAll && filteredSectionTools.length > TOOLS_PREVIEW_LIMIT;
    const visible = isCollapsed
      ? filteredSectionTools.slice(0, TOOLS_PREVIEW_LIMIT)
      : filteredSectionTools;
    const enabledInSection = allSectionTools.filter((t) => !disabledSet.has(t.name)).length;
    const allEnabled = enabledInSection === allSectionTools.length;
    const allDisabled = enabledInSection === 0;

    return (
      <section aria-label={title} className="space-y-2" data-testid={`connector-tools-${kind}`}>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-xs font-semibold tracking-wide text-[var(--text-secondary)] uppercase">
              {title}
            </h3>
            <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 text-xs text-[var(--text-muted)] tabular-nums">
              {supportsToolControls
                ? `${enabledInSection} / ${allSectionTools.length} enabled`
                : `${filteredSectionTools.length}`}
            </span>
          </div>
          {supportsToolControls ? (
            <div className="flex flex-wrap items-center gap-1.5">
              <Button
                size="sm"
                variant="ghost"
                disabled={allEnabled || updatePending}
                onClick={() => setSectionEnabled(allSectionTools, true)}
              >
                Enable all
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={allDisabled || updatePending}
                onClick={() => setSectionEnabled(allSectionTools, false)}
              >
                Disable all
              </Button>
            </div>
          ) : null}
        </div>

        <ul
          aria-label={title}
          className="grid grid-cols-1 gap-2 sm:grid-cols-2 xl:grid-cols-3"
        >
          {visible.map((tool) => {
            const isEnabled = !disabledSet.has(tool.name);
            const needs = needsApproval(connector.approval, tool.name);
            const descOpen = showAllDescriptions || expandedTools.has(tool.name);
            return (
              <li
                key={tool.name}
                data-testid="connector-tool"
                className={`flex flex-col justify-between gap-2 rounded-xl border border-[var(--border)] p-3 ${
                  supportsToolControls && !isEnabled
                    ? "bg-[var(--surface-subtle)] opacity-70"
                    : "bg-[var(--surface)]"
                }`}
              >
                <div className="flex items-start justify-between gap-2">
                  <div className="flex min-w-0 flex-wrap items-center gap-1.5 pt-1">
                    <span className="font-mono text-xs font-medium break-all text-[var(--text)]">
                      {tool.name}
                    </span>
                    {supportsToolControls && !isEnabled ? (
                      <span className="rounded bg-[var(--surface)] px-1.5 py-0.5 text-[11px] font-medium text-[var(--text-muted)]">
                        Disabled
                      </span>
                    ) : null}
                  </div>
                  <div className="flex shrink-0 items-center gap-1">
                    <button
                      type="button"
                      aria-expanded={descOpen}
                      aria-label={`Description for ${tool.name}`}
                      onClick={() => toggleDescription(tool.name)}
                      className="inline-flex min-h-11 min-w-11 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--surface-subtle)] hover:text-[var(--text)] sm:min-h-8 sm:min-w-8"
                    >
                      <Info className="h-4 w-4" aria-hidden="true" />
                    </button>
                    {supportsToolControls ? (
                      <label className="inline-flex min-h-11 min-w-11 cursor-pointer items-center justify-end gap-1.5 text-xs text-[var(--text-secondary)] sm:min-h-8 sm:min-w-0">
                        <input
                          type="checkbox"
                          role="switch"
                          className="h-5 w-9 cursor-pointer accent-[var(--accent-solid)]"
                          aria-label={`Enable ${tool.name}`}
                          checked={isEnabled}
                          disabled={updatePending}
                          onChange={(event) => setSingleToolEnabled(tool.name, event.target.checked)}
                        />
                        <span>Enable</span>
                      </label>
                    ) : null}
                  </div>
                </div>

                <div className="border-t border-[var(--border)] pt-2">
                  <label className="inline-flex min-h-11 cursor-pointer items-center gap-2 text-xs text-[var(--text-secondary)] sm:min-h-8">
                    <input
                      type="checkbox"
                      role="switch"
                      className="h-5 w-9 shrink-0 cursor-pointer accent-[var(--accent-solid)]"
                      aria-label={`Needs my approval: ${tool.name}`}
                      checked={outsideCallsOff ? false : needs}
                      disabled={approvalPending || outsideCallsOff}
                      onChange={(event) => void onToggleApproval(tool.name, event.target.checked)}
                    />
                    <span className="leading-snug">
                      {outsideCallsOff
                        ? "Off for every tool while Ask me before outside tool calls is off"
                        : "Needs approval"}
                    </span>
                  </label>
                </div>

                {descOpen ? (
                  <p className="border-t border-[var(--border)] pt-2 text-xs break-words text-[var(--text-muted)]">
                    {capOutsideText(tool.description) || "No description."}
                  </p>
                ) : null}
              </li>
            );
          })}
        </ul>

        {!query && filteredSectionTools.length > TOOLS_PREVIEW_LIMIT ? (
          <Button
            size="sm"
            variant="ghost"
            aria-expanded={showAll}
            onClick={() => setShowAll((v) => !v)}
          >
            {showAll
              ? "Show fewer"
              : `Show all ${filteredSectionTools.length} ${kind === "read" ? "read" : "write"} tools`}
          </Button>
        ) : null}
      </section>
    );
  };

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center gap-2">
        {sorted.length > 5 ? (
          <div className="min-w-[12rem] flex-1">
            <Input
              aria-label={filterLabel}
              placeholder="Filter tools by name or description"
              className="min-h-11 text-base"
              value={filter}
              onChange={(event) => setFilter(event.target.value)}
            />
          </div>
        ) : null}
        <Button
          size="sm"
          variant="secondary"
          aria-pressed={showAllDescriptions}
          onClick={() => setShowAllDescriptions((v) => !v)}
        >
          {showAllDescriptions ? "Hide descriptions" : "Show descriptions"}
        </Button>
        {supportsToolControls && sorted.length > 0 ? (
          <>
            <Button
              size="sm"
              variant="secondary"
              disabled={disabledInCatalogCount === 0 || updatePending}
              onClick={() => void onSetDisabledTools([])}
            >
              Enable all tools
            </Button>
            <Button
              size="sm"
              variant="secondary"
              disabled={enabledCount === 0 || updatePending}
              onClick={() => void onSetDisabledTools(allToolNames)}
            >
              Disable all tools
            </Button>
          </>
        ) : null}
        {connector.approval.type !== "always" ? (
          <Button
            size="sm"
            variant="ghost"
            disabled={updatePending}
            onClick={() => void onRequireAllApproval()}
          >
            Require approval for every tool
          </Button>
        ) : null}
      </div>

      {hasAnyVisible ? (
        <div className="space-y-4">
          {hasReadSection
            ? renderSection(
                "read",
                "Read tools",
                allReadTools,
                filteredRead,
                showAllRead,
                setShowAllRead,
              )
            : null}
          {hasWriteSection
            ? renderSection(
                "write",
                "Write tools",
                allWriteTools,
                filteredWrite,
                showAllWrite,
                setShowAllWrite,
              )
            : null}
        </div>
      ) : (
        <p className="text-xs text-[var(--text-muted)]">No matching tools.</p>
      )}
    </div>
  );
}
