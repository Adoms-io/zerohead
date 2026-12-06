import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router";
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

const COMPANY_B: Company = {
  id: "comp-2",
  name: "Beta",
  created_at: 2,
  updated_at: 2,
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

const SHELL_DEFAULTS: Record<string, unknown> = {
  "approvals.list": { approvals: [] },
  "budgets.list": { budgets: [] },
  "runs.list": { runs: [] },
  "costs.summary": { rows: [] },
};

function renderMemoryApp(
  initialEntries: string | string[],
  onFrame: (frame: SentFrame, ws: FakeWebSocket) => void,
  companies: Company[] = [COMPANY],
) {
  window.localStorage.setItem("zerohead.device_token", "tok-1");
  window.localStorage.setItem("zerohead.active_company_id", companies[0]!.id);

  const sockets: FakeWebSocket[] = [];
  const client = new ZeroheadClient({
    createSocket: () => {
      const ws = new FakeWebSocket();
      ws.onSend = (frame, socket) => {
        // What the shell asks for that these tests do not care about: empty answers.
        const shellDefault = SHELL_DEFAULTS[frame.method];
        if (shellDefault) socket.replyOk(frame.id, shellDefault);
        else onFrame(frame, socket);
      };
      sockets.push(ws);
      return ws;
    },
  });
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: 30_000 } },
  });

  const entries = Array.isArray(initialEntries) ? initialEntries : [initialEntries];
  const router = createMemoryRouter(
    [
      {
        element: <AppShell companies={companies} />,
        children: [
          {
            path: "memory",
            element: <MemoryLayout />,
            children: [
              { index: true, element: <MemoryPagesPage /> },
              { path: "new", element: <MemoryNewPage /> },
              { path: "page/*", element: <MemoryPageViewPage /> },
              { path: "search", element: <MemorySearchPage /> },
              { path: "changes", element: <MemoryChangesPage /> },
              { path: "proposals", element: <MemoryProposalsPage /> },
            ],
          },
          { path: "agents", element: <div>Agents page</div> },
          { path: "tasks", element: <div>Tasks page</div> },
        ],
      },
    ],
    { initialEntries: entries },
  );

  render(
    <QueryClientProvider client={queryClient}>
      <ApiProvider client={client}>
        <RouterProvider router={router} />
      </ApiProvider>
    </QueryClientProvider>,
  );

  return { sockets, client, queryClient, router };
}

describe("Memory screens", () => {
  afterEach(() => {
    window.localStorage.clear();
  });

  it("shows empty state, groups pages with page-level metadata, and updates proposal badge on create and resolve", async () => {
    let pages: MemoryPageInfo[] = [];
    let changesCalls = 0;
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
        case "agents.list":
          ws.replyOk(frame.id, { agents: [ADA, JUNIOR] });
          break;
        case "memory.list":
          ws.replyOk(frame.id, { pages });
          break;
        case "memory.changes":
          changesCalls += 1;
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

    // A page that waits for review is what the title says, and its slip is on the screen
    const title = () => screen.getByRole("heading", { level: 1 });
    await waitFor(() => expect(title()).toHaveTextContent("One page waits for your review."));
    const slips = within(screen.getByRole("main")).getByRole("list", {
      name: "Memory pages waiting for your review",
    });
    expect(slips).toHaveTextContent("Junior wrote a memory page, Draft.");
    expect(within(slips).getByRole("link", { name: "Read it" })).toHaveAttribute(
      "href",
      "/memory/proposals",
    );
    expect(within(screen.getByRole("main")).getByRole("link", { name: "New page" })).toBeInTheDocument();

    // A proposal needs the owner: it is counted on Home (desktop + phone)
    expect(screen.getByTestId("needs-count-desktop")).toHaveTextContent("1");
    expect(screen.getByTestId("needs-count-mobile")).toHaveTextContent("1");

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
      expect(screen.getByTestId("needs-count-desktop")).toHaveTextContent("2");
    });

    // Live proposal_resolved (from another device) decrements and then clears the badge
    proposals = [secondProposal];
    await act(async () => {
      sockets[0]!.triggerMessage({
        event: "memory.proposal_resolved",
        company_id: "comp-1",
        seq: 2,
        data: { proposal_id: "proposal-1000-1", resolution: "rejected" },
      });
    });
    await waitFor(() => {
      expect(screen.getByTestId("needs-count-desktop")).toHaveTextContent("1");
      expect(screen.getByTestId("needs-count-mobile")).toHaveTextContent("1");
    });

    proposals = [];
    await act(async () => {
      sockets[0]!.triggerMessage({
        event: "memory.proposal_resolved",
        company_id: "comp-1",
        seq: 3,
        data: { proposal_id: "proposal-2000-2", resolution: "approved" },
      });
    });
    await waitFor(() => {
      expect(screen.queryByTestId("needs-count-desktop")).toBeNull();
      expect(screen.queryByTestId("needs-count-mobile")).toBeNull();
    });
    // Nothing waits and nothing is written: memory says it is empty
    await waitFor(() => expect(title()).toHaveTextContent("Memory is empty."));

    // Populate pages with server-supplied changed_at & changed_by (no memory.changes call needed)
    const now = Date.now() - 30_000;
    pages = [
      {
        path: "decisions/stack.md",
        title: "Tech Stack",
        changed_at: now,
        changed_by: { name: "Ada", id: "agent:agent-1" },
      },
      {
        path: "handoffs/task-1.md",
        title: "Handoff: Task #1",
        changed_at: now,
        changed_by: { name: "system", id: "system" },
      },
    ];
    await act(async () => {
      sockets[0]!.triggerMessage({
        event: "memory.changed",
        company_id: "comp-1",
        seq: 4,
        data: {
          change: {
            id: "1111111111111111111111111111111111111111",
            author_name: "Ada",
            author_id: "agent:agent-1",
            message: "Add pages",
            changed_at: now,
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
    await waitFor(() => expect(title()).toHaveTextContent("Two pages in memory."));
    const list = within(screen.getByRole("main")).getByRole("list", { name: "Memory pages" });
    expect(within(list).getAllByRole("link")).toHaveLength(2);
    expect(within(list).getByText("decisions/stack.md")).toBeInTheDocument();
    expect(within(list).getByText("handoffs/task-1.md")).toBeInTheDocument();
    expect(within(list).getByText(/^Ada, /)).toBeInTheDocument();
    expect(within(list).getByText(/^zerohead, /)).toBeInTheDocument();
    expect(changesCalls).toBe(0);
  });

  it("blocks leaving an edited page with unsaved text or note on shell nav, memory tabs, browser Back, and company switch", async () => {
    const user = userEvent.setup();
    const page: MemoryPage = {
      path: "decisions/stack.md",
      title: "Stack",
      content: "# Stack\n\nOriginal content.",
      revision: "rev-0001",
      changed_at: Date.now() - 60_000,
      changed_by: { name: "user", id: "user" },
    };

    const { sockets, router } = renderMemoryApp(
      ["/memory", "/memory/page/decisions/stack.md"],
      (frame, ws) => {
        switch (frame.method) {
          case "auth.login":
            ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
            break;
          case "events.subscribe":
          case "events.unsubscribe":
            ws.replyOk(frame.id, {});
            break;
          case "memory.read":
            ws.replyOk(frame.id, { page });
            break;
          case "memory.list":
            ws.replyOk(frame.id, { pages: [] });
            break;
          case "memory.proposals":
            ws.replyOk(frame.id, { proposals: [] });
            break;
          case "agents.list":
            ws.replyOk(frame.id, { agents: [ADA] });
            break;
        }
      },
      [COMPANY, COMPANY_B],
    );

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    expect(await screen.findByText("Original content.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Edit" }));
    const textarea = screen.getByLabelText("Markdown content");
    await user.type(textarea, " unsaved!");
    const expectedDraft = "# Stack\n\nOriginal content. unsaved!";
    expect(textarea).toHaveValue(expectedDraft);

    // 1. Shell navigation link (Agents in sidebar/bottom bar) asks first; staying keeps text
    const mainNav = screen.getByRole("navigation", { name: "Main navigation" });
    await user.click(within(mainNav).getByRole("link", { name: /^Team/ }));
    const navDialog = await screen.findByRole("dialog");
    expect(
      within(navDialog).getByRole("heading", { name: "Discard unsaved changes?" }),
    ).toBeInTheDocument();
    await user.click(within(navDialog).getByRole("button", { name: "Keep editing" }));
    expect(screen.queryByText("Agents page")).toBeNull();
    expect(screen.getByLabelText("Markdown content")).toHaveValue(expectedDraft);

    // 2. Phone bottom-bar link (Tasks) asks first; staying keeps text
    const phoneNav = screen.getByRole("navigation", { name: "Primary navigation" });
    await user.click(within(phoneNav).getByRole("link", { name: /^Tasks/ }));
    const phoneDialog = await screen.findByRole("dialog");
    await user.click(within(phoneDialog).getByRole("button", { name: "Keep editing" }));
    expect(screen.queryByText("Tasks page")).toBeNull();
    expect(screen.getByLabelText("Markdown content")).toHaveValue(expectedDraft);

    // 3. The crumb back to Memory asks first; staying keeps text
    await user.click(within(screen.getByRole("main")).getByRole("link", { name: "Memory" }));
    const tabDialog = await screen.findByRole("dialog");
    await user.click(within(tabDialog).getByRole("button", { name: "Keep editing" }));
    expect(screen.getByLabelText("Markdown content")).toHaveValue(expectedDraft);

    // 4. Browser Back asks first; staying keeps text and stays on editor route
    await act(async () => {
      void router.navigate(-1);
    });
    const backDialog = await screen.findByRole("dialog");
    expect(
      within(backDialog).getByRole("heading", { name: "Discard unsaved changes?" }),
    ).toBeInTheDocument();
    await user.click(within(backDialog).getByRole("button", { name: "Keep editing" }));
    expect(router.state.location.pathname).toBe("/memory/page/decisions/stack.md");
    expect(screen.getByLabelText("Markdown content")).toHaveValue(expectedDraft);

    // 5. Switching company asks first; staying keeps Acme active AND draft intact
    const switchers = screen.getAllByRole("button", { name: "Switch company" });
    await user.click(switchers[0]!);
    await user.click(await screen.findByRole("menuitem", { name: "Beta" }));
    const switchDialog = await screen.findByRole("dialog");
    expect(
      within(switchDialog).getByRole("heading", { name: "Discard unsaved changes?" }),
    ).toBeInTheDocument();
    await user.click(within(switchDialog).getByRole("button", { name: "Keep editing" }));
    expect(screen.getAllByRole("button", { name: "Switch company" })[0]).toHaveTextContent(
      "Acme",
    );
    expect(screen.getByLabelText("Markdown content")).toHaveValue(expectedDraft);

    // Confirming company switch discards and moves to Beta
    await user.click(screen.getAllByRole("button", { name: "Switch company" })[0]!);
    await user.click(await screen.findByRole("menuitem", { name: "Beta" }));
    const confirmSwitchDialog = await screen.findByRole("dialog");
    await user.click(
      within(confirmSwitchDialog).getByRole("button", { name: "Discard changes" }),
    );
    await waitFor(() => {
      expect(screen.getAllByRole("button", { name: "Switch company" })[0]).toHaveTextContent(
        "Beta",
      );
    });
  });

  it("guards unsaved new page edits and creates with base_revision absent while handling conflict", async () => {
    const user = userEvent.setup();
    const writesSent: Array<Record<string, unknown>> = [];
    let conflictOnCreate = true;

    const { sockets } = renderMemoryApp("/memory/new", (frame, ws) => {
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
        case "memory.write":
          writesSent.push(frame.params ?? {});
          if (conflictOnCreate) {
            ws.replyError(
              frame.id,
              "conflict",
              "page changed since the given base revision",
            );
          } else {
            ws.replyOk(frame.id, {
              change: {
                id: "1111222233334444555566667777888899990000",
                author_name: "user",
                author_id: "user",
                message: "Initial",
                changed_at: Date.now(),
                paths: [{ path: String(frame.params?.path ?? ""), action: "added" }],
                changed: true,
              },
              revision: "rev-created-1",
            });
          }
          break;
        case "memory.read":
          ws.replyOk(frame.id, {
            page: {
              path: String(frame.params?.path ?? ""),
              title: "New Doc",
              content: "# New Doc\n\nBody.",
              revision: "rev-created-1",
              changed_at: Date.now(),
              changed_by: { name: "user", id: "user" },
            },
          });
          break;
        case "agents.list":
          ws.replyOk(frame.id, { agents: [] });
          break;
      }
    });

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    await user.type(await screen.findByLabelText("File name"), "existing");
    await user.type(screen.getByLabelText("Markdown content"), "# New Doc\n\nBody.");

    // Leaving via shell nav asks first
    const mainNav = screen.getByRole("navigation", { name: "Main navigation" });
    await user.click(within(mainNav).getByRole("link", { name: /^Team/ }));
    const leaveDialog = await screen.findByRole("dialog");
    await user.click(within(leaveDialog).getByRole("button", { name: "Keep editing" }));
    expect(screen.getByLabelText("Markdown content")).toHaveValue("# New Doc\n\nBody.");

    // Creating sends base_revision: "absent"; conflict keeps text and explains
    await user.click(screen.getByRole("button", { name: "Create page" }));
    await waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent(
        /already exists at decisions\/existing\.md/i,
      );
    });
    expect(writesSent[0]?.base_revision).toBe("absent");
    // Nothing the owner typed is lost.
    expect(screen.getByLabelText("File name")).toHaveValue("existing");
    expect(screen.getByLabelText("Markdown content")).toHaveValue("# New Doc\n\nBody.");

    // Choosing a fresh name succeeds and leaves cleanly without leave prompt
    conflictOnCreate = false;
    await user.clear(screen.getByLabelText("File name"));
    await user.type(screen.getByLabelText("File name"), "fresh");
    await user.click(screen.getByRole("button", { name: "Create page" }));

    expect(await screen.findByText(/decisions \/ fresh\.md/)).toBeInTheDocument();
    expect(writesSent[1]?.base_revision).toBe("absent");
  });

  it("sends base_revision, handles stale conflict with Save anyway on newest revision, and raises the notice again on a change event during an in-flight save", async () => {
    const user = userEvent.setup();
    let currentPage: MemoryPage = {
      path: "decisions/stack.md",
      title: "Stack",
      content: "# Stack\n\nOriginal content.",
      revision: "rev-1",
      changed_at: Date.now() - 60_000,
      changed_by: { name: "user", id: "user" },
    };
    const writes: Array<{
      frame: SentFrame;
      ws: FakeWebSocket;
      params: Record<string, unknown>;
    }> = [];
    let holdNextWrite = false;
    let failMode: "none" | "invalid" | "conflict" = "invalid";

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
          case "memory.proposals":
            ws.replyOk(frame.id, { proposals: [] });
            break;
          case "agents.list":
            ws.replyOk(frame.id, { agents: [ADA] });
            break;
          case "memory.write": {
            const params = frame.params ?? {};
            writes.push({ frame, ws, params });
            if (holdNextWrite) {
              holdNextWrite = false;
              return;
            }
            if (failMode === "invalid") {
              ws.replyError(frame.id, "invalid", "page exceeds the 256 KiB limit");
            } else if (
              failMode === "conflict" ||
              params.base_revision !== currentPage.revision
            ) {
              ws.replyError(
                frame.id,
                "conflict",
                "page changed since the given base revision",
              );
            } else {
              const nextRev = `rev-${writes.length + 1}`;
              currentPage = {
                ...currentPage,
                content: String(params.content ?? ""),
                revision: nextRev,
                changed_at: Date.now(),
                changed_by: { name: "user", id: "user" },
              };
              ws.replyOk(frame.id, {
                change: {
                  id: `bbbb22222222222222222222222222222222222${writes.length}`,
                  author_name: "user",
                  author_id: "user",
                  message: String(params.message ?? "Update"),
                  changed_at: Date.now(),
                  paths: [{ path: "decisions/stack.md", action: "modified" }],
                  changed: true,
                },
                revision: nextRev,
              });
            }
            break;
          }
        }
      },
    );

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    expect(await screen.findByText("Original content.")).toBeInTheDocument();
    expect(within(screen.getByRole("main")).getByText(/^Changed /)).toBeInTheDocument();
    expect(within(screen.getByRole("main")).getAllByText("You").length).toBeGreaterThan(0);

    await user.click(screen.getByRole("button", { name: "Edit" }));
    const textarea = screen.getByLabelText("Markdown content");
    await user.clear(textarea);
    await user.type(textarea, "# Stack\n\nMy unsaved draft.");
    await user.type(screen.getByLabelText("Change note (optional)"), "Update stack");

    // 1. Non-conflict failed save keeps text and note
    await user.click(screen.getByRole("button", { name: "Save page" }));
    await waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent(
        "page exceeds the 256 KiB limit",
      );
    });
    expect(writes[0]?.params.base_revision).toBe("rev-1");
    expect(textarea).toHaveValue("# Stack\n\nMy unsaved draft.");
    expect(screen.getByLabelText("Change note (optional)")).toHaveValue("Update stack");

    // 2. Save with a stale revision -> server returns conflict, editor keeps draft,
    // fetches newest revision (rev-2), disables normal Save, and Save anyway sends rev-2.
    failMode = "none";
    currentPage = {
      ...currentPage,
      content: "# Stack\n\nAda updated silently.",
      revision: "rev-2",
    };
    await user.click(screen.getByRole("button", { name: "Save page" }));

    const conflictBanner = await screen.findByTestId("memory-edit-conflict");
    expect(conflictBanner).toHaveTextContent(/This page changed while you were editing/i);
    expect(textarea).toHaveValue("# Stack\n\nMy unsaved draft.");
    expect(screen.getByRole("button", { name: "Save page" })).toBeDisabled();

    // Wait for newest version fetch to finish so Save anyway is enabled
    const saveAnywayBtn = within(conflictBanner).getByRole("button", {
      name: "Save anyway",
    });
    await waitFor(() => {
      expect(saveAnywayBtn).toBeEnabled();
    });

    // 3. Dismiss the notice, then hold a save in flight. Nothing is shown while it is held.
    await user.click(
      within(conflictBanner).getByRole("button", { name: "Keep editing" }),
    );
    await waitFor(() => {
      expect(screen.queryByTestId("memory-edit-conflict")).not.toBeInTheDocument();
    });
    holdNextWrite = true;
    await user.click(screen.getByRole("button", { name: "Save page" }));
    await waitFor(() => {
      expect(writes).toHaveLength(3);
    });
    expect(screen.queryByTestId("memory-edit-conflict")).not.toBeInTheDocument();

    // While write #3 is still unanswered, Ada writes rev-3 and the change event arrives.
    // The notice must come back now, before the save is answered.
    currentPage = {
      ...currentPage,
      content: "# Stack\n\nAda raced during save.",
      revision: "rev-3",
    };
    await act(async () => {
      sockets[0]!.triggerMessage({
        event: "memory.changed",
        company_id: "comp-1",
        seq: 10,
        data: {
          change: {
            id: "cccc333333333333333333333333333333333333",
            author_name: "Ada",
            author_id: "agent:agent-1",
            message: "Ada raced during save",
            changed_at: Date.now(),
            paths: [{ path: "decisions/stack.md", action: "modified" }],
            changed: true,
          },
        },
      });
    });
    expect(await screen.findByTestId("memory-edit-conflict")).toBeInTheDocument();
    expect(writes).toHaveLength(3);

    // Now the held write is answered with a conflict (rev-1 is stale).
    await act(async () => {
      writes[2]!.ws.replyError(
        writes[2]!.frame.id,
        "conflict",
        "page changed since the given base revision",
      );
    });

    // Editor stays open with the draft untouched; Save anyway now targets rev-3 and succeeds.
    const bannerAfterRace = await screen.findByTestId("memory-edit-conflict");
    expect(textarea).toHaveValue("# Stack\n\nMy unsaved draft.");
    const retrySaveAnyway = within(bannerAfterRace).getByRole("button", {
      name: "Save anyway",
    });
    await waitFor(() => {
      expect(retrySaveAnyway).toBeEnabled();
    });
    await user.click(retrySaveAnyway);

    await waitFor(() => {
      expect(screen.getByText("Page saved.")).toBeInTheDocument();
    });
    expect(writes[3]?.params.base_revision).toBe("rev-3");
  });

  it("keeps the editor open and raises the notice when a save succeeds while someone else's change arrived", async () => {
    const user = userEvent.setup();
    let currentPage: MemoryPage = {
      path: "decisions/stack.md",
      title: "Stack",
      content: "# Stack\n\nOriginal content.",
      revision: "rev-1",
      changed_at: Date.now() - 60_000,
      changed_by: { name: "user", id: "user" },
    };
    const writes: Array<{ frame: SentFrame; ws: FakeWebSocket }> = [];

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
          case "memory.proposals":
            ws.replyOk(frame.id, { proposals: [] });
            break;
          case "agents.list":
            ws.replyOk(frame.id, { agents: [ADA] });
            break;
          case "memory.write":
            writes.push({ frame, ws }); // held until the test answers it
            break;
        }
      },
    );
    await act(async () => {
      sockets[0]!.triggerOpen();
    });
    expect(await screen.findByText("Original content.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Edit" }));
    const textarea = screen.getByLabelText("Markdown content");
    await user.clear(textarea);
    await user.type(textarea, "# Stack\n\nMy draft.");
    await user.click(screen.getByRole("button", { name: "Save page" }));
    await waitFor(() => {
      expect(writes).toHaveLength(1);
    });
    expect(screen.queryByTestId("memory-edit-conflict")).not.toBeInTheDocument();

    // Ada's change to the same page arrives while our save is in flight.
    currentPage = {
      ...currentPage,
      content: "# Stack\n\nMy draft. Ada added a line.",
      revision: "rev-ours-and-ada",
    };
    await act(async () => {
      sockets[0]!.triggerMessage({
        event: "memory.changed",
        company_id: "comp-1",
        seq: 11,
        data: {
          change: {
            id: "dddd444444444444444444444444444444444444",
            author_name: "Ada",
            author_id: "agent:agent-1",
            message: "Ada edit",
            changed_at: Date.now(),
            paths: [{ path: "decisions/stack.md", action: "modified" }],
            changed: true,
          },
        },
      });
    });
    expect(await screen.findByTestId("memory-edit-conflict")).toBeInTheDocument();

    // Our save then succeeds. The editor must not close as if nothing else happened.
    await act(async () => {
      writes[0]!.ws.replyOk(writes[0]!.frame.id, {
        change: {
          id: "eeee555555555555555555555555555555555555",
          author_name: "user",
          author_id: "user",
          message: "Update",
          changed_at: Date.now(),
          paths: [{ path: "decisions/stack.md", action: "modified" }],
          changed: true,
        },
        revision: "rev-ours",
      });
    });
    await waitFor(() => {
      expect(
        within(screen.getByTestId("memory-edit-conflict")).getByRole("button", {
          name: "Save anyway",
        }),
      ).toBeEnabled();
    });
    expect(screen.queryByText("Page saved.")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Markdown content")).toHaveValue("# Stack\n\nMy draft.");
  });

  it("disables Load the new version until fetched, handles fetch failure without losing draft, and requires confirmation", async () => {
    const user = userEvent.setup();
    let currentPage: MemoryPage = {
      path: "decisions/stack.md",
      title: "Stack",
      content: "# Stack\n\nOriginal content.",
      revision: "rev-1",
      changed_at: Date.now() - 60_000,
      changed_by: { name: "user", id: "user" },
    };

    const pendingReads: Array<{ frame: SentFrame; ws: FakeWebSocket }> = [];
    let deferReads = false;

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
            if (deferReads) {
              pendingReads.push({ frame, ws });
            } else {
              ws.replyOk(frame.id, { page: currentPage });
            }
            break;
          case "memory.proposals":
            ws.replyOk(frame.id, { proposals: [] });
            break;
          case "agents.list":
            ws.replyOk(frame.id, { agents: [ADA] });
            break;
        }
      },
    );

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    expect(await screen.findByText("Original content.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Edit" }));
    const textarea = screen.getByLabelText("Markdown content");
    await user.clear(textarea);
    await user.type(textarea, "# Stack\n\nOwner draft.");

    // Hold memory.read so the new version has NOT arrived yet when memory.changed fires
    deferReads = true;
    currentPage = {
      ...currentPage,
      content: "# Stack\n\nFresh agent content.",
      revision: "rev-2",
    };
    await act(async () => {
      sockets[0]!.triggerMessage({
        event: "memory.changed",
        company_id: "comp-1",
        seq: 1,
        data: {
          change: {
            id: "dddd444444444444444444444444444444444444",
            author_name: "Ada",
            author_id: "agent:agent-1",
            message: "Ada updated",
            changed_at: Date.now(),
            paths: [{ path: "decisions/stack.md", action: "modified" }],
            changed: true,
          },
        },
      });
    });

    // While fetch is in flight, Load the new version MUST be disabled (cannot overwrite with stale cache)
    const banner = await screen.findByTestId("memory-edit-conflict");
    const loadingBtn = within(banner).getByRole("button", {
      name: /Loading new version/i,
    });
    expect(loadingBtn).toBeDisabled();
    expect(textarea).toHaveValue("# Stack\n\nOwner draft.");

    // If that fetch fails, draft stays untouched, error is shown, and Load stays disabled
    await waitFor(() => {
      expect(pendingReads.length).toBeGreaterThanOrEqual(1);
    });
    await act(async () => {
      for (const req of pendingReads.splice(0)) {
        req.ws.replyError(req.frame.id, "internal", "company memory is unavailable right now");
      }
    });

    await waitFor(() => {
      expect(banner).toHaveTextContent("company memory is unavailable right now");
    });
    expect(textarea).toHaveValue("# Stack\n\nOwner draft.");
    expect(
      within(banner).getByRole("button", { name: "Load the new version" }),
    ).toBeDisabled();

    // Retry fetch succeeds -> Load the new version enables and requires confirmation before replacing
    deferReads = false;
    await user.click(within(banner).getByRole("button", { name: "Retry fetch" }));

    const loadBtn = within(banner).getByRole("button", {
      name: "Load the new version",
    });
    await waitFor(() => {
      expect(loadBtn).toBeEnabled();
    });

    // Clicking opens confirmation; draft is NOT replaced until confirmed
    await user.click(loadBtn);
    const confirmDialog = await screen.findByRole("dialog");
    expect(
      within(confirmDialog).getByRole("heading", { name: "Load the new version?" }),
    ).toBeInTheDocument();
    expect(textarea).toHaveValue("# Stack\n\nOwner draft.");

    // Cancelling confirmation keeps the draft
    await user.click(within(confirmDialog).getByRole("button", { name: "Keep editing" }));
    expect(textarea).toHaveValue("# Stack\n\nOwner draft.");

    // Confirming replaces draft with the fetched version
    await user.click(loadBtn);
    const confirmDialog2 = await screen.findByRole("dialog");
    await user.click(
      within(confirmDialog2).getByRole("button", { name: "Load the new version" }),
    );
    expect(textarea).toHaveValue("# Stack\n\nFresh agent content.");
    expect(screen.queryByTestId("memory-edit-conflict")).toBeNull();
  });

  it("pages the change feed with server-side path filter and leaves the row in place on undo conflict", async () => {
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
      message: "Initial note commit",
      changed_at: Date.now() - 60_000,
      paths: [{ path: "knowledge/note.md", action: "added" }],
      changed: true,
    };

    const requestsSeen: Array<{ before?: string; path?: string }> = [];

    const { sockets } = renderMemoryApp(
      "/memory/changes?path=knowledge%2Fnote.md",
      (frame, ws) => {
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
            const path = frame.params?.path as string | undefined;
            requestsSeen.push({ before, path });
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
      },
    );

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    expect(await screen.findByText("Second change by Ada")).toBeInTheDocument();
    expect(within(screen.getByRole("main")).getByText("Ada")).toBeInTheDocument();

    // Load older page via cursor with the server-side path filter preserved
    await user.click(screen.getByRole("button", { name: "Load older" }));
    expect(await screen.findByText("Initial note commit")).toBeInTheDocument();
    const feed = screen.getByRole("list", { name: "Memory change feed" });
    expect(within(feed).getByText("zerohead")).toBeInTheDocument();
    expect(requestsSeen).toEqual([
      { before: undefined, path: "knowledge/note.md" },
      { before: change2.id, path: "knowledge/note.md" },
    ]);
    expect(screen.queryByRole("button", { name: "Load older" })).toBeNull();

    // Open diff and trigger undo -> conflict error shown in plain words AND feed row remains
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

    // Close dialog and assert the feed row is STILL in place
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(within(feed).getByText("Second change by Ada")).toBeInTheDocument();
    expect(within(feed).getByText("Initial note commit")).toBeInTheDocument();
  });

  it("approves, rejects, and removes proposals live on memory.proposal_resolved", async () => {
    const user = userEvent.setup();
    let proposals: MemoryProposal[] = [
      {
        id: "proposal-1000-1",
        path: "knowledge/p1.md",
        content: "# Proposal One\n\nDetails one.",
        author: { name: "Junior", id: "agent:agent-2" },
        message: "Add proposal one",
        created_at: 3000,
      },
      {
        id: "proposal-1000-2",
        path: "knowledge/p2.md",
        content: "# Proposal Two\n\nDetails two.",
        author: { name: "Junior", id: "agent:agent-2" },
        message: "Add proposal two",
        created_at: 2000,
      },
      {
        id: "proposal-1000-3",
        path: "knowledge/p3.md",
        content: "# Proposal Three\n\nDetails three.",
        author: { name: "Junior", id: "agent:agent-2" },
        message: "Add proposal three",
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
    expect(screen.getByText("Add proposal three")).toBeInTheDocument();

    // Approve first proposal
    await user.click(screen.getAllByRole("button", { name: "Approve" })[0]!);
    await waitFor(() => {
      expect(screen.queryByText("Add proposal one")).not.toBeInTheDocument();
    });
    expect(approvedIds).toEqual(["proposal-1000-1"]);

    // Reject second proposal
    await user.click(screen.getAllByRole("button", { name: "Reject" })[0]!);
    await waitFor(() => {
      expect(screen.queryByText("Add proposal two")).not.toBeInTheDocument();
    });
    expect(rejectedIds).toEqual(["proposal-1000-2"]);

    // Third proposal settled on another device via memory.proposal_resolved
    proposals = [];
    await act(async () => {
      sockets[0]!.triggerMessage({
        event: "memory.proposal_resolved",
        company_id: "comp-1",
        seq: 1,
        data: { proposal_id: "proposal-1000-3", resolution: "rejected" },
      });
    });
    await waitFor(() => {
      expect(screen.getByText("No pending proposals")).toBeInTheDocument();
    });
  });

  it("explains a stale proposal in plain words, keeps it listed, and lets the owner reject it", async () => {
    const user = userEvent.setup();
    let proposals: MemoryProposal[] = [
      {
        id: "proposal-1000-1",
        path: "knowledge/p1.md",
        content: "# Proposal One\n\nDetails one.",
        author: { name: "Junior", id: "agent:agent-2" },
        message: "Add proposal one",
        created_at: 3000,
      },
    ];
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
        case "memory.approve":
          ws.replyError(
            frame.id,
            "conflict",
            "page changed since the given base revision",
          );
          break;
        case "memory.reject":
          rejectedIds.push(String(frame.params?.proposal_id ?? ""));
          proposals = [];
          ws.replyOk(frame.id, {});
          break;
      }
    });
    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    expect(await screen.findByText("Add proposal one")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Approve" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "This page changed after the proposal was made. Reject it and let the agent propose again.",
    );
    // The proposal stays in the list, with both buttons usable.
    expect(screen.getByText("Add proposal one")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Approve" })).toBeEnabled();

    await user.click(screen.getByRole("button", { name: "Reject" }));
    await waitFor(() => {
      expect(screen.queryByText("Add proposal one")).not.toBeInTheDocument();
    });
    expect(rejectedIds).toEqual(["proposal-1000-1"]);
  });

  it("debounces search queries without calling memory.search on intermediate keystrokes and highlights structured snippets", async () => {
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
                  snippet: [
                    { text: "See [", matched: false },
                    { text: "SQLite", matched: true },
                    { text: "](https://example.com) per company.", matched: false },
                  ],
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

    // Typing "sqlite" must NOT fire memory.search for "s", "sq", "sql", "sqli", "sqlit"
    await user.type(input, "sqlite");
    expect(await screen.findByText("Database Choice")).toBeInTheDocument();
    expect(queries).toEqual(["sqlite"]);
    expect(screen.getByText("decisions/db.md")).toBeInTheDocument();
    expect(screen.getByText("SQLite").tagName).toBe("MARK");
    expect(screen.getByText(/See \[/)).toBeInTheDocument();

    await user.clear(input);
    await user.type(input, "nonexistent");
    expect(await screen.findByText("No matching pages")).toBeInTheDocument();
    expect(queries).toEqual(["sqlite", "nonexistent"]);
  });

  it("shows the automatic handoff notice and deletes a page with base_revision only after confirmation", async () => {
    const user = userEvent.setup();
    const deletedCalls: Array<{ path?: string; base_revision?: string }> = [];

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
                revision: "rev-handoff-1",
                changed_at: Date.now() - 10_000,
                changed_by: { name: "system", id: "system" },
              },
            });
            break;
          case "memory.list":
            ws.replyOk(frame.id, { pages: [] });
            break;
          case "memory.proposals":
            ws.replyOk(frame.id, { proposals: [] });
            break;
          case "agents.list":
            ws.replyOk(frame.id, { agents: [] });
            break;
          case "memory.delete":
            deletedCalls.push({
              path: frame.params?.path as string | undefined,
              base_revision: frame.params?.base_revision as string | undefined,
            });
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
      await screen.findByText(
        /written automatically by zerohead and is replaced after each run/i,
      ),
    ).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Delete" }));
    const dialog = await screen.findByRole("dialog");
    expect(deletedCalls).toEqual([]);

    await user.click(within(dialog).getByRole("button", { name: "Delete page" }));
    await waitFor(() => {
      expect(deletedCalls).toEqual([
        { path: "handoffs/task-4.md", base_revision: "rev-handoff-1" },
      ]);
    });
  });
});
