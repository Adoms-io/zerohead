import type {
  AdapterKind,
  Approval,
  Run,
  RunEvent,
  RunLogEntry,
  Task,
  TaskComment,
} from "../api/types";
import { asSentence } from "./agentsState";
import { formatMoneyE7 } from "./money";

/**
 * "What happened" (plan/07 §3): a run's structured events said as plain sentences. Used by the
 * task page and by Home's "Running now" line, so both say the same thing. Nothing here reads a
 * run's raw output: a tool call is said from its name and its one-line `summary` (what each
 * parser in `crates/runner` puts there: the file, the command, the pattern), and everything the
 * words cannot say (pid, session, usage, stderr, a tool this does not know) is left out. While a
 * run is live, what cannot be said reads "Working".
 */

// ---- Shape -----------------------------------------------------------------

/** A piece of a sentence. The app draws `code` in the code font and `page` as a link. */
export type Part =
  | { kind: "text"; text: string }
  | { kind: "strong"; text: string }
  | { kind: "code"; text: string }
  | { kind: "page"; path: string; title: string };

/**
 * `you`: needs the owner (amber). `failed`: a failure, plain text with an alert icon. `live`:
 * going on now (a water dot).
 */
export type StepTone = "plain" | "live" | "you" | "failed";

export interface Step {
  key: string;
  /** Unix ms; null for the live step, which is "now". */
  at: number | null;
  tone: StepTone;
  parts: Part[];
  /** The whole text when `parts` show a shortened one: a way to read it all. */
  full?: string;
}

export interface PageRef {
  path: string;
  title: string;
}

export interface ConnectorName {
  slug: string;
  name: string;
}

export interface SayContext {
  /** Pi and script agents send their words in pieces; see `MERGES_TEXT`. */
  adapter?: AdapterKind | null;
  /** Names of connectors, to say "GitHub" and not "github". */
  connectors?: readonly ConnectorName[];
  /** A memory page's title by its path; the file name says it when this does not. */
  pageTitle?: (path: string) => string | undefined;
  /** The project's folder: file paths under it are shown without it. */
  projectPath?: string | null;
}

// ---- Words -----------------------------------------------------------------

const t = (text: string): Part => ({ kind: "text", text });
const strong = (text: string): Part => ({ kind: "strong", text });
const code = (text: string): Part => ({ kind: "code", text });

export function partsText(parts: readonly Part[]): string {
  return parts.map((p) => (p.kind === "page" ? p.title : p.text)).join("");
}

export function stepText(step: Pick<Step, "parts">): string {
  return partsText(step.parts).replace(/\s+/g, " ").trim();
}

/** The sentence's last part gets a full stop unless it already ends one. */
function ended(parts: Part[]): Part[] {
  const last = parts[parts.length - 1];
  if (!last) return parts;
  const text = last.kind === "page" ? last.title : last.text;
  return /[.!?…]$/.test(text.trim()) ? parts : [...parts, t(".")];
}

const FEW_NAMES = 3;

/** A path as the owner would say it: under the project's folder, else its last three parts (a short one as it is). */
export function shortPath(path: string, base?: string | null): string {
  const clean = path.trim().replace(/\\/g, "/");
  const root = base?.trim().replace(/\\/g, "/").replace(/\/+$/, "");
  if (root && clean.startsWith(`${root}/`)) return clean.slice(root.length + 1);
  if (clean.startsWith("/") || /^[A-Za-z]:\//.test(clean)) {
    const parts = clean.split("/").filter(Boolean);
    return parts.length <= 3 ? clean : parts.slice(-3).join("/");
  }
  return clean;
}

function shorten(text: string, max: number): string {
  if (text.length <= max) return text;
  const cut = text.slice(0, max);
  const space = cut.lastIndexOf(" ");
  return `${(space > max * 0.6 ? cut.slice(0, space) : cut).trimEnd()}…`;
}

/** `login-flow` as "Login flow", for a memory page with no title at hand. */
function titleFromPath(path: string): string {
  const stem = path.split("/").pop()?.replace(/\.md$/i, "") ?? path;
  const words = stem.replace(/[-_]+/g, " ").trim();
  return words ? words.charAt(0).toUpperCase() + words.slice(1) : path;
}

// ---- What a tool is --------------------------------------------------------

export type Kind =
  | "read_file"
  | "change_file"
  | "search_code"
  | "command"
  | "web_fetch"
  | "web_search"
  | "subagent"
  | "memory_read"
  | "memory_search"
  | "memory_list"
  | "memory_write"
  | "task_get"
  | "task_list"
  | "task_comment"
  | "task_status"
  | "task_create"
  | "approval_request"
  | "approval_run"
  | "set_my_instructions"
  | "connector"
  | "mcp";

interface Tool {
  kind: Kind;
  /** A connector's name, or another MCP server's. */
  server?: string;
  /** The tool's own name in words ("list pull requests"), for connector and MCP tools. */
  words?: string;
}

/** zerohead's own tools (`crates/server/src/mcp.rs`). */
const ZEROHEAD_TOOLS: Record<string, Kind> = {
  task_get: "task_get",
  task_list_mine: "task_list",
  task_comment: "task_comment",
  task_set_status: "task_status",
  task_create: "task_create",
  memory_search: "memory_search",
  memory_list: "memory_list",
  memory_read: "memory_read",
  memory_write: "memory_write",
  approval_request: "approval_request",
  approval_run: "approval_run",
  set_my_instructions: "set_my_instructions",
};

/**
 * The tools the agents' own CLIs emit, by lower-case name. Evidence per adapter is in plan/07's
 * mapping table. A name not here says nothing (while a run is live that reads "Working").
 */
const BUILTIN_TOOLS: Record<string, Kind> = {
  // Claude Code (Read, Edit, Write, NotebookEdit, Bash, WebSearch and Task are in the tool list
  // of a captured init line; Grep, Glob, WebFetch and MultiEdit are from its documentation).
  read: "read_file",
  notebookread: "read_file",
  edit: "change_file",
  multiedit: "change_file",
  write: "change_file",
  notebookedit: "change_file",
  bash: "command",
  grep: "search_code",
  glob: "search_code",
  webfetch: "web_fetch",
  websearch: "web_search",
  task: "subagent",
  // Codex: `command_execution` is captured; `file_change` and `web_search` are from its
  // documentation and parser tests.
  command_execution: "command",
  file_change: "change_file",
  web_search: "web_search",
  // Cursor (`<name>ToolCall` without the suffix; from its documentation): shell, ls, delete.
  shell: "command",
  ls: "search_code",
  delete: "change_file",
  // Pi (from its documentation): find. OpenCode: no fixture shows a tool; it shares these
  // names (patch, apply_patch, list) by their documentation.
  find: "search_code",
  patch: "change_file",
  apply_patch: "change_file",
  list: "search_code",
};

const CONNECTOR_PREFIX = "x_";

function words(name: string): string {
  return name.replace(/[_-]+/g, " ").trim();
}

function classify(rawName: string, context: SayContext): Tool | null {
  let name = rawName.trim();
  if (!name) return null;
  let server: string | null = null;
  const mcp = /^mcp__(.+?)__(.+)$/.exec(name);
  if (mcp) {
    server = mcp[1]!;
    name = mcp[2]!;
  } else {
    // OpenCode names an MCP tool `<server>_<tool>` (assumed).
    const prefixed = /^zerohead[_-](.+)$/.exec(name);
    if (prefixed && (prefixed[1]! in ZEROHEAD_TOOLS || prefixed[1]!.startsWith(CONNECTOR_PREFIX))) {
      server = "zerohead";
      name = prefixed[1]!;
    }
  }
  if (name in ZEROHEAD_TOOLS && (server === null || server === "zerohead")) {
    return { kind: ZEROHEAD_TOOLS[name]! };
  }
  if (server === "zerohead" && name.startsWith(CONNECTOR_PREFIX)) {
    const rest = name.slice(CONNECTOR_PREFIX.length);
    const cut = rest.indexOf("_");
    const slug = cut > 0 ? rest.slice(0, cut) : rest;
    const found = context.connectors?.find((c) => c.slug === slug);
    const display = found?.name ?? slug.charAt(0).toUpperCase() + slug.slice(1);
    return { kind: "connector", server: display, words: cut > 0 ? words(rest.slice(cut + 1)) : "" };
  }
  if (server !== null) {
    return { kind: "mcp", server: words(server), words: words(name) };
  }
  const kind = BUILTIN_TOOLS[name.toLowerCase()];
  return kind ? { kind } : null;
}

// ---- Commands ---------------------------------------------------------------

/** `/usr/bin/zsh -lc 'cargo test'` is "cargo test": Codex runs every command through a shell. */
function unwrapShell(command: string): string {
  const wrapped = /^(?:\S*\/)?(?:ba|z|da|k)?sh\s+-[a-z]*c\s+(['"])([\s\S]*)\1$/.exec(command.trim());
  return wrapped ? wrapped[2]! : command.trim();
}

type CommandClass = "tests" | "build" | "other";

/** Splits a command line into its commands (at `&&`, `||`, `;`, `|` and new lines outside quotes) and words. */
function commandSegments(command: string): string[][] {
  const segments: string[][] = [[]];
  let word = "";
  let quote: string | null = null;
  const endWord = () => {
    if (word) segments[segments.length - 1]!.push(word);
    word = "";
  };
  const endSegment = () => {
    endWord();
    segments.push([]);
  };
  const text = unwrapShell(command);
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i]!;
    if (quote) {
      if (ch === quote) quote = null;
      else word += ch;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === "&" || ch === "|") {
      if (text[i + 1] === ch) i += 1;
      endSegment();
    } else if (ch === ";" || ch === "\n") {
      endSegment();
    } else if (/\s/.test(ch)) {
      endWord();
    } else {
      word += ch;
    }
  }
  endWord();
  return segments.filter((tokens) => tokens.length > 0);
}

const ASSIGNMENT = /^[A-Za-z_][A-Za-z0-9_]*=/;
/** Words that only start another command. */
const WRAPPERS = new Set(["time", "sudo", "env", "nohup", "command", "exec"]);
/** Package-manager options that take a value as the next word. */
const VALUE_OPTIONS = new Set(["--dir", "-C", "--filter", "-F", "--prefix", "--cwd", "--workspace", "-w"]);
const TEST_TOOLS = new Set(["pytest", "py.test", "vitest", "jest", "mocha", "rspec", "phpunit", "ava"]);

/** The words that are not options. An option in `VALUE_OPTIONS` takes the next word with it. */
function positional(tokens: readonly string[]): string[] {
  const out: string[] = [];
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i]!;
    if (tok.startsWith("-") || tok.startsWith("+")) {
      if (VALUE_OPTIONS.has(tok)) i += 1;
      continue;
    }
    out.push(tok);
  }
  return out;
}

function scriptClass(script: string | undefined): CommandClass {
  if (!script) return "other";
  if (/^(test|t)(:|$)/.test(script)) return "tests";
  if (/^build(:|$)/.test(script)) return "build";
  return "other";
}

/** What one command is, from its own command word (and sub-command), never from its arguments' text. */
function segmentClass(tokens: readonly string[]): CommandClass {
  let at = 0;
  while (at < tokens.length && (ASSIGNMENT.test(tokens[at]!) || WRAPPERS.has(tokens[at]!))) at += 1;
  const [word, ...rest] = tokens.slice(at);
  if (!word) return "other";
  const name = word.split("/").pop()!;
  const pos = positional(rest);
  switch (name) {
    case "cargo": {
      const sub = positional(rest.filter((t) => !t.startsWith("+")))[0];
      return sub === "test" || sub === "nextest" || sub === "t" ? "tests" : sub === "build" || sub === "b" ? "build" : "other";
    }
    case "npm":
    case "pnpm":
    case "yarn":
    case "bun": {
      const first = pos[0];
      if (first === "run" || first === "run-script") return scriptClass(pos[1]);
      if (first === "exec" || first === "dlx") return TEST_TOOLS.has(pos[1] ?? "") ? "tests" : "other";
      return scriptClass(first);
    }
    case "npx":
    case "bunx":
    case "pnpx":
      return TEST_TOOLS.has(pos[0] ?? "") ? "tests" : "other";
    case "python":
    case "python3": {
      const m = rest.indexOf("-m");
      const module = m >= 0 ? rest[m + 1] : undefined;
      return module === "pytest" || module === "unittest" ? "tests" : "other";
    }
    case "go":
    case "dotnet":
      return pos[0] === "test" ? "tests" : pos[0] === "build" ? "build" : "other";
    case "mvn":
      return pos[0] === "test" ? "tests" : pos[0] === "package" || pos[0] === "compile" ? "build" : "other";
    case "gradle":
    case "gradlew":
      return pos[0] === "test" ? "tests" : pos[0] === "build" || pos[0] === "assemble" ? "build" : "other";
    case "make":
      return pos[0] === undefined || pos[0] === "build" || pos[0] === "all"
        ? "build"
        : pos[0] === "test" || pos[0] === "check"
          ? "tests"
          : "other";
    case "tsc":
      return rest.includes("--noEmit") ? "other" : "build";
    case "vite":
    case "webpack":
      return name === "webpack" || pos[0] === "build" ? "build" : "other";
    case "cmake":
      return rest.includes("--build") ? "build" : "other";
    default:
      return TEST_TOOLS.has(name) ? "tests" : "other";
  }
}

/** A command is a test or a build only when one of its commands is: tests win. */
function commandClass(command: string): CommandClass {
  const classes = commandSegments(command).map(segmentClass);
  return classes.includes("tests") ? "tests" : classes.includes("build") ? "build" : "other";
}

const SECRET_OPTION = /^--?(token|password|passwd|secret|api[-_]?key|apikey|auth|access[-_]?token|p)$/i;

/** The words of a command with what looks like a secret value cut out: an assignment keeps its name, and a value after a secret option or `Bearer` is hidden. */
function hideSecrets(words: readonly string[]): string[] {
  const out: string[] = [];
  for (let i = 0; i < words.length; i += 1) {
    const word = words[i]!;
    const assigned = /^([A-Za-z_][A-Za-z0-9_]*)=/.exec(word);
    const option = /^(--?[A-Za-z][A-Za-z-]*)=/.exec(word);
    if (assigned) {
      out.push(`${assigned[1]}=…`);
    } else if (option && SECRET_OPTION.test(option[1]!)) {
      out.push(`${option[1]}=…`);
    } else if (/^bearer$/i.test(word) || SECRET_OPTION.test(word)) {
      out.push(word);
      const next = words[i + 1];
      if (next !== undefined && (!next.startsWith("-") || /^bearer$/i.test(word))) {
        out.push("…");
        i += 1;
      }
    } else {
      out.push(word);
    }
  }
  return out;
}

/** The command's first words, enough to tell it apart, with nothing that looks like a secret. */
function firstWords(command: string): string {
  const parts = hideSecrets(unwrapShell(command).split(/\s+/).filter(Boolean));
  const head = parts.slice(0, 4).join(" ");
  return shorten(parts.length > 4 ? `${head} …` : head, 48);
}

// ---- Actions: a call with its result ----------------------------------------

interface Action {
  tool: Tool;
  raw: string;
  summary: string;
  seq: number;
  at: number;
  /** null: no result yet. */
  ok: boolean | null;
}

type Tense = "past" | "now";

function pathOf(action: Action, context: SayContext): string | null {
  return action.summary.trim() ? shortPath(action.summary, context.projectPath) : null;
}

function pageOf(action: Action, context: SayContext): Part {
  const path = action.summary.trim();
  return {
    kind: "page",
    path,
    title: context.pageTitle?.(path) ?? titleFromPath(path),
  };
}

function hostOf(url: string): string {
  try {
    return new URL(url).host || url;
  } catch {
    return shorten(url, 40);
  }
}

/** One call, said. */
function say(action: Action, tense: Tense, context: SayContext): Part[] {
  const past = tense === "past";
  const verb = (done: string, going: string) => (past ? done : going);
  const { tool } = action;
  const detail = action.summary.trim();
  switch (tool.kind) {
    case "read_file": {
      const path = pathOf(action, context);
      return path ? [t(`${verb("Read", "Reading")} `), code(path)] : [t(`${verb("Read", "Reading")} a file`)];
    }
    case "change_file": {
      const path = pathOf(action, context);
      return path
        ? [t(`${verb("Changed", "Changing")} `), code(path)]
        : [t(`${verb("Changed", "Changing")} a file`)];
    }
    case "search_code":
      return detail
        ? [t(`${verb("Searched", "Searching")} the code for `), code(shorten(detail, 48))]
        : [t(`${verb("Searched", "Searching")} the code`)];
    case "command": {
      const kind = commandClass(detail);
      if (kind === "tests") return [t(verb("Ran the tests", "Running the tests"))];
      if (kind === "build") return [t(verb("Built the project", "Building the project"))];
      return detail
        ? [t(`${verb("Ran", "Running")} `), code(firstWords(detail))]
        : [t(verb("Ran a command", "Running a command"))];
    }
    case "web_fetch":
      return detail
        ? [t(`${verb("Read", "Reading")} the web page `), code(hostOf(detail))]
        : [t(`${verb("Read", "Reading")} a web page`)];
    case "web_search":
      return detail
        ? [t(`${verb("Searched", "Searching")} the web for `), code(shorten(detail, 48))]
        : [t(`${verb("Searched", "Searching")} the web`)];
    case "subagent":
      return [t(verb("Started a helper", "Running a helper")), ...(detail ? [t(`: ${shorten(detail, 80)}`)] : [])];
    case "memory_read":
      return detail
        ? [t(`${verb("Read", "Reading")} the memory page `), pageOf(action, context)]
        : [t(`${verb("Read", "Reading")} a memory page`)];
    case "memory_search":
      return detail
        ? [t(`${verb("Searched", "Searching")} the memory for `), code(shorten(detail, 48))]
        : [t(`${verb("Searched", "Searching")} the memory`)];
    case "memory_list":
      return [t(`${verb("Looked", "Looking")} through the memory pages`)];
    case "memory_write":
      return detail
        ? [t(`${verb("Wrote", "Writing")} the memory page `), pageOf(action, context)]
        : [t(`${verb("Wrote", "Writing")} a memory page`)];
    case "task_get":
      return [t(`${verb("Read", "Reading")} the task`)];
    case "task_list":
      return [t(`${verb("Looked", "Looking")} at its tasks`)];
    case "task_comment":
      return [t(`${verb("Commented", "Commenting")} on the task`)];
    case "task_status":
      return [
        t(`${verb("Set", "Setting")} the task to ${detail ? detail.replace(/_/g, " ") : "a new status"}`),
      ];
    case "task_create":
      return [t(`${verb("Created", "Creating")} the task${detail ? `: ${shorten(detail, 80)}` : ""}`)];
    case "approval_request":
      return [
        t(
          `${verb("Asked", "Asking")} you to approve${detail ? `: ${shorten(detail.replace(/[.!?…]+$/, ""), 100)}` : ""}`,
        ),
      ];
    case "approval_run":
      return [t(`${verb("Ran", "Running")} the action you approved`)];
    case "set_my_instructions":
      return [t(`${verb("Wrote", "Writing")} its instructions`)];
    case "connector":
      return [
        t(
          `${verb("Asked", "Asking")} ${tool.server ?? "a connector"}${tool.words ? ` to ${tool.words}` : ""}`,
        ),
      ];
    case "mcp":
      return [t(`${verb("Used", "Using")} ${tool.server ?? "a tool"}${tool.words ? `: ${tool.words}` : ""}`)];
  }
}

/** Kinds that read better as a list: the files changed, the tasks created. */
const LIST_KINDS: ReadonlySet<Kind> = new Set(["read_file", "change_file", "memory_read", "memory_write", "task_create"]);

/**
 * What makes two calls "the same thing" for folding. A list kind folds with its own kind, and the
 * rest only with equal calls (same argument), so different arguments are never said as the first
 * one repeated. Commands fold by what they are (tests, a build, other).
 */
function foldKey(action: Action): string {
  const { tool } = action;
  if (tool.kind === "command") return `command:${commandClass(action.summary)}`;
  if (tool.kind === "connector" || tool.kind === "mcp") return `${tool.kind}:${tool.server}:${tool.words}`;
  if (LIST_KINDS.has(tool.kind)) return tool.kind;
  return `${tool.kind}:${action.summary.trim()}`;
}

function listed(prefix: string, names: Part[]): Part[] {
  const out: Part[] = [t(prefix)];
  names.forEach((name, i) => {
    if (i > 0) out.push(t(", "));
    out.push(name);
  });
  return out;
}

/** Up to three names, then "and N more". */
function listedWithRest(prefix: string, names: Part[]): Part[] {
  const shown = names.slice(0, FEW_NAMES);
  const out = listed(prefix, shown);
  return names.length > shown.length ? [...out, t(` and ${names.length - shown.length} more`)] : out;
}

/** Several calls that are the same thing in a row, said once with a count. */
function sayFolded(group: Action[], context: SayContext): Part[] {
  const first = group[0]!;
  const n = group.length;
  if (LIST_KINDS.has(first.tool.kind)) {
    // The same file or page twice is one thing, said once.
    const unique = [...new Map(group.map((a) => [a.summary.trim(), a])).values()];
    const nu = unique.length;
    if (nu === 1) return say(first, "past", context);
    switch (first.tool.kind) {
      case "read_file":
        return listedWithRest(`Read ${nu} files: `, unique.map((a) => code(pathOf(a, context) ?? "a file")));
      case "change_file":
        return listedWithRest(`Changed ${nu} files: `, unique.map((a) => code(pathOf(a, context) ?? "a file")));
      case "memory_read":
        return listedWithRest(`Read ${nu} memory pages: `, unique.map((a) => pageOf(a, context)));
      case "memory_write":
        return listedWithRest(`Wrote ${nu} memory pages: `, unique.map((a) => pageOf(a, context)));
      default:
        return listedWithRest(`Created ${nu} tasks: `, unique.map((a) => t(shorten(a.summary.trim() || "a task", 40))));
    }
  }
  if (first.tool.kind === "command") {
    // Every call in the group is of one class (see foldKey).
    const kind = commandClass(first.summary);
    return kind === "tests"
      ? [t(`Ran the tests ${n} times`)]
      : kind === "build"
        ? [t(`Built the project ${n} times`)]
        : [t(`Ran ${n} commands`)];
  }
  // Equal calls (same argument): the call, with how many times.
  return [...say(first, "past", context), t(` ${n} times`)];
}

// ---- Events into rows --------------------------------------------------------

/** Pi sends its words in small pieces and a script sends one line at a time: each run of them is one message. */
const MERGES_TEXT: Partial<Record<AdapterKind, string>> = { pi: "", process: "\n" };

type Item =
  | { type: "text"; seq: number; at: number; text: string; open: boolean }
  | { type: "action"; action: Action }
  | { type: "end"; seq: number; at: number; event: Extract<RunEvent, { type: "finished" }> };

function looksLikeJson(text: string): boolean {
  const trimmed = text.trim();
  if (!/^[{[]/.test(trimmed)) return false;
  try {
    JSON.parse(trimmed);
    return true;
  } catch {
    return false;
  }
}

function toItems(
  entries: readonly RunLogEntry[],
  context: SayContext,
  leaveOut: ReadonlySet<Kind>,
): Item[] {
  const items: Item[] = [];
  const pending: Action[] = [];
  const merge = context.adapter ? MERGES_TEXT[context.adapter] : undefined;
  for (const entry of entries) {
    const { event } = entry;
    switch (event.type) {
      case "text": {
        const last = items[items.length - 1];
        if (merge !== undefined && last?.type === "text" && last.open) {
          last.text += merge + event.text;
        } else {
          items.push({ type: "text", seq: entry.seq, at: entry.at, text: event.text, open: merge !== undefined });
        }
        break;
      }
      case "tool_call": {
        const last = items[items.length - 1];
        if (last?.type === "text") last.open = false;
        const tool = classify(event.name, context);
        if (!tool || leaveOut.has(tool.kind)) break;
        const action: Action = {
          tool,
          raw: event.name,
          summary: event.summary,
          seq: entry.seq,
          at: entry.at,
          ok: null,
        };
        pending.push(action);
        items.push({ type: "action", action });
        break;
      }
      case "tool_result": {
        const last = items[items.length - 1];
        if (last?.type === "text") last.open = false;
        const at = pending.findIndex((a) => a.raw === event.name || event.name === "");
        if (at >= 0) {
          pending[at]!.ok = event.ok;
          pending.splice(at, 1);
          break;
        }
        const tool = classify(event.name, context);
        // A result with no call before it (Codex's file changes): said without a summary.
        if (tool && !leaveOut.has(tool.kind)) {
          items.push({
            type: "action",
            action: { tool, raw: event.name, summary: "", seq: entry.seq, at: entry.at, ok: event.ok },
          });
        }
        break;
      }
      case "finished": {
        const last = items[items.length - 1];
        if (last?.type === "text") last.open = false;
        items.push({ type: "end", seq: entry.seq, at: entry.at, event });
        break;
      }
      default:
        // started, session, usage, usage_window, stderr: never said.
        break;
    }
  }
  return items;
}

/** A message from the agent: one line, shortened, with the whole text a click away. */
function messageStep(item: Extract<Item, { type: "text" }>, key: string): Step | null {
  const text = item.text.trim();
  // Lines a parser could not read are kept as text; JSON is never a message.
  if (!text || looksLikeJson(text)) return null;
  const first = text.split(/\r?\n/).find((line) => line.trim())!.replace(/\s+/g, " ").trim();
  const line = shorten(first, 180);
  return {
    key,
    at: item.at,
    tone: "plain",
    parts: [t(line)],
    ...(line !== first || /\n/.test(text) ? { full: text } : {}),
  };
}

export interface RunSteps {
  steps: Step[];
  /** The call going on now, said as it happens ("Running the tests"), when a run is live. */
  pending: Step | null;
  /** Files the run changed, in order, without repeats. */
  changed: string[];
  /** Memory pages the run read, without repeats. */
  pages: PageRef[];
  /** How the run ended, when its log says so. */
  end: Extract<RunEvent, { type: "finished" }> | null;
  endAt: number | null;
  /** Whether the run said anything of its own (a message). */
  saidSomething: boolean;
}

/** The steps of one run's log, oldest first. Calls of one kind in a row are one sentence. */
export function describeRun(
  entries: readonly RunLogEntry[] | undefined,
  context: SayContext,
  options: { live?: boolean; keyPrefix?: string; leaveOut?: readonly Kind[] } = {},
): RunSteps {
  const items = toItems(entries ?? [], context, new Set(options.leaveOut));
  const prefix = options.keyPrefix ?? "";
  const steps: Step[] = [];
  const changed: string[] = [];
  const pages = new Map<string, PageRef>();
  let pending: Step | null = null;
  let end: RunSteps["end"] = null;
  let endAt: number | null = null;
  let saidSomething = false;

  let index = 0;
  while (index < items.length) {
    const item = items[index]!;
    if (item.type === "text") {
      const step = messageStep(item, `${prefix}${item.seq}`);
      if (step) {
        steps.push(step);
        saidSomething = true;
      }
      index += 1;
      continue;
    }
    if (item.type === "end") {
      end = item.event;
      endAt = item.at;
      index += 1;
      continue;
    }
    const action = item.action;
    // The call going on now is the live step, not a sentence of its own.
    if (options.live && action.ok === null && index === items.length - 1) {
      pending = {
        key: `${prefix}${action.seq}`,
        at: null,
        tone: "live",
        parts: ended(say(action, "now", context)),
      };
      index += 1;
      continue;
    }
    // Fold the calls of one kind that follow, when none of them failed or is still going.
    const group: Action[] = [action];
    // Only calls that were answered and went well fold. A failed one, and one that never got an
    // answer, are said by themselves.
    const settled = (a: Action) => a.ok === true;
    if (settled(action)) {
      let next = index + 1;
      while (next < items.length) {
        const candidate = items[next]!;
        if (candidate.type !== "action" || !settled(candidate.action)) break;
        if (foldKey(candidate.action) !== foldKey(action)) break;
        group.push(candidate.action);
        next += 1;
      }
      index = next;
    } else {
      index += 1;
    }
    for (const a of group) {
      // Only a call that was answered and went well counts as a file changed or a page read.
      if (a.ok !== true) continue;
      if (a.tool.kind === "change_file") {
        const names = a.raw === "file_change" && a.summary.includes(", ") ? a.summary.split(", ") : [a.summary];
        for (const name of names) {
          const short = name.trim() ? shortPath(name, context.projectPath) : "";
          if (short && !changed.includes(short)) changed.push(short);
        }
      }
      if (a.tool.kind === "memory_read" && a.summary.trim()) {
        const path = a.summary.trim();
        if (!pages.has(path)) pages.set(path, { path, title: context.pageTitle?.(path) ?? titleFromPath(path) });
      }
    }
    const only = group.length === 1 ? group[0]! : null;
    const failed = only?.ok === false;
    const unanswered = only?.ok === null;
    let parts: Part[];
    // In a run that is still going, the answer may simply not have come yet (calls made side by
    // side), so the call is said as going on. Once the run is over it never finished.
    const abandoned = unanswered && !options.live;
    if (unanswered) {
      const now = say(only!, "now", context);
      const head = now[0]!;
      // Said as started, not as done: "Started changing src/a.rs. It did not finish."
      const started: Part =
        head.kind === "text" ? t(`Started ${head.text.charAt(0).toLowerCase()}${head.text.slice(1)}`) : head;
      parts = abandoned ? [started, ...now.slice(1)] : now;
    } else {
      parts = only ? say(only, "past", context) : sayFolded(group, context);
    }
    steps.push({
      key: `${prefix}${action.seq}`,
      at: action.at,
      tone: failed ? "failed" : "plain",
      parts: ended(
        failed ? [...ended(parts), t(" It did not work.")] : abandoned ? [...ended(parts), t(" It did not finish.")] : parts,
      ),
    });
  }
  return { steps, pending, changed, pages: [...pages.values()], end, endAt, saidSomething };
}

/**
 * Home's one line: what the run is doing, or did last. The call going on is said as it happens;
 * with nothing to say it reads "Working".
 */
export function latestStep(
  entries: readonly RunLogEntry[] | undefined,
  context: SayContext = {},
): string {
  const run = describeRun(entries, context, { live: true });
  const step = run.pending ?? run.steps[run.steps.length - 1];
  if (!step) return "Working";
  // A message is one line here, whole: the line is cut by the screen, not by the words.
  const line = (step.full ? step.full.replace(/\s+/g, " ").trim() : stepText(step)) || "Working";
  return line;
}

// ---- A task's whole history ---------------------------------------------------

export interface RunInput {
  run: Run;
  agentName: string;
  adapter: AdapterKind | null;
  /** Undefined while the log is loading. */
  entries: readonly RunLogEntry[] | undefined;
}

export interface WhatHappenedInput {
  task: Pick<Task, "title" | "description" | "created_at">;
  comments: readonly TaskComment[];
  runs: readonly RunInput[];
  /** Every approval of this task, whatever its status. */
  approvals: readonly Approval[];
  /** The name for a comment's author: "agent:<id>" becomes the agent's name. */
  nameOf: (actor: string) => string;
  context: Omit<SayContext, "adapter">;
  now: number;
}

export interface WhatHappened {
  steps: Step[];
  changedFiles: string[];
  pagesRead: PageRef[];
}

function minutes(seconds: number): string {
  if (seconds % 60 === 0 && seconds >= 60) {
    const m = seconds / 60;
    return m === 1 ? "1 minute" : `${m} minutes`;
  }
  return `${seconds} seconds`;
}

/** zerohead never retries a run by itself; a failed run says so, as the engine's own note did. */
const NOT_RETRIED = "It will not be retried automatically.";

/** The engine's note on a task when a run fails or times out: the ending row says all of it. */
const RUN_ENDED_NOTE = /^Run (failed|timed out): /;

/** How a run ended, as one sentence. `null` while it has not. */
function endStep(
  input: RunInput,
  run: RunSteps,
  said: boolean,
): { step: Step; message: Step | null } | null {
  const { run: r } = input;
  const key = `${r.id}:end`;
  const outcome: string | null =
    run.end?.outcome ??
    (["succeeded", "failed", "cancelled", "timed_out"].includes(r.status) ? r.status : null);
  if (!outcome) return null;
  const at = run.endAt ?? r.finished_at ?? r.updated_at;
  const error = run.end?.error ?? r.error ?? null;
  // A run that sent no message of its own still has its answer, said once.
  const answer = !said && (run.end?.result_text ?? r.result_text) ? (run.end?.result_text ?? r.result_text)! : null;
  const message = answer
    ? messageStep({ type: "text", seq: -1, at, text: answer, open: false }, `${r.id}:answer`)
    : null;
  const cost = r.cost_e7 != null ? ` Cost ${formatMoneyE7(r.cost_e7)}.` : "";
  switch (outcome) {
    case "succeeded":
      return { step: { key, at, tone: "plain", parts: [t(`Finished.${cost}`)] }, message };
    case "failed": {
      // The runner's "exited with code 1: <its last lines of output>" says only the code on the
      // line; the output is behind "Show all". zerohead's own sentences are said whole.
      const clean = error ? error.trim() : "";
      const fromOutput = /^(exited with code -?\d+|killed by a signal|the agent exited before it finished): ([\s\S]+)$/.exec(clean);
      const cap1 = (text: string) => `${text.charAt(0).toUpperCase()}${text.slice(1)}`;
      const sentence = (text: string) => cap1(asSentence(text.replace(/\s+/g, " ").trim()));
      const line = fromOutput ? `Failed. ${cap1(fromOutput[1]!)}.` : clean ? `Failed. ${sentence(clean)}` : "Failed.";
      const text = `${line} ${NOT_RETRIED}`;
      const whole = fromOutput ? `Failed. ${cap1(clean.replace(/\s+$/, ""))}. ${NOT_RETRIED}` : null;
      const shown = shorten(text, 220);
      return {
        step: {
          key,
          at,
          tone: "failed",
          parts: [t(shown)],
          ...(whole ? { full: whole } : shown !== text ? { full: text } : {}),
        },
        message,
      };
    }
    case "cancelled":
      return { step: { key, at, tone: "plain", parts: [t(`Stopped before it finished.${cost}`)] }, message };
    default: {
      const seconds = /timed out after (\d+) s/.exec(error ?? "")?.[1];
      return {
        step: {
          key,
          at,
          tone: "failed",
          parts: [
            t(`${seconds ? `Timed out after ${minutes(Number(seconds))}.` : "Timed out."} ${NOT_RETRIED}`),
          ],
        },
        message,
      };
    }
  }
}

/**
 * The task's history in order, oldest first, across all its runs: what the owner asked and wrote,
 * what each run did and how it ended, the approvals it asked for, and the live step last.
 */
export function whatHappened(input: WhatHappenedInput): WhatHappened {
  const rows: { step: Step; order: number }[] = [];
  let order = 0;
  const add = (step: Step) => rows.push({ step, order: (order += 1) });

  const request = input.task.description.trim() || input.task.title.trim();
  if (request) {
    const message = messageStep(
      { type: "text", seq: -1, at: input.task.created_at, text: request, open: false },
      "request",
    );
    if (message) {
      add({ ...message, parts: [strong("You"), t(" wrote: "), ...message.parts] });
    }
  }

  // The agents' own comments are said here; the call that wrote one is left out.
  for (const comment of input.comments) {
    if (comment.author === "system" && RUN_ENDED_NOTE.test(comment.body)) continue;
    const own = comment.author === "user";
    const message = messageStep(
      { type: "text", seq: -1, at: comment.created_at, text: comment.body, open: false },
      `comment:${comment.id}`,
    );
    if (!message) continue;
    const who = own ? "You" : comment.author === "system" ? null : input.nameOf(comment.author);
    add({
      ...message,
      parts: who
        ? [strong(who), t(own ? " wrote: " : " commented: "), ...message.parts]
        : message.parts,
    });
  }

  for (const approval of input.approvals) {
    const title = shorten(approval.title.replace(/[.!?…]+$/, "").trim(), 100);
    add({
      key: `approval:${approval.id}`,
      at: approval.created_at,
      tone: approval.status === "pending" ? "you" : "plain",
      parts: [
        t(`Asked you to approve: ${title}.`),
        ...(approval.status === "pending" ? [t(" Waiting for you.")] : []),
      ],
    });
    if (approval.status !== "pending" && approval.decided_at !== null) {
      add({
        key: `approval:${approval.id}:decided`,
        at: approval.decided_at,
        tone: "plain",
        parts: [t(approval.status === "approved" ? "You approved it." : `You ${approval.status === "rejected" ? "declined" : "decided"} it.`)],
      });
    }
  }

  const changed: string[] = [];
  const pages = new Map<string, PageRef>();
  const runs = [...input.runs].sort((a, b) => a.run.created_at - b.run.created_at);
  for (const input_ of runs) {
    const { run } = input_;
    const live = run.status === "running" || run.status === "queued";
    const described = describeRun(
      input_.entries,
      { ...input.context, adapter: input_.adapter },
      // The comment an agent wrote, and the approval it asked for, are said from their own
      // records (with their times and their answers), not twice.
      { live, keyPrefix: `${run.id}:`, leaveOut: ["task_comment", "approval_request"] },
    );
    add(
      run.status === "queued"
        ? { key: `${run.id}:start`, at: run.created_at, tone: "plain", parts: [t(`${input_.agentName} is waiting to start.`)] }
        : {
            key: `${run.id}:start`,
            at: run.started_at ?? run.created_at,
            tone: "plain",
            parts: [strong(input_.agentName), t(" started working.")],
          },
    );
    // The agent's own comments are in the list already; the call that wrote one adds nothing.
    for (const step of described.steps) add(step);
    const ending = live ? null : endStep(input_, described, described.saidSomething);
    if (ending?.message) add(ending.message);
    if (ending) add(ending.step);
    if (run.status === "running") {
      add(
        described.pending ?? {
          key: `${run.id}:working`,
          at: null,
          tone: "live",
          parts: [t("Working.")],
        },
      );
    }
    for (const file of described.changed) if (!changed.includes(file)) changed.push(file);
    for (const page of described.pages) if (!pages.has(page.path)) pages.set(page.path, page);
  }

  const key = (row: { step: Step; order: number }) => row.step.at ?? Number.POSITIVE_INFINITY;
  rows.sort((a, b) => key(a) - key(b) || a.order - b.order);
  return { steps: rows.map((r) => r.step), changedFiles: changed, pagesRead: [...pages.values()] };
}
