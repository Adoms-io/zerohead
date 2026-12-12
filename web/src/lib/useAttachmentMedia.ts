import { useCallback, useEffect, useRef, useState } from "react";
import { useApi } from "../api/provider";
import type { Attachment, CompanyId, StandaloneChatId } from "../api/types";

export type AttachmentScope =
  | { companyId: CompanyId }
  | { chatId: StandaloneChatId };

const CHUNK_BYTES = 512 * 1024;
/** Cap automatic/relay video downloads over Connect to protect mobile memory & bandwidth. */
export const MAX_REMOTE_VIDEO_BYTES = 25 * 1024 * 1024;
const MAX_CACHE_ENTRIES = 40;
const MAX_CACHE_BYTES = 64 * 1024 * 1024;

interface CacheEntry {
  url: string;
  bytes: number;
}

const blobCache = new Map<string, CacheEntry>();
let blobCacheBytes = 0;

function cacheKey(scope: AttachmentScope, attachmentId: string): string {
  return "companyId" in scope
    ? `c:${scope.companyId}:${attachmentId}`
    : `s:${scope.chatId}:${attachmentId}`;
}

function getCachedBlobUrl(key: string): string | null {
  const entry = blobCache.get(key);
  if (!entry) return null;
  // Refresh LRU order.
  blobCache.delete(key);
  blobCache.set(key, entry);
  return entry.url;
}

function putCachedBlobUrl(key: string, url: string, bytes: number): void {
  const existing = blobCache.get(key);
  if (existing) {
    blobCacheBytes = Math.max(0, blobCacheBytes - existing.bytes);
    if (existing.url !== url) {
      URL.revokeObjectURL(existing.url);
    }
    blobCache.delete(key);
  }
  blobCache.set(key, { url, bytes });
  blobCacheBytes += bytes;

  while (blobCache.size > MAX_CACHE_ENTRIES || blobCacheBytes > MAX_CACHE_BYTES) {
    const oldestKey = blobCache.keys().next().value;
    if (oldestKey === undefined || oldestKey === key) break;
    const evicted = blobCache.get(oldestKey);
    if (evicted) {
      URL.revokeObjectURL(evicted.url);
      blobCacheBytes = Math.max(0, blobCacheBytes - evicted.bytes);
    }
    blobCache.delete(oldestKey);
  }
}

/** Revokes every cached `blob:` URL (called on computer switch, sign-out, and test teardown). */
export function clearAttachmentMediaCache(): void {
  for (const entry of blobCache.values()) {
    URL.revokeObjectURL(entry.url);
  }
  blobCache.clear();
  blobCacheBytes = 0;
  localSessionToken = null;
  localSessionExpiresAt = 0;
  localSessionPromise = null;
}

let localSessionToken: string | null = null;
let localSessionExpiresAt = 0;
let localSessionPromise: Promise<boolean> | null = null;

/**
 * Ensures the `HttpOnly` `zh_media` session cookie is active for local `/api/attachments/*`
 * requests without ever exposing the long-lived device token in query strings.
 */
export async function ensureLocalMediaSession(
  token: string | null,
  forceRefresh = false,
): Promise<boolean> {
  if (!token) return false;
  const now = Date.now();
  if (
    !forceRefresh &&
    localSessionToken === token &&
    localSessionExpiresAt - now > 60_000
  ) {
    return true;
  }
  if (!forceRefresh && localSessionPromise && localSessionToken === token) {
    return localSessionPromise;
  }
  localSessionToken = token;
  const promise = fetch("/api/attachments/session", {
    method: "POST",
    credentials: "same-origin",
    headers: {
      Authorization: `Bearer ${token}`,
    },
  })
    .then((res) => {
      if (res.ok) {
        localSessionExpiresAt = Date.now() + 900_000;
        return true;
      }
      return false;
    })
    .catch(() => false)
    .finally(() => {
      if (localSessionPromise === promise) {
        localSessionPromise = null;
      }
    });
  localSessionPromise = promise;
  return promise;
}

export function localAttachmentUrl(
  scope: AttachmentScope,
  attachmentId: string,
  download = false,
): string {
  const base =
    "companyId" in scope
      ? `/api/attachments/company/${encodeURIComponent(scope.companyId)}/${encodeURIComponent(attachmentId)}`
      : `/api/attachments/chat/${encodeURIComponent(scope.chatId)}/${encodeURIComponent(attachmentId)}`;
  return download ? `${base}?download=1` : base;
}

function decodeBase64ToBytes(b64: string): Uint8Array<ArrayBuffer> {
  const binary = atob(b64);
  const bytes = new Uint8Array(new ArrayBuffer(binary.length));
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

/** Validates that a URL is strictly `http:` or `https:` before rendering as an external link. */
export function safeExternalUrl(raw: string | null | undefined): string | null {
  if (!raw) return null;
  try {
    const parsed = new URL(raw);
    if (parsed.protocol === "http:" || parsed.protocol === "https:") {
      return parsed.toString();
    }
    return null;
  } catch {
    return null;
  }
}

export function extractHostname(raw: string): string {
  try {
    return new URL(raw).hostname;
  } catch {
    return raw;
  }
}

export function formatAttachmentBytes(bytes: number | bigint | null | undefined): string {
  if (bytes == null) return "";
  const n = typeof bytes === "bigint" ? Number(bytes) : bytes;
  if (!Number.isFinite(n) || n <= 0) return "";
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${Math.round(n / 1024)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

export interface AttachmentMediaState {
  url: string | null;
  downloadUrl: string | null;
  loading: boolean;
  loadedBytes: number;
  totalBytes: number;
  error: string | null;
  tooLargeForRelay: boolean;
  isRemoteDelivery: boolean;
  load: () => void;
  cancel: () => void;
  retry: () => void;
}

export function useAttachmentMedia(
  attachment: Attachment,
  scope: AttachmentScope,
  options: { enabled?: boolean; autoLoad?: boolean } = {},
): AttachmentMediaState {
  const { enabled = true, autoLoad = true } = options;
  const { client, hosted, isRemote, token } = useApi();
  const isRemoteDelivery = hosted || isRemote;
  const key = cacheKey(scope, attachment.id);
  const totalBytesNum = Number(attachment.bytes ?? 0);
  const tooLargeForRelay =
    isRemoteDelivery &&
    attachment.kind === "video" &&
    totalBytesNum > MAX_REMOTE_VIDEO_BYTES;

  const [url, setUrl] = useState<string | null>(() => {
    if (attachment.kind === "link") return null;
    if (isRemoteDelivery) return getCachedBlobUrl(key);
    return null;
  });
  const [loading, setLoading] = useState(false);
  const [loadedBytes, setLoadedBytes] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [refreshTick, setRefreshTick] = useState(0);

  const abortRef = useRef<AbortController | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      abortRef.current?.abort();
    };
  }, []);

  const cancel = useCallback(() => {
    abortRef.current?.abort();
    abortRef.current = null;
    if (mountedRef.current) {
      setLoading(false);
    }
  }, []);

  const startLoad = useCallback(
    async (forceRefresh = false) => {
      if (attachment.kind === "link" || tooLargeForRelay) return;
      abortRef.current?.abort();
      const controller = new AbortController();
      abortRef.current = controller;

      if (!isRemoteDelivery) {
        setLoading(true);
        setError(null);
        const ok = await ensureLocalMediaSession(token, forceRefresh);
        if (!mountedRef.current || controller.signal.aborted) return;
        if (!ok) {
          setError("Could not start media session");
          setLoading(false);
          return;
        }
        const directUrl = localAttachmentUrl(scope, attachment.id, false);
        setUrl(forceRefresh ? `${directUrl}?r=${Date.now()}` : directUrl);
        setLoading(false);
        return;
      }

      if (!forceRefresh) {
        const cached = getCachedBlobUrl(key);
        if (cached) {
          setUrl(cached);
          setError(null);
          setLoading(false);
          return;
        }
      }

      setLoading(true);
      setError(null);
      setLoadedBytes(0);

      try {
        const chunks: Uint8Array<ArrayBuffer>[] = [];
        let offset = 0;
        let mimeType = attachment.mime_type ?? "application/octet-stream";
        let total = totalBytesNum;

        while (true) {
          if (controller.signal.aborted) return;
          const res = await client.rpc("attachments.read", {
            ...("companyId" in scope
              ? { company_id: scope.companyId }
              : { chat_id: scope.chatId }),
            attachment_id: attachment.id,
            offset,
            limit: CHUNK_BYTES,
          });
          if (controller.signal.aborted || !mountedRef.current) return;
          mimeType = res.mime_type || mimeType;
          total = Number(res.total_bytes);
          if (res.data_base64) {
            chunks.push(decodeBase64ToBytes(res.data_base64));
          }
          offset += Number(res.bytes_read);
          setLoadedBytes(offset);
          if (res.done || Number(res.bytes_read) === 0) {
            break;
          }
        }

        if (controller.signal.aborted || !mountedRef.current) return;
        const blob = new Blob(chunks, { type: mimeType });
        const objectUrl = URL.createObjectURL(blob);
        putCachedBlobUrl(key, objectUrl, total || blob.size);
        setUrl(objectUrl);
        setLoading(false);
      } catch (err) {
        if (controller.signal.aborted || !mountedRef.current) return;
        setError(err instanceof Error ? err.message : "Could not load media");
        setLoading(false);
      }
    },
    [
      attachment.id,
      attachment.kind,
      attachment.mime_type,
      client,
      isRemoteDelivery,
      key,
      scope,
      token,
      tooLargeForRelay,
      totalBytesNum,
    ],
  );

  useEffect(() => {
    if (!enabled || !autoLoad || attachment.kind === "link" || tooLargeForRelay) {
      return;
    }
    if (isRemoteDelivery && getCachedBlobUrl(key)) {
      setUrl(getCachedBlobUrl(key));
      return;
    }
    void startLoad(refreshTick > 0);
  }, [enabled, autoLoad, attachment.kind, tooLargeForRelay, isRemoteDelivery, key, startLoad, refreshTick]);

  const load = useCallback(() => {
    void startLoad(false);
  }, [startLoad]);

  const retry = useCallback(() => {
    setRefreshTick((t) => t + 1);
    void startLoad(true);
  }, [startLoad]);

  const downloadUrl =
    attachment.kind === "link"
      ? null
      : isRemoteDelivery
        ? url
        : localAttachmentUrl(scope, attachment.id, true);

  return {
    url,
    downloadUrl,
    loading,
    loadedBytes,
    totalBytes: totalBytesNum,
    error,
    tooLargeForRelay,
    isRemoteDelivery,
    load,
    cancel,
    retry,
  };
}
