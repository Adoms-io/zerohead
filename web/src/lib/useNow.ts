import { useEffect, useMemo, useState } from "react";
import { periodRange, utcMonthStart } from "./governance";

/**
 * Returns the current timestamp in ms and ticks every `intervalMs` while `active` is true.
 */
export function useNow(active: boolean, intervalMs = 1_000): number {
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const id = setInterval(() => {
      setNow(Date.now());
    }, intervalMs);
    return () => clearInterval(id);
  }, [active, intervalMs]);

  return now;
}

const DAY_MS = 86_400_000;

/**
 * This UTC month as `{from, to}` (budgets and costs count by UTC month). It follows the calendar
 * while the tab stays open: it is read again when the window gets focus or becomes visible, and
 * at each UTC midnight, so a tab left open over the end of a month shows the new month. Reading
 * the clock asks the server for nothing; only a new month changes the range.
 */
export function useThisMonth(): { from: number; to: number } {
  const [month, setMonth] = useState(() => utcMonthStart(Date.now()));
  useEffect(() => {
    const check = () => setMonth(utcMonthStart(Date.now()));
    let timer: ReturnType<typeof setTimeout>;
    const armMidnight = () => {
      const now = Date.now();
      const next = Math.floor(now / DAY_MS) * DAY_MS + DAY_MS;
      timer = setTimeout(() => {
        check();
        armMidnight();
      }, next - now + 1_000);
    };
    armMidnight();
    window.addEventListener("focus", check);
    document.addEventListener("visibilitychange", check);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("focus", check);
      document.removeEventListener("visibilitychange", check);
    };
  }, []);
  return useMemo(() => periodRange("this_month", month), [month]);
}
