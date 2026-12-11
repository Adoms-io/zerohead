import { cleanup, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import type { Routine } from "../api/types";
import { ADA, renderInShell, type RpcHandlers } from "../test/harness";
import { RoutineDetailPage } from "./RoutineDetailPage";
import { RoutinesPage } from "./RoutinesPage";

afterEach(() => {
  cleanup();
  window.localStorage.clear();
});

const ROUTES = [
  { path: "routines", element: <RoutinesPage /> },
  { path: "routines/:routineId", element: <RoutineDetailPage /> },
];

const ROUTINE: Routine = {
  id: "routine-1",
  title: "Morning check",
  instructions: "Read the inbox.",
  agent_id: ADA.id,
  schedule: { kind: "daily", at: "09:00" },
  time_zone: "UTC",
  paused: false,
  notify: "each_time",
  next_due_at: Date.UTC(2030, 0, 1, 9, 0),
  created_at: 1,
  updated_at: 1,
};

function computer() {
  const handlers: RpcHandlers = {
    "agents.list": () => ({ agents: [ADA] }),
    "routines.list": () => ({ routines: [ROUTINE] }),
    "tasks.list": () => ({ tasks: [] }),
    "routines.run_now": () => {
      throw new Error("not reached in this test");
    },
  };
  return handlers;
}

describe("Routines (plan/20)", () => {
  it("asks nothing of a computer older than routines, on the list or a routine's page", async () => {
    for (const entry of ["/routines", "/routines/routine-1"]) {
      const { calls } = await renderInShell({ entry, routes: ROUTES, handlers: computer(), serverApiLevel: 16 });
      const main = await screen.findByRole("main");
      expect(
        await within(main).findByText("This computer runs a zerohead without routines. Update it to use them."),
      ).toBeInTheDocument();
      expect(within(main).queryByRole("button", { name: "New routine" })).toBeNull();
      expect(calls.filter((c) => c.method.startsWith("routines."))).toEqual([]);
      // Nor its tasks: a computer that knows no `routine_id` would answer with every task.
      expect(calls.filter((c) => c.method === "tasks.list" && "routine_id" in c.params)).toEqual([]);
      cleanup();
    }
  });

  it("lists each routine in words at level 17, and Run now asks before it sends anything", async () => {
    const { calls } = await renderInShell({
      entry: "/routines/routine-1",
      routes: ROUTES,
      handlers: computer(),
      serverApiLevel: 17,
    });
    const main = await screen.findByRole("main");
    expect(await within(main).findByRole("heading", { level: 1, name: "Morning check" })).toBeInTheDocument();
    await userEvent.click(within(main).getByRole("button", { name: "Run now" }));
    expect(await screen.findByRole("dialog", { name: "Give Ada this task now?" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Go back" }));
    expect(calls.filter((c) => c.method === "routines.run_now")).toEqual([]);
  });
});
