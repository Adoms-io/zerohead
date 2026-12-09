import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DeviceClient } from "./device";
import { DeviceRequestError } from "./device";
import type { AccountInfo, ComputerRecord, DeviceRecord } from "./service";

const service = vi.hoisted(() => ({
  signIn: vi.fn(),
  signUp: vi.fn(),
  listDevices: vi.fn(),
  removeDevice: vi.fn(),
  renameComputer: vi.fn(),
}));

vi.mock("./service", async (original) => ({
  ...(await original<typeof import("./service")>()),
  ...service,
}));

import { ComputersScreen, DeviceScreen, SignInScreen } from "./screens";

const ACCOUNT: AccountInfo = {
  user: { id: "u1", email: "owner@example.com", name: "Owner" },
  plan: { id: "free", max_computers: 1, max_devices: 1 },
  usage: { computers: 1, devices: 1 },
};

function computer(over: Partial<ComputerRecord> = {}): ComputerRecord {
  return {
    id: "c1",
    user_id: "u1",
    name: "Studio Mac",
    public_key: "k",
    created_at: 1,
    updated_at: 1,
    last_seen_at: Date.now() - 120_000,
    online: true,
    ...over,
  };
}

function device(over: Partial<DeviceRecord> = {}): DeviceRecord {
  return {
    id: "d1",
    user_id: "u1",
    name: "Old tablet",
    public_key: "k",
    public_key_hash: "h",
    created_at: Date.now() - 86_400_000,
    updated_at: 1,
    ...over,
  };
}

function fakeDeviceClient(over: Partial<Record<keyof DeviceClient, unknown>> = {}): DeviceClient {
  return {
    register: vi.fn(async (name: string) => device({ id: "new", name })),
    listComputers: vi.fn(async () => [computer()]),
    ...over,
  } as unknown as DeviceClient;
}

beforeEach(() => {
  for (const fn of Object.values(service)) fn.mockReset();
});
afterEach(() => {
  vi.restoreAllMocks();
});

describe("Sign in and create account", () => {
  it("says what the service offers", () => {
    render(<SignInScreen onDone={() => undefined} />);
    expect(screen.getByText(/free plan covers 1 computer and 1 other device/)).toBeInTheDocument();
    expect(screen.getByText(/end-to-end encrypted/)).toBeInTheDocument();
    expect(screen.getByText(/no password reset yet/)).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Sign in", selected: true })).toBeInTheDocument();
  });

  it("signs in, and goes on", async () => {
    service.signIn.mockResolvedValue(undefined);
    const onDone = vi.fn();
    render(<SignInScreen onDone={onDone} />);
    const user = userEvent.setup();
    await user.type(screen.getByLabelText("Email"), "owner@example.com");
    await user.type(screen.getByLabelText("Password"), "correct horse battery");
    await user.click(screen.getByRole("button", { name: "Sign in" }));
    await waitFor(() => expect(onDone).toHaveBeenCalled());
    expect(service.signIn).toHaveBeenCalledWith("owner@example.com", "correct horse battery");
  });

  it("says the password is wrong, in words", async () => {
    service.signIn.mockRejectedValue(new DeviceRequestError(401, "INVALID_EMAIL_OR_PASSWORD", "Invalid email or password"));
    const onDone = vi.fn();
    render(<SignInScreen onDone={onDone} />);
    const user = userEvent.setup();
    await user.type(screen.getByLabelText("Email"), "owner@example.com");
    await user.type(screen.getByLabelText("Password"), "wrong-password");
    await user.click(screen.getByRole("button", { name: "Sign in" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("The email or the password is wrong.");
    expect(onDone).not.toHaveBeenCalled();
  });

  it("creates an account with a name, and says when the address is taken", async () => {
    service.signUp.mockRejectedValueOnce(new DeviceRequestError(422, "USER_ALREADY_EXISTS", "x"));
    service.signUp.mockResolvedValueOnce(undefined);
    const onDone = vi.fn();
    render(<SignInScreen onDone={onDone} />);
    const user = userEvent.setup();
    await user.click(screen.getByRole("tab", { name: "Create account" }));
    await user.type(screen.getByLabelText("Email"), "owner@example.com");
    await user.type(screen.getByLabelText("Password"), "correct horse battery");
    await user.click(screen.getByRole("button", { name: "Create account" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Enter your name.");
    await user.type(screen.getByLabelText("Your name"), "Owner");
    await user.click(screen.getByRole("button", { name: "Create account" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/already exists/);
    await user.click(screen.getByRole("button", { name: "Create account" }));
    await waitFor(() => expect(onDone).toHaveBeenCalled());
    expect(service.signUp).toHaveBeenLastCalledWith("Owner", "owner@example.com", "correct horse battery", false);
  });

  it("offers news by email only on Create account, unticked, and sends the tick with the sign-up", async () => {
    service.signUp.mockResolvedValue(undefined);
    const onDone = vi.fn();
    render(<SignInScreen onDone={onDone} />);
    const user = userEvent.setup();
    // Signing in changes nobody's choice.
    expect(screen.queryByRole("checkbox")).toBeNull();
    await user.click(screen.getByRole("tab", { name: "Create account" }));
    const box = screen.getByRole("checkbox", { name: "Email me news about zerohead" });
    expect(box).not.toBeChecked();
    expect(box).not.toBeRequired();
    expect(screen.getByText(/We ask you to confirm by email first/)).toBeInTheDocument();
    await user.type(screen.getByLabelText("Your name"), "Owner");
    await user.type(screen.getByLabelText("Email"), "owner@example.com");
    await user.type(screen.getByLabelText("Password"), "correct horse battery");
    await user.click(box);
    await user.click(screen.getByRole("button", { name: "Create account" }));
    await waitFor(() => expect(onDone).toHaveBeenCalled());
    expect(service.signUp).toHaveBeenLastCalledWith("Owner", "owner@example.com", "correct horse battery", true);
    // Email is sent now, to those who ask: the screen no longer says none is.
    expect(screen.queryByText(/No email is sent/)).toBeNull();
  });

  it("says when the service cannot be reached", async () => {
    service.signIn.mockRejectedValue(new TypeError("Failed to fetch"));
    render(<SignInScreen onDone={() => undefined} />);
    const user = userEvent.setup();
    await user.type(screen.getByLabelText("Email"), "a@b.co");
    await user.type(screen.getByLabelText("Password"), "12345678");
    await user.click(screen.getByRole("button", { name: "Sign in" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/Could not reach the service/);
  });
});

describe("This device", () => {
  it("proposes a name from the browser, which can be edited, and registers it", async () => {
    const client = fakeDeviceClient();
    const onRegistered = vi.fn();
    render(<DeviceScreen account={ACCOUNT} deviceClient={client} onRegistered={onRegistered} onSignOut={() => undefined} />);
    const name = screen.getByLabelText("Device name") as HTMLInputElement;
    expect(name.value).toMatch(/\w+/);
    const user = userEvent.setup();
    await user.clear(name);
    await user.type(name, "My phone");
    await user.click(screen.getByRole("button", { name: /Register this device/ }));
    await waitFor(() => expect(onRegistered).toHaveBeenCalled());
    expect(client.register).toHaveBeenCalledWith("My phone");
  });

  it("will not register a device without a name", async () => {
    const client = fakeDeviceClient();
    render(<DeviceScreen account={ACCOUNT} deviceClient={client} onRegistered={() => undefined} onSignOut={() => undefined} />);
    const user = userEvent.setup();
    await user.clear(screen.getByLabelText("Device name"));
    await user.click(screen.getByRole("button", { name: /Register this device/ }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Enter a name for this device.");
    expect(client.register).not.toHaveBeenCalled();
  });

  it("when the plan is full, explains the free plan and lets the owner remove another device, then register", async () => {
    const register = vi
      .fn()
      .mockRejectedValueOnce(new DeviceRequestError(403, "plan_limit_exceeded", "Your free plan allows at most 1 device(s)"))
      .mockResolvedValueOnce(device({ id: "new" }));
    service.listDevices.mockResolvedValue([device()]);
    service.removeDevice.mockResolvedValue(undefined);
    const client = fakeDeviceClient({ register });
    const onRegistered = vi.fn();
    render(<DeviceScreen account={ACCOUNT} deviceClient={client} onRegistered={onRegistered} onSignOut={() => undefined} />);
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: /Register this device/ }));
    const limit = await screen.findByTestId("device-limit");
    expect(limit).toHaveTextContent(/free plan covers 1 computer and 1 other device/);
    expect(limit).toHaveTextContent(/remove one of them/);
    expect(await within(limit).findByText("Old tablet")).toBeInTheDocument();

    // Removing asks first.
    await user.click(within(limit).getByRole("button", { name: /Remove/ }));
    expect(service.removeDevice).not.toHaveBeenCalled();
    await user.click(within(limit).getByRole("button", { name: "Remove it" }));
    await waitFor(() => expect(service.removeDevice).toHaveBeenCalledWith("d1"));
    await waitFor(() => expect(within(limit).queryByText("Old tablet")).toBeNull());

    await user.click(within(limit).getByRole("button", { name: /Register this device again/ }));
    await waitFor(() => expect(onRegistered).toHaveBeenCalled());
  });
});

describe("Computers", () => {
  it("opens the only computer at once when it is online", async () => {
    const onOpen = vi.fn();
    render(
      <ComputersScreen account={ACCOUNT} deviceClient={fakeDeviceClient()} autoOpen preferredId={null} onOpen={onOpen} onSignOut={() => undefined} onForget={() => undefined} />,
    );
    await waitFor(() => expect(onOpen).toHaveBeenCalledWith(expect.objectContaining({ id: "c1" })));
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it("does not open it at once when the owner just came back to choose", async () => {
    const onOpen = vi.fn();
    render(
      <ComputersScreen account={ACCOUNT} deviceClient={fakeDeviceClient()} autoOpen={false} preferredId="c1" onOpen={onOpen} onSignOut={() => undefined} onForget={() => undefined} />,
    );
    expect(await screen.findByText("Studio Mac")).toBeInTheDocument();
    expect(onOpen).not.toHaveBeenCalled();
    await userEvent.setup().click(screen.getByRole("button", { name: "Open" }));
    expect(onOpen).toHaveBeenCalledWith(expect.objectContaining({ id: "c1" }));
  });

  it("an offline computer says so, is not opened, and offers a retry that looks again", async () => {
    const listComputers = vi
      .fn()
      .mockResolvedValueOnce([computer({ online: false })])
      .mockResolvedValueOnce([computer({ online: true })]);
    const onOpen = vi.fn();
    render(
      <ComputersScreen account={ACCOUNT} deviceClient={fakeDeviceClient({ listComputers })} autoOpen preferredId={null} onOpen={onOpen} onSignOut={() => undefined} onForget={() => undefined} />,
    );
    expect(await screen.findByTestId("computer-offline")).toHaveTextContent(/Offline/);
    expect(screen.getByText(/not connected to Connect right now/)).toBeInTheDocument();
    expect(onOpen).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Open" })).toBeNull();
    await userEvent.setup().click(screen.getByRole("button", { name: /Retry/ }));
    await waitFor(() => expect(onOpen).toHaveBeenCalledTimes(1));
    expect(listComputers).toHaveBeenCalledTimes(2);
  });

  it("with two computers, waits for a tap, and opens the last one used when it is online", async () => {
    const list = [computer({ id: "c1", name: "Studio Mac" }), computer({ id: "c2", name: "Linux box", online: false })];
    const onOpen = vi.fn();
    const { unmount } = render(
      <ComputersScreen account={ACCOUNT} deviceClient={fakeDeviceClient({ listComputers: async () => list })} autoOpen preferredId={null} onOpen={onOpen} onSignOut={() => undefined} onForget={() => undefined} />,
    );
    expect(await screen.findByText("Linux box")).toBeInTheDocument();
    expect(onOpen).not.toHaveBeenCalled();
    unmount();
    render(
      <ComputersScreen account={ACCOUNT} deviceClient={fakeDeviceClient({ listComputers: async () => list })} autoOpen preferredId="c1" onOpen={onOpen} onSignOut={() => undefined} onForget={() => undefined} />,
    );
    await waitFor(() => expect(onOpen).toHaveBeenCalledWith(expect.objectContaining({ id: "c1" })));
  });

  it("renames a computer on the service, once per press, and shows the new name", async () => {
    let answer: (record: ComputerRecord) => void = () => undefined;
    service.renameComputer.mockImplementation(() => new Promise((resolve) => (answer = resolve)));
    const list = [computer({ id: "c1", name: "zerohead computer" }), computer({ id: "c2", name: "zerohead computer" })];
    render(
      <ComputersScreen account={ACCOUNT} deviceClient={fakeDeviceClient({ listComputers: async () => list })} autoOpen={false} preferredId={null} onOpen={() => undefined} onSignOut={() => undefined} onForget={() => undefined} />,
    );
    const user = userEvent.setup();
    const [first] = await screen.findAllByRole("button", { name: "Rename zerohead computer" });
    await user.click(first!);
    const field = screen.getByRole("textbox", { name: "Computer name" });
    await user.clear(field);
    await user.type(field, "Studio Mac");
    await user.click(screen.getByRole("button", { name: "Save" }));
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(service.renameComputer).toHaveBeenCalledTimes(1);
    expect(service.renameComputer).toHaveBeenCalledWith("c1", "Studio Mac");
    answer(computer({ id: "c1", name: "Studio Mac" }));
    expect(await screen.findByText("Studio Mac")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Rename zerohead computer" })).toHaveLength(1);
  });

  it("says why a rename was refused and keeps the field", async () => {
    service.renameComputer.mockRejectedValue(new DeviceRequestError(400, "invalid_request", "name must be between 1 and 100 characters"));
    render(
      <ComputersScreen account={ACCOUNT} deviceClient={fakeDeviceClient()} autoOpen={false} preferredId={null} onOpen={() => undefined} onSignOut={() => undefined} onForget={() => undefined} />,
    );
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Rename Studio Mac" }));
    await user.type(screen.getByRole("textbox", { name: "Computer name" }), " 2");
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Computer name" })).toHaveValue("Studio Mac 2");
  });

  it("with no computer, shows the command that links one, with this address", async () => {
    render(
      <ComputersScreen account={ACCOUNT} deviceClient={fakeDeviceClient({ listComputers: async () => [] })} autoOpen preferredId={null} onOpen={() => undefined} onSignOut={() => undefined} onForget={() => undefined} />,
    );
    expect(await screen.findByText(/No computer is linked/)).toBeInTheDocument();
    expect(screen.getByLabelText("Link command")).toHaveTextContent(`zerohead connect --url ${window.location.origin}`);
    expect(screen.getByRole("button", { name: /Copy: Link command/ })).toBeInTheDocument();
  });

  it("says when the list could not be loaded, with a retry", async () => {
    const listComputers = vi.fn().mockRejectedValueOnce(new TypeError("Failed to fetch")).mockResolvedValue([computer()]);
    render(
      <ComputersScreen account={ACCOUNT} deviceClient={fakeDeviceClient({ listComputers })} autoOpen={false} preferredId={null} onOpen={() => undefined} onSignOut={() => undefined} onForget={() => undefined} />,
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(/Could not reach the service/);
    await userEvent.setup().click(screen.getByRole("button", { name: /Try again/ }));
    expect(await screen.findByText("Studio Mac")).toBeInTheDocument();
  });

  it("signing out and forgetting the device are separate, and forgetting asks first", async () => {
    const onSignOut = vi.fn();
    const onForget = vi.fn();
    render(
      <ComputersScreen account={ACCOUNT} deviceClient={fakeDeviceClient()} autoOpen={false} preferredId={null} onOpen={() => undefined} onSignOut={onSignOut} onForget={onForget} />,
    );
    await screen.findByText("Studio Mac");
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: /Sign out/ }));
    expect(onSignOut).toHaveBeenCalledTimes(1);
    expect(onForget).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: /Forget this device/ }));
    expect(onForget).not.toHaveBeenCalled();
    expect(screen.getByText(/removes the key from this browser/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Forget it" }));
    expect(onForget).toHaveBeenCalledTimes(1);
  });
});
