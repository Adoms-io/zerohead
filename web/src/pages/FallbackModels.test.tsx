import { describe, expect, it } from "vitest";
import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { formatFallbackRunSentence, summarizeAgentFallback } from "../lib/fallback";
import { describeRun, runStory } from "../lib/whatHappened";
import { renderInShell, COMPANY } from "../test/harness";
import { AgentDetailPage } from "./AgentDetailPage";
import { SettingsPage } from "./SettingsPage";
import { UsagePage } from "./UsagePage";
import type { Agent, HarnessInfo } from "../api/types";

const NOW = Date.now();

const HARNESSES: HarnessInfo[] = [
  {
    harness: "claude_code",
    label: "Claude Code",
    state: "connected",
    program: "claude",
    path: "/usr/bin/claude",
    version: "2.0.0",
    install: { supported: false, command: "", vendor_url: "", run: null },
  },
  {
    harness: "codex",
    label: "Codex",
    state: "connected",
    program: "codex",
    path: "/usr/bin/codex",
    version: "1.0.0",
    install: { supported: false, command: "", vendor_url: "", run: null },
  },
  {
    harness: "pi",
    label: "Pi",
    state: "connected",
    program: "pi",
    path: "/usr/bin/pi",
    version: "1.0.0",
    install: { supported: false, command: "", vendor_url: "", run: null },
  },
];

const AGENT: Agent = {
  id: "agent-1",
  name: "Ada",
  title: "Engineer",
  reports_to: null,
  adapter: "claude_code",
  adapter_config: { model: "claude-opus-4-6" },
  status: "active",
  trust: "trusted",
  heartbeat_interval_s: null,
  limited_until: null,
  usage_limited_until: null,
  hold_reason: null,
  instructions: "",
  created_at: NOW - 10_000,
  updated_at: NOW - 10_000,
};

describe("Plan 32: fallback models", () => {
  it("formats plain-language fallback sentences for all three trigger reasons", () => {
    expect(
      formatFallbackRunSentence(
        {
          effective_adapter: "codex",
          effective_model: "o3",
          fallback_reason: "usage_window",
        },
        "claude_code",
      ),
    ).toBe(
      "Ran on Codex (o3) instead of Claude Code because Claude Code's usage window was full.",
    );

    expect(
      formatFallbackRunSentence(
        {
          effective_adapter: "pi",
          effective_model: "openrouter/anthropic/claude-sonnet-4-5",
          fallback_reason: "auth_expired",
        },
        "claude_code",
      ),
    ).toBe(
      "Ran on OpenRouter (anthropic/claude-sonnet-4-5) instead of Claude Code because Claude Code was signed out.",
    );

    expect(
      formatFallbackRunSentence(
        {
          effective_adapter: "codex",
          fallback_reason: "quota_overloaded",
        },
        "claude_code",
      ),
    ).toBe("Ran on Codex instead of Claude Code because Claude Code was rate-limited.");

    expect(formatFallbackRunSentence({}, "claude_code")).toBeNull();
  });

  it("summarizes agent fallback modes cleanly", () => {
    expect(
      summarizeAgentFallback({ fallback_mode: "off", fallback_chain: [] }, [
        { adapter: "codex" },
      ]),
    ).toBe("Off");
    expect(
      summarizeAgentFallback({ fallback_mode: "inherit", fallback_chain: [] }, [
        { adapter: "codex", model: "o3" },
      ]),
    ).toBe("Follows company default (Codex (o3))");
    expect(
      summarizeAgentFallback(
        {
          fallback_mode: "custom",
          fallback_chain: [{ adapter: "codex", model: "o3", effort: "high" }],
        },
        [],
      ),
    ).toBe("Codex (o3 · high)");
  });

  it("hides fallback controls and makes zero fallback.* calls below API level 34", async () => {
    const { calls } = await renderInShell({
      entry: "/settings/company",
      routes: [{ path: "/settings/:section", element: <SettingsPage /> }],
      serverApiLevel: 33,
      handlers: {
        "companies.list": () => ({ companies: [COMPANY] }),
        "devices.list": () => ({ devices: [] }),
        "harness.list": () => ({ harnesses: HARNESSES }),
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
            outside_calls_need_approval: true,
            agents_delete_without_approval: false,
          },
        }),
      },
    });

    await waitFor(() => expect(screen.getByRole("heading", { name: "Settings", level: 1 })).toBeInTheDocument());
    expect(screen.queryByText("Default fallback models")).not.toBeInTheDocument();
    expect(calls.some((c) => c.method.startsWith("fallback."))).toBe(false);
  });

  it("shows active fallback cooldowns in Usage and clears them on click", async () => {
    const user = userEvent.setup();
    let cooldowns = [
      {
        adapter: "claude_code",
        model_key: "",
        reason: "auth_expired",
        detail: "not logged in",
        until_at: NOW + 3_600_000,
        created_at: NOW,
      },
    ];

    const { calls } = await renderInShell({
      entry: "/usage",
      routes: [{ path: "/usage", element: <UsagePage /> }],
      serverApiLevel: 34,
      handlers: {
        "companies.list": () => ({ companies: [COMPANY] }),
        "agents.list": () => ({ agents: [AGENT] }),
        "usage.windows": () => ({ windows: [] }),
        "fallback.cooldowns": () => ({ cooldowns }),
        "fallback.clear_cooldown": () => {
          cooldowns = [];
          return { cooldowns };
        },
      },
    });

    await waitFor(() =>
      expect(screen.getByText("Active fallback cooldowns")).toBeInTheDocument(),
    );
    expect(screen.getByText(/Signed out/i)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Clear" }));
    await waitFor(() =>
      expect(
        calls.some(
          (c) =>
            c.method === "fallback.clear_cooldown" && c.params["adapter"] === "claude_code",
        ),
      ).toBe(true),
    );
  });

  it("shows paid OpenRouter warning when adding an OpenRouter fallback on a subscription agent", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/agents/agent-1",
      routes: [{ path: "/agents/:agentId", element: <AgentDetailPage /> }],
      serverApiLevel: 34,
      handlers: {
        "companies.list": () => ({ companies: [COMPANY] }),
        "agents.list": () => ({ agents: [AGENT] }),
        "agents.get": () => ({ agent: AGENT }),
        "tasks.list": () => ({ tasks: [] }),
        "projects.list": () => ({ projects: [] }),
        "runs.list": () => ({ runs: [] }),
        "approvals.list": () => ({ approvals: [] }),
        "costs.summary": () => ({ rows: [] }),
        "budgets.list": () => ({ budgets: [] }),
        "harness.list": () => ({ harnesses: HARNESSES }),
        "harness.models": () => ({ catalogs: [] }),
        "openrouter.models": () => ({
          source: "discovered",
          models: [
            {
              id: "anthropic/claude-sonnet-4-5",
              label: "Claude Sonnet 4.5",
              efforts: ["low", "high"],
            },
          ],
        }),
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
            outside_calls_need_approval: true,
            agents_delete_without_approval: false,
            default_fallback_chain: [],
          },
        }),
      },
    });

    await waitFor(() =>
      expect(screen.getByText("Instructions and settings")).toBeInTheDocument(),
    );
    await user.click(screen.getByText("Instructions and settings"));
    await waitFor(() =>
      expect(screen.getByTestId("agent-fallback-section")).toBeInTheDocument(),
    );
    await user.click(
      screen.getByTestId("agent-fallback-section").querySelector("button")!,
    );
    await user.click(screen.getByRole("button", { name: /Add fallback model/i }));
    await user.selectOptions(screen.getByLabelText("Tool"), "pi");
    await user.click(screen.getByLabelText(/Use OpenRouter model/i));
    await user.selectOptions(
      screen.getByLabelText("Model"),
      "anthropic/claude-sonnet-4-5",
    );
    await user.click(screen.getByRole("button", { name: "Add to list" }));

    expect(
      screen.getByText(/charges your OpenRouter balance/i),
    ).toBeInTheDocument();
    expect(screen.getByText(/No hard-stop monthly budget is set yet/i)).toBeInTheDocument();
  });

  it("includes plain-language fallback sentence in runStory with primaryAdapter attribution", () => {
    const run = {
      id: "run-1",
      agent_id: "agent-1",
      task_id: "task-1",
      status: "succeeded" as const,
      effective_adapter: "codex" as const,
      effective_model: "o3",
      fallback_reason: "usage_window" as const,
      fallback_index: 1,
      exit_code: 0,
      error: null,
      session_id: null,
      result_text: "All done",
      input_tokens: null,
      output_tokens: null,
      cost_e7: null,
      estimated_cost_e7: null,
      started_at: NOW - 5_000,
      finished_at: NOW - 1_000,
      created_at: NOW - 5_000,
      updated_at: NOW - 1_000,
    };
    const steps = describeRun([], { adapter: "codex" }, { live: false });
    const story = runStory(
      { run, agentName: "Ada", adapter: "codex", primaryAdapter: "claude_code", entries: [] },
      steps,
    );
    const fallbackPassage = story.find((p) => p.key === "run-1:fallback");
    expect(fallbackPassage).toBeDefined();
    expect(
      fallbackPassage?.parts.map((p) => ("text" in p ? p.text : p.title)).join(""),
    ).toBe(
      "Ran on Codex (o3) instead of Claude Code because Claude Code's usage window was full.",
    );
  });
});
