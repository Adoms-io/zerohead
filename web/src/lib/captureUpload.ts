import type { CaptureAudioFinishResult, CompanyId } from "../api/types";
import type { ZeroheadClient } from "../api/ws";
import { base64, MAX_ATTACHMENT_CHUNK_BYTES } from "./attachmentUpload";

export const MAX_CAPTURE_BYTES = 10 * 1024 * 1024;

interface CaptureUpload {
  client: Pick<ZeroheadClient, "rpc">;
  companyId: CompanyId;
  audio: Blob;
  duration: number;
  signal?: AbortSignal;
  onProgress?: (sent: number, total: number) => void;
}

export async function uploadCaptureAudio({
  client, companyId, audio, duration, signal, onProgress,
}: CaptureUpload): Promise<CaptureAudioFinishResult> {
  signal?.throwIfAborted();
  if (!audio.size) throw new Error("The recording was empty. Try recording again.");
  if (audio.size > MAX_CAPTURE_BYTES) throw new Error("Recordings must be 10 MiB or smaller.");
  const { upload_id, chunk_size } = await client.rpc("capture.audio_start", {
    company_id: companyId, total_bytes: audio.size, duration_s: duration, mime_type: audio.type,
  });

  // Cancel immediately, even while waiting for a chunk or transcription response.
  let aborted = false;
  function abort() {
    if (aborted) return;
    aborted = true;
    void client.rpc("capture.audio_abort", { upload_id }).catch(() => {});
  }
  signal?.addEventListener("abort", abort);
  try {
    const size = Math.min(chunk_size, MAX_ATTACHMENT_CHUNK_BYTES);
    if (!Number.isSafeInteger(size) || size <= 0) throw new Error("Invalid upload chunk size.");
    for (let offset = 0; offset < audio.size; offset += size) {
      signal?.throwIfAborted();
      const end = Math.min(offset + size, audio.size);
      const data_base64 = await base64(audio.slice(offset, end));
      signal?.throwIfAborted();
      const { received_bytes } = await client.rpc("capture.audio_chunk", { upload_id, offset, data_base64 });
      signal?.throwIfAborted();
      if (received_bytes !== end) throw new Error("Incomplete audio upload. Try recording again.");
      onProgress?.(end, audio.size);
    }
    signal?.throwIfAborted();
    const result = await client.rpc("capture.audio_finish", { company_id: companyId, upload_id });
    signal?.throwIfAborted();
    return result;
  } catch (error) {
    abort();
    throw error;
  } finally {
    signal?.removeEventListener("abort", abort);
  }
}
