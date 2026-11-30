import { readStorage, writeStorage } from "../api/storage";

/**
 * The theme the owner picked in Settings, kept in this browser. "system" follows the system's
 * light or dark setting. It is applied as data-theme on <html>, which @zerohead/design/tokens.css
 * reads; main.tsx imports this module first, so it is set before the app first renders.
 */
export type ThemeChoice = "system" | "dark" | "light";

export const THEME_KEY = "zerohead.theme";

export function storedTheme(): ThemeChoice {
  const value = readStorage(THEME_KEY);
  return value === "dark" || value === "light" ? value : "system";
}

export function applyTheme(choice: ThemeChoice, root: HTMLElement = document.documentElement): void {
  if (choice === "system") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", choice);
}

export function setTheme(choice: ThemeChoice): void {
  writeStorage(THEME_KEY, choice === "system" ? null : choice);
  applyTheme(choice);
}

applyTheme(storedTheme());
