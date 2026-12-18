import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { CHAT_BRIDGE_API_LEVEL, CHAT_VOICE_NOTES_API_LEVEL } from "../api/serverInfo";
import type { ChatBridgeStatus, ChatChannelStatus } from "../api/types";
import { ADA, COMPANY, renderInShell } from "../test/harness";
import { mountHosted } from "../test/hostedHarness";
import { ChatBridgeCard } from "./ChatBridgeCard";

const UNCONFIGURED_STATUS: ChatBridgeStatus = {
  channels: [
    {
      platform: "telegram",
      state: "disconnected",
      token_set: false,
      paired: false,
      config: {
        enabled: true,
        titles_only: false,
        confirm_approvals: false,
        confirm_delete_by_reply: false,
        in_review_notify: false,
        max_tasks_per_hour: 10,
        voice_mode: "off",
        voice_confirm_first: true,
        voice_target: "task",
      },
      voice_api_key_set: false,
    },
  ],
};

const CONFIGURED_CHANNEL: ChatChannelStatus = {
  platform: "telegram",
  state: "connected",
  token_set: true,
  bot_label: "@zerohead_bot",
  paired: true,
  paired_label: "@alice",
  config: {
    enabled: true,
    default_company_id: COMPANY.id,
    default_agent_id: ADA.id,
    titles_only: false,
    confirm_approvals: false,
    confirm_delete_by_reply: false,
    in_review_notify: false,
    max_tasks_per_hour: 10,
    voice_mode: "off",
    voice_confirm_first: true,
    voice_target: "task",
  },
  voice_api_key_set: false,
};

const CONFIGURED_STATUS: ChatBridgeStatus = {
  channels: [CONFIGURED_CHANNEL],
};

describe("ChatBridgeCard", () => {
  it("is hidden below CHAT_BRIDGE_API_LEVEL", async () => {
    await renderInShell({
      entry: "/settings",
      serverApiLevel: CHAT_BRIDGE_API_LEVEL - 1,
      routes: [{ path: "/settings", element: <ChatBridgeCard /> }],
      handlers: {},
    });
    expect(screen.queryByTestId("chat-bridge-card")).toBeNull();
  });

  it("shows privacy notice, saves Telegram token, and toggles Titles only", async () => {
    let status = UNCONFIGURED_STATUS;
    const { calls } = await renderInShell({
      entry: "/settings",
      serverApiLevel: CHAT_BRIDGE_API_LEVEL,
      routes: [{ path: "/settings", element: <ChatBridgeCard /> }],
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "chat.status": () => status,
        "chat.configure": () => {
          status = CONFIGURED_STATUS;
          return status;
        },
        "chat.set_options": (params) => {
          status = {
            channels: [
              {
                ...CONFIGURED_CHANNEL,
                config: params.config as ChatChannelStatus["config"],
              },
            ],
          };
          return status;
        },
      },
    });

    await waitFor(() => {
      expect(screen.getByTestId("chat-bridge-card")).toBeTruthy();
    });
    expect(screen.getByTestId("chat-bridge-privacy-notice").textContent).toContain(
      "not end-to-end encrypted",
    );

    const tokenInput = screen.getByLabelText("Telegram bot token");
    fireEvent.change(tokenInput, { target: { value: "123456:TEST-TOKEN" } });
    fireEvent.click(screen.getByRole("button", { name: /Save & verify credentials/i }));

    await waitFor(() => {
      expect(screen.getByTestId("chat-bridge-state").textContent).toContain("@alice");
    });
    expect(calls.some((c) => c.method === "chat.configure")).toBe(true);

    const titlesOnly = screen.getByRole("checkbox", { name: /Titles only/i });
    fireEvent.click(titlesOnly);
    await waitFor(() => {
      expect(
        calls.some(
          (c) =>
            c.method === "chat.set_options" &&
            (c.params.config as { titles_only?: boolean })?.titles_only === true,
        ),
      ).toBe(true);
    });
  });

  it("allows emergency Pause, Unpair, and Disconnect on remote sessions while keeping setup local-only", async () => {
    const sent: Array<{ method: string; params: Record<string, unknown> }> = [];
    const view = mountHosted(<ChatBridgeCard />, {
      respond: (method, params) => {
        sent.push({ method, params: (params ?? {}) as Record<string, unknown> });
        if (method === "connect.status") {
          return {
            status: {},
            server: { version: "0.7.0", api_level: CHAT_BRIDGE_API_LEVEL, min_app_level: 1 },
          };
        }
        if (method === "companies.list") return { companies: [COMPANY] };
        if (method === "agents.list") return { agents: [ADA] };
        if (method === "chat.status") return CONFIGURED_STATUS;
        if (method === "chat.set_options") return CONFIGURED_STATUS;
        if (method === "chat.unpair") return UNCONFIGURED_STATUS;
        if (method === "chat.remove") return UNCONFIGURED_STATUS;
        return undefined;
      },
    });
    await view.open();

    await waitFor(() => {
      expect(screen.getByTestId("chat-bridge-remote-readonly")).toBeTruthy();
    });

    // Option checkboxes stay disabled remotely.
    expect(
      (screen.getByRole("checkbox", { name: /Titles only/i }) as HTMLInputElement).disabled,
    ).toBe(true);

    // Emergency Pause, Unpair, and Disconnect are visible and clickable remotely.
    fireEvent.click(screen.getByRole("button", { name: /^Pause$/i }));
    await waitFor(() => {
      expect(
        sent.some(
          (c) =>
            c.method === "chat.set_options" &&
            (c.params.config as { enabled?: boolean })?.enabled === false,
        ),
      ).toBe(true);
    });
    expect(screen.getByRole("button", { name: /^Unpair$/i })).toBeTruthy();
    expect(screen.getByRole("button", { name: /^Disconnect$/i })).toBeTruthy();
  });

  it("hides voice notes target below CHAT_VOICE_NOTES_API_LEVEL", async () => {
    await renderInShell({
      entry: "/settings",
      serverApiLevel: CHAT_VOICE_NOTES_API_LEVEL - 1,
      routes: [{ path: "/settings", element: <ChatBridgeCard /> }],
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "chat.status": () => CONFIGURED_STATUS,
      },
    });
    await waitFor(() => {
      expect(screen.getByTestId("chat-bridge-card")).toBeTruthy();
    });
    expect(screen.queryByLabelText("Voice notes target")).toBeNull();
    expect(screen.queryByRole("checkbox", { name: /Confirm voice notes before acting/i })).toBeNull();
  });

  it("shows and updates voice notes target at CHAT_VOICE_NOTES_API_LEVEL and links to voice settings", async () => {

    let status = CONFIGURED_STATUS;
    const { calls } = await renderInShell({
      entry: "/settings",
      serverApiLevel: CHAT_VOICE_NOTES_API_LEVEL,
      routes: [{ path: "/settings", element: <ChatBridgeCard /> }],
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "chat.status": () => status,
        "chat.set_options": (params) => {
          status = {
            channels: [
              {
                ...CONFIGURED_CHANNEL,
                config: params.config as ChatChannelStatus["config"],
              },
            ],
          };
          return status;
        },
      },
    });

    const select = (await screen.findByLabelText("Voice notes target")) as HTMLSelectElement;
    expect(select.value).toBe("task");
    expect(select.disabled).toBe(false);

    const confirmToggle = screen.getByRole("checkbox", {
      name: /Confirm voice notes before acting/i,
    }) as HTMLInputElement;
    expect(confirmToggle.checked).toBe(true);
    expect(confirmToggle.disabled).toBe(false);

    fireEvent.click(confirmToggle);
    await waitFor(() => {
      expect(
        calls.some(
          (c) =>
            c.method === "chat.set_options" &&
            (c.params.config as { voice_confirm_first?: boolean })?.voice_confirm_first === false,
        ),
      ).toBe(true);
    });

    const link = screen.getByRole("link", { name: /Settings → Tools & integrations → Voice/i });
    expect(link.getAttribute("href")).toBe("/settings/tools#voice");

    fireEvent.change(select, { target: { value: "note_and_task" } });
    await waitFor(() => {
      expect(
        calls.some(
          (c) =>
            c.method === "chat.set_options" &&
            (c.params.config as { voice_target?: string })?.voice_target === "note_and_task",
        ),
      ).toBe(true);
    });
  });

  it("disables voice notes target selector on remote sessions", async () => {
    const view = mountHosted(<ChatBridgeCard />, {
      respond: (method) => {
        if (method === "connect.status") {
          return {
            status: {},
            server: { version: "0.7.0", api_level: CHAT_VOICE_NOTES_API_LEVEL, min_app_level: 1 },
          };
        }
        if (method === "companies.list") return { companies: [COMPANY] };
        if (method === "agents.list") return { agents: [ADA] };
        if (method === "chat.status") return CONFIGURED_STATUS;
        return undefined;
      },
    });
    await view.open();

    const select = (await screen.findByLabelText("Voice notes target")) as HTMLSelectElement;
    expect(select.disabled).toBe(true);
    expect(
      (
        screen.getByRole("checkbox", {
          name: /Confirm voice notes before acting/i,
        }) as HTMLInputElement
      ).disabled,
    ).toBe(true);
  });
});
