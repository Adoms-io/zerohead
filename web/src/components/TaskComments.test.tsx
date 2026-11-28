import { render, screen } from "@testing-library/react";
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

    expect(onAddComment).toHaveBeenCalledWith("Please add a unit test too.");
    expect(input).toHaveValue("");
  });
});
