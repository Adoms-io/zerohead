import type { Trigger, TriggerEvent, TriggerResume, TriggerRule } from "../api/types";

export const TRIGGER_DEFAULT_PER_HOUR = 6;
export const TRIGGER_DEFAULT_PER_DAY = 30;
export const TRIGGER_MAX_PER_DAY = 60;
export const TRIGGER_DEFAULT_RESUME: TriggerResume = "owner";

/** What became of one event, in the words of `plan/11` §6. */
export function describeOutcome(
  event: TriggerEvent,
  taskNumber: (taskId: string) => number | undefined,
): string {
  const n = event.task_id ? taskNumber(event.task_id) : undefined;
  switch (event.outcome) {
    case "recorded":
      return event.detail ? `Recorded: ${event.detail}` : "Recorded";
    case "added_to_task":
      return n === undefined ? "Added to a task" : `Added to task #${n}`;
    case "created_task":
      return n === undefined ? "Created a task" : `Created task #${n}`;
    case "held_by_cap":
      return "Held by its cap";
    case "own_action":
      return "Recorded: it came from an agent's own action";
    case "not_handled":
      return event.detail ? `Not handled: ${event.detail}` : "Not handled";
  }
}

export function describeRule(trigger: Trigger, agentName: string | null): string {
  if (trigger.rule === "record") return "Records events";
  return agentName ? `Creates a task for ${agentName}` : "Creates a task";
}

function tasks(n: number): string {
  return n === 1 ? "1 task" : `${n} tasks`;
}

export function describeToday(trigger: Trigger): string {
  return `${trigger.tasks_today} of ${tasks(trigger.per_day)} today`;
}

/**
 * Whether a hold is the owner's to see: only a trigger that creates tasks and is not paused can be
 * held (a paused one records nothing; one that only records makes no task to hold).
 */
export function showsHold(trigger: Trigger): boolean {
  return Boolean(trigger.held) && trigger.rule === "create_task" && !trigger.paused;
}

function limitWords(trigger: Trigger): string | null {
  if (!trigger.held) return null;
  const when = trigger.held.cap === "day" ? "today" : "this hour";
  return `reached its limit of ${tasks(trigger.held.limit)} ${when}`;
}

/** The hold, and how it ends; `null` when the trigger is not held. */
export function describeHold(trigger: Trigger): string | null {
  const limit = limitWords(trigger);
  if (!limit || !trigger.held || !showsHold(trigger)) return null;
  const ends =
    trigger.resume === "owner"
      ? "creates no task until you let it"
      : trigger.held.cap === "day"
        ? "creates tasks again when the day starts (UTC)"
        : "creates tasks again within the hour";
  return `R${limit.slice(1)}. It records events and ${ends}.`;
}

/** Home's line for a held trigger: "Gmail: new email reached its limit of 30 tasks today". */
export function heldTriggerSentence(trigger: Trigger, appName: string): string {
  const name = trigger.name.charAt(0).toLowerCase() + trigger.name.slice(1);
  return `${appName}: ${name} ${limitWords(trigger) ?? "is held"}`;
}

export type ConfigField = {
  name: string;
  label: string;
  description: string;
  kind: "text" | "number" | "boolean" | "list";
  required: boolean;
  initial: string;
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * The fields of a trigger type's config form, from the JSON schema Composio declares. Only the
 * top level is drawn: text, numbers, yes/no and lists of text (typed with commas); anything else
 * is typed as text. Required fields come first.
 */
const JSON_SCHEMA_META_KEYS = new Set([
  "additionalProperties",
  "items",
  "patternProperties",
  "$defs",
  "definitions",
]);

function isFieldDef(raw: unknown): raw is Record<string, unknown> {
  return (
    isRecord(raw) &&
    (typeof raw.type === "string" ||
      typeof raw.description === "string" ||
      typeof raw.title === "string" ||
      "default" in raw ||
      typeof raw.required === "boolean" ||
      Array.isArray(raw.enum) ||
      Array.isArray(raw.options))
  );
}

export function configFields(schema: Record<string, unknown>): ConfigField[] {
  let properties: Record<string, unknown> | null = null;
  const required = new Set<string>();
  if (
    isRecord(schema.properties) &&
    (schema.type === "object" || !isFieldDef(schema.properties))
  ) {
    properties = schema.properties;
    if (Array.isArray(schema.required)) {
      for (const r of schema.required) {
        if (typeof r === "string") required.add(r);
      }
    }
  } else {
    const entries = Object.entries(schema);
    const allMeta = entries.every(([name]) => JSON_SCHEMA_META_KEYS.has(name));
    const looksLikeFlat =
      entries.length > 0 &&
      typeof schema.type !== "string" &&
      !allMeta &&
      entries.every(([, raw]) => isFieldDef(raw));
    if (looksLikeFlat) {
      properties = schema;
      for (const [name, raw] of entries) {
        if (isRecord(raw) && raw.required === true) required.add(name);
      }
    }
  }
  if (!properties) return [];
  const fields: ConfigField[] = Object.entries(properties).map(([name, raw]) => {
    const prop = isRecord(raw) ? raw : {};
    const type = prop.type;
    const kind: ConfigField["kind"] =
      type === "integer" || type === "number"
        ? "number"
        : type === "boolean"
          ? "boolean"
          : type === "array"
            ? "list"
            : "text";
    const initial =
      prop.default === undefined || prop.default === null
        ? ""
        : Array.isArray(prop.default)
          ? prop.default.join(", ")
          : String(prop.default);
    return {
      name,
      label: typeof prop.title === "string" && prop.title.trim() ? prop.title : name,
      description: typeof prop.description === "string" ? prop.description : "",
      kind,
      required: required.has(name),
      initial,
    };
  });
  return [...fields.filter((f) => f.required), ...fields.filter((f) => !f.required)];
}

/** The config to send, and the labels of required or unreadable fields. Empty fields are left out. */
export function buildTriggerConfig(
  fields: readonly ConfigField[],
  values: Record<string, string>,
): { config: Record<string, unknown>; missing: string[] } {
  const config: Record<string, unknown> = {};
  const missing: string[] = [];
  for (const field of fields) {
    const text = (values[field.name] ?? "").trim();
    if (!text) {
      if (field.required) missing.push(field.label);
      continue;
    }
    if (field.kind === "number") {
      const n = Number(text);
      if (Number.isFinite(n)) config[field.name] = n;
      else missing.push(field.label);
    } else if (field.kind === "boolean") {
      config[field.name] = text === "true";
    } else if (field.kind === "list") {
      config[field.name] = text
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
    } else {
      config[field.name] = text;
    }
  }
  return { config, missing };
}

/**
 * Splits a trigger's schema fields into those that must be filled before saving (required with no
 * default) and those that are optional or already carry a schema default (kept under More options).
 */
export function partitionConfigFields(fields: readonly ConfigField[]): {
  essential: ConfigField[];
  optional: ConfigField[];
} {
  const essential: ConfigField[] = [];
  const optional: ConfigField[] = [];
  for (const field of fields) {
    if (field.required && !field.initial.trim()) {
      essential.push(field);
    } else {
      optional.push(field);
    }
  }
  return { essential, optional };
}

/** Initial string values map for a trigger's config fields from schema defaults. */
export function defaultConfigValues(fields: readonly ConfigField[]): Record<string, string> {
  const initial: Record<string, string> = {};
  for (const f of fields) initial[f.name] = f.initial;
  return initial;
}

/** Parses a whole-number cap input (`0..=60`), returning `null` if invalid. */
export function parseTriggerCap(raw: string): number | null {
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const n = Number(trimmed);
  if (!Number.isSafeInteger(n) || n < 0 || n > TRIGGER_MAX_PER_DAY) return null;
  return n;
}

/** One-line summary of active options shown while "More options" is collapsed. */
export function describeTriggerDefaults(opts: {
  rule: TriggerRule;
  template: string;
  perHour: string;
  perDay: string;
  resume: TriggerResume;
  optionalFields: readonly ConfigField[];
  values: Record<string, string>;
}): string {
  const parts: string[] = [];
  let customized = false;

  if (opts.rule === "create_task") {
    const hour = parseTriggerCap(opts.perHour);
    const day = parseTriggerCap(opts.perDay);
    if (hour === null || day === null) {
      parts.push("check task caps");
      customized = true;
    } else {
      parts.push(`up to ${hour}/hr, ${day}/day`);
      if (hour !== TRIGGER_DEFAULT_PER_HOUR || day !== TRIGGER_DEFAULT_PER_DAY) {
        customized = true;
      }
    }
    if (opts.resume === "auto") {
      parts.push("auto-resumes at cap");
      customized = true;
    } else {
      parts.push("pauses for you at cap");
    }
    if (opts.template.trim()) {
      parts.push("custom title");
      customized = true;
    }
  }

  if (opts.optionalFields.length > 0) {
    let customizedFields = 0;
    let prefilledDefaults = 0;
    for (const f of opts.optionalFields) {
      const initial = f.initial.trim();
      const current = (opts.values[f.name] ?? "").trim();
      if (initial) prefilledDefaults += 1;
      if (current !== initial) customizedFields += 1;
    }
    if (customizedFields > 0) {
      customized = true;
      parts.push(
        `${customizedFields} custom trigger ${customizedFields === 1 ? "setting" : "settings"}`,
      );
    } else if (prefilledDefaults > 0 && prefilledDefaults === opts.optionalFields.length) {
      parts.push("using default trigger settings");
    } else if (prefilledDefaults > 0) {
      parts.push(
        `${opts.optionalFields.length} trigger ${opts.optionalFields.length === 1 ? "setting" : "settings"} (${prefilledDefaults} preset)`,
      );
    } else {
      parts.push(
        `${opts.optionalFields.length} optional trigger ${opts.optionalFields.length === 1 ? "setting" : "settings"}`,
      );
    }
  }

  if (parts.length === 0) return "";
  return `${customized ? "Options" : "Defaults"}: ${parts.join(" · ")}.`;
}
