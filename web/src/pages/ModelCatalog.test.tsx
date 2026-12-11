import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { Agent, HarnessModels } from "../api/types";
import { ADA, renderInShell, type RpcHandlers } from "../test/harness";
import { AgentDetailPage } from "./AgentDetailPage";

const ROUTES = [{ path: "agents/:agentId", element: <AgentDetailPage /> }];

const CLAUDE_DISCOVERED: HarnessModels = {
  harness: "claude_code",
  source: "discovered",
  account_note: "Claude Max",
  fetched_at: Date.now() - 2 * 3600 * 1000,
  models: [
    {
      id: "opus",
      label: "Claude Opus 5.5",
      resolved_id: "claude-opus-5-5",
      effort_levels: ["low", "medium", "high", "xhigh", "max"],
      default_effort: null,
      effort_model_ids: {},
      is_default: true,
      secondary: false,
      source: "discovered",
    },
    {
      id: "sonnet",
      label: "Claude Sonnet 5.5",
      effort_levels: ["low", "medium", "high", "xhigh", "max"],
      default_effort: null,
      effort_model_ids: {},
      is_default: false,
      secondary: false,
      source: "discovered",
    },
    {
      id: "claude-opus-4-6",
      label: "Claude Opus 4.6",
      effort_levels: ["low", "medium", "high", "max"],
      default_effort: null,
      effort_model_ids: {},
      is_default: false,
      secondary: true,
      source: "discovered",
    },
    {
      id: "claude-haiku-4-5-20251001",
      label: "Claude Haiku 4.5",
      effort_levels: [],
      default_effort: null,
      effort_model_ids: {},
      is_default: false,
      secondary: true,
      source: "discovered",
    },
  ],
};

const CURSOR_LARGE_CATALOG: HarnessModels = {
  harness: "cursor",
  source: "discovered",
  account_note: "Cursor Premium",
  fetched_at: Date.now() - 60_000,
  models: [
    {
      id: "auto",
      label: "Auto",
      effort_levels: [],
      default_effort: null,
      effort_model_ids: {},
      is_default: true,
      secondary: false,
      source: "discovered",
    },
    ...Array.from({ length: 15 }, (_, i) => ({
      id: `cursor-model-${i}`,
      label: i === 7 ? "Claude Opus 5.5 1M" : `Cursor Model ${i}`,
      effort_levels: (i === 7 ? ["low", "medium", "high", "xhigh", "max"] : ["low", "high"]) as (
        | "low"
        | "medium"
        | "high"
        | "xhigh"
        | "max"
      )[],
      default_effort: i === 7 ? ("medium" as const) : null,
      effort_model_ids: i === 7 ? { high: "claude-opus-5-5-high" } : {},
      is_default: false,
      secondary: false,
      source: "discovered" as const,
    })),
  ],
};

async function openAgent(options: {
  agent: Agent;
  level?: number;
  handlers?: RpcHandlers;
}) {
  const user = userEvent.setup();
  let agent = options.agent;
  const sent: Record<string, unknown>[] = [];
  const rendered = await renderInShell({
    entry: `/agents/${agent.id}`,
    routes: ROUTES,
    serverApiLevel: options.level ?? 32,
    handlers: {
      "agents.list": () => ({ agents: [agent] }),
      "agents.get": () => ({ agent }),
      "agents.update": (params) => {
        sent.push(params);
        const { company_id: _c, agent_id: _a, ...patch } = params;
        agent = { ...agent, ...patch } as Agent;
        return { agent };
      },
      ...options.handlers,
    },
  });
  await screen.findByRole("heading", { level: 1, name: agent.name });
  return { user, sent, ...rendered };
}

const line = (label: string) =>
  screen.getByRole("button", { name: new RegExp(`^${label.replace(/[()]/g, "\\$&")}\\b`) });
const findLine = (label: string) =>
  screen.findByRole("button", { name: new RegExp(`^${label.replace(/[()]/g, "\\$&")}\\b`) });
const save = () => screen.getByRole("button", { name: "Save" });

describe("Model catalog & Effort (plan/30)", () => {
  it("makes zero catalog RPC calls below API level 32, hides Effort on Claude, and keeps Pi Thinking level editable", async () => {
    const { calls } = await openAgent({
      agent: { ...ADA, adapter: "claude_code", adapter_config: { model: "sonnet[1m]" } },
      level: 31,
    });
    expect(await findLine("Model")).toHaveTextContent("Claude Sonnet (1M context)");
    expect(screen.queryByRole("button", { name: /^Effort\b/ })).toBeNull();
    expect(calls.some((c) => c.method === "harness.models" || c.method === "openrouter.models")).toBe(false);
  });

  it("below API level 32 keeps Pi legacy Thinking level editable and saves thinking without effort", async () => {
    const { user, sent } = await openAgent({
      agent: { ...ADA, adapter: "pi", adapter_config: { model: "anthropic/claude-sonnet-4-5", thinking: "low" } },
      level: 31,
    });
    expect(screen.queryByRole("button", { name: /^Effort\b/ })).toBeNull();
    const thinkingBtn = await findLine("Thinking level");
    expect(thinkingBtn).toHaveTextContent("low");
    await user.click(thinkingBtn);
    await user.selectOptions(screen.getByLabelText("Thinking level"), "high");
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      company_id: "comp-1",
      agent_id: ADA.id,
      adapter_config: { model: "anthropic/claude-sonnet-4-5", thinking: "high" },
    });
  });

  it("skips harness.models for http and process agents at API level 32", async () => {
    const { calls } = await openAgent({
      agent: { ...ADA, adapter: "http", adapter_config: { url: "https://agent.example.com/run" } },
      level: 32,
    });
    expect(calls.some((c) => c.method === "harness.models")).toBe(false);
  });

  it("does not duplicate option labels in short-list ModelPicker when a Cursor variant ID matches a base model", async () => {
    const shortCursor: HarnessModels = {
      harness: "cursor",
      source: "discovered",
      account_note: "Cursor Pro",
      fetched_at: Date.now() - 10_000,
      models: [
        {
          id: "auto",
          label: "Auto",
          effort_levels: [],
          default_effort: null,
          effort_model_ids: {},
          is_default: true,
          secondary: false,
          source: "discovered",
        },
        {
          id: "gpt-5.3-codex",
          label: "Codex 5.3",
          effort_levels: ["low", "high"],
          default_effort: "high",
          effort_model_ids: { low: "gpt-5.3-codex-low", high: "gpt-5.3-codex-high" },
          is_default: false,
          secondary: false,
          source: "discovered",
        },
      ],
    };
    const { user } = await openAgent({
      agent: { ...ADA, adapter: "cursor", adapter_config: { model: "gpt-5.3-codex-high" } },
      handlers: { "harness.models": () => ({ catalogs: [shortCursor] }) },
    });
    expect(await findLine("Model")).toHaveTextContent("Codex 5.3");
    await user.click(line("Model"));
    const menu = screen.getByLabelText("Model");
    const codexOptions = within(menu).getAllByRole("option", { name: "Codex 5.3" });
    expect(codexOptions).toHaveLength(1);
  });

  it("shows discovered subscription caption, Refresh button, and Show older models toggle", async () => {
    const { user, calls } = await openAgent({
      agent: { ...ADA, adapter: "claude_code", adapter_config: {} },
      handlers: {
        "harness.models": () => ({ catalogs: [CLAUDE_DISCOVERED] }),
      },
    });
    expect(await findLine("Model")).toHaveTextContent("Default (Claude Opus 5.5)");
    await user.click(line("Model"));
    expect(screen.getByText(/From your Claude Max plan · Updated/)).toBeInTheDocument();

    // Secondary models are hidden behind Show older models.
    const menu = screen.getByLabelText("Model");
    expect(within(menu).queryByRole("option", { name: "Claude Opus 4.6" })).toBeNull();
    await user.click(screen.getByRole("button", { name: /Show older models \(2\)/ }));
    expect(within(menu).getByRole("option", { name: "Claude Opus 4.6" })).toBeInTheDocument();
    expect(within(menu).getByRole("option", { name: "Claude Haiku 4.5" })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Refresh" }));
    await waitFor(() =>
      expect(calls.some((c) => c.method === "harness.models" && c.params.refresh === true)).toBe(true),
    );
  });

  it("hides Effort on non-effort models like Haiku 4.5, and filters Effort per model", async () => {
    const { user } = await openAgent({
      agent: { ...ADA, adapter: "claude_code", adapter_config: { model: "claude-haiku-4-5-20251001" } },
      handlers: {
        "harness.models": () => ({ catalogs: [CLAUDE_DISCOVERED] }),
      },
    });
    expect(await findLine("Model")).toHaveTextContent("Claude Haiku 4.5");
    expect(screen.queryByRole("button", { name: /^Effort\b/ })).toBeNull();

    // Switch to Opus 4.6 (no xhigh).
    await user.click(line("Model"));
    await user.selectOptions(screen.getByLabelText("Model"), "claude-opus-4-6");
    await user.click(save());
    const effortBtn = await findLine("Effort");
    await user.click(effortBtn);
    const effortSelect = screen.getByLabelText("Effort");
    expect(within(effortSelect).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "Default",
      "Low",
      "Medium",
      "High",
      "Max",
    ]);
  });

  it("resets incompatible Effort to Default with an inline note when switching models", async () => {
    const { user, sent } = await openAgent({
      agent: { ...ADA, adapter: "claude_code", adapter_config: { model: "opus", effort: "xhigh" } },
      handlers: {
        "harness.models": () => ({ catalogs: [CLAUDE_DISCOVERED] }),
      },
    });
    expect(await findLine("Effort")).toHaveTextContent("Extra high");
    await user.click(line("Model"));
    await user.click(screen.getByRole("button", { name: /Show older models/ }));
    await user.selectOptions(screen.getByLabelText("Model"), "claude-opus-4-6");

    expect(await screen.findByRole("status")).toHaveTextContent(
      "Effort reset to Default — Claude Opus 4.6 does not use Extra high.",
    );
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      company_id: "comp-1",
      agent_id: ADA.id,
      adapter_config: { model: "claude-opus-4-6" },
    });
    expect(await findLine("Effort")).toHaveTextContent("Default");
  });

  it("renders a searchable combobox for large catalogs and resolves Cursor effort_model_ids", async () => {
    const { user, sent } = await openAgent({
      agent: { ...ADA, adapter: "cursor", adapter_config: { model: "claude-opus-5-5-high" } },
      handlers: {
        "harness.models": () => ({ catalogs: [CURSOR_LARGE_CATALOG] }),
      },
    });
    expect(await findLine("Model")).toHaveTextContent("Claude Opus 5.5 1M");
    expect(await findLine("Effort")).toHaveTextContent("High");

    await user.click(line("Model"));
    await user.click(screen.getByRole("button", { name: /^Model: Claude Opus 5.5 1M/ }));
    const search = await screen.findByLabelText("Filter models");
    await user.type(search, "Model 12");
    const option = await screen.findByRole("option", { name: "Cursor Model 12" });
    await user.click(option);
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      company_id: "comp-1",
      agent_id: ADA.id,
      adapter_config: { model: "cursor-model-12" },
    });
  });

  it("reads Pi legacy thinking as Effort and migrates to effort on save", async () => {
    const { user, sent } = await openAgent({
      agent: { ...ADA, adapter: "pi", adapter_config: { model: "anthropic/claude-sonnet-4-5", thinking: "low" } },
    });
    expect(await findLine("Effort")).toHaveTextContent("Low");
    await user.click(line("Effort"));
    await user.selectOptions(screen.getByLabelText("Effort"), "xhigh");
    await user.click(save());
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      company_id: "comp-1",
      agent_id: ADA.id,
      adapter_config: { model: "anthropic/claude-sonnet-4-5", effort: "xhigh" },
    });
  });
});
