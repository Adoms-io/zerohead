import { screen } from "@testing-library/react";
import { COMPANY, renderInShell, renderWithApi as render } from "../test/harness";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { Agent, TaskComment } from "../api/types";
import { TaskComments } from "./TaskComments";

const ADA: Agent = {
  id: "agent-1",
  name: "Ada",
  title: "Engineer",
  reports_to: null,
  adapter: "claude_code",
  adapter_config: {},
  status: "active",
  trust: "trusted",
  heartbeat_interval_s: null,
  instructions: "",
  created_at: 1,
  updated_at: 1,
};

describe("TaskComments", () => {
  it("renders comments with resolved actors and submits new comments", async () => {
    const user = userEvent.setup();
    const onAddComment = vi.fn().mockResolvedValue(undefined);
    const agentsById = new Map([[ADA.id, ADA]]);

    const comments: TaskComment[] = [
      {
        id: "c1",
        task_id: "t1",
        author: "agent:agent-1",
        body: "Started working on the endpoint.",
        created_at: Date.now() - 60_000,
      },
      {
        id: "c2",
        task_id: "t1",
        author: "system",
        body: "Run failed: timeout.",
        created_at: Date.now() - 30_000,
      },
    ];

    render(
      <TaskComments
        comments={comments}
        agentsById={agentsById}
        onAddComment={onAddComment}
      />,
    );

    expect(screen.getByText("Ada")).toBeInTheDocument();
    expect(screen.getByText("Started working on the endpoint.")).toBeInTheDocument();
    expect(screen.getByText("System")).toBeInTheDocument();
    expect(screen.getByText("Run failed: timeout.")).toBeInTheDocument();

    const input = screen.getByLabelText("Add a comment");
    await user.type(input, "Please add a unit test too.");
    await user.click(screen.getByRole("button", { name: "Comment" }));

    expect(onAddComment).toHaveBeenCalledWith("Please add a unit test too.", undefined);
    expect(input).toHaveValue("");
  });

  it("supplies staged attachment IDs to the comment callback", async () => {
    const user = userEvent.setup();
    const onAddComment = vi.fn().mockResolvedValue(undefined);
    await renderInShell({
      entry: "/comments",
      serverApiLevel: 52,
      routes: [{ path: "comments", element: <TaskComments companyId={COMPANY.id}
        comments={[]} agentsById={new Map()} onAddComment={onAddComment} /> }],
      handlers: {
        "attachments.upload_start": () => ({ upload_id: "queued", chunk_size: 512 }),
        "attachments.upload_chunk": () => ({ received_bytes: 3 }),
      },
    });
    await user.upload(screen.getByLabelText("Attach to comment"), new File(["abc"], "ref.png", { type: "image/png" }));
    await user.type(screen.getByLabelText("Add a comment"), "Review this");
    await user.click(screen.getByRole("button", { name: "Comment" }));
    expect(await screen.findByRole("button", { name: "Comment" })).toBeEnabled();
    expect(onAddComment).toHaveBeenCalledWith("Review this", ["queued"]);
  });

  it("keeps comment text on failed submission and uses readOnly instead of disabled while submitting (I3 & M9)", async () => {
    const user = userEvent.setup();
    const onAddComment = vi.fn().mockRejectedValue(new Error("Connection lost"));

    const { rerender } = render(
      <TaskComments
        comments={[]}
        agentsById={new Map()}
        onAddComment={onAddComment}
      />,
    );

    const input = screen.getByLabelText("Add a comment");
    await user.type(input, "Important draft");
    await user.click(screen.getByRole("button", { name: "Comment" }));

    expect(screen.getByRole("alert")).toHaveTextContent("Connection lost");
    expect(input).toHaveValue("Important draft");

    rerender(
      <TaskComments
        comments={[]}
        agentsById={new Map()}
        submitting={true}
        onAddComment={onAddComment}
      />,
    );
    expect(input).not.toBeDisabled();
    expect(input).toHaveAttribute("readonly");
  });
});
