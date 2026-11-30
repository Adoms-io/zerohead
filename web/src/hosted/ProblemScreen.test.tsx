import { act, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SyntheticClose } from "../api/problems";
import { mountHosted } from "../test/hostedHarness";
import ProblemScreen from "./ProblemScreen";

describe("the screen shown while the computer cannot be reached", () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("says it is connecting, with a way out", async () => {
    mountHosted(<ProblemScreen />);
    const card = await screen.findByTestId("connection-problem");
    expect(card).toHaveAttribute("data-kind", "connecting");
    expect(screen.getByText(/Connecting to Studio Mac/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Choose another computer/ })).toBeEnabled();
    expect(screen.getByRole("button", { name: /Sign out/ })).toBeEnabled();
  });

  const cases: Array<{
    name: string;
    code: number;
    reason?: string;
    kind: string;
    title: RegExp;
    text: RegExp;
    retries: boolean;
    buttons: RegExp[];
    absent?: RegExp[];
  }> = [
    {
      name: "the computer is offline",
      code: 4002,
      reason: "computer_offline",
      kind: "computer_offline",
      title: /Your computer is offline/,
      text: /on, awake and online/,
      retries: true,
      buttons: [/Try now/, /Choose another computer/, /Sign out/],
    },
    {
      name: "the computer's connection was replaced",
      code: 4005,
      reason: "computer_reconnected",
      kind: "computer_replaced",
      title: /connection was replaced/,
      text: /newer connection/,
      retries: true,
      buttons: [/Try now/],
    },
    {
      name: "the computer was unlinked",
      code: 4003,
      reason: "computer_unlinked",
      kind: "computer_unlinked",
      title: /This computer was unlinked/,
      text: /Link it again on the computer with zerohead connect/,
      retries: false,
      buttons: [/Choose another computer/, /Sign out/],
      absent: [/Try again/, /Try now/],
    },
    {
      name: "this device was refused on the computer",
      code: 4401,
      reason: "device_refused",
      kind: "refused",
      title: /refused by the computer/,
      text: /refused or revoked/,
      retries: false,
      buttons: [/Try again/, /Choose another computer/],
    },
    {
      name: "this device was removed from the account",
      code: 4004,
      reason: "device_removed",
      kind: "device_removed",
      title: /removed from your account/,
      text: /registered again/,
      retries: false,
      buttons: [/Register this device again/],
      absent: [/Try again/, /Try now/],
    },
    {
      name: "the account session ended",
      code: SyntheticClose.signedOut,
      kind: "signed_out",
      title: /You are signed out/,
      text: /Sign in again/,
      retries: false,
      buttons: [/^Sign in$/],
      absent: [/Try again/, /Try now/],
    },
    {
      name: "the computer's key changed",
      code: 4400,
      reason: "computer_key_mismatch",
      kind: "key_changed",
      title: /encryption key changed/,
      text: /someone may be interfering/,
      retries: false,
      buttons: [/Forget this device…/, /Try again/],
    },
    {
      name: "a limit was hit",
      code: 4009,
      reason: "rate_limited",
      kind: "limit",
      title: /Too many connections/,
      text: /waits a while/,
      retries: true,
      buttons: [/Try now/],
    },
    {
      name: "the connection dropped",
      code: 1006,
      kind: "network",
      title: /Connection lost/,
      text: /Reconnecting/,
      retries: true,
      buttons: [/Try now/],
    },
    {
      name: "the service had a problem",
      code: SyntheticClose.serviceError,
      kind: "service_error",
      title: /Connect had a problem/,
      text: /tries again by itself/,
      retries: true,
      buttons: [/Try now/],
    },
  ];

  it.each(cases)("$name: says why, and what to do", async (c) => {
    const view = mountHosted(<ProblemScreen />);
    await view.open();
    await view.close(c.code, c.reason);
    const card = await screen.findByTestId("connection-problem");
    expect(card).toHaveAttribute("data-kind", c.kind);
    expect(screen.getByRole(c.retries ? "status" : "alert")).toHaveTextContent(c.title);
    expect(card).toHaveTextContent(c.text);
    for (const button of c.buttons) expect(screen.getByRole("button", { name: button })).toBeEnabled();
    for (const button of c.absent ?? []) expect(screen.queryByRole("button", { name: button })).toBeNull();
    if (c.retries) expect(screen.getByTestId("retry-countdown")).toHaveTextContent(/Trying again in \d+s/);
    else expect(screen.queryByTestId("retry-countdown")).toBeNull();
  });

  it("a computer too old for this app says so, names its version, and offers a retry (not a reload)", async () => {
    const view = mountHosted(<ProblemScreen />, {
      respond: (method) => (method === "connect.status" ? { server: { version: "0.0.9", api_level: 0, min_app_level: 1 } } : undefined),
    });
    await view.open();
    expect(await screen.findByText("zerohead on the computer is too old")).toBeInTheDocument();
    expect(screen.getByTestId("connection-problem")).toHaveAttribute("data-kind", "server_outdated");
    expect(screen.getByText(/Update zerohead on the computer, restart it/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Try again/ })).toBeEnabled();
    expect(screen.queryByRole("button", { name: /Reload this page/ })).toBeNull();
  });

  it("an app too old for the computer says so, and its button reloads the page", async () => {
    const reload = vi.fn();
    const original = window.location;
    Object.defineProperty(window, "location", { configurable: true, value: { ...original, reload } });
    try {
      const view = mountHosted(<ProblemScreen />, {
        respond: (method) => (method === "connect.status" ? { server: { version: "9.0.0", api_level: 5, min_app_level: 2 } } : undefined),
      });
      await view.open();
      expect(await screen.findByText("This app is too old")).toBeInTheDocument();
      expect(screen.getByTestId("connection-problem")).toHaveAttribute("data-kind", "app_outdated");
      await userEvent.setup({ advanceTimers: vi.advanceTimersByTime }).click(screen.getByRole("button", { name: /Reload this page/ }));
      expect(reload).toHaveBeenCalledTimes(1);
      expect(screen.queryByRole("button", { name: /Try again/ })).toBeNull();
    } finally {
      Object.defineProperty(window, "location", { configurable: true, value: original });
    }
  });

  it("a pass the computer will not take: tries again quietly, then stops on its own screen with what to check", async () => {
    // The computer says nothing of a session it refuses: the close is all there is.
    const view = mountHosted(<ProblemScreen />, { autoAnswer: false });
    await view.open();
    await view.close(4401, "unauthorized");
    expect(screen.getByTestId("connection-problem")).toHaveAttribute("data-kind", "pass_rejected");
    // It is not the refused screen, and no command that would do nothing is shown.
    expect(screen.queryByLabelText("Allow command")).toBeNull();
    for (let n = 0; n < 2; n++) {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2_000);
      });
      await view.open();
      await view.close(4401, "unauthorized");
    }
    const card = screen.getByTestId("connection-problem");
    expect(card).toHaveAttribute("data-kind", "pass_not_accepted");
    expect(card).toHaveTextContent("The computer did not accept this device's pass");
    expect(card).toHaveTextContent(/Restart zerohead on the computer/);
    expect(card).toHaveTextContent(/clock/);
    expect(screen.queryByLabelText("Allow command")).toBeNull();
    expect(screen.getByRole("button", { name: /Try again/ })).toBeEnabled();
    expect(screen.queryByTestId("retry-countdown")).toBeNull();
  });

  it("counts down to the next try, and the owner can try now", async () => {
    const view = mountHosted(<ProblemScreen />);
    await view.open();
    await view.close(4002, "computer_offline");
    expect(screen.getByTestId("retry-countdown")).toHaveTextContent(/Trying again in [12]s/);
    const before = view.sockets.length;
    await userEvent.setup({ advanceTimers: vi.advanceTimersByTime }).click(screen.getByRole("button", { name: /Try now/ }));
    expect(view.sockets.length).toBe(before + 1);
  });

  it("a refused device is told the command that brings it back, with its own ID", async () => {
    const view = mountHosted(<ProblemScreen />);
    await view.open();
    await view.close(4401, "device_refused");
    expect(screen.getByLabelText("Allow command")).toHaveTextContent("zerohead connect allow connect-device-1");
  });

  it("does not try again by itself after a refusal", async () => {
    const view = mountHosted(<ProblemScreen />);
    await view.open();
    await view.close(4401, "device_refused");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10 * 60_000);
    });
    expect(view.sockets).toHaveLength(1);
  });

  it("each way out is wired: switch computer, sign out, register again, sign in", async () => {
    const switchComputer = vi.fn();
    const signOut = vi.fn(async () => undefined);
    const refresh = vi.fn();
    const view = mountHosted(<ProblemScreen />, { session: { switchComputer, signOut, refresh } });
    await view.open();
    await view.close(4004, "device_removed");
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    await user.click(screen.getByRole("button", { name: /Register this device again/ }));
    expect(refresh).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole("button", { name: /Choose another computer/ }));
    expect(switchComputer).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole("button", { name: /Sign out/ }));
    expect(signOut).toHaveBeenCalledTimes(1);
  });

  it("forgetting the device after a key change asks first", async () => {
    const forgetDevice = vi.fn(async () => undefined);
    const view = mountHosted(<ProblemScreen />, { session: { forgetDevice } });
    await view.open();
    await view.close(4400, "computer_key_mismatch");
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    await user.click(screen.getByRole("button", { name: /Forget this device…/ }));
    expect(forgetDevice).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: /^Forget this device$/ }));
    expect(forgetDevice).toHaveBeenCalledTimes(1);
  });
});
