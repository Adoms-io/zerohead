import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { MarkDoneSplitButton } from "./MarkDoneSplitButton";

describe("MarkDoneSplitButton", () => {
  it("renders a single button without dropdown when openSubtaskCount is 0", () => {
    render(
      <MarkDoneSplitButton
        openSubtaskCount={0}
        cascadeSupported={true}
        pending={false}
        onMarkDone={vi.fn()}
        onMarkDoneWithSubtasks={vi.fn()}
      />,
    );

    expect(screen.getByRole("button", { name: "Mark as done" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "More mark as done options" })).not.toBeInTheDocument();
  });

  it("renders a single button without dropdown when cascadeSupported is false", () => {
    render(
      <MarkDoneSplitButton
        openSubtaskCount={4}
        cascadeSupported={false}
        pending={false}
        onMarkDone={vi.fn()}
        onMarkDoneWithSubtasks={vi.fn()}
      />,
    );

    expect(screen.getByRole("button", { name: "Mark as done" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "More mark as done options" })).not.toBeInTheDocument();
  });

  it("uses singular and plural labels for open subtask counts and invokes the right callbacks", async () => {
    const user = userEvent.setup();
    const onMarkDone = vi.fn();
    const onMarkDoneWithSubtasks = vi.fn();

    const { rerender } = render(
      <MarkDoneSplitButton
        openSubtaskCount={1}
        cascadeSupported={true}
        pending={false}
        onMarkDone={onMarkDone}
        onMarkDoneWithSubtasks={onMarkDoneWithSubtasks}
      />,
    );

    const trigger = screen.getByRole("button", { name: "More mark as done options" });
    expect(trigger).toHaveAttribute("aria-haspopup", "menu");
    expect(trigger).toHaveAttribute("aria-expanded", "false");

    await user.click(trigger);
    expect(trigger).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("menu", { name: "Mark as done options" })).toBeInTheDocument();
    const singularItem = screen.getByRole("menuitem", { name: "Mark this and 1 subtask as done" });
    expect(singularItem).toHaveFocus();

    await user.click(singularItem);
    expect(onMarkDoneWithSubtasks).toHaveBeenCalledTimes(1);
    expect(onMarkDone).not.toHaveBeenCalled();
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();

    rerender(
      <MarkDoneSplitButton
        openSubtaskCount={3}
        cascadeSupported={true}
        pending={false}
        onMarkDone={onMarkDone}
        onMarkDoneWithSubtasks={onMarkDoneWithSubtasks}
      />,
    );

    await user.click(screen.getByRole("button", { name: "Mark as done" }));
    expect(onMarkDone).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole("button", { name: "More mark as done options" }));
    expect(
      screen.getByRole("menuitem", { name: "Mark this and 3 subtasks as done" }),
    ).toBeInTheDocument();
  });

  it("supports keyboard open/navigation, Escape focus return, and click-outside dismissal", async () => {
    const user = userEvent.setup();
    render(
      <div>
        <button type="button">Outside</button>
        <MarkDoneSplitButton
          openSubtaskCount={2}
          cascadeSupported={true}
          pending={false}
          onMarkDone={vi.fn()}
          onMarkDoneWithSubtasks={vi.fn()}
        />
      </div>,
    );

    const trigger = screen.getByRole("button", { name: "More mark as done options" });
    trigger.focus();

    await user.keyboard("{ArrowDown}");
    const item = screen.getByRole("menuitem", { name: "Mark this and 2 subtasks as done" });
    expect(item).toHaveFocus();

    await user.keyboard("{ArrowUp}{Home}{End}");
    expect(item).toHaveFocus();

    await user.keyboard("{Escape}");
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();

    await user.keyboard("{ArrowUp}");
    expect(screen.getByRole("menu")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Outside" }));
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
  });

  it("disables controls and closes the menu while pending", async () => {
    const user = userEvent.setup();
    const { rerender } = render(
      <MarkDoneSplitButton
        openSubtaskCount={2}
        cascadeSupported={true}
        pending={false}
        onMarkDone={vi.fn()}
        onMarkDoneWithSubtasks={vi.fn()}
      />,
    );

    await user.click(screen.getByRole("button", { name: "More mark as done options" }));
    expect(screen.getByRole("menu")).toBeInTheDocument();

    rerender(
      <MarkDoneSplitButton
        openSubtaskCount={2}
        cascadeSupported={true}
        pending={true}
        onMarkDone={vi.fn()}
        onMarkDoneWithSubtasks={vi.fn()}
      />,
    );

    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Mark as done" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "More mark as done options" })).toBeDisabled();
  });
});
