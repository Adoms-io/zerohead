import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { DeviceRequestError } from "./device";
import type { MarketingView } from "./service";

const service = vi.hoisted(() => ({
  getMarketing: vi.fn(),
  setMarketing: vi.fn(),
  resendMarketingConfirmation: vi.fn(),
  confirmMarketing: vi.fn(),
}));

vi.mock("./service", async (original) => ({
  ...(await original<typeof import("./service")>()),
  ...service,
}));

import { ConfirmEmailScreen, NewsByEmailCard } from "./marketing";

function view(status: MarketingView["status"], canSend = true): MarketingView {
  return { status, changed_at: status === "off" ? null : 1_700_000_000_000, can_send: canSend };
}

/** A call that stays on its way until the test lets it answer. */
function held<T>() {
  let release!: (value: T) => void;
  const promise = new Promise<T>((resolve) => {
    release = resolve;
  });
  return { promise, release };
}

beforeEach(() => {
  for (const call of Object.values(service)) call.mockReset();
});

describe("Settings: News by email", () => {
  it("shows the box unticked for an account that never asked, and a tick is one call that waits for the email", async () => {
    service.getMarketing.mockResolvedValue(view("off"));
    const answer = held<{ marketing: MarketingView; confirmation: string }>();
    service.setMarketing.mockReturnValue(answer.promise);
    render(<NewsByEmailCard />);
    const box = await screen.findByRole("checkbox", { name: "Email me news about zerohead" });
    expect(box).not.toBeChecked();
    expect(screen.queryByRole("button", { name: "Send it again" })).toBeNull();
    const user = userEvent.setup();
    await user.click(box);
    // While the call is on its way the box cannot be pressed again.
    expect(box).toBeDisabled();
    await user.click(box);
    answer.release({ marketing: view("pending"), confirmation: "sent" });
    expect(await screen.findByText("Check your email to confirm.")).toBeInTheDocument();
    expect(service.setMarketing).toHaveBeenCalledTimes(1);
    expect(service.setMarketing).toHaveBeenCalledWith(true);
    expect(screen.getByRole("checkbox")).toBeChecked();
    expect(screen.getByRole("button", { name: "Send it again" })).toBeInTheDocument();
  });

  it("says plainly when the confirmation email cannot be sent yet, and offers no button that would do nothing", async () => {
    service.getMarketing.mockResolvedValue(view("pending", false));
    render(<NewsByEmailCard />);
    expect(await screen.findByText("The confirmation email can't be sent yet. Your choice is kept.")).toBeInTheDocument();
    expect(screen.getByRole("checkbox")).toBeChecked();
    expect(screen.queryByRole("button", { name: "Send it again" })).toBeNull();
    expect(screen.queryByText("Check your email to confirm.")).toBeNull();
  });

  it("Send it again is one call per press, and says when there were too many", async () => {
    service.getMarketing.mockResolvedValue(view("pending"));
    const first = held<{ marketing: MarketingView; confirmation: string }>();
    service.resendMarketingConfirmation.mockReturnValueOnce(first.promise);
    render(<NewsByEmailCard />);
    const again = await screen.findByRole("button", { name: "Send it again" });
    const user = userEvent.setup();
    await user.click(again);
    expect(again).toBeDisabled();
    await user.click(again);
    first.release({ marketing: view("pending"), confirmation: "sent" });
    expect(await screen.findByText("Sent. Check your email to confirm.")).toBeInTheDocument();
    expect(service.resendMarketingConfirmation).toHaveBeenCalledTimes(1);

    service.resendMarketingConfirmation.mockRejectedValueOnce(
      new DeviceRequestError(429, "rate_limited", "Too many confirmation emails. Try again later."),
    );
    await user.click(screen.getByRole("button", { name: "Send it again" }));
    expect(await screen.findByText("Too many confirmation emails. Try again later.")).toBeInTheDocument();
  });

  it("says when a tick was stored but its email did not go", async () => {
    for (const [confirmation, words] of [
      ["limited", "Too many confirmation emails. Try Send it again later."],
      ["failed", "The confirmation email could not be sent. Try Send it again."],
    ] as const) {
      service.getMarketing.mockResolvedValue(view("off"));
      service.setMarketing.mockResolvedValue({ marketing: view("pending"), confirmation });
      const { unmount } = render(<NewsByEmailCard />);
      await userEvent.setup().click(await screen.findByRole("checkbox"));
      expect(await screen.findByText(words)).toBeInTheDocument();
      unmount();
    }
  });

  it("shows the box ticked for someone opted in, and unticking is one call with no question", async () => {
    service.getMarketing.mockResolvedValue(view("on"));
    service.setMarketing.mockResolvedValue({ marketing: view("off"), confirmation: null });
    render(<NewsByEmailCard />);
    const box = await screen.findByRole("checkbox", { name: "Email me news about zerohead" });
    expect(box).toBeChecked();
    expect(screen.queryByText("Check your email to confirm.")).toBeNull();
    await userEvent.setup().click(box);
    await waitFor(() => expect(screen.getByRole("checkbox")).not.toBeChecked());
    expect(service.setMarketing).toHaveBeenCalledTimes(1);
    expect(service.setMarketing).toHaveBeenCalledWith(false);
  });

  it("a choice that could not be read is said, with no box that might show the wrong thing", async () => {
    service.getMarketing.mockRejectedValueOnce(new TypeError("Failed to fetch"));
    service.getMarketing.mockResolvedValue(view("on"));
    render(<NewsByEmailCard />);
    expect(await screen.findByText("Could not read your choice.")).toBeInTheDocument();
    expect(screen.queryByRole("checkbox")).toBeNull();
    await userEvent.setup().click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("checkbox")).toBeChecked();
  });

  it("a change the service did not take leaves the box as it was, and says so", async () => {
    service.getMarketing.mockResolvedValue(view("on"));
    service.setMarketing.mockRejectedValue(new TypeError("Failed to fetch"));
    render(<NewsByEmailCard />);
    await userEvent.setup().click(await screen.findByRole("checkbox"));
    expect(await screen.findByRole("alert")).toHaveTextContent(/Could not reach the service/);
    expect(screen.getByRole("checkbox")).toBeChecked();
  });
});

describe("The confirmation link", () => {
  const token = ["made", "up", "link", "token"].join("-");

  it("confirms nothing when it is opened: only the button does, once", async () => {
    const answer = held<string>();
    service.confirmMarketing.mockReturnValue(answer.promise);
    render(<ConfirmEmailScreen token={token} />);
    expect(screen.getByRole("heading", { name: "Email me news about zerohead?" })).toBeInTheDocument();
    expect(service.confirmMarketing).not.toHaveBeenCalled();
    const yes = screen.getByRole("button", { name: "Yes, email me news" });
    const user = userEvent.setup();
    await user.click(yes);
    expect(yes).toBeDisabled();
    await user.click(yes);
    answer.release("confirmed");
    expect(await screen.findByText("Confirmed. We will email you news about zerohead.")).toBeInTheDocument();
    expect(service.confirmMarketing).toHaveBeenCalledTimes(1);
    expect(service.confirmMarketing).toHaveBeenCalledWith(token);
    expect(screen.queryByRole("button", { name: "Yes, email me news" })).toBeNull();
    expect(screen.getByRole("link", { name: "Open zerohead" })).toHaveAttribute("href", "/");
  });

  it("says in plain words what a link that does nothing is", async () => {
    for (const [result, words] of [
      ["already_confirmed", "This was already confirmed. Nothing changed."],
      ["expired", "This link has run out. Sign in and press Send it again in Settings."],
      ["not_valid", "This link no longer works. A newer one was sent, or the choice was turned off."],
    ] as const) {
      service.confirmMarketing.mockResolvedValue(result);
      const { unmount } = render(<ConfirmEmailScreen token={token} />);
      await userEvent.setup().click(screen.getByRole("button", { name: "Yes, email me news" }));
      expect(await screen.findByText(words)).toBeInTheDocument();
      unmount();
    }
  });

  it("a link with no token offers no button", () => {
    render(<ConfirmEmailScreen token="" />);
    expect(screen.getByText("This link no longer works. A newer one was sent, or the choice was turned off.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Yes, email me news" })).toBeNull();
  });

  it("a press that did not reach the service can be pressed again", async () => {
    service.confirmMarketing.mockRejectedValueOnce(new TypeError("Failed to fetch"));
    service.confirmMarketing.mockResolvedValue("confirmed");
    render(<ConfirmEmailScreen token={token} />);
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "Yes, email me news" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/Could not reach the service/);
    await user.click(screen.getByRole("button", { name: "Yes, email me news" }));
    expect(await screen.findByText("Confirmed. We will email you news about zerohead.")).toBeInTheDocument();
  });
});
