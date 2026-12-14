import { useState } from "react";
import { Contrast } from "lucide-react";
import { setTheme, storedTheme, type ThemeChoice } from "../lib/theme";
import { Card, Field, Select } from "./ui";

/** Settings: the theme, kept in this browser only. */
export function ThemeCard() {
  const [choice, setChoice] = useState<ThemeChoice>(storedTheme);

  return (
    <Card id="appearance" className="space-y-3 p-4">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <Contrast className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        Appearance
      </h2>
      <Field label="Theme" htmlFor="theme-choice" hint="Kept in this browser only.">
        <Select
          id="theme-choice"
          className="sm:max-w-xs"
          value={choice}
          onChange={(event) => {
            const next = event.target.value as ThemeChoice;
            setChoice(next);
            setTheme(next);
          }}
        >
          <option value="system">System</option>
          <option value="dark">Dark</option>
          <option value="light">Light</option>
        </Select>
      </Field>
    </Card>
  );
}
