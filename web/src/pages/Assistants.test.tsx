import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ASSISTANTS_API_LEVEL } from "../api/serverInfo";
import type { Agent, Approval, ChatThreadSummary, Run, Task, TaskComment } from "../api/types";
import { ADA, renderInShell } from "../test/harness";
import { AssistantsPage } from "./AssistantsPage";

const BO: Agent = {
  ...ADA,
  id: "agent-bo",
  name: "Bo",
  title: "Personal assistant",
  independent: true,
};

function makeThreadTask(overrides: Partial<Task> = {}): Task {
  return {
    id: "chat-1",
    number: 10,
    title: "Weekly planning",
    description: "",
    status: "in_progress",
    kind: "chat",
    priority: "medium",
    project_id: null,
    assignee_agent_id: BO.id,
    parent_task_id: null,
    created_by: "user",
    checkout_run_id: null,
    status_version: 0,
    blocked_by: [],
    last_message_at: Date.now() - 30_000,
    created_at: Date.now() - 120_000,
    updated_at: Date.now() - 30_000,
    ...overrides,
  };
}

function makeSummary(overrides: Partial<ChatThreadSummary> = {}): ChatThreadSummary {
  return {
    id: "chat-1",
    agent_id: BO.id,
    title: "Weekly planning",
    status: "in_progress",
    last_message_at: Date.now() - 30_000,
    last_preview: "Sure, let's block Thursday morning.",
    has_running_run: false,
    pending_approvals: 0,
    unseen_failed: false,
    cost_e7: 300_000,
    created_at: Date.now() - 120_000,
    ...overrides,
  };
}

function makeRun(overrides: Partial<Run> = {}): Run {
  const now = Date.now();
  return {
    id: "run-1",
    agent_id: BO.id,
    task_id: "chat-1",
    status: "succeeded",
    started_at: now - 40_000,
    finished_at: now - 28_000,
    exit_code: 0,
    error: null,
    session_id: null,
    result_text: "Sure, let's block **Thursday morning**.",
    input_tokens: 100,
    output_tokens: 50,
    cost_e7: 300_000,
    created_at: now - 41_000,
    updated_at: now - 28_000,
    ...overrides,
  };
}

function makeComment(overrides: Partial<TaskComment> = {}): TaskComment {
  return {
    id: "c-1",
    task_id: "chat-1",
    author: "user",
    body: "Plan my Thursday morning",
    created_at: Date.now() - 50_000,
    ...overrides,
  };
}

afterEach(() => {
  window.localStorage.clear();
  vi.restoreAllMocks();
});

describe("AssistantsPage", () => {
  it("keeps unsent drafts with their recipient when switching via workspace search", async () => {
    const user = userEvent.setup();
    const mia = { ...BO, id: "agent-mia", name: "Mia" };
    await renderInShell({
      entry: "/assistants/agent-bo",
      routes: [{ path: "assistants/:agentId", element: <AssistantsPage /> }],
      serverApiLevel: ASSISTANTS_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [BO, mia] }),
        "assistants.list_threads": () => ({ threads: [] }),
      },
    });
    await user.type(await screen.findByRole("textbox", { name: "Message Bo" }), "For Bo");
    await user.keyboard("{Control>}k{/Control}");
    const dialog = await screen.findByRole("dialog", { name: "Search workspace" });
    await user.click(within(dialog).getByRole("link", { name: "Mia" }));
    expect(await screen.findByRole("textbox", { name: "Message Mia" })).toHaveValue("");
    const rail = screen.getByRole("list", { name: "Choose an assistant" });
    await user.click(within(rail).getByRole("link", { name: /Bo/ }));
    expect(await screen.findByRole("textbox", { name: "Message Bo" })).toHaveValue("For Bo");
  });

  it("hides Assistants and makes zero assistants.* calls below ASSISTANTS_API_LEVEL", async () => {
    const calls: string[] = [];
    await renderInShell({
      entry: "/assistants",
      routes: [{ path: "assistants", element: <AssistantsPage /> }],
      serverApiLevel: ASSISTANTS_API_LEVEL - 1,
      handlers: {
        "assistants.list_threads": () => {
          calls.push("assistants.list_threads");
          return { threads: [] };
        },
      },
    });
    expect(await screen.findByText(/older version of zerohead/i)).toBeInTheDocument();
    const desktopNav = screen.getByRole("navigation", { name: "Main navigation" });
    expect(within(desktopNav).queryByRole("link", { name: /Assistants/i })).not.toBeInTheDocument();
    expect(calls).toEqual([]);
  });

  it("shows Assistants in desktop nav and swaps Team out of phone tabs at level 33", async () => {
    await renderInShell({
      entry: "/assistants",
      routes: [{ path: "assistants", element: <AssistantsPage /> }],
      serverApiLevel: ASSISTANTS_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA, BO] }),
        "assistants.list_threads": () => ({ threads: [] }),
      },
    });
    const desktopNav = await screen.findByRole("navigation", { name: "Main navigation" });
    expect(within(desktopNav).getByRole("link", { name: /Assistants/i })).toBeInTheDocument();
    expect(within(desktopNav).getByRole("link", { name: /Team/i })).toBeInTheDocument();

    const phoneTabs = screen.getByRole("navigation", { name: "Primary navigation" });
    expect(within(phoneTabs).getByRole("link", { name: /Assistants/i })).toBeInTheDocument();
    expect(within(phoneTabs).queryByRole("link", { name: /Team/i })).not.toBeInTheDocument();
  });

  it("shows an empty state when there are no independent agents", async () => {
    await renderInShell({
      entry: "/assistants",
      routes: [{ path: "assistants", element: <AssistantsPage /> }],
      serverApiLevel: ASSISTANTS_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "assistants.list_threads": () => ({ threads: [] }),
      },
    });
    expect(await screen.findByText(/No assistants yet/i)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: /New assistant/i })).toBeInTheDocument();
  });

  it("renders conversation stream, sends follow-up on Enter, handles inline approval, and promotes to task", async () => {
    const user = userEvent.setup();
    const sentMessages: Array<Record<string, unknown>> = [];
    const promotedPayloads: Array<Record<string, unknown>> = [];
    const thread = makeThreadTask();
    const comment = makeComment();
    const run = makeRun();
    const pendingApproval: Approval = {
      id: "ap-1",
      kind: "approval_request",
      title: "Send calendar invite",
      details: "Invite Alice to Thursday 10am?",
      status: "pending",
      agent_id: BO.id,
      task_id: thread.id,
      run_id: run.id,
      reason: null,
      blocked_task: true,
      decided_by: null,
      created_at: Date.now() - 10_000,
      updated_at: Date.now() - 10_000,
      decided_at: null,
    };

    await renderInShell({
      entry: `/assistants/${BO.id}/${thread.id}`,
      routes: [
        { path: "assistants", element: <AssistantsPage /> },
        { path: "assistants/:agentId", element: <AssistantsPage /> },
        { path: "assistants/:agentId/:threadId", element: <AssistantsPage /> },
      ],
      serverApiLevel: ASSISTANTS_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA, BO] }),
        "assistants.list_threads": () => ({ threads: [makeSummary({ pending_approvals: 1 })] }),
        "tasks.get": () => ({ task: thread }),
        "tasks.comments": () => ({ comments: [comment] }),
        "runs.list": () => ({ runs: [run] }),
        "runs.log": () => ({ entries: [] }),
        "approvals.list": () => ({ approvals: [pendingApproval] }),
        "teams.list": () => ({ teams: [] }),
        "assistants.send_message": (params) => {
          sentMessages.push(params);
          return {
            comment: {
              id: "c-2",
              task_id: thread.id,
              author: "user",
              body: String(params.body),
              created_at: Date.now(),
            },
          };
        },
        "assistants.promote_to_task": (params) => {
          promotedPayloads.push(params);
          return {
            task: {
              ...thread,
              id: "work-42",
              number: 42,
              kind: "work",
              status: "todo",
              title: String(params.title),
              promoted_from_task_id: thread.id,
            },
          };
        },
      },
    });

    // Conversation stream renders owner message, markdown reply, whatHappened fold, and inline approval.
    expect(await screen.findByText("Plan my Thursday morning")).toBeInTheDocument();
    expect(screen.getByText("Thursday morning")).toBeInTheDocument();
    expect(screen.getByText(/What Bo did/)).toBeInTheDocument();
    expect(screen.getByText(/Waiting for approval: Send calendar invite/)).toBeInTheDocument();

    // Send a message with Enter.
    const composer = screen.getByRole("textbox", { name: "Message Bo" });
    await user.type(composer, "Move gym to 7am{Enter}");
    await waitFor(() => {
      expect(sentMessages).toHaveLength(1);
    });
    expect(sentMessages[0]).toMatchObject({
      thread_id: thread.id,
      body: "Move gym to 7am",
    });

    // Promote a turn into a real company task.
    const promoteButtons = screen.getAllByRole("button", { name: "Turn into task" });
    await user.click(promoteButtons[0]!);
    const submitBtn = await screen.findByRole("button", { name: "Create task" });
    await user.click(submitBtn);
    await waitFor(() => {
      expect(promotedPayloads).toHaveLength(1);
    });
    expect(await screen.findByText(/task #42/i)).toBeInTheDocument();
  });
});

it("opens the thread created by /new without sending a model turn", async () => {
  const user = userEvent.setup();
  const { calls, router } = await renderInShell({
    entry: "/assistants/" + BO.id,
    serverApiLevel: 56,
    routes: [
      { path: "assistants/:agentId", element: <AssistantsPage /> },
      { path: "assistants/:agentId/:threadId", element: <p>New conversation</p> },
    ],
    handlers: {
      "agents.list": () => ({ agents: [BO] }),
      "companies.list": () => ({ companies: [] }),
      "slash.catalog": () => ({ entries: [] }),
      "slash.execute": () => ({
        outcome: { kind: "control_notice", created_thread_id: "next", notice: "Started" },
      }),
    },
  });
  await user.type(await screen.findByRole("combobox", { name: "Message Bo" }), "/new{Enter}");
  await screen.findByText("New conversation");
  expect(router.state.location.pathname).toBe("/assistants/" + BO.id + "/next");
  expect(
    calls.filter(
      (c) => c.method === "assistants.create_thread" || c.method === "assistants.send_message",
    ),
  ).toHaveLength(0);
});
