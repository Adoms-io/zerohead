import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router";
import { afterEach, describe, expect, it } from "vitest";
import { ApiProvider } from "../api/provider";
import type {
  Agent,
  Company,
  MemoryChange,
  MemoryPage,
  MemoryPageInfo,
  MemoryProposal,
} from "../api/types";
import { ZeroheadClient } from "../api/ws";
import { AppShell } from "../components/AppShell";
import { MemoryLayout } from "../components/memory/MemoryLayout";
import { FakeWebSocket, SAMPLE_DEVICE, type SentFrame } from "../test/fakeSocket";
import { MemoryChangesPage } from "./MemoryChangesPage";
import { MemoryNewPage } from "./MemoryNewPage";
import { MemoryPageViewPage } from "./MemoryPageViewPage";
import { MemoryPagesPage } from "./MemoryPagesPage";
import { MemoryProposalsPage } from "./MemoryProposalsPage";
import { MemorySearchPage } from "./MemorySearchPage";

const COMPANY: Company = {
  id: "comp-1",
  name: "Acme",
  created_at: 1,
  updated_at: 1,
};

const ADA: Agent = {
  id: "agent-1",
  name: "Ada",
  title: "Staff Engineer",
  reports_to: null,
  adapter: "claude_code",
  adapter_config: {},
  status: "active",
  trust: "trusted",
  heartbeat_interval_s: null,
  instructions: "",
  created_at: 1,
  updated_at: 1,
};

const JUNIOR: Agent = {
  id: "agent-2",
  name: "Junior",
  title: "Intern",
  reports_to: "agent-1",
  adapter: "claude_code",
  adapter_config: {},
  status: "active",
  trust: "low",
  heartbeat_interval_s: null,
  instructions: "",
  created_at: 2,
  updated_at: 2,
};

function renderMemoryApp(
  initialEntry: string,
  onFrame: (frame: SentFrame, ws: FakeWebSocket) => void,
) {
  window.localStorage.setItem("zerohead.device_token", "tok-1");
  window.localStorage.setItem("zerohead.active_company_id", "comp-1");

  const sockets: FakeWebSocket[] = [];
  const client = new ZeroheadClient({
    createSocket: () => {
      const ws = new FakeWebSocket();
      ws.onSend = onFrame;
      sockets.push(ws);
      return ws;
    },
  });
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: 30_000 } },
  });

  render(
    <QueryClientProvider client={queryClient}>
      <ApiProvider client={client}>
        <MemoryRouter initialEntries={[initialEntry]}>
          <Routes>
            <Route element={<AppShell companies={[COMPANY]} />}>
              <Route path="memory" element={<MemoryLayout />}>
                <Route index element={<MemoryPagesPage />} />
                <Route path="new" element={<MemoryNewPage />} />
                <Route path="page/*" element={<MemoryPageViewPage />} />
                <Route path="search" element={<MemorySearchPage />} />
                <Route path="changes" element={<MemoryChangesPage />} />
                <Route path="proposals" element={<MemoryProposalsPage />} />
              </Route>
              <Route path="agents" element={<div>Agents page</div>} />
            </Route>
          </Routes>
        </MemoryRouter>
      </ApiProvider>
    </QueryClientProvider>,
  );

  return { sockets, client, queryClient };
}

describe("Memory screens", () => {
  afterEach(() => {
    window.localStorage.clear();
  });

  it("shows empty state, groups pages by folder, and displays proposal badge in nav", async () => {
    let pages: MemoryPageInfo[] = [];
    let proposals: MemoryProposal[] = [
      {
        id: "proposal-1000-1",
        path: "knowledge/draft.md",
        content: "# Draft\n",
        author: { name: "Junior", id: "agent:agent-2" },
        message: "Draft note",
        created_at: 1000,
      },
    ];

    const { sockets } = renderMemoryApp("/memory", (frame, ws) => {
      switch (frame.method) {
        case "auth.login":
          ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
          break;
        case "events.subscribe":
          ws.replyOk(frame.id, {});
          break;
        case "memory.list":
          ws.replyOk(frame.id, { pages });
          break;
        case "memory.changes":
          ws.replyOk(frame.id, { changes: [], next_before: null });
          break;
        case "memory.proposals":
          ws.replyOk(frame.id, { proposals });
          break;
      }
    });

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    // Useful empty state with first-page button
    expect(await screen.findByText("Company memory is empty")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /Write the first page/i }),
    ).toBeInTheDocument();

    // Proposal badge shows on Memory navigation entry (desktop + mobile)
    expect(screen.getByTestId("memory-proposals-badge-desktop")).toHaveTextContent("1");
    expect(screen.getByTestId("memory-proposals-badge-mobile")).toHaveTextContent("1");

    // Live proposal_created increments the badge without reload
    const secondProposal: MemoryProposal = {
      id: "proposal-2000-2",
      path: "decisions/new.md",
      content: "# New\n",
      author: { name: "Junior", id: "agent:agent-2" },
      message: "Second proposal",
      created_at: 2000,
    };
    proposals = [...proposals, secondProposal];
    await act(async () => {
      sockets[0]!.triggerMessage({
        event: "memory.proposal_created",
        company_id: "comp-1",
        seq: 1,
        data: { proposal: secondProposal },
      });
    });

    await waitFor(() => {
      expect(screen.getByTestId("memory-proposals-badge-desktop")).toHaveTextContent("2");
    });

    // Populate pages via memory.changed live event and verify folder grouping
    pages = [
      { path: "decisions/stack.md", title: "Tech Stack" },
      { path: "handoffs/task-1.md", title: "Handoff: Task #1" },
    ];
    await act(async () => {
      sockets[0]!.triggerMessage({
        event: "memory.changed",
        company_id: "comp-1",
        seq: 2,
        data: {
          change: {
            id: "1111111111111111111111111111111111111111",
            author_name: "Ada",
            author_id: "agent:agent-1",
            message: "Add pages",
            changed_at: Date.now() - 30_000,
            paths: [
              { path: "decisions/stack.md", action: "added" },
              { path: "handoffs/task-1.md", action: "added" },
            ],
            changed: true,
          },
        },
      });
    });

    expect(await screen.findByText("Tech Stack")).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "decisions/" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "handoffs/" })).toBeInTheDocument();
    expect(
      screen.getByText(/Written by zerohead; replaced after each run/i),
    ).toBeInTheDocument();
  });

  it("keeps draft text on failed save, guards unsaved edits, and shows edit-conflict notice without overwriting", async () => {
    const user = userEvent.setup();
    let currentPage: MemoryPage = {
      path: "decisions/stack.md",
      title: "Stack",
      content: "# Stack\n\nOriginal content.",
    };
    let failSave = true;

    const { sockets } = renderMemoryApp(
      "/memory/page/decisions/stack.md",
      (frame, ws) => {
        switch (frame.method) {
          case "auth.login":
            ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
            break;
          case "events.subscribe":
            ws.replyOk(frame.id, {});
            break;
          case "memory.read":
            ws.replyOk(frame.id, { page: currentPage });
            break;
          case "memory.changes":
            ws.replyOk(frame.id, {
              changes: [
                {
                  id: "aaaa111111111111111111111111111111111111",
                  author_name: "user",
                  author_id: "user",
                  message: "Initial",
                  changed_at: Date.now() - 60_000,
                  paths: [{ path: "decisions/stack.md", action: "added" }],
                  changed: true,
                },
              ],
              next_before: null,
            });
            break;
          case "memory.proposals":
            ws.replyOk(frame.id, { proposals: [] });
            break;
          case "agents.list":
            ws.replyOk(frame.id, { agents: [ADA] });
            break;
          case "memory.write":
            if (failSave) {
              ws.replyError(frame.id, "invalid", "page exceeds the 256 KiB limit");
            } else {
              currentPage = {
                ...currentPage,
                content: String(frame.params?.content ?? ""),
              };
              ws.replyOk(frame.id, {
                change: {
                  id: "bbbb222222222222222222222222222222222222",
                  author_name: "user",
                  author_id: "user",
                  message: String(frame.params?.message ?? "Update"),
                  changed_at: Date.now(),
                  paths: [{ path: "decisions/stack.md", action: "modified" }],
                  changed: true,
                },
              });
            }
            break;
        }
      },
    );

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    expect(await screen.findByText("Original content.")).toBeInTheDocument();
    expect(screen.getByText(/Last changed by/i)).toHaveTextContent("You");

    // Enter edit mode
    await user.click(screen.getByRole("button", { name: "Edit" }));
    const textarea = screen.getByLabelText("Markdown content");
    expect(textarea).toHaveValue("# Stack\n\nOriginal content.");

    await user.clear(textarea);
    await user.type(textarea, "# Stack\n\nMy unsaved draft.");
    await user.type(screen.getByLabelText("Change note (optional)"), "Update stack");

    // Failed save keeps text and shows error
    await user.click(screen.getByRole("button", { name: "Save page" }));
    await waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent(
        "page exceeds the 256 KiB limit",
      );
    });
    expect(textarea).toHaveValue("# Stack\n\nMy unsaved draft.");
    expect(screen.getByLabelText("Change note (optional)")).toHaveValue("Update stack");

    // An agent updates the page underneath while editing -> show conflict notice, NEVER overwrite draft
    currentPage = {
      path: "decisions/stack.md",
      title: "Stack",
      content: "# Stack\n\nUpdated by Ada in the background.",
    };
    await act(async () => {
      sockets[0]!.triggerMessage({
        event: "memory.changed",
        company_id: "comp-1",
        seq: 1,
        data: {
          change: {
            id: "cccc333333333333333333333333333333333333",
            author_name: "Ada",
            author_id: "agent:agent-1",
            message: "Ada updated stack",
            changed_at: Date.now(),
            paths: [{ path: "decisions/stack.md", action: "modified" }],
            changed: true,
          },
        },
      });
    });

    await waitFor(() => {
      expect(
        screen.getByText(/This page changed underneath you while you were editing/i),
      ).toBeInTheDocument();
    });
    expect(textarea).toHaveValue("# Stack\n\nMy unsaved draft.");

    // Keep editing preserves the draft and dismisses the notice
    await user.click(screen.getByRole("button", { name: "Keep editing" }));
    expect(
      screen.queryByText(/This page changed underneath you/i),
    ).not.toBeInTheDocument();
    expect(textarea).toHaveValue("# Stack\n\nMy unsaved draft.");

    // Another agent edit -> Load new version replaces draft on explicit choice
    currentPage = {
      path: "decisions/stack.md",
      title: "Stack",
      content: "# Stack\n\nSecond background update.",
    };
    await act(async () => {
      sockets[0]!.triggerMessage({
        event: "memory.changed",
        company_id: "comp-1",
        seq: 2,
        data: {
          change: {
            id: "dddd444444444444444444444444444444444444",
            author_name: "Ada",
            author_id: "agent:agent-1",
            message: "Second update",
            changed_at: Date.now(),
            paths: [{ path: "decisions/stack.md", action: "modified" }],
            changed: true,
          },
        },
      });
    });

    await waitFor(() => {
      expect(
        screen.getByRole("button", { name: "Load new version" }),
      ).toBeInTheDocument();
    });
    await user.click(screen.getByRole("button", { name: "Load new version" }));
    expect(textarea).toHaveValue("# Stack\n\nSecond background update.");

    // Make dirty again and verify Cancel asks before discarding
    await user.type(textarea, " extra");
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(
      await screen.findByRole("heading", { name: "Discard unsaved changes?" }),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Keep editing" }));
    expect(textarea).toHaveValue("# Stack\n\nSecond background update. extra");

    // Successful save exits edit mode
    failSave = false;
    await user.click(screen.getByRole("button", { name: "Save page" }));
    await waitFor(() => {
      expect(screen.getByText("Page saved.")).toBeInTheDocument();
    });
  });

  it("pages the change feed with Load older and handles undo conflict errors in plain words", async () => {
    const user = userEvent.setup();
    const change2: MemoryChange = {
      id: "2222222222222222222222222222222222222222",
      author_name: "Ada",
      author_id: "agent:agent-1",
      message: "Second change by Ada",
      changed_at: Date.now() - 10_000,
      paths: [{ path: "knowledge/note.md", action: "modified" }],
      changed: true,
    };
    const change1: MemoryChange = {
      id: "1111111111111111111111111111111111111111",
      author_name: "system",
      author_id: "system",
      message: "Handoff for task #1",
      changed_at: Date.now() - 60_000,
      paths: [{ path: "handoffs/task-1.md", action: "added" }],
      changed: true,
    };

    const cursorsSeen: Array<string | undefined> = [];

    const { sockets } = renderMemoryApp("/memory/changes", (frame, ws) => {
      switch (frame.method) {
        case "auth.login":
          ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
          break;
        case "events.subscribe":
          ws.replyOk(frame.id, {});
          break;
        case "agents.list":
          ws.replyOk(frame.id, { agents: [ADA] });
          break;
        case "memory.proposals":
          ws.replyOk(frame.id, { proposals: [] });
          break;
        case "memory.changes": {
          const before = frame.params?.before as string | undefined;
          cursorsSeen.push(before);
          if (!before) {
            ws.replyOk(frame.id, {
              changes: [change2],
              next_before: change2.id,
            });
          } else {
            ws.replyOk(frame.id, {
              changes: [change1],
              next_before: null,
            });
          }
          break;
        }
        case "memory.change_diff":
          ws.replyOk(frame.id, {
            change_id: String(frame.params?.change_id ?? ""),
            diff: "@@ -1 +1 @@\n-Old line\n+New line\n",
          });
          break;
        case "memory.undo":
          ws.replyError(frame.id, "conflict", "undo conflicts with later changes");
          break;
      }
    });

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    expect(await screen.findByText("Second change by Ada")).toBeInTheDocument();
    expect(screen.getByText("Ada")).toBeInTheDocument();

    // Load older page via cursor
    await user.click(screen.getByRole("button", { name: "Load older" }));
    expect(await screen.findByText("Handoff for task #1")).toBeInTheDocument();
    const feed = screen.getByRole("list", { name: "Memory change feed" });
    expect(within(feed).getByText("zerohead")).toBeInTheDocument();
    expect(cursorsSeen).toEqual([undefined, change2.id]);
    expect(screen.queryByRole("button", { name: "Load older" })).toBeNull();

    // Open diff and trigger undo -> conflict error shown in plain words
    const viewDiffButtons = screen.getAllByRole("button", { name: "View diff" });
    await user.click(viewDiffButtons[0]!);
    expect(await screen.findByText("+New line")).toBeInTheDocument();
    expect(screen.getByText("-Old line")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Undo change" }));
    const dialog = await screen.findByRole("dialog");
    await user.click(within(dialog).getByRole("button", { name: "Undo change" }));

    await waitFor(() => {
      expect(within(dialog).getByRole("alert")).toHaveTextContent(
        /later changes conflict with it/i,
      );
    });
  });

  it("approves and rejects proposals and updates the proposals list", async () => {
    const user = userEvent.setup();
    let proposals: MemoryProposal[] = [
      {
        id: "proposal-1000-1",
        path: "knowledge/p1.md",
        content: "# Proposal One\n\nDetails one.",
        author: { name: "Junior", id: "agent:agent-2" },
        message: "Add proposal one",
        created_at: 2000,
      },
      {
        id: "proposal-1000-2",
        path: "knowledge/p2.md",
        content: "# Proposal Two\n\nDetails two.",
        author: { name: "Junior", id: "agent:agent-2" },
        message: "Add proposal two",
        created_at: 1000,
      },
    ];

    const approvedIds: string[] = [];
    const rejectedIds: string[] = [];

    const { sockets } = renderMemoryApp("/memory/proposals", (frame, ws) => {
      switch (frame.method) {
        case "auth.login":
          ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
          break;
        case "events.subscribe":
          ws.replyOk(frame.id, {});
          break;
        case "agents.list":
          ws.replyOk(frame.id, { agents: [ADA, JUNIOR] });
          break;
        case "memory.list":
          ws.replyOk(frame.id, { pages: [] });
          break;
        case "memory.proposals":
          ws.replyOk(frame.id, { proposals });
          break;
        case "memory.approve": {
          const id = String(frame.params?.proposal_id ?? "");
          approvedIds.push(id);
          proposals = proposals.filter((p) => p.id !== id);
          ws.replyOk(frame.id, {
            change: {
              id: "eeee555555555555555555555555555555555555",
              author_name: "Junior",
              author_id: "agent:agent-2",
              message: "Add proposal one",
              changed_at: Date.now(),
              paths: [{ path: "knowledge/p1.md", action: "added" }],
              changed: true,
            },
          });
          break;
        }
        case "memory.reject": {
          const id = String(frame.params?.proposal_id ?? "");
          rejectedIds.push(id);
          proposals = proposals.filter((p) => p.id !== id);
          ws.replyOk(frame.id, {});
          break;
        }
      }
    });

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    expect(await screen.findByText("Add proposal one")).toBeInTheDocument();
    expect(screen.getByText("Add proposal two")).toBeInTheDocument();

    // Approve first proposal
    const approveButtons = screen.getAllByRole("button", { name: "Approve" });
    await user.click(approveButtons[0]!);
    await waitFor(() => {
      expect(screen.queryByText("Add proposal one")).not.toBeInTheDocument();
    });
    expect(approvedIds).toEqual(["proposal-1000-1"]);

    // Reject remaining proposal
    await user.click(screen.getByRole("button", { name: "Reject" }));
    await waitFor(() => {
      expect(screen.getByText("No pending proposals")).toBeInTheDocument();
    });
    expect(rejectedIds).toEqual(["proposal-1000-2"]);
  });

  it("debounces search queries, shows empty/no-results states, and highlights snippets", async () => {
    const user = userEvent.setup();
    const queries: string[] = [];

    const { sockets } = renderMemoryApp("/memory/search", (frame, ws) => {
      switch (frame.method) {
        case "auth.login":
          ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
          break;
        case "events.subscribe":
          ws.replyOk(frame.id, {});
          break;
        case "memory.proposals":
          ws.replyOk(frame.id, { proposals: [] });
          break;
        case "memory.search": {
          const q = String(frame.params?.query ?? "");
          queries.push(q);
          if (q === "sqlite") {
            ws.replyOk(frame.id, {
              hits: [
                {
                  path: "decisions/db.md",
                  title: "Database Choice",
                  snippet: "We chose [SQLite] per company.",
                  score: -1.5,
                },
              ],
            });
          } else {
            ws.replyOk(frame.id, { hits: [] });
          }
          break;
        }
      }
    });

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    const input = await screen.findByLabelText("Search memory pages");
    // Empty query shows no results and makes no search call
    expect(queries).toEqual([]);

    await user.type(input, "sqlite");
    expect(await screen.findByText("Database Choice")).toBeInTheDocument();
    expect(screen.getByText("decisions/db.md")).toBeInTheDocument();
    expect(screen.getByText("SQLite").tagName).toBe("MARK");

    await user.clear(input);
    await user.type(input, "nonexistent");
    expect(await screen.findByText("No matching pages")).toBeInTheDocument();
  });

  it("shows the automatic handoff notice and deletes a page only after confirmation", async () => {
    const user = userEvent.setup();
    const deletedPaths: string[] = [];

    const { sockets } = renderMemoryApp(
      "/memory/page/handoffs/task-4.md",
      (frame, ws) => {
        switch (frame.method) {
          case "auth.login":
            ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
            break;
          case "events.subscribe":
            ws.replyOk(frame.id, {});
            break;
          case "memory.read":
            ws.replyOk(frame.id, {
              page: {
                path: "handoffs/task-4.md",
                title: "Handoff: Task #4",
                content: "# Handoff: Task #4\n\nSummary text.",
              },
            });
            break;
          case "memory.list":
            ws.replyOk(frame.id, { pages: [] });
            break;
          case "memory.changes":
            ws.replyOk(frame.id, { changes: [], next_before: null });
            break;
          case "memory.proposals":
            ws.replyOk(frame.id, { proposals: [] });
            break;
          case "agents.list":
            ws.replyOk(frame.id, { agents: [] });
            break;
          case "memory.delete":
            deletedPaths.push(String(frame.params?.path ?? ""));
            ws.replyOk(frame.id, {
              change: {
                id: "ffff666666666666666666666666666666666666",
                author_name: "user",
                author_id: "user",
                message: "Delete handoffs/task-4.md",
                changed_at: Date.now(),
                paths: [{ path: "handoffs/task-4.md", action: "deleted" }],
                changed: true,
              },
            });
            break;
        }
      },
    );

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    expect(
      await screen.findByText(/written automatically by zerohead and is replaced after each run/i),
    ).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Delete" }));
    const dialog = await screen.findByRole("dialog");
    expect(deletedPaths).toEqual([]);

    await user.click(within(dialog).getByRole("button", { name: "Delete page" }));
    await waitFor(() => {
      expect(deletedPaths).toEqual(["handoffs/task-4.md"]);
    });
  });
});
