import { afterEach, describe, expect, it } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ThemeCard } from "./ThemeCard";
import { THEME_KEY } from "../lib/theme";

afterEach(() => {
  window.localStorage.clear();
  document.documentElement.removeAttribute("data-theme");
});

describe("ThemeCard", () => {
  it("offers System, Dark and Light, starting from System", () => {
    render(<ThemeCard />);
    const select = screen.getByLabelText("Theme");
    expect(select).toHaveValue("system");
    expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual([
      "System",
      "Dark",
      "Light",
    ]);
  });

  it("shows the stored choice", () => {
    window.localStorage.setItem(THEME_KEY, "dark");
    render(<ThemeCard />);
    expect(screen.getByLabelText("Theme")).toHaveValue("dark");
  });

  it("applies and keeps a new choice, and System forgets it", async () => {
    const user = userEvent.setup();
    render(<ThemeCard />);
    await user.selectOptions(screen.getByLabelText("Theme"), "light");
    expect(document.documentElement.getAttribute("data-theme")).toBe("light");
    expect(window.localStorage.getItem(THEME_KEY)).toBe("light");

    await user.selectOptions(screen.getByLabelText("Theme"), "system");
    expect(document.documentElement.hasAttribute("data-theme")).toBe(false);
    expect(window.localStorage.getItem(THEME_KEY)).toBeNull();
  });
});
