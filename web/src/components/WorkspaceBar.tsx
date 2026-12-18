import { useEffect, useRef, useState } from "react";
import { ChevronRight, NotebookPen, Plus, Search } from "lucide-react";
import { Link, useLocation, useNavigate } from "react-router";
import { useCreateTask, useProjects, useTaskTeams } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasAgentProjects, hasAssistants, hasQuickCapture, hasSkills, hasStandaloneChat } from "../api/serverInfo";
import type { Agent, CompanyId, Task } from "../api/types";
import { SETTINGS_SECTIONS } from "../lib/settings";
import { visibleMoreItems } from "./MoreMenu";
import { QuickCaptureSheet } from "./capture/QuickCaptureSheet";
import { Sheet } from "./Sheet";
import { TaskCreateSheet } from "./TaskCreateForm";

interface Destination {
  label: string;
  to: string;
}

interface WorkspaceBarProps {
  companyId: CompanyId | null;
  companyName: string | undefined;
  navigation: Destination[];
  agents: Agent[];
  tasks: Task[];
}

/** Search the current computer's enabled screens and the active company's cached work. */
export function WorkspaceBar({ companyId, companyName, navigation, agents, tasks }: WorkspaceBarProps) {
  const { connection } = useApi();
  const { pathname } = useLocation();
  const [dialog, setDialog] = useState<"search" | "task" | "capture" | null>(null);
  const [query, setQuery] = useState("");
  const server = connection.server;
  const canCapture = !!companyId && hasQuickCapture(server);
  const destinations = [
    ...(companyId ? navigation : []),
    ...(hasStandaloneChat(server) ? [{ to: "/chat", label: "Chat" }] : []),
    ...visibleMoreItems(server, !!companyId),
    ...(companyId ? [{ to: "/runs", label: "Runs" }] : []),
  ];
  const current = destinations.find(
    ({ to }) =>
      pathname === to || pathname.startsWith(to + "/") || (to === "/budgets" && pathname === "/usage"),
  );
  // These sheets can open from a keyboard shortcut as well as a button.
  const opener = useRef<HTMLElement | null>(null);
  function open(mode: "search" | "task" | "capture") {
    const active = document.activeElement;
    opener.current = active instanceof HTMLElement ? active : null;
    setQuery("");
    setDialog(mode);
  }

  function close(navigating = false) {
    if (navigating) opener.current = null;
    setDialog(null);
  }

  useEffect(() => {
    if (dialog === null) {
      opener.current?.focus({ preventScroll: true });
      opener.current = null;
    }
  }, [dialog]);

  useEffect(() => {
    function shortcut(event: KeyboardEvent) {
      const modifier = event.ctrlKey || event.metaKey;
      const search = modifier && event.key.toLowerCase() === "k";
      const capture = canCapture && !event.altKey && !event.shiftKey &&
        (modifier ? event.key === "." : event.key.toLowerCase() === "c");
      if ((!search && !capture) || event.defaultPrevented || event.repeat || event.isComposing) return;
      if (document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"]')) return;
      if (capture && document.querySelector('[role="listbox"], [role="combobox"]:not([aria-expanded="false"])')) return;
      if (capture && !modifier) {
        const active = document.activeElement;
        if (
          active?.closest("input, textarea, select, [contenteditable]") ||
          (active instanceof HTMLElement && active.isContentEditable)
        ) return;
      }
      event.preventDefault();
      open(search ? "search" : "capture");
    }
    window.addEventListener("keydown", shortcut);
    return () => window.removeEventListener("keydown", shortcut);
  }, [canCapture]);

  function results() {
    const term = query.trim().toLowerCase();
    const pages: Destination[] = [
      ...destinations,
      ...SETTINGS_SECTIONS.filter((s) => companyId || s.scope !== "company").map((s) => ({
        to: s.path,
        label: "Settings / " + s.label,
      })),
      ...(companyId
        ? [
            ...(hasSkills(server) ? [{ to: "/memory/skills", label: "Skills" }] : []),
            { to: "/memory/changes", label: "Memory changes" },
            { to: "/memory/proposals", label: "Memory proposals" },
            { to: "/budgets/costs", label: "Costs" },
            { to: "/usage", label: "Usage" },
          ]
        : []),
    ];
    const groups: [string, Destination[]][] = [["Screens", pages]];
    if (companyId) {
      groups.push(
        [
          "Agents",
          agents.map((a) => ({
            to: (a.independent && hasAssistants(server) ? "/assistants/" : "/agents/") + a.id,
            label: a.name,
          })),
        ],
        [
          "Tasks",
          tasks
            .filter((t) => t.kind !== "chat")
            .map((t) => ({
              to: "/tasks/" + t.id,
              label: "#" + t.number + " " + t.title,
            })),
        ],
      );
    }
    const matches = groups.map(([title, items]) => {
      const found = items.filter((item) => item.label.toLowerCase().includes(term));
      if (!found.length) return null;
      return (
        <section key={title}>
          <h3>{title}</h3>
          {found.map(({ label, to }) => (
            <Link key={to} to={to} onClick={() => close(true)}>
              {label}
              <ChevronRight className="icon" aria-hidden="true" />
            </Link>
          ))}
        </section>
      );
    });
    return matches.some(Boolean) ? matches : <p role="status">No matches found.</p>;
  }

  return (
    <header className="workspace-bar">
      <div className="workspace-where">
        <strong>{companyName ?? "zerohead"}</strong>
        {current ? (
          <span>
            <span className="divider"> / </span>
            {current.label}
          </span>
        ) : null}
      </div>
      <button
        type="button"
        className="btn btn-plain"
        aria-label="Search workspace"
        aria-keyshortcuts="Control+k Meta+k"
        onClick={() => open("search")}
      >
        <Search className="icon" aria-hidden="true" />
        <span>Search</span>
      </button>
      {canCapture && (
        <button type="button" className="btn btn-plain" aria-label="Capture"
          aria-keyshortcuts="Control+. Meta+. c" onClick={() => open("capture")}>
          <NotebookPen className="icon" aria-hidden="true" />
          <span>Capture</span>
        </button>
      )}
      {companyId ? (
        <button type="button" className="btn workspace-create" onClick={() => open("task")}>
          <Plus className="icon" aria-hidden="true" />
          New task
        </button>
      ) : null}
      {dialog === "capture" && canCapture && companyId && (
        <QuickCaptureSheet key={companyId} companyId={companyId} agents={agents} close={close} />
      )}
      {dialog === "search" ? (
        <Sheet open title="Search workspace" onOpenChange={() => close()}>
          <div className="workspace-results">
            <input
              autoFocus
              type="search"
              aria-label="Find a screen, agent or task"
              placeholder="Find a screen, agent or task"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
            {results()}
          </div>
        </Sheet>
      ) : null}
      {dialog === "task" && companyId ? (
        <WorkspaceTask companyId={companyId} agents={agents} tasks={tasks} close={close} />
      ) : null}
    </header>
  );
}

function WorkspaceTask({
  companyId,
  agents,
  tasks,
  close,
}: Pick<WorkspaceBarProps, "agents" | "tasks"> & {
  companyId: CompanyId;
  close: (navigating?: boolean) => void;
}) {
  const { connection } = useApi();
  const navigate = useNavigate();
  const create = useCreateTask();
  const projects = useProjects(companyId);
  const teams = useTaskTeams(companyId);
  return (
    <TaskCreateSheet
      title="New task"
      companyId={companyId}
      agents={agents}
      tasks={tasks}
      projects={projects.data ?? []}
      teams={teams}
      canAttachProjects={hasAgentProjects(connection.server)}
      submitting={create.isPending}
      onSubmit={(params) => create.mutateAsync(params)}
      onCreated={(task) => {
        close(true);
        void navigate("/tasks/" + task.id);
      }}
      onCancel={() => close()}
    />
  );
}
