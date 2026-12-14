import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiProvider } from "../api/provider";
import { ZeroheadClient } from "../api/ws";
import type { PushBrowser, PushSubscriptionLike } from "../lib/push";
import { FakeWebSocket, SAMPLE_DEVICE } from "../test/fakeSocket";
import { SettingsPage } from "../pages/SettingsPage";
import { MemoryRouter } from "react-router";
import { NotificationsCard } from "./NotificationsCard";

function standInBrowser(
  options: {
    secure?: boolean;
    supported?: boolean;
    permission?: NotificationPermission;
    asked?: NotificationPermission;
    existing?: boolean;
  } = {},
) {
  let permission = options.permission ?? "default";
  let current: PushSubscriptionLike | null = options.existing
    ? makeSubscription("https://push.example.invalid/existing")
    : null;
  const subscribeSpy = vi.fn();
  const browser: PushBrowser = {
    secure: options.secure ?? true,
    supported: options.supported ?? true,
    permission: () => permission,
    requestPermission: async () => {
      permission = options.asked ?? "granted";
      return permission;
    },
    registration: async () => ({
      pushManager: {
        getSubscription: async () => current,
        subscribe: async (opts) => {
          subscribeSpy(opts);
          current = makeSubscription("https://push.example.invalid/new");
          return current;
        },
      },
    }),
  };
  return { browser, subscribeSpy, hasSubscription: () => current !== null };

  function makeSubscription(endpoint: string): PushSubscriptionLike {
    return {
      endpoint,
      toJSON: () => ({ endpoint, keys: { p256dh: "p", auth: "a" } }),
      unsubscribe: async () => {
        current = null;
        return true;
      },
    };
  }
}

function mount(
  browser: PushBrowser,
  respond: (method: string, params: Record<string, unknown>, ws: FakeWebSocket, id: string) => boolean | void = () => false,
  ui: "card" | "settings" = "card",
) {
  window.localStorage.setItem("zerohead.device_token", "tok-1");
  window.localStorage.setItem("zerohead.active_company_id", "comp-1");
  const calls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const sockets: FakeWebSocket[] = [];
  const client = new ZeroheadClient({
    createSocket: () => {
      const ws = new FakeWebSocket();
      ws.onSend = (frame, socket) => {
        const params = (frame.params ?? {}) as Record<string, unknown>;
        calls.push({ method: frame.method, params });
        if (respond(frame.method, params, socket, frame.id)) return;
        if (frame.method === "auth.login") return socket.replyOk(frame.id, { device: SAMPLE_DEVICE });
        if (frame.method === "events.subscribe") return socket.replyOk(frame.id, {});
        if (frame.method === "push.public_key") return socket.replyOk(frame.id, { public_key: "BAEC_w" });
        if (frame.method === "devices.list") return socket.replyOk(frame.id, { devices: [SAMPLE_DEVICE] });
        socket.replyOk(frame.id, {});
      };
      sockets.push(ws);
      return ws;
    },
  });
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={queryClient}>
      <ApiProvider client={client}>
        <MemoryRouter>
          {ui === "card" ? <NotificationsCard browser={browser} /> : <SettingsPage section="notifications" />}
        </MemoryRouter>
      </ApiProvider>
    </QueryClientProvider>,
  );
  return {
    calls,
    open: () =>
      act(async () => {
        sockets[0]!.triggerOpen();
      }),
  };
}

describe("Notifications on this device", () => {
  afterEach(() => {
    window.localStorage.clear();
  });

  it("on plain http it says push needs a secure page, in one sentence, and shows no button", async () => {
    const { browser } = standInBrowser({ secure: false, supported: false });
    const view = mount(browser);
    await view.open();
    const state = await screen.findByTestId("notifications-state");
    expect(state).toHaveAttribute("data-state", "insecure");
    expect(state).toHaveTextContent(/need a secure page \(https, or this computer's own localhost\), and this address is plain http\./);
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("a browser without push says it is not available here", async () => {
    const { browser } = standInBrowser({ supported: false });
    const view = mount(browser);
    await view.open();
    const state = await screen.findByTestId("notifications-state");
    expect(state).toHaveAttribute("data-state", "unsupported");
    expect(state).toHaveTextContent(/Not available here/);
    expect(state).toHaveTextContent(/Home Screen/);
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("blocked in the browser's settings says where to fix it and offers no button that cannot work", async () => {
    const { browser } = standInBrowser({ permission: "denied" });
    const view = mount(browser);
    await view.open();
    const state = await screen.findByTestId("notifications-state");
    expect(state).toHaveAttribute("data-state", "blocked");
    expect(state).toHaveTextContent(/Blocked in this browser's settings/);
    expect(screen.queryByRole("button", { name: /Turn on/ })).toBeNull();
  });

  it("off, then on: asks permission, subscribes with the server's key and registers the subscription", async () => {
    const user = userEvent.setup();
    const { browser, subscribeSpy } = standInBrowser();
    const view = mount(browser);
    await view.open();
    expect(await screen.findByTestId("notifications-state")).toHaveAttribute("data-state", "off");

    await user.click(screen.getByRole("button", { name: "Turn on notifications" }));
    await waitFor(() => expect(screen.getByTestId("notifications-state")).toHaveAttribute("data-state", "on"));
    expect(screen.getByText("Notifications are on for this device.")).toBeInTheDocument();
    expect(Array.from(subscribeSpy.mock.calls[0]![0].applicationServerKey as Uint8Array)).toEqual([4, 1, 2, 255]);
    expect(view.calls.find((c) => c.method === "push.subscribe")!.params).toEqual({
      subscription: { endpoint: "https://push.example.invalid/new", keys: { p256dh: "p", auth: "a" } },
    });
    expect(screen.getByRole("button", { name: "Send a test" })).toBeInTheDocument();
  });

  it("a refused permission prompt ends as 'blocked' without registering anything", async () => {
    const user = userEvent.setup();
    const { browser, subscribeSpy } = standInBrowser({ asked: "denied" });
    const view = mount(browser);
    await view.open();
    await user.click(await screen.findByRole("button", { name: "Turn on notifications" }));
    await waitFor(() => expect(screen.getByTestId("notifications-state")).toHaveAttribute("data-state", "blocked"));
    expect(subscribeSpy).not.toHaveBeenCalled();
    expect(view.calls.some((c) => c.method === "push.subscribe")).toBe(false);
  });

  it("on: sends a test, and turns off by telling the server and then the browser", async () => {
    const user = userEvent.setup();
    const { browser, hasSubscription } = standInBrowser({ permission: "granted", existing: true });
    const view = mount(browser);
    await view.open();
    await waitFor(() => expect(screen.getByTestId("notifications-state")).toHaveAttribute("data-state", "on"));
    // The browser's subscription is registered again, in case the server forgot it.
    await waitFor(() => expect(view.calls.some((c) => c.method === "push.subscribe")).toBe(true));

    await user.click(screen.getByRole("button", { name: "Send a test" }));
    expect(await screen.findByText(/Test sent/)).toBeInTheDocument();
    expect(view.calls.some((c) => c.method === "push.test")).toBe(true);

    await user.click(screen.getByRole("button", { name: "Turn off" }));
    await waitFor(() => expect(screen.getByTestId("notifications-state")).toHaveAttribute("data-state", "off"));
    expect(view.calls.find((c) => c.method === "push.unsubscribe")!.params).toEqual({
      endpoint: "https://push.example.invalid/existing",
    });
    expect(hasSubscription()).toBe(false);
  });

  it("shows the server's answer when a test cannot be sent", async () => {
    const user = userEvent.setup();
    const { browser } = standInBrowser({ permission: "granted", existing: true });
    const view = mount(browser, (method, _params, ws, id) => {
      if (method === "push.test") {
        ws.replyError(id, "invalid", "this device has no push subscription");
        return true;
      }
    });
    await view.open();
    await user.click(await screen.findByRole("button", { name: "Send a test" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("this device has no push subscription");
  });

  it("a failed subscription on the server leaves the card off and says why", async () => {
    const user = userEvent.setup();
    const { browser, hasSubscription } = standInBrowser();
    const view = mount(browser, (method, _params, ws, id) => {
      if (method === "push.subscribe") {
        ws.replyError(id, "invalid", "the endpoint must be https");
        return true;
      }
    });
    await view.open();
    await user.click(await screen.findByRole("button", { name: "Turn on notifications" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("the endpoint must be https");
    expect(screen.getByTestId("notifications-state")).toHaveAttribute("data-state", "off");
    expect(hasSubscription()).toBe(false);
  });

  it("waits for the WebSocket connection before re-registering and retries after a transient failure", async () => {
    let attempts = 0;
    const { browser } = standInBrowser({ permission: "granted", existing: true });
    const view = mount(browser, (method, _params, ws, id) => {
      if (method === "push.subscribe") {
        attempts += 1;
        if (attempts === 1) {
          ws.replyError(id, "internal", "temporary");
          return true;
        }
      }
    });
    // State becomes "on" locally while still disconnected: no RPC sent yet.
    await waitFor(() =>
      expect(screen.getByTestId("notifications-state")).toHaveAttribute("data-state", "on"),
    );
    expect(view.calls.some((c) => c.method === "push.subscribe")).toBe(false);

    // Once connected, it tries, fails once, and retries automatically.
    await view.open();
    await waitFor(() => expect(attempts).toBe(1));
    await waitFor(() => expect(attempts).toBe(2), { timeout: 3000 });
  });

  it("on a computer that has it, a desktop starts with live status off and the switch saves", async () => {
    const user = userEvent.setup();
    const { browser } = standInBrowser();
    const view = mount(browser, (method, params, ws, id) => {
      if (method === "auth.login") {
        ws.replyOk(id, {
          device: SAMPLE_DEVICE,
          server: { version: "0.12.0", api_level: 29, min_app_level: 1 },
        });
        return true;
      }
      if (method === "push.subscribe") {
        ws.replyOk(id, { live: params.live === true });
        return true;
      }
      if (method === "push.set_live") {
        ws.replyOk(id, { live: params.live });
        return true;
      }
    });
    await view.open();
    await user.click(await screen.findByRole("button", { name: "Turn on notifications" }));
    await waitFor(() => expect(screen.getByTestId("notifications-state")).toHaveAttribute("data-state", "on"));
    expect(view.calls.find((call) => call.method === "push.subscribe")!.params.live).toBe(false);
    const live = await screen.findByRole("switch", { name: "Live status" });
    expect(live).not.toBeChecked();
    await user.click(live);
    await waitFor(() => expect(screen.getByRole("switch", { name: "Live status" })).toBeChecked());
    expect(view.calls.find((call) => call.method === "push.set_live")!.params).toEqual({ live: true });
  });

  it("mentions spend-recording faults in the notification explanation", async () => {
    const { browser } = standInBrowser();
    const view = mount(browser);
    await view.open();
    expect(await screen.findByText(/spend cannot be recorded/i)).toBeInTheDocument();
  });

  it("the Settings screen includes the card and, in a browser without push (jsdom), says so instead of failing", async () => {
    // Settings uses the real browser object, which in jsdom has no push APIs.
    const view = mount(standInBrowser().browser, undefined, "settings");
    await view.open();
    expect(await screen.findByText("Notifications on this device")).toBeInTheDocument();
    const state = await screen.findByTestId("notifications-state");
    expect(["unsupported", "insecure"]).toContain(state.getAttribute("data-state"));
  });
});
