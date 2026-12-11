import { describe, expect, it } from "vitest";
import type { UpdateStatus } from "../api/types";
import {
  canApply,
  canChangeUpdates,
  dismissedVersion,
  dismissLocalWhatsNew,
  dismissVersion,
  formatReleaseNotesMarkdown,
  holdSentence,
  localDismissedWhatsNew,
  noticeFor,
  NOTICE_DISMISSED_KEY,
  POST_UPDATE_DISMISSED_KEY,
  shouldShowPostUpdateBanner,
  updateLine,
  whatsNewHeading,
} from "./updates";
import { UPDATE_NOTES_API_LEVEL } from "../api/serverInfo";

const NOW = Date.UTC(2026, 11, 7, 12, 0, 0);

function status(extra: Partial<UpdateStatus> = {}): UpdateStatus {
  return {
    mode: "notify",
    running: "0.1.4",
    phase: { state: "idle" },
    runs_going: 0,
    can_update: true,
    ...extra,
  };
}

describe("the line of state, one per phase", () => {
  it("up to date, with when it was checked", () => {
    const line = updateLine(
      status({ checked_at: NOW - 2 * 3_600_000, result: "Up to date." }),
      NOW,
    );
    expect(line).toBe("zerohead 0.1.4. Up to date, checked 2 hours ago.");
  });

  it("says it has not looked yet", () => {
    expect(updateLine(status(), NOW)).toBe("zerohead 0.1.4. Not checked yet.");
  });

  it("a later version is available", () => {
    expect(updateLine(status({ available: "0.2.0", result: "0.2.0 is available." }), NOW)).toBe(
      "0.2.0 is available.",
    );
  });

  it("checking and downloading", () => {
    expect(updateLine(status({ phase: { state: "checking" } }), NOW)).toBe(
      "Checking for a new version.",
    );
    expect(updateLine(status({ phase: { state: "downloading", version: "0.2.0" } }), NOW)).toBe(
      "Downloading 0.2.0.",
    );
  });

  it("waiting for one run, several runs, and none", () => {
    const waiting = (runs_going: number) =>
      updateLine(status({ phase: { state: "waiting", version: "0.2.0" }, runs_going }), NOW);
    expect(waiting(1)).toBe("Updating to 0.2.0: waiting for 1 run to end.");
    expect(waiting(3)).toBe("Updating to 0.2.0: waiting for 3 runs to end.");
    expect(waiting(0)).toBe("Updating to 0.2.0: no run is going, so it starts now.");
  });

  it("restarting says the computer's own words when it has them", () => {
    const phase = { state: "restarting", version: "0.2.0" } as const;
    expect(updateLine(status({ phase }), NOW)).toBe("Restarting to finish the update to 0.2.0.");
    expect(updateLine(status({ phase, detail: "Restarting to finish the update to 0.2.0." }), NOW)).toBe(
      "Restarting to finish the update to 0.2.0.",
    );
  });

  it("a new version on trial, and a finished update", () => {
    expect(updateLine(status({ running: "0.2.0", phase: { state: "trial", version: "0.2.0" } }), NOW)).toBe(
      "zerohead 0.2.0 has just started. Runs begin again in a moment.",
    );
    expect(
      updateLine(
        status({ running: "0.2.0", phase: { state: "done", version: "0.2.0" }, result: "Updated to 0.2.0." }),
        NOW,
      ),
    ).toBe("Updated to 0.2.0.");
  });

  it("a finished update is replaced by the next check's answer", () => {
    expect(
      updateLine(
        status({
          running: "0.2.0",
          phase: { state: "done", version: "0.2.0" },
          result: "Up to date.",
          checked_at: NOW - 60_000,
        }),
        NOW,
      ),
    ).toBe("zerohead 0.2.0. Up to date, checked 1 minute ago.");
  });

  it("went back, and did not finish, are the computer's words", () => {
    const back = "0.2.0 did not start, so zerohead went back to 0.1.4.";
    expect(updateLine(status({ result: back }), NOW)).toBe(back);
    const unfinished = "The update to 0.2.0 did not finish.";
    expect(updateLine(status({ result: unfinished }), NOW)).toBe(unfinished);
  });

  it("failed checks are said only when the computer says why", () => {
    expect(
      updateLine(status({ result: "Up to date.", checked_at: NOW - 1000, last_error: "Could not reach zerohead.app." }), NOW),
    ).toBe("zerohead 0.1.4. Up to date, checked just now. Checks have been failing: Could not reach zerohead.app.");
  });
});

describe("the notice", () => {
  const available = status({ available: "0.2.0" });

  it("shows in notify mode when a version is available", () => {
    expect(noticeFor(available, null)).toEqual({ version: "0.2.0", text: "zerohead 0.2.0 is available." });
  });

  it("is not shown in off or automatic mode", () => {
    expect(noticeFor({ ...available, mode: "off" }, null)).toBeNull();
    expect(noticeFor({ ...available, mode: "auto" }, null)).toBeNull();
  });

  it("is not shown with nothing available, while an update goes, or when this computer cannot update", () => {
    expect(noticeFor(status(), null)).toBeNull();
    expect(noticeFor({ ...available, phase: { state: "waiting", version: "0.2.0" } }, null)).toBeNull();
    expect(noticeFor({ ...available, can_update: false, why_not: "Built from source." }, null)).toBeNull();
  });

  it("is dismissed per version, and a newer version shows again", () => {
    expect(noticeFor(available, "0.2.0")).toBeNull();
    expect(noticeFor({ ...available, available: "0.2.1" }, "0.2.0")).not.toBeNull();
  });

  it("keeps the dismissed version in localStorage, and works without it", () => {
    window.localStorage.clear();
    expect(dismissedVersion()).toBeNull();
    dismissVersion("0.2.0");
    expect(window.localStorage.getItem(NOTICE_DISMISSED_KEY)).toBe("0.2.0");
    expect(dismissedVersion()).toBe("0.2.0");
    const broken = () => {
      throw new Error("no storage");
    };
    const getItem = Storage.prototype.getItem;
    const setItem = Storage.prototype.setItem;
    Storage.prototype.getItem = broken;
    Storage.prototype.setItem = broken;
    try {
      expect(dismissedVersion()).toBeNull();
      expect(() => dismissVersion("0.2.1")).not.toThrow();
    } finally {
      Storage.prototype.getItem = getItem;
      Storage.prototype.setItem = setItem;
      window.localStorage.clear();
    }
  });
});

describe("Home's line while held", () => {
  const waiting = (runs_going: number) =>
    status({ phase: { state: "waiting", version: "0.2.0" }, runs_going });

  it("says how many runs are still going", () => {
    expect(holdSentence(waiting(1))).toBe("Holding new runs to update zerohead. 1 run is still going.");
    expect(holdSentence(waiting(2))).toBe("Holding new runs to update zerohead. 2 runs are still going.");
  });

  it("says only the hold when no run is going", () => {
    expect(holdSentence(waiting(0))).toBe("Holding new runs to update zerohead.");
  });

  it("says it while zerohead restarts, because new runs are still held until the program is replaced", () => {
    expect(holdSentence(status({ phase: { state: "restarting", version: "0.2.0" } }))).toBe(
      "Holding new runs while zerohead restarts to update.",
    );
  });

  it("says it during the trial of the new version, and says when runs begin again", () => {
    expect(
      holdSentence(status({ running: "0.2.0", phase: { state: "trial", version: "0.2.0" } })),
    ).toBe("zerohead 0.2.0 has just started. New runs begin again in a moment.");
  });

  it("is absent where nothing is held", () => {
    expect(holdSentence(status())).toBeNull();
    expect(holdSentence(status({ phase: { state: "checking" } }))).toBeNull();
    expect(holdSentence(status({ phase: { state: "downloading", version: "0.2.0" } }))).toBeNull();
    expect(holdSentence(status({ phase: { state: "done", version: "0.2.0" } }))).toBeNull();
    expect(holdSentence(undefined)).toBeNull();
  });
});

describe("the date an update ended", () => {
  // Noon UTC, so the day is the same in every time zone a test machine could be in.
  const ended = Date.UTC(2026, 11, 6, 12, 0, 0);

  it("is said after the words of an update that finished, went back or did not finish", () => {
    const line = (result: string, extra: Partial<UpdateStatus> = {}) =>
      updateLine(status({ result, finished_at: ended, ...extra }), NOW);
    expect(line("Updated to 0.2.0.", { running: "0.2.0", phase: { state: "done", version: "0.2.0" } })).toBe(
      "Updated to 0.2.0 on 6 Dec.",
    );
    expect(line("0.2.0 did not start, so zerohead went back to 0.1.4.")).toBe(
      "0.2.0 did not start, so zerohead went back to 0.1.4 on 6 Dec.",
    );
    expect(line("The update to 0.2.0 did not finish.", { available: "0.2.0" })).toBe(
      "The update to 0.2.0 did not finish on 6 Dec.",
    );
  });

  it("goes in front of any other words, so it is never glued to a path or a version", () => {
    const line = (result: string) => updateLine(status({ result, finished_at: ended }), NOW);
    expect(line("The update to 0.2.0 did not start (no such file). zerohead is still 0.1.4.")).toBe(
      "6 Dec: The update to 0.2.0 did not start (no such file). zerohead is still 0.1.4.",
    );
    expect(
      line(
        "0.2.0 did not start, and zerohead could not go back to 0.1.4 (disk full). The old program is /opt/z/.zerohead.previous and a copy of the data is in /opt/z/updates/0.1.4.",
      ),
    ).toBe(
      "6 Dec: 0.2.0 did not start, and zerohead could not go back to 0.1.4 (disk full). The old program is /opt/z/.zerohead.previous and a copy of the data is in /opt/z/updates/0.1.4.",
    );
    expect(line("The download of 0.2.0 is not signed by zerohead, so nothing was changed.")).toBe(
      "6 Dec: The download of 0.2.0 is not signed by zerohead, so nothing was changed.",
    );
  });

  it("is left out when the computer sends none (an older zerohead)", () => {
    expect(updateLine(status({ result: "Updated to 0.2.0." }), NOW)).toBe("Updated to 0.2.0.");
  });

  it("is never put on a check's words", () => {
    expect(updateLine(status({ result: "Up to date.", checked_at: NOW - 60_000, finished_at: ended }), NOW)).toBe(
      "zerohead 0.1.4. Up to date, checked 1 minute ago.",
    );
  });
});

describe("after an update that did not finish", () => {
  const unfinished = status({
    available: "0.2.0",
    result: "The update to 0.2.0 did not finish.",
  });

  it("offers Update now again: the owner may press it (plan/10 §5 step 4)", () => {
    expect(canApply(unfinished)).toBe(true);
  });

  it("the line keeps the computer's words, and the notice offers it again in notify mode", () => {
    expect(updateLine(unfinished, NOW)).toBe("The update to 0.2.0 did not finish.");
    // A later check says it is available, and the line says that.
    expect(updateLine({ ...unfinished, result: "0.2.0 is available." }, NOW)).toBe("0.2.0 is available.");
    expect(noticeFor(unfinished, null)).toEqual({
      version: "0.2.0",
      text: "zerohead 0.2.0 is available.",
    });
  });
});

describe("who may change updates", () => {
  it("only this computer's own app", () => {
    expect(canChangeUpdates({ hosted: false, isRemote: false })).toBe(true);
    expect(canChangeUpdates({ hosted: true, isRemote: false })).toBe(false);
    expect(canChangeUpdates({ hosted: false, isRemote: true })).toBe(false);
  });
});

describe("release notes helpers (plan/37)", () => {
  it("builds headings for one or multiple versions", () => {
    expect(whatsNewHeading([{ version: "0.15.0", notes: "Hi" }])).toBe("What's new in 0.15.0");
    expect(
      whatsNewHeading([
        { version: "0.15.0", notes: "A" },
        { version: "0.14.0", notes: "B" },
        { version: "0.13.0", notes: "C" },
      ]),
    ).toBe("What's new in 0.13.0–0.15.0");
  });

  it("appends Earlier releases omitted when 10 releases are bundled", () => {
    const ten = Array.from({ length: 10 }, (_, i) => ({
      version: `0.${10 - i}.0`,
      notes: `- Item ${i}`,
    }));
    const md = formatReleaseNotesMarkdown(ten);
    expect(md).toContain("## 0.10.0\n\n- Item 0");
    expect(md).toContain("Earlier releases omitted.");
    expect(formatReleaseNotesMarkdown(ten.slice(0, 2))).not.toContain("Earlier releases omitted.");
  });

  it("gates Home post-update banner on API level 35, phase, unseen flag, and local dismissal", () => {
    const server35 = { version: "0.15.0", apiLevel: UPDATE_NOTES_API_LEVEL, minAppLevel: 1 };
    const server34 = { version: "0.14.0", apiLevel: 34, minAppLevel: 1 };
    const ready = status({
      running: "0.15.0",
      phase: { state: "done", version: "0.15.0" },
      installed_notes: [{ version: "0.15.0", notes: "### Added\n- Notes" }],
      whats_new_unseen: true,
    });
    expect(shouldShowPostUpdateBanner(ready, server35, null)).toBe(true);
    expect(shouldShowPostUpdateBanner(ready, server34, null)).toBe(false);
    expect(shouldShowPostUpdateBanner(ready, server35, "0.15.0")).toBe(false);
    expect(shouldShowPostUpdateBanner({ ...ready, whats_new_unseen: false }, server35, null)).toBe(false);
    expect(
      shouldShowPostUpdateBanner({ ...ready, phase: { state: "trial", version: "0.15.0" } }, server35, null),
    ).toBe(false);
    window.localStorage.clear();
    dismissLocalWhatsNew("0.15.0");
    expect(window.localStorage.getItem(POST_UPDATE_DISMISSED_KEY)).toBe("0.15.0");
    expect(localDismissedWhatsNew()).toBe("0.15.0");
    window.localStorage.clear();
  });
});
