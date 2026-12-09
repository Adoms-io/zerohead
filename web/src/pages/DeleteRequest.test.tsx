import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { Approval } from "../api/types";
import { ADA, renderInShell } from "../test/harness";
import { ApprovalDetailPage } from "./ApprovalDetailPage";
import { ApprovalsPage } from "./ApprovalsPage";

/** A manager's request to delete an agent for good (`plan/23`), in Approvals. */

function asked(partial: Partial<Approval> = {}): Approval {
  return {
    id: "ap-delete",
    kind: "delete_agent",
    title: "Delete Tim",
    details: "We no longer need tooling.",
    agent_id: ADA.id,
    run_id: "run-1",
    task_id: null,
    blocked_task: false,
    status: "pending",
    decided_by: null,
    decided_at: null,
    reason: null,
    delete: { agent_id: "agent-tim", name: "Tim", title: "Toolsmith" },
    created_at: Date.now() - 60_000,
    updated_at: Date.now() - 60_000,
    ...partial,
  };
}

const ROUTES = [
  { path: "approvals", element: <ApprovalsPage /> },
  { path: "approvals/:approvalId", element: <ApprovalDetailPage /> },
];

async function open(decide: () => Approval, entry = "/approvals/ap-delete") {
  const store = { approvals: [asked()] };
  const rendered = await renderInShell({
    entry,
    routes: ROUTES,
    serverApiLevel: 24,
    handlers: {
      "agents.list": () => ({ agents: [ADA] }),
      "agents.get": () => ({ agent: ADA }),
      "approvals.list": () => ({ approvals: store.approvals }),
      "approvals.get": () => ({ approval: store.approvals[0] }),
      "approvals.decide": () => {
        store.approvals = [decide()];
        return { approval: store.approvals[0] };
      },
    },
  });
  return { user: userEvent.setup(), ...rendered };
}

describe("a request to delete an agent", () => {
  it("the list says who would go, in plain words", async () => {
    await open(() => asked(), "/approvals");
    expect(await screen.findByTestId("delete-line")).toHaveTextContent("Wants Tim, Toolsmith, deleted for good.");
  });

  it("shows the agent, its role, the asker and why, and approving is one confirmed decision", async () => {
    const { user, calls } = await open(() => asked({ status: "approved", decided_by: "user" }));
    const card = await screen.findByTestId("delete-request");
    expect(card).toHaveTextContent("Ada asks to delete an agent for good");
    expect(within(card).getByText("Tim")).toBeInTheDocument();
    expect(within(card).getByText("Toolsmith")).toBeInTheDocument();
    expect(within(card).getByText("We no longer need tooling.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Approve" }));
    expect(calls.filter((c) => c.method === "approvals.decide")).toHaveLength(0);
    await user.click(screen.getByRole("button", { name: "Confirm approval" }));
    await waitFor(() => expect(calls.filter((c) => c.method === "approvals.decide")).toHaveLength(1));
    expect(await screen.findByText(/Approved\. Tim is deleted for good\. Ada will run again once\./)).toBeInTheDocument();
  });

  it("a request the computer refused on approval says why, and that nothing was deleted", async () => {
    const { user } = await open(() =>
      asked({ status: "rejected", decided_by: "user", reason: "Not deleted: Tim is no longer below Ada." }),
    );
    await screen.findByTestId("delete-request");
    await user.click(screen.getByRole("button", { name: "Approve" }));
    await user.click(screen.getByRole("button", { name: "Confirm approval" }));
    expect(
      await screen.findByText(/Not deleted: Tim is no longer below Ada\. Nothing was deleted\./),
    ).toBeInTheDocument();
  });
});
