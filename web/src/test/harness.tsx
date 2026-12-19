import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render } from "@testing-library/react";
import { createMemoryRouter, RouterProvider, type RouteObject } from "react-router";
import { ApiProvider } from "../api/provider";
import type { Agent, Company } from "../api/types";
import { ZeroheadClient } from "../api/ws";
import { AppShell } from "../components/AppShell";
import { FakeWebSocket, SAMPLE_DEVICE } from "./fakeSocket";

export const COMPANY: Company = {
  id: "comp-1",
  name: "Acme",
  created_at: 1,
  updated_at: 1,
};

export const ADA: Agent = {
  id: "agent-1",
  name: "Ada",
  title: "Staff Engineer",
  reports_to: null,
  adapter: "claude_code",
  adapter_config: {},
  status: "active",
  trust: "trusted",
  heartbeat_interval_s: null,
  instructions: "",
  created_at: 1,
  updated_at: 1,
};

export class RpcFailure {
  constructor(
    readonly code: string,
    readonly message: string,
  ) {}
}

/** A handler returns this to leave the request unanswered (a screen that is still loading). */
export const NEVER_ANSWERED = Symbol("never answered");

export type RpcHandlers = Record<string, (params: Record<string, unknown>) => unknown>;

/** The company's settings the default answers give (`plan/21`); tests override per method. */
const COMPANY_SETTINGS = {
  agents_edit_own_instructions: false,
  agents_hire_without_approval: false,
  agents_use_all_connectors: false,
  outside_calls_need_approval: true,
  agents_delete_without_approval: false,
  agents_full_subagent_control: false,
  company_skills_need_approval: false,
  default_workspace_mode: "worktree" as const,
  low_trust_requires_sandbox: false,
  granular_connector_access: false,
  default_fallback_chain: [],
};

/** Empty answers for everything the shell and pages ask for, unless a test overrides them. */
const DEFAULT_RESULTS: Record<string, unknown> = {
  "companies.settings": { settings: COMPANY_SETTINGS },
  "agents.list": { agents: [] },
  "tasks.list": { tasks: [] },
  "runs.list": { runs: [] },
  "projects.list": { projects: [] },
  "memory.list": { pages: [] },
  "memory.proposals": { proposals: [] },
  "approvals.list": { approvals: [] },
  "budgets.list": { budgets: [] },
  "budgets.incidents": { incidents: [] },
  "costs.summary": { rows: [] },
  "costs.by_task": { rows: [] },
  "usage.windows": { windows: [] },
  "activity.list": { activity: [] },
  "connectors.presets": { presets: [] },
  "connectors.list": { connectors: [] },
  "connectors.grants": { grants: [] },
  "connectors.calls": { calls: [] },
  "devices.list": { devices: [SAMPLE_DEVICE] },
  "harness.list": { harnesses: [] },
  "harness.models": { catalogs: [] },
  "remotes.list": { remotes: [], local_name: "This computer" },
  "composio.status": { key: { set: false } },
  "openrouter.status": { key: { set: false } },
  "chat.status": { channels: [] },
  "openrouter.waiting": { agents: [] },
  "openrouter.models": { source: "fallback", models: [] },
  "composio.toolkits": { toolkits: [] },
  "composio.accounts": { accounts: [], month: "2026-12", calls_this_month: 0 },
  "inbox.list": { items: [], unread_count: 0, needs_count: 0 },
  "inbox.mark_read": { items: [] },
  "inbox.mark_all_read": { marked: 0 },
  "assistants.list_threads": { threads: [] },
  "standalone_chat.list": { chats: [] },
  "attachments.list": { attachments: [] },
  "standalone_chat.attachments": { attachments: [] },
  "fallback.cooldowns": { cooldowns: [] },
  "fallback.clear_cooldown": { cooldowns: [] },
  "skills.list": { skills: [] },
  "skills.sources.list": { sources: [] },
  "skills.run_context": { feedback: null, used_skills: [] },
  "templates.list": { templates: [] },
  "update.dismiss_notes": {
    mode: "notify",
    running: "0.1.4",
    phase: { state: "idle" },
    runs_going: 0,
    can_update: true,
    checked_at: 1,
    result: "Up to date.",
    whats_new_unseen: false,
  },
  "tasks.worktree_diff": { diff: null },
  "projects.inspect_git": { is_git_repo: false },
  "environments.check": { ok: true, detail: "Local environment ready." },
  "fs.list_dirs": {
    current: "/home/user",
    parent: "/home",
    home: "/home/user",
    roots: ["/"],
    current_is_git_repo: false,
    entries: [],
    truncated: false,
  },
};

/** A computer that updates itself (API level 8): the answer of `update.status` unless a test changes it. */
export const UPDATE_STATUS = {
  mode: "notify",
  running: "0.1.4",
  phase: { state: "idle" },
  runs_going: 0,
  can_update: true,
  checked_at: 1,
  result: "Up to date.",
};

/**
 * Mounts routes inside the real AppShell (so the badge, the unsaved-text guard and the router
 * blocker are the real ones) over a fake socket that answers from `handlers`.
 */
export async function renderInShell(options: {
  entry: string;
  routes: RouteObject[];
  handlers: RpcHandlers;
  /** The computer's `api_level` in its answer to `auth.login` (default: 7; 8 has `update.*`). */
  serverApiLevel?: number;
  companies?: Company[];
}) {
  window.localStorage.setItem("zerohead.device_token", "tok-1");
  const companies = options.companies ?? [COMPANY];
  if (companies[0]) window.localStorage.setItem("zerohead.active_company_id", companies[0].id);
  else window.localStorage.removeItem("zerohead.active_company_id");

  const sockets: FakeWebSocket[] = [];
  const calls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const client = new ZeroheadClient({
    createSocket: () => {
      const ws = new FakeWebSocket();
      ws.onSend = (frame, socket) => {
        const params = (frame.params ?? {}) as Record<string, unknown>;
        calls.push({ method: frame.method, params });
        if (frame.method === "auth.login") {
          socket.replyOk(frame.id, {
            device: SAMPLE_DEVICE,
            server: { version: "0.1.0", api_level: options.serverApiLevel ?? 7, min_app_level: 1 },
          });
          return;
        }
        if (frame.method === "events.subscribe" || frame.method === "events.unsubscribe") {
          socket.replyOk(frame.id, {});
          return;
        }
        const handler = options.handlers[frame.method];
        try {
          if (handler) {
            const answer = handler(params);
            if (answer !== NEVER_ANSWERED) socket.replyOk(frame.id, answer);
          } else if (frame.method in DEFAULT_RESULTS) {
            socket.replyOk(frame.id, DEFAULT_RESULTS[frame.method]);
          } else {
            socket.replyError(frame.id, "internal", `unexpected ${frame.method}`);
          }
        } catch (error) {
          if (error instanceof RpcFailure) {
            socket.replyError(frame.id, error.code, error.message);
          } else {
            throw error;
          }
        }
      };
      sockets.push(ws);
      return ws;
    },
  });
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: 30_000 } },
  });
  const router = createMemoryRouter(
    [{ element: <AppShell companies={companies} />, children: options.routes }],
    { initialEntries: [options.entry] },
  );

  render(
    <QueryClientProvider client={queryClient}>
      <ApiProvider client={client}>
        <RouterProvider router={router} />
      </ApiProvider>
    </QueryClientProvider>,
  );

  await act(async () => {
    sockets[0]!.triggerOpen();
  });

  let seq = 0;
  async function emit(event: string, data: unknown) {
    seq += 1;
    await act(async () => {
      sockets[0]!.triggerMessage({ event, company_id: COMPANY.id, seq, data });
    });
  }

  /** An event about the whole install (`update.changed`): it has no company. */
  async function emitInstall(event: string, data: unknown) {
    seq += 1;
    await act(async () => {
      sockets[0]!.triggerMessage({ event, seq, data });
    });
  }

  return { sockets, client, queryClient, router, calls, emit, emitInstall };
}

/** Isolated form tests run before connecting, with version-gated features off. */
export function renderWithApi(ui: React.ReactElement) {
  const cache = new QueryClient();
  function Wrapper({ children }: { children: React.ReactNode }) {
    return (
      <QueryClientProvider client={cache}>
        <ApiProvider>{children}</ApiProvider>
      </QueryClientProvider>
    );
  }
  return render(ui, { wrapper: Wrapper });
}
