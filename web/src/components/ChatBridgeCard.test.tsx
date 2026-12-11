import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { CHAT_BRIDGE_API_LEVEL } from "../api/serverInfo";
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
});
