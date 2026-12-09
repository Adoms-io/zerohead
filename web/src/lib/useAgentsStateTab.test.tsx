import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { AgentsStateResult } from "./agentsState";
import { useAgentsStateTab } from "./useAgentsState";

const of = (state: AgentsStateResult["state"]): AgentsStateResult => ({
  state,
  stoppedBy: null,
  needs: [],
  running: [],
  runningAgentIds: state === "working" ? ["a"] : [],
});

function setHidden(hidden: boolean) {
  Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
  document.dispatchEvent(new Event("visibilitychange"));
}

describe("the tab", () => {
  let icon: HTMLLinkElement;
  beforeEach(() => {
    icon = document.createElement("link");
    icon.rel = "icon";
    icon.href = "/favicon.svg";
    document.head.appendChild(icon);
  });
  afterEach(() => {
    icon.remove();
    setHidden(false);
  });

  it("shows the working favicon only while the state is working", () => {
    const { rerender, unmount } = renderHook(({ r }) => useAgentsStateTab(r), {
      initialProps: { r: of("working") as AgentsStateResult | null },
    });
    expect(icon.getAttribute("href")).toBe("/favicon-working.svg");
    rerender({ r: of("quiet") });
    expect(icon.getAttribute("href")).toBe("/favicon.svg");
    rerender({ r: of("working") });
    unmount();
    expect(icon.getAttribute("href")).toBe("/favicon.svg");
  });

  it("says the state in the title only while the owner is in another tab", () => {
    const { unmount } = renderHook(() => useAgentsStateTab(of("working")));
    expect(document.title).toBe("zerohead");
    act(() => setHidden(true));
    expect(document.title).toBe("One agent is at work · zerohead");
    act(() => setHidden(false));
    expect(document.title).toBe("zerohead");
    unmount();
  });
});
