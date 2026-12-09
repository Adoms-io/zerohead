import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { Team } from "../api/types";
import { teamMemoryPath } from "../lib/memory";
import { renderInShell } from "../test/harness";
import { MemoryNewPage } from "./MemoryNewPage";
import { MemoryPagesPage } from "./MemoryPagesPage";

// plan/22 milestone 4: the memory screens name a team's folder by its team, at level 22.

const ROUTES = [
  { path: "memory", element: <MemoryPagesPage /> },
  { path: "memory/new", element: <MemoryNewPage /> },
  { path: "memory/page/*", element: <div>Page opened</div> },
];
const main = () => within(screen.getByRole("main"));
const DESIGN: Team = { id: "team-design", name: "Design", created_at: 1, updated_at: 1 };
const PATH = `teams/${DESIGN.id}/brand.md`;

const handlers = {
  "teams.list": () => ({ teams: [DESIGN] }),
  "memory.list": () => ({
    pages: [{ path: PATH, title: "Brand", changed_at: Date.now() - 60_000, changed_by: { name: "You", id: "user" } }],
  }),
};

describe("Team memory", () => {
  it("names a team's folder by its team", () => {
    expect(teamMemoryPath(PATH, [DESIGN])).toBe("teams/Design/brand.md");
    expect(teamMemoryPath(PATH, [])).toBe(PATH);
    expect(teamMemoryPath("knowledge/x.md", [DESIGN])).toBe("knowledge/x.md");
    expect(teamMemoryPath(`teams/${DESIGN.id}`, [DESIGN])).toBe(`teams/${DESIGN.id}`);
  });

  it("the pages list says teams/Design at level 22", async () => {
    await renderInShell({ entry: "/memory", routes: ROUTES, handlers, serverApiLevel: 22 });
    expect(await main().findByText("teams/Design/brand.md")).toBeInTheDocument();
  });

  it("keeps the folder's id below level 22", async () => {
    await renderInShell({ entry: "/memory", routes: ROUTES, handlers, serverApiLevel: 21 });
    expect(await main().findByText(PATH)).toBeInTheDocument();
  });

  it("the owner makes a page in a team's folder from New page, under its team's name", async () => {
    const user = userEvent.setup();
    const { calls } = await renderInShell({
      entry: "/memory/new",
      routes: ROUTES,
      handlers: {
        ...handlers,
        "memory.write": () => ({
          change: { id: "c1", author_name: "You", author_id: "user", message: "", changed_at: 1, paths: [], changed: true },
          page: { path: PATH, title: "Brand", content: "# Brand", revision: "r1" },
        }),
      },
      serverApiLevel: 22,
    });
    const folder = await main().findByLabelText("Folder");
    await waitFor(() =>
      expect(within(folder).getByRole("option", { name: /^teams\/Design\// })).toBeInTheDocument(),
    );
    await user.selectOptions(folder, `teams/${DESIGN.id}`);
    await user.type(main().getByLabelText("File name"), "brand");
    expect(main().getByText("Will be saved as teams/Design/brand.md")).toBeInTheDocument();
    await user.type(main().getByLabelText("Markdown content"), "# Brand");
    await user.click(main().getByRole("button", { name: "Create page" }));
    await waitFor(() =>
      expect(calls.find((c) => c.method === "memory.write")?.params).toMatchObject({ path: PATH }),
    );
  });

  it("offers no team folder below level 22", async () => {
    await renderInShell({ entry: "/memory/new", routes: ROUTES, handlers, serverApiLevel: 21 });
    const folder = await main().findByLabelText("Folder");
    expect(within(folder).queryByRole("option", { name: /^teams\// })).toBeNull();
  });
});
