import { describe, expect, it } from "vitest";
import type { RunLogEntry, TaskComment } from "../api/types";
import { taskLinks } from "./taskLinks";

const comment = (author: string, body: string, at: number) =>
  ({ id: `c${at}`, task_id: "t1", author, body, created_at: at }) as unknown as TaskComment;
const text = (body: string, at: number) =>
  ({ seq: at, at, event: { type: "text", text: body } }) as unknown as RunLogEntry;

describe("taskLinks", () => {
  it("lists what agents wrote, pull requests first, once each, without the owner's links", () => {
    const links = taskLinks({
      comments: [
        comment("user", "see https://example.com/mine", 1),
        comment("agent:a1", "Opened https://github.com/Adoms-io/zerohead/pull/93.", 2),
        comment("agent:a1", "Docs at (https://zerohead.app/docs/install), and https://github.com/Adoms-io/zerohead/pull/93", 5),
      ],
      logs: [[text("Merge request: https://gitlab.com/group/sub/proj/-/merge_requests/7, then **https://x.dev/a**", 3)], undefined],
      answers: [{ text: "Done: https://zerohead.app/docs/install", at: 6 }, { text: null, at: 7 }],
    });
    expect(links.map((l) => [l.label, l.pullRequest])).toEqual([
      ["Adoms-io/zerohead #93", true],
      ["group/sub/proj #7", true],
      ["zerohead.app/docs/install", false],
      ["x.dev/a", false],
    ]);
    expect(links[0]!.url).toBe("https://github.com/Adoms-io/zerohead/pull/93");
    expect(links[0]!.at).toBe(5);
  });

  it("keeps a bracket that belongs to the address and drops what is not a web address", () => {
    const links = taskLinks({
      comments: [comment("agent:a1", "https://en.wikipedia.org/wiki/Rust_(language) javascript:alert(1) ftp://x", 1)],
      logs: [],
      answers: [],
    });
    expect(links.map((l) => l.url)).toEqual(["https://en.wikipedia.org/wiki/Rust_(language)"]);
  });
});
