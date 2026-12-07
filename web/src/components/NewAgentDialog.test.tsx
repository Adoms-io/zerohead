import { cleanup, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { Agent, HarnessInfo } from "../api/types";
import { AgentDetailPage } from "../pages/AgentDetailPage";
import { AgentsPage } from "../pages/AgentsPage";
import { HomePage } from "../pages/HomePage";
import { ADA, COMPANY, NEVER_ANSWERED, renderInShell } from "../test/harness";

const ROUTES = [
  { index: true, element: <HomePage /> },
  { path: "agents", element: <AgentsPage /> },
  { path: "agents/:agentId", element: <AgentDetailPage /> },
  { path: "settings/agent-tools", element: <div>Agent tools screen</div> },
];

const BO: Agent = {
  ...ADA,
  id: "agent-2",
  name: "Bo",
  title: "Product Designer",
  reports_to: ADA.id,
};

function harness(
  name: HarnessInfo["harness"],
  label: string,
  state: HarnessInfo["state"],
  extra: Partial<HarnessInfo> = {},
): HarnessInfo {
  return {
    harness: name,
    label,
    program: name === "claude_code" ? "claude" : name,
    state,
    version: state === "connected" ? "1.2.3" : null,
    check: state === "connected" ? { version: "1.2.3", sign_in: "signed_in", checked_at: 1 } : null,
    install: { command: "curl ...", vendor_url: "https://example.test", supported: true, run: null },
    ...extra,
  };
}

const TWO_CONNECTED = [
  harness("claude_code", "Claude Code", "connected"),
  harness("codex", "Codex", "connected"),
  harness("cursor", "Cursor", "not_connected"),
  harness("opencode", "OpenCode", "not_installed"),
  harness("pi", "Pi", "not_installed"),
];

const ONE_CONNECTED = [
  harness("claude_code", "Claude Code", "connected"),
  harness("codex", "Codex", "not_installed"),
];

const NONE_CONNECTED = [
  harness("claude_code", "Claude Code", "not_connected"),
  harness("codex", "Codex", "not_installed"),
];

describe("NewAgentDialog: the New agent sheet", () => {
  const CREATED: Agent = {
    ...ADA,
    id: "agent-3",
    name: "Cy",
    title: "Writes backend tests",
    reports_to: null,
    adapter: "codex",
  };

  async function openSheet(options: {
    agents?: Agent[];
    harnesses?: HarnessInfo[];
    level?: number;
    create?: (params: Record<string, unknown>) => unknown;
  }) {
    const user = userEvent.setup();
    const sent: Record<string, unknown>[] = [];
    let created: Agent = CREATED;
    const rendered = await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: options.level ?? 10,
      handlers: {
        "agents.list": () => ({ agents: options.agents ?? [ADA, BO] }),
        "agents.get": () => ({ agent: created }),
        "harness.list": () => ({ harnesses: options.harnesses ?? TWO_CONNECTED }),
        "agents.create": (params) => {
          sent.push(params);
          if (options.create) return options.create(params);
          created = { ...CREATED, independent: params.independent === true };
          return { agent: created };
        },
      },
    });
    await user.click(await screen.findByRole("button", { name: "New agent" }));
    const sheet = await screen.findByRole("dialog", { name: "New agent" });
    return { user, sent, sheet, ...rendered };
  }

  it("is one small sheet: name, a line, the tool chips, Reports to You, More settings and Create", async () => {
    const { user, sheet } = await openSheet({});
    expect(sheet).not.toHaveAttribute("data-fullscreen");
    expect(within(sheet).getByLabelText("Name")).toHaveFocus();
    expect(within(sheet).getByLabelText("Name")).toHaveAttribute("placeholder", "Name");
    expect(within(sheet).getByLabelText("What it does")).toHaveAttribute(
      "placeholder",
      "What it does, in a few words",
    );
    // No step bars, no Cancel, Back or Next.
    for (const gone of ["Cancel", "Back", "Next", "Done"]) {
      expect(within(sheet).queryByRole("button", { name: gone })).toBeNull();
    }
    expect(within(sheet).queryByText(/of 3/)).toBeNull();
    expect(within(sheet).getByRole("button", { name: "More settings" })).toBeInTheDocument();
    const create = within(sheet).getByRole("button", { name: "Create" });
    expect(create).toBeDisabled();

    // The face follows the name.
    await user.type(within(sheet).getByLabelText("Name"), "cy");
    expect(sheet.querySelector(".face")).toHaveTextContent("C");
    expect(create).toBeDisabled();
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    expect(create).toBeEnabled();

    // The tool chips: connected tools only, the first chosen, with its limit under them.
    const chips = within(sheet).getByRole("radiogroup", { name: "Runs on" });
    expect(within(chips).getAllByRole("radio")).toHaveLength(2);
    const claude = within(chips).getByRole("radio", { name: "Claude Code" });
    const codex = within(chips).getByRole("radio", { name: "Codex" });
    expect(claude).toHaveAttribute("aria-checked", "true");
    expect(within(sheet).getByTestId("limit-note")).toHaveTextContent(/five-hour and seven-day/);
    await user.click(codex);
    expect(codex).toHaveAttribute("aria-checked", "true");
    expect(within(sheet).getByTestId("limit-note")).toHaveTextContent(/Codex reports no price/);
    // Arrow keys move the choice.
    codex.focus();
    await user.keyboard("{ArrowLeft}");
    expect(claude).toHaveAttribute("aria-checked", "true");
    expect(claude).toHaveFocus();

    // Reports to You by default, and the switch under it, off.
    expect(within(sheet).getByRole("button", { name: /Reports to You/ })).toBeInTheDocument();
    expect(within(sheet).getByRole("switch", { name: /Works on its own/ })).toHaveAttribute(
      "aria-checked",
      "false",
    );
  });

  it("creates with one agents.create {introduce: true}, closes and opens the new agent's page", async () => {
    const { user, sent, sheet, router } = await openSheet({});
    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    await user.click(within(sheet).getByRole("radio", { name: "Codex" }));
    await user.click(within(sheet).getByRole("button", { name: "Create" }));

    await waitFor(() => expect(router.state.location.pathname).toBe("/agents/agent-3"));
    expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull();
    expect(screen.queryByRole("dialog", { name: /Discard/ })).toBeNull();
    expect(sent).toEqual([
      {
        company_id: COMPANY.id,
        name: "Cy",
        title: "Writes backend tests",
        adapter: "codex",
        trust: "trusted",
        introduce: true,
      },
    ]);
    expect(
      await screen.findByText("Cy is reading company memory and writing its instructions."),
    ).toBeInTheDocument();
  });

  it("lists You, then the team in Reports to, never an archived agent or one on its own; the switch is only for You", async () => {
    const archived: Agent = { ...ADA, id: "agent-9", name: "Old", archived_at: 5 };
    const ownWay: Agent = { ...ADA, id: "agent-8", name: "Solo", independent: true };
    const { user, sent, sheet } = await openSheet({ agents: [ADA, BO, archived, ownWay] });

    await user.click(within(sheet).getByRole("button", { name: /Reports to You/ }));
    const menu = await screen.findByRole("menu");
    const items = within(menu).getAllByRole("menuitemradio");
    expect(items.map((i) => i.textContent?.trim())).toEqual(["You", "Ada", "Bo"]);
    expect(items[0]).toHaveAttribute("aria-checked", "true");
    await user.click(within(menu).getByRole("menuitemradio", { name: "Ada" }));

    expect(within(sheet).getByRole("button", { name: /Reports to Ada/ })).toBeInTheDocument();
    expect(within(sheet).queryByRole("switch")).toBeNull();

    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    await user.click(within(sheet).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ reports_to: ADA.id, introduce: true });
    expect(sent[0]).not.toHaveProperty("independent");
  });

  it("sends independent: true with introduce: true when Works on its own is on", async () => {
    const { user, sent, sheet } = await openSheet({});
    const toggle = within(sheet).getByRole("switch", { name: /Works on its own/ });
    await user.click(toggle);
    expect(toggle).toHaveAttribute("aria-checked", "true");
    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Keeps my week in order");
    await user.click(within(sheet).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ independent: true, introduce: true });
    expect(sent[0]).not.toHaveProperty("reports_to");
    expect(
      await screen.findByText("Cy is reading its own memory and writing its instructions."),
    ).toBeInTheDocument();
  });

  it("hides the switch on a computer below INDEPENDENT_API_LEVEL", async () => {
    const { user, sent, sheet } = await openSheet({ level: 9 });
    expect(within(sheet).queryByRole("switch")).toBeNull();
    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    await user.click(within(sheet).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).not.toHaveProperty("independent");
  });

  it("says 'Runs on Claude Code' with one tool, and 'Connect a tool first' with none while Create still works", async () => {
    const one = await openSheet({ harnesses: ONE_CONNECTED });
    expect(within(one.sheet).queryByRole("radiogroup")).toBeNull();
    expect(within(one.sheet).getByText("Runs on Claude Code")).toBeInTheDocument();
    expect(within(one.sheet).getByTestId("limit-note")).toHaveTextContent(/five-hour/);
    cleanup();

    const none = await openSheet({ harnesses: NONE_CONNECTED });
    const link = within(none.sheet).getByRole("link", { name: "Connect a tool first" });
    expect(link).toHaveAttribute("href", "/settings/agent-tools");
    expect(within(none.sheet).queryByTestId("limit-note")).toBeNull();
    await none.user.type(within(none.sheet).getByLabelText("Name"), "Cy");
    await none.user.type(within(none.sheet).getByLabelText("What it does"), "Writes backend tests");
    await none.user.click(within(none.sheet).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(none.sent).toHaveLength(1));
    expect(none.sent[0]).toMatchObject({ adapter: "claude_code", introduce: true });
  });

  it("creates on Enter only when both fields are filled", async () => {
    const { user, sent, sheet } = await openSheet({});
    await user.type(within(sheet).getByLabelText("Name"), "Cy{Enter}");
    expect(sent).toHaveLength(0);
    expect(screen.getByRole("dialog", { name: "New agent" })).toBeInTheDocument();
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests{Enter}");
    await waitFor(() => expect(sent).toHaveLength(1));
  });

  it("sends one agents.create per press, however often it is pressed", async () => {
    const { user, sent, sheet } = await openSheet({ create: () => NEVER_ANSWERED });
    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    const create = within(sheet).getByRole("button", { name: "Create" });
    await user.keyboard("{Enter}");
    await user.click(create);
    await user.click(create);
    await waitFor(() => expect(sent).toHaveLength(1));
    await new Promise((r) => setTimeout(r, 50));
    expect(sent).toHaveLength(1);
  });

  it("closes at once when nothing was typed, and asks 'Discard Cy?' when something was", async () => {
    const { user, sheet } = await openSheet({});
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull());
    expect(screen.queryByRole("dialog", { name: /Discard/ })).toBeNull();

    await user.click(screen.getByRole("button", { name: "New agent" }));
    const again = await screen.findByRole("dialog", { name: "New agent" });
    await user.type(within(again).getByLabelText("Name"), "Cy");
    await user.click(within(again).getByRole("button", { name: "Close" }));
    const ask = await screen.findByRole("dialog", { name: "Discard Cy?" });
    await user.click(within(ask).getByRole("button", { name: "Keep editing" }));
    expect(screen.getByRole("dialog", { name: "New agent" })).toBeInTheDocument();
    expect(within(again).getByLabelText("Name")).toHaveValue("Cy");

    await user.keyboard("{Escape}");
    const ask2 = await screen.findByRole("dialog", { name: "Discard Cy?" });
    await user.click(within(ask2).getByRole("button", { name: "Discard" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull());
    void sheet;
  });

  it("asks 'Discard this agent?' when only the line was typed", async () => {
    const { user, sheet } = await openSheet({});
    await user.type(within(sheet).getByLabelText("What it does"), "Writes tests");
    await user.keyboard("{Escape}");
    expect(await screen.findByRole("dialog", { name: "Discard this agent?" })).toBeInTheDocument();
  });

  it("More settings opens the full AgentForm sheet", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [] }),
        "harness.list": () => ({ harnesses: ONE_CONNECTED }),
      },
    });

    await user.click(await screen.findByRole("button", { name: "New agent" }));
    await user.click(await screen.findByRole("button", { name: "More settings" }));
    expect(await screen.findByLabelText("Adapter")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Create agent" })).toBeInTheDocument();
  });

  it("gates the dialog on API level 6 and keeps the sheet on an older computer", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 5,
      handlers: {
        "agents.list": () => ({ agents: [] }),
        "harness.list": () => ({ harnesses: ONE_CONNECTED }),
      },
    });

    await user.click(await screen.findByRole("button", { name: "New agent" }));
    expect(await screen.findByLabelText("Adapter")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Create agent" })).toBeInTheDocument();
    expect(screen.queryByRole("dialog", { name: "New agent" })).toHaveTextContent(/Configure/);
  });

  it("opens the dialog from the Setup sheet 'Add an agent' step", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [] }),
        "harness.list": () => ({ harnesses: ONE_CONNECTED }),
      },
    });

    const left = await screen.findByRole("button", { name: "4 setup steps left" });
    await user.click(left);
    const setup = await screen.findByRole("dialog", { name: "Setup" });
    const agentStep = within(setup).getByText("Add an agent").closest("li")!;
    await user.click(within(agentStep).getByRole("link", { name: "Go" }));

    expect(await screen.findByLabelText("What it does")).toBeInTheDocument();
  });

  it("opens the dialog from Home when there are no agents yet", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [] }),
        "harness.list": () => ({ harnesses: ONE_CONNECTED }),
      },
    });

    const main = screen.getByRole("main");
    await user.click(await within(main).findByRole("link", { name: "Team" }));
    expect(await screen.findByLabelText("What it does")).toBeInTheDocument();
  });

  it("shows 'Written by <name> on <date>' with Edit on the agent page and removes it after owner edit", async () => {
    const user = userEvent.setup();
    let currentAgent: Agent = {
      ...ADA,
      instructions: "Read memory first and keep PRs small.",
      instructions_author: `agent:${ADA.id}`,
      instructions_updated_at: Date.UTC(2026, 11, 2, 10, 0, 0),
    };

    await renderInShell({
      entry: `/agents/${ADA.id}`,
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [currentAgent] }),
        "agents.get": () => ({ agent: currentAgent }),
        "agents.update": (params) => {
          currentAgent = {
            ...currentAgent,
            instructions: String(params.instructions ?? currentAgent.instructions),
            instructions_author: "user",
            instructions_updated_at: Date.UTC(2026, 11, 2, 11, 0, 0),
          };
          return { agent: currentAgent };
        },
      },
    });

    const writtenLine = await screen.findByText(/Written by Ada on 2 December 2026/);
    expect(writtenLine).toBeInTheDocument();

    // Click Edit instructions under the Written by line to open the existing form.
    const instrSection = writtenLine.closest("[data-testid='agent-instructions']")!;
    await user.click(within(instrSection as HTMLElement).getByRole("button", { name: "Edit instructions" }));

    const field = await screen.findByLabelText("Instructions");
    await user.clear(field);
    await user.type(field, "Owner-written instructions.");
    await user.click(screen.getByRole("button", { name: "Save changes" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await screen.findByText("Owner-written instructions.")).toBeInTheDocument();
    expect(screen.queryByText(/Written by Ada/)).toBeNull();
  });
});
