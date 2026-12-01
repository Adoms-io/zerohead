import { describe, expect, it } from "vitest";
import { approvalAsk } from "./approvals";

describe("approvalAsk", () => {
  it("takes the command from the first code block and the reason from the first sentence", () => {
    const ask = approvalAsk({
      details:
        "It adds an expiry time to sessions, which is what stops the loop. It changes the production database.\n\n```sh\nsqlx migrate run --source migrations/\n```\n",
    });
    expect(ask).toEqual({
      reason: "It adds an expiry time to sessions, which is what stops the loop.",
      command: "sqlx migrate run --source migrations/",
      moreBlocks: 0,
    });
  });

  it("reads a heading or a list item as a sentence, and has no command without a block", () => {
    expect(approvalAsk({ details: "## Why\n\n- **Needed** to ship" })).toEqual({
      reason: "Why Needed to ship",
      command: null,
      moreBlocks: 0,
    });
  });

  it("says an outside call with its stored arguments", () => {
    expect(
      approvalAsk({
        details: "ignored",
        external: { connector_name: "GitHub", tool: "create_issue", arguments_summary: '{"title":"Bug"}' },
      }),
    ).toEqual({ reason: "It calls create_issue on GitHub.", command: '{"title":"Bug"}', moreBlocks: 0 });
  });

  it("does not invent a reason", () => {
    expect(approvalAsk({ details: "  " })).toEqual({ reason: "The agent gave no details.", command: null, moreBlocks: 0 });
  });

  it("says how many more code blocks there are than the one it shows", () => {
    const details = "Two steps.\n\n```\nfirst\n```\n\nthen\n\n```\nsecond\n```\n\n```\nthird\n```";
    expect(approvalAsk({ details })).toMatchObject({ command: "first", moreBlocks: 2 });
    expect(approvalAsk({ details: "One.\n\n```\nonly\n```" })).toMatchObject({ command: "only", moreBlocks: 0 });
    expect(approvalAsk({ details: "No blocks." })).toMatchObject({ command: null, moreBlocks: 0 });
  });
});
