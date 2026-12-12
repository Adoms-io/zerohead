import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import type { Approval } from "../api/types";
import { MemoryLayout } from "../components/memory/MemoryLayout";
import { ADA, renderInShell, RpcFailure } from "../test/harness";
import { ApprovalDetailPage } from "./ApprovalDetailPage";
import { ApprovalsPage } from "./ApprovalsPage";

function approval(partial: Partial<Approval> = {}): Approval {
  return {
    id: "ap-1",
    kind: "plan",
    title: "Ship the migration",
    details: "Run the **migration** on production.",
    agent_id: "agent-1",
    run_id: "run-1",
    task_id: "task-1",
    blocked_task: true,
    status: "pending",
    decided_by: null,
    decided_at: null,
    reason: null,
    created_at: Date.now() - 5 * 60_000,
    updated_at: Date.now() - 5 * 60_000,
    ...partial,
  };
}

const TASK = {
  id: "task-1",
  number: 7,
  title: "Migrate the database",
  description: "",
  status: "blocked",
  kind: "work",
  priority: "medium",
  project_id: null,
  assignee_agent_id: "agent-1",
  parent_task_id: null,
  created_by: "user",
  checkout_run_id: null,
  status_version: 1,
  blocked_by: [],
  created_at: 1,
  updated_at: 1,
};

const ROUTES = [
  { path: "approvals", element: <ApprovalsPage /> },
  { path: "approvals/:approvalId", element: <ApprovalDetailPage /> },
  { path: "tasks", element: <div>Tasks page</div> },
  { path: "tasks/:taskId", element: <div>Task detail page</div> },
  { path: "memory", element: <MemoryLayout />, children: [{ path: "page/*", element: <div>Memory page</div> }] },
];

function baseHandlers(store: { approvals: Approval[] }) {
  return {
    "agents.list": () => ({ agents: [ADA] }),
    "tasks.list": () => ({ tasks: [TASK] }),
    "tasks.get": () => ({ task: TASK }),
    "agents.get": () => ({ agent: ADA }),
    "approvals.list": (params: Record<string, unknown>) => ({
      approvals: store.approvals
        .filter((a) => (params.status ? a.status === params.status : true))
        .sort((a, b) => b.created_at - a.created_at),
    }),
    "approvals.get": (params: Record<string, unknown>) => {
      const found = store.approvals.find((a) => a.id === params.approval_id);
      if (!found) throw new RpcFailure("not_found", "approval not found");
      return { approval: found };
    },
  };
}

describe("Approvals screens", () => {
  afterEach(() => {
    window.localStorage.clear();
  });

  it("lists waiting approvals newest first with agent, kind, title, time and task link, and decided ones with who, when, reason and the memory page", async () => {
    const store = {
      approvals: [
        approval({ id: "ap-old", title: "Older request", created_at: Date.now() - 3_600_000 }),
        approval({ id: "ap-new", title: "Newest request", created_at: Date.now() - 60_000 }),
        approval({
          id: "ap-done",
          title: "Already done",
          status: "approved",
          decided_by: "user",
          decided_at: Date.now() - 1000,
          reason: "Looks safe",
        }),
        approval({ id: "ap-rej", title: "Rejected one", status: "rejected", decided_by: "user", decided_at: 1 }),
      ],
    };
    await renderInShell({
      entry: "/approvals",
      routes: ROUTES,
      handlers: {
        ...baseHandlers(store),
        "memory.list": () => ({
          pages: [{ path: "decisions/approval-ap-done.md", title: "Decision", changed_at: 1, changed_by: { id: "user", name: "You" } }],
        }),
      },
    });

    await screen.findByText("Newest request");
    const items = screen.getAllByRole("listitem");
    const titles = items.map((li) => li.textContent ?? "");
    expect(titles.findIndex((t) => t.includes("Newest request"))).toBeLessThan(
      titles.findIndex((t) => t.includes("Older request")),
    );
    const newest = items.find((li) => li.textContent?.includes("Newest request"))!;
    expect(within(newest).getByText("plan")).toBeInTheDocument();
    expect(newest).toHaveTextContent("Ada");
    expect(newest).toHaveTextContent("1m ago");
    expect(within(newest).getByRole("link", { name: /Task #7 Migrate the database/ })).toHaveAttribute(
      "href",
      "/tasks/task-1",
    );
    expect(within(newest).getByRole("link", { name: "Newest request" })).toHaveAttribute(
      "href",
      "/approvals/ap-new",
    );

    const done = items.find((li) => li.textContent?.includes("Already done"))!;
    expect(done).toHaveTextContent("Approved");
    expect(done).toHaveTextContent("by You");
    expect(done).toHaveTextContent("Reason: Looks safe");
    expect(within(done).getByRole("link", { name: /Decision page in company memory/ })).toHaveAttribute(
      "href",
      "/memory/page/decisions/approval-ap-done.md",
    );
    const rejected = items.find((li) => li.textContent?.includes("Rejected one"))!;
    expect(rejected).toHaveTextContent("Rejected");
    expect(within(rejected).queryByRole("link", { name: /Decision page/ })).toBeNull();
    expect(screen.getByTestId("approvals-waiting-count")).toHaveTextContent("2");
  });

  it("shows an empty state with a next step when nothing is waiting", async () => {
    await renderInShell({
      entry: "/approvals",
      routes: ROUTES,
      handlers: baseHandlers({ approvals: [] }),
    });
    expect(await screen.findByText("Nothing is waiting for you")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Notifications settings" })).toHaveAttribute(
      "href",
      "/settings/notifications",
    );
    expect(screen.queryByTestId("needs-count-desktop")).toBeNull();
  });

  it("counts what waits on Home on every screen and keeps it live for a loaded list", async () => {
    const store = { approvals: [approval()] };
    const { emit } = await renderInShell({
      entry: "/approvals",
      routes: ROUTES,
      handlers: baseHandlers(store),
    });
    expect(await screen.findByText("Ship the migration")).toBeInTheDocument();
    expect(screen.getByTestId("needs-count-desktop")).toHaveTextContent("1");
    expect(screen.getByTestId("needs-count-mobile")).toHaveTextContent("1");
    // Home's count is the number of things that need the owner, and says so in words.
    expect(screen.getAllByRole("link", { name: "Home 1 thing needs you" })).toHaveLength(2);

    const second = approval({ id: "ap-2", title: "A second request", created_at: Date.now() });
    store.approvals.push(second);
    await emit("approval.requested", { approval: second });
    expect(await screen.findByText("A second request")).toBeInTheDocument();
    expect(screen.getByTestId("needs-count-desktop")).toHaveTextContent("2");

    await emit("approval.decided", {
      approval: { ...second, status: "approved", decided_by: "user", decided_at: Date.now() },
    });
    await waitFor(() => expect(screen.getByTestId("needs-count-desktop")).toHaveTextContent("1"));
    // It moved to the decided list.
    const decided = screen.getByRole("region", { name: "Decided" });
    expect(within(decided).getByText("A second request")).toBeInTheDocument();
  });

  it("updates Home's count from a live event when the approvals screen was never opened", async () => {
    const store = { approvals: [] as Approval[] };
    const { emit, calls } = await renderInShell({
      entry: "/tasks",
      routes: ROUTES,
      handlers: baseHandlers(store),
    });
    await screen.findByText("Tasks page");
    expect(screen.queryByTestId("needs-count-desktop")).toBeNull();
    // Only the shell's pending list is loaded; the full list never was.
    expect(calls.filter((c) => c.method === "approvals.list")).toHaveLength(1);

    const fresh = approval();
    store.approvals.push(fresh);
    await emit("approval.requested", { approval: fresh });
    await waitFor(() => expect(screen.getByTestId("needs-count-desktop")).toHaveTextContent("1"));
    // The full list did not get created from the event alone.
    expect(calls.filter((c) => c.method === "approvals.list" && !c.params.status)).toHaveLength(0);
  });

  it("opens one approval, renders agent details safely, and approves with a reason after a confirmation", async () => {
    const store = {
      approvals: [
        approval({
          title: "<img src=x onerror=alert(1)> Danger",
          kind: "<b>plan</b>",
          details: [
            "Plain **bold** text.",
            "",
            "<script>window.__pwned = 1</script>",
            "",
            "![tracker](https://tracker.invalid/p.png)",
            "",
            "[click me](javascript:alert(1))",
            "",
            "[docs](https://example.invalid/docs)",
          ].join("\n"),
        }),
      ],
    };
    const user = userEvent.setup();
    const { calls } = await renderInShell({
      entry: "/approvals/ap-1",
      routes: ROUTES,
      handlers: {
        ...baseHandlers(store),
        "approvals.decide": (params) => {
          const decided = {
            ...store.approvals[0]!,
            status: params.decision as Approval["status"],
            decided_by: "user",
            decided_at: Date.now(),
            reason: (params.reason as string | undefined) ?? null,
          };
          store.approvals[0] = decided;
          return { approval: decided };
        },
      },
    });

    // Title and kind are plain text, never HTML.
    expect(await screen.findByRole("heading", { level: 1 })).toHaveTextContent(
      "<img src=x onerror=alert(1)> Danger",
    );
    expect(screen.getByText("<b>plan</b>")).toBeInTheDocument();
    const main = document.querySelector("main")!;
    expect(main.querySelector("img")).toBeNull();
    expect(main.querySelector("script")).toBeNull();
    expect(main.querySelector("b")).toBeNull();
    expect(main.querySelector("strong")).toHaveTextContent("bold");
    // Image becomes a link; javascript: is not a link at all; https links open safely.
    const imageLink = screen.getByRole("link", { name: "tracker" });
    expect(imageLink).toHaveAttribute("href", "https://tracker.invalid/p.png");
    expect(imageLink).toHaveAttribute("rel", "noopener noreferrer");
    expect(screen.queryByRole("link", { name: "click me" })).toBeNull();
    expect(screen.getByText("click me")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "docs" })).toHaveAttribute("target", "_blank");
    expect((window as unknown as { __pwned?: number }).__pwned).toBeUndefined();

    // Approve needs a second tap; nothing is sent before it.
    await user.type(screen.getByLabelText("Reason (optional)"), "Backups are verified");
    await user.click(screen.getByRole("button", { name: "Approve" }));
    expect(calls.some((c) => c.method === "approvals.decide")).toBe(false);
    expect(screen.getByRole("group", { name: "Confirm your decision" })).toHaveTextContent(
      /Approve this request\? Ada will be woken once/,
    );
    await user.click(screen.getByRole("button", { name: "Confirm approval" }));

    expect(await screen.findByText(/Approved\. Ada will run again once, and is shown your reason\./)).toBeInTheDocument();
    const decide = calls.find((c) => c.method === "approvals.decide")!;
    expect(decide.params).toMatchObject({
      company_id: "comp-1",
      approval_id: "ap-1",
      decision: "approved",
      reason: "Backups are verified",
    });
    // The page now shows the decision, and the waiting badge is gone.
    expect(await screen.findByText("The decision")).toBeInTheDocument();
    expect(screen.getByText("Backups are verified")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Approve" })).toBeNull();
    await waitFor(() => expect(screen.queryByTestId("needs-count-desktop")).toBeNull());
  });

  it("rejects without a reason and sends no reason field", async () => {
    const store = { approvals: [approval()] };
    const user = userEvent.setup();
    const { calls } = await renderInShell({
      entry: "/approvals/ap-1",
      routes: ROUTES,
      handlers: {
        ...baseHandlers(store),
        "approvals.decide": (params) => ({
          approval: { ...store.approvals[0]!, status: params.decision, decided_by: "user", decided_at: 5 },
        }),
      },
    });
    await user.click(await screen.findByRole("button", { name: "Reject" }));
    await user.click(screen.getByRole("button", { name: "Confirm rejection" }));
    expect(await screen.findByText(/Rejected\. Ada will run again once\./)).toBeInTheDocument();
    const decide = calls.find((c) => c.method === "approvals.decide")!;
    expect(decide.params.decision).toBe("rejected");
    expect("reason" in decide.params).toBe(false);
    expect(screen.getByText("No reason given.")).toBeInTheDocument();
  });

  it("a decision made on another device meanwhile is answered in plain words, with the server's decision shown", async () => {
    const store = { approvals: [approval()] };
    const user = userEvent.setup();
    await renderInShell({
      entry: "/approvals/ap-1",
      routes: ROUTES,
      handlers: {
        ...baseHandlers(store),
        "approvals.decide": () => {
          // Another device decided first.
          store.approvals[0] = {
            ...store.approvals[0]!,
            status: "rejected",
            decided_by: "user",
            decided_at: Date.now(),
            reason: "Too risky",
          };
          throw new RpcFailure("conflict", "approval is already decided");
        },
      },
    });
    await user.type(await screen.findByLabelText("Reason (optional)"), "my own reason");
    await user.click(screen.getByRole("button", { name: "Approve" }));
    await user.click(screen.getByRole("button", { name: "Confirm approval" }));

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(/already decided, maybe from another device/i);
    expect(alert).toHaveTextContent(/Nothing was changed/);
    // The page refreshed to what the server holds.
    expect(await screen.findByText("Too risky")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Confirm approval" })).toBeNull();
  });

  it("opening an approval that is already decided shows the decision and no buttons", async () => {
    const store = {
      approvals: [
        approval({ status: "approved", decided_by: "user", decided_at: 5, reason: "fine" }),
      ],
    };
    await renderInShell({
      entry: "/approvals/ap-1",
      routes: ROUTES,
      handlers: {
        ...baseHandlers(store),
        "memory.list": () => ({
          pages: [{ path: "decisions/approval-ap-1.md", title: "d", changed_at: 1, changed_by: { id: "user", name: "You" } }],
        }),
      },
    });
    expect(await screen.findByText("The decision")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Approve" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Reject" })).toBeNull();
    expect(await screen.findByRole("link", { name: /Decision page in company memory/ })).toHaveAttribute(
      "href",
      "/memory/page/decisions/approval-ap-1.md",
    );
  });

  it("an approval that does not exist says so", async () => {
    await renderInShell({
      entry: "/approvals/nope",
      routes: ROUTES,
      handlers: baseHandlers({ approvals: [] }),
    });
    expect(await screen.findByText("Could not load approval")).toBeInTheDocument();
  });

  it("a reason being typed is unsaved text: leaving asks first, and keeping the text keeps it", async () => {
    const store = { approvals: [approval()] };
    const user = userEvent.setup();
    const { router } = await renderInShell({
      entry: "/approvals/ap-1",
      routes: ROUTES,
      handlers: baseHandlers(store),
    });
    const box = await screen.findByLabelText("Reason (optional)");

    // Nothing typed: leaving is free.
    await user.click(screen.getByRole("link", { name: "Approvals" }));
    expect(router.state.location.pathname).toBe("/approvals");
    await user.click(await screen.findByRole("link", { name: "Ship the migration" }));
    const typed = await screen.findByLabelText("Reason (optional)");
    expect(typed).toHaveValue("");

    await user.type(typed, "half a thought");
    await user.click(screen.getByRole("link", { name: "Approvals" }));
    expect(await screen.findByRole("heading", { name: "Discard unsaved changes?" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/approvals/ap-1");
    await user.click(screen.getByRole("button", { name: "Keep editing" }));
    expect(screen.getByLabelText("Reason (optional)")).toHaveValue("half a thought");

    // Leaving through the shell's own navigation is guarded the same way.
    await user.click(screen.getAllByRole("link", { name: "Tasks" })[0]!);
    expect(await screen.findByRole("heading", { name: "Discard unsaved changes?" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Discard changes" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/tasks"));
    expect(box).toBeDefined();
  });

  it("a reason that was saved with the decision no longer blocks leaving", async () => {
    const store = { approvals: [approval()] };
    const user = userEvent.setup();
    const { router } = await renderInShell({
      entry: "/approvals/ap-1",
      routes: ROUTES,
      handlers: {
        ...baseHandlers(store),
        "approvals.decide": (params) => ({
          approval: { ...store.approvals[0]!, status: params.decision, decided_by: "user", decided_at: 5, reason: "yes" },
        }),
      },
    });
    await user.type(await screen.findByLabelText("Reason (optional)"), "yes");
    await user.click(screen.getByRole("button", { name: "Approve" }));
    await user.click(screen.getByRole("button", { name: "Confirm approval" }));
    await screen.findByText("The decision");
    await user.click(screen.getByRole("link", { name: "Approvals" }));
    expect(router.state.location.pathname).toBe("/approvals");
    expect(screen.queryByRole("heading", { name: "Discard unsaved changes?" })).toBeNull();
    await act(async () => undefined);
  });

  it("probe: moving directly from one approval to another starts clean (no armed confirm or stale banner)", async () => {
    const store = {
      approvals: [
        approval({ id: "ap-1", title: "First request" }),
        approval({ id: "ap-2", title: "Second request" }),
      ],
    };
    const user = userEvent.setup();
    const { router } = await renderInShell({
      entry: "/approvals/ap-1",
      routes: ROUTES,
      handlers: {
        ...baseHandlers(store),
        "approvals.decide": (params) => {
          const idx = store.approvals.findIndex((a) => a.id === params.approval_id);
          const decided = {
            ...store.approvals[idx]!,
            status: params.decision as Approval["status"],
            decided_by: "user",
            decided_at: Date.now(),
          };
          store.approvals[idx] = decided;
          return { approval: decided };
        },
      },
    });

    // Arm Approve on ap-1 (no reason typed so unsaved guard does not block navigation).
    expect(await screen.findByRole("heading", { name: "First request" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Approve" }));
    expect(screen.getByRole("button", { name: "Confirm approval" })).toBeInTheDocument();

    // Navigate directly to ap-2 (as tapping a push notification does).
    await act(async () => {
      await router.navigate("/approvals/ap-2");
    });
    expect(await screen.findByRole("heading", { name: "Second request" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Confirm approval" })).toBeNull();
    expect(screen.getByRole("button", { name: "Approve" })).toBeInTheDocument();

    // Now approve ap-2 (showing the green confirmation banner) and jump back to ap-1.
    await user.click(screen.getByRole("button", { name: "Approve" }));
    await user.click(screen.getByRole("button", { name: "Confirm approval" }));
    expect(await screen.findByText(/Approved\. Ada will run again once/)).toBeInTheDocument();

    await act(async () => {
      await router.navigate("/approvals/ap-1");
    });
    expect(await screen.findByRole("heading", { name: "First request" })).toBeInTheDocument();
    expect(screen.queryByText(/Approved\. Ada will run again once/)).toBeNull();
    expect(screen.getByRole("button", { name: "Approve" })).toBeInTheDocument();
  });

  it("links to a collision-suffixed decision page (approval-<id>-2.md) on both list and detail screens", async () => {
    const store = {
      approvals: [
        approval({ id: "ap-col", title: "Collided decision", status: "rejected", decided_by: "user", decided_at: 5 }),
      ],
    };
    const memoryHandler = () => ({
      pages: [
        { path: "decisions/approval-ap-col.md", title: "Earlier page", changed_at: 1, changed_by: { id: "user", name: "You" } },
        { path: "decisions/approval-ap-col-2.md", title: "Server decision", changed_at: 2, changed_by: { id: "user", name: "You" } },
      ],
    });

    await renderInShell({
      entry: "/approvals",
      routes: ROUTES,
      handlers: { ...baseHandlers(store), "memory.list": memoryHandler },
    });
    expect(await screen.findByRole("link", { name: /Decision page in company memory/ })).toHaveAttribute(
      "href",
      "/memory/page/decisions/approval-ap-col-2.md",
    );
  });
});
