import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { Agent, HarnessInfo } from "../api/types";
import { AgentDetailPage } from "../pages/AgentDetailPage";
import { AgentsPage } from "../pages/AgentsPage";
import { HomePage } from "../pages/HomePage";
import { ADA, renderInShell } from "../test/harness";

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

describe("NewAgentDialog and agent onboarding", () => {
  it("walks all three steps, defaults reports_to to the first root, and creates with introduce: true", async () => {
    const user = userEvent.setup();
    const sent: Record<string, unknown>[] = [];
    const created: Agent = {
      ...ADA,
      id: "agent-3",
      name: "Cy",
      title: "Writes backend tests",
      reports_to: ADA.id,
      adapter: "codex",
    };

    const { router } = await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [ADA, BO] }),
        "agents.get": () => ({ agent: created }),
        "harness.list": () => ({ harnesses: TWO_CONNECTED }),
        "agents.create": (params) => {
          sent.push(params);
          return { agent: created };
        },
      },
    });

    await user.click(await screen.findByRole("button", { name: "New agent" }));
    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveAttribute("data-fullscreen", "true");
    expect(within(dialog).getByRole("heading", { name: "What should it do?" })).toBeInTheDocument();
    expect(within(dialog).getByText("1 of 3")).toBeInTheDocument();
    expect(within(dialog).getByTestId("onboard-progress")).toHaveAttribute("data-progress", "1/3");
    expect(within(dialog).getByRole("button", { name: "More settings" })).toBeInTheDocument();
    expect(within(dialog).getByLabelText("Name")).toHaveFocus();

    await user.type(within(dialog).getByLabelText("Name"), "Cy");
    await user.type(within(dialog).getByLabelText("What it does"), "Writes backend tests");
    await user.click(within(dialog).getByRole("button", { name: "Next" }));

    // Step 2: square icon cards in an accessible radiogroup (no HTTP or process, no radio inputs).
    expect(within(dialog).getByRole("heading", { name: "Which tool runs it?" })).toBeInTheDocument();
    expect(within(dialog).getByText("2 of 3")).toBeInTheDocument();
    expect(within(dialog).getByTestId("onboard-progress")).toHaveAttribute("data-progress", "2/3");
    const group = within(dialog).getByRole("radiogroup", { name: "Which tool runs it?" });
    expect(group.querySelector('input[type="radio"]')).toBeNull();
    const claudeCard = within(group).getByRole("radio", { name: "Claude Code" });
    const codexCard = within(group).getByRole("radio", { name: "Codex" });
    expect(claudeCard).toHaveAttribute("aria-checked", "true");
    expect(claudeCard).toHaveAttribute("data-selected", "true");
    expect(codexCard).toHaveAttribute("aria-checked", "false");
    expect(claudeCard.querySelector("svg[aria-hidden='true']")).not.toBeNull();
    expect(within(group).queryByText("Cursor")).toBeNull();
    expect(within(group).queryByText("HTTP")).toBeNull();
    expect(within(group).queryByText("Process")).toBeNull();
    // Description line sits below the grid for the selected tool only, not inside the card.
    expect(claudeCard.textContent).toBe("Claude Code");
    expect(within(dialog).getByTestId("onboard-tool-status")).toHaveTextContent(/Connected/);

    // Arrow keys move the selection and focus; Space and Enter pick a card.
    claudeCard.focus();
    await user.keyboard("{ArrowRight}");
    expect(codexCard).toHaveAttribute("aria-checked", "true");
    expect(codexCard).toHaveAttribute("data-selected", "true");
    expect(codexCard).toHaveFocus();
    await user.keyboard("{ArrowLeft}");
    expect(claudeCard).toHaveAttribute("aria-checked", "true");
    expect(claudeCard).toHaveFocus();
    await user.keyboard("{ArrowDown}");
    expect(codexCard).toHaveAttribute("aria-checked", "true");
    await user.keyboard(" ");
    expect(codexCard).toHaveAttribute("aria-checked", "true");
    await user.keyboard("{Enter}");
    expect(codexCard).toHaveAttribute("aria-checked", "true");
    // Pressing Enter on the card picks it and does not skip past step 2.
    expect(within(dialog).getByRole("heading", { name: "Which tool runs it?" })).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Next" }));

    // Step 3: reports to, defaulting to the first root (Ada).
    expect(within(dialog).getByRole("heading", { name: "Who does it report to?" })).toBeInTheDocument();
    expect(within(dialog).getByText("3 of 3")).toBeInTheDocument();
    expect(within(dialog).getByTestId("onboard-progress")).toHaveAttribute("data-progress", "3/3");
    expect(within(dialog).getByRole("radio", { name: /Ada/ })).toBeChecked();
    expect(within(dialog).getByRole("radio", { name: /Bo/ })).not.toBeChecked();
    expect(
      within(dialog).getByText(/reading your company's memory and writing its own instructions/i),
    ).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      company_id: "comp-1",
      name: "Cy",
      title: "Writes backend tests",
      reports_to: ADA.id,
      adapter: "codex",
      trust: "trusted",
      introduce: true,
    });
    expect("adapter_config" in sent[0]!).toBe(false);
    expect("heartbeat_interval_s" in sent[0]!).toBe(false);
    expect("instructions" in sent[0]!).toBe(false);

    // Meet screen after Create: working face, plain line, Open Cy and Done.
    expect(await within(dialog).findByRole("heading", { name: "Meet Cy" })).toBeInTheDocument();
    expect(within(dialog).getByTestId("onboard-progress")).toHaveAttribute("data-progress", "done");
    expect(
      within(dialog).getByText("It starts by reading your company's memory and writing its own instructions."),
    ).toBeInTheDocument();
    expect(dialog.querySelector(".face[data-ring='working']")).not.toBeNull();
    expect(within(dialog).getByRole("button", { name: "Done" })).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Open Cy" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(router.state.location.pathname).toBe("/agents/agent-3"));
  });

  it("skips step 2 when exactly one tool is connected and skips step 3 when there are no agents", async () => {
    const user = userEvent.setup();
    const sent: Record<string, unknown>[] = [];

    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [] }),
        "harness.list": () => ({ harnesses: ONE_CONNECTED }),
        "agents.create": (params) => {
          sent.push(params);
          return { agent: { ...ADA, name: String(params.name), title: String(params.title) } };
        },
      },
    });

    await user.click(await screen.findByRole("button", { name: "New agent" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByRole("heading", { name: "What should it do?" })).toBeInTheDocument();
    expect(within(dialog).getByText("1 of 1")).toBeInTheDocument();
    expect(
      within(dialog).getByText(/reading your company's memory and writing its own instructions/i),
    ).toBeInTheDocument();

    await user.type(within(dialog).getByLabelText("Name"), "Ada");
    await user.type(within(dialog).getByLabelText("What it does"), "Builds the product");
    await user.click(within(dialog).getByRole("button", { name: "Create" }));

    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      company_id: "comp-1",
      name: "Ada",
      title: "Builds the product",
      adapter: "claude_code",
      trust: "trusted",
      introduce: true,
    });
    expect(await within(dialog).findByRole("heading", { name: "Meet Ada" })).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("marks reduced motion on the flow and switches steps at once under prefers-reduced-motion", async () => {
    const origMatchMedia = window.matchMedia;
    window.matchMedia = ((query: string) => ({
      matches: query === "(prefers-reduced-motion: reduce)",
      media: query,
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => false,
    })) as typeof window.matchMedia;
    try {
      const user = userEvent.setup();
      await renderInShell({
        entry: "/agents",
        routes: ROUTES,
        serverApiLevel: 6,
        handlers: {
          "agents.list": () => ({ agents: [ADA] }),
          "harness.list": () => ({ harnesses: TWO_CONNECTED }),
        },
      });

      await user.click(await screen.findByRole("button", { name: "New agent" }));
      const dialog = await screen.findByRole("dialog");
      expect(dialog).toHaveAttribute("data-reduced-motion", "true");

      await user.type(within(dialog).getByLabelText("Name"), "Cy");
      await user.type(within(dialog).getByLabelText("What it does"), "Writes tests");
      await user.click(within(dialog).getByRole("button", { name: "Next" }));

      expect(within(dialog).getByRole("heading", { name: "Which tool runs it?" })).toBeInTheDocument();
      // No outgoing transition layer when reduced motion is active.
      expect(dialog.querySelector("[data-step-phase='out']")).toBeNull();
    } finally {
      window.matchMedia = origMatchMedia;
    }
  });

  it("skips only step 2 when one tool is connected and agents already exist", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "harness.list": () => ({ harnesses: ONE_CONNECTED }),
      },
    });

    await user.click(await screen.findByRole("button", { name: "New agent" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText("1 of 2")).toBeInTheDocument();
    await user.type(within(dialog).getByLabelText("Name"), "Bo");
    await user.type(within(dialog).getByLabelText("What it does"), "Designs screens");
    await user.click(within(dialog).getByRole("button", { name: "Next" }));

    expect(within(dialog).getByRole("heading", { name: "Who does it report to?" })).toBeInTheDocument();
    expect(within(dialog).getByText("2 of 2")).toBeInTheDocument();
  });

  it("says when no tool is connected, links to Agent tools, and disables Create", async () => {
    const user = userEvent.setup();
    const { router } = await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [] }),
        "harness.list": () => ({ harnesses: NONE_CONNECTED }),
      },
    });

    await user.click(await screen.findByRole("button", { name: "New agent" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByLabelText("Name"), "Ada");
    await user.type(within(dialog).getByLabelText("What it does"), "Builds things");
    await user.click(within(dialog).getByRole("button", { name: "Next" }));

    expect(within(dialog).getByRole("heading", { name: "Which tool runs it?" })).toBeInTheDocument();
    expect(within(dialog).getByText(/No agent tool is connected/i)).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Create" })).toBeDisabled();

    const link = within(dialog).getByRole("link", { name: /Agent tools/i });
    expect(link).toHaveAttribute("href", "/settings/agent-tools");
    await user.click(link);
    await waitFor(() => expect(router.state.location.pathname).toBe("/settings/agent-tools"));
  });

  it("enforces required fields, supports Back, and asks before discarding typed text on Cancel", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [] }),
        "harness.list": () => ({ harnesses: TWO_CONNECTED }),
      },
    });

    await user.click(await screen.findByRole("button", { name: "New agent" }));
    const dialog = await screen.findByRole("dialog");

    // Empty submit stays on step 1 with a message.
    await user.click(within(dialog).getByRole("button", { name: "Next" }));
    expect(within(dialog).getByRole("alert")).toBeInTheDocument();
    expect(within(dialog).getByRole("heading", { name: "What should it do?" })).toBeInTheDocument();

    // Cancel with nothing typed closes freely.
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    // Open again, type Name only -> missing what-it-does refused.
    await user.click(screen.getByRole("button", { name: "New agent" }));
    const dialog2 = await screen.findByRole("dialog");
    await user.type(within(dialog2).getByLabelText("Name"), "Ada");
    await user.click(within(dialog2).getByRole("button", { name: "Next" }));
    expect(within(dialog2).getByRole("alert")).toBeInTheDocument();

    // Fill both -> go to step 2 -> Back keeps text.
    await user.type(within(dialog2).getByLabelText("What it does"), "Builds things");
    await user.click(within(dialog2).getByRole("button", { name: "Next" }));
    expect(within(dialog2).getByRole("heading", { name: "Which tool runs it?" })).toBeInTheDocument();
    await user.click(within(dialog2).getByRole("button", { name: "Back" }));
    expect(within(dialog2).getByLabelText("Name")).toHaveValue("Ada");
    expect(within(dialog2).getByLabelText("What it does")).toHaveValue("Builds things");

    // Cancel with typed text asks to confirm.
    await user.click(within(dialog2).getByRole("button", { name: "Cancel" }));
    const confirm = await screen.findByRole("dialog", { name: "Discard unsaved changes?" });
    await user.click(within(confirm).getByRole("button", { name: "Keep editing" }));
    expect(within(dialog2).getByLabelText("Name")).toHaveValue("Ada");

    // Discard closes it.
    await user.click(within(dialog2).getByRole("button", { name: "Cancel" }));
    const confirm2 = await screen.findByRole("dialog", { name: "Discard unsaved changes?" });
    await user.click(within(confirm2).getByRole("button", { name: "Discard changes" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("More settings on step 1 opens the full AgentForm sheet", async () => {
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
    expect(screen.queryByRole("heading", { name: "What should it do?" })).toBeNull();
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

    expect(await screen.findByRole("heading", { name: "What should it do?" })).toBeInTheDocument();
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
    expect(await screen.findByRole("heading", { name: "What should it do?" })).toBeInTheDocument();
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
