import { cleanup, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { Agent, HarnessInfo } from "../api/types";
import { ADA, NEVER_ANSWERED, RpcFailure, renderInShell } from "../test/harness";
import { withoutAdapter } from "../test/noAdapter";
import { AgentDetailPage } from "./AgentDetailPage";
import { AgentsPage } from "./AgentsPage";

/**
 * The agent's page edits each line in place (`plan/16` §2): there is no form and no Edit button.
 * Every save is checked for its exact params, so nothing rides along (not the status, not
 * settings nobody touched).
 */

const ROUTES = [
  { path: "agents", element: <AgentsPage /> },
  { path: "agents/:agentId", element: <AgentDetailPage /> },
  { path: "tasks", element: <div>Tasks page</div> },
  { path: "settings", element: <div>Settings page</div> },
];

const WEB: Agent = {
  ...ADA,
  id: "agent-web",
  name: "Webby",
  adapter: "http",
  adapter_config: {
    url: "https://agent.test/run",
    headers: { Authorization: { set: true }, "X-Trace": { set: true } },
  },
};

/** Ada on Claude Code with a model and one saved variable. */
const CODER: Agent = {
  ...ADA,
  adapter_config: { model: "sonnet", env: { API_KEY: { set: true } } },
};

const BO: Agent = { ...ADA, id: "agent-2", name: "Bo", title: "Designer", reports_to: ADA.id };
const CY: Agent = { ...ADA, id: "agent-3", name: "Cy", title: "Writer", reports_to: BO.id };
const SOLO: Agent = { ...ADA, id: "agent-4", name: "Sol", title: "Assistant", independent: true };

const IDS = { company_id: "comp-1", agent_id: ADA.id };

/** A value typed in a test, built when it runs so no line here looks like a real secret. */
const typed = (...parts: string[]) => ["made", "up", ...parts].join("-");

/** Renders one agent's page. `agents.update` answers with the agent changed as asked. */
async function page(options: {
  agent?: Agent;
  others?: Agent[];
  level?: number;
  update?: (params: Record<string, unknown>) => unknown;
  extra?: Record<string, (p: Record<string, unknown>) => unknown>;
}) {
  const user = userEvent.setup();
  let agent = options.agent ?? ADA;
  const sent: Record<string, unknown>[] = [];
  const rendered = await renderInShell({
    entry: `/agents/${agent.id}`,
    routes: ROUTES,
    serverApiLevel: options.level ?? 14,
    handlers: {
      "agents.list": () => ({ agents: [agent, ...(options.others ?? [])] }),
      "agents.get": () => ({ agent }),
      "agents.update": (params) => {
        sent.push(params);
        if (options.update) return options.update(params);
        const { company_id: _c, agent_id: _a, ...patch } = params;
        agent = { ...agent, ...patch } as Agent;
        return { agent };
      },
      ...options.extra,
    },
  });
  await screen.findByRole("heading", { level: 1, name: agent.name });
  /** What another device saved: the event the computer sends. */
  const changedElsewhere = async (next: Agent) => {
    agent = next;
    await rendered.emit("agent.updated", { agent: next });
  };
  return { user, sent, changedElsewhere, ...rendered };
}

/** A line at rest: a button that starts with the line's name. */
const line = (label: string) =>
  screen.getByRole("button", { name: new RegExp(`^${label.replace(/[()]/g, "\\$&")}\\b`) });
const findLine = (label: string) =>
  screen.findByRole("button", { name: new RegExp(`^${label.replace(/[()]/g, "\\$&")}\\b`) });
const save = () => screen.getByRole("button", { name: "Save" });

describe("the agent's page at rest", () => {
  it("shows its settings with every secret as set, never a value", async () => {
    await page({ agent: WEB });
    const settings = await screen.findByTestId("agent-settings");
    expect(within(settings).getByText("https://agent.test/run")).toBeInTheDocument();
    const headers = line("Headers");
    expect(within(headers).getByText("Authorization")).toBeInTheDocument();
    expect(within(headers).getByText("X-Trace")).toBeInTheDocument();
    expect(within(headers).getAllByText("set")).toHaveLength(2);
    expect(settings.textContent).not.toMatch(/true/);
  });

  it("has no Edit button and no Edit instructions button; Pause and Run now stay", async () => {
    await page({});
    await findLine("Name");
    expect(screen.queryByRole("button", { name: "Edit" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Edit instructions" })).toBeNull();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("button", { name: "Pause" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Run now" })).toBeInTheDocument();
  });

  it("has a line for everything the form set", async () => {
    await page({ agent: CODER, others: [BO] });
    for (const label of [
      "Name",
      "What it does",
      "Reports to",
      "Works on its own",
      "Wakes",
      "Memory trust",
      "Runs on",
      "Command",
      "Model",
      "Permission mode",
      "Allowed tools",
      "Maximum turns",
      "Load my personal Claude Code settings",
      "Load my own MCP servers",
      "Environment",
      "Instructions",
    ]) {
      expect(await findLine(label)).toBeInTheDocument();
    }
    expect(line("Model")).toHaveTextContent("sonnet");
    expect(line("Permission mode")).toHaveTextContent("Default (bypassPermissions)");
    expect(line("Load my own MCP servers")).toHaveTextContent("Off");
    expect(line("Runs on")).toHaveTextContent("Claude Code");
    expect(screen.getByTestId("limit-note")).toHaveTextContent(/five-hour and seven-day/);
  });

  describe("a kind that has no adapter yet", () => {
    // Every kind has an adapter today: Cursor stands in for the next one.
    withoutAdapter("cursor");

    const OLD: Agent = {
      ...ADA,
      id: "agent-old",
      name: "Oldie",
      adapter: "cursor",
      adapter_config: { command: "cursor-agent" },
    };

    it("says the agent cannot run, shows what is saved read-only, and has no setting lines", async () => {
      await page({ agent: OLD });
      expect(await screen.findByText(/Cursor is not available yet, so this agent cannot run\./)).toBeInTheDocument();
      expect(screen.getByTestId("unavailable-settings")).toHaveTextContent("cursor-agent");
      expect(screen.queryByRole("button", { name: /^Command\b/ })).toBeNull();
      expect(screen.queryByRole("button", { name: /^Environment\b/ })).toBeNull();
    });

    it("can still be moved to another tool, and its old settings are never sent", async () => {
      const { user, sent } = await page({ agent: OLD });
      await user.click(await findLine("Runs on"));
      await user.selectOptions(screen.getByLabelText("Runs on"), "codex");
      await user.click(save());
      await user.click(await screen.findByRole("button", { name: "Change to Codex" }));
      await waitFor(() => expect(sent).toHaveLength(1));
      expect(sent[0]).toEqual({ company_id: "comp-1", agent_id: "agent-old", adapter: "codex" });
    });
  });

  it("an archived agent's lines are plain text: nothing on the page edits it", async () => {
    await page({ agent: { ...CODER, archived_at: 5 }, level: 14 });
    const settings = await screen.findByTestId("agent-settings");
    expect(within(settings).getByText("sonnet")).toBeInTheDocument();
    expect(screen.getByText("API_KEY")).toBeInTheDocument();
    for (const label of ["Name", "What it does", "Reports to", "Wakes", "Memory trust", "Runs on", "Model", "Environment", "Instructions"]) {
      expect(screen.queryByRole("button", { name: new RegExp(`^${label}\\b`) })).toBeNull();
    }
    expect(screen.queryByText("Press a line to change it.")).toBeNull();
  });
});

describe("editing a line in place", () => {
  it("a line becomes its field; Enter saves it with one call that carries only that line", async () => {
    const { user, sent } = await page({ agent: { ...ADA, status: "paused" } });
    await user.click(await findLine("Name"));
    const field = screen.getByLabelText("Name");
    expect(field).toHaveValue("Ada");
    expect(field).toHaveFocus();
    await user.clear(field);
    await user.type(field, "Adele{Enter}");
    await waitFor(() => expect(sent).toHaveLength(1));
    // Not the status of a paused agent, not its settings: only the name.
    expect(sent[0]).toEqual({ ...IDS, name: "Adele" });
    // The line is a line again, with the new value and the focus.
    const again = await findLine("Name");
    expect(again).toHaveTextContent("Adele");
    await waitFor(() => expect(again).toHaveFocus());
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  });

  it("Enter on a line opens it, and the quiet Save saves it", async () => {
    const { user, sent } = await page({});
    (await findLine("What it does")).focus();
    await user.keyboard("{Enter}");
    const field = screen.getByLabelText("What it does");
    await user.clear(field);
    await user.type(field, "Reviews pull requests");
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({ ...IDS, title: "Reviews pull requests" });
  });

  it("Esc and Cancel put the line back and send nothing", async () => {
    const { user, sent } = await page({});
    await user.click(await findLine("Name"));
    await user.type(screen.getByLabelText("Name"), "xx{Escape}");
    expect(await findLine("Name")).toHaveTextContent("Ada");
    await user.click(line("Name"));
    await user.type(screen.getByLabelText("Name"), "yy");
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(await findLine("Name")).toHaveTextContent("Ada");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(sent).toHaveLength(0);
  });

  it("a save with nothing changed sends nothing and closes the line", async () => {
    const { user, sent } = await page({});
    await user.click(await findLine("Name"));
    await user.keyboard("{Enter}");
    expect(await findLine("Name")).toBeInTheDocument();
    expect(sent).toHaveLength(0);
  });

  it("an empty name or role is said on the line and not sent", async () => {
    const { user, sent } = await page({});
    await user.click(await findLine("Name"));
    await user.clear(screen.getByLabelText("Name"));
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent("Name is required.");
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    await user.click(await findLine("What it does"));
    await user.clear(screen.getByLabelText("What it does"));
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent("Say what it does in a few words.");
    expect(sent).toHaveLength(0);
  });

  it("one press sends one call, however often Save is pressed", async () => {
    const { user, sent } = await page({ update: () => NEVER_ANSWERED });
    await user.click(await findLine("Name"));
    await user.type(screen.getByLabelText("Name"), "!");
    await user.keyboard("{Enter}{Enter}");
    await user.click(screen.getByRole("button", { name: /Sav/ })).catch(() => {});
    expect(sent).toHaveLength(1);
  });

  it("a refused save keeps the line open with what was typed and the computer's message", async () => {
    const { user } = await page({
      update: () => {
        throw new RpcFailure("invalid", "name is too long");
      },
    });
    await user.click(await findLine("Name"));
    await user.type(screen.getByLabelText("Name"), "more");
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent("name is too long");
    expect(screen.getByLabelText("Name")).toHaveValue("Adamore");
  });

  it("only one line is open at a time", async () => {
    const { user } = await page({});
    await user.click(await findLine("Name"));
    expect(screen.getByLabelText("Name")).toBeInTheDocument();
    await user.click(line("Wakes"));
    expect(screen.getByLabelText("Wakes")).toHaveFocus();
    // Name is a line again.
    expect(line("Name")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Save" })).toHaveLength(1);
  });
});

describe("each kind of line", () => {
  it("Reports to offers You and the team, never someone below it or on their own", async () => {
    const { user, sent } = await page({ agent: BO, others: [ADA, CY, SOLO] });
    await user.click(await findLine("Reports to"));
    const pick = screen.getByLabelText("Reports to");
    expect(within(pick).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "You",
      "Ada, Staff Engineer",
    ]);
    await user.selectOptions(pick, "You");
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({ company_id: "comp-1", agent_id: BO.id, reports_to: null });
  });

  it("giving a manager to an agent on its own also turns that off, and says so", async () => {
    const { user, sent } = await page({ agent: SOLO, others: [ADA] });
    await user.click(await findLine("Reports to"));
    await user.selectOptions(screen.getByLabelText("Reports to"), "Ada, Staff Engineer");
    expect(screen.getByText("Sol stops working on its own when it reports to someone.")).toBeInTheDocument();
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      company_id: "comp-1",
      agent_id: SOLO.id,
      reports_to: ADA.id,
      independent: false,
    });
  });

  it("Works on its own is a switch, only for an agent that reports to you, at level 10", async () => {
    const { user, sent } = await page({});
    await user.click(await findLine("Works on its own"));
    const toggle = screen.getByRole("switch", { name: "Works on its own" });
    expect(toggle).not.toBeChecked();
    await user.click(toggle);
    expect(screen.getByText(/it is not sandboxed/)).toBeInTheDocument();
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({ ...IDS, independent: true });
    cleanup();

    await page({ agent: BO, others: [ADA] });
    await findLine("Reports to");
    expect(screen.queryByRole("button", { name: /^Works on its own\b/ })).toBeNull();
    cleanup();

    await page({ level: 9 });
    await findLine("Reports to");
    expect(screen.queryByRole("button", { name: /^Works on its own\b/ })).toBeNull();
  });

  it("Wakes takes seconds, nothing for only when woken, and refuses anything else", async () => {
    const { user, sent } = await page({});
    await user.click(await findLine("Wakes"));
    const field = screen.getByLabelText("Wakes");
    await user.type(field, "0");
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent(/whole number of seconds/);
    expect(sent).toHaveLength(0);
    await user.clear(field);
    await user.type(field, "300{Enter}");
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({ ...IDS, heartbeat_interval_s: 300 });

    await user.click(await findLine("Wakes"));
    await user.clear(screen.getByLabelText("Wakes"));
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(2));
    expect(sent[1]).toEqual({ ...IDS, heartbeat_interval_s: null });
  });

  it("Memory trust is a choice of two, with what the chosen one means", async () => {
    const { user, sent } = await page({});
    await user.click(await findLine("Memory trust"));
    await user.selectOptions(screen.getByLabelText("Memory trust"), "Low");
    expect(screen.getByText("Low: its changes wait for your approval.")).toBeInTheDocument();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({ ...IDS, trust: "low" });
  });

  it("Instructions is a long field: Enter is a new line, and it has its own Save and Cancel", async () => {
    const written: Agent = {
      ...ADA,
      instructions: "Read memory first.",
      instructions_author: `agent:${ADA.id}`,
      instructions_updated_at: Date.UTC(2026, 11, 7),
    };
    const { user, sent } = await page({
      agent: written,
      update: (params) => ({
        agent: { ...written, instructions: params.instructions, instructions_author: "user" },
      }),
    });
    expect(await screen.findByText("Written by Ada on 7 December 2026")).toBeInTheDocument();
    await user.click(line("Instructions"));
    const field = screen.getByLabelText("Instructions");
    expect(field.tagName).toBe("TEXTAREA");
    expect(field).toHaveValue("Read memory first.");
    // Still said while it is being changed.
    expect(screen.getByText("Written by Ada on 7 December 2026")).toBeInTheDocument();
    await user.type(field, "{Enter}Then test.");
    expect(sent).toHaveLength(0);
    expect(screen.getByRole("button", { name: "Cancel" })).toBeInTheDocument();
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({ ...IDS, instructions: "Read memory first.\nThen test." });
    await waitFor(() => expect(screen.queryByText(/Written by/)).toBeNull());
  });

  it("a tool's setting sends the tool's whole settings, every kept secret as the marker", async () => {
    const { user, sent } = await page({ agent: CODER });
    await user.click(await findLine("Model"));
    const field = screen.getByLabelText("Model");
    await user.clear(field);
    await user.type(field, "opus{Enter}");
    await waitFor(() => expect(sent).toHaveLength(1));
    // No `adapter`, no status: the settings, with the saved variable kept by its marker.
    expect(sent[0]).toEqual({
      ...IDS,
      adapter_config: { model: "opus", env: { API_KEY: { set: true } } },
    });
  });

  it("an emptied setting is left out, a number is sent as a number, a choice as its value", async () => {
    const { user, sent } = await page({ agent: CODER });
    await user.click(await findLine("Model"));
    await user.clear(screen.getByLabelText("Model"));
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({ ...IDS, adapter_config: { env: { API_KEY: { set: true } } } });

    await user.click(await findLine("Maximum turns"));
    await user.type(screen.getByLabelText("Maximum turns"), "1.5");
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent("Maximum turns must be a positive whole number.");
    await user.clear(screen.getByLabelText("Maximum turns"));
    await user.type(screen.getByLabelText("Maximum turns"), "40{Enter}");
    await waitFor(() => expect(sent).toHaveLength(2));
    expect(sent[1]).toEqual({ ...IDS, adapter_config: { max_turns: 40, env: { API_KEY: { set: true } } } });

    await user.click(await findLine("Permission mode"));
    await user.selectOptions(screen.getByLabelText("Permission mode"), "plan");
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(3));
    expect(sent[2]).toEqual({
      ...IDS,
      adapter_config: { max_turns: 40, permission_mode: "plan", env: { API_KEY: { set: true } } },
    });
  });

  it("an on-or-off setting is a switch with its warning, sent only when it is not the default", async () => {
    const { user, sent } = await page({});
    await user.click(await findLine("Load my own MCP servers"));
    const toggle = screen.getByRole("switch", { name: "Load my own MCP servers" });
    expect(screen.getByText(/only zerohead's own tools are available/)).toBeInTheDocument();
    await user.click(toggle);
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({ ...IDS, adapter_config: { inherit_user_mcp: true } });

    await user.click(await findLine("Load my own MCP servers"));
    await user.click(screen.getByRole("switch", { name: "Load my own MCP servers" }));
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(2));
    expect(sent[1]).toEqual({ ...IDS, adapter_config: {} });
  });

  it("a setting the tool cannot run without cannot be emptied", async () => {
    const { user, sent } = await page({ agent: WEB });
    await user.click(await findLine("Address"));
    expect(screen.getByText(/is not a secret/)).toBeInTheDocument();
    await user.clear(screen.getByLabelText("Address"));
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent("Address is required.");
    expect(sent).toHaveLength(0);
  });
});

describe("the list of secrets", () => {
  const TWO: Agent = {
    ...ADA,
    adapter_config: { model: "sonnet", env: { KEEP_ME: { set: true }, SWAP_ME: { set: true }, DROP_ME: { set: true } } },
  };

  it("keeps a saved value by its marker, sends a typed one once, and never shows it afterwards", async () => {
    const replaced = typed("replacement", "value");
    const added = typed("new", "value");
    const { user, sent } = await page({ agent: TWO });
    await user.click(await findLine("Environment"));
    expect(screen.getByText(/A saved value is never shown again/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Replace SWAP_ME" }));
    await user.type(screen.getByLabelText("New value for SWAP_ME"), replaced);
    await user.click(screen.getByRole("button", { name: "Remove DROP_ME" }));
    await user.click(screen.getByRole("button", { name: "Add variable" }));
    await user.type(screen.getByLabelText("Variable name 3"), "NEW_ONE");
    const value = screen.getByLabelText("Value 3");
    expect(value).toHaveAttribute("type", "password");
    await user.type(value, added);
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      ...IDS,
      adapter_config: {
        model: "sonnet",
        env: { KEEP_ME: { set: true }, SWAP_ME: replaced, NEW_ONE: added },
      },
    });
    const env = await findLine("Environment");
    expect(within(env).getByText("NEW_ONE")).toBeInTheDocument();
    expect(document.body.textContent).not.toContain(replaced);
    expect(document.body.textContent).not.toContain(added);
  });

  it("says what is wrong with a row on the line and sends nothing", async () => {
    const { user, sent } = await page({ agent: TWO });
    await user.click(await findLine("Environment"));
    await user.click(screen.getByRole("button", { name: "Add variable" }));
    await user.type(screen.getByLabelText("Variable name 4"), "KEEP_ME");
    await user.type(screen.getByLabelText("Value 4"), typed("twice"));
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent("Environment: “KEEP_ME” is listed twice.");
    expect(sent).toHaveLength(0);
  });

  it("removing the last one sends the settings without the list", async () => {
    const { user, sent } = await page({ agent: CODER });
    await user.click(await findLine("Environment"));
    await user.click(screen.getByRole("button", { name: "Remove API_KEY" }));
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({ ...IDS, adapter_config: { model: "sonnet" } });
    expect(await findLine("Environment")).toHaveTextContent("None");
  });
});

describe("when the agent changes underneath an open line", () => {
  it("says so on that line and offers the saved value", async () => {
    const { user, sent, changedElsewhere } = await page({});
    await user.click(await findLine("Name"));
    await user.type(screen.getByLabelText("Name"), "!");
    expect(screen.queryByText(/changed on another device/)).toBeNull();
    await changedElsewhere({ ...ADA, name: "Adelaide" });
    expect(await screen.findByText(/This changed on another device\./)).toBeInTheDocument();
    // What was typed stays until the owner chooses.
    expect(screen.getByLabelText("Name")).toHaveValue("Ada!");
    await user.click(screen.getByRole("button", { name: "Load the saved value" }));
    expect(screen.getByLabelText("Name")).toHaveValue("Adelaide");
    expect(screen.queryByText(/changed on another device/)).toBeNull();
    expect(sent).toHaveLength(0);
  });

  it("a change to another line says nothing here", async () => {
    const { user, changedElsewhere } = await page({});
    await user.click(await findLine("Name"));
    await changedElsewhere({ ...ADA, title: "Principal Engineer" });
    expect(await findLine("What it does")).toHaveTextContent("Principal Engineer");
    expect(screen.queryByText(/changed on another device/)).toBeNull();
  });

  it("a setting is saved over the settings as they are saved now, not as they were when the line opened", async () => {
    const { user, sent, changedElsewhere } = await page({ agent: CODER });
    await user.click(await findLine("Model"));
    await user.clear(screen.getByLabelText("Model"));
    await user.type(screen.getByLabelText("Model"), "opus");
    // Another device adds a variable and a turn limit while Model is open.
    await changedElsewhere({
      ...CODER,
      adapter_config: { model: "sonnet", max_turns: 9, env: { API_KEY: { set: true }, ADDED: { set: true } } },
    });
    expect(screen.queryByText(/changed on another device/)).toBeNull();
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      ...IDS,
      adapter_config: {
        model: "opus",
        max_turns: 9,
        env: { API_KEY: { set: true }, ADDED: { set: true } },
      },
    });
  });

  it("the list of secrets compares the saved names, and cannot be saved until the saved one is loaded", async () => {
    const { user, sent, changedElsewhere } = await page({ agent: CODER });
    await user.click(await findLine("Environment"));
    await user.click(screen.getByRole("button", { name: "Add variable" }));
    await user.type(screen.getByLabelText("Variable name 2"), "MINE");
    await user.type(screen.getByLabelText("Value 2"), typed("mine"));
    await changedElsewhere({
      ...CODER,
      adapter_config: { model: "sonnet", env: { API_KEY: { set: true }, THEIRS: { set: true } } },
    });
    expect(await screen.findByText(/This changed on another device\./)).toBeInTheDocument();
    expect(save()).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "Load the saved value" }));
    expect(screen.getByText("THEIRS")).toBeInTheDocument();
    expect(save()).toBeEnabled();
    expect(sent).toHaveLength(0);
  });

  it("when the computer says a kept value is no longer saved, the line says so and loads the saved list", async () => {
    let saved = CODER;
    const { user, sent } = await page({
      agent: CODER,
      update: () => {
        // Another device removed the variable; this page has not heard yet.
        saved = { ...CODER, adapter_config: { model: "sonnet", env: { OTHER: { set: true } } } };
        throw new RpcFailure("invalid", "adapter_config.env.API_KEY: no saved value to keep");
      },
      extra: { "agents.get": () => ({ agent: saved }) },
    });
    await user.click(await findLine("Environment"));
    await user.click(screen.getByRole("button", { name: "Add variable" }));
    await user.type(screen.getByLabelText("Variable name 2"), "MINE");
    await user.type(screen.getByLabelText("Value 2"), typed("mine"));
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(await screen.findByText(/This changed on another device\./)).toBeInTheDocument();
    expect(screen.queryByRole("alert")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Load the saved value" }));
    expect(await screen.findByText("OTHER")).toBeInTheDocument();
    expect(screen.queryByText("API_KEY")).toBeNull();
  });

  /** Opens Environment, adds a variable and saves; the computer refuses the kept value once. */
  async function refusedOnce(get: () => unknown) {
    let refuse = true;
    const result = await page({
      agent: CODER,
      update: () => {
        if (!refuse) return { agent: CODER };
        refuse = false;
        throw new RpcFailure("invalid", "adapter_config.env.API_KEY: no saved value to keep");
      },
      extra: { "agents.get": get },
    });
    await result.user.click(await findLine("Environment"));
    await result.user.click(screen.getByRole("button", { name: "Add variable" }));
    await result.user.type(screen.getByLabelText("Variable name 2"), "MINE");
    await result.user.type(screen.getByLabelText("Value 2"), typed("mine"));
    await result.user.click(save());
    expect(await screen.findByText(/This changed on another device\./)).toBeInTheDocument();
    expect(save()).toBeDisabled();
    return result;
  }

  it("after that refusal, a saved list with the same names as before is loaded too, and can be saved", async () => {
    // Another device removed the variable and added it again: the names are what they were.
    const { user, sent } = await refusedOnce(() => ({ agent: CODER }));
    await user.click(screen.getByRole("button", { name: "Load the saved value" }));
    await waitFor(() => expect(screen.queryByText(/This changed on another device\./)).toBeNull());
    // The list starts again from what is saved.
    expect(screen.queryByLabelText("Variable name 2")).toBeNull();
    expect(screen.getByText("API_KEY")).toBeInTheDocument();
    expect(save()).toBeEnabled();
    await user.click(screen.getByRole("button", { name: "Add variable" }));
    await user.type(screen.getByLabelText("Variable name 2"), "MINE");
    await user.type(screen.getByLabelText("Value 2"), typed("mine"));
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(2));
    expect(sent[1]).toEqual({
      ...IDS,
      adapter_config: { model: "sonnet", env: { API_KEY: { set: true }, MINE: typed("mine") } },
    });
  });

  it("says so on the line when the saved list could not be loaded, keeps the page, and loads it on the next press", async () => {
    let down = false;
    const { user } = await refusedOnce(() => {
      if (down) throw new RpcFailure("internal", "boom");
      return { agent: CODER };
    });
    down = true;
    await user.click(screen.getByRole("button", { name: "Load the saved value" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not load the saved value. Try again.");
    // The page and the open line are still there, with what was typed.
    expect(screen.getByRole("heading", { level: 1, name: "Ada" })).toBeInTheDocument();
    expect(screen.getByLabelText("Variable name 2")).toHaveValue("MINE");
    expect(save()).toBeDisabled();
    down = false;
    await user.click(screen.getByRole("button", { name: "Load the saved value" }));
    await waitFor(() => expect(screen.queryByText(/This changed on another device\./)).toBeNull());
    expect(screen.queryByRole("alert")).toBeNull();
    expect(save()).toBeEnabled();
  });
});

describe("leaving a changed line", () => {
  it("asks before leaving the page, and keeping it keeps what was typed", async () => {
    const { user, router } = await page({});
    await user.click(await findLine("Name"));
    await user.type(screen.getByLabelText("Name"), " Lovelace");
    await user.click(screen.getAllByRole("link", { name: "Tasks" })[0]!);
    const ask = await screen.findByRole("dialog", { name: "Discard unsaved changes?" });
    await user.click(within(ask).getByRole("button", { name: "Keep editing" }));
    expect(router.state.location.pathname).toBe(`/agents/${ADA.id}`);
    expect(screen.getByLabelText("Name")).toHaveValue("Ada Lovelace");
    await user.click(screen.getAllByRole("link", { name: "Tasks" })[0]!);
    await user.click(
      within(await screen.findByRole("dialog", { name: "Discard unsaved changes?" })).getByRole("button", {
        name: "Discard changes",
      }),
    );
    expect(await screen.findByText("Tasks page")).toBeInTheDocument();
  });

  it("asks before opening another line, and an untouched line asks nothing", async () => {
    const { user } = await page({});
    await user.click(await findLine("Name"));
    await user.click(line("Wakes"));
    expect(screen.queryByRole("dialog")).toBeNull();
    await user.type(screen.getByLabelText("Wakes"), "60");
    await user.click(line("Name"));
    const ask = await screen.findByRole("dialog", { name: "Discard unsaved changes?" });
    await user.click(within(ask).getByRole("button", { name: "Discard changes" }));
    expect(await screen.findByLabelText("Name")).toBeInTheDocument();
    expect(line("Wakes")).toHaveTextContent("On wake only");
  });

  it("a changed list of secrets is unsaved too", async () => {
    const { user } = await page({ agent: WEB });
    await user.click(await findLine("Headers"));
    await user.click(screen.getByRole("button", { name: "Remove X-Trace" }));
    await user.click(screen.getAllByRole("link", { name: "Tasks" })[0]!);
    expect(await screen.findByRole("dialog", { name: "Discard unsaved changes?" })).toBeInTheDocument();
  });
});

describe("changing what it runs on", () => {
  const CONNECTED: HarnessInfo[] = (["claude_code", "codex"] as const).map((harness) => ({
    harness,
    label: harness === "codex" ? "Codex" : "Claude Code",
    program: harness,
    state: harness === "codex" ? "not_connected" : "connected",
    version: null,
    check: null,
    install: { command: "", vendor_url: "", supported: true, run: null },
  }));

  it("asks first; Keep sends nothing, Change sends the tool alone", async () => {
    const { user, sent } = await page({
      agent: CODER,
      extra: { "harness.list": () => ({ harnesses: CONNECTED }) },
    });
    await user.click(await findLine("Runs on"));
    const pick = screen.getByLabelText("Runs on");
    expect(pick).toHaveValue("claude_code");
    await user.selectOptions(pick, "codex");
    // The limit line and the not-connected notice follow the tool that is chosen.
    expect(screen.getAllByTestId("limit-note").some((n) => /Codex reports no price/.test(n.textContent ?? ""))).toBe(true);
    expect(screen.getByText("Connect Codex first.")).toBeInTheDocument();
    await user.click(save());
    const ask = await screen.findByRole("dialog", { name: "Change what Ada runs on?" });
    expect(ask).toHaveTextContent(/Settings do not carry over/);
    expect(ask).not.toHaveTextContent(/until you save/);
    expect(sent).toHaveLength(0);
    await user.click(within(ask).getByRole("button", { name: "Keep Claude Code" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(sent).toHaveLength(0);
    // The line is still open on Codex.
    expect(screen.getByLabelText("Runs on")).toHaveValue("codex");

    await user.click(save());
    await user.click(await screen.findByRole("button", { name: "Change to Codex" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({ ...IDS, adapter: "codex" });
    expect(await findLine("Runs on")).toHaveTextContent("Codex");
  });

  it("a program asks for its Command before the question, and sends both in one call", async () => {
    const { user, sent } = await page({ agent: CODER });
    await user.click(await findLine("Runs on"));
    await user.selectOptions(screen.getByLabelText("Runs on"), "process");
    const command = screen.getByLabelText("Command");
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent("Command is required.");
    expect(screen.queryByRole("dialog")).toBeNull();
    await user.type(command, "/opt/run.sh");
    await user.click(save());
    await user.click(await screen.findByRole("button", { name: "Change to Process" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({ ...IDS, adapter: "process", adapter_config: { command: "/opt/run.sh" } });
  });

  it("choosing the tool it already runs on sends nothing", async () => {
    const { user, sent } = await page({ agent: CODER });
    await user.click(await findLine("Runs on"));
    await user.selectOptions(screen.getByLabelText("Runs on"), "codex");
    await user.selectOptions(screen.getByLabelText("Runs on"), "claude_code");
    await user.click(save());
    expect(await findLine("Runs on")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(sent).toHaveLength(0);
  });

  it("an agent archived while the question is open: the question goes and nothing is sent", async () => {
    const { user, sent, changedElsewhere } = await page({ agent: CODER });
    await user.click(await findLine("Runs on"));
    await user.selectOptions(screen.getByLabelText("Runs on"), "codex");
    await user.click(save());
    await screen.findByRole("dialog", { name: "Change what Ada runs on?" });
    await changedElsewhere({ ...CODER, archived_at: 5 });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.queryByRole("button", { name: /^Runs on\b/ })).toBeNull();
    expect(sent).toHaveLength(0);
  });
});

describe("OpenRouter on the page", () => {
  const PI: Agent = { ...ADA, adapter: "pi", adapter_config: { thinking: "low" } };

  it("is a switch for Pi and OpenCode at level 13 that asks for the model and says when no key is set", async () => {
    const { user, sent } = await page({
      agent: PI,
      extra: { "openrouter.status": () => ({ key: { set: false } }) },
    });
    await user.click(await findLine("Use OpenRouter"));
    await user.click(screen.getByRole("switch", { name: "Use OpenRouter" }));
    expect(await screen.findByTestId("openrouter-key-notice")).toHaveTextContent(/No OpenRouter key is set/);
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent(/Name a model/);
    await user.type(screen.getByLabelText("OpenRouter model"), "anthropic/claude-sonnet-4-5");
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      ...IDS,
      adapter_config: { thinking: "low", provider: "openrouter", model: "anthropic/claude-sonnet-4-5" },
    });
    expect(await findLine("Use OpenRouter")).toHaveTextContent("anthropic/claude-sonnet-4-5");

    // Off again: Pi's own provider and model settings are cleared of it.
    await user.click(line("Use OpenRouter"));
    await user.click(screen.getByRole("switch", { name: "Use OpenRouter" }));
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(2));
    expect(sent[1]).toEqual({
      ...IDS,
      adapter_config: { thinking: "low", model: "anthropic/claude-sonnet-4-5" },
    });
  });

  it("turned on and off again without a save changes nothing: the tool's own provider and model stay", async () => {
    const OWN: Agent = { ...ADA, adapter: "pi", adapter_config: { provider: "openai", model: "gpt-4o" } };
    const { user, sent } = await page({
      agent: OWN,
      extra: { "openrouter.status": () => ({ key: { set: true } }) },
    });
    const onTypeOff = async () => {
      await user.click(await findLine("Use OpenRouter"));
      await user.click(screen.getByRole("switch", { name: "Use OpenRouter" }));
      const model = screen.getByLabelText("OpenRouter model");
      await user.clear(model);
      await user.type(model, "anthropic/claude-sonnet-4-5");
      await user.click(screen.getByRole("switch", { name: "Use OpenRouter" }));
      expect(screen.queryByLabelText("OpenRouter model")).toBeNull();
    };
    // Off, as it is saved: Save sends nothing and closes the line.
    await onTypeOff();
    await user.click(save());
    expect(await findLine("Use OpenRouter")).toHaveTextContent("Off");
    expect(sent).toHaveLength(0);
    // Nor is there anything to lose: another line opens without the question.
    await onTypeOff();
    await user.click(line("Name"));
    expect(await screen.findByLabelText("Name")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(sent).toHaveLength(0);
  });

  it("is not offered below level 13 or for another tool", async () => {
    await page({ agent: PI, level: 12 });
    await findLine("Runs on");
    expect(screen.queryByRole("button", { name: /^Use OpenRouter\b/ })).toBeNull();
    cleanup();
    await page({ agent: CODER });
    await findLine("Runs on");
    expect(screen.queryByRole("button", { name: /^Use OpenRouter\b/ })).toBeNull();
  });
});
