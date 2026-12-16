import { describe, expect, it, vi } from "vitest";
import {
  classifyUploadFile, MAX_ATTACHMENT_CHUNK_BYTES, MAX_IMAGE_ATTACHMENT_BYTES,
  MAX_VIDEO_ATTACHMENT_BYTES, uploadTaskAttachment,
} from "./attachmentUpload";

describe("classifyUploadFile", () => {
  it.each([
    ["x.png", "image/png", "image"], ["x.jpg", "image/jpeg", "image"],
    ["x.JPEG", "", "image"], ["x.webp", "image/webp", "image"], ["x.gif", "image/gif", "image"],
    ["x.mp4", "video/mp4", "video"], ["x.webm", "video/webm", "video"],
    ["x.mov", "video/quicktime", "video"], ["x.MOV", "application/octet-stream", "video"],
  ])("recognizes %s", (name, type, kind) => {
    expect(classifyUploadFile(new File(["x"], name, { type }))).toEqual({ ok: true, kind });
  });

  it.each([["x.png", "image/svg+xml"], ["x.SVG", "image/png"]])("blocks SVG by name or MIME", (name, type) => {
    expect(classifyUploadFile(new File(["x"], name, { type }))).toEqual({
      ok: false, error: "SVG files are not allowed; convert to PNG or WebP first.",
    });
  });

  it.each([["x.jpg", MAX_IMAGE_ATTACHMENT_BYTES, "10 MiB"], ["x.mp4", MAX_VIDEO_ATTACHMENT_BYTES, "50 MiB"]] as const)(
    "includes the exact limit for %s", (name, size, limit) => {
      const file = new File(["x"], name);
      Object.defineProperty(file, "size", { value: size, configurable: true });
      expect(classifyUploadFile(file).ok).toBe(true);
      Object.defineProperty(file, "size", { value: size + 1 });
      expect(classifyUploadFile(file)).toEqual({ ok: false, error: expect.stringContaining(limit) });
    },
  );

  it("rejects empty and unsupported files", () => {
    expect(classifyUploadFile(new File([], "x.png"))).toMatchObject({ ok: false, error: expect.stringMatching(/empty/) });
    expect(classifyUploadFile(new File(["x"], "x.txt"))).toMatchObject({ ok: false });
  });
});

const base = { companyId: "co", taskId: "task", file: new File(["abc"], "x.jpg") };
const start = { upload_id: "u", chunk_size: 2 };

describe("uploadTaskAttachment", () => {
  it("caps large slices, encodes binary data and reports acknowledged offsets", async () => {
    const size = MAX_ATTACHMENT_CHUNK_BYTES;
    const bytes = Uint8Array.from({ length: size + 2 }, (_, i) => i % 256);
    const file = new File([bytes], "test.mp4");
    const attachment = { id: "a" };
    const rpc = vi.fn().mockResolvedValueOnce({ ...start, chunk_size: size * 2 })
      .mockResolvedValueOnce({ received_bytes: size }).mockResolvedValueOnce({ received_bytes: size + 2 })
      .mockResolvedValueOnce({ attachment });
    const progress = vi.fn();
    await expect(uploadTaskAttachment({
      ...base, client: { rpc }, file, commentId: "c", title: "Title", caption: "Caption", onProgress: progress,
    })).resolves.toBe(attachment);
    expect(rpc.mock.calls.map(([name]) => name)).toEqual([
      "attachments.upload_start", "attachments.upload_chunk", "attachments.upload_chunk", "attachments.upload_finish",
    ]);
    expect(rpc.mock.calls[0]![1]).toEqual({
      company_id: "co", task_id: "task", comment_id: "c", file_name: "test.mp4", kind: "video",
      total_bytes: size + 2, title: "Title", caption: "Caption",
    });
    const chunk = rpc.mock.calls[1]![1];
    expect(chunk).toMatchObject({ upload_id: "u", offset: 0 });
    expect(atob(chunk.data_base64)).toEqual(String.fromCharCode(...bytes.slice(0, 256)).repeat(size / 256));
    expect(rpc.mock.calls[2]![1]).toEqual({ upload_id: "u", offset: size, data_base64: "AAE=" });
    expect(progress.mock.calls).toEqual([[size, size + 2], [size + 2, size + 2]]);
  });

  it("honours smaller chunks and preserves the failure if cleanup also fails", async () => {
    const rpc = vi.fn().mockResolvedValueOnce(start).mockResolvedValueOnce({ received_bytes: 2 })
      .mockRejectedValueOnce(new Error("lost chunk")).mockRejectedValueOnce(new Error("offline"));
    await expect(uploadTaskAttachment({ ...base, client: { rpc } })).rejects.toThrow("lost chunk");
    expect(rpc.mock.calls[1]![1]).toEqual({ upload_id: "u", offset: 0, data_base64: "YWI=" });
    expect(rpc).toHaveBeenLastCalledWith("attachments.upload_abort", { upload_id: "u" });
  });

  it("cancels before sending the next slice or finishing", async () => {
    const controller = new AbortController();
    const rpc = vi.fn().mockResolvedValueOnce(start).mockResolvedValueOnce({ received_bytes: 2 });
    await expect(uploadTaskAttachment({
      ...base, client: { rpc }, signal: controller.signal, onProgress: () => controller.abort(),
    })).rejects.toMatchObject({ name: "AbortError" });
    expect(rpc).toHaveBeenCalledTimes(3);
    expect(rpc).toHaveBeenLastCalledWith("attachments.upload_abort", { upload_id: "u" });
    await expect(uploadTaskAttachment({ ...base, client: { rpc }, signal: controller.signal }))
      .rejects.toMatchObject({ name: "AbortError" });
    expect(rpc).toHaveBeenCalledTimes(3);
  });

  it("aborts invalid acknowledgements and failed finalization", async () => {
    const rpc = vi.fn().mockResolvedValueOnce(start).mockResolvedValueOnce({ received_bytes: 0 });
    await expect(uploadTaskAttachment({ ...base, client: { rpc } })).rejects.toThrow("Incomplete");
    expect(rpc).toHaveBeenLastCalledWith("attachments.upload_abort", { upload_id: "u" });
    rpc.mockResolvedValueOnce({ ...start, chunk_size: 3 }).mockResolvedValueOnce({ received_bytes: 3 })
      .mockRejectedValueOnce(new Error("Rejected"));
    await expect(uploadTaskAttachment({ ...base, client: { rpc } })).rejects.toThrow("Rejected");
    expect(rpc).toHaveBeenLastCalledWith("attachments.upload_abort", { upload_id: "u" });
  });
});
