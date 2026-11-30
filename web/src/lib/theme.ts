import { readStorage, writeStorage } from "../api/storage";

/**
 * The theme the owner picked in Settings, kept in this browser. "system" follows the system's
 * light or dark setting. It is applied as data-theme on <html>, which @zerohead/design/tokens.css
 * reads. public/theme-boot.js applies the stored choice before the first paint; this module
 * applies a new choice, and the stored one again when the app starts.
 */
export type ThemeChoice = "system" | "dark" | "light";

export const THEME_KEY = "zerohead.theme";

/** The page colour of each theme (the working state), for the browser's bar. */
export const THEME_PAGE = { dark: "#191917", light: "#f3f1ec" } as const;

export function storedTheme(): ThemeChoice {
  const value = readStorage(THEME_KEY);
  return value === "dark" || value === "light" ? value : "system";
}

export function applyTheme(choice: ThemeChoice, root: HTMLElement = document.documentElement): void {
  if (choice === "system") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", choice);
  // The browser's bar follows the theme in force: the pick, or each system theme's own colour.
  for (const meta of Array.from(document.querySelectorAll<HTMLMetaElement>('meta[name="theme-color"]'))) {
    const systemTheme = meta.media.includes("light") ? "light" : "dark";
    meta.content = THEME_PAGE[choice === "system" ? systemTheme : choice];
  }
}

export function setTheme(choice: ThemeChoice): void {
  writeStorage(THEME_KEY, choice === "system" ? null : choice);
  applyTheme(choice);
}

applyTheme(storedTheme());
