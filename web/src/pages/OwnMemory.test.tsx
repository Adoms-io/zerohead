import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { Agent, MemoryProposal } from "../api/types";
import { AgentMemoryScope } from "../components/memory/AgentMemoryScope";
import { ADA, RpcFailure, renderInShell } from "../test/harness";
import { AgentDetailPage } from "./AgentDetailPage";
import { AgentsPage } from "./AgentsPage";
import { HomePage } from "./HomePage";
import { MemoryPageViewPage } from "./MemoryPageViewPage";
import { MemoryNewPage } from "./MemoryNewPage";
import { MemoryPagesPage } from "./MemoryPagesPage";
import { MemoryProposalsPage } from "./MemoryProposalsPage";

// Agents that work on their own (plan/14): Team's group, their memory screens with `agent_id`,
// and Home counting their proposals with the rest.

const SOL: Agent = { ...ADA, id: "agent-sol", name: "Sol", title: "Assistant", independent: true, trust: "low" };
const main = () => within(screen.getByRole("main"));
const PROPOSAL: MemoryProposal = {
  id: "p-own",
  path: "knowledge/trip.md",
  content: "# Trip\n",
  author: { name: "Sol", id: "agent:agent-sol" },
  message: "Add trip",
  created_at: Date.now() - 5000,
};

const scoped = (params: Record<string, unknown>) => params.agent_id === SOL.id;

const handlers = {
  "agents.list": () => ({ agents: [ADA, SOL] }),
  "agents.get": () => ({ agent: SOL }),
  "memory.list": (p: Record<string, unknown>) => ({
    pages: scoped(p)
      ? [{ path: "knowledge/owner.md", title: "The owner", changed_at: Date.now() - 60_000, changed_by: null }]
      : [{ path: "company/plan.md", title: "Company plan", changed_at: Date.now() - 60_000, changed_by: null }],
  }),
  "memory.read": (p: Record<string, unknown>) => ({
    page: {
      path: String(p.path),
      title: scoped(p) ? "The owner" : "Company plan",
      content: scoped(p) ? "# The owner\n\nLikes short answers.\n" : "# Company plan\n",
      revision: "rev-1",
      changed_at: Date.now() - 60_000,
      changed_by: null,
    },
  }),
  "memory.changes": () => ({ changes: [], next_before: null }),
  "memory.proposals": (p: Record<string, unknown>) => ({ proposals: scoped(p) ? [PROPOSAL] : [] }),
};

const ROUTES = [
  { index: true, element: <HomePage /> },
  { path: "agents", element: <AgentsPage /> },
  { path: "agents/:agentId", element: <AgentDetailPage /> },
  {
    path: "agents/:agentId/memory",
    element: <AgentMemoryScope />,
    children: [
      { index: true, element: <MemoryPagesPage /> },
      { path: "page/*", element: <MemoryPageViewPage /> },
      { path: "proposals", element: <MemoryProposalsPage /> },
    ],
  },
  { path: "memory/proposals", element: <div>Company proposals</div> },
];

describe("Agents on their own", () => {
  it("Team lists them after the tree, in a group of their own", async () => {
    await renderInShell({ entry: "/agents", routes: ROUTES, handlers, serverApiLevel: 10 });
    const own = await screen.findByTestId("on-their-own");
    expect(within(own).getByRole("heading", { name: "On their own" })).toBeInTheDocument();
    expect(within(own).getByRole("link", { name: /Sol/ })).toHaveAttribute("href", "/agents/agent-sol");
    const team = main().getByRole("list", { name: "Your team" });
    expect(within(team).queryByText("Sol")).toBeNull();
    expect(within(team).getByText("Ada")).toBeInTheDocument();
  });

  it("their memory screens ask with agent_id and link inside that memory", async () => {
    const user = userEvent.setup();
    const { calls } = await renderInShell({
      entry: "/agents/agent-sol/memory",
      routes: ROUTES,
      handlers,
      serverApiLevel: 10,
    });
    const pages = await main().findByRole("list", { name: "Memory pages" });
    expect(pages).toHaveTextContent("The owner");
    expect(pages).not.toHaveTextContent("Company plan");
    expect(main().getByText(/It waits for your review before Sol can read it\./)).toBeInTheDocument();
    // The screen asks its agent's memory; the shell's setup steps still look at company memory.
    expect(calls.some((c) => c.method === "memory.list" && c.params.agent_id === SOL.id)).toBe(true);
    expect(calls.some((c) => c.method === "memory.proposals" && c.params.agent_id === SOL.id)).toBe(true);
    await user.click(within(pages).getByRole("link", { name: /The owner/ }));
    expect(await main().findByRole("article")).toHaveTextContent("Likes short answers.");
    expect(calls.find((c) => c.method === "memory.read")?.params.agent_id).toBe(SOL.id);
  });

  it("Home counts their proposals and Read it opens their memory's review", async () => {
    await renderInShell({ entry: "/", routes: ROUTES, handlers, serverApiLevel: 10 });
    const link = await waitFor(() => {
      const found = main()
        .getAllByRole("link", { name: "Read it" })
        .find((a) => a.getAttribute("href") === "/agents/agent-sol/memory/proposals");
      expect(found).toBeDefined();
      return found!;
    });
    expect(link).toBeInTheDocument();
  });

  it("an older computer is never asked about an agent's own memory", async () => {
    const { calls } = await renderInShell({ entry: "/", routes: ROUTES, handlers, serverApiLevel: 9 });
    await screen.findByRole("heading", { level: 1 });
    await new Promise((r) => setTimeout(r, 50));
    expect(calls.some((c) => "agent_id" in c.params && c.method.startsWith("memory."))).toBe(false);
  });
});

describe("The words of an agent's own memory", () => {
  it("name its memory, not company memory", async () => {
    await renderInShell({
      entry: "/agents/agent-sol/memory/proposals",
      routes: ROUTES,
      handlers: { ...handlers, "memory.proposals": () => ({ proposals: [] }) },
      serverApiLevel: 10,
    });
    expect(
      await main().findByText(/When an agent with low trust writes to Sol's memory, its changes wait here/),
    ).toBeInTheDocument();
  });
});

describe("Home with agents on their own", () => {
  it("keeps the same hooks as agents switch on: no React warning", async () => {
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      await renderInShell({ entry: "/", routes: ROUTES, handlers, serverApiLevel: 10 });
      await waitFor(() =>
        expect(
          main()
            .getAllByRole("link", { name: "Read it" })
            .some((a) => a.getAttribute("href") === "/agents/agent-sol/memory/proposals"),
        ).toBe(true),
      );
      const changedSize = errors.mock.calls.filter((args) => String(args[0]).includes("changed size"));
      expect(changedSize).toEqual([]);
    } finally {
      errors.mockRestore();
    }
  });

  it("names a failed own-memory answer, and Try again asks it again", async () => {
    const user = userEvent.setup();
    let failOnce = true;
    await renderInShell({
      entry: "/",
      routes: ROUTES,
      handlers: {
        ...handlers,
        "memory.proposals": (p: Record<string, unknown>) => {
          if (scoped(p) && failOnce) {
            failOnce = false;
            throw new RpcFailure("internal", "memory is unavailable right now");
          }
          return { proposals: scoped(p) ? [PROPOSAL] : [] };
        },
      },
      serverApiLevel: 10,
    });
    const notice = await main().findByText(/Part of this could not be loaded/);
    await user.click(within(notice).getByRole("button", { name: "Try again" }));
    await waitFor(() =>
      expect(
        main()
          .getAllByRole("link", { name: "Read it" })
          .some((a) => a.getAttribute("href") === "/agents/agent-sol/memory/proposals"),
      ).toBe(true),
    );
  });

  it("says who reads a page waiting in an agent's own memory", async () => {
    await renderInShell({ entry: "/", routes: ROUTES, handlers, serverApiLevel: 10 });
    expect(await main().findByText(/It waits for your review before Sol can read it\./)).toBeInTheDocument();
  });
});

describe("An agent's page and its own memory", () => {
  const TEAM_ADA: Agent = { ...ADA, independent: false };
  const ownHandlers = (agent: { current: Agent }, ownPages: { current: unknown[] | null }) => ({
    ...handlers,
    "agents.list": () => ({ agents: [agent.current, SOL] }),
    "agents.get": (p: Record<string, unknown>) => ({ agent: p.agent_id === SOL.id ? SOL : agent.current }),
    "memory.list": (p: Record<string, unknown>) => {
      if (p.agent_id === ADA.id) {
        if (ownPages.current === null) {
          throw new RpcFailure("invalid", "Ada does not work on its own and has no memory of its own");
        }
        return { pages: ownPages.current };
      }
      return handlers["memory.list"](p);
    },
    "memory.proposals": (p: Record<string, unknown>) =>
      p.agent_id === ADA.id ? { proposals: [] } : handlers["memory.proposals"](p),
  });

  it("shows its memory as soon as it is switched to work on its own", async () => {
    const agent = { current: TEAM_ADA };
    const ownPages: { current: unknown[] | null } = { current: null };
    const { emit } = await renderInShell({
      entry: `/agents/${ADA.id}`,
      routes: ROUTES,
      handlers: ownHandlers(agent, ownPages),
      serverApiLevel: 10,
    });
    await main().findByRole("heading", { level: 1, name: "Ada" });
    await waitFor(() => expect(screen.queryByTestId("agent-memory")).toBeNull());

    agent.current = { ...TEAM_ADA, independent: true };
    ownPages.current = [{ path: "knowledge/owner.md", title: "The owner", changed_at: Date.now(), changed_by: null }];
    await emit("agent.updated", { agent: agent.current });
    const section = await screen.findByTestId("agent-memory");
    await waitFor(() => expect(section).toHaveTextContent("with 1 page."));
  });

  it("shows its memory as soon as the owner saves Works on its own, with no event", async () => {
    const user = userEvent.setup();
    const agent = { current: TEAM_ADA };
    const ownPages: { current: unknown[] | null } = { current: null };
    await renderInShell({
      entry: `/agents/${ADA.id}`,
      routes: ROUTES,
      handlers: {
        ...ownHandlers(agent, ownPages),
        "agents.update": (p: Record<string, unknown>) => {
          agent.current = { ...agent.current, independent: Boolean(p.independent) };
          ownPages.current = [{ path: "knowledge/owner.md", title: "The owner", changed_at: Date.now(), changed_by: null }];
          return { agent: agent.current };
        },
      },
      serverApiLevel: 10,
    });
    await main().findByRole("heading", { level: 1, name: "Ada" });
    await waitFor(() => expect(screen.queryByTestId("agent-memory")).toBeNull());
    // The line is changed on the page itself (`plan/16`).
    await user.click(main().getByRole("button", { name: /^Works on its own/ }));
    await user.click(main().getByRole("switch", { name: "Works on its own" }));
    await user.click(main().getByRole("button", { name: "Save" }));
    const section = await screen.findByTestId("agent-memory");
    await waitFor(() => expect(section).toHaveTextContent("with 1 page."));
  });

  it("its memory screen says a team agent has none, never that it is empty", async () => {
    const agent = { current: TEAM_ADA };
    const ownPages: { current: unknown[] | null } = { current: null };
    const { router } = await renderInShell({
      entry: `/agents/${ADA.id}`,
      routes: ROUTES,
      handlers: ownHandlers(agent, ownPages),
      serverApiLevel: 10,
    });
    await main().findByRole("heading", { level: 1, name: "Ada" });
    await new Promise((r) => setTimeout(r, 20));
    await router.navigate(`/agents/${ADA.id}/memory`);
    expect(await main().findByText(/has no memory of its own/)).toBeInTheDocument();
    expect(main().queryByText("Memory is empty.")).toBeNull();
  });

  it("keeps its memory on its page after it is switched off", async () => {
    const agent = { current: TEAM_ADA };
    const ownPages: { current: unknown[] | null } = {
      current: [
        { path: "a.md", title: "A", changed_at: 1, changed_by: null },
        { path: "b.md", title: "B", changed_at: 1, changed_by: null },
      ],
    };
    await renderInShell({
      entry: `/agents/${ADA.id}`,
      routes: ROUTES,
      handlers: ownHandlers(agent, ownPages),
      serverApiLevel: 10,
    });
    const section = await screen.findByTestId("agent-memory");
    await waitFor(() =>
      expect(section).toHaveTextContent("Ada uses company memory again. Its own memory is kept, with 2 pages"),
    );
    expect(within(section).getByRole("link", { name: "Open its memory" })).toHaveAttribute(
      "href",
      `/agents/${ADA.id}/memory`,
    );
  });

  it("an agent on its own with no budget is pointed at one", async () => {
    await renderInShell({ entry: `/agents/${SOL.id}`, routes: ROUTES, handlers, serverApiLevel: 10 });
    expect(await main().findByText(/None of its own yet, so only the company's budget caps it/)).toBeInTheDocument();
    expect(main().getByRole("link", { name: "Give it a budget" })).toHaveAttribute("href", "/budgets");
    expect(await screen.findByTestId("agent-memory")).toHaveTextContent("Sol has a memory of its own");
  });
});

describe("An archived agent's own memory", () => {
  // Archived (plan/12): the owner still reads its own memory, under its name, and nothing on
  // these screens writes to it until it is restored.
  const ARCHIVED: Agent = { ...SOL, status: "paused", archived_at: Date.now() - 86_400_000 };
  const archivedHandlers = {
    ...handlers,
    "agents.list": (p: Record<string, unknown>) => ({
      agents: p.archived ? [ARCHIVED] : p.deleted ? [] : [ADA],
    }),
    "agents.get": () => ({ agent: ARCHIVED }),
  };

  it("is read under its name, with nothing that writes", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/agents/agent-sol/memory",
      routes: ROUTES,
      handlers: archivedHandlers,
      serverApiLevel: 10,
    });
    const pages = await main().findByRole("list", { name: "Memory pages" });
    expect(pages).toHaveTextContent("The owner");
    expect(await main().findByText("Sol is archived. Its memory can be read; restore Sol to change it.")).toBeInTheDocument();
    expect(main().getByRole("link", { name: "Sol" })).toHaveAttribute("href", "/agents/agent-sol");
    expect(main().queryByRole("link", { name: "New page" })).toBeNull();
    // Its waiting page is not put to the owner, who cannot decide it while Sol is archived.
    expect(main().queryByText(/It waits for your review/)).toBeNull();

    await user.click(within(pages).getByRole("link", { name: /The owner/ }));
    expect(await main().findByRole("article")).toHaveTextContent("Likes short answers.");
    expect(main().queryByRole("button", { name: "Edit" })).toBeNull();
    expect(main().queryByRole("button", { name: "Delete" })).toBeNull();
  });

  it("its page keeps the way into its memory, to read, with nothing to review", async () => {
    await renderInShell({
      entry: "/agents/agent-sol",
      routes: ROUTES,
      handlers: archivedHandlers,
      serverApiLevel: 10,
    });
    const section = await screen.findByTestId("agent-memory");
    expect(
      await within(section).findByText(
        "Sol is archived. Its memory is kept, with 1 page, for you to read; nothing writes to it until you restore Sol.",
      ),
    ).toBeInTheDocument();
    expect(within(section).getByRole("link", { name: "Open its memory" })).toHaveAttribute(
      "href",
      "/agents/agent-sol/memory",
    );
    expect(within(section).queryByText(/for your review/)).toBeNull();
  });

  it("shows what waits for review, with no Approve or Reject", async () => {
    await renderInShell({
      entry: "/agents/agent-sol/memory/proposals",
      routes: ROUTES,
      handlers: {
        ...archivedHandlers,
        // No name stored with it: only the agents the screen knows, archived too, can name Sol.
        "memory.proposals": () => ({ proposals: [{ ...PROPOSAL, author: { name: "", id: "agent:agent-sol" } }] }),
      },
      serverApiLevel: 10,
    });
    expect(await main().findByText("knowledge/trip.md")).toBeInTheDocument();
    expect(await main().findByText("Sol", { selector: "span" })).toBeInTheDocument();
    expect(main().queryByRole("button", { name: "Approve" })).toBeNull();
    expect(main().queryByRole("button", { name: "Reject" })).toBeNull();
  });

  it("offers no form for a new page", async () => {
    await renderInShell({
      entry: "/agents/agent-sol/memory/new",
      routes: [
        {
          path: "agents/:agentId/memory",
          element: <AgentMemoryScope />,
          children: [{ path: "new", element: <MemoryNewPage /> }],
        },
      ],
      handlers: archivedHandlers,
      serverApiLevel: 10,
    });
    expect(await main().findByText("Sol is archived. Its memory can be read; restore Sol to change it.")).toBeInTheDocument();
    expect(main().queryByRole("button", { name: /Create|Save/ })).toBeNull();
  });
});

describe("A deleted agent's own memory", () => {
  // Deleted (plan/12 §5): its memory went with its folder. Nothing asks for it or offers it.
  const DELETED: Agent = {
    ...SOL,
    status: "paused",
    archived_at: Date.now() - 2 * 86_400_000,
    deleted_at: Date.now() - 86_400_000,
  };
  const gone = () => {
    throw new RpcFailure("not_found", "agent agent-sol");
  };
  const deletedHandlers = {
    ...handlers,
    "agents.list": (p: Record<string, unknown>) => ({
      agents: p.deleted ? [DELETED] : p.archived ? [] : [ADA],
    }),
    "agents.get": () => ({ agent: DELETED }),
    "memory.list": (p: Record<string, unknown>) => (scoped(p) ? gone() : handlers["memory.list"](p)),
    "memory.proposals": (p: Record<string, unknown>) => (scoped(p) ? gone() : { proposals: [] }),
  };

  it("its page has no Memory section and asks nothing about it", async () => {
    const { calls } = await renderInShell({
      entry: "/agents/agent-sol",
      routes: ROUTES,
      handlers: deletedHandlers,
      serverApiLevel: 10,
    });
    expect(await main().findByText(/Sol was deleted for good/)).toBeInTheDocument();
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.queryByTestId("agent-memory")).toBeNull();
    expect(calls.some((c) => c.method.startsWith("memory.") && c.params.agent_id === SOL.id)).toBe(false);
  });

  it("its memory screens say it went with the agent", async () => {
    const { calls } = await renderInShell({
      entry: "/agents/agent-sol/memory",
      routes: ROUTES,
      handlers: deletedHandlers,
      serverApiLevel: 10,
    });
    expect(
      await main().findByText("Sol, deleted was deleted for good, and its memory with it."),
    ).toBeInTheDocument();
    expect(main().queryByText(/is archived/)).toBeNull();
    expect(main().queryByRole("list", { name: "Memory pages" })).toBeNull();
    expect(calls.some((c) => c.method.startsWith("memory.") && c.params.agent_id === SOL.id)).toBe(false);
  });
});
