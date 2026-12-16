import { afterEach, describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ThemeCard } from "./ThemeCard";
import { DESIGN_KEY, THEME_KEY, setTheme } from "../lib/theme";

afterEach(() => {
  vi.restoreAllMocks();
  window.localStorage.clear();
  document.documentElement.removeAttribute("data-theme");
  document.documentElement.removeAttribute("data-design");
});

const button = (name: string) => screen.getByRole("button", { name });

describe("ThemeCard", () => {
  it("starts in Classic following the system", () => {
    render(<ThemeCard />);
    expect(screen.getByLabelText("Theme")).toHaveTextContent("System");
    expect(button("Switch to Alpine")).toBeVisible();
  });

  it("keeps the design separate from the light or dark preference", async () => {
    const user = userEvent.setup();
    setTheme("dark");
    const card = render(<ThemeCard />);
    await user.click(button("Switch to Alpine"));
    expect(document.documentElement.dataset.design).toBe("alpine");
    expect(localStorage.getItem(DESIGN_KEY)).toBe("alpine");
    card.unmount();
    render(<ThemeCard />);
    await user.click(button("Switch to Classic"));
    expect(document.documentElement.dataset.design).toBeUndefined();
    expect(localStorage.getItem(DESIGN_KEY)).toBeNull();
    expect(document.documentElement.dataset.theme).toBe("dark");
  });

  it("retains the active appearance on return when storage is blocked", async () => {
    const user = userEvent.setup();
    setTheme("dark");
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("blocked"); });
    const card = render(<ThemeCard />);
    await user.click(button("Use light theme"));
    await user.click(button("Switch to Alpine"));
    card.unmount();
    render(<ThemeCard />);
    expect(button("Use dark theme")).toBeVisible();
    expect(button("Switch to Classic")).toBeVisible();
  });

  it("switches modes with one button and can resume following the system", async () => {
    const user = userEvent.setup();
    setTheme("dark");
    render(<ThemeCard />);
    await user.click(button("Use light theme"));
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(localStorage.getItem(THEME_KEY)).toBe("light");
    await user.click(button("Use dark theme"));
    expect(document.documentElement.dataset.theme).toBe("dark");
    const follow = screen.getByRole("checkbox", { name: "Follow system" });
    expect(follow).not.toBeChecked();
    await user.click(follow);
    expect(follow).toBeChecked();
    expect(document.documentElement.dataset.theme).toBeUndefined();
    expect(localStorage.getItem(THEME_KEY)).toBeNull();
  });
});
