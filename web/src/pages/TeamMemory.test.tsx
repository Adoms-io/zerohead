import { screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { Team } from "../api/types";
import { teamMemoryPath } from "../lib/memory";
import { renderInShell } from "../test/harness";
import { MemoryPagesPage } from "./MemoryPagesPage";

// plan/22 milestone 4: the memory screens name a team's folder by its team, at level 22.

const ROUTES = [{ path: "memory", element: <MemoryPagesPage /> }];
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
});
