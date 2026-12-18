import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { MemoryChange, MemoryPage } from "../api/types";
import { ADA, NEVER_ANSWERED, RpcFailure, renderInShell } from "../test/harness";
import { MemoryNewPage } from "./MemoryNewPage";
import { MemoryPageViewPage } from "./MemoryPageViewPage";
import { MemoryPagesPage } from "./MemoryPagesPage";

const ROUTES = [
  { path: "memory/new", element: <MemoryNewPage /> },
  { path: "memory", element: <MemoryPagesPage /> },
  { path: "memory/proposals", element: <div>Proposals</div> },
  { path: "memory/page/*", element: <MemoryPageViewPage /> },
];
const main = () => within(screen.getByRole("main"));

const PAGE: MemoryPage = {
  path: "decisions/database.md",
  title: "Database choice",
  content: "# Database choice\n\nWe use SQLite.\n",
  revision: "rev-2",
  changed_at: Date.now() - 60_000,
  changed_by: { name: "You", id: "user" },
};
const change = (id: string, message: string, action: "added" | "modified"): MemoryChange => ({
  id: id.repeat(40),
  author_name: "Ada",
  author_id: "agent:agent-1",
  message,
  changed_at: Date.now() - 60_000,
  paths: [{ path: PAGE.path, action }],
  changed: true,
});

describe("Memory", () => {
  it.each([52, 53])("offers Notes and People starting at level 53 (server %i)", async (level) => {
    await renderInShell({ entry: "/memory/new", routes: ROUTES, handlers: {}, serverApiLevel: level });
    const folder = within(await main().findByLabelText("Folder"));
    for (const name of ["notes/ — Notes", "people/ — People"]) {
      expect(Boolean(folder.queryByRole("option", { name }))).toBe(level >= 53);
    }
  });

  it("is empty: says so and what to do", async () => {
    await renderInShell({ entry: "/memory", routes: ROUTES, handlers: {} });
    expect(await screen.findByRole("heading", { level: 1, name: "Memory is empty." })).toBeInTheDocument();
    expect(main().getByText("Write a page, or let an agent write one as it works.")).toBeInTheDocument();
  });

  it("is loading: one moment, no count of pages", async () => {
    await renderInShell({ entry: "/memory", routes: ROUTES, handlers: { "memory.list": () => NEVER_ANSWERED } });
    expect(await screen.findByRole("heading", { level: 1, name: "One moment." })).toBeInTheDocument();
  });

  it("waiting for review: the title counts it, a slip says who wrote it and Read it opens the review", async () => {
    await renderInShell({
      entry: "/memory",
      routes: ROUTES,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "memory.list": () => ({ pages: [{ path: PAGE.path, title: PAGE.title, changed_at: PAGE.changed_at, changed_by: { name: "You", id: "user" } }] }),
        "memory.proposals": () => ({
          proposals: [
            { id: "p-1", path: "knowledge/refunds.md", content: "# Refunds\n", author: { name: "Ada", id: "agent:agent-1" }, message: "Add refunds", created_at: Date.now() - 5000 },
          ],
        }),
      },
    });
    expect(await screen.findByRole("heading", { level: 1 })).toHaveTextContent("One page waits for your review.");
    const slips = within(main().getByRole("list", { name: "Memory pages waiting for your review" }));
    expect(slips.getByText(/Ada/)).toBeInTheDocument();
    expect(slips.getByRole("link", { name: "Read it" })).toHaveAttribute("href", "/memory/proposals");
    expect(main().getByRole("list", { name: "Memory pages" })).toHaveTextContent("Database choice");
    // One Main button on the screen: Read it. New page is a plain button.
    expect(document.querySelectorAll("main .btn-main")).toHaveLength(1);
    expect(main().getByRole("link", { name: "New page" })).not.toHaveClass("btn-main");
  });
});

describe("One memory page", () => {
  const handlers = (undone: string[]) => ({
    "agents.list": () => ({ agents: [ADA] }),
    "memory.read": () => ({ page: PAGE }),
    "memory.changes": () => ({
      changes: [change("2", "Say how it is stored", "modified"), change("1", "Record the choice", "added")],
      next_before: null,
    }),
    "memory.undo": (params: Record<string, unknown>) => {
      undone.push(String(params.change_id ?? params.id));
      return { change: change("3", "Undo", "modified") };
    },
  });

  it("says the page once, with its history, and Undo asks before it reverts anything", async () => {
    const undone: string[] = [];
    const user = userEvent.setup();
    await renderInShell({ entry: `/memory/page/${PAGE.path}`, routes: ROUTES, handlers: handlers(undone) });
    expect(await screen.findByRole("heading", { level: 1, name: "Database choice" })).toBeInTheDocument();
    // The title in the page's own first heading is not said a second time.
    expect(screen.getAllByRole("heading", { level: 1 })).toHaveLength(1);
    expect(main().getByRole("article")).toHaveTextContent("We use SQLite.");

    const history = within(await screen.findByRole("list", { name: "History of this page" }));
    expect(history.getAllByRole("listitem")).toHaveLength(2);
    expect(history.getByText("Say how it is stored")).toBeInTheDocument();

    await user.click(history.getAllByRole("button", { name: "Undo" })[0]!);
    const dialog = await screen.findByRole("dialog", { name: "Undo this change?" });
    expect(undone).toEqual([]);
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(undone).toEqual([]);

    await user.click(history.getAllByRole("button", { name: "Undo" })[0]!);
    await user.click(await within(await screen.findByRole("dialog", { name: "Undo this change?" })).findByRole("button", { name: "Undo change" }));
    await waitFor(() => expect(undone).toHaveLength(1));
  });

  it("Delete says where a deleted page can be brought back, and it is not the page's own history", async () => {
    const user = userEvent.setup();
    await renderInShell({ entry: `/memory/page/${PAGE.path}`, routes: ROUTES, handlers: handlers([]) });
    await screen.findByRole("heading", { level: 1, name: "Database choice" });
    await user.click(main().getByRole("button", { name: "Delete" }));
    const dialog = await screen.findByRole("dialog", { name: "Delete memory page?" });
    expect(dialog).toHaveTextContent("in the Changes feed");
    expect(dialog).not.toHaveTextContent("in the page's history");
  });

  it("undoing the change that wrote the page does not end on an error screen", async () => {
    const user = userEvent.setup();
    let removed = false;
    await renderInShell({
      entry: `/memory/page/${PAGE.path}`,
      routes: ROUTES,
      handlers: {
        ...handlers([]),
        "memory.read": () => {
          if (removed) throw new RpcFailure("not_found", "no such page");
          return { page: PAGE };
        },
        "memory.changes": () => ({ changes: [change("1", "Record the choice", "added")], next_before: null }),
        "memory.undo": () => {
          removed = true;
          return { change: change("3", "Undo", "modified") };
        },
      },
    });
    const history = within(await screen.findByRole("list", { name: "History of this page" }));
    await user.click(history.getByRole("button", { name: "Undo" }));
    await user.click(await within(await screen.findByRole("dialog", { name: "Undo this change?" })).findByRole("button", { name: "Undo change" }));
    expect(await screen.findByText(/removed this page/i)).toBeInTheDocument();
    expect(screen.queryByText("Could not load memory page")).toBeNull();
    expect(main().getByRole("link", { name: /Memory/ })).toBeInTheDocument();
  });
});
