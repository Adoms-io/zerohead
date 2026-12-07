import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { Agent, MemoryProposal } from "../api/types";
import { AgentMemoryScope } from "../components/memory/AgentMemoryScope";
import { ADA, renderInShell } from "../test/harness";
import { AgentsPage } from "./AgentsPage";
import { HomePage } from "./HomePage";
import { MemoryPageViewPage } from "./MemoryPageViewPage";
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
