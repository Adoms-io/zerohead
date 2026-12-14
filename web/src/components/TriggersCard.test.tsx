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

  it("adds a trigger in one step using smart defaults while keeping advanced options behind More options", async () => {
    const user = userEvent.setup();
    const { calls } = await render({
      "triggers.list": () => ({ triggers: [] }),
      "triggers.types": () => ({
        types: [
          {
            slug: "GMAIL_NEW_GMAIL_MESSAGE",
            name: "New email",
            description: "Fires when a new email arrives.",
            config: {
              type: "object",
              required: ["labelIds"],
              properties: {
                labelIds: { type: "string", title: "Label", default: "INBOX" },
                interval: { type: "integer", title: "Interval", default: 1 },
                query: { type: "string", title: "Search query" },
              },
            },
          },
        ],
      }),
      "triggers.create": (params) => ({
        trigger: { ...trigger, id: "t-new", config: params.config as Record<string, unknown>, held: undefined },
      }),
    });

    await user.click(await screen.findByRole("button", { name: "Add trigger" }));

    // Single trigger type and single active agent auto-select with Create a task default.
    const form = await screen.findByRole("form", { name: "Add a trigger" });
    await waitFor(() =>
      expect(within(form).getByLabelText("Trigger")).toHaveValue("GMAIL_NEW_GMAIL_MESSAGE"),
    );
    expect(within(form).getByLabelText("When an event comes")).toHaveValue("create_task");
    expect(within(form).getByLabelText("Agent")).toHaveValue(ADA.id);

    // Optional/defaulted config fields and cap inputs stay hidden behind More options.
    expect(within(form).queryByLabelText("Label")).toBeNull();
    expect(within(form).queryByLabelText("Tasks an hour, at most")).toBeNull();
    expect(within(form).getByTestId("trigger-defaults-summary")).toHaveTextContent(
      /Defaults: up to 6\/hr, 30\/day · pauses for you at cap/,
    );

    // Submit directly with zero extra edits — schema defaults are still sent cleanly.
    await user.click(within(form).getByRole("button", { name: "Add trigger" }));
    await waitFor(() => expect(calls.some((c) => c.method === "triggers.create")).toBe(true));
    expect(calls.find((c) => c.method === "triggers.create")?.params).toEqual({
      company_id: COMPANY.id,
      connector_id: connector.id,
      slug: "GMAIL_NEW_GMAIL_MESSAGE",
      config: { labelIds: "INBOX", interval: 1 },
      rule: "create_task",
      agent_id: ADA.id,
      per_hour: 6,
      per_day: 30,
      resume: "owner",
    });
  });

  it("shows required fields without defaults upfront and lets the user customize More options", async () => {
    const user = userEvent.setup();
    const { calls } = await render({
      "triggers.list": () => ({ triggers: [] }),
      "triggers.types": () => ({
        types: [
          {
            slug: "SLACK_NEW_MESSAGE",
            name: "New message",
            description: "Fires on a Slack channel message.",
            config: {
              type: "object",
              required: ["channel_id"],
              properties: {
                channel_id: { type: "string", title: "Channel" },
                include_bots: { type: "boolean", title: "Include bots" },
              },
            },
          },
          {
            slug: "SLACK_NEW_REACTION",
            name: "New reaction",
            description: "Fires on a reaction.",
            config: {},
          },
        ],
      }),
      "triggers.create": (params) => ({
        trigger: { ...trigger, id: "t-slack", config: params.config as Record<string, unknown>, held: undefined },
      }),
    });

    await user.click(await screen.findByRole("button", { name: "Add trigger" }));
    const form = await screen.findByRole("form", { name: "Add a trigger" });
    await user.selectOptions(within(form).getByLabelText("Trigger"), "SLACK_NEW_MESSAGE");

    // Required field without a default is immediately visible; optional one stays tucked away.
    await user.type(within(form).getByLabelText("Channel"), "C123");
    expect(within(form).queryByLabelText("Include bots (optional)")).toBeNull();

    // Expanding More options reveals optional fields, title template, and caps.
    await user.click(within(form).getByRole("button", { name: "More options" }));
    await user.selectOptions(within(form).getByLabelText("Include bots (optional)"), "true");
    await user.type(within(form).getByLabelText("Task title (optional)"), "Slack: {{text}");
    const perHourInput = within(form).getByLabelText("Tasks an hour, at most");
    await user.clear(perHourInput);
    await user.type(perHourInput, "10");
    await user.selectOptions(within(form).getByLabelText("At a cap"), "auto");

    await user.click(within(form).getByRole("button", { name: "Add trigger" }));
    await waitFor(() => expect(calls.some((c) => c.method === "triggers.create")).toBe(true));
    expect(calls.find((c) => c.method === "triggers.create")?.params).toEqual({
      company_id: COMPANY.id,
      connector_id: connector.id,
      slug: "SLACK_NEW_MESSAGE",
      config: { channel_id: "C123", include_bots: true },
      rule: "create_task",
      agent_id: ADA.id,
      template: "Slack: {text}",
      per_hour: 10,
      per_day: 30,
      resume: "auto",
    });
  });

  it("defaults to record when there are zero agents, guards Enter in trigger filter, and auto-expands More options on hidden validation errors", async () => {
    const user = userEvent.setup();
    const manyTypes = Array.from({ length: 9 }, (_, i) => ({
      slug: `TRIG_${i + 1}`,
      name: `Trigger ${i + 1}`,
      description: `Description ${i + 1}`,
      config:
        i === 0
          ? {
              type: "object",
              required: ["labelIds"],
              properties: {
                labelIds: { type: "string", title: "Label", default: "INBOX" },
              },
            }
          : {},
    }));

    // 1. Zero active agents -> rule clamps to record and create_task option is disabled.
    const { calls: zeroCalls } = await render({
      "agents.list": () => ({ agents: [] }),
      "triggers.list": () => ({ triggers: [] }),
      "triggers.types": () => ({ types: manyTypes }),
      "triggers.create": () => ({ trigger: { ...trigger, rule: "record", held: undefined } }),
    });

    await user.click(await screen.findByRole("button", { name: "Add trigger" }));
    const form = await screen.findByRole("form", { name: "Add a trigger" });
    expect(within(form).getByLabelText("When an event comes")).toHaveValue("record");
    expect(within(form).getByRole("option", { name: "Create a task" })).toBeDisabled();

    // Filter input appears for >8 trigger types; Enter does not submit; zero matches show notice.
    await user.selectOptions(within(form).getByLabelText("Trigger"), "TRIG_1");
    const filter = within(form).getByLabelText("Filter triggers");
    await user.type(filter, "does-not-exist{Enter}");
    expect(zeroCalls.filter((c) => c.method === "triggers.create")).toHaveLength(0);
    expect(within(form).getByText("No matching triggers.")).toBeInTheDocument();

    // Clearing a required-with-default field under More options, collapsing, and submitting auto-expands More options.
    await user.click(within(form).getByRole("button", { name: "More options" }));
    const labelInput = within(form).getByLabelText("Label");
    await user.clear(labelInput);
    await user.click(within(form).getByRole("button", { name: "Hide options" }));
    expect(within(form).queryByLabelText("Label")).toBeNull();

    await user.click(within(form).getByRole("button", { name: "Add trigger" }));
    expect(await within(form).findByRole("alert")).toHaveTextContent("Fill in: Label.");
    expect(within(form).getByLabelText("Label")).toBeInTheDocument();
  });

  it("auto-expands More options for invalid caps while collapsed and prevents double-submit", async () => {
    const user = userEvent.setup();
    const pending: Array<() => void> = [];
    const { calls } = await render({
      "triggers.list": () => ({ triggers: [] }),
      "triggers.types": () => ({
        types: [
          {
            slug: "GMAIL_NEW",
            name: "New email",
            description: "Fires on new email.",
            config: {},
          },
        ],
      }),
      "triggers.create": () =>
        new Promise((resolve) => {
          pending.push(() => resolve({ trigger: { ...trigger, held: undefined } }));
        }),
    });

    await user.click(await screen.findByRole("button", { name: "Add trigger" }));
    const form = await screen.findByRole("form", { name: "Add a trigger" });
    await waitFor(() => expect(within(form).getByLabelText("Trigger")).toHaveValue("GMAIL_NEW"));

    // Clear per-hour cap, collapse More options -> summary warns "check task caps" and submit auto-expands.
    await user.click(within(form).getByRole("button", { name: "More options" }));
    const perHourInput = within(form).getByLabelText("Tasks an hour, at most");
    await user.clear(perHourInput);
    await user.click(within(form).getByRole("button", { name: "Hide options" }));
    expect(within(form).getByTestId("trigger-defaults-summary")).toHaveTextContent(
      /Options: check task caps/,
    );
    await user.click(within(form).getByRole("button", { name: "Add trigger" }));
    expect(await within(form).findByRole("alert")).toHaveTextContent(/whole numbers from 0 to 60/i);
    expect(within(form).getByLabelText("Tasks an hour, at most")).toBeInTheDocument();

    // Fix cap and double-click submit -> only one triggers.create call fires.
    await user.type(within(form).getByLabelText("Tasks an hour, at most"), "6");
    await user.dblClick(within(form).getByRole("button", { name: "Add trigger" }));
    expect(calls.filter((c) => c.method === "triggers.create")).toHaveLength(1);
    pending.pop()?.();
    await waitFor(() => expect(screen.queryByRole("form", { name: "Add a trigger" })).toBeNull());
  });
});
