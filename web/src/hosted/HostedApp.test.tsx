import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode, Suspense, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeChannel } from "../test/fakeChannel";
import { DeviceClosed, DeviceRequestError } from "./device";
import type { AccountInfo, ComputerRecord, DeviceRecord } from "./service";

const ACCOUNT: AccountInfo = {
  user: { id: "u1", email: "owner@example.com", name: "Owner" },
  plan: { id: "free", max_computers: 1, max_devices: 1 },
  usage: { computers: 1, devices: 1 },
};
const DEVICE: DeviceRecord = {
  id: "dev-9",
  user_id: "u1",
  name: "Pixel 9",
  public_key: "AQID",
  public_key_hash: "h",
  created_at: 1,
  updated_at: 1,
};
const COMPUTER: ComputerRecord = {
  id: "comp-1",
  user_id: "u1",
  name: "Studio Mac",
  public_key: "pk",
  created_at: 1,
  updated_at: 1,
  last_seen_at: null,
  online: true,
};

// The build flag: this file tests the hosted build.
vi.hoisted(() => {
  (globalThis as { __ZEROHEAD_HOSTED__?: boolean }).__ZEROHEAD_HOSTED__ = true;
});

const world = vi.hoisted(() => ({
  account: null as unknown,
  devices: [] as unknown[],
  forgot: [] as Array<string | null>,
  signedOut: 0,
  failAccount: false,
  /** What `GET /v1/pairing/session` says: a device paired with a code, or nothing. */
  paired: null as unknown,
  pairedForgot: 0,
  pair: vi.fn(),
  connect: vi.fn(),
  listComputers: vi.fn(),
  register: vi.fn(),
  pushRemoved: [] as string[],
  /** Every device client the app made: a new key needs a new one. */
  clients: [] as unknown[],
  /** The press on a confirmation link: the token it was given. */
  confirm: vi.fn(),
}));

vi.mock("./service", async (original) => ({
  ...(await original<typeof import("./service")>()),
  createDeviceClient: () => {
    const client = {
      publicKey: async () => new Uint8Array([1, 2, 3]),
      register: world.register,
      pairedSession: async () => world.paired,
      pair: world.pair,
      listComputers: world.listComputers,
      connect: world.connect,
      setPushSubscription: async () => undefined,
    };
    world.clients.push(client);
    return client;
  },
  getAccount: async () => {
    if (world.failAccount) throw new TypeError("Failed to fetch");
    return world.account;
  },
  listDevices: async () => world.devices,
  signOut: async () => {
    world.signedOut += 1;
    world.account = null;
  },
  signIn: async () => {
    world.account = ACCOUNT;
  },
  forgetDevice: async (id: string | null, paired = false) => {
    world.forgot.push(id);
    if (paired) world.pairedForgot += 1;
    world.devices = [];
    world.paired = null;
  },
  removePushSubscription: async (id: string) => {
    world.pushRemoved.push(id);
  },
  vapidPublicKey: async () => "key",
  confirmMarketing: (token: string) => world.confirm(token),
}));

import HostedApp from "./HostedApp";

/** A computer behind the channel: it answers what the app asks, as zerohead would. */
function computerBehind(channel: FakeChannel, answers: Record<string, unknown> = {}) {
  const original = channel.send.bind(channel);
  channel.send = async (message: Uint8Array) => {
    await original(message);
    const request = JSON.parse(new TextDecoder().decode(message.subarray(1))) as { id: string; method: string };
    if (request.method in answers) {
      channel.deliver(JSON.stringify({ id: request.id, ...(answers[request.method] as object) }));
      return;
    }
    const results: Record<string, unknown> = {
      "connect.status": { server: { version: "0.1.0", api_level: 1, min_app_level: 1 }, status: { linked: true, service_url: "https://connect.test", computer_id: "comp-1", account: null, relay: "online", detail: null, retry_at: null, devices: [] } },
      "devices.list": { devices: [{ id: "local-1", name: "Pixel 9", created_at: 1, last_seen_at: 2, connect_device_id: "dev-9" }] },
      "companies.list": { companies: [{ id: "c1", name: "Acme Robotics", created_at: 1, updated_at: 1 }] },
    };
    channel.deliver(JSON.stringify({ id: request.id, ok: true, result: results[request.method] ?? {} }));
  };
  return channel;
}

function mountApp(around: (app: ReactNode) => ReactNode = (app) => app) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(around(
    <QueryClientProvider client={queryClient}>
      <HostedApp />
    </QueryClientProvider>,
  ));
}

beforeEach(() => {
  world.account = null;
  world.paired = null;
  world.pairedForgot = 0;
  world.pair.mockReset();
  world.devices = [];
  world.forgot = [];
  world.signedOut = 0;
  world.failAccount = false;
  world.clients.length = 0;
  world.pushRemoved.length = 0;
  world.connect.mockReset();
  world.listComputers.mockReset().mockResolvedValue([COMPUTER]);
  world.register.mockReset().mockResolvedValue(DEVICE);
  world.confirm.mockReset().mockResolvedValue("confirmed");
  window.localStorage.clear();
  window.history.replaceState(null, "", "/");
});
afterEach(() => {
  vi.restoreAllMocks();
});

describe("the hosted app", () => {
  it("opens a confirmation link on its own screen, takes the token out of the address, and asks for no session", async () => {
    const token = ["made", "up", "link", "token"].join("-");
    window.history.replaceState(null, "", `/confirm-email#t=${token}`);
    world.failAccount = true;
    mountApp();
    expect(screen.getByRole("heading", { name: "Email me news about zerohead?" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Yes, email me news" })).toBeInTheDocument();
    expect(window.location.hash).toBe("");
    expect(window.location.pathname).toBe("/confirm-email");
    // Nothing was confirmed by opening it, and the account was never asked for.
    expect(screen.queryByText("Cannot reach the service")).toBeNull();
    expect(screen.queryByRole("tab", { name: "Sign in" })).toBeNull();
  });

  it("keeps a confirmation link's token through a second render in StrictMode, and still takes it out of the address", async () => {
    const token = ["made", "up", "strict", "token"].join("-");
    window.history.replaceState(null, "", `/confirm-email#t=${token}`);
    mountApp((app) => <StrictMode>{app}</StrictMode>);
    expect(window.location.hash).toBe("");
    expect(window.location.pathname).toBe("/confirm-email");
    await userEvent.setup().click(screen.getByRole("button", { name: "Yes, email me news" }));
    expect(world.confirm.mock.calls).toEqual([[token]]);
  });

  it("keeps a confirmation link's token when the first render is thrown away before it is shown", async () => {
    const token = ["made", "up", "retried", "token"].join("-");
    window.history.replaceState(null, "", `/confirm-email#t=${token}`);
    // Something beside the app is not ready at the first render, so React drops that render
    // and makes the app again from nothing once it is.
    let ready = false;
    let release = () => {};
    const waiting = new Promise<void>((resolve) => {
      release = () => {
        ready = true;
        resolve();
      };
    });
    function NotReadyAtFirst() {
      if (!ready) throw waiting;
      return null;
    }
    mountApp((app) => (
      <Suspense fallback={null}>
        {app}
        <NotReadyAtFirst />
      </Suspense>
    ));
    expect(screen.queryByRole("button", { name: "Yes, email me news" })).toBeNull();
    await act(async () => {
      release();
      await waiting;
    });
    await userEvent.setup().click(await screen.findByRole("button", { name: "Yes, email me news" }));
    expect(world.confirm.mock.calls).toEqual([[token]]);
    expect(window.location.hash).toBe("");
  });

  it("starts at sign in when there is no account session", async () => {
    mountApp();
    expect(await screen.findByRole("button", { name: "Sign in" })).toBeInTheDocument();
  });

  it("says when the service cannot be reached, with a retry", async () => {
    world.failAccount = true;
    mountApp();
    expect(await screen.findByText("Cannot reach the service")).toBeInTheDocument();
    world.failAccount = false;
    await userEvent.setup().click(screen.getByRole("button", { name: /Try again/ }));
    expect(await screen.findByRole("button", { name: "Sign in" })).toBeInTheDocument();
  });

  it("goes from sign in, to registering this device, to the computer, to the app, with one computer opened at once", async () => {
    world.connect.mockImplementation(async () => computerBehind(new FakeChannel()));
    mountApp();
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Email"), "owner@example.com");
    await user.type(screen.getByLabelText("Password"), "correct horse battery");
    await user.click(screen.getByRole("button", { name: "Sign in" }));

    // This browser has no registration yet.
    expect(await screen.findByRole("heading", { name: "This device" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Register this device/ }));
    expect(world.register).toHaveBeenCalledTimes(1);

    // The only computer, online: opened without asking.
    await waitFor(() => expect(world.connect).toHaveBeenCalledWith({ computerId: "comp-1", deviceId: "dev-9" }));
    await waitFor(() => expect(screen.getAllByText("Acme Robotics").length).toBeGreaterThan(0), { timeout: 5_000 });
  });

  it("reuses a device this browser already registered, and opens the app after a connection", async () => {
    world.account = ACCOUNT;
    world.devices = [{ ...DEVICE, public_key: "AQID" }];
    world.connect.mockImplementation(async () => computerBehind(new FakeChannel()));
    mountApp();
    await waitFor(() => expect(world.connect).toHaveBeenCalledTimes(1));
    expect(world.register).not.toHaveBeenCalled();
    await waitFor(() => expect(screen.getAllByText("Acme Robotics").length).toBeGreaterThan(0), { timeout: 5_000 });
  });

  it("when the computer turns this device away it says so, and does not connect again by itself", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      world.account = ACCOUNT;
      world.devices = [{ ...DEVICE, public_key: "AQID" }];
      world.connect.mockRejectedValue(new DeviceClosed(4401, "device_refused"));
      mountApp();
      expect(await screen.findByText(/refused by the computer/)).toBeInTheDocument();
      expect(screen.getByLabelText("Allow command")).toHaveTextContent("zerohead connect allow dev-9");
      await act(async () => {
        await vi.advanceTimersByTimeAsync(5 * 60_000);
      });
      expect(world.connect).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("when the account session has ended, the connection says so and Sign in goes to the sign-in screen", async () => {
    world.account = ACCOUNT;
    world.devices = [{ ...DEVICE, public_key: "AQID" }];
    world.connect.mockRejectedValue(new DeviceRequestError(401, "unauthenticated", "Valid account session required"));
    mountApp();
    expect(await screen.findByText("You are signed out")).toBeInTheDocument();
    world.account = null;
    await userEvent.setup().click(screen.getByRole("button", { name: "Sign in" }));
    expect(await screen.findByRole("button", { name: "Sign in" })).toBeInTheDocument();
  });

  it("choosing another computer goes back to the list without opening the same one again", async () => {
    world.account = ACCOUNT;
    world.devices = [{ ...DEVICE, public_key: "AQID" }];
    world.connect.mockRejectedValue(new DeviceClosed(4002, "computer_offline"));
    mountApp();
    const user = userEvent.setup();
    expect(await screen.findByText("Your computer is offline")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Choose another computer/ }));
    expect(await screen.findByRole("heading", { name: "Your computers" })).toBeInTheDocument();
    await screen.findByText("Studio Mac");
    expect(world.connect).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole("button", { name: "Open" }));
    await waitFor(() => expect(world.connect.mock.calls.length).toBeGreaterThan(1));
  });

  it("a computer that says it no longer knows this device shows the refused screen, never the pairing page", async () => {
    world.account = ACCOUNT;
    world.devices = [{ ...DEVICE, public_key: "AQID" }];
    world.connect.mockImplementation(async () =>
      computerBehind(new FakeChannel(), {
        "companies.list": { ok: false, error: { code: "unauthenticated", message: "this device was revoked" } },
      }),
    );
    mountApp();
    expect(await screen.findByText(/refused by the computer/)).toBeInTheDocument();
    expect(screen.getByLabelText("Allow command")).toHaveTextContent("zerohead connect allow dev-9");
    expect(screen.queryByText(/Pair this device to connect/)).toBeNull();
    expect(screen.queryByLabelText("Pairing code")).toBeNull();
  });

  it("signing out ends the session at the service and returns to sign in; the device stays registered", async () => {
    world.account = ACCOUNT;
    world.devices = [{ ...DEVICE, public_key: "AQID" }];
    world.listComputers.mockResolvedValue([COMPUTER, { ...COMPUTER, id: "comp-2", name: "Linux box", online: false }]);
    mountApp();
    const user = userEvent.setup();
    await screen.findByRole("heading", { name: "Your computers" });
    await user.click(screen.getByRole("button", { name: /Sign out/ }));
    expect(await screen.findByRole("button", { name: "Sign in" })).toBeInTheDocument();
    expect(world.signedOut).toBe(1);
    expect(world.forgot).toEqual([]);
  });

  it("signing out forgets the active company and the last computer, and takes this browser's notification subscription away", async () => {
    world.account = ACCOUNT;
    world.devices = [{ ...DEVICE, public_key: "AQID" }];
    world.listComputers.mockResolvedValue([COMPUTER, { ...COMPUTER, id: "comp-2", name: "Linux box", online: false }]);
    const dropped = vi.fn(async () => true);
    const registration = { pushManager: { getSubscription: async () => ({ unsubscribe: dropped }) } };
    Object.defineProperty(navigator, "serviceWorker", { configurable: true, value: { getRegistration: async () => registration } });
    mountApp();
    const user = userEvent.setup();
    await screen.findByRole("heading", { name: "Your computers" });
    window.localStorage.setItem("zerohead.active_company_id", "c1");
    window.localStorage.setItem("zerohead.hosted.last_computer", "comp-1");
    await user.click(screen.getByRole("button", { name: /Sign out/ }));
    expect(await screen.findByRole("button", { name: "Sign in" })).toBeInTheDocument();
    expect(window.localStorage.getItem("zerohead.active_company_id")).toBeNull();
    expect(window.localStorage.getItem("zerohead.hosted.last_computer")).toBeNull();
    expect(world.pushRemoved).toEqual(["dev-9"]);
    expect(dropped).toHaveBeenCalledTimes(1);
    // The browser keeps nothing that names a company or a computer.
    expect(Object.keys(window.localStorage)).toEqual([]);
  });

  it("signing out asks the service to drop a subscription only when this browser has one", async () => {
    world.account = ACCOUNT;
    world.devices = [{ ...DEVICE, public_key: "AQID" }];
    world.listComputers.mockResolvedValue([COMPUTER, { ...COMPUTER, id: "comp-2", name: "Linux box", online: false }]);
    const registration = { pushManager: { getSubscription: async () => null } };
    Object.defineProperty(navigator, "serviceWorker", { configurable: true, value: { getRegistration: async () => registration } });
    mountApp();
    await screen.findByRole("heading", { name: "Your computers" });
    await userEvent.setup().click(screen.getByRole("button", { name: /Sign out/ }));
    expect(await screen.findByRole("button", { name: "Sign in" })).toBeInTheDocument();
    expect(world.pushRemoved).toEqual([]);
  });

  it("forgetting the device forgets the active company too", async () => {
    world.account = ACCOUNT;
    world.devices = [{ ...DEVICE, public_key: "AQID" }];
    world.listComputers.mockResolvedValue([COMPUTER, { ...COMPUTER, id: "comp-2", name: "Linux box", online: false }]);
    mountApp();
    const user = userEvent.setup();
    await screen.findByRole("heading", { name: "Your computers" });
    window.localStorage.setItem("zerohead.active_company_id", "c1");
    window.localStorage.setItem("zerohead.hosted.last_computer", "comp-1");
    await user.click(screen.getByRole("button", { name: /Forget this device/ }));
    await user.click(screen.getByRole("button", { name: "Forget it" }));
    await screen.findByRole("heading", { name: "This device" });
    expect(window.localStorage.getItem("zerohead.active_company_id")).toBeNull();
    expect(window.localStorage.getItem("zerohead.hosted.last_computer")).toBeNull();
  });

  it("forgetting the device removes it, and the next screen asks to register again", async () => {
    world.account = ACCOUNT;
    world.devices = [{ ...DEVICE, public_key: "AQID" }];
    world.listComputers.mockResolvedValue([COMPUTER, { ...COMPUTER, id: "comp-2", name: "Linux box", online: false }]);
    mountApp();
    const user = userEvent.setup();
    await screen.findByRole("heading", { name: "Your computers" });
    await user.click(screen.getByRole("button", { name: /Forget this device/ }));
    await user.click(screen.getByRole("button", { name: "Forget it" }));
    expect(await screen.findByRole("heading", { name: "This device" })).toBeInTheDocument();
    expect(world.forgot).toEqual(["dev-9"]);
    // The old client still holds the old key in memory: registering and looking the device up
    // again must use a new one, or the registration would be for a key that is no longer stored.
    expect(world.clients.length).toBe(2);
    await user.click(screen.getByRole("button", { name: /Register this device/ }));
    expect(world.register).toHaveBeenCalledTimes(1);
  });
});

describe("a device paired with a code", () => {
  const PAIRED_DEVICE = { id: "dev-p", user_id: "u1", name: "Chrome on Mac", public_key: "AQID", public_key_hash: "h", computer_id: "comp-1", created_at: 1, updated_at: 1 };
  const PAIRED_COMPUTER = { id: "comp-1", name: "Studio Mac", public_key: "pk", last_seen_at: null, online: true };

  it("asks for the code first, with sign-in below it", async () => {
    mountApp();
    expect(await screen.findByRole("heading", { name: "Enter your pairing code" })).toBeInTheDocument();
    expect(screen.getByLabelText("Pairing code")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Pair this device" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sign in" })).toBeInTheDocument();
    expect(world.pair).not.toHaveBeenCalled();
  });

  it("takes the code, pairs with no account, and opens the computer without asking which", async () => {
    world.pair.mockResolvedValue({ device: PAIRED_DEVICE, computer: PAIRED_COMPUTER });
    world.connect.mockImplementation(async () => computerBehind(new FakeChannel()));
    mountApp();
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Pairing code"), "abcde-fghjk");
    const name = screen.getByLabelText("Name of this device");
    await user.clear(name);
    await user.type(name, "Chrome on Mac");
    await user.click(screen.getByRole("button", { name: "Pair this device" }));
    expect(world.pair).toHaveBeenCalledWith("abcde-fghjk", "Chrome on Mac");
    await waitFor(() => expect(world.connect).toHaveBeenCalledWith({ computerId: "comp-1", deviceId: "dev-p" }));
    // No account, no list of computers, no registering.
    expect(world.listComputers).not.toHaveBeenCalled();
    expect(world.register).not.toHaveBeenCalled();
    await waitFor(() => expect(screen.getAllByText("Acme Robotics").length).toBeGreaterThan(0), { timeout: 5_000 });
  });

  it("a browser paired earlier goes straight to its computer, and forgetting it removes it with its own credential", async () => {
    world.paired = { device: PAIRED_DEVICE, computer: PAIRED_COMPUTER };
    world.connect.mockRejectedValue(new DeviceClosed(4002, "computer_offline"));
    mountApp();
    expect(await screen.findByText("Your computer is offline")).toBeInTheDocument();
    expect(world.connect).toHaveBeenCalledWith({ computerId: "comp-1", deviceId: "dev-p" });
    expect(world.listComputers).not.toHaveBeenCalled();
    // There is no account to sign out of and no other computer to choose.
    expect(screen.queryByRole("button", { name: /Sign out/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /Choose another computer/ })).toBeNull();
  });

  it("says in words when the code is wrong, and keeps what was typed", async () => {
    world.pair.mockRejectedValue(new DeviceRequestError(400, "invalid_pairing_code", "That code is not valid."));
    mountApp();
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Pairing code"), "ABCDE-FGHJK");
    await user.click(screen.getByRole("button", { name: "Pair this device" }));
    expect(await screen.findByText(/not right, or it ran out/)).toBeInTheDocument();
    expect(screen.getByLabelText("Pairing code")).toHaveValue("ABCDE-FGHJK");
    world.pair.mockRejectedValue(new DeviceRequestError(429, "rate_limited", "Too many."));
    await user.click(screen.getByRole("button", { name: "Pair this device" }));
    expect(await screen.findByText(/Too many wrong codes/)).toBeInTheDocument();
  });

  it("fills in the code from the address fragment but never uses it by itself", async () => {
    window.history.replaceState(null, "", "/#code=ABCDE-FGHJK");
    mountApp();
    expect(await screen.findByLabelText("Pairing code")).toHaveValue("ABCDE-FGHJK");
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(world.pair).not.toHaveBeenCalled();
  });

  it("asks for a code when it is pressed with nothing typed", async () => {
    mountApp();
    await userEvent.setup().click(await screen.findByRole("button", { name: "Pair this device" }));
    expect(await screen.findByText("Type the code your computer shows.")).toBeInTheDocument();
    expect(world.pair).not.toHaveBeenCalled();
  });

  it("takes the code out of the address as soon as the page loads, whatever screen it shows", async () => {
    window.history.replaceState(null, "", "/#code=ABCDE-FGHJK");
    mountApp();
    expect(await screen.findByLabelText("Pairing code")).toHaveValue("ABCDE-FGHJK");
    expect(window.location.hash).toBe("");
    // Signed in, with a link that carries a code: the same.
    world.account = ACCOUNT;
    world.devices = [{ ...DEVICE, public_key: "AQID" }];
    world.connect.mockRejectedValue(new DeviceClosed(4002, "computer_offline"));
    window.history.replaceState(null, "", "/#code=ABCDE-FGHJK");
    mountApp();
    await waitFor(() => expect(window.location.hash).toBe(""));
  });

  it("offers pairing when a link carries a code and an account is already signed in, and the account is one tap away", async () => {
    world.account = ACCOUNT;
    world.devices = [{ ...DEVICE, public_key: "AQID" }];
    world.listComputers.mockResolvedValue([COMPUTER, { ...COMPUTER, id: "comp-2", name: "Linux box", online: false }]);
    window.history.replaceState(null, "", "/#code=ABCDE-FGHJK");
    mountApp();
    const user = userEvent.setup();
    expect(await screen.findByLabelText("Pairing code")).toHaveValue("ABCDE-FGHJK");
    expect(world.pair).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: /Use my account instead/ }));
    expect(await screen.findByRole("heading", { name: "Your computers" })).toBeInTheDocument();
    expect(screen.queryByLabelText("Pairing code")).toBeNull();
  });
});
