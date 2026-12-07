import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { TRIGGERS_API_LEVEL } from "../api/serverInfo";
import type { Connector, Trigger } from "../api/types";
import { ADA, COMPANY, renderInShell, type RpcHandlers } from "../test/harness";
import { TriggersCard } from "./TriggersCard";

const connector: Connector = {
  id: "c-gmail",
  kind: "composio",
  slug: "gmail",
  name: "Gmail",
  url: "",
  auth: { type: "none" },
  headers: {},
  enabled: true,
  approval: { type: "always" },
  preset: null,
  credential_set: false,
  composio: { toolkit: "gmail", version: "20260101_00", account_id: "ca-1", account_status: "active" },
} as Connector;

const trigger: Trigger = {
  id: "t1",
  connector_id: "c-gmail",
  toolkit: "gmail",
  slug: "GMAIL_NEW_GMAIL_MESSAGE",
  name: "New email",
  config: {},
  rule: "create_task",
  agent_id: ADA.id,
  per_hour: 6,
  per_day: 30,
  resume: "owner",
  paused: false,
  held: { cap: "day", limit: 30, since: 1 },
  tasks_today: 30,
  created_at: 1,
  updated_at: 1,
};

async function render(handlers: RpcHandlers) {
  return renderInShell({
    entry: "/",
    routes: [{ index: true, element: <TriggersCard companyId={COMPANY.id} connector={connector} /> }],
    handlers: {
      "composio.status": () => ({ key: { set: true }, triggers: { on: true, linked: true } }),
      "agents.list": () => ({ agents: [ADA] }),
      "tasks.list": () => ({ tasks: [{ id: "k1", number: 12, title: "New email" }] }),
      ...handlers,
    },
    serverApiLevel: TRIGGERS_API_LEVEL,
  });
}

describe("a Composio app's Triggers", () => {
  it("shows the rule, the hold and each event's outcome in words", async () => {
    const user = userEvent.setup();
    await render({
      "triggers.list": () => ({ triggers: [trigger] }),
      "triggers.events": () => ({
        events: [
          {
            id: "e1",
            trigger_id: "t1",
            event_type: "composio.trigger.message",
            received_at: 1,
            summary: "New email",
            outcome: "created_task",
            task_id: "k1",
            payload: { from: "ada@example.com" },
          },
        ],
      }),
    });
    const row = await screen.findByTestId("trigger-row");
    await waitFor(() => expect(row).toHaveTextContent(`Creates a task for ${ADA.name} · 30 of 30 tasks today`));
    expect(within(row).getByTestId("trigger-hold")).toHaveTextContent(
      "Reached its limit of 30 tasks today. It records events and creates no task until you let it.",
    );
    await user.click(within(row).getByRole("button", { name: "Events" }));
    expect(await screen.findByTestId("trigger-outcome")).toHaveTextContent("Created task #12");
    await user.click(screen.getByRole("button", { name: "Show the event" }));
    expect(screen.getByText(/ada@example.com/)).toBeInTheDocument();
  });

  it("releases a hold once per press and removes only after confirming", async () => {
    const user = userEvent.setup();
    const { calls } = await render({
      "triggers.list": () => ({ triggers: [trigger] }),
      "triggers.update": () => ({ trigger: { ...trigger, held: undefined } }),
      "triggers.delete": () => ({}),
    });
    await user.dblClick(await screen.findByRole("button", { name: "Let it create tasks again" }));
    await waitFor(() => expect(screen.queryByTestId("trigger-hold")).toBeNull());
    const updates = calls.filter((c) => c.method === "triggers.update");
    expect(updates).toHaveLength(1);
    expect(updates[0]?.params).toMatchObject({ trigger_id: "t1", release: true });

    await user.click(screen.getByRole("button", { name: "Remove" }));
    expect(calls.some((c) => c.method === "triggers.delete")).toBe(false);
    await user.click(screen.getByRole("button", { name: "Remove it" }));
    await waitFor(() => expect(screen.queryByTestId("trigger-row")).toBeNull());
    expect(calls.filter((c) => c.method === "triggers.delete")).toHaveLength(1);
  });

  it("shows no hold on a paused trigger or one that only records", async () => {
    await render({
      "triggers.list": () => ({
        triggers: [
          { ...trigger, id: "t1", paused: true },
          { ...trigger, id: "t2", rule: "record" },
        ],
      }),
    });
    expect(await screen.findAllByTestId("trigger-row")).toHaveLength(2);
    expect(screen.queryByTestId("trigger-hold")).toBeNull();
    expect(screen.queryByRole("button", { name: "Let it create tasks again" })).toBeNull();
  });

  it("names a deleted agent and says why an event was only listed", async () => {
    const user = userEvent.setup();
    const bo = { ...ADA, id: "a-bo", name: "Bo", deleted_at: 5 };
    await render({
      "agents.list": (params) => ({ agents: params.deleted ? [bo] : params.archived ? [] : [ADA] }),
      "triggers.list": () => ({ triggers: [{ ...trigger, held: undefined, agent_id: "a-bo" }] }),
      "triggers.events": () => ({
        events: [
          {
            id: "e1",
            trigger_id: "t1",
            event_type: "composio.trigger.message",
            received_at: 1,
            summary: "New email",
            outcome: "recorded",
            task_id: "k1",
            detail: "Its task already has 50 events added; this one is only listed.",
            payload: {},
          },
        ],
      }),
    });
    const row = await screen.findByTestId("trigger-row");
    await waitFor(() => expect(row).toHaveTextContent("Creates a task for Bo, deleted"));
    await user.click(within(row).getByRole("button", { name: "Events" }));
    expect(await screen.findByTestId("trigger-outcome")).toHaveTextContent(
      "Recorded: Its task already has 50 events added; this one is only listed.",
    );
  });

  it("says triggers are off and offers no Add", async () => {
    await render({
      "composio.status": () => ({ key: { set: true }, triggers: { on: false, linked: true } }),
      "triggers.list": () => ({ triggers: [] }),
    });
    expect(await screen.findByTestId("triggers-off")).toHaveTextContent("Triggers are off.");
    expect(screen.queryByRole("button", { name: "Add trigger" })).toBeNull();
  });
});
