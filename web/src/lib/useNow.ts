import { useEffect, useState } from "react";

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
