import { describe, expect, it } from "vitest";
import type { AdapterKind } from "../api/types";
import {
  KIND_SPECS,
  MODELS,
  OTHER_CHOICE,
  RETIRED_SETTINGS,
  refusalWords,
  ruleProblem,
  settingProblem,
  shownFields,
  splitTicks,
} from "./agentSettings";

describe("splitTicks", () => {
  it("splits on spaces and commas, as Claude Code and Pi take their lists", () => {
    expect(splitTicks("Bash Edit")).toEqual(["Bash", "Edit"]);
    expect(splitTicks("read,bash, write")).toEqual(["read", "bash", "write"]);
    expect(splitTicks("  ")).toEqual([]);
    expect(splitTicks("")).toEqual([]);
  });

  it("keeps a rule whole: nothing inside parentheses splits", () => {
    expect(splitTicks("Bash(git log *) Read Bash(git:*)")).toEqual(["Bash(git log *)", "Read", "Bash(git:*)"]);
    expect(splitTicks("WebFetch(domain:example.com),Bash(npm run test, lint)")).toEqual([
      "WebFetch(domain:example.com)",
      "Bash(npm run test, lint)",
    ]);
  });

  it("a bracket that never closes is a plain character: it swallows nothing after it", () => {
    expect(splitTicks("Read Bash(git log")).toEqual(["Read", "Bash(git", "log"]);
    expect(splitTicks("Bash(git log Edit Read")).toEqual(["Bash(git", "log", "Edit", "Read"]);
    // A whole rule after it stays whole.
    expect(splitTicks("Bash(git Bash(npm run *) Edit")).toEqual(["Bash(git", "Bash(npm run *)", "Edit"]);
    expect(splitTicks("Bash(echo (a) b) Read")).toEqual(["Bash(echo (a) b)", "Read"]);
    expect(splitTicks("oops) Read")).toEqual(["oops)", "Read"]);
  });

  it("is the same list after it is joined and split again, with a name added or not", () => {
    for (const text of [
      "Bash(git log Edit Read",
      "Read Bash(git log",
      "oops) Bash(git log *) Bash(never closes",
      "Bash(git:*) Read Bash(git log *)",
    ]) {
      const items = splitTicks(text);
      expect(splitTicks(items.join(" "))).toEqual(items);
      expect(splitTicks([...items, "Edit"].join(" "))).toEqual([...new Set([...items, "Edit"])]);
    }
  });

  it("lists a name once", () => {
    expect(splitTicks("Bash Read Bash")).toEqual(["Bash", "Read"]);
  });
});

describe("ruleProblem", () => {
  it("refuses brackets that do not match, in plain words", () => {
    for (const fine of ["", "Bash", "Bash(git:*)", "Bash(echo (a) b)", "Read Bash(git log *)"]) {
      expect(ruleProblem(fine)).toBeNull();
    }
    for (const wrong of ["Bash(git log", "Bash(a (b)", "oops)", ")(", "Bash(git log *))"]) {
      expect(ruleProblem(wrong)).toBe("The brackets in this do not match. Every ( needs its ).");
    }
  });
});

/** The setting of a tool by its key. */
const fieldOf = (kind: AdapterKind, key: string) => {
  const field = KIND_SPECS[kind].fields.find((candidate) => candidate.key === key);
  if (!field) throw new Error(`${kind} has no ${key}`);
  return field;
};

describe("settingProblem: what the computer would refuse, said before it is sent", () => {
  const problem = (kind: AdapterKind, key: string, value: string, saved: Record<string, unknown> = {}) =>
    settingProblem(kind, fieldOf(kind, key), value, saved);

  it("text is at most 4096 bytes, as the computer counts it", () => {
    expect(problem("claude_code", "model", "m".repeat(4096))).toBeNull();
    expect(problem("claude_code", "model", "m".repeat(4097))).toBe("Model is too long.");
    expect(problem("claude_code", "model", "é".repeat(2049))).toBe("Model is too long.");
    expect(problem("claude_code", "allowed_tools", `Bash(${"x".repeat(4096)})`)).toBe(
      "Tools allowed without asking is too long.",
    );
  });

  it("a Cursor model cannot start with - or hold a line break", () => {
    expect(problem("cursor", "model", "gpt-5")).toBeNull();
    for (const wrong of ["-fast", "--force", "gpt\u0007five", "two\nlines"]) {
      expect(problem("cursor", "model", wrong)).toBe("A model name cannot start with - and is on one line.");
    }
    // Only Cursor has that rule.
    expect(problem("claude_code", "model", "-fast")).toBeNull();
  });

  it("on Pi a provider needs a model, whichever of the two lines is being saved", () => {
    expect(problem("pi", "provider", "openai", {})).toBe("A provider needs a model as well. Choose the Model first.");
    expect(problem("pi", "provider", "openai", { model: "gpt-4o" })).toBeNull();
    expect(problem("pi", "model", "", { provider: "openai", model: "gpt-4o" })).toBe(
      "A provider is set, and a provider needs a model. To use Pi's default model, set Provider to Not set first.",
    );
    expect(problem("pi", "model", "", {})).toBeNull();
    expect(problem("pi", "provider", "", { provider: "openai", model: "gpt-4o" })).toBeNull();
  });

  it("an OpenRouter model looks like vendor/model, however the agent came to use OpenRouter", () => {
    const shape = "On OpenRouter, a model name looks like vendor/model, such as anthropic/claude-sonnet-4-5.";
    // Pi with OpenRouter as its provider: the model is the slug.
    const onOpenRouter = { provider: "openrouter", model: "anthropic/claude-sonnet-5.5" };
    expect(problem("pi", "model", "sonnet", onOpenRouter)).toBe(shape);
    expect(problem("pi", "model", "openai/gpt-4o", onOpenRouter)).toBeNull();
    expect(problem("pi", "provider", "openrouter", { model: "sonnet" })).toBe(shape);
    // Pi and OpenCode with a model `openrouter/…`.
    expect(problem("pi", "model", "openrouter/sonnet", {})).toBe(shape);
    expect(problem("opencode", "model", "openrouter/sonnet", {})).toBe(shape);
    expect(problem("opencode", "model", "openrouter/", {})).toBe(
      "On OpenRouter, name a model, such as anthropic/claude-sonnet-4-5.",
    );
    expect(problem("opencode", "model", "openrouter/-a/b", {})).toBe("On OpenRouter, a model name cannot start with -.");
    expect(problem("opencode", "model", "openrouter/anthropic/claude-sonnet-5.5", {})).toBeNull();
    // Another tool reads `openrouter/…` as any other id.
    expect(problem("claude_code", "model", "openrouter/sonnet", {})).toBeNull();
  });
});

describe("refusalWords: the computer's refusal of a setting, in the page's words", () => {
  it("names the line, never `adapter_config`", () => {
    const cases: [string, string][] = [
      ["adapter_config.disallowed_tools: must not be empty; leave it out to use the default", "Tools blocked must not be empty; leave it out to use the default."],
      ["adapter_config.model: is too long", "Model is too long."],
      [
        "adapter_config.model: must not be empty; leave it out to use the default",
        "Model must not be empty; leave it out to use the default.",
      ],
      ["adapter_config.provider: needs `model` as well for a pi agent", "Provider needs model as well for a pi agent."],
      ["adapter_config.url: required for an http agents", "Address is required."],
      ["adapter_config.url: must be an http:// or https:// address", "Address must be an http:// or https:// address."],
      [
        "adapter_config.model: model must be a model name: not empty, not starting with `-`, on one line",
        "Model: model must be a model name: not empty, not starting with -, on one line.",
      ],
      [
        "adapter_config.model: an OpenRouter model looks like vendor/model, such as anthropic/claude-sonnet-4-5",
        "Model: an OpenRouter model looks like vendor/model, such as anthropic/claude-sonnet-4-5.",
      ],
      ["adapter_config.env.API_KEY: the value is too long", "Environment, API_KEY: the value is too long."],
      [
        "adapter_config.env: a name must not contain spaces, control characters or `=`",
        "Environment: a name must not contain spaces, control characters or =.",
      ],
      ["adapter_config.headers.X-Trace: the value must be text", "Headers, X-Trace: the value must be text."],
    ];
    for (const [raw, words] of cases) {
      expect(refusalWords(raw)).toBe(words);
      expect(refusalWords(raw)).not.toContain("adapter_config");
    }
  });

  it("leaves any other message as it is", () => {
    expect(refusalWords("name is too long")).toBe("name is too long");
    expect(refusalWords("Could not save.")).toBe("Could not save.");
  });
});

describe("what the menus offer", () => {
  it("is something the computer accepts: no blank, no repeat, and never the menu's own last item", () => {
    const lists: (readonly string[])[] = Object.values(MODELS);
    for (const spec of Object.values(KIND_SPECS)) {
      for (const field of spec.fields) {
        if (field.input === "choice") lists.push(field.options);
        if (field.input === "ticks") lists.push(field.options.map((option) => option.name));
      }
    }
    for (const list of lists) {
      expect(list.length).toBeGreaterThan(0);
      expect(new Set(list).size).toBe(list.length);
      for (const value of list) {
        expect(value.trim()).toBe(value);
        expect(value).not.toBe("");
        expect(value).not.toBe(OTHER_CHOICE);
        // One line, and nothing a command line would read as a flag (the computer's own checks).
        expect(value).not.toMatch(/^-|\n/);
      }
    }
  });
});

describe("shownFields: the Claude Code lines an agent's page draws", () => {
  const keys = (config: Record<string, unknown>, canBlockTools = true) =>
    shownFields("claude_code", config, canBlockTools).map((field) => field.key);

  it("draws Tools blocked, and Tools allowed without asking only where it does something", () => {
    expect(keys({})).toEqual(["command", "model", "effort", "permission_mode", "disallowed_tools"]);
    expect(keys({ permission_mode: "bypassPermissions" })).not.toContain("allowed_tools");
    expect(keys({ permission_mode: "dontAsk" })).toContain("allowed_tools");
    expect(keys({ allowed_tools: "Read" })).toContain("allowed_tools");
    // An older computer has no Tools blocked.
    expect(keys({}, false)).not.toContain("disallowed_tools");
    for (const key of RETIRED_SETTINGS) expect(keys({ [key]: true })).not.toContain(key);
  });

  it("Tools blocked never offers zerohead's own tools", () => {
    const blocked = KIND_SPECS.claude_code.fields.find((field) => field.key === "disallowed_tools");
    if (blocked?.input !== "ticks") throw new Error("Tools blocked is a tick menu");
    const names = blocked.options.map((tool) => tool.name);
    expect(names).toContain("Bash");
    expect(names).not.toContain("mcp__zerohead");
  });
});
