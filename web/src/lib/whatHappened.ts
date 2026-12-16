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
import { formatFallbackRunSentence, formatTaskOverrideRunSentence } from "./fallback";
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
  | "hire_agent"
  | "delete_agent"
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
  hire_agent: "hire_agent",
  delete_agent: "delete_agent",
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
  // Antigravity (`agy`) built-in tools.
  view_file: "read_file",
  read_file: "read_file",
  replace_file_content: "change_file",
  multi_replace_file_content: "change_file",
  write_to_file: "change_file",
  write_file: "change_file",
  edit_file: "change_file",
  run_command: "command",
  grep_search: "search_code",
  find_by_name: "search_code",
  list_dir: "search_code",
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
    case "hire_agent":
      return [t(`${verb("Asked", "Asking")} you to hire an agent`)];
    case "delete_agent":
      return [t(`${verb("Asked", "Asking")} you to delete an agent`)];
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

/** The files one call changed, as the owner would say them. Codex names several in one call. */
function fileNames(action: Pick<Action, "raw" | "summary">, context: SayContext): string[] {
  const names =
    action.raw === "file_change" && action.summary.includes(", ") ? action.summary.split(", ") : [action.summary];
  return names.filter((name) => name.trim()).map((name) => shortPath(name, context.projectPath));
}

/**
 * One call said by itself. A failed one says so. One that never got an answer is said as started
 * and not finished once the run is over; while the run goes the answer may simply not have come
 * yet (calls made side by side), so it is said as going on.
 */
function alone(action: Action, context: SayContext, live: boolean): { parts: Part[]; failed: boolean; abandoned: boolean } {
  if (action.ok === null) {
    const now = say(action, "now", context);
    if (live) return { parts: ended(now), failed: false, abandoned: false };
    const head = now[0]!;
    // Said as started, not as done: "Started changing src/a.rs. It did not finish."
    const started: Part =
      head.kind === "text" ? t(`Started ${head.text.charAt(0).toLowerCase()}${head.text.slice(1)}`) : head;
    return { parts: [...ended([started, ...now.slice(1)]), t(" It did not finish.")], failed: false, abandoned: true };
  }
  const parts = ended(say(action, "past", context));
  return action.ok ? { parts, failed: false, abandoned: false } : { parts: [...parts, t(" It did not work.")], failed: true, abandoned: false };
}

// ---- The folded line (plan/17 §5.1) -------------------------------------------

const cap1 = (text: string) => `${text.charAt(0).toUpperCase()}${text.slice(1)}`;
const counted = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** What is counted together on the folded line: a kind, a class of command, one connector's tool. */
function lineKey(action: Action): string {
  const { tool } = action;
  if (tool.kind === "command") return `command:${commandClass(action.summary)}`;
  if (tool.kind === "connector" || tool.kind === "mcp") return `${tool.kind}:${tool.server}:${tool.words}`;
  if (tool.kind === "task_status" || tool.kind === "approval_request") return `${tool.kind}:${action.summary.trim()}`;
  return tool.kind;
}

/** "read" + "3 files": the verb apart, so kinds with the same verb can share it. */
interface Phrase {
  verb: string;
  rest: Part[];
}

/** The calls of one kind, said once with their count and no names. */
function phraseOf(group: readonly Action[], context: SayContext): Phrase {
  const first = group[0]!;
  const n = group.length;
  const times = (text: string) => (n > 1 ? `${text} ${n} times` : text);
  const unique = new Set(group.map((a) => a.summary.trim())).size;
  const files = () => {
    const names = new Set(group.flatMap((a) => fileNames(a, context)));
    return Math.max(1, names.size + group.filter((a) => !a.summary.trim()).length);
  };
  const page = (verb: string): Phrase =>
    unique === 1 && first.summary.trim()
      ? { verb, rest: [t("the memory page "), pageOf(first, context)] }
      : { verb, rest: [t(counted(unique, "memory page", "memory pages"))] };
  switch (first.tool.kind) {
    case "read_file":
      return { verb: "read", rest: [t(counted(files(), "file", "files"))] };
    case "change_file":
      return { verb: "changed", rest: [t(counted(files(), "file", "files"))] };
    case "search_code":
      return { verb: "searched", rest: [t(times("the code"))] };
    case "command": {
      const kind = commandClass(first.summary);
      if (kind === "tests") return { verb: "ran", rest: [t(times("the tests"))] };
      if (kind === "build") return { verb: "built", rest: [t(times("the project"))] };
      return { verb: "ran", rest: [t(counted(n, "command", "commands"))] };
    }
    case "web_fetch":
      return { verb: "read", rest: [t(counted(unique, "web page", "web pages"))] };
    case "web_search":
      return { verb: "searched", rest: [t(times("the web"))] };
    case "subagent":
      return { verb: "started", rest: [t(counted(n, "helper", "helpers"))] };
    case "memory_read":
      return page("read");
    case "memory_write":
      return page("wrote");
    case "memory_search":
      return { verb: "searched", rest: [t(times("the memory"))] };
    case "task_create":
      return { verb: "created", rest: [t(counted(n, "task", "tasks"))] };
    default: {
      // The call's own sentence, its first word being the verb: "asked" + "GitHub to list pull requests".
      const parts = say(first, "past", context);
      const head = parts[0]?.kind === "text" ? parts[0].text : "";
      const cut = head.indexOf(" ");
      return {
        verb: (cut > 0 ? head.slice(0, cut) : head).toLowerCase(),
        rest: [...(cut > 0 ? [t(head.slice(cut + 1))] : []), ...parts.slice(1), ...(n > 1 ? [t(` ${n} times`)] : [])],
      };
    }
  }
}

/**
 * What a run of calls did, as one sentence: each kind once with its count, in the order they first
 * happened, with no names. Kinds next to each other with the same verb share it ("ran the tests
 * and 1 command"); three parts or more are said with commas.
 */
function foldedLine(group: readonly Action[], context: SayContext): Part[] {
  const kinds = new Map<string, Action[]>();
  for (const action of group) {
    const key = lineKey(action);
    const have = kinds.get(key);
    if (have) have.push(action);
    else kinds.set(key, [action]);
  }
  const clusters: Phrase[][] = [];
  for (const calls of kinds.values()) {
    const phrase = phraseOf(calls, context);
    const last = clusters[clusters.length - 1];
    if (last && last[0]!.verb === phrase.verb) last.push(phrase);
    else clusters.push([phrase]);
  }
  const commas = clusters.length > 2 || (clusters.length === 2 && clusters.some((c) => c.length > 1));
  const out: Part[] = [];
  clusters.forEach((cluster, i) => {
    if (i > 0) out.push(t(i < clusters.length - 1 ? ", " : commas ? ", and " : " and "));
    out.push(t(`${i === 0 ? cap1(cluster[0]!.verb) : cluster[0]!.verb} `));
    cluster.forEach((phrase, j) => {
      if (j > 0) out.push(t(j < cluster.length - 1 ? ", " : " and "));
      out.push(...phrase.rest);
    });
  });
  return ended(out);
}

// ---- Events into rows --------------------------------------------------------

/** Pi sends its words in small pieces and a script sends one line at a time: each run of them is one message. */
const MERGES_TEXT: Partial<Record<AdapterKind, string>> = {
  pi: "",
  antigravity: "",
  process: "\n",
};

type Item =
  | { type: "text"; seq: number; at: number; text: string; open: boolean; /** A call came after it. */ acted?: boolean }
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
        if (last?.type === "text") {
          last.open = false;
          // Also for a tool the words leave out: the agent did something after saying this.
          last.acted = true;
        }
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

/**
 * A run's log as passages: each thing the agent said, and under it what it did until it spoke
 * again. Calls that went well fold into one line; a call that failed or never finished is its own
 * line, in order. The call going on now is the live step, not a line.
 */
function passagesOf(
  items: readonly Item[],
  context: SayContext,
  live: boolean,
  prefix: string,
): { before: Did[]; passages: Passage[] } {
  const before: Did[] = [];
  const passages: Passage[] = [];
  let did = before;
  let fold: Action[] = [];
  const key = (seq: number) => `${prefix}${seq}`;
  const close = () => {
    const first = fold[0];
    if (!first) return;
    did.push(
      fold.length === 1
        ? { key: key(first.seq), tone: "plain", parts: ended(say(first, "past", context)), steps: [] }
        : {
            key: key(first.seq),
            tone: "plain",
            parts: foldedLine(fold, context),
            steps: fold.map((a) => ({ key: key(a.seq), at: a.at, tone: "plain", parts: ended(say(a, "past", context)) })),
          },
    );
    fold = [];
  };
  items.forEach((item, index) => {
    if (item.type === "end") return;
    if (item.type === "text") {
      const step = messageStep(item, key(item.seq));
      if (!step) return;
      close();
      const passage: Passage = {
        key: step.key,
        at: item.at,
        tone: "said",
        parts: step.parts,
        ...(step.full ? { full: step.full } : {}),
        did: [],
      };
      passages.push(passage);
      did = passage.did;
      return;
    }
    const { action } = item;
    if (live && action.ok === null && index === items.length - 1) return;
    if (action.ok === true) {
      fold.push(action);
      return;
    }
    close();
    const said = alone(action, context, live);
    did.push({ key: key(action.seq), tone: said.failed || said.abandoned ? "failed" : "plain", parts: said.parts, steps: [] });
  });
  close();
  return { before, passages };
}

/** A line under what the agent said: what it did, folded, or one call said whole. */
export interface Did {
  key: string;
  /** `failed`: a call that did not work or never finished. It is never inside a fold. */
  tone: "plain" | "failed";
  parts: Part[];
  /** What a folded line holds, one sentence per call with its time. Empty when the line is one call. */
  steps: Step[];
}

/**
 * `said`: someone's own words. `soft`: something that happened (started, finished). `you`: needs
 * the owner (amber). `failed`: a failure, plain text with an alert icon.
 */
export type PassageTone = "said" | "soft" | "you" | "failed";

/** One thing that was said, and under it what the agent did until it spoke again (plan/17 §5.1). */
export interface Passage {
  key: string;
  at: number;
  tone: PassageTone;
  parts: Part[];
  /** The whole text when `parts` show a shortened one. */
  full?: string;
  did: Did[];
}

export interface RunSteps {
  /** Every step in a row, calls of one kind folded: Home's one line reads its last. */
  steps: Step[];
  /** What the run did before it said anything. */
  before: Did[];
  /** What the run said, each with what it did after saying it. */
  passages: Passage[];
  /** The call going on now, said as it happens ("Running the tests"), when a run is live. */
  pending: Step | null;
  /** Files the run changed, in order, without repeats. */
  changed: string[];
  /** Memory pages the run read, without repeats. */
  pages: PageRef[];
  /** Memory pages the run wrote, without repeats. */
  written: PageRef[];
  /** How the run ended, when its log says so. */
  end: Extract<RunEvent, { type: "finished" }> | null;
  endAt: number | null;
  /** Whether the run said anything of its own (a message). */
  saidSomething: boolean;
  /** The last thing it said, whole, when it did nothing after saying it: its answer when it gave no other. */
  lastWords: string | null;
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
  const written = new Map<string, PageRef>();
  let pending: Step | null = null;
  let lastWords: string | null = null;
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
        lastWords = item.acted ? null : item.text.trim();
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
    // What the agent said last is its answer only when it did nothing after saying it.
    lastWords = null;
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
        for (const short of fileNames(a, context)) if (!changed.includes(short)) changed.push(short);
      }
      if ((a.tool.kind === "memory_read" || a.tool.kind === "memory_write") && a.summary.trim()) {
        const path = a.summary.trim();
        const into = a.tool.kind === "memory_read" ? pages : written;
        if (!into.has(path)) into.set(path, { path, title: context.pageTitle?.(path) ?? titleFromPath(path) });
      }
    }
    const only = group.length === 1 ? group[0]! : null;
    const said = only ? alone(only, context, options.live === true) : null;
    steps.push({
      key: `${prefix}${action.seq}`,
      at: action.at,
      tone: said?.failed ? "failed" : "plain",
      parts: said ? said.parts : ended(sayFolded(group, context)),
    });
  }
  const { before, passages } = passagesOf(items, context, options.live === true, prefix);
  return {
    steps,
    before,
    passages,
    pending,
    changed,
    pages: [...pages.values()],
    written: [...written.values()],
    end,
    endAt,
    saidSomething,
    lastWords,
  };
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
  /** Effective adapter that actually executed this run (for tool-call parsing). */
  adapter: AdapterKind | null;
  /** Agent's configured primary adapter (used for fallback sentences when different). */
  primaryAdapter?: AdapterKind | null;
  /** Undefined while the log is loading. */
  entries: readonly RunLogEntry[] | undefined;
}

export interface WhatHappenedInput {
  /** The status says whether the newest round waits for the owner (in review); `created_by` who asked first. */
  task: Pick<Task, "title" | "description" | "created_at"> & {
    status?: Task["status"];
    created_by?: Task["created_by"];
  };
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
  /** The history in rounds, oldest first (plan/24 §4). */
  rounds: Round[];
  /** The one thing that matters now, from the newest run. `null` when there is nothing to lead with. */
  lead: Lead | null;
  changedFiles: string[];
  pagesRead: PageRef[];
  pagesWritten: PageRef[];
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

/** The engine's note on a task when a run fails or times out: the run's ending and the lead say all of it. */
const RUN_ENDED_NOTE = /^Run (failed|timed out): /;

/** How long something took, in a few letters: "40 s", "5 min", "1 h 5 min". */
export function spanWords(from: number, to: number): string {
  const seconds = Math.max(1, Math.round((to - from) / 1000));
  if (seconds < 60) return `${seconds} s`;
  const m = Math.floor(seconds / 60);
  if (m < 60) return `${m} min`;
  return m % 60 === 0 ? `${m / 60} h` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

/** The runner's "exited with code 1: <the last lines of its output>". */
const FROM_OUTPUT = /^(exited with code -?\d+|killed by a signal|the agent exited before it finished): ([\s\S]+)$/;

export interface ErrorWords {
  /** What to say on the line: "Exited with code 1." zerohead's own sentences are said whole. */
  sentence: string;
  /** The program's own last lines, when the error carries them: shown apart, in the code font. */
  lines: string[];
  /** One line for a row: the output's first line, else the sentence. */
  first: string;
}

/** A failed run's error, split into what is said and what the program printed. */
export function errorWords(error: string | null | undefined): ErrorWords {
  const clean = error?.trim() ?? "";
  if (!clean) return { sentence: "", lines: [], first: "" };
  const fromOutput = FROM_OUTPUT.exec(clean);
  if (!fromOutput) {
    const sentence = cap1(asSentence(clean.replace(/\s+/g, " ").trim()));
    return { sentence, lines: [], first: sentence };
  }
  const sentence = `${cap1(fromOutput[1]!)}.`;
  const lines = fromOutput[2]!
    .split(/\r?\n/)
    .map((line) => line.trimEnd())
    .filter((line) => line.trim());
  return { sentence, lines, first: lines[0]?.trim() ?? sentence };
}

/** How a run ended: what its log says, else its record. `null` while it has not ended. */
export function runOutcome(run: Run, end?: RunSteps["end"]): "succeeded" | "failed" | "cancelled" | "timed_out" | null {
  if (end) return end.outcome;
  return run.status === "succeeded" || run.status === "failed" || run.status === "cancelled" || run.status === "timed_out"
    ? run.status
    : null;
}

function timedOutWords(error: string | null): string {
  const seconds = /timed out after (\d+) s/.exec(error ?? "")?.[1];
  return seconds ? ` after ${minutes(Number(seconds))}` : "";
}

function approvalTitle(approval: Pick<Approval, "title">): string {
  return shorten(approval.title.replace(/[.!?…]+$/, "").trim(), 100);
}

/** When a run ended: the record's own time, as its length is counted from the record. */
function endedAt(input: RunInput, run: RunSteps): number {
  return input.run.finished_at ?? run.endAt ?? input.run.updated_at;
}

/** How long a run took, once it has ended. */
function runSpan(input: RunInput, run: RunSteps): string {
  return spanWords(input.run.started_at ?? input.run.created_at, endedAt(input, run));
}

/**
 * How a run ended, as the last passage of its story: "Finished after 5 min. Cost $0.3812." A
 * failure says only the cause's own sentence; the lead has the rest.
 */
function endPassage(input: RunInput, run: RunSteps): Passage | null {
  const { run: r } = input;
  const outcome = runOutcome(r, run.end);
  if (!outcome) return null;
  const error = run.end?.error ?? r.error ?? null;
  const span = runSpan(input, run);
  const cost = r.cost_e7 != null ? ` Cost ${formatMoneyE7(r.cost_e7)}.` : "";
  const passage = (tone: PassageTone, text: string): Passage => {
    const shown = shorten(text, 220);
    return {
      key: `${r.id}:end`,
      at: endedAt(input, run),
      tone,
      parts: [t(shown)],
      ...(shown !== text ? { full: text } : {}),
      did: [],
    };
  };
  switch (outcome) {
    case "succeeded":
      return passage("soft", `Finished after ${span}.${cost}`);
    case "failed":
      return passage("failed", `Failed after ${span}. ${errorWords(error).sentence}`.trim());
    case "cancelled":
      return passage("soft", `Stopped before it finished.${cost}`);
    default:
      return passage("failed", `Timed out${timedOutWords(error)}.`);
  }
}

// ---- The lead: the one thing that matters now (plan/17 §5.1, §5.5) -----------------

export type Lead =
  /** The run is going: what it is doing now. */
  | { kind: "live"; step: Step }
  /** The run finished: what the agent answered, in full. */
  | { kind: "answer"; text: string }
  /** The run failed or timed out: why, the program's own lines, and that nothing retries it. */
  | { kind: "failed"; text: string; error: string[]; note: string }
  /** The run ended by asking the owner. The task draws the request itself; the run says this. */
  | { kind: "asked"; text: string }
  | { kind: "plain"; text: string };

/**
 * The lead of one run, for the task (its newest run) and for the run's own page. `asked` is the
 * request that still waits for the owner, when there is one. On the run's page the facts above
 * say how long it took, so the failure does not say it again.
 */
export function runLead(
  input: RunInput,
  run: RunSteps,
  options: { asked?: Approval | null; page: "task" | "run" },
): Lead | null {
  const { run: r } = input;
  if (options.asked) {
    return { kind: "asked", text: `It ended by asking you to approve: ${approvalTitle(options.asked)}.` };
  }
  if (r.status === "queued") return { kind: "plain", text: `${input.agentName} is waiting to start.` };
  if (r.status === "running") {
    return {
      kind: "live",
      step: run.pending ?? { key: `${r.id}:working`, at: null, tone: "live", parts: [t("Working.")] },
    };
  }
  const outcome = runOutcome(r, run.end);
  const error = run.end?.error ?? r.error ?? null;
  switch (outcome) {
    case "succeeded": {
      const answer = (run.end?.result_text ?? r.result_text)?.trim() || run.lastWords;
      return answer ? { kind: "answer", text: answer } : null;
    }
    case "failed": {
      const words = errorWords(error);
      const after = options.page === "task" ? ` after ${runSpan(input, run)}` : "";
      return {
        kind: "failed",
        text: `The run failed${after}. ${words.sentence}`.trim(),
        error: words.lines,
        note: NOT_RETRIED,
      };
    }
    case "timed_out":
      return { kind: "failed", text: `The run timed out${timedOutWords(error)}.`, error: [], note: NOT_RETRIED };
    case "cancelled":
      return { kind: "plain", text: "The run was stopped before it finished." };
    default:
      return null;
  }
}

/**
 * One run's story, oldest first: that it started (with what it did before its first word), what
 * it said with what it did, and how it ended. The task's page and the run's own page both tell
 * it. The live step is not in it: that is the lead.
 */
export function runStory(
  input: RunInput,
  run: RunSteps,
  options: { answerIsLead?: boolean; asking?: boolean } = {},
): Passage[] {
  const { run: r } = input;
  const primary = input.primaryAdapter ?? input.adapter;
  const fallbackSentence = formatFallbackRunSentence(r, primary);
  const overrideSentence = formatTaskOverrideRunSentence(r, primary);
  const story: Passage[] = [
    {
      key: `${r.id}:start`,
      at: r.started_at ?? r.created_at,
      tone: "soft",
      parts: [strong(input.agentName), t(" started working.")],
      did: run.before,
    },
    ...(fallbackSentence
      ? [
          {
            key: `${r.id}:fallback`,
            at: r.started_at ?? r.created_at,
            tone: "soft" as const,
            parts: [t(fallbackSentence)],
            did: [],
          },
        ]
      : []),
    ...(overrideSentence
      ? [
          {
            key: `${r.id}:override`,
            at: r.started_at ?? r.created_at,
            tone: "soft" as const,
            parts: [t(overrideSentence)],
            did: [],
          },
        ]
      : []),
    ...run.passages,
  ];
  const live = r.status === "running" || r.status === "queued";
  const answer = live ? null : (run.end?.result_text ?? r.result_text)?.trim() || null;
  const same = (a: string, b: string) => a.replace(/\s+/g, " ").trim() === b.replace(/\s+/g, " ").trim();
  if (options.answerIsLead) {
    // The message that is the answer is not said a second time.
    const last = story[story.length - 1]!;
    const lead = answer ?? run.lastWords;
    if (story.length > 1 && last.did.length === 0 && lead && same(last.full ?? partsText(last.parts), lead)) story.pop();
  } else if (answer && !run.saidSomething) {
    // A run that sent no message of its own still has its answer, said once.
    const at = endedAt(input, run);
    const message = messageStep({ type: "text", seq: -1, at, text: answer, open: false }, `${r.id}:answer`);
    if (message) {
      story.push({ key: message.key, at, tone: "said", parts: message.parts, ...(message.full ? { full: message.full } : {}), did: [] });
    }
  }
  const end = live || options.asking ? null : endPassage(input, run);
  if (end) story.push(end);
  return story;
}

// ---- Rounds: the owner asks, the agent works, it answers (plan/24 §4) ---------------

/**
 * `running`: its newest run goes. `starting`: its newest run waits to start. `waiting`: a request of its runs waits for
 * the owner, or it is the newest round of a task in review. `quiet`: nothing ran in it.
 */
export type RoundState = "running" | "starting" | "waiting" | "finished" | "failed" | "quiet";

/** One run of a round, with what its log says. */
export interface RoundRun {
  input: RunInput;
  steps: RunSteps;
}

export interface Round {
  key: string;
  /** 1 is the oldest. */
  number: number;
  /** When it opened. */
  at: number;
  /** "You" when the owner's words opened it, an agent's name for a task an agent made; `null` when zerohead or an approval's answer did. */
  asker: string | null;
  /** What opened it, whole: the owner's words, the description, or what was decided. */
  request: string;
  /** Its runs, oldest first. */
  runs: RoundRun[];
  /** Its newest answer: its newest agent comment, else its last run's final message. */
  output: { text: string; by: string; at: number } | null;
  /** zerohead's own notes in it ("Moved to review."). */
  notes: { key: string; at: number; text: string }[];
  /** What its runs did and said, for its fold, oldest first. The answer is not in it. */
  story: Passage[];
  /** The priced spend of its runs that ended; `null` when none had a price. */
  cost_e7: number | null;
  /** A run of it ended without a price: the cost is never said as $0. */
  unpriced: boolean;
  /** How long its runs took, added up, in milliseconds (a run going counts until `now`). */
  duration: number;
  state: RoundState;
}

/** The agents of a round's runs, by name, each once. */
export function roundAgents(round: Pick<Round, "runs">): string {
  return [...new Set(round.runs.map((r) => r.input.agentName))].join(", ");
}

/** A round's cost in words: "$1.96", "$1.96+" (some usage has no price), "cost unknown", or nothing. */
export function roundCost(round: Pick<Round, "cost_e7" | "unpriced">): string | null {
  if (round.cost_e7 === null) return round.unpriced ? "cost unknown" : null;
  return `${formatMoneyE7(round.cost_e7)}${round.unpriced ? "+" : ""}`;
}

/** The line under a round in the map: "CEO · 2 min · $1.96", "CEO · working", "No run". */
export function roundWords(round: Round): string {
  if (round.runs.length === 0) return "No run";
  const who = roundAgents(round);
  if (round.state === "running") return `${who} · working`;
  if (round.state === "starting") return `${who} · starting`;
  return [who, round.duration > 0 ? spanWords(0, round.duration) : null, roundCost(round)].filter(Boolean).join(" · ");
}

/** Each run with what its log says, oldest first. The comments and requests are said from their own records. */
function describeAll(input: WhatHappenedInput): RoundRun[] {
  return [...input.runs]
    .sort((a, b) => a.run.created_at - b.run.created_at)
    .map((run) => ({
      input: run,
      steps: describeRun(
        run.entries,
        { ...input.context, adapter: run.run.effective_adapter ?? run.adapter },
        {
          live: run.run.status === "running" || run.run.status === "queued",
          keyPrefix: `${run.run.id}:`,
          leaveOut: ["task_comment", "approval_request"],
        },
      ),
    }));
}

const going = (run: Run) => run.status === "running" || run.status === "queued";

/** A run's final message: its answer, else the last thing it said when it did nothing after. */
function finalMessage(run: RoundRun): string | null {
  return (run.steps.end?.result_text ?? run.input.run.result_text)?.trim() || run.steps.lastWords || null;
}

function group(input: WhatHappenedInput, described: RoundRun[]): Round[] {
  type Opener = { at: number; asker: string | null; request: string };
  // The first round is asked by whoever made the task: the owner, an agent, or zerohead (a routine, a trigger).
  const by = input.task.created_by ?? "user";
  const openers: Opener[] = [
    {
      at: input.task.created_at,
      asker: by === "user" ? "You" : by === "system" ? null : input.nameOf(by),
      request: input.task.description.trim() || input.task.title.trim(),
    },
  ];
  const comments = [...input.comments].sort((a, b) => a.created_at - b.created_at);
  for (const c of comments) {
    if (c.author === "user" && c.body.trim()) openers.push({ at: c.created_at, asker: "You", request: c.body.trim() });
  }
  for (const a of input.approvals) {
    if (a.status === "pending" || a.decided_at === null) continue;
    const how = a.status === "approved" ? "approved" : a.status === "rejected" ? "declined" : "decided";
    openers.push({ at: a.decided_at, asker: null, request: `You ${how}: ${approvalTitle(a)}` });
  }
  // What opened a round comes before the runs it caused, at the same moment too.
  const timeline: ({ at: number; opener: Opener } | { at: number; run: RoundRun })[] = [
    ...openers.map((opener) => ({ at: opener.at, opener })),
    ...described.map((run) => ({ at: run.input.run.created_at, run })),
  ];
  timeline.sort((a, b) => a.at - b.at || ("opener" in a ? 0 : 1) - ("opener" in b ? 0 : 1));

  type Building = Omit<Round, "output" | "story" | "cost_e7" | "unpriced" | "duration" | "state"> & {
    comments: TaskComment[];
  };
  const built: Building[] = [];
  const roundOfRun = new Map<string, Building>();
  for (const item of timeline) {
    const current = built[built.length - 1];
    if ("opener" in item) {
      // The owner's words written in a row before any run are one round.
      if (current && current.runs.length === 0) {
        current.request = `${current.request}\n\n${item.opener.request}`;
        continue;
      }
      built.push({
        key: `round-${built.length + 1}`,
        number: built.length + 1,
        at: item.opener.at,
        asker: item.opener.asker,
        request: item.opener.request,
        runs: [],
        notes: [],
        comments: [],
      });
    } else {
      current!.runs.push(item.run);
      roundOfRun.set(item.run.input.run.id, current!);
    }
  }
  /** The round open at a time: the newest that opened at or before it. */
  const roundAt = (at: number) => [...built].reverse().find((r) => r.at <= at) ?? built[0]!;
  for (const c of comments) {
    if (c.author === "user") continue;
    if (c.author === "system") {
      if (RUN_ENDED_NOTE.test(c.body) || !c.body.trim()) continue;
      roundAt(c.created_at).notes.push({ key: `note:${c.id}`, at: c.created_at, text: c.body.trim() });
      continue;
    }
    // An agent's comment is with the run that was going when it wrote it, else with the round of its time.
    const writer = [...described]
      .reverse()
      .find((r) => {
        // A queued run has not started, so it wrote nothing yet.
        const from = r.input.run.started_at;
        return from != null && from <= c.created_at && c.created_at <= (r.input.run.finished_at ?? Infinity);
      });
    (writer ? roundOfRun.get(writer.input.run.id)! : roundAt(c.created_at)).comments.push(c);
  }

  return built.map(({ comments: own, ...round }, index) => {
    const ids = new Set(round.runs.map((r) => r.input.run.id));
    const asking = input.approvals.filter((a) => a.status === "pending" && ids.has(a.run_id));
    const lastComment = own[own.length - 1];
    let output: Round["output"] = null;
    let answeredBy: RoundRun | null = null;
    if (lastComment) {
      output = { text: lastComment.body.trim(), by: input.nameOf(lastComment.author), at: lastComment.created_at };
    } else {
      for (const run of [...round.runs].reverse()) {
        if (going(run.input.run)) continue;
        const text = finalMessage(run);
        if (!text) continue;
        output = { text, by: run.input.agentName, at: run.input.run.finished_at ?? run.steps.endAt ?? run.input.run.updated_at };
        answeredBy = run;
        break;
      }
    }

    const story: { passage: Passage; order: number }[] = [];
    const tell = (passage: Passage) => story.push({ passage, order: story.length });
    const lastWord = new Map<string, number>();
    for (const run of round.runs) {
      if (run.input.run.status === "queued") continue;
      const told = runStory(run.input, run.steps, {
        answerIsLead: run === answeredBy,
        asking: asking.some((a) => a.run_id === run.input.run.id),
      });
      lastWord.set(run.input.run.id, Math.max(...told.map((p) => p.at)));
      for (const passage of told) tell(passage);
    }
    for (const c of own) {
      if (c === lastComment) continue;
      const message = messageStep({ type: "text", seq: -1, at: c.created_at, text: c.body, open: false }, `comment:${c.id}`);
      if (!message) continue;
      tell({
        key: message.key,
        at: c.created_at,
        tone: "said",
        parts: [strong(input.nameOf(c.author)), t(" commented: "), ...message.parts],
        ...(message.full ? { full: message.full } : {}),
        did: [],
      });
    }
    for (const a of input.approvals) {
      if (!ids.has(a.run_id)) continue;
      const waits = a.status === "pending";
      tell({
        key: `approval:${a.id}`,
        // The request that waits is the last word of the run that asked it.
        at: waits ? Math.max(a.created_at, lastWord.get(a.run_id) ?? 0) : a.created_at,
        tone: waits ? "you" : "soft",
        parts: [t(`Asked you to approve: ${approvalTitle(a)}.${waits ? " Waiting for you." : ""}`)],
        did: [],
      });
    }
    story.sort((a, b) => a.passage.at - b.passage.at || a.order - b.order);

    let cost: number | null = null;
    let unpriced = false;
    let duration = 0;
    for (const { input: r } of round.runs) {
      const { run } = r;
      if (run.status !== "queued") {
        const from = run.started_at ?? run.created_at;
        duration += Math.max(0, (run.finished_at ?? (going(run) ? input.now : run.updated_at)) - from);
      }
      if (going(run)) continue;
      if (run.cost_e7 === null) unpriced = true;
      else cost = (cost ?? 0) + run.cost_e7;
    }

    const last = round.runs[round.runs.length - 1]?.input.run;
    let state: RoundState = "finished";
    if (!last) state = "quiet";
    else if (last.status === "queued") state = "starting";
    else if (last.status === "running") state = "running";
    else if (asking.length > 0) state = "waiting";
    else if (last.status === "failed" || last.status === "timed_out") state = "failed";
    else if (index === built.length - 1 && input.task.status === "in_review") state = "waiting";

    return { ...round, output, story: story.map((s) => s.passage), cost_e7: cost, unpriced, duration, state };
  });
}

/** A task's history as rounds, oldest first (plan/24 §4). Pure. */
export function rounds(input: WhatHappenedInput): Round[] {
  return group(input, describeAll(input));
}

/**
 * A task's history: its rounds, and with them the lead (the one thing that matters now, from the
 * newest run) and what its runs changed, read and wrote.
 */
export function whatHappened(input: WhatHappenedInput): WhatHappened {
  const described = describeAll(input);
  const changed: string[] = [];
  const pages = new Map<string, PageRef>();
  const written = new Map<string, PageRef>();
  for (const { steps } of described) {
    for (const file of steps.changed) if (!changed.includes(file)) changed.push(file);
    for (const page of steps.pages) if (!pages.has(page.path)) pages.set(page.path, page);
    for (const page of steps.written) if (!written.has(page.path)) written.set(page.path, page);
  }
  /** The request that still waits for the owner: the newest one. */
  const waiting = input.approvals
    .filter((a) => a.status === "pending")
    .reduce<Approval | null>((newest, a) => (!newest || a.created_at > newest.created_at ? a : newest), null);
  const newest = described[described.length - 1];
  return {
    rounds: group(input, described),
    lead: newest ? runLead(newest.input, newest.steps, { asked: waiting, page: "task" }) : null,
    changedFiles: changed,
    pagesRead: [...pages.values()],
    pagesWritten: [...written.values()],
  };
}

// ---- What the agent needs from you (plan/24 §3) --------------------------------------

/** A heading that names the asks: "What I need from you", "Your asks", "To do", "Question". */
const ASKS_HEADING = /\b(needs? from you|asks?|to do|questions?)\b/i;
const LIST_ITEM = /^\s{0,3}(?:[-*+]|\d{1,3}[.)])\s+(.*)$/;

/**
 * A line's words when it is a heading: a markdown heading, a line that is all bold, or a bold
 * label that starts a line ("**Question:** how do you want me to reach it?"), whose words after
 * the label are the question.
 */
function headingText(line: string): { heading: string; question: string | null } | null {
  const hash = /^\s{0,3}#{1,6}\s+(.+?)\s*#*\s*$/.exec(line);
  if (hash) return { heading: hash[1]!, question: null };
  const bold = /^\s{0,3}(\*\*|__)(.+?)\1\s*:?\s*$/.exec(line);
  if (bold) return { heading: bold[2]!, question: null };
  const label = /^\s{0,3}(\*\*|__)([^*_]+?):?\1:?\s+(\S.*)$/.exec(line);
  return label ? { heading: label[2]!, question: label[3]!.trim() } : null;
}

/**
 * The asks of an answer: the list right under a heading that names them. `rest` is the answer
 * without that heading and list; `question` the words after a bold label such as "**Question:**".
 * `null` when there is no such heading or no list under it.
 */
export function needsFromYou(text: string): { asks: string[]; rest: string; question: string | null } | null {
  const lines = text.split(/\r?\n/);
  for (let i = 0; i < lines.length; i += 1) {
    const found = headingText(lines[i]!);
    if (found === null || !ASKS_HEADING.test(found.heading)) continue;
    let j = i + 1;
    while (j < lines.length && !lines[j]!.trim()) j += 1;
    const asks: string[] = [];
    while (j < lines.length) {
      const line = lines[j]!;
      const item = LIST_ITEM.exec(line);
      if (item) {
        asks.push(item[1]!.trim());
        j += 1;
      } else if (asks.length > 0 && /^\s{2,}\S/.test(line)) {
        asks[asks.length - 1] += `\n${line.trim()}`;
        j += 1;
      } else if (asks.length > 0 && !line.trim()) {
        // A blank line between two items keeps the list going.
        let k = j;
        while (k < lines.length && !lines[k]!.trim()) k += 1;
        if (k < lines.length && LIST_ITEM.test(lines[k]!)) j = k;
        else break;
      } else break;
    }
    if (asks.length === 0) continue;
    const rest = [...lines.slice(0, i), ...lines.slice(j)].join("\n").replace(/\n{3,}/g, "\n\n").trim();
    return { asks, rest, question: found.question };
  }
  return null;
}

// ---- The raw view (plan/17 §5.5) -------------------------------------------------

export interface RawLine {
  key: string;
  at: number;
  /** `call`: a tool call with its result. `says`: the agent's own words. `end`: how the run ended. */
  kind: "call" | "says" | "stderr" | "end";
  /** The tool's own name (zerohead's without its prefix), "stderr" or "finished"; empty for words. */
  name: string;
  /** The call's one line (a file from the project's folder), the words, the line of stderr, or the ending. */
  text: string;
  /** `going`: no answer yet, in a run that is live. `unanswered`: the run ended without one. */
  outcome?: "ok" | "failed" | "going" | "unanswered";
  /** Milliseconds from the call to its result. */
  took?: number;
  /** What the result said, when it says more than that it worked. */
  result?: string;
}

/** What only a person looking for a fault needs: kept apart from the lines. */
export interface RunTech {
  pid: number | null;
  session: string | null;
  /** Each usage window as the run last said it. */
  windows: { label: string; used_pct: number; resets_at: number | null }[];
}

/**
 * Every event of a run for the raw view, a call and its result on one line. Unlike the words,
 * this keeps every tool, a result with no call, stderr and the ending; the process, the session
 * and the usage windows are `tech`, and the token counts are the run's own facts.
 */
export function rawLines(
  entries: readonly RunLogEntry[] | undefined,
  context: SayContext = {},
  options: { live?: boolean } = {},
): { lines: RawLine[]; tech: RunTech } {
  const lines: RawLine[] = [];
  const waiting: RawLine[] = [];
  const windows = new Map<string, RunTech["windows"][number]>();
  const tech: RunTech = { pid: null, session: null, windows: [] };
  const merge = context.adapter ? MERGES_TEXT[context.adapter] : undefined;
  /** The last line while it is words that may still get another piece. */
  let open: RawLine | null = null;
  const nameOf = (raw: string) => raw.replace(/^mcp__zerohead__/, "");
  const said = (summary: string) => (summary.trim() && !/^ok$/i.test(summary.trim()) ? { result: summary.trim() } : {});
  for (const entry of entries ?? []) {
    const { event } = entry;
    const key = String(entry.seq);
    if (event.type !== "text") open = null;
    switch (event.type) {
      case "started":
        tech.pid = event.pid;
        break;
      case "session":
        tech.session = event.id;
        break;
      case "usage_window":
        windows.set(event.label, { label: event.label, used_pct: event.used_pct, resets_at: event.resets_at });
        break;
      case "usage":
        break;
      case "text":
        if (open && merge !== undefined) {
          open.text += merge + event.text;
        } else {
          open = { key, at: entry.at, kind: "says", name: "", text: event.text };
          lines.push(open);
        }
        break;
      case "tool_call": {
        const kind = classify(event.name, context)?.kind;
        const file = kind === "read_file" || kind === "change_file";
        const summary = event.summary.trim() === "{}" ? "" : event.summary.trim();
        const line: RawLine = {
          key,
          at: entry.at,
          kind: "call",
          name: nameOf(event.name),
          // A call with no arguments is summarised as "{}": that says nothing.
          // Each file from the project's folder: one call can name several (see `fileNames`).
          text: file && summary ? fileNames({ raw: event.name, summary }, context).join(", ") : summary,
          outcome: options.live ? "going" : "unanswered",
        };
        waiting.push(line);
        lines.push(line);
        break;
      }
      case "tool_result": {
        const name = nameOf(event.name);
        const at = waiting.findIndex((line) => line.name === name || event.name === "");
        const outcome = event.ok ? "ok" : "failed";
        if (at >= 0) {
          const line = waiting.splice(at, 1)[0]!;
          Object.assign(line, { outcome, took: entry.at - line.at, ...said(event.summary) });
        } else {
          // A result with no call before it (Codex's file changes).
          lines.push({ key, at: entry.at, kind: "call", name, text: "", outcome, ...said(event.summary) });
        }
        break;
      }
      case "stderr":
        lines.push({ key, at: entry.at, kind: "stderr", name: "stderr", text: event.line });
        break;
      case "finished":
        lines.push({
          key,
          at: entry.at,
          kind: "end",
          name: "finished",
          text: `${event.outcome.replace(/_/g, " ")}${event.exit_code != null ? `, exit ${event.exit_code}` : ""}`,
        });
        break;
    }
  }
  tech.windows = [...windows.values()];
  return { lines, tech };
}
