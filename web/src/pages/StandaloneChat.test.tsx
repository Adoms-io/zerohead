import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { STANDALONE_CHAT_API_LEVEL } from "../api/serverInfo";
import type { StandaloneChatMessage, StandaloneChatSummary } from "../api/types";
import { renderInShell } from "../test/harness";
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
    expect(screen.queryByRole("navigation", { name: "Computer navigation" })).not.toBeInTheDocument();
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
        "standalone_chat.get": () => ({ chat: currentChat, messages: [...messages], has_more: false }),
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
});
