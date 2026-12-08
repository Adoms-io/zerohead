import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";
import type { Agent } from "../api/types";
import { withoutAdapter } from "../test/noAdapter";
import { AgentForm } from "./AgentForm";

// The note about an agent tool that is not connected needs the app's connection; its own test is
// in AgentTools.test.tsx.
vi.mock("./ToolNotice", () => ({ ToolNotice: () => null }));

const BOSS: Agent = {
  id: "a-boss",
  name: "Grace",
  title: "VP Engineering",
  reports_to: null,
  adapter: "claude_code",
  adapter_config: { model: "opus", env: { KEEP: { set: true } } },
  status: "active",
  trust: "trusted",
  heartbeat_interval_s: 300,
  instructions: "Lead the team.",
  created_at: 1,
  updated_at: 1,
};

const WORKER: Agent = {
  id: "a-worker",
  name: "Ada",
  title: "Engineer",
  reports_to: "a-boss",
  adapter: "claude_code",
  adapter_config: {},
  status: "active",
  trust: "trusted",
  heartbeat_interval_s: null,
  instructions: "",
  created_at: 2,
  updated_at: 2,
};

const JUNIOR: Agent = {
  id: "a-junior",
  name: "Linus",
  title: "Junior Engineer",
  reports_to: "a-worker",
  adapter: "codex",
  adapter_config: {},
  status: "active",
  trust: "trusted",
  heartbeat_interval_s: null,
  instructions: "",
  created_at: 3,
  updated_at: 3,
};

const SECRET = "sk-typed-by-the-owner-123";

function pickKind(kind: string) {
  return userEvent.selectOptions(screen.getByLabelText("Runs on"), kind);
}

/** Opens "Other settings" as the owner would; it starts closed. */
async function openOther() {
  const toggle = screen.getByTestId("agent-form-more");
  if (toggle.getAttribute("aria-expanded") !== "true") await userEvent.click(toggle);
}

describe("AgentForm", () => {
  it("lists only the kinds that have an adapter", () => {
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={vi.fn()} />);
    const options = Array.from(
      screen.getByLabelText("Runs on").querySelectorAll("option"),
    ).map((option) => option.value);
    expect(options).toEqual(["claude_code", "codex", "opencode", "cursor", "pi", "http", "process"]);
  });

  it("says which limit applies under Runs on, and changes with it", async () => {
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={vi.fn()} />);
    expect(screen.getByTestId("limit-note")).toHaveTextContent(/five-hour and seven-day/);
    await pickKind("codex");
    expect(screen.getByTestId("limit-note")).toHaveTextContent(/Codex reports no price/);
    await pickKind("process");
    expect(screen.queryByTestId("limit-note")).toBeNull();
  });

  it("offers Cursor with its settings, what it adds to the owner's Cursor settings, and no free-form arguments", async () => {
    const user = userEvent.setup();
    const onCreate = vi.fn().mockResolvedValue(undefined);
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={onCreate} />);
    await pickKind("cursor");
    await openOther();
    expect(screen.getByText(/Runs Cursor's command-line agent/)).toBeInTheDocument();
    expect(screen.getByLabelText("Command")).toHaveAttribute("placeholder", "cursor-agent");
    expect(screen.getByLabelText("Model")).toBeInTheDocument();
    expect(screen.getByRole("group", { name: "Environment" })).toBeInTheDocument();
    for (const gone of ["Permission mode", "Sandbox", "Address", "Maximum turns"]) {
      expect(screen.queryByLabelText(gone)).toBeNull();
    }
    const notes = screen.getByTestId("adapter-notes");
    // What it adds, said plainly: one named entry, no secret, the rest untouched, and the approval.
    expect(notes).toHaveTextContent(/adds one entry named “zerohead”/);
    expect(notes).toHaveTextContent(/holds no secret/);
    expect(notes).toHaveTextContent(/Everything else in the file is left exactly as it is/);
    expect(notes).toHaveTextContent(/cursor-agent mcp enable zerohead/);
    // What --force means, what stays available, what is expected not to start, the open choice.
    expect(notes).toHaveTextContent(/run everything.*without asking, with Cursor's sandbox off/);
    expect(notes).toHaveTextContent(/already approved in Cursor stay available/);
    expect(notes).toHaveTextContent(/not yet seen in a real run/);
    expect(notes).toHaveTextContent(/Not offered: a sandboxed mode/);
    expect(notes).not.toHaveTextContent(/only all at once/);
    // Inline code is shown as code: no literal backticks anywhere in the notes.
    expect(notes.textContent).not.toContain("`");
    expect(notes.querySelectorAll("code").length).toBeGreaterThan(3);
    // What a sign-in is.
    expect(notes).toHaveTextContent(/cursor-agent login/);
    expect(notes).toHaveTextContent(/never reads, copies or changes that sign-in/);

    await user.type(screen.getByLabelText("Name"), "Cura");
    await user.type(screen.getByLabelText("What it does"), "Engineer");
    await user.type(screen.getByLabelText("Model"), "gpt-5");
    await user.click(screen.getByRole("button", { name: "Add variable" }));
    await user.type(screen.getByLabelText("Variable name 1"), "CURSOR_API_KEY");
    await user.type(screen.getByLabelText("Value 1"), SECRET);
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(onCreate).toHaveBeenCalledWith(
      expect.objectContaining({
        adapter: "cursor",
        adapter_config: { model: "gpt-5", env: { CURSOR_API_KEY: SECRET } },
      }),
    );
  });

  it("shows no literal backticks in the hints and notes of any kind", async () => {
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={vi.fn()} />);
    await openOther();
    for (const kind of ["claude_code", "codex", "opencode", "cursor", "pi", "http", "process"]) {
      await pickKind(kind);
      // The whole form with Other settings open: every hint and note of the kind is in it.
      const form = screen.getByLabelText("Runs on").closest("form")!;
      expect(screen.getByRole("group", { name: /Environment|Headers/ })).toBeInTheDocument();
      expect(form.textContent, kind).not.toContain("`");
    }
  });

  describe("Use OpenRouter (plan/15)", () => {
    it("sets Pi's provider and model, and OpenCode's prefix, with its limit line and the way to the key", async () => {
      const user = userEvent.setup();
      const onCreate = vi.fn().mockResolvedValue(undefined);
      render(
        <MemoryRouter>
          <AgentForm companyId="comp-1" agents={[]} onCreate={onCreate} openRouter={{ keySet: false }} />
        </MemoryRouter>,
      );
      // Claude Code has no switch.
      expect(screen.queryByLabelText("Use OpenRouter")).toBeNull();
      await pickKind("pi");
      await user.type(screen.getByLabelText("Model"), "openrouter/anthropic/claude-sonnet-4-5");
      // A Pi model named with the prefix already runs on OpenRouter.
      expect(screen.getByLabelText("Use OpenRouter")).toBeChecked();
      expect(screen.getByTestId("limit-note")).toHaveTextContent(/stays unpriced \(never \$0\)/);
      expect(screen.getByRole("link", { name: "Add your OpenRouter key in Settings" })).toHaveAttribute(
        "href",
        "/settings#openrouter",
      );
      await user.click(screen.getByLabelText("Use OpenRouter"));
      expect(screen.getByLabelText("Use OpenRouter")).not.toBeChecked();
      expect(screen.getByLabelText("Model")).toHaveValue("anthropic/claude-sonnet-4-5");
      expect(screen.getByTestId("limit-note")).not.toHaveTextContent(/unpriced/);
      await user.click(screen.getByLabelText("Use OpenRouter"));
      expect(screen.getByLabelText("Provider")).toHaveValue("openrouter");

      await user.type(screen.getByLabelText("Name"), "Ada");
      await user.type(screen.getByLabelText("What it does"), "Engineer");
      await user.click(screen.getByRole("button", { name: "Create agent" }));
      expect(onCreate).toHaveBeenCalledWith(
        expect.objectContaining({
          adapter: "pi",
          adapter_config: { provider: "openrouter", model: "anthropic/claude-sonnet-4-5" },
        }),
      );
    });

    it("puts OpenCode's model behind openrouter/, and an agent's own key needs no notice", async () => {
      const user = userEvent.setup();
      const saved: Agent = {
        ...WORKER,
        adapter: "opencode",
        adapter_config: { model: "openrouter/a/b", env: { OPENROUTER_API_KEY: { set: true } } },
      };
      render(
        <MemoryRouter>
          <AgentForm companyId="comp-1" agents={[]} agent={saved} onUpdate={vi.fn()} openRouter={{ keySet: false }} />
        </MemoryRouter>,
      );
      expect(screen.getByLabelText("Use OpenRouter")).toBeChecked();
      expect(screen.queryByTestId("openrouter-key-notice")).toBeNull();
      await user.click(screen.getByLabelText("Use OpenRouter"));
      expect(screen.getByLabelText("Model")).toHaveValue("a/b");
      await user.click(screen.getByLabelText("Use OpenRouter"));
      expect(screen.getByLabelText("Model")).toHaveValue("openrouter/a/b");
    });

    it("is not offered on a computer below level 13", async () => {
      render(<AgentForm companyId="comp-1" agents={[]} onCreate={vi.fn()} />);
      await pickKind("pi");
      expect(screen.queryByLabelText("Use OpenRouter")).toBeNull();
    });
  });

  it("creates an agent with the settings of the chosen kind", async () => {
    const user = userEvent.setup();
    const onCreate = vi.fn().mockResolvedValue(undefined);
    render(<AgentForm companyId="comp-1" agents={[BOSS]} onCreate={onCreate} />);

    await user.type(screen.getByLabelText("Name"), "Ada");
    await user.type(screen.getByLabelText("What it does"), "Staff Engineer");
    await user.selectOptions(screen.getByLabelText("Reports to"), "a-boss");
    await user.selectOptions(screen.getByLabelText("Runs on"), "codex");
    await openOther();
    await user.type(screen.getByLabelText("Model"), "gpt-5");
    await user.type(screen.getByLabelText("Command"), "/usr/local/bin/codex");
    await user.selectOptions(screen.getByLabelText("Sandbox"), "read-only");
    await user.selectOptions(screen.getByLabelText("Memory trust"), "low");
    await user.type(screen.getByLabelText("Heartbeat (seconds)"), "600");
    await user.type(screen.getByLabelText("Instructions"), "Write tests first.");
    await user.click(screen.getByRole("button", { name: "Create agent" }));

    expect(onCreate).toHaveBeenCalledWith({
      company_id: "comp-1",
      name: "Ada",
      title: "Staff Engineer",
      reports_to: "a-boss",
      adapter: "codex",
      adapter_config: {
        model: "gpt-5",
        command: "/usr/local/bin/codex",
        sandbox: "read-only",
      },
      trust: "low",
      heartbeat_interval_s: 600,
      instructions: "Write tests first.",
    });
  });

  it("shows each kind's own settings, each with a one-line explanation", async () => {
    const user = userEvent.setup();
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={vi.fn()} />);
    await openOther();

    // Claude Code: personal settings and MCP are opt-in; there is an environment list.
    expect(screen.getByLabelText("Load my personal Claude Code settings")).not.toBeChecked();
    expect(screen.getByLabelText("Load my own MCP servers")).not.toBeChecked();
    expect(screen.getByLabelText("Permission mode")).toBeInTheDocument();
    expect(screen.getByLabelText("Maximum turns")).toBeInTheDocument();
    expect(screen.getByRole("group", { name: "Environment" })).toBeInTheDocument();
    expect(screen.getByText(/your own settings, plugins and hooks are not loaded/)).toBeInTheDocument();
    expect(screen.queryByLabelText("Address")).toBeNull();

    await pickKind("opencode");
    expect(screen.getByLabelText("OpenCode agent")).toBeInTheDocument();
    expect(screen.getByLabelText("Approve permissions automatically")).toBeChecked();
    expect(screen.queryByLabelText("Permission mode")).toBeNull();

    await pickKind("pi");
    expect(screen.getByLabelText("Provider")).toBeInTheDocument();
    expect(screen.getByLabelText("Thinking level")).toBeInTheDocument();
    expect(screen.getByLabelText("Session folder")).toBeInTheDocument();
    expect(screen.getByTestId("adapter-notes")).toHaveTextContent(
      /signs in only through API keys in its environment/,
    );

    await pickKind("http");
    expect(screen.getByLabelText("Address")).toBeInTheDocument();
    expect(screen.getByRole("group", { name: "Headers" })).toBeInTheDocument();
    expect(screen.queryByRole("group", { name: "Environment" })).toBeNull();
    expect(screen.queryByLabelText("Command")).toBeNull();
    expect(screen.getByTestId("adapter-notes")).toHaveTextContent(
      /only sent to an https address or to this computer/,
    );

    await pickKind("process");
    expect(screen.getByLabelText("Command")).toBeInTheDocument();
    expect(screen.getByRole("group", { name: "Environment" })).toBeInTheDocument();
    expect(screen.getByTestId("adapter-notes")).toHaveTextContent(
      /prompt arrives on the program's standard input/,
    );
    expect(screen.queryByLabelText("Model")).toBeNull();
    void user;
  });

  it("requires the address of an http agent and the command of a process agent", async () => {
    const user = userEvent.setup();
    const onCreate = vi.fn().mockResolvedValue(undefined);
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={onCreate} />);
    await user.type(screen.getByLabelText("Name"), "Web");
    await user.type(screen.getByLabelText("What it does"), "Agent");

    await pickKind("http");
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Address is required.");
    await pickKind("process");
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Command is required.");
    expect(onCreate).not.toHaveBeenCalled();
  });

  it("builds the list of an http agent from typed rows, hiding what is typed", async () => {
    const user = userEvent.setup();
    const onCreate = vi.fn().mockResolvedValue(undefined);
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={onCreate} />);
    await user.type(screen.getByLabelText("Name"), "Web");
    await user.type(screen.getByLabelText("What it does"), "Agent");
    await pickKind("http");
    await user.type(screen.getByLabelText("Address"), "https://agent.test/run");
    await openOther();
    await user.click(screen.getByRole("button", { name: "Add header" }));
    await user.type(screen.getByLabelText("Header name 1"), "Authorization");
    const value = screen.getByLabelText("Value 1");
    expect(value).toHaveAttribute("type", "password");
    await user.type(value, `Bearer ${SECRET}`);
    // An empty extra row is ignored; a half-filled one is a mistake.
    await user.click(screen.getByRole("button", { name: "Add header" }));
    await user.type(screen.getByLabelText("Header name 2"), "X-Other");
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("X-Other needs a value.");
    await user.click(screen.getByRole("button", { name: "Remove X-Other" }));
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(onCreate).toHaveBeenCalledWith(
      expect.objectContaining({
        adapter: "http",
        adapter_config: {
          url: "https://agent.test/run",
          headers: { Authorization: `Bearer ${SECRET}` },
        },
      }),
    );
  });

  it("says a saved value is set and can keep, replace or remove it without ever having it", async () => {
    const user = userEvent.setup();
    const onUpdate = vi.fn().mockResolvedValue(undefined);
    const saved: Agent = {
      ...WORKER,
      adapter: "process",
      adapter_config: {
        command: "/bin/agent",
        env: { KEEP_ME: { set: true }, CHANGE_ME: { set: true }, DROP_ME: { set: true } },
      },
    };
    const { container } = render(
      <AgentForm companyId="comp-1" agents={[]} agent={saved} onUpdate={onUpdate} />,
    );
    await openOther();
    const list = screen.getByRole("list", { name: "Environment" });
    expect(within(list).getAllByText("set")).toHaveLength(3);
    expect(container.innerHTML).not.toContain("true}");

    await user.click(screen.getByRole("button", { name: "Replace CHANGE_ME" }));
    await user.type(screen.getByLabelText("New value for CHANGE_ME"), SECRET);
    await user.click(screen.getByRole("button", { name: "Remove DROP_ME" }));
    await user.click(screen.getByRole("button", { name: "Add variable" }));
    await user.type(screen.getByLabelText("Variable name 3"), "ADDED");
    await user.type(screen.getByLabelText("Value 3"), "added-value-1");
    await user.click(screen.getByRole("button", { name: "Save changes" }));

    expect(onUpdate).toHaveBeenCalledWith(
      expect.objectContaining({
        adapter: "process",
        adapter_config: {
          command: "/bin/agent",
          env: {
            KEEP_ME: { set: true },
            CHANGE_ME: SECRET,
            ADDED: "added-value-1",
          },
        },
      }),
    );
  });

  it("replacing a value without typing one is refused, and cancelling the replacement keeps it", async () => {
    const user = userEvent.setup();
    const onUpdate = vi.fn().mockResolvedValue(undefined);
    const saved: Agent = {
      ...WORKER,
      adapter: "process",
      adapter_config: { command: "/bin/agent", env: { TOKEN: { set: true } } },
    };
    render(<AgentForm companyId="comp-1" agents={[]} agent={saved} onUpdate={onUpdate} />);
    await openOther();
    await user.click(screen.getByRole("button", { name: "Replace TOKEN" }));
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("type the new value for TOKEN");
    expect(onUpdate).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Keep the saved value of TOKEN" }));
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    // Nothing about the settings changed in the end, so they are not sent at all.
    expect("adapter_config" in onUpdate.mock.calls[0]![0]).toBe(false);
  });

  it("a failed save keeps everything that was typed", async () => {
    const user = userEvent.setup();
    const onCreate = vi.fn().mockRejectedValue(new Error("adapter_config.url: required for an http agent"));
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={onCreate} />);
    await user.type(screen.getByLabelText("Name"), "Web");
    await user.type(screen.getByLabelText("What it does"), "Agent");
    await pickKind("process");
    await user.type(screen.getByLabelText("Command"), "/bin/agent");
    await openOther();
    await user.click(screen.getByRole("button", { name: "Add variable" }));
    await user.type(screen.getByLabelText("Variable name 1"), "API_KEY");
    await user.type(screen.getByLabelText("Value 1"), SECRET);
    await user.type(screen.getByLabelText("Instructions"), "Be careful.");
    await user.click(screen.getByRole("button", { name: "Create agent" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("required for an http agent");
    expect(screen.getByLabelText("Name")).toHaveValue("Web");
    expect(screen.getByLabelText("Runs on")).toHaveValue("process");
    expect(screen.getByLabelText("Command")).toHaveValue("/bin/agent");
    expect(screen.getByLabelText("Variable name 1")).toHaveValue("API_KEY");
    expect(screen.getByLabelText("Value 1")).toHaveValue(SECRET);
    expect(screen.getByLabelText("Instructions")).toHaveValue("Be careful.");
  });

  it("asks before changing what a saved agent runs on, and its settings do not carry over", async () => {
    const user = userEvent.setup();
    const onUpdate = vi.fn().mockResolvedValue(undefined);
    const saved: Agent = {
      ...WORKER,
      adapter: "process",
      adapter_config: { command: "/bin/agent", env: { TOKEN: { set: true } } },
    };
    render(<AgentForm companyId="comp-1" agents={[]} agent={saved} onUpdate={onUpdate} />);
    await openOther();

    await pickKind("codex");
    const dialog = await screen.findByRole("dialog", { name: "Change what Ada runs on?" });
    expect(dialog).toHaveTextContent(/do not carry over/);
    await user.click(within(dialog).getByRole("button", { name: "Keep Process" }));
    expect(screen.getByLabelText("Runs on")).toHaveValue("process");
    expect(screen.getByLabelText("Command")).toHaveValue("/bin/agent");

    await pickKind("codex");
    await user.click(
      within(await screen.findByRole("dialog", { name: "Change what Ada runs on?" })).getByRole(
        "button",
        { name: "Change to Codex" },
      ),
    );
    expect(screen.getByLabelText("Runs on")).toHaveValue("codex");
    expect(screen.getByLabelText("Command")).toHaveValue("");
    expect(screen.queryByText("TOKEN")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect(onUpdate).toHaveBeenCalledWith(
      expect.objectContaining({ adapter: "codex", adapter_config: {} }),
    );

    // Going back to the saved kind restores what was saved, without asking.
    await pickKind("process");
    expect(screen.queryByRole("dialog", { name: /Change what/ })).toBeNull();
    expect(screen.getByLabelText("Command")).toHaveValue("/bin/agent");
    expect(screen.getByText("TOKEN")).toBeInTheDocument();
  });

  describe("a kind that has no adapter yet", () => {
    // Every kind has an adapter today: Cursor stands in for the next one.
    withoutAdapter("cursor");

    it("is not offered, and an agent saved with it is shown as it is", () => {
      const old: Agent = { ...WORKER, adapter: "cursor", adapter_config: { command: "cursor-agent" } };
      render(<AgentForm companyId="comp-1" agents={[]} agent={old} onUpdate={vi.fn()} />);
      const options = Array.from(
        screen.getByLabelText("Runs on").querySelectorAll("option:not([disabled])"),
      ).map((option) => (option as HTMLOptionElement).value);
      expect(options).toEqual(["claude_code", "codex", "opencode", "pi", "http", "process"]);
    });

    it("shows an agent of a kind with no adapter as it is and leaves its settings alone", async () => {
      const user = userEvent.setup();
      const onUpdate = vi.fn().mockResolvedValue(undefined);
      const old: Agent = { ...WORKER, adapter: "cursor", adapter_config: { command: "cursor-agent" } };
      render(<AgentForm companyId="comp-1" agents={[]} agent={old} onUpdate={onUpdate} />);
      await openOther();
      expect(screen.getByLabelText("Runs on")).toHaveValue("cursor");
      expect(screen.getByText("Cursor (not available yet)")).toBeInTheDocument();
      expect(screen.getByText(/Cursor is not available yet, so this agent cannot run/)).toBeInTheDocument();
      expect(screen.queryByLabelText("Command")).toBeNull();

      await user.clear(screen.getByLabelText("What it does"));
      await user.type(screen.getByLabelText("What it does"), "Lead");
      await user.click(screen.getByRole("button", { name: "Save changes" }));
      const sent = onUpdate.mock.calls[0]![0];
      expect(sent.title).toBe("Lead");
      expect("adapter" in sent).toBe(false);
      expect("adapter_config" in sent).toBe(false);

      // It can still be moved to a kind that exists.
      await pickKind("codex");
      await user.click(
        within(await screen.findByRole("dialog", { name: "Change what Ada runs on?" })).getByRole(
          "button",
          { name: "Change to Codex" },
        ),
      );
      await user.click(screen.getByRole("button", { name: "Save changes" }));
      expect(onUpdate.mock.calls[1]![0]).toEqual(
        expect.objectContaining({ adapter: "codex", adapter_config: {} }),
      );
    });

    it("shows the saved command and model of an agent whose kind has no adapter, read-only", () => {
      const old: Agent = {
        ...WORKER,
        adapter: "cursor",
        adapter_config: { command: "cursor-agent", model: "some-model" },
      };
      render(<AgentForm companyId="comp-1" agents={[]} agent={old} onUpdate={vi.fn()} />);
      const saved = screen.getByTestId("unavailable-settings");
      expect(saved).toHaveTextContent("cursor-agent");
      expect(saved).toHaveTextContent("some-model");
      expect(within(saved).queryAllByRole("textbox")).toHaveLength(0);
    });
  });


  it("prevents selecting self or descendants as manager, and a save that leaves the settings alone does not send them", async () => {
    const user = userEvent.setup();
    const onUpdate = vi.fn().mockResolvedValue(undefined);
    render(
      <AgentForm
        companyId="comp-1"
        agents={[BOSS, WORKER, JUNIOR]}
        agent={BOSS}
        onUpdate={onUpdate}
      />,
    );
    const options = Array.from(
      screen.getByLabelText("Reports to").querySelectorAll("option"),
    ).map((opt) => opt.value);
    expect(options).toEqual([""]);

    await openOther();
    await user.clear(screen.getByLabelText("Heartbeat (seconds)"));
    await user.selectOptions(screen.getByLabelText("Status"), "paused");
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect(onUpdate).toHaveBeenCalledWith({
      company_id: "comp-1",
      agent_id: "a-boss",
      name: "Grace",
      title: "VP Engineering",
      reports_to: null,
      status: "paused",
      trust: "trusted",
      heartbeat_interval_s: null,
      instructions: "Lead the team.",
    });
  });

  const PROC: Agent = {
    ...WORKER,
    adapter: "process",
    adapter_config: { command: "/bin/agent", env: { TOKEN: { set: true } } },
  };

  it("a rename sends no settings, so a stale form cannot undo another device's change", async () => {
    const user = userEvent.setup();
    const onUpdate = vi.fn().mockResolvedValue(undefined);
    render(<AgentForm companyId="comp-1" agents={[]} agent={PROC} onUpdate={onUpdate} />);
    await user.clear(screen.getByLabelText("Name"));
    await user.type(screen.getByLabelText("Name"), "Renamed");
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    const sent = onUpdate.mock.calls[0]![0];
    expect(sent.name).toBe("Renamed");
    expect("adapter" in sent).toBe(false);
    expect("adapter_config" in sent).toBe(false);

    // Touching a setting sends all of them, with the adapter.
    await user.type(screen.getByLabelText("Command"), "2");
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect(onUpdate.mock.calls[1]![0]).toEqual(
      expect.objectContaining({
        adapter: "process",
        adapter_config: { command: "/bin/agent2", env: { TOKEN: { set: true } } },
      }),
    );
  });

  it("when a kept value is gone on the server it says so and loads the saved settings again, keeping the rest", async () => {
    const user = userEvent.setup();
    const onUpdate = vi
      .fn()
      .mockRejectedValueOnce(new Error("adapter_config.env.TOKEN: there is no saved value to keep"))
      .mockResolvedValue(undefined);
    const fresh: Agent = {
      ...PROC,
      adapter_config: { command: "/bin/other", env: { OTHER: { set: true } } },
    };
    const onReload = vi.fn().mockResolvedValue(fresh);
    render(
      <AgentForm companyId="comp-1" agents={[]} agent={PROC} onUpdate={onUpdate} onReload={onReload} />,
    );
    await user.clear(screen.getByLabelText("What it does"));
    await user.type(screen.getByLabelText("What it does"), "Typed title");
    await user.type(screen.getByLabelText("Command"), "2");
    await openOther();
    await user.click(screen.getByRole("button", { name: "Save changes" }));

    expect(await screen.findByText(/settings changed on another device/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Load saved settings" }));
    expect(onReload).toHaveBeenCalledOnce();
    expect(screen.queryByText(/settings changed on another device/)).toBeNull();
    // The settings are the saved ones now; what was typed elsewhere stays.
    expect(screen.getByLabelText("Command")).toHaveValue("/bin/other");
    expect(screen.getByText("OTHER")).toBeInTheDocument();
    expect(screen.queryByText("TOKEN")).toBeNull();
    expect(screen.getByLabelText("What it does")).toHaveValue("Typed title");
    // Saving now with only the title does not touch them.
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    const sent = onUpdate.mock.calls[1]![0];
    expect(sent.title).toBe("Typed title");
    expect("adapter_config" in sent).toBe(false);
  });

  it("warns under a value shorter than 8 characters and promises nothing about run output", async () => {
    const user = userEvent.setup();
    render(<AgentForm companyId="comp-1" agents={[]} agent={PROC} onUpdate={vi.fn()} />);
    await openOther();
    const group = screen.getByRole("group", { name: "Environment" });
    expect(group).toHaveTextContent("A saved value is never shown again in this app.");
    expect(group).not.toHaveTextContent(/output|log/i);
    expect(screen.queryByTestId("short-value-hint")).toBeNull();

    await user.click(screen.getByRole("button", { name: "Add variable" }));
    await user.type(screen.getByLabelText("Variable name 2"), "SHORT");
    await user.type(screen.getByLabelText("Value 2"), "1234567");
    const hint = screen.getByTestId("short-value-hint");
    expect(hint).toHaveTextContent(/shorter than 8 characters/);
    expect(hint).toHaveTextContent(/stays private in this app/);
    expect(hint).toHaveTextContent(/cannot remove it from what the agent prints/);
    await user.type(screen.getByLabelText("Value 2"), "8");
    expect(screen.queryByTestId("short-value-hint")).toBeNull();

    // A replacement counts the same way.
    await user.click(screen.getByRole("button", { name: "Replace TOKEN" }));
    await user.type(screen.getByLabelText("New value for TOKEN"), "abc");
    expect(screen.getByTestId("short-value-hint")).toBeInTheDocument();
  });

  it("keeps password managers away from the value fields", async () => {
    const user = userEvent.setup();
    render(<AgentForm companyId="comp-1" agents={[]} agent={PROC} onUpdate={vi.fn()} />);
    await openOther();
    await user.click(screen.getByRole("button", { name: "Add variable" }));
    await user.click(screen.getByRole("button", { name: "Replace TOKEN" }));
    for (const field of [screen.getByLabelText("Value 2"), screen.getByLabelText("New value for TOKEN")]) {
      expect(field).toHaveAttribute("type", "password");
      expect(field).toHaveAttribute("autocomplete", "new-password");
      expect(field).toHaveAttribute("data-1p-ignore");
      expect(field).toHaveAttribute("data-lpignore", "true");
    }
  });

  it("the address hint says it is not a secret", async () => {
    const user = userEvent.setup();
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={vi.fn()} />);
    await pickKind("http");
    const hint = screen.getByText(/shown on every paired device and is not a secret/);
    expect(hint).toHaveTextContent(/headers below, not in the address or its query/);
    void user;
  });


  it("rows named like parts of an object are ordinary rows, and two headers that differ only by case are refused", async () => {
    const user = userEvent.setup();
    const onCreate = vi.fn().mockResolvedValue(undefined);
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={onCreate} />);
    await user.type(screen.getByLabelText("Name"), "Proc");
    await user.type(screen.getByLabelText("What it does"), "Runner");
    await pickKind("process");
    await user.type(screen.getByLabelText("Command"), "/bin/agent");
    await openOther();
    for (const [index, name] of ["constructor", "toString", "__proto__"].entries()) {
      await user.click(screen.getByRole("button", { name: "Add variable" }));
      await user.type(screen.getByLabelText(`Variable name ${index + 1}`), name);
      await user.type(screen.getByLabelText(`Value ${index + 1}`), `value-${index}`);
    }
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(screen.queryByRole("alert")).toBeNull();
    const env = onCreate.mock.calls[0]![0].adapter_config.env;
    expect(Object.keys(env)).toEqual(["constructor", "toString", "__proto__"]);
    expect(Object.hasOwn(env, "__proto__")).toBe(true);
    expect(env.__proto__).toBe("value-2");

    await pickKind("http");
    await user.type(screen.getByLabelText("Address"), "https://agent.test/run");
    await user.click(screen.getByRole("button", { name: "Add header" }));
    await user.type(screen.getByLabelText("Header name 1", { exact: true }), "Authorization");
    await user.type(screen.getByLabelText("Value 1", { exact: true }), "aaa");
    await user.click(screen.getByRole("button", { name: "Add header" }));
    await user.type(screen.getByLabelText("Header name 2", { exact: true }), "authorization");
    await user.type(screen.getByLabelText("Value 2", { exact: true }), "bbb");
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "“Authorization” and “authorization” are the same header",
    );
    expect(onCreate).toHaveBeenCalledTimes(1);
  });
});

describe("Works on its own (plan/14)", () => {
  it("is offered only when the computer knows it and the agent reports to the owner", async () => {
    const user = userEvent.setup();
    const { rerender } = render(<AgentForm companyId="comp-1" agents={[BOSS]} onCreate={vi.fn()} />);
    expect(screen.queryByLabelText("Works on its own")).toBeNull();

    rerender(<AgentForm companyId="comp-1" agents={[BOSS]} onCreate={vi.fn()} canWorkOnItsOwn />);
    expect(screen.getByLabelText("Works on its own")).not.toBeChecked();
    await user.selectOptions(screen.getByLabelText("Reports to"), "a-boss");
    expect(screen.queryByLabelText("Works on its own")).toBeNull();
  });

  it("creates an agent that works on its own", async () => {
    const user = userEvent.setup();
    const onCreate = vi.fn().mockResolvedValue(undefined);
    render(<AgentForm companyId="comp-1" agents={[BOSS]} onCreate={onCreate} canWorkOnItsOwn />);
    await user.type(screen.getByLabelText("Name"), "Sol");
    await user.type(screen.getByLabelText("What it does"), "Assistant");
    await user.click(screen.getByLabelText("Works on its own"));
    expect(screen.getByText(/with a memory of its own/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    const sent = onCreate.mock.calls[0]![0];
    expect(sent.independent).toBe(true);
    expect("reports_to" in sent).toBe(false);
  });

  it("switches it off on save, and offers nobody on its own as a manager", async () => {
    const user = userEvent.setup();
    const onUpdate = vi.fn().mockResolvedValue(undefined);
    const sol: Agent = { ...BOSS, id: "a-sol", name: "Sol", independent: true };
    render(
      <AgentForm companyId="comp-1" agents={[sol, WORKER]} agent={sol} onUpdate={onUpdate} canWorkOnItsOwn />,
    );
    const options = Array.from(screen.getByLabelText("Reports to").querySelectorAll("option")).map(
      (o) => o.value,
    );
    expect(options).toEqual(["", "a-worker"]);
    expect(screen.getByLabelText("Works on its own")).toBeChecked();
    await user.click(screen.getByLabelText("Works on its own"));
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect(onUpdate.mock.calls[0]![0].independent).toBe(false);
  });

  it("a team agent's form never offers an agent on its own as a manager", () => {
    const sol: Agent = { ...BOSS, id: "a-sol", name: "Sol", independent: true };
    render(<AgentForm companyId="comp-1" agents={[sol, BOSS]} agent={WORKER} onUpdate={vi.fn()} />);
    const options = Array.from(screen.getByLabelText("Reports to").querySelectorAll("option")).map(
      (o) => o.value,
    );
    expect(options).toEqual(["", "a-boss"]);
  });

  it("an older computer is never sent the field", async () => {
    const user = userEvent.setup();
    const onUpdate = vi.fn().mockResolvedValue(undefined);
    render(<AgentForm companyId="comp-1" agents={[]} agent={BOSS} onUpdate={onUpdate} />);
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect("independent" in onUpdate.mock.calls[0]![0]).toBe(false);
  });
});

describe("Other settings (the one disclosure)", () => {
  const BUSY: Agent = {
    ...WORKER,
    reports_to: null,
    adapter_config: { model: "opus", max_turns: 40, env: { KEEP: { set: true }, ALSO: { set: true } } },
    status: "paused",
    trust: "low",
    heartbeat_interval_s: 300,
  };

  it("is closed on create: only who it is, what runs it, who it reports to and its instructions show", async () => {
    const user = userEvent.setup();
    render(<AgentForm companyId="comp-1" agents={[BOSS]} onCreate={vi.fn()} canWorkOnItsOwn />);
    const toggle = screen.getByRole("button", { name: "Other settings" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    for (const shown of ["Name", "What it does", "Runs on", "Reports to", "Works on its own", "Instructions"]) {
      expect(screen.getByLabelText(shown)).toBeInTheDocument();
    }
    for (const hidden of ["Command", "Model", "Permission mode", "Memory trust", "Heartbeat (seconds)", "Status"]) {
      expect(screen.queryByLabelText(hidden)).toBeNull();
    }
    expect(screen.queryByRole("group", { name: "Environment" })).toBeNull();
    // One filled button.
    expect(document.querySelectorAll(".btn-main")).toHaveLength(1);

    await user.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByLabelText("Command")).toBeInTheDocument();
    expect(screen.getByLabelText("Memory trust")).toHaveValue("trusted");
    expect(screen.getByRole("group", { name: "Environment" })).toBeInTheDocument();
    // No status for an agent that does not exist yet.
    expect(screen.queryByLabelText("Status")).toBeNull();
  });

  it("keeps what was typed inside it when it is closed, and says what is set on its closed line", async () => {
    const user = userEvent.setup();
    const onCreate = vi.fn().mockResolvedValue(undefined);
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={onCreate} />);
    await user.type(screen.getByLabelText("Name"), "Ada");
    await user.type(screen.getByLabelText("What it does"), "Engineer");
    const toggle = screen.getByTestId("agent-form-more");
    expect(toggle).toHaveTextContent(/^Other settings$/);
    await user.click(toggle);
    await user.type(screen.getByLabelText("Model"), "sonnet");
    await user.selectOptions(screen.getByLabelText("Memory trust"), "low");
    await user.type(screen.getByLabelText("Heartbeat (seconds)"), "600");
    await user.click(screen.getByRole("button", { name: "Add variable" }));
    await user.type(screen.getByLabelText("Variable name 1"), "API_KEY");
    await user.type(screen.getByLabelText("Value 1"), SECRET);
    await user.click(toggle);
    expect(screen.queryByLabelText("Model")).toBeNull();
    expect(toggle).toHaveTextContent("Low trust · Heartbeat 600 s · 1 variable · 1 setting");
    // The typed value is never part of the line.
    expect(toggle.textContent).not.toContain(SECRET);

    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(onCreate).toHaveBeenCalledWith(
      expect.objectContaining({
        adapter_config: { model: "sonnet", env: { API_KEY: SECRET } },
        trust: "low",
        heartbeat_interval_s: 600,
      }),
    );
  });

  it("is closed on edit too, and its line says what a closed box would hide", async () => {
    const user = userEvent.setup();
    const onUpdate = vi.fn().mockResolvedValue(undefined);
    render(<AgentForm companyId="comp-1" agents={[]} agent={BUSY} onUpdate={onUpdate} />);
    const toggle = screen.getByTestId("agent-form-more");
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(toggle).toHaveTextContent("Paused · Low trust · Heartbeat 300 s · 2 variables · 2 settings");
    // Opening it is not a change: a save sends no settings.
    await user.click(toggle);
    expect(screen.getByLabelText("Status")).toHaveValue("paused");
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect("adapter_config" in onUpdate.mock.calls[0]![0]).toBe(false);
  });

  it("keeps a required setting outside it", async () => {
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={vi.fn()} />);
    await pickKind("http");
    expect(screen.getByTestId("agent-form-more")).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByLabelText("Address")).toBeInTheDocument();
    await pickKind("process");
    expect(screen.getByLabelText("Command")).toBeInTheDocument();
  });

  it("opens for a mistake inside it: a heartbeat, a setting, a list row, and what the computer refuses", async () => {
    const user = userEvent.setup();
    const onCreate = vi
      .fn()
      .mockRejectedValueOnce(new Error("adapter_config.model: not a model"))
      .mockResolvedValue(undefined);
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={onCreate} />);
    await user.type(screen.getByLabelText("Name"), "Ada");
    await user.type(screen.getByLabelText("What it does"), "Engineer");
    const toggle = screen.getByTestId("agent-form-more");
    const close = async () => {
      await user.click(toggle);
      expect(toggle).toHaveAttribute("aria-expanded", "false");
    };

    // A heartbeat that is not a number of seconds.
    await user.click(toggle);
    await user.type(screen.getByLabelText("Heartbeat (seconds)"), "0");
    await close();
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Heartbeat interval must be a positive whole number");
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    await user.clear(screen.getByLabelText("Heartbeat (seconds)"));

    // A setting of the tool.
    await user.type(screen.getByLabelText("Maximum turns"), "-2");
    await close();
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Maximum turns must be a positive whole number.");
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    await user.clear(screen.getByLabelText("Maximum turns"));

    // A row of the list with a name and no value.
    await user.click(screen.getByRole("button", { name: "Add variable" }));
    await user.type(screen.getByLabelText("Variable name 1"), "API_KEY");
    await close();
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("API_KEY needs a value.");
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    await user.type(screen.getByLabelText("Value 1"), SECRET);
    expect(onCreate).not.toHaveBeenCalled();

    // What the computer refuses about the settings.
    await close();
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("adapter_config.model: not a model");
    expect(toggle).toHaveAttribute("aria-expanded", "true");
  });

  it("stays closed for a mistake outside it", async () => {
    const user = userEvent.setup();
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={vi.fn()} />);
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Name is required.");
    expect(screen.getByLabelText("Name")).toHaveFocus();
    await user.type(screen.getByLabelText("Name"), "Web");
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Say what it does in a few words.");
    await user.type(screen.getByLabelText("What it does"), "Agent");
    await pickKind("http");
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Address is required.");
    expect(screen.getByTestId("agent-form-more")).toHaveAttribute("aria-expanded", "false");
  });

  it("stays as it is when what runs the agent changes", async () => {
    const user = userEvent.setup();
    render(<AgentForm companyId="comp-1" agents={[]} onCreate={vi.fn()} />);
    await user.click(screen.getByTestId("agent-form-more"));
    await pickKind("codex");
    expect(screen.getByTestId("agent-form-more")).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByLabelText("Sandbox")).toBeInTheDocument();
  });
});
