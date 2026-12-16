import { useEffect, useState } from "react";
import { flushSync } from "react-dom";
import { Contrast, Moon, Mountain, Sun } from "lucide-react";
import { revealAppearance } from "@zerohead/design/appearance";
import { setDesign, setTheme, type DesignChoice, type ThemeChoice } from "../lib/theme";
import { Button, Card } from "./ui";

const LIGHT = "(prefers-color-scheme: light)";

/** Read the active preferences on entry, even if browser storage rejected the last write. */
export function ThemeCard() {
  const [design, changeDesign] = useState<DesignChoice>(() =>
    document.documentElement.dataset.design === "alpine" ? "alpine" : "classic",
  );
  const [choice, setChoice] = useState<ThemeChoice>(() => {
    const mode = document.documentElement.dataset.theme;
    return mode === "light" || mode === "dark" ? mode : "system";
  });
  const [lightSystem, setLightSystem] = useState(() => window.matchMedia?.(LIGHT).matches ?? false);
  useEffect(() => {
    const media = window.matchMedia?.(LIGHT);
    const update = () => setLightSystem(media.matches);
    media?.addEventListener?.("change", update);
    return () => media?.removeEventListener?.("change", update);
  }, []);

  const light = choice === "system" ? lightSystem : choice === "light";
  const nextDesign = design === "classic" ? "alpine" : "classic";
  const ModeIcon = light ? Moon : Sun;

  function chooseMode(button: HTMLElement, mode: ThemeChoice) {
    revealAppearance(button, () => {
      setTheme(mode);
      flushSync(() => setChoice(mode));
    });
  }

  return (
    <Card id="appearance" className="space-y-3 p-4">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <Contrast className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        Appearance
      </h2>
      <div role="group" aria-label="Design" className="flex flex-wrap items-center justify-between gap-2 text-sm">
        <div>
          Design
          <p className="text-[var(--text-secondary)]">{design === "classic" ? "Classic" : "Alpine"}</p>
        </div>
        <Button size="sm" onClick={(event) => revealAppearance(event.currentTarget, () => {
          setDesign(nextDesign);
          flushSync(() => changeDesign(nextDesign));
        })}>
          <Mountain size={16} aria-hidden="true" />
          Switch to {nextDesign === "classic" ? "Classic" : "Alpine"}
        </Button>
      </div>
      <div role="group" aria-label="Theme" className="flex flex-wrap items-center justify-between gap-2 text-sm">
        <div>
          Theme
          <p className="text-[var(--text-secondary)]">
            {choice === "system" && "System · "}{light ? "Light" : "Dark"}
          </p>
        </div>
        <Button size="sm" onClick={(event) => chooseMode(event.currentTarget, light ? "dark" : "light")}>
          <ModeIcon size={16} aria-hidden="true" />
          Use {light ? "dark" : "light"} theme
        </Button>
      </div>
      <div className="flex flex-wrap items-center justify-between gap-1 text-xs text-[var(--text-muted)]">
        Kept in this browser only.
        <label className="inline-flex min-h-11 cursor-pointer items-center gap-2 text-sm text-[var(--text-secondary)] sm:min-h-9">
          <input
            type="checkbox"
            checked={choice === "system"}
            onChange={(event) => chooseMode(event.currentTarget, event.currentTarget.checked ? "system" : light ? "light" : "dark")}
          />
          Follow system
        </label>
      </div>
    </Card>
  );
}
