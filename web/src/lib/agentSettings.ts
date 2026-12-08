import type { AdapterKind, JsonValue } from "../api/types";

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
  /** A whole number above 0, sent as a number. */
  number?: boolean;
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

/**
 * The names in a stored list. Claude Code takes them separated by spaces or commas, and a rule
 * such as `Bash(git log *)` has spaces of its own, so nothing inside parentheses splits.
 */
export function splitTicks(text: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let item = "";
  for (const ch of text) {
    if (ch === "(") depth++;
    else if (ch === ")") depth = Math.max(0, depth - 1);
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

/** Pi's built-in tools, from the first line of its captured help (Pi 1.7.0). */
const PI_TOOLS = [
  { name: "read", words: "Reads files" },
  { name: "bash", words: "Runs shell commands" },
  { name: "edit", words: "Changes files" },
  { name: "write", words: "Creates and overwrites files" },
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

export const KIND_SPECS: Record<AdapterKind, KindSpec> = {
  claude_code: {
    summary: "Runs the Claude Code command-line tool once per run.",
    fields: [
      command("claude"),
      model(MODELS.claude_code, "The model Claude Code uses. Default leaves the choice to Claude Code.", "claude-sonnet-5-5"),
      {
        key: "permission_mode",
        label: "Permission mode",
        hint: "How Claude Code treats tool permissions during a run.",
        input: "select",
        options: ["acceptEdits", "auto", "bypassPermissions", "manual", "dontAsk", "plan"],
        defaultLabel: "Default (bypassPermissions)",
      },
      {
        // Claude Code's `--allowedTools`: tools that run without a permission prompt. It is not
        // a limit on which tools exist (that is `--tools`, which zerohead does not pass).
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
      {
        key: "max_turns",
        label: "Maximum turns",
        hint: "Stops a run after this many turns; a run stopped that way ends as failed.",
        input: "choice",
        options: ["5", "10", "25", "50", "100", "200"],
        defaultLabel: "No limit",
        other: "Other…",
        otherLabel: "Other number of turns",
        otherEmpty: "Type a number of turns, or choose one from the list.",
        number: true,
      },
      {
        key: "inherit_user_settings",
        label: "Load my personal Claude Code settings",
        hint: "Off by default: your own settings, plugins and hooks are not loaded, so runs behave the same for every agent.",
        input: "checkbox",
        defaultValue: false,
      },
      {
        key: "inherit_user_mcp",
        label: "Load my own MCP servers",
        hint: "Off by default: only zerohead's own tools are available to the agent.",
        input: "checkbox",
        defaultValue: false,
      },
    ],
    list: ENV_LIST,
    notes: [],
  },
  codex: {
    summary: "Runs the Codex command-line tool once per run.",
    fields: [
      command("codex"),
      model(MODELS.codex, "The model Codex uses. Default leaves the choice to Codex.", "gpt-6.2-sol"),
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
      {
        key: "thinking",
        label: "Thinking level",
        hint: "Optional. How much Pi reasons before answering.",
        input: "select",
        options: ["off", "minimal", "low", "medium", "high", "xhigh", "max"],
        defaultLabel: "Pi's default",
      },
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
