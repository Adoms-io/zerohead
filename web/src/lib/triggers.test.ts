import { describe, expect, it } from "vitest";
import type { Trigger, TriggerEvent } from "../api/types";
import {
  buildTriggerConfig,
  configFields,
  defaultConfigValues,
  describeHold,
  describeOutcome,
  describeRule,
  describeToday,
  describeTriggerDefaults,
  heldTriggerSentence,
  parseTriggerCap,
  partitionConfigFields,
} from "./triggers";

const base: Trigger = {
  id: "t1",
  connector_id: "c1",
  toolkit: "gmail",
  slug: "GMAIL_NEW_GMAIL_MESSAGE",
  name: "New email",
  config: {},
  rule: "create_task",
  agent_id: "a1",
  per_hour: 6,
  per_day: 30,
  resume: "owner",
  paused: false,
  tasks_today: 3,
  created_at: 0,
  updated_at: 0,
};

function event(outcome: TriggerEvent["outcome"], extra: Partial<TriggerEvent> = {}): TriggerEvent {
  return {
    id: "e1",
    trigger_id: "t1",
    event_type: "composio.trigger.message",
    received_at: 0,
    summary: "An email",
    outcome,
    payload: {},
    ...extra,
  };
}

describe("trigger words", () => {
  it("says what became of each event", () => {
    const number = (id: string) => (id === "k1" ? 12 : undefined);
    expect(describeOutcome(event("recorded"), number)).toBe("Recorded");
    expect(
      describeOutcome(event("recorded", { detail: "Its task already has 50 events added; this one is only listed." }), number),
    ).toBe("Recorded: Its task already has 50 events added; this one is only listed.");
    expect(describeOutcome(event("added_to_task", { task_id: "k1" }), number)).toBe(
      "Added to task #12",
    );
    expect(describeOutcome(event("created_task", { task_id: "k1" }), number)).toBe(
      "Created task #12",
    );
    expect(describeOutcome(event("created_task", { task_id: "k9" }), number)).toBe(
      "Created a task",
    );
    expect(describeOutcome(event("held_by_cap"), number)).toBe("Held by its cap");
    expect(describeOutcome(event("own_action"), number)).toBe(
      "Recorded: it came from an agent's own action",
    );
    expect(
      describeOutcome(event("not_handled", { detail: "No trigger here matches this event." }), number),
    ).toBe("Not handled: No trigger here matches this event.");
    expect(describeOutcome(event("not_handled"), number)).toBe("Not handled");
  });

  it("says the rule and today's count against the cap", () => {
    expect(describeRule(base, "Ada")).toBe("Creates a task for Ada");
    expect(describeRule({ ...base, rule: "record" }, "Ada")).toBe("Records events");
    expect(describeToday(base)).toBe("3 of 30 tasks today");
    expect(describeToday({ ...base, tasks_today: 1 })).toBe("1 of 30 tasks today");
  });

  it("says a hold and how it ends", () => {
    expect(describeHold(base)).toBeNull();
    const held = { cap: "day" as const, limit: 30, since: 0 };
    expect(describeHold({ ...base, held, paused: true })).toBeNull();
    expect(describeHold({ ...base, held, rule: "record" })).toBeNull();
    const day = { ...base, held: { cap: "day" as const, limit: 30, since: 0 } };
    expect(describeHold(day)).toBe(
      "Reached its limit of 30 tasks today. It records events and creates no task until you let it.",
    );
    expect(describeHold({ ...day, resume: "auto" })).toBe(
      "Reached its limit of 30 tasks today. It records events and creates tasks again when the day starts (UTC).",
    );
    const hour = { ...base, resume: "auto" as const, held: { cap: "hour" as const, limit: 6, since: 0 } };
    expect(describeHold(hour)).toBe(
      "Reached its limit of 6 tasks this hour. It records events and creates tasks again within the hour.",
    );
  });

  it("names a held trigger the way Home says it", () => {
    const day = { ...base, held: { cap: "day" as const, limit: 30, since: 0 } };
    expect(heldTriggerSentence(day, "Gmail")).toBe(
      "Gmail: new email reached its limit of 30 tasks today",
    );
  });
});

describe("trigger config form", () => {
  const schema = {
    type: "object",
    required: ["labelIds"],
    properties: {
      labelIds: { type: "string", title: "Label", description: "Which label", default: "INBOX" },
      interval: { type: "integer", description: "Minutes between checks", default: 1 },
      include_spam: { type: "boolean" },
      tags: { type: "array", items: { type: "string" } },
    },
  };

  it("draws a field per property, with required ones first", () => {
    const fields = configFields(schema);
    expect(fields.map((f) => [f.name, f.kind, f.required])).toEqual([
      ["labelIds", "text", true],
      ["interval", "number", false],
      ["include_spam", "boolean", false],
      ["tags", "list", false],
    ]);
    expect(fields[0]?.label).toBe("Label");
    expect(fields[1]?.label).toBe("interval");
    expect(fields[0]?.initial).toBe("INBOX");
    expect(fields[1]?.initial).toBe("1");
  });

  it("reads flat Composio config maps when properties is omitted", () => {
    const flat = {
      channel_id: { type: "string", title: "Channel ID", required: true },
      interval: { type: "integer", default: 5 },
    };
    const fields = configFields(flat);
    expect(fields.map((f) => [f.name, f.kind, f.required, f.initial])).toEqual([
      ["channel_id", "text", true, ""],
      ["interval", "number", false, "5"],
    ]);

    const namedProps = {
      properties: { type: "array", title: "Properties" },
      database_id: { type: "string", required: true },
    };
    expect(configFields(namedProps).map((f) => [f.name, f.kind, f.required])).toEqual([
      ["database_id", "text", true],
      ["properties", "list", false],
    ]);

    expect(configFields({ additionalProperties: { type: "string" } })).toEqual([]);
  });

  it("reads nothing from a schema that is not an object", () => {
    expect(configFields({})).toEqual([]);
    expect(configFields({ properties: "no" })).toEqual([]);
  });

  it("builds the config and names what is missing", () => {
    const fields = configFields(schema);
    expect(
      buildTriggerConfig(fields, { labelIds: " ", interval: "5", include_spam: "true", tags: "a, b" }),
    ).toEqual({ missing: ["Label"], config: { interval: 5, include_spam: true, tags: ["a", "b"] } });
    expect(buildTriggerConfig(fields, { labelIds: "INBOX", interval: "x" })).toEqual({
      missing: ["interval"],
      config: { labelIds: "INBOX" },
    });
  });

  it("partitions required-without-default fields from optional/defaulted ones and summarizes defaults", () => {
    const fields = configFields({
      type: "object",
      required: ["channel_id", "labelIds"],
      properties: {
        channel_id: { type: "string", title: "Channel" },
        labelIds: { type: "string", title: "Label", default: "INBOX" },
        interval: { type: "integer", default: 1 },
      },
    });
    const { essential, optional } = partitionConfigFields(fields);
    expect(essential.map((f) => f.name)).toEqual(["channel_id"]);
    expect(optional.map((f) => f.name)).toEqual(["labelIds", "interval"]);

    const values = defaultConfigValues(fields);
    expect(values).toEqual({ channel_id: "", labelIds: "INBOX", interval: "1" });
    expect(
      describeTriggerDefaults({
        rule: "create_task",
        template: "",
        perHour: "6",
        perDay: "30",
        resume: "owner",
        optionalFields: optional,
        values,
      }),
    ).toBe("Defaults: up to 6/hr, 30/day · pauses for you at cap · using default trigger settings.");
    expect(
      describeTriggerDefaults({
        rule: "create_task",
        template: "Email: {subject}",
        perHour: "",
        perDay: "30",
        resume: "auto",
        optionalFields: optional,
        values: { ...values, labelIds: "SENT" },
      }),
    ).toBe("Options: check task caps · auto-resumes at cap · custom title · 1 custom trigger setting.");
    expect(
      describeTriggerDefaults({
        rule: "record",
        template: "",
        perHour: "6",
        perDay: "30",
        resume: "owner",
        optionalFields: [],
        values: {},
      }),
    ).toBe("");
    expect(parseTriggerCap("0")).toBe(0);
    expect(parseTriggerCap("6")).toBe(6);
    expect(parseTriggerCap("60")).toBe(60);
    expect(parseTriggerCap("-1")).toBeNull();
    expect(parseTriggerCap("61")).toBeNull();
    expect(parseTriggerCap("1.5")).toBeNull();
    expect(parseTriggerCap("")).toBeNull();
  });

  it("handles falsy defaults (false, 0, empty/populated lists) cleanly through partition and build", () => {
    const fields = configFields({
      type: "object",
      required: ["include_spam", "min_age", "empty_tags", "preset_tags"],
      properties: {
        include_spam: { type: "boolean", title: "Spam", default: false },
        min_age: { type: "integer", title: "Min age", default: 0 },
        empty_tags: { type: "array", title: "Empty tags", default: [] },
        preset_tags: { type: "array", title: "Preset tags", default: ["a", "b"] },
      },
    });
    const { essential, optional } = partitionConfigFields(fields);
    expect(essential.map((f) => f.name)).toEqual(["empty_tags"]);
    expect(optional.map((f) => f.name)).toEqual(["include_spam", "min_age", "preset_tags"]);

    const values = { ...defaultConfigValues(fields), empty_tags: "urgent" };
    expect(buildTriggerConfig(fields, values)).toEqual({
      missing: [],
      config: {
        include_spam: false,
        min_age: 0,
        empty_tags: ["urgent"],
        preset_tags: ["a", "b"],
      },
    });
  });
});
