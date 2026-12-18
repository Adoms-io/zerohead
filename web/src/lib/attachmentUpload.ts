import type { Attachment, CommentId, CompanyId, TaskId } from "../api/types";
import type { ZeroheadClient } from "../api/ws";

export const MAX_IMAGE_ATTACHMENT_BYTES = 10 * 1024 * 1024;
export const MAX_VIDEO_ATTACHMENT_BYTES = 50 * 1024 * 1024;
export const MAX_ATTACHMENT_CHUNK_BYTES = 512 * 1024;

const images = ["image/png", "image/jpeg", "image/webp", "image/gif"];
const videos = ["video/mp4", "video/webm", "video/quicktime"];
export const MEDIA_ACCEPT = [...images, ...videos].join(",");

type Classification = { ok: true; kind: "image" | "video" } | { ok: false; error: string };

export function classifyUploadFile(file: File): Classification {
  const mime = file.type.toLowerCase().split(";")[0]!.trim();
  if (mime === "image/svg+xml" || /\.svgz?$/i.test(file.name)) {
    return { ok: false, error: "SVG files are not allowed; convert to PNG or WebP first." };
  }
  if (!file.size) return { ok: false, error: "This file is empty." };
  const fallback = !mime || mime === "application/octet-stream";
  if (images.includes(mime) || (fallback && /\.(png|jpe?g|webp|gif)$/i.test(file.name))) {
    return file.size <= MAX_IMAGE_ATTACHMENT_BYTES
      ? { ok: true, kind: "image" }
      : { ok: false, error: "Images must be 10 MiB or smaller." };
  }
  if (videos.includes(mime) || (fallback && /\.(mp4|webm|mov)$/i.test(file.name))) {
    return file.size <= MAX_VIDEO_ATTACHMENT_BYTES
      ? { ok: true, kind: "video" }
      : { ok: false, error: "Videos must be 50 MiB or smaller." };
  }
  return { ok: false, error: "Choose a PNG, JPEG, WebP, GIF, MP4, WebM or MOV file." };
}

// FileReader also works in browsers and test environments without Blob.arrayBuffer().
export function readBlob(slice: Blob): Promise<ArrayBuffer> {
  return new Promise<ArrayBuffer>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result as ArrayBuffer);
    reader.onerror = () => reject(reader.error);
    reader.readAsArrayBuffer(slice);
  });
}

export async function base64(slice: Blob): Promise<string> {
  const bytes = new Uint8Array(await readBlob(slice));
  let binary = "";
  for (let i = 0; i < bytes.length; i += 8192) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
  }
  return btoa(binary);
}

interface UploadOptions {
  client: Pick<ZeroheadClient, "rpc">;
  companyId: CompanyId;
  taskId?: TaskId;
  commentId?: CommentId;
  file: File;
  title?: string;
  caption?: string;
  onProgress?: (sent: number, total: number) => void;
  signal?: AbortSignal;
}

export async function stageTaskAttachment({
  client, companyId, taskId, commentId, file, title, caption, onProgress, signal,
}: UploadOptions): Promise<string> {
  signal?.throwIfAborted();
  const result = classifyUploadFile(file);
  if (!result.ok) throw new Error(result.error);
  const { upload_id, chunk_size } = await client.rpc("attachments.upload_start", {
    company_id: companyId, kind: result.kind,
    ...(taskId && { task_id: taskId }),
    file_name: file.name, total_bytes: file.size,
    ...(commentId && { comment_id: commentId }),
    ...(title && { title }),
    ...(caption && { caption }),
  });
  try {
    const size = Math.min(chunk_size, MAX_ATTACHMENT_CHUNK_BYTES);
    if (!Number.isSafeInteger(size) || size <= 0) throw new Error("Invalid upload chunk size.");
    for (let offset = 0; offset < file.size; offset += size) {
      signal?.throwIfAborted();
      const end = Math.min(offset + size, file.size);
      const data_base64 = await base64(file.slice(offset, end));
      signal?.throwIfAborted();
      const { received_bytes } = await client.rpc("attachments.upload_chunk", {
        upload_id, offset, data_base64,
      });
      if (received_bytes !== end) throw new Error("Incomplete upload chunk.");
      onProgress?.(end, file.size);
    }
    signal?.throwIfAborted();
    return upload_id;
  } catch (error) {
    await abortAttachmentUpload(client, upload_id);
    throw error;
  }
}

export async function abortAttachmentUpload(client: UploadOptions["client"], uploadId: string) {
  try {
    await client.rpc("attachments.upload_abort", { upload_id: uploadId });
  } catch {
    // Preserve the triggering error if the connection has gone away.
  }
}

export async function uploadTaskAttachment(options: UploadOptions & { taskId: TaskId }): Promise<Attachment> {
  const upload_id = await stageTaskAttachment(options);
  try {
    options.signal?.throwIfAborted();
    return (await options.client.rpc("attachments.upload_finish", { upload_id })).attachment;
  } catch (error) {
    await abortAttachmentUpload(options.client, upload_id);
    throw error;
  }
}
