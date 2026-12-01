import { describe, expect, it } from "vitest";
import type { Approval, Run, RunEvent, RunLogEntry, TaskComment } from "../api/types";
import claudeText from "./fixtures/events/claude-text.json";
import claudeTool from "./fixtures/events/claude-tool.json";
import codexTool from "./fixtures/events/codex-tool.json";
import cursorDocs from "./fixtures/events/cursor-docs.json";
import cursorMcp from "./fixtures/events/cursor-mcp.json";
import cursorUnknown from "./fixtures/events/cursor-unknown.json";
import piPieces from "./fixtures/events/pi-pieces.json";
import piTool from "./fixtures/events/pi-tool.json";
import {
  describeRun,
  latestStep,
  shortPath,
  stepText,
  whatHappened,
  type SayContext,
  type Step,
} from "./whatHappened";

// The fixture files are what the parsers in `crates/runner` say of the captured (or documented)
// CLI output; a Rust test keeps them in step. The tests below say them in words.

const BASE = Date.UTC(2026, 10, 30, 9, 0, 0);
const MIN = 60_000;

function log(events: readonly unknown[], start = BASE): RunLogEntry[] {
  return (events as RunEvent[]).map((event, i) => ({ seq: i + 1, at: start + i * MIN, event }));
}

const call = (name: string, summary = ""): RunEvent => ({ type: "tool_call", name, summary });
const result = (name: string, ok = true, summary = ""): RunEvent => ({
  type: "tool_result",
  name,
  ok,
  summary,
});
const text = (value: string): RunEvent => ({ type: "text", text: value });
const finished = (
  outcome: "succeeded" | "failed" | "cancelled" | "timed_out",
  extra: Partial<Extract<RunEvent, { type: "finished" }>> = {},
): RunEvent => ({
  type: "finished",
  outcome,
  exit_code: 0,
  result_text: null,
  error: null,
  ...extra,
});

/** Every call gets its (successful) result right after it, unless the log already has one there. */
function answered(events: readonly unknown[]): unknown[] {
  const out: unknown[] = [];
  (events as RunEvent[]).forEach((event, i) => {
    out.push(event);
    const next = (events as RunEvent[])[i + 1];
    if (event.type === "tool_call" && !(next?.type === "tool_result" && next.name === event.name)) {
      out.push(result(event.name));
    }
  });
  return out;
}

function said(events: readonly unknown[], context: SayContext = {}, live = false, raw = false): string[] {
  return describeRun(log(raw ? events : answered(events)), context, { live }).steps.map(stepText);
}

describe("one fixture per adapter, said in words", () => {
  it("Claude Code: a command, then its message", () => {
    expect(said(claudeTool as unknown[], {}, false, true)).toEqual(["Ran echo hi.", "done"]);
    expect(said(claudeText as unknown[], {}, false, true)).toEqual(["ok"]);
  });

  it("Codex: its shell wrapper is not said", () => {
    // `/usr/bin/zsh -lc 'echo hi'` is what Codex runs; the owner reads "echo hi".
    expect(said(codexTool as unknown[], {}, false, true)).toEqual(["Ran echo hi.", "done"]);
  });

  it("Cursor: a documented run reads a file, then writes one", () => {
    expect(said(cursorDocs as unknown[], {}, false, true)).toEqual([
      "I'll read the README.md file",
      "Read README.md.",
      "Based on the README, I'll create a summary",
      "Changed summary.txt.",
      "Done! I've created the summary in summary.txt",
    ]);
  });

  it("Cursor: zerohead's tool, a refused command, a refused write, and a function it cannot say", () => {
    expect(said(cursorMcp as unknown[], {}, false, true)).toEqual([
      "Commented on the task.",
      "Ran rm -rf /. It did not work.",
      "Changed /etc/x. It did not work.",
    ]);
  });

  it("Cursor: lines that were kept as text because no parser knew them are not messages", () => {
    // JSON of an event nobody knows is never a message; a plain line is.
    expect(said(cursorUnknown as unknown[], {}, false, true)).toEqual(["not json at all {"]);
  });

  it("Pi: a tool call, and text that comes in pieces is one message", () => {
    expect(said(piTool as unknown[], {}, false, true)).toEqual(["Ran ls -la."]);
    expect(said(piPieces as unknown[], {}, false, true)).toEqual(["Hello"]);
    const pieces = [text("Found "), { type: "usage", input_tokens: 1, output_tokens: 1, cost_e7: null }, text("the cause"), text(" of it.")];
    expect(said(pieces, { adapter: "pi" }, false, true)).toEqual(["Found the cause of it."]);
    // Another adapter's messages are each their own.
    expect(said(pieces, { adapter: "claude_code" }, false, true)).toEqual(["Found", "the cause", "of it."]);
  });

  it("a script agent: lines of one go are one message, and a blank line is nothing", () => {
    const lines = [text("Checking the server"), text(""), text("All fine")];
    expect(said(lines, { adapter: "process" })).toEqual(["Checking the server"]);
    const step = describeRun(log(lines), { adapter: "process" }).steps[0]!;
    expect(step.full).toBe("Checking the server\n\nAll fine");
  });

  it("an HTTP agent: its answer is one message", () => {
    expect(said([text("The refund was sent."), finished("succeeded")], { adapter: "http" })).toEqual([
      "The refund was sent.",
    ]);
  });
});

describe("tools, in words", () => {
  const context: SayContext = {
    connectors: [{ slug: "github", name: "GitHub" }],
    pageTitle: (path) => (path === "knowledge/login-flow.md" ? "Login flow" : undefined),
    projectPath: "/work/site",
  };

  it("says each kind of call", () => {
    const events = [
      call("Read", "/work/site/src/auth/session.rs"),
      call("Grep", "session"),
      call("mcp__zerohead__memory_read", "knowledge/login-flow.md"),
      call("mcp__zerohead__memory_search", "refund"),
      call("mcp__zerohead__task_set_status", "in_progress"),
      call("WebFetch", "https://example.com/docs/page"),
      call("WebSearch", "rust sqlite"),
      call("Task", "Find the bug"),
      call("Bash", "cargo test -p zerohead-server"),
      call("Bash", "pnpm --dir web build"),
      call("Bash", "git status --short"),
      call("mcp__zerohead__approval_request", "Run the migration."),
      call("mcp__zerohead__x_github_list_pull_requests", "{}"),
      call("mcp__slack__post_message", "{}"),
    ];
    expect(said(events, context)).toEqual([
      "Read src/auth/session.rs.",
      "Searched the code for session.",
      "Read the memory page Login flow.",
      "Searched the memory for refund.",
      "Set the task to in progress.",
      "Read the web page example.com.",
      "Searched the web for rust sqlite.",
      "Started a helper: Find the bug.",
      "Ran the tests.",
      "Built the project.",
      "Ran git status --short.",
      "Asked you to approve: Run the migration.",
      "Asked GitHub to list pull requests.",
      "Used slack: post message.",
    ]);
  });

  it("a connector with no known name is said by its short name", () => {
    expect(said([call("mcp__zerohead__x_stripe_refund", "{}")])).toEqual(["Asked Stripe to refund."]);
  });

  it("tools that only keep the agent's books say nothing", () => {
    const books = [call("TodoWrite", "{}"), result("TodoWrite"), call("Skill", "x"), call("unheard_of", "x")];
    expect(said(books)).toEqual([]);
  });

  it("a call without its argument is still said", () => {
    expect(said([call("Read", ""), call("Edit", ""), call("Grep", ""), call("WebFetch", "")])).toEqual([
      "Read a file.",
      "Changed a file.",
      "Searched the code.",
      "Read a web page.",
    ]);
  });

  it("names a long command by its first words", () => {
    const [line] = said([call("Bash", "find . -name '*.rs' -newer Cargo.toml -print0 | xargs -0 wc -l")]);
    expect(line).toBe("Ran find . -name '*.rs' …");
  });

  it("says tests and builds only for a command that is one", () => {
    const line = (command: string) => said([call("Bash", command)])[0];
    // The words only appear inside an argument, a message or a file name.
    expect(line('git commit -m "make the logo bigger"')).toBe('Ran git commit -m "make …');
    expect(line("echo tsc is great")).toBe("Ran echo tsc is great.");
    expect(line("cat jest.config.js")).toBe("Ran cat jest.config.js.");
    expect(line("grep -rn pytest docs/")).toBe("Ran grep -rn pytest docs/.");
    // The real ones.
    expect(line("cargo test")).toBe("Ran the tests.");
    expect(line("cargo test -p zerohead-server -- --nocapture")).toBe("Ran the tests.");
    expect(line("pnpm --dir web test")).toBe("Ran the tests.");
    expect(line("cd web && pnpm test")).toBe("Ran the tests.");
    expect(line("FOO=1 pytest -k x")).toBe("Ran the tests.");
    expect(line("time cargo test | tail -5")).toBe("Ran the tests.");
    expect(line("/usr/bin/zsh -lc 'cd app && npm run test:unit'")).toBe("Ran the tests.");
    expect(line("make")).toBe("Built the project.");
    expect(line("make build")).toBe("Built the project.");
    expect(line("cargo build --release")).toBe("Built the project.");
    expect(line("pnpm --dir web build")).toBe("Built the project.");
    expect(line("cd site && npm run build")).toBe("Built the project.");
    expect(line("tsc -p .")).toBe("Built the project.");
    expect(line("tsc --noEmit")).toBe("Ran tsc --noEmit.");
    // Other make targets and tools are just commands.
    expect(line("make clean")).toBe("Ran make clean.");
    expect(line("ls tests/")).toBe("Ran ls tests/.");
  });

  it("shows no value that looks like a secret in a command", () => {
    const line = (command: string) => said([call("Bash", command)])[0]!;
    // The value is made up, and put together here so that no line of this file looks like a real
    // secret to a secret scanner.
    const value = ["made", "up", "123"].join("");
    expect(line(`export STRIPE_KEY=${value}`)).toBe("Ran export STRIPE_KEY=…");
    expect(line(`API_TOKEN=${value} ./deploy.sh`)).toBe("Ran API_TOKEN=… ./deploy.sh.");
    expect(line(`curl --token ${value} https://x.test`)).toBe("Ran curl --token … https://x.test.");
    expect(line(`curl --password=${value} https://x.test`)).toBe("Ran curl --password=… https://x.test.");
    expect(line(`tool --api-key ${value}`)).toBe("Ran tool --api-key …");
    expect(line(`mysql -u root -p ${value}`)).toBe("Ran mysql -u root -p …");
    expect(line(`curl -H "Authorization: Bearer ${value}" x`)).not.toContain(value);
    expect(line(`echo Bearer ${value} ok`)).not.toContain(value);
    for (const command of [`export STRIPE_KEY=${value}`, `curl --token ${value} https://x.test`]) {
      expect(line(command)).not.toContain(value);
    }
  });

  it("makes a path short", () => {
    expect(shortPath("/work/site/src/a.rs", "/work/site")).toBe("src/a.rs");
    expect(shortPath("/home/ada/code/site/src/a.rs")).toBe("code/site/src/a.rs".split("/").slice(-3).join("/"));
    expect(shortPath("src/a.rs")).toBe("src/a.rs");
    expect(shortPath("C:\\work\\site\\src\\a.rs", "C:\\work\\site")).toBe("src/a.rs");
  });
});

describe("folding", () => {
  it("says calls of one kind in a row once, with a count", () => {
    const events = [
      call("Read", "a.rs"),
      result("Read"),
      call("Read", "b.rs"),
      result("Read"),
      call("Read", "c.rs"),
      result("Read"),
      call("Edit", "a.rs"),
      result("Edit"),
      call("Edit", "b.rs"),
      result("Edit"),
      call("Grep", "x"),
      result("Grep"),
      call("Grep", "y"),
      result("Grep"),
      call("Glob", "*.md"),
      result("Glob"),
      call("Glob", "*.md"),
      result("Glob"),
    ];
    expect(said(events)).toEqual([
      "Read 3 files: a.rs, b.rs, c.rs.",
      "Changed 2 files: a.rs, b.rs.",
      "Searched the code for x.",
      "Searched the code for y.",
      "Searched the code for *.md 2 times.",
    ]);
  });

  it("never says different arguments as the first one repeated", () => {
    const ok = (name: string, summary: string) => [call(name, summary), result(name)];
    expect(
      said([
        ...ok("Grep", "foo"),
        ...ok("Grep", "bar"),
        ...ok("Grep", "baz"),
        ...ok("mcp__zerohead__memory_search", "refund"),
        ...ok("mcp__zerohead__memory_search", "invoice"),
        ...ok("WebSearch", "a"),
        ...ok("WebSearch", "b"),
        ...ok("mcp__zerohead__task_set_status", "in_progress"),
        ...ok("mcp__zerohead__task_set_status", "done"),
        ...ok("mcp__zerohead__approval_run", "ap-1"),
        ...ok("mcp__zerohead__approval_run", "ap-2"),
      ]),
    ).toEqual([
      "Searched the code for foo.",
      "Searched the code for bar.",
      "Searched the code for baz.",
      "Searched the memory for refund.",
      "Searched the memory for invoice.",
      "Searched the web for a.",
      "Searched the web for b.",
      "Set the task to in progress.",
      "Set the task to done.",
      "Ran the action you approved.",
      "Ran the action you approved.",
    ]);
  });

  it("lists tasks created, as it lists files, and counts the rest", () => {
    const ok = (title: string) => [call("mcp__zerohead__task_create", title), result("mcp__zerohead__task_create")];
    expect(said([...ok("Fix login"), ...ok("Write docs"), ...ok("Ship it")])).toEqual([
      "Created 3 tasks: Fix login, Write docs, Ship it.",
    ]);
    expect(said(["a", "b", "c", "d", "e"].flatMap(ok))).toEqual(["Created 5 tasks: a, b, c and 2 more."]);
  });

  it("equal calls fold with a count, other kinds in a row do not", () => {
    const ok = (name: string, summary: string) => [call(name, summary), result(name)];
    expect(said([...ok("WebFetch", "https://a.test/x"), ...ok("WebFetch", "https://a.test/x")])).toEqual([
      "Read the web page a.test 2 times.",
    ]);
    expect(said([...ok("WebFetch", "https://a.test/x"), ...ok("WebFetch", "https://b.test/y")])).toEqual([
      "Read the web page a.test.",
      "Read the web page b.test.",
    ]);
  });

  it("names no more than three files", () => {
    const events = ["a", "b", "c", "d"].flatMap((name) => [call("Edit", `${name}.rs`), result("Edit")]);
    expect(said(events)).toEqual(["Changed 4 files: a.rs, b.rs, c.rs and 1 more."]);
  });

  it("does not fold what a message or another kind comes between", () => {
    const events = [call("Read", "a.rs"), text("Now b."), call("Read", "b.rs"), call("Bash", "ls"), call("Read", "c.rs")];
    expect(said(events)).toEqual(["Read a.rs.", "Now b.", "Read b.rs.", "Ran ls.", "Read c.rs."]);
  });

  it("says the same file once, and many tests runs by their count", () => {
    expect(said([call("Read", "a.rs"), call("Read", "a.rs")])).toEqual(["Read a.rs."]);
    expect(
      said([call("Bash", "cargo test"), call("Bash", "pnpm test"), call("Bash", "ls"), call("Bash", "pwd")]),
    ).toEqual(["Ran the tests 2 times.", "Ran 2 commands."]);
  });

  it("memory pages are named as links", () => {
    const run = describeRun(
      log(
        answered([
          call("mcp__zerohead__memory_read", "knowledge/a.md"),
          call("mcp__zerohead__memory_read", "decisions/b-c.md"),
        ]),
      ),
      { pageTitle: (path) => (path === "knowledge/a.md" ? "Alpha" : undefined) },
    );
    expect(stepText(run.steps[0]!)).toBe("Read 2 memory pages: Alpha, B c.");
    expect(run.pages).toEqual([
      { path: "knowledge/a.md", title: "Alpha" },
      { path: "decisions/b-c.md", title: "B c" },
    ]);
  });
});

describe("a call that was never answered", () => {
  it("is not said as done, and is not a changed file or a page read, in a run that ended inside it", () => {
    const events = [
      call("Edit", "src/a.rs"),
      result("Edit"),
      call("Edit", "src/b.rs"),
      call("mcp__zerohead__memory_read", "knowledge/x.md"),
    ];
    const run = describeRun(log(events), {}, { live: false });
    expect(run.steps.map(stepText)).toEqual([
      "Changed src/a.rs.",
      "Started changing src/b.rs. It did not finish.",
      "Started reading the memory page X. It did not finish.",
    ]);
    expect(run.changed).toEqual(["src/a.rs"]);
    expect(run.pages).toEqual([]);
    expect(run.steps[1]!.tone).toBe("plain");
    expect(said([call("Bash", "cargo test")], {}, false, true)).toEqual(["Started running the tests. It did not finish."]);
  });

  it("in the middle of a live run is said as still going, and the last call is the live step", () => {
    // Calls made side by side: the answer to the first may simply not have come yet.
    const events = [call("Edit", "src/a.rs"), call("Read", "src/b.rs"), result("Read"), call("Bash", "cargo test")];
    const run = describeRun(log(events), {}, { live: true });
    expect(run.steps.map(stepText)).toEqual(["Changing src/a.rs.", "Read src/b.rs."]);
    expect(run.pending && stepText(run.pending)).toBe("Running the tests.");
    expect(run.changed).toEqual([]);
  });

  it("is not folded with calls that were answered", () => {
    const events = [call("Read", "a.rs"), result("Read"), call("Read", "b.rs"), call("Read", "c.rs"), result("Read")];
    // The results pair with the first calls without a result, in order: a and b are answered.
    expect(said(events, {}, false, true)).toEqual(["Read 2 files: a.rs, b.rs.", "Started reading c.rs. It did not finish."]);
  });
});

describe("failures", () => {
  it("says a failed step plainly and does not fold it", () => {
    const events = [
      call("Read", "a.rs"),
      result("Read"),
      call("Read", "b.rs"),
      result("Read", false, "No such file"),
      call("Read", "c.rs"),
      result("Read"),
    ];
    const steps = describeRun(log(events), {}).steps;
    expect(steps.map(stepText)).toEqual(["Read a.rs.", "Read b.rs. It did not work.", "Read c.rs."]);
    expect(steps.map((s) => s.tone)).toEqual(["plain", "failed", "plain"]);
  });

  it("never says what a tool printed", () => {
    const steps = describeRun(log([call("Bash", "make"), result("Bash", false, "error[E0308]: mismatched types")]), {}).steps;
    expect(JSON.stringify(steps)).not.toContain("E0308");
  });
});

describe("what is never said", () => {
  it("leaves out pid, session, usage, usage windows and stderr", () => {
    const noise: RunEvent[] = [
      { type: "started", pid: 4242 },
      { type: "session", id: "ebfa163b-7a3d" },
      { type: "usage", input_tokens: 10, output_tokens: 3, cost_e7: 100 },
      { type: "usage_window", label: "five_hour", used_pct: 19, resets_at: 1 },
      { type: "stderr", line: "warning: unused variable" },
    ];
    expect(describeRun(log(noise), {}, ).steps).toEqual([]);
    expect(latestStep(log(noise))).toBe("Working");
  });
});

describe("the live step", () => {
  it("says the call going on as it happens", () => {
    const events = [call("Read", "a.rs"), result("Read"), call("Bash", "cargo test")];
    const run = describeRun(log(events), {}, { live: true });
    expect(run.steps.map(stepText)).toEqual(["Read a.rs."]);
    expect(run.pending && stepText(run.pending)).toBe("Running the tests.");
    expect(run.pending?.tone).toBe("live");
    // Once it has ended, nothing is "going on".
    expect(describeRun(log(events), {}, { live: false }).pending).toBeNull();
    expect(said(events)).toEqual(["Read a.rs.", "Ran the tests."]);
  });

  it("is what Home shows: the call going on, else the last thing said, else Working", () => {
    expect(latestStep(log([call("mcp__zerohead__memory_read", "knowledge/refund-policy.md")]))).toBe(
      "Reading the memory page Refund policy.",
    );
    expect(latestStep(log([call("Edit", "a.rs"), result("Edit")]))).toBe("Changed a.rs.");
    expect(latestStep(log([text("Looking at the redirect now")]))).toBe("Looking at the redirect now");
    expect(latestStep(log([call("TodoWrite", "{}")]))).toBe("Working");
    expect(latestStep(undefined)).toBe("Working");
  });
});

describe("a long message", () => {
  it("shows its first line and keeps the whole text to read", () => {
    const long = `${"word ".repeat(80)}end`;
    const [step] = describeRun(log([text(long)]), {}).steps as [Step];
    expect(stepText(step).length).toBeLessThanOrEqual(181);
    expect(stepText(step).endsWith("…")).toBe(true);
    expect(step.full).toBe(long);
    const [multi] = describeRun(log([text("First line\nSecond line\n- a list")]), {}).steps as [Step];
    expect(stepText(multi)).toBe("First line");
    expect(multi.full).toBe("First line\nSecond line\n- a list");
    const [short] = describeRun(log([text("Just one line")]), {}).steps as [Step];
    expect(short.full).toBeUndefined();
  });
});

describe("changed files and pages", () => {
  it("lists each file that was changed once, and not one whose change failed", () => {
    const run = describeRun(
      log([
        call("Edit", "src/a.rs"),
        result("Edit"),
        call("Write", "src/b.rs"),
        result("Write"),
        call("Edit", "src/a.rs"),
        result("Edit"),
        call("Edit", "src/c.rs"),
        result("Edit", false),
      ]),
      {},
    );
    expect(run.changed).toEqual(["src/a.rs", "src/b.rs"]);
  });

  it("splits a Codex file change into its files", () => {
    const run = describeRun(log([call("file_change", "src/a.rs, src/b.rs"), result("file_change")]), { adapter: "codex" });
    expect(run.changed).toEqual(["src/a.rs", "src/b.rs"]);
    // A result with no call before it is a change with no file to name.
    expect(said([result("file_change")])).toEqual(["Changed a file."]);
  });
});

// ---- A task ----

const RUN: Run = {
  id: "run-1",
  agent_id: "agent-1",
  task_id: "task-1",
  status: "succeeded",
  started_at: BASE + 40 * MIN,
  finished_at: BASE + 52 * MIN,
  exit_code: 0,
  error: null,
  session_id: null,
  result_text: null,
  input_tokens: 4,
  output_tokens: 77,
  cost_e7: 3_800_000,
  created_at: BASE + 40 * MIN,
  updated_at: BASE + 52 * MIN,
};

const TASK = {
  title: "Fix the login redirect",
  description: "The login redirect loops when the session cookie has expired. Fix it and add a test.",
  created_at: BASE + 2 * MIN,
};

const names = (actor: string) => (actor === "agent:agent-1" ? "Ada" : actor);

function history(overrides: {
  runs?: Parameters<typeof whatHappened>[0]["runs"];
  comments?: TaskComment[];
  approvals?: Approval[];
}) {
  return whatHappened({
    task: TASK,
    comments: overrides.comments ?? [],
    runs: overrides.runs ?? [],
    approvals: overrides.approvals ?? [],
    nameOf: names,
    context: {},
    now: BASE + 60 * MIN,
  });
}

const texts = (steps: Step[]) => steps.map(stepText);

describe("a task's history", () => {
  it("starts with what the owner wrote, then each run: start, steps, ending", () => {
    const entries = log(
      [
        text("Reading the task."),
        call("Edit", "src/auth/session.rs"),
        result("Edit"),
        call("Edit", "src/auth/redirect.rs"),
        result("Edit"),
        call("Bash", "cargo test"),
        result("Bash"),
        text("All 14 tests pass."),
        finished("succeeded"),
      ],
      BASE + 41 * MIN,
    );
    const { steps, changedFiles } = history({
      runs: [{ run: RUN, agentName: "Ada", adapter: "claude_code", entries }],
    });
    expect(texts(steps)).toEqual([
      "You wrote: The login redirect loops when the session cookie has expired. Fix it and add a test.",
      "Ada started working.",
      "Reading the task.",
      "Changed 2 files: src/auth/session.rs, src/auth/redirect.rs.",
      "Ran the tests.",
      "All 14 tests pass.",
      "Finished. Cost $0.38.",
    ]);
    expect(changedFiles).toEqual(["src/auth/session.rs", "src/auth/redirect.rs"]);
    expect(steps[0]!.at).toBe(TASK.created_at);
  });

  it("says the title when there is no description", () => {
    const { steps } = whatHappened({
      task: { ...TASK, description: "  " },
      comments: [],
      runs: [],
      approvals: [],
      nameOf: names,
      context: {},
      now: BASE,
    });
    expect(texts(steps)).toEqual(["You wrote: Fix the login redirect"]);
  });

  it("puts the owner's and the agents' comments at their times, and not the call that wrote one", () => {
    const comments: TaskComment[] = [
      { id: "c1", task_id: "task-1", author: "user", body: "Please also check the logout.", created_at: BASE + 45 * MIN },
      { id: "c2", task_id: "task-1", author: "agent:agent-1", body: "Logout is fine.", created_at: BASE + 46 * MIN },
    ];
    const entries = log(
      [call("mcp__zerohead__task_comment", "{}"), result("mcp__zerohead__task_comment"), finished("succeeded")],
      BASE + 46 * MIN,
    );
    const { steps } = history({
      comments,
      runs: [{ run: RUN, agentName: "Ada", adapter: "claude_code", entries }],
    });
    expect(texts(steps)).toEqual([
      expect.stringMatching(/^You wrote: The login redirect/),
      "Ada started working.",
      "You wrote: Please also check the logout.",
      "Ada commented: Logout is fine.",
      "Finished. Cost $0.38.",
    ]);
  });

  it("says each ending: failed with its error, stopped, timed out", () => {
    const base = (status: Run["status"], error: string | null) => ({
      run: { ...RUN, status, error },
      agentName: "Ada",
      adapter: "claude_code" as const,
      entries: undefined,
    });
    const last = (status: Run["status"], error: string | null) => {
      const { steps } = history({ runs: [base(status, error)] });
      return { text: stepText(steps[steps.length - 1]!), tone: steps[steps.length - 1]!.tone };
    };
    expect(last("failed", "exited with code 1: no space left")).toEqual({
      text: "Failed. Exited with code 1. It will not be retried automatically.",
      tone: "failed",
    });
    expect(last("failed", null)).toEqual({
      text: "Failed. It will not be retried automatically.",
      tone: "failed",
    });
    expect(last("cancelled", "cancelled")).toEqual({
      text: "Stopped before it finished. Cost $0.38.",
      tone: "plain",
    });
    expect(last("timed_out", "timed out after 600 s")).toEqual({
      text: "Timed out after 10 minutes. It will not be retried automatically.",
      tone: "failed",
    });
    expect(last("timed_out", null).text).toBe("Timed out. It will not be retried automatically.");
  });

  it("says only the exit code of a failed run; the output behind it is behind Show all", () => {
    const error = "exited with code 1: error[E0308]: mismatched types\n  --> src/a.rs:4:9";
    const { steps } = history({
      runs: [{ run: { ...RUN, status: "failed", error }, agentName: "Ada", adapter: "claude_code", entries: undefined }],
    });
    const end = steps[steps.length - 1]!;
    expect(stepText(end)).toBe("Failed. Exited with code 1. It will not be retried automatically.");
    expect(end.full).toContain("E0308");
    expect(end.full).toContain("src/a.rs:4:9");
    expect(end.full?.startsWith("Failed. Exited with code 1: error[E0308]")).toBe(true);
    // zerohead's own sentences are said whole.
    const own = history({
      runs: [
        {
          run: { ...RUN, status: "failed", error: "the program `claude` was not found; install it or set the agent's command" },
          agentName: "Ada",
          adapter: "claude_code",
          entries: undefined,
        },
      ],
    }).steps;
    expect(stepText(own[own.length - 1]!)).toBe(
      "Failed. The program `claude` was not found; install it or set the agent's command. It will not be retried automatically.",
    );
    expect(own[own.length - 1]!.full).toBeUndefined();
    // The other forms the runner builds from output.
    const signal = history({
      runs: [{ run: { ...RUN, status: "failed", error: "killed by a signal: Segmentation fault" }, agentName: "A", adapter: null, entries: undefined }],
    }).steps;
    expect(stepText(signal[signal.length - 1]!)).toBe("Failed. Killed by a signal. It will not be retried automatically.");
    const early = history({
      runs: [{ run: { ...RUN, status: "failed", error: "the agent exited before it finished: Error: no API key" }, agentName: "A", adapter: null, entries: undefined }],
    }).steps;
    expect(stepText(early[early.length - 1]!)).toBe("Failed. The agent exited before it finished. It will not be retried automatically.");
  });

  it("does not say twice what the engine's own note on a failed run says", () => {
    const comments: TaskComment[] = [
      {
        id: "s1",
        task_id: "task-1",
        author: "system",
        body: "Run failed: exited with code 1. It will not be retried automatically.",
        created_at: BASE + 53 * MIN,
      },
      { id: "s2", task_id: "task-1", author: "system", body: "Moved to review.", created_at: BASE + 54 * MIN },
    ];
    const { steps } = history({
      comments,
      runs: [
        {
          run: { ...RUN, status: "failed", error: "exited with code 1" },
          agentName: "Ada",
          adapter: "claude_code",
          entries: undefined,
        },
      ],
    });
    expect(texts(steps).filter((s) => s.toLowerCase().includes("exited with code 1"))).toHaveLength(1);
    // Another note from zerohead is said as it was written.
    expect(texts(steps)).toContain("Moved to review.");
  });

  it("says the answer of a run that sent no message of its own", () => {
    const { steps } = history({
      runs: [
        {
          run: { ...RUN, result_text: "Refund sent to Marta." },
          agentName: "Ada",
          adapter: "http",
          entries: log([finished("succeeded", { result_text: "Refund sent to Marta." })], BASE + 52 * MIN),
        },
      ],
    });
    expect(texts(steps).slice(-2)).toEqual(["Refund sent to Marta.", "Finished. Cost $0.38."]);
  });

  it("does not say the answer twice when the run said it as a message", () => {
    const { steps } = history({
      runs: [
        {
          run: { ...RUN, result_text: "All done." },
          agentName: "Ada",
          adapter: "claude_code",
          entries: log([text("All done."), finished("succeeded", { result_text: "All done." })], BASE + 51 * MIN),
        },
      ],
    });
    expect(texts(steps).filter((s) => s === "All done.")).toHaveLength(1);
  });

  it("ends with the live step while a run goes, and says Working when it has nothing to say", () => {
    const running: Run = { ...RUN, status: "running", finished_at: null, cost_e7: null };
    const going = history({
      runs: [
        {
          run: running,
          agentName: "Ada",
          adapter: "claude_code",
          entries: log([text("Starting."), call("Bash", "cargo test")], BASE + 41 * MIN),
        },
      ],
    });
    const last = going.steps[going.steps.length - 1]!;
    expect([stepText(last), last.tone, last.at]).toEqual(["Running the tests.", "live", null]);

    const quiet = history({
      runs: [{ run: running, agentName: "Ada", adapter: "claude_code", entries: log([{ type: "started", pid: 1 }]) }],
    });
    const working = quiet.steps[quiet.steps.length - 1]!;
    expect([stepText(working), working.tone]).toEqual(["Working.", "live"]);
  });

  it("says a queued run is waiting, and a log that is still loading adds nothing", () => {
    const queued: Run = { ...RUN, status: "queued", started_at: null, finished_at: null };
    const { steps } = history({ runs: [{ run: queued, agentName: "Ada", adapter: null, entries: undefined }] });
    expect(texts(steps).slice(1)).toEqual(["Ada is waiting to start."]);
  });

  it("says the approvals the agent asked for, and that one waits for the owner", () => {
    const approval = (status: Approval["status"], decided_at: number | null): Approval => ({
      id: `ap-${status}`,
      kind: "run",
      title: "Run the database migration.",
      details: "",
      agent_id: "agent-1",
      run_id: "run-1",
      task_id: "task-1",
      blocked_task: true,
      status,
      decided_by: null,
      decided_at,
      reason: null,
      created_at: BASE + 47 * MIN,
      updated_at: BASE + 47 * MIN,
    });
    const waiting = history({ approvals: [approval("pending", null)] });
    const row = waiting.steps[waiting.steps.length - 1]!;
    expect([stepText(row), row.tone]).toEqual([
      "Asked you to approve: Run the database migration. Waiting for you.",
      "you",
    ]);
    const decided = history({ approvals: [approval("approved", BASE + 49 * MIN)] });
    expect(texts(decided.steps).slice(-2)).toEqual([
      "Asked you to approve: Run the database migration.",
      "You approved it.",
    ]);
  });

  it("puts the steps of several runs in time order, the live one last", () => {
    const second: Run = {
      ...RUN,
      id: "run-2",
      status: "running",
      finished_at: null,
      cost_e7: null,
      started_at: BASE + 70 * MIN,
      created_at: BASE + 70 * MIN,
    };
    const { steps } = history({
      runs: [
        { run: second, agentName: "Bo", adapter: "codex", entries: log([call("command_execution", "ls")], BASE + 71 * MIN) },
        { run: RUN, agentName: "Ada", adapter: "claude_code", entries: log([text("First."), finished("succeeded")], BASE + 41 * MIN) },
      ],
    });
    expect(texts(steps).slice(1)).toEqual([
      "Ada started working.",
      "First.",
      "Finished. Cost $0.38.",
      "Bo started working.",
      "Running ls.",
    ]);
  });

  it("lists the memory pages that were read, across runs", () => {
    const { pagesRead } = history({
      runs: [
        {
          run: RUN,
          agentName: "Ada",
          adapter: "claude_code",
          entries: log(answered([call("mcp__zerohead__memory_read", "knowledge/login-flow.md")])),
        },
      ],
    });
    expect(pagesRead).toEqual([{ path: "knowledge/login-flow.md", title: "Login flow" }]);
  });
});
