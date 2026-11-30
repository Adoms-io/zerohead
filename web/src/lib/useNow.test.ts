import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useThisMonth } from "./useNow";

afterEach(() => vi.useRealTimers());

describe("this month", () => {
  it("moves to the new month at midnight, and on focus, while the tab stays open", () => {
    vi.useFakeTimers();
    vi.setSystemTime(Date.UTC(2026, 10, 30, 23, 59, 0));
    const { result } = renderHook(() => useThisMonth());
    expect(result.current).toEqual({ from: Date.UTC(2026, 10, 1), to: Date.UTC(2026, 11, 1) });
    act(() => {
      vi.advanceTimersByTime(2 * 60_000);
    });
    expect(result.current).toEqual({ from: Date.UTC(2026, 11, 1), to: Date.UTC(2027, 0, 1) });

    // A machine that slept through midnight: the next focus reads the clock again.
    vi.setSystemTime(Date.UTC(2027, 0, 3, 9, 0, 0));
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(result.current.from).toBe(Date.UTC(2027, 0, 1));
  });
});
