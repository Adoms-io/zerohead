import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { ApiProvider } from "../api/provider";
import { ZeroheadClient } from "../api/ws";
import { FakeWebSocket, SAMPLE_DEVICE, type SentFrame } from "../test/fakeSocket";
import { PairDeviceCard } from "./PairDeviceCard";

const NOT_LINKED = {
  linked: false,
  service_url: null,
  computer_id: null,
  account: null,
  relay: "not_linked" as const,
  detail: null,
  retry_at: null,
  devices: [],
  pairing: null,
};
const LINKED = {
  ...NOT_LINKED,
  linked: true,
  service_url: "https://connect.test",
  computer_id: "computer-1",
  account: { user_id: "u1", email: "owner@example.com", name: "Owner" },
  relay: "online" as const,
};
const SERVER = { version: "0.1.0", api_level: 5, min_app_level: 1 };
/** Made up here, at run time: no line of this file looks like a real password. */
const PASSWORD = `pw-${"x".repeat(4)}-${6_001_234}`;
const CODE = "K7QM3-XWD9P";

interface World {
  status: unknown;
  server: unknown;
  handler?: (frame: SentFrame, socket: FakeWebSocket) => boolean;
}

let lastClient: QueryClient | null = null;

async function mount(world: World) {
  window.localStorage.setItem("zerohead.device_token", "tok-1");
  const sockets: FakeWebSocket[] = [];
  const client = new ZeroheadClient({
    createSocket: () => {
      const ws = new FakeWebSocket();
      ws.onSend = (frame, socket) => {
        if (world.handler?.(frame, socket)) return;
        if (frame.method === "auth.login") {
          return socket.replyOk(frame.id, { device: SAMPLE_DEVICE, server: world.server });
        }
        if (frame.method === "connect.status") {
          return socket.replyOk(frame.id, {
            status: world.status,
            server: world.server,
            default_service_url: "https://connect.test",
          });
        }
        socket.replyOk(frame.id, {});
      };
      sockets.push(ws);
      return ws;
    },
  });
  lastClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const view = render(
    <QueryClientProvider client={lastClient}>
      <ApiProvider client={client}>
        <PairDeviceCard />
      </ApiProvider>
    </QueryClientProvider>,
  );
  await act(async () => {
    sockets[0]!.triggerOpen();
  });
  return Object.assign(sockets, { unmount: view.unmount });
}

function secure(value: boolean) {
  Object.defineProperty(window, "isSecureContext", { configurable: true, value });
}
beforeEach(() => secure(true));
afterEach(() => {
  window.localStorage.clear();
  secure(true);
});

describe("Pair a device, in the app the computer serves", () => {
  it("not linked: asks for an account first, sends the password once and empties the field", async () => {
    const world: World = { status: NOT_LINKED, server: SERVER };
    const sent: SentFrame[] = [];
    world.handler = (frame, socket) => {
      if (frame.method !== "connect.account") return false;
      sent.push(frame);
      world.status = LINKED;
      socket.replyOk(frame.id, { status: LINKED });
      return true;
    };
    await mount(world);
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Email"), "owner@example.com");
    await user.type(screen.getByLabelText("Password"), PASSWORD);
    await user.click(screen.getByRole("button", { name: /Create account and continue/ }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]!.params).toMatchObject({ mode: "sign_up", email: "owner@example.com", password: PASSWORD });
    // Linked now: the form is gone and the offer to pair is there. The password is nowhere on screen.
    expect(await screen.findByRole("button", { name: "Pair a device" })).toBeInTheDocument();
    expect(document.body.textContent).not.toContain(PASSWORD);
    expect(window.localStorage.getItem("zerohead.device_token")).toBe("tok-1");
    expect(JSON.stringify(Object.entries(window.localStorage))).not.toContain(PASSWORD);
  });

  it("offers news by email only to a computer that can pass it on, unticked, and sends it only when ticked", async () => {
    // An older computer: no box, and the sign-up says nothing of email.
    const older: World = { status: NOT_LINKED, server: { ...SERVER, api_level: 14 } };
    const sent: SentFrame[] = [];
    const answer = (world: World) => (frame: SentFrame, socket: FakeWebSocket) => {
      if (frame.method !== "connect.account") return false;
      sent.push(frame);
      world.status = LINKED;
      socket.replyOk(frame.id, { status: LINKED });
      return true;
    };
    older.handler = answer(older);
    const first = await mount(older);
    const user = userEvent.setup();
    await screen.findByLabelText("Email");
    expect(screen.queryByRole("checkbox")).toBeNull();
    await user.type(screen.getByLabelText("Email"), "owner@example.com");
    await user.type(screen.getByLabelText("Password"), PASSWORD);
    await user.click(screen.getByRole("button", { name: /Create account and continue/ }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]!.params).not.toHaveProperty("marketing_opt_in");
    first.unmount();

    // A computer of level 15: the box is there and unticked. Left alone, nothing is sent.
    for (const tick of [false, true]) {
      const world: World = { status: NOT_LINKED, server: { ...SERVER, api_level: 15 } };
      world.handler = answer(world);
      sent.length = 0;
      const view = await mount(world);
      const box = await screen.findByRole("checkbox", { name: "Email me news about zerohead" });
      expect(box).not.toBeChecked();
      // Signing in changes nobody's choice: no box there.
      await user.click(screen.getByRole("tab", { name: "Sign in" }));
      expect(screen.queryByRole("checkbox")).toBeNull();
      await user.click(screen.getByRole("tab", { name: "Create account" }));
      if (tick) await user.click(screen.getByRole("checkbox", { name: "Email me news about zerohead" }));
      await user.type(screen.getByLabelText("Email"), "owner@example.com");
      await user.type(screen.getByLabelText("Password"), PASSWORD);
      await user.click(screen.getByRole("button", { name: /Create account and continue/ }));
      await waitFor(() => expect(sent).toHaveLength(1));
      if (tick) expect(sent[0]!.params).toMatchObject({ marketing_opt_in: true });
      else expect(sent[0]!.params).not.toHaveProperty("marketing_opt_in");
      view.unmount();
    }
  });

  it("once linked, says in one line where news by email is changed", async () => {
    await mount({ status: LINKED, server: SERVER });
    expect(await screen.findByText("News by email is set in Settings at connect.test.")).toBeInTheDocument();
    // The computer keeps no account session, so it offers no box of its own.
    expect(screen.queryByRole("checkbox")).toBeNull();
  });

  it("a refused sign-in says why in the computer's words and empties the password, keeping the email", async () => {
    const world: World = {
      status: NOT_LINKED,
      server: SERVER,
      handler: (frame, socket) => {
        if (frame.method !== "connect.account") return false;
        socket.replyError(frame.id, "invalid", "The email or the password is wrong.");
        return true;
      },
    };
    await mount(world);
    const user = userEvent.setup();
    await user.click(await screen.findByRole("tab", { name: "Sign in" }));
    await user.type(screen.getByLabelText("Email"), "owner@example.com");
    await user.type(screen.getByLabelText("Password"), PASSWORD);
    await user.click(screen.getByRole("button", { name: /Sign in and continue/ }));
    expect(await screen.findByText("The email or the password is wrong.")).toBeInTheDocument();
    expect(screen.getByLabelText("Password")).toHaveValue("");
    expect(screen.getByLabelText("Email")).toHaveValue("owner@example.com");
  });

  it("linked: shows the code once with the address and a link, then says who paired and when they connect", async () => {
    const waiting = { ...LINKED, pairing: { phase: "waiting", expires_at: Date.now() + 600_000, device_name: null, connect_device_id: null, } };
    const world: World = {
      status: LINKED,
      server: SERVER,
      handler: (frame, socket) => {
        if (frame.method !== "connect.pair_start") return false;
        world.status = waiting;
        socket.replyOk(frame.id, {
          code: CODE,
          expires_at: waiting.pairing.expires_at,
          service_url: "https://connect.test",
          link_url: `https://connect.test/#code=${CODE}`,
          status: waiting,
        });
        return true;
      },
    };
    const sockets = await mount(world);
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Pair a device" }));
    expect(await screen.findByTestId("pair-code-value")).toHaveTextContent(CODE);
    expect(screen.getByText("connect.test", { selector: "strong" })).toBeInTheDocument();
    expect(screen.getByLabelText("Pairing link")).toHaveTextContent(`https://connect.test/#code=${CODE}`);
    expect(screen.getByText(/Waiting for the device/)).toBeInTheDocument();

    // A device uses the code: the computer says so in its status.
    const paired = { ...LINKED, pairing: { ...waiting.pairing, phase: "paired", device_name: "Chrome on Mac", connect_device_id: "cd-1" }, devices: [] as unknown[] };
    act(() => sockets[0]!.triggerMessage({ event: "connect.changed", seq: 5, data: { status: paired } }));
    const done = await screen.findByTestId("pair-done");
    expect(done).toHaveTextContent("Paired: Chrome on Mac");
    expect(done).toHaveTextContent("waiting for it to connect");
    // The code is gone from the screen.
    expect(document.body.textContent).not.toContain(CODE);

    const connected = {
      ...paired,
      devices: [{ connect_device_id: "cd-1", device_id: "d1", name: "Chrome on Mac", refused: false, sessions: 1, first_seen_at: 1, last_seen_at: 2 }],
    };
    act(() => sockets[0]!.triggerMessage({ event: "connect.changed", seq: 6, data: { status: connected } }));
    await waitFor(() => expect(screen.getByTestId("pair-done")).toHaveTextContent("connected now"));
  });

  it("a code that ran out is not shown, and a new one can be asked for; the service's refusal is told", async () => {
    const expired = { ...LINKED, pairing: { phase: "expired", expires_at: 1, device_name: null, connect_device_id: null, } };
    const world: World = {
      status: expired,
      server: SERVER,
      handler: (frame, socket) => {
        if (frame.method !== "connect.pair_start") return false;
        socket.replyError(frame.id, "conflict", "This computer already has the most devices it can pair. Remove one first.");
        return true;
      },
    };
    await mount(world);
    expect(await screen.findByText("The code ran out. Get a new one.")).toBeInTheDocument();
    await userEvent.setup().click(screen.getByRole("button", { name: "New code" }));
    expect(await screen.findByText(/most devices it can pair/)).toBeInTheDocument();
  });

  it("an older computer is told to update, and is offered nothing it cannot do", async () => {
    await mount({ status: NOT_LINKED, server: { version: "0.1.0", api_level: 4, min_app_level: 1 } });
    expect(await screen.findByText(/cannot show a pairing code/)).toBeInTheDocument();
    expect(screen.queryByLabelText("Password")).toBeNull();
  });

  it("holds the password in no state of the app once the call is over, whether it worked or not", async () => {
    const world: World = {
      status: NOT_LINKED,
      server: SERVER,
      handler: (frame, socket) => {
        if (frame.method !== "connect.account") return false;
        socket.replyError(frame.id, "invalid", "The email or the password is wrong.");
        return true;
      },
    };
    await mount(world);
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Email"), "owner@example.com");
    await user.type(screen.getByLabelText("Password"), PASSWORD);
    await user.click(screen.getByRole("button", { name: /Create account and continue/ }));
    await screen.findByText("The email or the password is wrong.");
    const remembered = lastClient!
      .getMutationCache()
      .getAll()
      .map((mutation) => JSON.stringify(mutation.state.variables ?? null));
    expect(remembered.join("")).not.toContain(PASSWORD);
    world.handler = (frame, socket) => {
      if (frame.method !== "connect.account") return false;
      world.status = LINKED;
      socket.replyOk(frame.id, { status: LINKED });
      return true;
    };
    await user.type(screen.getByLabelText("Password"), PASSWORD);
    await user.click(screen.getByRole("button", { name: /Create account and continue/ }));
    await screen.findByRole("button", { name: "Pair a device" });
    expect(
      lastClient!
        .getMutationCache()
        .getAll()
        .map((mutation) => JSON.stringify(mutation.state.variables ?? null))
        .join(""),
    ).not.toContain(PASSWORD);
  });

  it("asks for the sign-in only on a page that is secure, and otherwise sends the owner to the computer", async () => {
    secure(false);
    await mount({ status: NOT_LINKED, server: SERVER });
    expect(await screen.findByText("Open zerohead on this computer to sign in.")).toBeInTheDocument();
    expect(screen.queryByLabelText("Password")).toBeNull();
    expect(screen.queryByLabelText("Email")).toBeNull();
  });

  it("keeps the code through a status that has not caught up with it", async () => {
    const waiting = { ...LINKED, pairing: { phase: "waiting", expires_at: Date.now() + 600_000, device_name: null, connect_device_id: null } };
    const world: World = {
      status: LINKED,
      server: SERVER,
      handler: (frame, socket) => {
        if (frame.method !== "connect.pair_start") return false;
        socket.replyOk(frame.id, {
          code: CODE,
          expires_at: waiting.pairing.expires_at,
          service_url: "https://connect.test",
          link_url: `https://connect.test/#code=${CODE}`,
          status: waiting,
        });
        return true;
      },
    };
    const sockets = await mount(world);
    await userEvent.setup().click(await screen.findByRole("button", { name: "Pair a device" }));
    await screen.findByTestId("pair-code-value");
    // An older status, sent before the code was made, arrives late.
    act(() => sockets[0]!.triggerMessage({ event: "connect.changed", seq: 7, data: { status: LINKED } }));
    await waitFor(() => expect(screen.queryByTestId("pair-code-value")).toBeNull());
    act(() => sockets[0]!.triggerMessage({ event: "connect.changed", seq: 8, data: { status: waiting } }));
    expect(await screen.findByTestId("pair-code-value")).toHaveTextContent(CODE);
  });
});
