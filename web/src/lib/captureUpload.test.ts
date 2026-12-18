import { describe, expect, it, vi } from "vitest";
import { MAX_CAPTURE_BYTES, uploadCaptureAudio } from "./captureUpload";

const base = { companyId: "co", audio: new Blob(["abc"], { type: "audio/webm" }), duration: 2 };
const start = { upload_id: "u", chunk_size: 2 };
const finished = { transcript: "Hello", people_matches: [] };

describe("audio uploads", () => {
  it.each([2, 512 * 1024])("honors both the server limit and the 512 KiB cap (%i)", async (size) => {
    const audio = new Blob([new Uint8Array(size), "x"], { type: "audio/wav" });
    const rpc = vi.fn().mockResolvedValueOnce({ ...start, chunk_size: size === 2 ? size : size * 2 })
      .mockResolvedValueOnce({ received_bytes: size }).mockResolvedValueOnce({ received_bytes: size + 1 })
      .mockResolvedValueOnce(finished);
    const onProgress = vi.fn();
    await expect(uploadCaptureAudio({ ...base, audio, client: { rpc }, onProgress })).resolves.toBe(finished);
    expect(rpc.mock.calls[0]).toEqual(["capture.audio_start", {
      company_id: "co", total_bytes: size + 1, mime_type: "audio/wav", duration_s: 2,
    }]);
    expect(rpc.mock.calls[1]).toEqual(["capture.audio_chunk", {
      upload_id: "u", offset: 0, data_base64: btoa("\0".repeat(size)),
    }]);
    expect(rpc.mock.calls[2]).toEqual(["capture.audio_chunk", {
      upload_id: "u", offset: size, data_base64: "eA==",
    }]);
    expect(rpc.mock.calls[3]).toEqual(["capture.audio_finish", { upload_id: "u", company_id: "co" }]);
    expect(onProgress.mock.calls).toEqual([[size, size + 1], [size + 1, size + 1]]);
  });

  it("finishes an exact multiple of the chunk size without sending an empty chunk", async () => {
    const rpc = vi.fn().mockResolvedValueOnce(start)
      .mockResolvedValueOnce({ received_bytes: 2 }).mockResolvedValueOnce({ received_bytes: 4 })
      .mockResolvedValueOnce(finished);
    await expect(uploadCaptureAudio({ ...base, client: { rpc }, audio: new Blob(["abcd"]) })).resolves.toBe(finished);
    expect(rpc.mock.calls.map(([method]) => method)).toEqual([
      "capture.audio_start", "capture.audio_chunk", "capture.audio_chunk", "capture.audio_finish",
    ]);
  });

  it("rejects empty audio before starting", async () => {
    const rpc = vi.fn();
    await expect(uploadCaptureAudio({ ...base, client: { rpc }, audio: new Blob() })).rejects.toThrow(/empty/);
    expect(rpc).not.toHaveBeenCalled();
  });

  it("rejects oversized audio before starting", async () => {
    const rpc = vi.fn();
    const audio = new Blob([new Uint8Array(MAX_CAPTURE_BYTES + 1)]);
    await expect(uploadCaptureAudio({ ...base, audio, client: { rpc } })).rejects.toThrow(/10 MiB/);
    expect(rpc).not.toHaveBeenCalled();
  });

  it("cancels before the next chunk, once", async () => {
    const controller = new AbortController();
    const rpc = vi.fn().mockResolvedValueOnce(start).mockResolvedValueOnce({ received_bytes: 2 })
      .mockResolvedValue({ aborted: true });
    await expect(uploadCaptureAudio({
      ...base, client: { rpc }, signal: controller.signal, onProgress: () => controller.abort(),
    })).rejects.toMatchObject({ name: "AbortError" });
    expect(rpc).toHaveBeenCalledTimes(3);
    expect(rpc).toHaveBeenLastCalledWith("capture.audio_abort", { upload_id: "u" });
  });

  it("preserves the original failure if cleanup also fails", async () => {
    const failure = new Error("lost chunk");
    const rpc = vi.fn().mockResolvedValueOnce(start).mockResolvedValueOnce({ received_bytes: 2 })
      .mockRejectedValueOnce(failure).mockRejectedValueOnce(new Error("offline"));
    await expect(uploadCaptureAudio({ ...base, client: { rpc } })).rejects.toBe(failure);
    expect(rpc).toHaveBeenLastCalledWith("capture.audio_abort", { upload_id: "u" });
  });

  it("aborts on invalid sizes and short acknowledgements", async () => {
    for (const chunk_size of [0, 2]) {
      const rpc = vi.fn().mockResolvedValueOnce({ ...start, chunk_size }).mockResolvedValue({ received_bytes: 1 });
      await expect(uploadCaptureAudio({ ...base, client: { rpc } })).rejects.toThrow(/chunk|incomplete/i);
      expect(rpc).toHaveBeenLastCalledWith("capture.audio_abort", { upload_id: "u" });
    }
  });
});
