import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { NotificationsCard } from "../components/NotificationsCard";
import type { PushBrowser, PushSubscriptionLike } from "../lib/push";
import { mountHosted } from "../test/hostedHarness";

function standIn() {
  let permission: NotificationPermission = "default";
  let current: PushSubscriptionLike | null = null;
  const applicationServerKeys: Uint8Array[] = [];
  const browser: PushBrowser = {
    secure: true,
    supported: true,
    permission: () => permission,
    // A permission prompt is a tap's result: this stand-in only answers when asked by one.
    requestPermission: async () => {
      permission = "granted";
      return permission;
    },
    registration: async () => ({
      pushManager: {
        getSubscription: async () => current,
        subscribe: async (options) => {
          applicationServerKeys.push(options.applicationServerKey);
          current = {
            endpoint: "http://127.0.0.1:9999/push/abc",
            toJSON: () => ({ endpoint: "http://127.0.0.1:9999/push/abc", keys: { p256dh: "P256", auth: "AUTH" } }),
            unsubscribe: async () => {
              current = null;
              return true;
            },
          };
          return current;
        },
      },
    }),
  };
  return { browser, applicationServerKeys, hasSubscription: () => current !== null };
}

describe("notifications through Connect", () => {
  it("subscribes with the service's key, registers the endpoint with the service, and sends the keys to the computer", async () => {
    const { browser, applicationServerKeys, hasSubscription } = standIn();
    const pushServer = {
      publicKey: vi.fn(async () => "BAEC_w"),
      subscribe: vi.fn(async () => undefined),
      unsubscribe: vi.fn(async () => undefined),
      test: vi.fn(async () => undefined),
    };
    const view = mountHosted(<NotificationsCard browser={browser} />, { session: { pushServer } });
    await view.open();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Turn on notifications" }));
    await waitFor(() => expect(screen.getByTestId("notifications-state")).toHaveAttribute("data-state", "on"));
    expect(pushServer.publicKey).toHaveBeenCalled();
    expect(applicationServerKeys[0]).toEqual(new Uint8Array([4, 1, 2, 255]));
    expect(pushServer.subscribe).toHaveBeenCalledWith({
      endpoint: "http://127.0.0.1:9999/push/abc",
      keys: { p256dh: "P256", auth: "AUTH" },
    });
    // The computer's own key (`push.public_key`) is never asked for: the service's is used.
    expect(view.calls.some((c) => c.method === "push.public_key")).toBe(false);

    await user.click(screen.getByRole("button", { name: "Send a test" }));
    await waitFor(() => expect(pushServer.test).toHaveBeenCalled());

    await user.click(screen.getByRole("button", { name: "Turn off" }));
    await waitFor(() => expect(screen.getByTestId("notifications-state")).toHaveAttribute("data-state", "off"));
    expect(pushServer.unsubscribe).toHaveBeenCalledWith("http://127.0.0.1:9999/push/abc");
    expect(hasSubscription()).toBe(false);
  });

  it("turning off when the computer cannot be reached but the service let go: drops the browser's subscription, says off, and says the computer was not told", async () => {
    const { browser, hasSubscription } = standIn();
    const pushServer = {
      publicKey: async () => "BAEC_w",
      subscribe: async () => undefined,
      unsubscribe: async () => ({ computerTold: false }),
      test: async () => undefined,
    };
    const view = mountHosted(<NotificationsCard browser={browser} />, { session: { pushServer } });
    await view.open();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Turn on notifications" }));
    await waitFor(() => expect(screen.getByTestId("notifications-state")).toHaveAttribute("data-state", "on"));
    await user.click(screen.getByRole("button", { name: "Turn off" }));
    await waitFor(() => expect(screen.getByTestId("notifications-state")).toHaveAttribute("data-state", "off"));
    expect(hasSubscription()).toBe(false);
    expect(await screen.findByText(/computer could not be reached, so it was not told/)).toBeInTheDocument();
  });

  it("turning off when the service could not remove it is an error, and the card still says on", async () => {
    const { browser, hasSubscription } = standIn();
    const pushServer = {
      publicKey: async () => "BAEC_w",
      subscribe: async () => undefined,
      unsubscribe: async () => Promise.reject(new Error("The service did not answer.")),
      test: async () => undefined,
    };
    const view = mountHosted(<NotificationsCard browser={browser} />, { session: { pushServer } });
    await view.open();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Turn on notifications" }));
    await waitFor(() => expect(screen.getByTestId("notifications-state")).toHaveAttribute("data-state", "on"));
    await user.click(screen.getByRole("button", { name: "Turn off" }));
    expect(await screen.findByText("The service did not answer.")).toBeInTheDocument();
    expect(screen.getByTestId("notifications-state")).toHaveAttribute("data-state", "on");
    expect(hasSubscription()).toBe(true);
  });

  it("the permission prompt comes only from a tap: nothing asks on its own", async () => {
    const { browser } = standIn();
    const requestPermission = vi.spyOn(browser, "requestPermission");
    const view = mountHosted(<NotificationsCard browser={browser} />);
    await view.open();
    await screen.findByRole("button", { name: "Turn on notifications" });
    expect(requestPermission).not.toHaveBeenCalled();
  });

  it("leaves the browser unsubscribed when the computer cannot be told", async () => {
    const { browser, hasSubscription } = standIn();
    const pushServer = {
      publicKey: async () => "BAEC_w",
      subscribe: async () => Promise.reject(new Error("The computer did not answer.")),
      unsubscribe: async () => undefined,
      test: async () => undefined,
    };
    const view = mountHosted(<NotificationsCard browser={browser} />, { session: { pushServer } });
    await view.open();
    await userEvent.setup().click(await screen.findByRole("button", { name: "Turn on notifications" }));
    expect(await screen.findByText("The computer did not answer.")).toBeInTheDocument();
    expect(hasSubscription()).toBe(false);
  });
});
