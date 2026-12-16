import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAddTaskComment, useCreateTask, useTaskAttachments, useTaskComments } from "../api/hooks";
import type { Attachment, Task } from "../api/types";
import { TaskComments } from "../components/TaskComments";
import { TaskCreateSheet } from "../components/TaskCreateForm";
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
  const [open, setOpen] = useState(true);
  if (!open) return null;
  return <TaskCreateSheet title="New task" companyId={company_id} agents={[]} projects={[]} tasks={[]}
    defaultTitle={task.title} submitting={create.isPending} onCancel={() => setOpen(false)}
    onSubmit={(params) => create.mutateAsync(params)} onCreated={onCreated} />;
}

function Comments() {
  const post = useAddTaskComment();
  const comments = useTaskComments(company_id, task_id);
  const attachments = useTaskAttachments(company_id, task_id);
  return <TaskComments companyId={company_id} agentsById={new Map()}
    comments={comments.data ?? []} attachments={attachments.data} submitting={post.isPending}
    onAddComment={(body, staged_upload_ids) => post.mutateAsync({ company_id, task_id, body, staged_upload_ids })} />;
}

async function setup(entry = "/tasks/task", handlers: RpcHandlers = {}, serverApiLevel = 52) {
  const onCreated = vi.fn();
  const pending = new Map<string, Record<string, unknown>>();
  let files: Attachment[] = [];
  function finish(id: string, commentId?: string) {
    const upload = pending.get(id)!;
    pending.delete(id);
    const attachment = {
      id: upload.file_name, title: upload.file_name, kind: upload.kind,
      task_id, comment_id: commentId ?? upload.comment_id, created_at: 3, bytes: 3,
    } as Attachment;
    files = [...files, attachment];
    return { attachment };
  }
  const harness = await renderInShell({
    entry, serverApiLevel,
    routes: [
      { path: "tasks/:taskId", element: <TaskDetailPage /> },
      { path: "create", element: <Create onCreated={onCreated} /> },
      { path: "comments", element: <Comments /> },
    ],
    handlers: {
      "tasks.get": () => ({ task }),
      "tasks.create": ({ staged_upload_ids }) => {
        (staged_upload_ids as string[] | undefined)?.forEach((id) => finish(id));
        return { task };
      },
      "tasks.comments": () => ({ comments: [] }),
      "tasks.comment": ({ body, staged_upload_ids }) => {
        (staged_upload_ids as string[] | undefined)?.forEach((id) => finish(id, "comment"));
        return { comment: { id: "comment", task_id, body, author: "user", created_at: 2 } };
      },
      "attachments.list": () => ({ attachments: files }),
      "attachments.upload_start": (params) => {
        const id = String(params.file_name);
        pending.set(id, params);
        return { upload_id: id, chunk_size: 2 };
      },
      "attachments.upload_chunk": ({ offset }) => ({ received_bytes: offset === 0 ? 2 : 3 }),
      "attachments.upload_finish": ({ upload_id }) => finish(String(upload_id)),
      "attachments.upload_abort": ({ upload_id }) => ({ aborted: pending.delete(String(upload_id)) }),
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
      },
    });
    await open();
    choose("Attach photos or videos", image);
    await user.click(screen.getByRole("button", { name: "Create task" }));
    await waitFor(() => expect(onCreated).toHaveBeenCalledWith(task));
    expect(calls).toContainEqual({
      method: "attachments.upload_chunk", params: { upload_id: "up", offset: 0, data_base64: "YWJj" },
    });
    expect(calls.filter(({ method }) => method === "tasks.create" || method.startsWith("attachments.upload"))
      .map(({ method }) => method)).toEqual(["attachments.upload_start", "attachments.upload_chunk", "tasks.create"]);
    expect(calls.find(({ method }) => method === "tasks.create")?.params)
      .toMatchObject({ staged_upload_ids: ["up"] });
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
    await user.click(within(section).getByText("Cancel upload"));
    const socket = sockets[0]!;
    const frame = socket.sent.find((frame) => frame.method === "attachments.upload_start")!;
    socket.replyOk(frame.id, { upload_id: "u", chunk_size: 1 });
    expect(await within(section).findByText("Upload cancelled.")).toBeInTheDocument();
    expect(calls).toContainEqual({ method: "attachments.upload_abort", params: { upload_id: "u" } });
    expect(calls.some((call) => call.method === "attachments.upload_chunk")).toBe(false);
  });

  it.each(["/tasks/task", "/comments"])("stages queued comment files before posting on %s", async (entry) => {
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
    expect(sent.map((call) => call.method)).toEqual(["attachments.upload_start", "tasks.comment"]);
    expect(sent[0]!.params).toEqual({ company_id, file_name: image.name, total_bytes: 3, kind: "image" });
    expect(sent[1]!.params).toEqual({ company_id, task_id, body: "My reference", staged_upload_ids: [image.name] });
  });

  it("preserves the comment draft and skips posting if a chunk fails", async () => {
    const user = userEvent.setup();
    const { calls } = await setup("/comments", {
      "attachments.upload_chunk": () => { throw new RpcFailure("invalid", "Bad image"); },
    });
    await screen.findByRole("button", { name: "Attach to comment" });
    choose("Attach to comment", image);
    await user.type(screen.getByLabelText("Add a comment"), "Keep me");
    await user.click(screen.getByRole("button", { name: "Comment" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Bad image");
    expect(screen.getByLabelText("Add a comment")).toHaveValue("Keep me");
    expect(calls.some(({ method }) => method === "tasks.comment")).toBe(false);
    expect(calls).toContainEqual({ method: "attachments.upload_abort", params: { upload_id: image.name } });
  });

  it("passes the whole staged batch to task creation", async () => {
    const user = userEvent.setup();
    const { calls, onCreated } = await setup("/create");
    choose("Attach photos or videos", image, invalid, video);
    expect(screen.getByText(/SVG files/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Create task" }));
    await waitFor(() => expect(onCreated).toHaveBeenCalledWith(task));
    const uploadCalls = calls.filter(({ method }) => method === "tasks.create" || method.startsWith("attachments.upload"));
    expect(uploadCalls.map(({ method }) => method)).toEqual([
      ...Array(2).fill(["attachments.upload_start", "attachments.upload_chunk", "attachments.upload_chunk"]).flat(),
      "tasks.create",
    ]);
    expect(uploadCalls.at(-1)?.params).toMatchObject({ staged_upload_ids: [image.name, video.name] });
  });

  it("aborts the earlier staged files after a later upload fails", async () => {
    const user = userEvent.setup();
    const { onCreated, calls } = await setup("/create", {
      "attachments.upload_start": ({ file_name }) => {
        if (file_name === video.name) throw new RpcFailure("internal", "Out of space");
        return { upload_id: "first", chunk_size: 2 };
      },
    });
    choose("Attach photos or videos", image, video);
    await user.click(screen.getByRole("button", { name: "Create task" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Out of space");
    expect(onCreated).not.toHaveBeenCalled();
    expect(calls).toContainEqual({ method: "attachments.upload_abort", params: { upload_id: "first" } });
    expect(calls.some(({ method }) => method === "tasks.create")).toBe(false);
    expect(screen.getByRole("button", { name: "Create task" })).toBeEnabled();
  });

  it("keeps the sheet open while staging and lets the owner explicitly cancel", async () => {
    const user = userEvent.setup();
    const { calls, sockets } = await setup("/create", { "attachments.upload_start": () => NEVER_ANSWERED });
    choose("Attach photos or videos", image);
    await user.click(screen.getByRole("button", { name: "Create task" }));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByRole("button", { name: "Close" })).toBeDisabled();
    await user.keyboard("{Escape}");
    fireEvent.pointerDown(dialog.previousElementSibling!, { button: 0 });
    expect(dialog).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Cancel upload" }));
    const socket = sockets[0]!;
    const frame = socket.sent.find((frame) => frame.method === "attachments.upload_start")!;
    await act(async () => socket.replyOk(frame.id, { upload_id: "u", chunk_size: 2 }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Upload cancelled.");
    expect(calls).toContainEqual({ method: "attachments.upload_abort", params: { upload_id: "u" } });
    expect(calls.some(({ method }) => method === "tasks.create")).toBe(false);
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("keeps the sheet open while the task creation RPC is pending", async () => {
    const user = userEvent.setup();
    const { calls } = await setup("/create", { "tasks.create": () => NEVER_ANSWERED });
    await user.click(screen.getByRole("button", { name: "Create task" }));
    await waitFor(() => expect(calls.some(({ method }) => method === "tasks.create")).toBe(true));
    await user.keyboard("{Escape}");
    expect(within(screen.getByRole("dialog")).getByRole("button", { name: "Close" })).toBeDisabled();
  });

  it.each(["/tasks/task", "/create", "/comments"])("hides pickers on level 51 at %s", async (entry) => {
    await setup(entry, {}, 51);
    await screen.findByLabelText(entry === "/create" ? "Title" : entry === "/comments" ? "Add a comment" : "Write a comment on this task");
    expect(document.querySelector('input[type="file"]')).toBeNull();
  });
});
