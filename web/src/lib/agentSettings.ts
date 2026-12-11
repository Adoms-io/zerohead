import type { AdapterKind, JsonValue } from "../api/types";
import { EFFORT_LEVELS } from "./models";
import { modelSlug, slugProblem } from "./openrouter";

/**
 * What each adapter accepts as `adapter_config`, for the New agent steps and the agent's page.
 * Keep this in step with `crates/engine/src/agent_config.rs` (which checks what is saved).
 */

export type SettingField =
  | { key: string; label: string; hint: string; input: "text"; placeholder?: string; required?: boolean; mono?: boolean }
  | { key: string; label: string; hint: string; input: "select"; options: readonly string[]; defaultLabel: string }
  | ChoiceField
  | TicksField
  | { key: string; label: string; hint: string; input: "checkbox"; defaultValue: boolean };

/**
 * A choice from a known short list, with a last item that opens a text field for anything else,
 * so nothing the tool accepts becomes impossible. Blank is the first item and sends nothing.
 */
export interface ChoiceField {
  key: string;
  label: string;
  hint: string;
  input: "choice";
  options: readonly string[];
  /** What blank is called: the first item, and the line at rest while nothing is set. */
  defaultLabel: string;
  /** The last item ("Other model…") and the name of the field it opens ("Other model"). */
  other: string;
  otherLabel: string;
  /** Said when that field is saved empty. */
  otherEmpty: string;
  placeholder?: string;
}

/** Names to tick in a menu, kept as the one string the tool takes. */
export interface TicksField {
  key: string;
  label: string;
  hint: string;
  input: "ticks";
  options: readonly { name: string; words: string }[];
  /** What goes between two names in the stored string. */
  separator: " " | ",";
  /** What blank means, in words, under the field while nothing is ticked. */
  none: string;
  /** The item that opens a field for a name or pattern of the owner's own, and that field's name. */
  add: string;
  addLabel: string;
  placeholder: string;
}

/** Whether the bracket opened at `at` closes further on. */
function closes(text: string, at: number): boolean {
  let depth = 0;
  for (let i = at; i < text.length; i++) {
    if (text[i] === "(") depth++;
    else if (text[i] === ")" && --depth === 0) return true;
  }
  return false;
}

/**
 * The names in a stored list. Claude Code takes them separated by spaces or commas, and a rule
 * such as `Bash(git log *)` has spaces of its own, so nothing inside parentheses splits. A
 * bracket that never closes is a plain character: it must not swallow the names after it (the
 * terminal and the protocol take this text as it is typed, so such a list can be saved).
 */
export function splitTicks(text: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let item = "";
  for (let i = 0; i < text.length; i++) {
    const ch = text[i]!;
    if (ch === "(") {
      if (depth > 0 || closes(text, i)) depth++;
    } else if (ch === ")") depth = Math.max(0, depth - 1);
    if (depth === 0 && (ch === "," || /\s/.test(ch))) {
      if (item) out.push(item);
      item = "";
    } else {
      item += ch;
    }
  }
  if (item.trim()) out.push(item.trim());
  return [...new Set(out)];
}

/**
 * Why a rule typed into "Add a rule…" is not taken, or null. The app adds no rule whose brackets
 * do not match, so a list it wrote always splits back into the same names.
 */
export function ruleProblem(text: string): string | null {
  let depth = 0;
  for (const ch of text) {
    if (ch === "(") depth++;
    else if (ch === ")" && --depth < 0) break;
  }
  return depth === 0 ? null : "The brackets in this do not match. Every ( needs its ).";
}

/** The picker's value for its last item, the one that opens the text field. No setting is this. */
export const OTHER_CHOICE = "__other__";

export interface SecretListSpec {
  /** The key in `adapter_config`. */
  key: "env" | "headers";
  label: string;
  hint: string;
  nameLabel: string;
  namePlaceholder: string;
  addLabel: string;
}

export interface KindSpec {
  summary: string;
  fields: SettingField[];
  list: SecretListSpec;
  /** Extra explanation shown under the settings. */
  notes: string[];
}

/**
 * The kinds an agent can be given today: the ones that have an adapter behind them. A kind that
 * exists before its adapter is left out: Runs on does not offer it, and an agent saved with it
 * is shown as it is (see `specFor`).
 */
export const AVAILABLE_KINDS: readonly AdapterKind[] = [
  "claude_code",
  "codex",
  "opencode",
  "cursor",
  "pi",
  "antigravity",
  "http",
  "process",
];

export function isAvailableKind(kind: AdapterKind): boolean {
  return AVAILABLE_KINDS.includes(kind);
}

const ENV_LIST: SecretListSpec = {
  key: "env",
  label: "Environment",
  hint: "Variables the program starts with, such as an API key. A saved value is never shown again in this app.",
  nameLabel: "Variable name",
  namePlaceholder: "OPENAI_API_KEY",
  addLabel: "Add variable",
};

const HEADER_LIST: SecretListSpec = {
  key: "headers",
  label: "Headers",
  hint: "Sent with every request to the address, such as an Authorization header. A saved value is never shown again in this app.",
  nameLabel: "Header name",
  namePlaceholder: "Authorization",
  addLabel: "Add header",
};

function command(name: string): SettingField {
  return {
    key: "command",
    label: "Command",
    hint: `Optional. A program name or full path to run instead of \`${name}\`. Leave blank for the default.`,
    input: "text",
    placeholder: name,
    mono: true,
  };
}

/**
 * The models each tool's menu offers. Stable aliases where the tool documents them, never a run
 * of the tool itself. "Other model…" takes any other id, and a saved id that is not here shows as
 * itself, so a list that has aged stops nothing.
 */
export const MODELS = {
  // Claude Code's model aliases: code.claude.com/docs/en/model-config ("Model aliases"), read
  // 2026-12-08. `default` is left out (it is the menu's Default) and so is `best` (it is `opus`).
  claude_code: ["sonnet", "opus", "haiku", "fable", "opusplan", "sonnet[1m]", "opus[1m]"],
  // Codex: the `codex -m <id>` lines of its Models page (developers.openai.com/codex/models),
  // read 2026-12-08.
  codex: ["gpt-6.2-sol", "gpt-6.2-astra", "gpt-6.1-sol", "gpt-6.1-terra", "gpt-6-astra", "gpt-6-luna"],
  // Cursor: the two ids its captured help names for `--model`
  // (crates/runner/tests/fixtures/cursor-agent/help/help.txt), and `auto` from cursor.com/cli,
  // read 2026-12-08. The models an account may use are its own (`cursor-agent models`).
  cursor: ["auto", "gpt-5", "sonnet-4-thinking"],
  // OpenCode: the `provider/model` ids its Models page uses (opencode.ai/docs/models), read
  // 2026-12-08. The models it can reach depend on the providers the owner signed in to.
  opencode: ["anthropic/claude-sonnet-5-5", "openai/gpt-6.1-sol", "openrouter/anthropic/claude-sonnet-5.5"],
  // Pi: the model patterns and ids of its captured help (crates/runner/tests/fixtures/pi/help/help.txt,
  // Pi 1.7.0), captured 2026-11. A pattern such as `sonnet` is matched by Pi against its providers.
  pi: ["sonnet", "haiku", "gpt-4o", "gpt-4o-mini", "openai/gpt-4o"],
  // Antigravity: curated Gemini 4 and third-party model families from `agy models`.
  antigravity: [
    "gemini-4-neon",
    "gemini-4-carbon",
    "gemini-4-hydrogen",
    "gemini-pro-orchestrator-neon",
    "claude-opus-5-5",
    "claude-sonnet-5-5",
  ],
} as const;

/**
 * Pi's provider ids named in its captured help and its providers page
 * (github.com/earendil-works/pi, packages/coding-agent/docs/providers.md), read 2026-12-08.
 * `openrouter` is left to the Use OpenRouter line.
 */
const PI_PROVIDERS = ["anthropic", "openai", "github-copilot", "azure"] as const;

/** OpenCode's own primary agents (opencode.ai/docs/agents, "Built-ins"), read 2026-12-08. */
const OPENCODE_AGENTS = ["build", "plan"] as const;

/**
 * Claude Code's built-in tools (code.claude.com/docs/en/tools-reference, read 2026-12-08): first
 * the ones that ask for permission, then the ones that ask only outside the working folder or
 * never, then zerohead's own tools, which Claude Code knows as the MCP server `zerohead`.
 */
const CLAUDE_TOOLS = [
  { name: "Bash", words: "Runs shell commands" },
  { name: "Edit", words: "Changes files" },
  { name: "Write", words: "Creates and overwrites files" },
  { name: "NotebookEdit", words: "Changes notebook cells" },
  { name: "WebFetch", words: "Reads a web address" },
  { name: "WebSearch", words: "Searches the web" },
  { name: "Read", words: "Reads files" },
  { name: "Glob", words: "Finds files by name" },
  { name: "Grep", words: "Searches inside files" },
  { name: "Agent", words: "Starts a helper agent of its own" },
  { name: "Skill", words: "Runs a skill" },
  { name: "TodoWrite", words: "Keeps a checklist; naming it turns it on" },
  { name: "mcp__zerohead", words: "zerohead's own tools: tasks, memory, approvals" },
] as const;

/** What Tools blocked offers: never zerohead's own tools, and a checklist is only a checklist here. */
const CLAUDE_BLOCKABLE = CLAUDE_TOOLS.filter((tool) => tool.name !== "mcp__zerohead").map((tool) =>
  tool.name === "TodoWrite" ? { ...tool, words: "Keeps a checklist" } : tool,
);

/**
 * Pi's built-in tools, from "Built-in Tool Names" in its captured help
 * (crates/runner/tests/fixtures/pi/help/help.txt, Pi 1.7.0): the four it has by default, then the
 * read-only three that are off by default. `powershell` (Windows only) is left to "Add a tool or
 * pattern…".
 */
const PI_TOOLS = [
  { name: "read", words: "Reads files" },
  { name: "bash", words: "Runs shell commands" },
  { name: "edit", words: "Changes files" },
  { name: "write", words: "Creates and overwrites files" },
  { name: "grep", words: "Searches inside files; off by default" },
  { name: "find", words: "Finds files by name; off by default" },
  { name: "ls", words: "Lists a folder; off by default" },
] as const;

function model(options: readonly string[], hint: string, placeholder: string): SettingField {
  return {
    key: "model",
    label: "Model",
    hint,
    input: "choice",
    options,
    defaultLabel: "Default",
    other: "Other model…",
    otherLabel: "Other model",
    otherEmpty: "Type the model, or choose one from the list.",
    placeholder,
  };
}

function effortField(
  hint = "Optional. How much the agent reasons before answering.",
  options: readonly string[] = EFFORT_LEVELS,
): SettingField {
  return {
    key: "effort",
    label: "Effort",
    hint,
    input: "select",
    options,
    defaultLabel: "Default",
  };
}

export const KIND_SPECS: Record<AdapterKind, KindSpec> = {
  claude_code: {
    summary: "Runs the Claude Code command-line tool once per run.",
    fields: [
      command("claude"),
      model(MODELS.claude_code, "The model Claude Code uses. Default leaves the choice to Claude Code.", "claude-sonnet-5-5"),
      effortField("Optional. How much Claude Code reasons before answering."),
      {
        key: "permission_mode",
        label: "Permission mode",
        hint: "How Claude Code treats tool permissions during a run.",
        input: "select",
        options: ["acceptEdits", "auto", "bypassPermissions", "manual", "dontAsk", "plan"],
        defaultLabel: "Default (bypassPermissions)",
      },
      {
        // Claude Code's `--disallowedTools`: tools taken away from the agent, in any permission mode.
        key: "disallowed_tools",
        label: "Tools blocked",
        hint: "Tools Claude Code may not use in a run. Every other tool stays available.",
        input: "ticks",
        options: CLAUDE_BLOCKABLE,
        separator: " ",
        none: "None ticked: every tool is allowed.",
        add: "Add a rule…",
        addLabel: "Rule",
        placeholder: "Bash(rm *)",
      },
      {
        // Claude Code's `--allowedTools`: tools that run without a permission prompt. It is not
        // a limit on which tools exist. Shown only where it does something (see `shownFields`).
        key: "allowed_tools",
        label: "Tools allowed without asking",
        hint: "Tools Claude Code may use without asking for permission. This does not limit which tools it has. In the default permission mode (`bypassPermissions`) nothing asks, so it allows nothing more. In a stricter mode a run has nobody to ask, and a tool that would ask is refused unless it is ticked here.",
        input: "ticks",
        options: CLAUDE_TOOLS,
        separator: " ",
        none: "None ticked: nothing is allowed ahead of time, and the permission mode alone decides.",
        add: "Add a rule…",
        addLabel: "Rule",
        placeholder: "Bash(git:*)",
      },
    ],
    list: ENV_LIST,
    notes: ["Each run loads your own Claude Code settings, plugins, hooks and MCP servers, with zerohead's tools beside them."],
  },
  codex: {
    summary: "Runs the Codex command-line tool once per run.",
    fields: [
      command("codex"),
      model(MODELS.codex, "The model Codex uses. Default leaves the choice to Codex.", "gpt-6.2-sol"),
      effortField("Optional. How much Codex reasons before answering."),
      {
        key: "sandbox",
        label: "Sandbox",
        hint: "What shell commands may touch.",
        input: "select",
        options: ["read-only", "workspace-write", "danger-full-access"],
        defaultLabel: "Default (workspace-write)",
      },
      {
        key: "bypass_approvals_and_sandbox",
        label: "Skip all approvals and the sandbox",
        hint: "Dangerous. Codex runs commands with no sandbox and asks for nothing. Replaces the sandbox setting.",
        input: "checkbox",
        defaultValue: false,
      },
    ],
    list: ENV_LIST,
    notes: [],
  },
  opencode: {
    summary: "Runs the OpenCode command-line tool once per run.",
    fields: [
      command("opencode"),
      model(
        MODELS.opencode,
        "In `provider/model` form, for a provider OpenCode is signed in to. Default leaves the choice to OpenCode.",
        "provider/model",
      ),
      effortField("Optional. How much OpenCode reasons before answering."),
      {
        key: "agent",
        label: "OpenCode agent",
        hint: "Which of OpenCode's agents runs: `build`, `plan`, or one you made in OpenCode.",
        input: "choice",
        options: OPENCODE_AGENTS,
        defaultLabel: "Default (build)",
        other: "Other agent…",
        otherLabel: "Other agent",
        otherEmpty: "Type the agent's name, or choose one from the list.",
      },
      {
        key: "auto_approve",
        label: "Approve permissions automatically",
        hint: "On by default: permissions that are not explicitly denied are approved so a run is not left waiting for you.",
        input: "checkbox",
        defaultValue: true,
      },
    ],
    list: ENV_LIST,
    notes: [],
  },
  cursor: {
    summary: "Runs Cursor's command-line agent (`cursor-agent`) once per run.",
    fields: [
      command("cursor-agent"),
      model(
        MODELS.cursor,
        "The model Cursor uses, from the ones your Cursor account has. Default is the model set in Cursor.",
        "gpt-5",
      ),
      effortField("Optional. How much Cursor reasons before answering."),
    ],
    list: ENV_LIST,
    notes: [
      "Cursor signs in on this computer: run `cursor-agent login` once, as the same user that runs zerohead, or put CURSOR_API_KEY in the environment list above. zerohead never reads, copies or changes that sign-in.",
      "To give each run zerohead's tools, zerohead adds one entry named “zerohead” to Cursor's own settings file, `.cursor/mcp.json` in your home folder. The entry holds no secret: it only names two environment variables that each run sets for itself. Everything else in the file is left exactly as it is, and the entry is added once. Cursor's own app will list it as a server that is not connected. Before each run zerohead also asks Cursor to approve that one server (`cursor-agent mcp enable zerohead`), which Cursor records in its own folder.",
      "The agent runs with Cursor's “run everything” option (`--force`): it can edit files and run commands and tools without asking, with Cursor's sandbox off, just as Claude Code agents here run without permission prompts.",
      "MCP servers you have already approved in Cursor stay available to the agent. Servers nobody approved, including a project's own, are expected not to start (from Cursor's documentation; not yet seen in a real run). A run is refused when a `.cursor/mcp.json` in the project folder or above it is not strict JSON (no comments, no trailing commas), defines a server named zerohead or mentions a `ZEROHEAD_` variable.",
      "Not offered: a sandboxed mode. It would need a second entry in your Cursor settings (an allow rule for zerohead's tools in `.cursor/cli-config.json`) and would reject commands the sandbox cannot run. It is your choice to add later.",
      "Not yet run with the real Cursor tool: the first real run may need adjusting.",
    ],
  },
  pi: {
    summary: "Runs the Pi command-line tool once per run.",
    fields: [
      command("pi"),
      {
        key: "provider",
        label: "Provider",
        hint: "Where Pi looks for the model. Needs a model as well.",
        input: "choice",
        options: PI_PROVIDERS,
        defaultLabel: "Not set",
        other: "Other provider…",
        otherLabel: "Other provider",
        otherEmpty: "Type the provider, or choose one from the list.",
        placeholder: "openai",
      },
      model(
        MODELS.pi,
        "Pi's model: a name Pi can match, or `provider/id`, or an id with a provider chosen above. Default leaves the choice to Pi.",
        "provider/id",
      ),
      effortField("Optional. How much Pi reasons before answering."),
      {
        key: "tools",
        label: "Tools allowed",
        hint: "The only tools Pi may use. zerohead's own tools stay unless a pattern starts with `mcp__`.",
        input: "ticks",
        options: PI_TOOLS,
        separator: ",",
        none: "None ticked: Pi uses its own tools.",
        add: "Add a tool or pattern…",
        addLabel: "Tool or pattern",
        placeholder: "my_tool",
      },
      {
        key: "exclude_tools",
        label: "Tools blocked",
        hint: "Tools Pi may not use. A pattern can block zerohead's own tools too.",
        input: "ticks",
        options: PI_TOOLS,
        separator: ",",
        none: "None ticked: nothing is blocked.",
        add: "Add a tool or pattern…",
        addLabel: "Tool or pattern",
        placeholder: "my_tool",
      },
      {
        key: "session_dir",
        label: "Session folder",
        hint: "Optional. Where Pi writes its session file. Runs cannot be resumed either way.",
        input: "text",
        mono: true,
      },
    ],
    list: ENV_LIST,
    notes: [
      "Pi signs in only through API keys in its environment, for example OPENAI_API_KEY. It never uses the Pi sign-in on this computer, so add the key for your provider to the environment list above.",
    ],
  },
  antigravity: {
    summary: "Runs Antigravity CLI (`agy --input-format stream-json --output-format stream-json`) once per run.",
    fields: [
      command("agy"),
      model(
        MODELS.antigravity,
        "The model Antigravity uses. Default leaves the choice to Antigravity.",
        "gemini-4-neon",
      ),
      effortField(
        "Optional. How much Antigravity reasons before answering.",
        ["off", "low", "medium", "high", "xhigh", "max"],
      ),
      {
        key: "mode",
        label: "Mode",
        hint: "Execution mode passed to `agy --mode` (`auto`, `accept-edits`, or `plan`).",
        input: "select",
        options: ["auto", "accept-edits", "plan"],
        defaultLabel: "Default (auto)",
      },
      {
        key: "skip_permissions",
        label: "Skip permission prompts",
        hint: "On by default: passes `--dangerously-skip-permissions` so unattended runs do not hang waiting for approval.",
        input: "checkbox",
        defaultValue: true,
      },
      {
        key: "sandbox",
        label: "Sandbox",
        hint: "Passes `--sandbox` to run with Antigravity's terminal restrictions enabled.",
        input: "checkbox",
        defaultValue: false,
      },
      {
        key: "disable_slash_commands",
        label: "Disable slash commands",
        hint: "Passes `--disable-slash-commands` to disable slash command and skill expansion in print mode.",
        input: "checkbox",
        defaultValue: false,
      },
    ],
    list: ENV_LIST,
    notes: [
      "Antigravity signs in on this computer: run `agy login` once as the same user that runs zerohead. zerohead never reads or changes your Antigravity sign-in.",
      "zerohead passes its per-run MCP endpoint via a private temporary `--settings` file that is removed as soon as the run ends.",
    ],
  },
  http: {
    summary: "Sends each run to an agent that listens at a web address.",
    fields: [
      {
        key: "url",
        label: "Address",
        hint: "Required. The http or https address that receives each run. It is shown on every paired device and is not a secret: put keys in its headers, not in the address or its query.",
        input: "text",
        placeholder: "https://agent.example.com/run",
        required: true,
        mono: true,
      },
    ],
    list: HEADER_LIST,
    notes: [
      "For each run zerohead sends one JSON POST to this address: the prompt, the task, the working folder and the run details. A reply in the 200s is the result; anything else fails the run.",
      "The per-run token for zerohead's tools is only sent to an https address or to this computer. For any other http address the run still happens, without the token.",
    ],
  },
  process: {
    summary: "Runs any program or script once per run.",
    fields: [
      {
        key: "command",
        label: "Command",
        hint: "Required. The program or script to run, by name or full path. It takes no arguments; wrap them in a script.",
        input: "text",
        placeholder: "/path/to/agent.sh",
        required: true,
        mono: true,
      },
    ],
    list: ENV_LIST,
    notes: [
      "The prompt arrives on the program's standard input. Each line it prints is logged, and exiting with 0 means the run succeeded.",
    ],
  },
};

export function specFor(kind: AdapterKind): KindSpec | null {
  return isAvailableKind(kind) ? KIND_SPECS[kind] : null;
}

/**
 * Claude Code settings an older computer (below `BLOCK_TOOLS_API_LEVEL`) still has and shows.
 * The app has no line for them; a save carries a saved value back so it is not lost there. A
 * newer computer drops them and never shows them.
 */
export const RETIRED_SETTINGS = ["max_turns", "inherit_user_mcp", "inherit_user_settings"] as const;

const PI_THINKING_LEVELS = ["off", "minimal", "low", "medium", "high", "xhigh", "max"] as const;

const PI_LEGACY_THINKING_FIELD: SettingField = {
  key: "thinking",
  label: "Thinking level",
  hint: "How much Pi thinks before answering. Leave at Default for Pi's own default.",
  input: "select",
  options: PI_THINKING_LEVELS,
  defaultLabel: "Default",
};

/**
 * The lines an agent's page draws for its tool. Tools blocked needs a computer that has it, and
 * Tools allowed without asking only does something outside the default permission mode, so it is
 * drawn there, or while a value is saved. Unified Effort requires `canModelCatalog` (API level 32);
 * below level 32, Effort is hidden on Claude/Codex/Cursor/OpenCode and Pi keeps its legacy
 * Thinking level (`thinking`) line so hosted web talking to an older computer never sends `effort`.
 */
export function shownFields(
  kind: AdapterKind,
  config: Record<string, unknown>,
  canBlockTools: boolean,
  canModelCatalog = true,
): SettingField[] {
  const spec = specFor(kind);
  if (!spec) return [];
  const fields = spec.fields.flatMap((field) => {
    if (field.key === "effort" && !canModelCatalog) {
      return kind === "pi" ? [PI_LEGACY_THINKING_FIELD] : [];
    }
    return [field];
  });
  return fields.filter((field) => {
    if (kind !== "claude_code") return true;
    if (field.key === "disallowed_tools") return canBlockTools;
    if (field.key === "allowed_tools") {
      const mode = config.permission_mode;
      const strict = typeof mode === "string" && mode !== "" && mode !== "bypassPermissions";
      return strict || (typeof config.allowed_tools === "string" && config.allowed_tools !== "");
    }
    return true;
  });
}

/** The longest text the computer keeps for one setting, in bytes. */
const MAX_TEXT = 4096;

/**
 * Why the computer would refuse `value` for this setting of an agent whose other settings are
 * `saved`, in plain words, or null when it would take it. Blank leaves the setting out. These are
 * the rules of `crates/engine/src/agent_config.rs` (and the ones it calls: Cursor's model rule in
 * `crates/runner/src/cursor.rs`, OpenRouter's in `crates/engine/src/openrouter.rs`), so that a
 * refusal is said before anything is sent. Keep them no stricter than the computer's.
 */
export function settingProblem(
  kind: AdapterKind,
  field: SettingField,
  value: string,
  saved: Record<string, unknown>,
): string | null {
  const text = value.trim();
  const next: Record<string, unknown> = { ...saved };
  if (text === "") delete next[field.key];
  else next[field.key] = text;
  if (text !== "") {
    if (new TextEncoder().encode(text).length > MAX_TEXT) return `${field.label} is too long.`;
    if (
      (kind === "cursor" || kind === "antigravity") &&
      field.key === "model" &&
      (text.startsWith("-") || /\p{Cc}/u.test(text))
    ) {
      return "A model name cannot start with - and is on one line.";
    }
  }
  if (kind === "pi" && typeof next.provider === "string" && typeof next.model !== "string") {
    return field.key === "provider"
      ? "A provider needs a model as well. Choose the Model first."
      : "A provider is set, and a provider needs a model. To use Pi's default model, set Provider to Not set first.";
  }
  const slug = modelSlug(kind, next);
  const wrong = slug === null ? null : slugProblem(slug);
  return wrong ? `On OpenRouter, ${wrong.charAt(0).toLowerCase()}${wrong.slice(1)}` : null;
}

/** The name of the line each key of `adapter_config` is set on. */
const LINE_NAMES = new Map<string, string>([
  ...Object.values(KIND_SPECS).flatMap((spec) => [
    ...spec.fields.map((field): [string, string] => [field.key, field.label]),
    [spec.list.key, spec.list.label] as [string, string],
  ]),
  ["thinking", "Effort"],
]);

/**
 * The computer's refusal of a setting (`adapter_config.model: is too long`) in the page's words
 * ("Model is too long."), for what the app could not know before it was sent. Any other message
 * is left as it is.
 */
export function refusalWords(message: string): string {
  const match = /^adapter_config(?:\.(\w+))?(?:\.(.+?))?: (.+)$/s.exec(message);
  if (!match) return message;
  const [, key = "", name, why = ""] = match;
  const label = LINE_NAMES.get(key);
  const words = why.replace(/`/g, "");
  const sentence = (text: string) => `${text.charAt(0).toUpperCase()}${text.slice(1)}${/[.!?]$/.test(text) ? "" : "."}`;
  if (!label) return sentence(words);
  if (words.startsWith("required")) return `${label} is required.`;
  const subject = name ? `${label}, ${name}` : label;
  // "must be…", "is too long", "needs…" read on from the line's name; anything else is its own sentence.
  return sentence(/^(must|is|needs)\b/.test(words) ? `${subject} ${words}` : `${subject}: ${words}`);
}

/** One row of a secret list as the agent's page edits it. */
export interface SecretRow {
  id: number;
  name: string;
  /** A value saved earlier. Its text is never known here. */
  saved: boolean;
  /** For a saved row: a new value is being typed in its place. */
  replacing: boolean;
  /** What is typed: the new value of a new row, or the replacement of a saved one. */
  value: string;
}

/** The marker the server shows in place of a saved value, and accepts back to keep it. */
export const SECRET_MARKER: JsonValue = { set: true };

export function isSecretMarker(value: unknown): boolean {
  return (
    typeof value === "object" &&
    value !== null &&
    !Array.isArray(value) &&
    (value as Record<string, unknown>).set === true
  );
}

let nextRowId = 1;
export function newRowId(): number {
  return nextRowId++;
}

/** The runner keeps a secret out of the agent's output only from this many characters. */
export const MIN_REDACTED_LENGTH = 8;

/** A typed value too short for zerohead to remove from what the agent prints. */
export function isShortSecret(value: string): boolean {
  return value !== "" && value.length < MIN_REDACTED_LENGTH;
}

/**
 * What to send for the rows, or the first problem with them. A kept value goes back as the
 * marker, a typed value as text, and a removed row is simply not sent. Names are kept in a
 * `Map`, so a row called `constructor` or `__proto__` is an ordinary row.
 */
export function rowsToConfig(
  rows: SecretRow[],
  spec: SecretListSpec,
): { ok: true; value: Record<string, JsonValue> } | { ok: false; error: string } {
  const value = new Map<string, JsonValue>();
  // Header names are not case-sensitive, so two that differ only by case are one header.
  const lowered = new Map<string, string>();
  for (const row of rows) {
    const name = row.name.trim();
    if (!row.saved && name === "" && row.value === "") continue; // an empty new row
    if (name === "") return { ok: false, error: `${spec.label}: every value needs a name.` };
    if (value.has(name)) return { ok: false, error: `${spec.label}: “${name}” is listed twice.` };
    if (spec.key === "headers") {
      const first = lowered.get(name.toLowerCase());
      if (first !== undefined) {
        return {
          ok: false,
          error: `${spec.label}: “${first}” and “${name}” are the same header; names are not case-sensitive.`,
        };
      }
      lowered.set(name.toLowerCase(), name);
    }
    if (row.saved && !row.replacing) {
      value.set(name, SECRET_MARKER);
    } else if (row.value === "") {
      return {
        ok: false,
        error: row.saved
          ? `${spec.label}: type the new value for ${name}, or cancel the replacement.`
          : `${spec.label}: ${name} needs a value.`,
      };
    } else {
      value.set(name, row.value);
    }
  }
  return { ok: true, value: Object.fromEntries(value) };
}
