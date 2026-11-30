import { afterEach, describe, expect, it, vi } from "vitest";
import { applyTheme, setTheme, storedTheme, THEME_KEY } from "./theme";

const root = document.documentElement;

afterEach(() => {
  window.localStorage.clear();
  root.removeAttribute("data-theme");
  vi.restoreAllMocks();
});

describe("theme", () => {
  it("follows the system when nothing, or something unknown, is stored", () => {
    expect(storedTheme()).toBe("system");
    window.localStorage.setItem(THEME_KEY, "blue");
    expect(storedTheme()).toBe("system");
  });

  it("keeps Dark and Light in this browser and sets data-theme on <html>", () => {
    setTheme("light");
    expect(window.localStorage.getItem(THEME_KEY)).toBe("light");
    expect(root.getAttribute("data-theme")).toBe("light");
    expect(storedTheme()).toBe("light");

    setTheme("dark");
    expect(root.getAttribute("data-theme")).toBe("dark");
    expect(storedTheme()).toBe("dark");
  });

  it("System removes the stored choice and the attribute", () => {
    setTheme("dark");
    setTheme("system");
    expect(window.localStorage.getItem(THEME_KEY)).toBeNull();
    expect(root.hasAttribute("data-theme")).toBe(false);
  });

  it("applies the stored choice as soon as the module is loaded", async () => {
    window.localStorage.setItem(THEME_KEY, "light");
    vi.resetModules();
    await import("./theme");
    expect(root.getAttribute("data-theme")).toBe("light");
  });

  it("still applies a choice when storage cannot be used", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    setTheme("dark");
    expect(root.getAttribute("data-theme")).toBe("dark");
    applyTheme("system");
    expect(root.hasAttribute("data-theme")).toBe(false);
  });
});
