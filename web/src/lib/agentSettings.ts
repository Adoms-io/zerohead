import type { AdapterKind, JsonValue } from "../api/types";

/**
 * What each adapter accepts as `adapter_config`, for the agent form and the agent screen.
 * Keep this in step with `crates/engine/src/agent_config.rs` (which checks what is saved).
 */

export type SettingField =
  | { key: string; label: string; hint: string; input: "text"; placeholder?: string; required?: boolean; mono?: boolean }
  | { key: string; label: string; hint: string; input: "number"; placeholder?: string }
  | { key: string; label: string; hint: string; input: "select"; options: readonly string[]; defaultLabel: string }
  | { key: string; label: string; hint: string; input: "checkbox"; defaultValue: boolean };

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

/** The kinds an agent can be given today: the ones that have an adapter behind them. */
export const AVAILABLE_KINDS: readonly AdapterKind[] = [
  "claude_code",
  "codex",
  "opencode",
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

function model(placeholder: string, hint = "Optional. The model to use. Leave blank for the tool's own default."): SettingField {
  return { key: "model", label: "Model", hint, input: "text", placeholder };
}

export const KIND_SPECS: Record<
  Exclude<AdapterKind, "cursor">,
  KindSpec
> = {
  claude_code: {
    summary: "Runs the Claude Code command-line tool once per run.",
    fields: [
      command("claude"),
      model("sonnet"),
      {
        key: "permission_mode",
        label: "Permission mode",
        hint: "How Claude Code treats tool permissions during a run.",
        input: "select",
        options: ["acceptEdits", "auto", "bypassPermissions", "manual", "dontAsk", "plan"],
        defaultLabel: "Default (bypassPermissions)",
      },
      {
        key: "allowed_tools",
        label: "Allowed tools",
        hint: "Optional. Passed to Claude Code as its allowed-tools list, for example `Bash(git:*) Edit`.",
        input: "text",
        mono: true,
      },
      {
        key: "max_turns",
        label: "Maximum turns",
        hint: "Optional. Stops a run after this many turns.",
        input: "number",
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
      model("gpt-5"),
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
      model("provider/model", "Optional. In `provider/model` form. Leave blank for OpenCode's own default."),
      {
        key: "agent",
        label: "OpenCode agent",
        hint: "Optional. The name of an OpenCode agent to run.",
        input: "text",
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
  pi: {
    summary: "Runs the Pi command-line tool once per run.",
    fields: [
      command("pi"),
      {
        key: "provider",
        label: "Provider",
        hint: "Optional. Needs a model as well.",
        input: "text",
        placeholder: "openai",
      },
      model("gpt-5", "Optional. Pi's model, in `provider/id` form or with a provider chosen above."),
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
        hint: "Optional. A comma-separated list of the only tools Pi may use.",
        input: "text",
      },
      {
        key: "exclude_tools",
        label: "Tools blocked",
        hint: "Optional. A comma-separated list of tools Pi may not use.",
        input: "text",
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
        hint: "Required. The http or https address that receives each run. It is shown on every paired device and is not a secret: put keys in the headers below, not in the address or its query.",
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
  return isAvailableKind(kind) ? KIND_SPECS[kind as keyof typeof KIND_SPECS] : null;
}

/** One row of a secret list as the form edits it. */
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

/** The rows for the list an agent was saved with. */
export function rowsFromConfig(config: Record<string, unknown>, key: string): SecretRow[] {
  const list = config[key];
  if (typeof list !== "object" || list === null || Array.isArray(list)) return [];
  return Object.keys(list as Record<string, unknown>).map((name) => ({
    id: newRowId(),
    name,
    saved: true,
    replacing: false,
    value: "",
  }));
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
