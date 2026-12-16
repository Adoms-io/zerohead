import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAddTaskComment, useCreateTask, useTaskAttachments, useTaskComments } from "../api/hooks";
import type { Attachment, Task } from "../api/types";
import { TaskComments } from "../components/TaskComments";
import { TaskCreateForm } from "../components/TaskCreateForm";
import { clearAttachmentMediaCache } from "../lib/useAttachmentMedia";
import { COMPANY, NEVER_ANSWERED, renderInShell, RpcFailure, type RpcHandlers } from "../test/harness";
import { CONNECT_STATUS, mountHosted, SERVER_INFO } from "../test/hostedHarness";
import { TaskDetailPage } from "./TaskDetailPage";

const task: Task = {
  id: "task", title: "Sample task", description: "", number: 19, priority: "medium",
  status: "todo", kind: "work", created_at: 1, updated_at: 1, created_by: "user",
  blocked_by: [], status_version: 1, assignee_agent_id: null, project_id: null,
  checkout_run_id: null, parent_task_id: null,
};
const company_id = COMPANY.id;
const task_id = task.id;
const image = new File(["abc"], "sample.jpg", { type: "image/jpeg" });
const video = new File(["abc"], "demo.mov", { type: "video/quicktime" });
const invalid = new File(["abc"], "bad.svg", { type: "image/svg+xml" });

function Create({ onCreated }: { onCreated: (task: Task) => void }) {
  const create = useCreateTask();
  return <TaskCreateForm companyId={company_id} agents={[]} projects={[]} tasks={[]}
    defaultTitle={task.title} submitting={create.isPending}
    onSubmit={(params) => create.mutateAsync(params)} onCreated={onCreated} />;
}

function Comments() {
  const post = useAddTaskComment();
  const comments = useTaskComments(company_id, task_id);
  const attachments = useTaskAttachments(company_id, task_id);
  return <TaskComments companyId={company_id} agentsById={new Map()}
    comments={comments.data ?? []} attachments={attachments.data} submitting={post.isPending}
    onAddComment={(body) => post.mutateAsync({ company_id, task_id, body })} />;
}

async function setup(entry = "/tasks/task", handlers: RpcHandlers = {}, serverApiLevel = 52) {
  const onCreated = vi.fn();
  let pending: Record<string, unknown> = {};
  let files: Attachment[] = [];
  const harness = await renderInShell({
    entry, serverApiLevel,
    routes: [
      { path: "tasks/:taskId", element: <TaskDetailPage /> },
      { path: "create", element: <Create onCreated={onCreated} /> },
      { path: "comments", element: <Comments /> },
    ],
    handlers: {
      "tasks.get": () => ({ task }),
      "tasks.create": () => ({ task }),
      "tasks.comments": () => ({ comments: [] }),
      "tasks.comment": ({ body }) => ({ comment: { id: "comment", task_id, body, author: "user", created_at: 2 } }),
      "attachments.list": () => ({ attachments: files }),
      "attachments.upload_start": (params) => {
        pending = params;
        return { upload_id: "up", chunk_size: 2 };
      },
      "attachments.upload_chunk": ({ offset }) => ({ received_bytes: offset === 0 ? 2 : 3 }),
      "attachments.upload_finish": () => {
        const attachment = {
          id: pending.file_name, title: pending.file_name, kind: pending.kind,
          task_id, comment_id: pending.comment_id, created_at: 3, bytes: 3,
        } as Attachment;
        files = [...files, attachment];
        return { attachment };
      },
      "attachments.upload_abort": () => ({ aborted: true }),
      "attachments.delete": ({ attachment_id }) => {
        files = files.filter((file) => file.id !== attachment_id);
        return { deleted: true };
      },
      ...handlers,
    },
  });
  return { ...harness, onCreated };
}

function choose(label: string, ...files: File[]) {
  fireEvent.change(screen.getByLabelText(label), { target: { files } });
}

beforeEach(() => { vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: true })); });
afterEach(() => {
  vi.unstubAllGlobals();
  window.localStorage.clear();
  clearAttachmentMediaCache();
});

describe("Owner attachments", () => {
  it("uses only the connected relay to upload a new task's photo", async () => {
    const user = userEvent.setup();
    const onCreated = vi.fn();
    const { calls, open } = mountHosted(<Create onCreated={onCreated} />, {
      respond(method) {
        if (method === "connect.status") return { status: CONNECT_STATUS, server: { ...SERVER_INFO, api_level: 52 } };
        if (method === "tasks.create") return { task };
        if (method === "attachments.upload_start") return { upload_id: "up", chunk_size: 3 };
        if (method === "attachments.upload_chunk") return { received_bytes: 3 };
        if (method === "attachments.upload_finish") return { attachment: { task_id, id: "image" } };
      },
    });
    await open();
    choose("Attach photos or videos", image);
    await user.click(screen.getByRole("button", { name: "Create task" }));
    await waitFor(() => expect(onCreated).toHaveBeenCalledWith(task));
    expect(calls).toContainEqual({
      method: "attachments.upload_chunk", params: { upload_id: "up", offset: 0, data_base64: "YWJj" },
    });
    expect(fetch).not.toHaveBeenCalled();
  });

  it("accepts drops before the first run, previews uploads, syncs events and deletes", async () => {
    const user = userEvent.setup();
    const { calls, emit } = await setup();
    const section = await screen.findByRole("region", { name: "Task attachments" });
    fireEvent.drop(section, { dataTransfer: { files: [invalid, image] } });
    expect(within(section).getByRole("alert")).toHaveTextContent("SVG files are not allowed");
    await user.click(await within(section).findByRole("button", { name: "Open image: sample.jpg" }));
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    await user.keyboard("{Escape}");
    expect(calls.find((call) => call.method === "attachments.upload_start")?.params).toEqual({
      company_id, task_id, file_name: image.name, total_bytes: 3, kind: "image",
    });
    await emit("attachment.created", { attachment: { id: "b", task_id, title: "Live", kind: "image", created_at: 1 } });
    expect(await within(section).findByText("Live")).toBeInTheDocument();
    await emit("attachment.deleted", { task_id, attachment_id: "b" });
    await waitFor(() => expect(within(section).queryByText("Live")).toBeNull());
    await user.click(within(section).getByRole("button", { name: "Delete sample.jpg" }));
    await user.click(within(section).getByText("Confirm delete"));
    await waitFor(() => expect(within(section).queryByText("sample.jpg")).toBeNull());
  });

  it("opens an owner video in the task lightbox", async () => {
    const user = userEvent.setup();
    await setup();
    const section = await screen.findByRole("region", { name: "Task attachments" });
    choose("Attach media", video);
    const preview = await within(section).findByRole("button", { name: "Preview" });
    const player = within(section).getByLabelText(video.name) as HTMLVideoElement;
    player.pause = vi.fn();
    await user.click(preview);
    expect(player.pause).toHaveBeenCalled();
    const dialog = screen.getByRole("dialog");
    expect(await within(dialog).findByLabelText(video.name)).toHaveAttribute("src", "/api/attachments/company/comp-1/demo.mov");
  });

  it("cancels an in-flight upload after start and cleans it up", async () => {
    const user = userEvent.setup();
    const { calls, sockets } = await setup(undefined, { "attachments.upload_start": () => NEVER_ANSWERED });
    const section = await screen.findByRole("region", { name: "Task attachments" });
    choose("Attach media", image);
    expect(await within(section).findByText("sample.jpg · 0%")).toBeInTheDocument();
    await user.click(within(section).getByText("Cancel"));
    const socket = sockets[0]!;
    const frame = socket.sent.find((frame) => frame.method === "attachments.upload_start")!;
    socket.replyOk(frame.id, { upload_id: "u", chunk_size: 1 });
    expect(await within(section).findByText("Upload cancelled.")).toBeInTheDocument();
    expect(calls).toContainEqual({ method: "attachments.upload_abort", params: { upload_id: "u" } });
    expect(calls.some((call) => call.method === "attachments.upload_chunk")).toBe(false);
  });

  it.each(["/tasks/task", "/comments"])("posts before uploading queued comment files on %s", async (entry) => {
    const user = userEvent.setup();
    const { calls } = await setup(entry);
    await screen.findByRole("button", { name: "Attach to comment" });
    const dock = entry === "/tasks/task";
    const input = screen.getByLabelText(dock ? "Write a comment on this task" : "Add a comment");
    fireEvent.drop(input, { dataTransfer: { files: [image, video] } });
    expect(screen.getByText("sample.jpg · 3 B")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Remove demo.mov" }));
    expect(calls.some(({ method }) => method === "attachments.upload_start")).toBe(false);
    await user.type(input, "My reference");
    await user.click(screen.getByRole("button", { name: dock ? "Send the comment" : "Comment" }));
    if (dock) await user.click(screen.getByText("Details", { selector: "summary" }));
    const section = await screen.findByRole("region", { name: "Comments" });
    expect(await within(section).findByText("sample.jpg")).toBeInTheDocument();
    expect(within(section).getByText("My reference")).toBeInTheDocument();
    const sent = calls.filter(({ method }) => method === "tasks.comment" || method === "attachments.upload_start");
    expect(sent.map((call) => call.method)).toEqual(["tasks.comment", "attachments.upload_start"]);
    expect(sent[1]!.params).toMatchObject({ task_id, company_id, comment_id: "comment", file_name: image.name });
  });

  it("keeps a saved comment and reports failed media without resending it", async () => {
    const user = userEvent.setup();
    const { calls } = await setup("/comments", {
      "attachments.upload_finish": () => { throw new RpcFailure("invalid", "Bad image"); },
    });
    await screen.findByRole("button", { name: "Attach to comment" });
    choose("Attach to comment", image);
    await user.type(screen.getByLabelText("Add a comment"), "Keep me");
    await user.click(screen.getByRole("button", { name: "Comment" }));
    expect(await screen.findByText(/Comment saved/)).toBeInTheDocument();
    expect(screen.getByText(/Bad image/)).toBeInTheDocument();
    expect(screen.getByText("Keep me")).toBeInTheDocument();
    expect(screen.getByLabelText("Add a comment")).toHaveValue("");
    expect(calls.filter(({ method }) => method === "tasks.comment")).toHaveLength(1);
  });

  it("finishes each queued file before announcing creation", async () => {
    const user = userEvent.setup();
    const { calls, onCreated } = await setup("/create");
    choose("Attach photos or videos", image, invalid, video);
    expect(screen.getByText(/SVG files/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Create task" }));
    await waitFor(() => expect(onCreated).toHaveBeenCalledWith(task));
    expect(calls.map(({ method }) => method).filter((name) => name === "tasks.create" || name.startsWith("attachments.upload"))).toEqual([
      "tasks.create", ...Array(2).fill(["attachments.upload_start", "attachments.upload_chunk",
        "attachments.upload_chunk", "attachments.upload_finish"]).flat(),
    ]);
  });

  it("offers a single exit after a saved task's media fails", async () => {
    const user = userEvent.setup();
    const { onCreated, calls } = await setup("/create", {
      "attachments.upload_start": () => { throw new RpcFailure("internal", "Out of space"); },
    });
    choose("Attach photos or videos", image);
    await user.click(screen.getByRole("button", { name: "Create task" }));
    await screen.findByText(/Task #19 was created/);
    expect(screen.getByText(/Out of space/)).toBeInTheDocument();
    expect(onCreated).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Create task" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Done" }));
    expect(onCreated).toHaveBeenCalledWith(task);
    expect(calls.filter(({ method }) => method === "tasks.create")).toHaveLength(1);
  });

  it.each(["/tasks/task", "/create", "/comments"])("hides pickers on level 51 at %s", async (entry) => {
    await setup(entry, {}, 51);
    await screen.findByLabelText(entry === "/create" ? "Title" : entry === "/comments" ? "Add a comment" : "Write a comment on this task");
    expect(document.querySelector('input[type="file"]')).toBeNull();
  });
});
