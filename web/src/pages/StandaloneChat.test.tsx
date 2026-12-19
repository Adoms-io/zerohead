import { QueryClient } from "@tanstack/react-query";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { applyStandaloneChatDelta, applyStandaloneChatUpdated, queryKeys } from "../api/events";
import { STANDALONE_CHAT_API_LEVEL } from "../api/serverInfo";
import type {
  StandaloneChatGetResult,
  StandaloneChatMessage,
  StandaloneChatSummary,
} from "../api/types";
import { NEVER_ANSWERED, renderInShell } from "../test/harness";
import { FirstCompanyPage } from "./FirstCompanyPage";
import { StandaloneChatPage } from "./StandaloneChatPage";

function makeChat(overrides: Partial<StandaloneChatSummary> = {}): StandaloneChatSummary {
  const now = Date.now();
  return {
    id: "sc-1",
    title: "Architecture brainstorm",
    adapter: "claude_code",
    model: "sonnet",
    effort: "medium",
    company_id: null,
    archived_at: null,
    created_at: now - 120_000,
    updated_at: now - 30_000,
    last_message_at: now - 30_000,
    last_preview: "Let's keep it simple.",
    is_running: false,
    company_name: null,
    ...overrides,
  };
}

function makeMessage(overrides: Partial<StandaloneChatMessage> = {}): StandaloneChatMessage {
  const now = Date.now();
  return {
    id: "msg-1",
    chat_id: "sc-1",
    role: "user",
    content: "How should we structure this?",
    status: "complete",
    error: null,
    adapter: null,
    model: null,
    effort: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: now - 60_000,
    finished_at: now - 60_000,
    ...overrides,
  };
}

const CONNECTED_HARNESSES = [
  {
    harness: "claude_code",
    label: "Claude Code",
    program: "claude",
    state: "connected",
    path: "/usr/bin/claude",
    version: "1.0.0",
    auth: null,
    checked_at: null,
    check: null,
    install: { can: true, command: null, hint: null, run: null },
  },
];

afterEach(() => {
  window.localStorage.clear();
  vi.restoreAllMocks();
});

describe("StandaloneChatPage", () => {
  it("hides Chat nav and makes zero standalone_chat.* calls below STANDALONE_CHAT_API_LEVEL", async () => {
    const calls: string[] = [];
    await renderInShell({
      entry: "/chat",
      routes: [
        { path: "chat", element: <StandaloneChatPage /> },
        { path: "chat/:chatId", element: <StandaloneChatPage /> },
      ],
      serverApiLevel: STANDALONE_CHAT_API_LEVEL - 1,
      handlers: {
        "standalone_chat.list": () => {
          calls.push("standalone_chat.list");
          return { chats: [] };
        },
      },
    });
    expect(await screen.findByText(/API level 42/i)).toBeInTheDocument();
    expect(
      screen.queryByRole("navigation", { name: "Computer navigation" }),
    ).not.toBeInTheDocument();
    expect(calls).toEqual([]);
  });

  it("shows top-level Chat in computer nav and phone tabs at API level 42", async () => {
    await renderInShell({
      entry: "/chat",
      routes: [
        { path: "chat", element: <StandaloneChatPage /> },
        { path: "chat/:chatId", element: <StandaloneChatPage /> },
      ],
      serverApiLevel: STANDALONE_CHAT_API_LEVEL,
      handlers: {
        "harness.list": () => ({ harnesses: CONNECTED_HARNESSES }),
        "standalone_chat.list": () => ({ chats: [makeChat()] }),
      },
    });

    const computerNav = await screen.findByRole("navigation", { name: "Computer navigation" });
    expect(within(computerNav).getByRole("link", { name: /Chat/i })).toBeInTheDocument();

    const phoneTabs = screen.getByRole("navigation", { name: "Primary navigation" });
    expect(within(phoneTabs).getByRole("link", { name: /Chat/i })).toBeInTheDocument();
    expect(within(phoneTabs).queryByRole("link", { name: /Assistants/i })).not.toBeInTheDocument();
  });

  it("sends a follow-up on Enter and stops an active reply", async () => {
    const user = userEvent.setup();
    const sent: Array<Record<string, unknown>> = [];
    const cancelled: Array<Record<string, unknown>> = [];
    let currentChat = makeChat();
    const messages: StandaloneChatMessage[] = [
      makeMessage(),
      makeMessage({
        id: "msg-2",
        role: "assistant",
        content: "Keep it **clean** and modular.",
        adapter: "claude_code",
        model: "sonnet",
        input_tokens: 800,
        output_tokens: 400,
        cost_e7: 100_000,
      }),
    ];

    await renderInShell({
      entry: "/chat/sc-1",
      routes: [
        { path: "chat", element: <StandaloneChatPage /> },
        { path: "chat/:chatId", element: <StandaloneChatPage /> },
      ],
      serverApiLevel: STANDALONE_CHAT_API_LEVEL,
      handlers: {
        "harness.list": () => ({ harnesses: CONNECTED_HARNESSES }),
        "standalone_chat.list": () => ({ chats: [currentChat] }),
        "standalone_chat.get": () => ({
          chat: currentChat,
          messages: [...messages],
          has_more: false,
        }),
        "standalone_chat.send": (params) => {
          sent.push(params as Record<string, unknown>);
          currentChat = { ...currentChat, is_running: true };
          const userMsg = makeMessage({
            id: "msg-3",
            role: "user",
            content: String((params as { content: string }).content),
          });
          const asstMsg = makeMessage({
            id: "msg-4",
            role: "assistant",
            content: "Working on it",
            status: "running",
          });
          messages.push(userMsg, asstMsg);
          return { user_message: userMsg, assistant_message: asstMsg };
        },
        "standalone_chat.cancel": (params) => {
          cancelled.push(params as Record<string, unknown>);
          return { cancelled: true };
        },
      },
    });

    expect(await screen.findByText(/How should we structure this\?/i)).toBeInTheDocument();
    expect(screen.getByText(/1\.2k tokens/i)).toBeInTheDocument();

    const composer = screen.getByLabelText("Chat message");
    await user.type(composer, "Draft the rollout plan{Enter}");

    await waitFor(() => {
      expect(sent).toEqual([{ chat_id: "sc-1", content: "Draft the rollout plan" }]);
    });

    const stopBtn = await screen.findByRole("button", { name: /Stop/i });
    await user.click(stopBtn);
    await waitFor(() => {
      expect(cancelled).toEqual([{ chat_id: "sc-1" }]);
    });
  });

  it("connects to a company and disconnects back to Independent with a fresh-session notice", async () => {
    const user = userEvent.setup();
    const updates: Array<Record<string, unknown>> = [];
    let currentChat = makeChat();

    await renderInShell({
      entry: "/chat/sc-1",
      routes: [
        { path: "chat", element: <StandaloneChatPage /> },
        { path: "chat/:chatId", element: <StandaloneChatPage /> },
      ],
      serverApiLevel: STANDALONE_CHAT_API_LEVEL,
      handlers: {
        "companies.list": () => ({
          companies: [{ id: "company-1", name: "Acme", created_at: 1, updated_at: 1 }],
        }),
        "harness.list": () => ({ harnesses: CONNECTED_HARNESSES }),
        "standalone_chat.list": () => ({ chats: [currentChat] }),
        "standalone_chat.get": () => ({ chat: currentChat, messages: [], has_more: false }),
        "standalone_chat.update": (params) => {
          const p = params as Record<string, unknown>;
          updates.push(p);
          if (p.company_id === null) {
            currentChat = { ...currentChat, company_id: null, company_name: null };
          } else if (typeof p.company_id === "string") {
            currentChat = { ...currentChat, company_id: p.company_id, company_name: "Acme" };
          }
          return { chat: currentChat };
        },
      },
    });

    await screen.findByRole("button", { name: "Architecture brainstorm" });
    const pill = screen.getByTestId("company-context-pill");
    expect(pill).toHaveTextContent("Independent");

    await user.click(pill);
    await user.click(await screen.findByRole("menuitem", { name: /Acme/i }));
    await waitFor(() => {
      expect(updates).toContainEqual({ chat_id: "sc-1", company_id: "company-1" });
    });

    await waitFor(() => {
      expect(screen.getByTestId("company-context-pill")).toHaveTextContent("Acme");
    });

    await user.click(screen.getByTestId("company-context-pill"));
    await user.click(await screen.findByRole("menuitem", { name: /Disconnect/i }));

    await waitFor(() => {
      expect(updates).toContainEqual({ chat_id: "sc-1", company_id: null });
    });
    expect(await screen.findByTestId("context-notice")).toHaveTextContent(
      /Disconnected from Acme\. Next message starts a fresh independent session\./i,
    );
  });

  it("assembles live deltas and does not let stale running updates overwrite deltas or completed turns", () => {
    const qc = new QueryClient();
    const chat = makeChat({ is_running: true });
    const runningMsg = makeMessage({
      id: "msg-stream",
      role: "assistant",
      content: "",
      status: "running",
    });
    qc.setQueryData<StandaloneChatGetResult>(queryKeys.standaloneChat(chat.id), {
      chat,
      messages: [runningMsg],
      has_more: false,
    });

    applyStandaloneChatDelta(qc, {
      chat_id: chat.id,
      message_id: runningMsg.id,
      seq: 1,
      delta: "Hello ",
    });
    applyStandaloneChatDelta(qc, {
      chat_id: chat.id,
      message_id: runningMsg.id,
      seq: 2,
      delta: "world!",
    });

    const afterDeltas = qc.getQueryData<StandaloneChatGetResult>(queryKeys.standaloneChat(chat.id));
    expect(afterDeltas?.messages[0]?.content).toBe("Hello world!");

    // Stale running placeholder must not clobber streamed deltas.
    applyStandaloneChatUpdated(qc, chat, { ...runningMsg, content: "" });
    const afterStaleRunning = qc.getQueryData<StandaloneChatGetResult>(
      queryKeys.standaloneChat(chat.id),
    );
    expect(afterStaleRunning?.messages[0]?.content).toBe("Hello world!");

    // Completed turn must not be reverted to running.
    const completed = { ...runningMsg, content: "Hello world!", status: "complete" as const };
    applyStandaloneChatUpdated(qc, { ...chat, is_running: false }, completed);
    applyStandaloneChatUpdated(qc, chat, { ...runningMsg, content: "" });
    const afterCompleted = qc.getQueryData<StandaloneChatGetResult>(
      queryKeys.standaloneChat(chat.id),
    );
    expect(afterCompleted?.messages[0]?.status).toBe("complete");
    expect(afterCompleted?.messages[0]?.content).toBe("Hello world!");
  });

  it("navigates from FirstCompanyPage to /chat with zero companies", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/",
      routes: [
        { index: true, element: <FirstCompanyPage /> },
        { path: "chat", element: <StandaloneChatPage /> },
        { path: "chat/:chatId", element: <StandaloneChatPage /> },
      ],
      serverApiLevel: STANDALONE_CHAT_API_LEVEL,
      handlers: {
        "companies.list": () => ({ companies: [] }),
        "harness.list": () => ({ harnesses: CONNECTED_HARNESSES }),
        "standalone_chat.list": () => ({ chats: [] }),
      },
    });

    const computerNav = await screen.findByRole("navigation", { name: "Computer navigation" });
    await user.click(within(computerNav).getByRole("link", { name: /Chat/i }));
    expect(await screen.findByText(/Start an independent chat/i)).toBeInTheDocument();
  });

  it("switches mobile pane to conversation on + New chat and back to list on Back", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/chat",
      routes: [
        { path: "chat", element: <StandaloneChatPage /> },
        { path: "chat/:chatId", element: <StandaloneChatPage /> },
      ],
      serverApiLevel: STANDALONE_CHAT_API_LEVEL,
      handlers: {
        "harness.list": () => ({ harnesses: CONNECTED_HARNESSES }),
        "standalone_chat.list": () => ({ chats: [makeChat()] }),
      },
    });

    const listRail = await screen.findByRole("complementary", { name: "Chats" });
    const conversation = screen.getByRole("region", { name: "Conversation" });
    expect(listRail.className).toContain("flex");
    expect(conversation.className).toContain("hidden");

    await user.click(within(listRail).getByRole("button", { name: /New chat/i }));
    expect(conversation.className).not.toContain("hidden");
    expect(listRail.className).toContain("hidden");

    await user.click(within(conversation).getByRole("button", { name: "Back to chats" }));
    expect(listRail.className).not.toContain("hidden");
    expect(conversation.className).toContain("hidden");
  });

  it("renders loading and 404 states for /chat/:chatId without rendering a New chat composer", async () => {
    await renderInShell({
      entry: "/chat/missing-id",
      routes: [
        { path: "chat", element: <StandaloneChatPage /> },
        { path: "chat/:chatId", element: <StandaloneChatPage /> },
      ],
      serverApiLevel: STANDALONE_CHAT_API_LEVEL,
      handlers: {
        "harness.list": () => ({ harnesses: CONNECTED_HARNESSES }),
        "standalone_chat.list": () => ({ chats: [] }),
        "standalone_chat.get": () => {
          throw new Error("not found");
        },
      },
    });

    expect(await screen.findByRole("heading", { name: /Chat not found/i })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Start a new chat/i })).toBeInTheDocument();
    expect(screen.queryByLabelText("Chat message")).not.toBeInTheDocument();
  });

  it("loads earlier messages when clicking Load earlier messages", async () => {
    const user = userEvent.setup();
    const getCalls: Array<Record<string, unknown>> = [];
    const chat = makeChat();
    const olderMsg = makeMessage({ id: "msg-0", content: "Earlier question" });
    const newerMsg = makeMessage({ id: "msg-1", content: "Latest question" });

    await renderInShell({
      entry: "/chat/sc-1",
      routes: [
        { path: "chat", element: <StandaloneChatPage /> },
        { path: "chat/:chatId", element: <StandaloneChatPage /> },
      ],
      serverApiLevel: STANDALONE_CHAT_API_LEVEL,
      handlers: {
        "harness.list": () => ({ harnesses: CONNECTED_HARNESSES }),
        "standalone_chat.list": () => ({ chats: [chat] }),
        "standalone_chat.get": (params) => {
          const p = params as Record<string, unknown>;
          getCalls.push(p);
          if (p.before_message_id === "msg-1") {
            return { chat, messages: [olderMsg], has_more: false };
          }
          return { chat, messages: [newerMsg], has_more: true };
        },
      },
    });

    expect(await screen.findByText("Latest question")).toBeInTheDocument();
    const loadBtn = await screen.findByRole("button", { name: /Load earlier messages/i });
    await user.click(loadBtn);

    expect(await screen.findByText("Earlier question")).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /Load earlier messages/i }),
    ).not.toBeInTheDocument();
    expect(getCalls).toContainEqual({
      chat_id: "sc-1",
      limit: 100,
      before_message_id: "msg-1",
    });
  });
});

it("merges a control response and skill turn with live messages by id and keeps expanded instructions private", async () => {
  const chat = makeChat();
  const notice = makeMessage({
    id: "control",
    role: "assistant",
    message_kind: "command_notice",
    content: "No usage yet",
    invocation: {
      kind: "session_command",
      command: "/cost",
      label: "Cost",
      execution_mode: "control_plane",
    },
  });
  const user = makeMessage({
    id: "request",
    content: "Private instructions",
    invocation: {
      kind: "skill",
      command: "/review",
      label: "Review",
      execution_mode: "skill_expansion",
      args: "the budget",
    },
  });
  const reply = makeMessage({ id: "answer", role: "assistant", content: "All done" });
  const { calls, emitInstall } = await renderInShell({
    entry: "/chat/sc-1",
    routes: [{ path: "chat/:chatId", element: <StandaloneChatPage /> }],
    serverApiLevel: 56,
    handlers: {
      "companies.list": () => ({ companies: [] }),
      "harness.list": () => ({ harnesses: CONNECTED_HARNESSES }),
      "standalone_chat.list": () => ({ chats: [chat] }),
      "standalone_chat.get": () => ({ chat, messages: [], has_more: false }),
      "slash.catalog": () => ({ entries: [] }),
      "slash.execute": (p) => ({
        outcome:
          p.input === "/cost"
            ? {
                kind: "control_notice",
                notice: notice.content,
                updated_chat: chat,
                message: notice,
              }
            : {
                kind: "dispatch_ready",
                invocation: user.invocation,
                expanded_prompt_preview: "Private instructions",
              },
      }),
      "standalone_chat.send": (p) =>
        p.content === "/notice"
          ? { user_message: notice, assistant_message: notice }
          : { user_message: user, assistant_message: reply },
    },
  });
  const input = await screen.findByLabelText("Chat message");
  function send(value: string) {
    fireEvent.change(input, { target: { value } });
    fireEvent.keyDown(input, { key: "Enter" });
  }
  send("/cost");
  expect(await screen.findByText("No usage yet")).toHaveClass("slash-notice");
  expect(calls.some((c) => c.method === "standalone_chat.send")).toBe(false);
  send("/review the budget");
  await screen.findByText("All done");
  send("/notice");
  await waitFor(() =>
    expect(calls.filter((c) => c.method === "standalone_chat.send")).toHaveLength(2),
  );
  for (const message of [notice, user, reply])
    await emitInstall("standalone_chat.updated", { chat, message });
  expect(calls.find((c) => c.method === "standalone_chat.send")?.params.content).toBe(
    "/review the budget",
  );
  for (const text of ["No usage yet", "/review", "the budget", "All done"])
    expect(screen.getAllByText(text)).toHaveLength(1);
  expect(screen.queryByText("Private instructions")).toBeNull();
});

it.each([
  ["/compact focus", 20],
  ["/compress", 10],
] as const)("orders the %s pair when the running row arrives first", async (input, time) => {
  const chat = makeChat();
  const user = makeMessage({
    id: "command",
    created_at: 10,
    content: input,
    invocation: {
      kind: "session_command",
      label: "Compact",
      command: input.split(" ")[0]!,
      execution_mode: "control_plane",
    },
  });
  const assistant = makeMessage({
    id: "progress",
    role: "assistant",
    status: "running",
    created_at: time,
    content: "",
  });
  const { calls, sockets, emitInstall, queryClient } = await renderInShell({
    entry: "/chat/sc-1",
    serverApiLevel: 56,
    routes: [{ path: "chat/:chatId", element: <StandaloneChatPage /> }],
    handlers: {
      "companies.list": () => ({ companies: [] }),
      "harness.list": () => ({ harnesses: CONNECTED_HARNESSES }),
      "standalone_chat.list": () => ({ chats: [chat] }),
      "standalone_chat.get": () => ({ chat, messages: [], has_more: false }),
      "standalone_chat.send": () => NEVER_ANSWERED,
      "slash.catalog": () => ({ entries: [] }),
    },
  });
  const composer = await screen.findByRole("combobox", { name: "Chat message" });
  fireEvent.change(composer, { target: { value: input } });
  fireEvent.keyDown(composer, { key: "Enter" });
  const socket = sockets[0]!;
  await waitFor(() =>
    expect(socket.sent.some((frame) => frame.method === "standalone_chat.send")).toBe(true),
  );
  const request = socket.sent.find((frame) => frame.method === "standalone_chat.send");
  expect(request?.params).toEqual({ chat_id: chat.id, content: input });
  expect(calls.some((c) => c.method === "slash.execute")).toBe(false);
  await emitInstall("standalone_chat.updated", {
    chat: { ...chat, is_running: true },
    message: assistant,
  });
  await act(async () =>
    socket.replyOk(request!.id, { user_message: user, assistant_message: assistant }),
  );
  await screen.findByText("Compacting earlier messages…");
  await emitInstall("standalone_chat.updated", {
    chat: { ...chat, is_running: true },
    message: user,
  });
  const cached = queryClient.getQueryData<StandaloneChatGetResult>(
    queryKeys.standaloneChat(chat.id),
  );
  expect(cached?.messages.map((m) => m.id)).toEqual(["command", "progress"]);
  await emitInstall("standalone_chat.updated", {
    chat,
    message: {
      ...assistant,
      status: "complete",
      message_kind: "command_notice",
      content: "Compaction finished",
    },
  });
  expect(await screen.findByText("Compaction finished")).toHaveClass("slash-notice");
  expect(screen.queryByText("Compacting earlier messages…")).toBeNull();
});

it.each(["/skills", "/help"])(
  "handles %s and queries before creating a chat, without a harness",
  async (command) => {
    const { calls, router } = await renderInShell({
      entry: "/chat",
      serverApiLevel: 56,
      companies: [],
      routes: [
        { path: "chat", element: <StandaloneChatPage /> },
        { path: "skills", element: <p>Skill workspace</p> },
      ],
      handlers: {
        "companies.list": () => ({ companies: [] }),
        "slash.catalog": () => ({ entries: [] }),
        "slash.execute": (p) => ({
          outcome: { kind: "control_notice", notice: "Result for " + p.input },
        }),
      },
    });
    await screen.findByText(/No agent tool is connected yet/);
    const input = screen.getByLabelText("Chat message");
    for (const text of ["/harness", command + " notes", command]) {
      fireEvent.change(input, { target: { value: text } });
      fireEvent.click(screen.getByRole("button", { name: "Send" }));
      if (text !== command) {
        await screen.findByText("Result for " + text);
        expect(router.state.location.pathname).toBe("/chat");
      }
    }
    await screen.findByText("Skill workspace");
    expect(calls.filter((c) => c.method === "slash.execute").map((c) => c.params)).toEqual([
      { surface: "chat", input: "/harness" },
      { surface: "chat", input: command + " notes" },
    ]);
    expect(calls.some((c) => c.method === "standalone_chat.create")).toBe(false);
  },
);

it("lets the server derive the company and keeps filtered results in a running chat", async () => {
  const chat = makeChat({ is_running: true, company_id: "another", company_name: "Another" });
  const { calls, router } = await renderInShell({
    entry: "/chat/sc-1",
    serverApiLevel: 56,
    routes: [{ path: "chat/:chatId", element: <StandaloneChatPage /> }],
    handlers: {
      "companies.list": () => ({ companies: [] }),
      "harness.list": () => ({ harnesses: CONNECTED_HARNESSES }),
      "standalone_chat.list": () => ({ chats: [chat] }),
      "standalone_chat.get": () => ({ chat, messages: [], has_more: false }),
      "slash.catalog": () => ({ entries: [] }),
      "slash.execute": (p) => ({
        outcome: { kind: "control_notice", notice: "Matches for " + p.input },
      }),
    },
  });
  const input = await screen.findByLabelText("Chat message");
  for (const command of ["/skills notes", "/help work"]) {
    fireEvent.change(input, { target: { value: command } });
    fireEvent.keyDown(input, { key: "Enter" });
    await screen.findByText("Matches for " + command);
    expect(router.state.location.pathname).toBe("/chat/sc-1");
  }
  const requests = calls.filter((c) => c.method === "slash.catalog");
  expect(requests.length).toBeGreaterThan(0);
  for (const { params } of requests) {
    expect(params.chat_id).toBe(chat.id);
    expect(params).not.toHaveProperty("company_id");
  }
  expect(calls.some((c) => c.method === "standalone_chat.send")).toBe(false);
});
