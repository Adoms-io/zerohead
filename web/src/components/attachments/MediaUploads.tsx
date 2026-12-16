import { useQueryClient } from "@tanstack/react-query";
import { Paperclip, X } from "lucide-react";
import { useEffect, useRef, useState, type DragEvent } from "react";
import { applyTaskAttachmentCreated } from "../../api/events";
import { useApi } from "../../api/provider";
import { hasMediaLibrary } from "../../api/serverInfo";
import { abortAttachmentUpload, classifyUploadFile, MEDIA_ACCEPT, stageTaskAttachment, uploadTaskAttachment } from "../../lib/attachmentUpload";
import { formatErrorMessage } from "../../lib/errors";
import { formatAttachmentBytes } from "../../lib/useAttachmentMedia";
import "../../styles/media.css";

/** Matches the server's concurrent staged-upload cap (`MAX_CONCURRENT_UPLOADS = 16`). */
export const MAX_STAGED_FILES_PER_BATCH = 16;

interface Progress {
  file: File;
  percent: number;
}

/** Uploads task files immediately or stages files for an atomic task/comment submission. */
export function useMediaUploads(companyId?: string | null, taskId?: string) {
  const { client, connection, getSwitchGen } = useApi();
  const generation = getSwitchGen();
  const cache = useQueryClient();
  const enabled = Boolean(companyId) && hasMediaLibrary(connection.server);
  const [files, setFiles] = useState<File[]>([]);
  const [progress, setProgress] = useState<Progress | null>(null);
  const [errors, setErrors] = useState<string[]>([]);
  const active = useRef<AbortController | null>(null);

  useEffect(() => {
    setFiles([]);
    setProgress(null);
    setErrors([]);
    return () => {
      active.current?.abort();
      active.current = null;
    };
  }, [companyId, taskId, client]);

  async function upload(id: string, batch: File[]): Promise<boolean> {
    if (!batch.length) return true;
    if (!enabled || !companyId || active.current || generation !== getSwitchGen()) return false;
    const controller = new AbortController();
    active.current = controller;
    setFiles([]);
    const failures: string[] = [];
    for (const file of batch) {
      if (controller.signal.aborted) break;
      setProgress({ file, percent: 0 });
      try {
        const attachment = await uploadTaskAttachment({
          client, companyId, taskId: id, file, signal: controller.signal,
          onProgress: (sent, total) => {
            if (!controller.signal.aborted) setProgress({ file, percent: Math.floor(100 * sent / total) });
          },
        });
        if (generation === getSwitchGen()) applyTaskAttachmentCreated(cache, companyId, attachment);
      } catch (error) {
        if (!controller.signal.aborted) {
          failures.push(file.name + " — " + formatErrorMessage(error, "Upload failed."));
        }
      }
    }
    if (controller.signal.aborted) failures.push("Upload cancelled.");
    if (active.current === controller) {
      active.current = null;
      setProgress(null);
      setErrors((previous) => [...previous, ...failures]);
    }
    return failures.length === 0;
  }

  async function submitStaged<T>(submit: (ids?: string[]) => Promise<T>): Promise<T> {
    if (!files.length) return submit();
    if (!enabled || !companyId || active.current || generation !== getSwitchGen()) {
      throw new Error("Could not start the queued uploads.");
    }
    const controller = new AbortController();
    active.current = controller;
    const ids: string[] = [];
    try {
      for (const file of files) {
        setProgress({ file, percent: 0 });
        ids.push(await stageTaskAttachment({
          client, companyId, file, signal: controller.signal,
          onProgress: (sent, total) => {
            if (!controller.signal.aborted) setProgress({ file, percent: Math.floor(100 * sent / total) });
          },
        }));
      }
      if (controller.signal.aborted || generation !== getSwitchGen()) throw new Error("Upload cancelled.");
      setProgress(null);
      const result = await submit(ids);
      if (active.current === controller) setFiles([]);
      return result;
    } catch (error) {
      // Upload IDs are single-use. Roll back every staged file if the batch is cancelled or rejected.
      if (generation === getSwitchGen()) {
        await Promise.all(ids.map((id) => abortAttachmentUpload(client, id)));
      }
      if (controller.signal.aborted) throw new Error("Upload cancelled.");
      throw error;
    } finally {
      if (active.current === controller) {
        active.current = null;
        setProgress(null);
      }
    }
  }

  function add(selection: FileList, immediate = false) {
    const valid: File[] = [];
    const rejected: string[] = [];
    for (const file of Array.from(selection)) {
      const result = classifyUploadFile(file);
      if (result.ok) valid.push(file);
      else rejected.push(file.name + " — " + result.error);
    }
    if (immediate && taskId) {
      setErrors(rejected);
      void upload(taskId, valid);
      return;
    }
    const available = Math.max(0, MAX_STAGED_FILES_PER_BATCH - files.length);
    const accepted = valid.slice(0, available);
    const overflow = valid.length - accepted.length;
    if (overflow > 0) {
      rejected.push(
        `At most ${MAX_STAGED_FILES_PER_BATCH} files can be attached to one submission (${overflow} skipped).`,
      );
    }
    setErrors(rejected);
    if (accepted.length) setFiles((prev) => [...prev, ...accepted]);
  }

  function dropTarget(disabled: boolean, immediate = false) {
    if (!enabled) return {};
    return {
      onDragOver(event: DragEvent) {
        if (event.dataTransfer.types.includes("Files")) event.preventDefault();
      },
      onDrop(event: DragEvent) {
        if (!event.dataTransfer.files.length) return;
        event.preventDefault();
        event.stopPropagation();
        if (!disabled && !active.current) add(event.dataTransfer.files, immediate);
      },
    };
  }

  return {
    enabled, files, errors, progress, add, submitStaged, dropTarget,
    cancel: () => active.current?.abort(),
    remove: (index: number) => setFiles((prev) => prev.filter((_, i) => i !== index)),
  };
}

export function MediaUploads({
  queue, label, disabled = false, immediate = false,
}: {
  queue: ReturnType<typeof useMediaUploads>;
  label: string;
  disabled?: boolean;
  immediate?: boolean;
}) {
  const picker = useRef<HTMLInputElement>(null);
  const { enabled, files, errors, progress } = queue;
  if (!enabled) return null;
  return (
    <div className="media-uploads" {...queue.dropTarget(disabled, immediate)}>
      <input
        hidden type="file" multiple accept={MEDIA_ACCEPT} ref={picker}
        aria-label={label} disabled={disabled || !!progress}
        onChange={(event) => {
          if (event.target.files) queue.add(event.target.files, immediate);
          event.target.value = "";
        }}
      />
      {progress ? (
        <div className="media-chip">
          <span role="status">{progress.file.name} · {progress.percent}%</span>
          <button type="button" className="btn btn-plain" onClick={queue.cancel}>Cancel upload</button>
        </div>
      ) : (
        <button type="button" className="btn" disabled={disabled} onClick={() => picker.current?.click()}>
          <Paperclip className="icon" aria-hidden="true" />{label}
        </button>
      )}
      {files.map((file, index) => (
        <div className="media-chip" key={index}>
          <span>{file.name} · {formatAttachmentBytes(file.size)}</span>
          <button type="button" className="icon-btn" disabled={disabled}
            aria-label={`Remove ${file.name}`} onClick={() => queue.remove(index)}>
            <X className="icon" aria-hidden="true" />
          </button>
        </div>
      ))}
      {errors.map((error, index) => <p key={index} role="alert">{error}</p>)}
    </div>
  );
}
