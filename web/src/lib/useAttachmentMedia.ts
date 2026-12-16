import { useCallback, useEffect, useRef, useState } from "react";
import type React from "react";
import { MAX_ATTACHMENT_CHUNK_BYTES, MAX_VIDEO_ATTACHMENT_BYTES } from "./attachmentUpload";
import { useApi } from "../api/provider";
import type { Attachment, CompanyId, StandaloneChatId } from "../api/types";

export type AttachmentScope =
  | { companyId: CompanyId }
  | { chatId: StandaloneChatId };

/** Cap automatic/relay video downloads over Connect to protect mobile memory & bandwidth. */
export const MAX_REMOTE_VIDEO_BYTES = 25 * 1024 * 1024;
const MAX_CACHE_ENTRIES = 40;
const MAX_CACHE_BYTES = 64 * 1024 * 1024;

interface CacheEntry {
  url: string;
  bytes: number;
  refs: number;
  evicted: boolean;
}

const blobCache = new Map<string, CacheEntry>();
const retiredEntries = new Set<CacheEntry>();
let blobCacheBytes = 0;

function cacheKeyFromPrimitives(
  companyId: CompanyId | null,
  chatId: StandaloneChatId | null,
  attachmentId: string,
): string {
  return companyId !== null ? `c:${companyId}:${attachmentId}` : `s:${chatId ?? ""}:${attachmentId}`;
}

function getCachedEntry(key: string): CacheEntry | null {
  const entry = blobCache.get(key);
  if (!entry) return null;
  // Refresh LRU order.
  blobCache.delete(key);
  blobCache.set(key, entry);
  return entry;
}

function acquireEntry(entry: CacheEntry): void {
  entry.refs += 1;
}

function releaseEntry(entry: CacheEntry | null): void {
  if (!entry) return;
  entry.refs = Math.max(0, entry.refs - 1);
  if (entry.refs === 0 && entry.evicted) {
    URL.revokeObjectURL(entry.url);
    retiredEntries.delete(entry);
  } else if (entry.refs === 0) {
    trimBlobCache();
  }
}

function retireEntry(entry: CacheEntry): void {
  entry.evicted = true;
  if (entry.refs <= 0) {
    URL.revokeObjectURL(entry.url);
    retiredEntries.delete(entry);
  } else {
    retiredEntries.add(entry);
  }
}

function putCachedBlobUrl(key: string, url: string, bytes: number): CacheEntry {
  const existing = blobCache.get(key);
  if (existing) {
    blobCacheBytes = Math.max(0, blobCacheBytes - existing.bytes);
    blobCache.delete(key);
    if (existing.url !== url) {
      retireEntry(existing);
    }
  }
  const entry: CacheEntry = { url, bytes, refs: 0, evicted: false };
  blobCache.set(key, entry);
  blobCacheBytes += bytes;

  trimBlobCache(key);
  return entry;
}

function trimBlobCache(protectedKey?: string): void {
  // Evict oldest unreferenced entries first; never revoke an actively referenced entry.
  while (blobCache.size > MAX_CACHE_ENTRIES || blobCacheBytes > MAX_CACHE_BYTES) {
    let victimKey: string | undefined;
    for (const [candidateKey, candidate] of blobCache.entries()) {
      if (candidateKey === protectedKey) continue;
      if (candidate.refs === 0) {
        victimKey = candidateKey;
        break;
      }
    }
    if (victimKey === undefined) break;
    const evicted = blobCache.get(victimKey);
    if (evicted) {
      blobCacheBytes = Math.max(0, blobCacheBytes - evicted.bytes);
      retireEntry(evicted);
    }
    blobCache.delete(victimKey);
  }
}

/** Revokes every cached `blob:` URL (called on computer switch, sign-out, and test teardown). */
export function clearAttachmentMediaCache(): void {
  for (const entry of blobCache.values()) {
    entry.evicted = true;
    entry.refs = 0;
    URL.revokeObjectURL(entry.url);
  }
  blobCache.clear();
  for (const entry of retiredEntries) {
    entry.refs = 0;
    URL.revokeObjectURL(entry.url);
  }
  retiredEntries.clear();
  blobCacheBytes = 0;
  localSessionToken = null;
  localSessionExpiresAt = 0;
  localSessionPromise = null;
}

let localSessionToken: string | null = null;
let localSessionExpiresAt = 0;
let localSessionPromise: Promise<boolean> | null = null;

function isLocalSessionFresh(token: string | null): boolean {
  if (!token) return false;
  return localSessionToken === token && localSessionExpiresAt - Date.now() > 60_000;
}

/**
 * Ensures the `HttpOnly` `zh_media` session cookie is active for local `/api/attachments/*`
 * requests without ever exposing the long-lived device token in query strings.
 */
export async function ensureLocalMediaSession(
  token: string | null,
  forceRefresh = false,
): Promise<boolean> {
  if (!token) return false;
  if (!forceRefresh && isLocalSessionFresh(token)) {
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

function localAttachmentUrlFromPrimitives(
  companyId: CompanyId | null,
  chatId: StandaloneChatId | null,
  attachmentId: string,
  download = false,
): string {
  const base =
    companyId !== null
      ? `/api/attachments/company/${encodeURIComponent(companyId)}/${encodeURIComponent(attachmentId)}`
      : `/api/attachments/chat/${encodeURIComponent(chatId ?? "")}/${encodeURIComponent(attachmentId)}`;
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
  /**
   * Call from `<img onError>` / `<video onError>`. For local media, transparently refreshes the
   * `zh_media` session cookie once per attachment and returns `true` when retrying.
   */
  handleMediaError: () => boolean;
  /**
   * Call from local Download `<a onClick>` so an expired 15-minute `zh_media` cookie is refreshed
   * before navigating to `?download=1`.
   */
  onDownloadClick: (event: React.MouseEvent<HTMLAnchorElement>) => void;
}

export function useAttachmentMedia(
  attachment: Attachment,
  scope: AttachmentScope,
  options: { enabled?: boolean; autoLoad?: boolean; explicitVideoRequest?: boolean } = {},
): AttachmentMediaState {
  const { enabled = true, autoLoad = true } = options;
  const { client, hosted, isRemote, token } = useApi();
  const isRemoteDelivery = hosted || isRemote;
  // Destructure primitive scope IDs so parent re-renders with new scope object literals
  // never invalidate callbacks or abort in-flight downloads.
  const scopeCompanyId = "companyId" in scope ? scope.companyId : null;
  const scopeChatId = "chatId" in scope ? scope.chatId : null;
  const key = cacheKeyFromPrimitives(scopeCompanyId, scopeChatId, attachment.id);
  const totalBytesNum = Number(attachment.bytes ?? 0);
  // The library only fetches a remote video after an explicit preview or download.
  const videoLimit = options.explicitVideoRequest ? MAX_VIDEO_ATTACHMENT_BYTES : MAX_REMOTE_VIDEO_BYTES;
  const tooLargeForRelay =
    isRemoteDelivery &&
    attachment.kind === "video" &&
    totalBytesNum > videoLimit;

  const heldEntryRef = useRef<CacheEntry | null>(null);
  const swapHeldEntry = useCallback((next: CacheEntry | null) => {
    if (heldEntryRef.current === next) return;
    if (next) acquireEntry(next);
    releaseEntry(heldEntryRef.current);
    heldEntryRef.current = next;
  }, []);

  const [url, setUrl] = useState<string | null>(() => {
    if (attachment.kind === "link") return null;
    if (isRemoteDelivery && enabled) return getCachedEntry(key)?.url ?? null;
    return null;
  });
  const [loading, setLoading] = useState(false);
  const [loadedBytes, setLoadedBytes] = useState(0);
  const [error, setError] = useState<string | null>(null);

  const abortRef = useRef<AbortController | null>(null);
  const mountedRef = useRef(true);
  const retriedMediaErrorRef = useRef(false);
  const prevKeyRef = useRef(key);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      abortRef.current?.abort();
      swapHeldEntry(null);
    };
  }, [swapHeldEntry]);

  // Reset media state immediately when the attachment/scope key changes (e.g., lightbox navigation)
  // so a previous image URL is never displayed under the next image's title.
  useEffect(() => {
    if (prevKeyRef.current === key) return;
    prevKeyRef.current = key;
    abortRef.current?.abort();
    abortRef.current = null;
    retriedMediaErrorRef.current = false;
    setError(null);
    setLoadedBytes(0);
    setLoading(false);
    if (attachment.kind === "link") {
      swapHeldEntry(null);
      setUrl(null);
    } else if (isRemoteDelivery && enabled) {
      const cached = getCachedEntry(key);
      swapHeldEntry(cached);
      setUrl(cached?.url ?? null);
    } else {
      swapHeldEntry(null);
      setUrl(null);
    }
  }, [attachment.kind, enabled, isRemoteDelivery, key, swapHeldEntry]);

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
        const directUrl = localAttachmentUrlFromPrimitives(
          scopeCompanyId,
          scopeChatId,
          attachment.id,
          false,
        );
        setUrl(forceRefresh ? `${directUrl}?r=${Date.now()}` : directUrl);
        setLoading(false);
        return;
      }

      if (!forceRefresh) {
        const cached = getCachedEntry(key);
        if (cached) {
          swapHeldEntry(cached);
          setUrl(cached.url);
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
            ...(scopeCompanyId !== null
              ? { company_id: scopeCompanyId }
              : { chat_id: scopeChatId! }),
            attachment_id: attachment.id,
            offset,
            limit: MAX_ATTACHMENT_CHUNK_BYTES,
          });
          if (controller.signal.aborted || !mountedRef.current) return;
          mimeType = res.mime_type || mimeType;
          total = Number(res.total_bytes);
          const chunkLen = Number(res.bytes_read);
          if (
            attachment.kind === "video" &&
            (total > videoLimit || offset + chunkLen > videoLimit)
          ) {
            throw new Error(`Video exceeds the ${videoLimit / 1024 / 1024} MB remote preview limit`);
          }
          if (res.data_base64) {
            chunks.push(decodeBase64ToBytes(res.data_base64));
          }
          offset += chunkLen;
          setLoadedBytes(offset);
          if (res.done || chunkLen === 0) {
            break;
          }
        }

        if (controller.signal.aborted || !mountedRef.current) return;
        const blob = new Blob(chunks, { type: mimeType });
        const objectUrl = URL.createObjectURL(blob);
        const entry = putCachedBlobUrl(key, objectUrl, total || blob.size);
        swapHeldEntry(entry);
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
      scopeChatId,
      scopeCompanyId,
      swapHeldEntry,
      token,
      tooLargeForRelay,
      totalBytesNum,
      videoLimit,
    ],
  );

  useEffect(() => {
    if (!enabled && isRemoteDelivery) {
      cancel();
      swapHeldEntry(null);
      setUrl(null);
      setError(null);
      return;
    }
    if (!enabled || !autoLoad || attachment.kind === "link" || tooLargeForRelay) {
      return;
    }
    if (isRemoteDelivery) {
      const cached = getCachedEntry(key);
      if (cached) {
        swapHeldEntry(cached);
        setUrl(cached.url);
        setError(null);
        return;
      }
    }
    void startLoad(false);
  }, [
    enabled,
    autoLoad,
    cancel,
    attachment.kind,
    tooLargeForRelay,
    isRemoteDelivery,
    key,
    startLoad,
    swapHeldEntry,
  ]);

  const load = useCallback(() => {
    void startLoad(false);
  }, [startLoad]);

  const retry = useCallback(() => {
    retriedMediaErrorRef.current = false;
    void startLoad(true);
  }, [startLoad]);

  const handleMediaError = useCallback((): boolean => {
    if (!isRemoteDelivery && !retriedMediaErrorRef.current) {
      retriedMediaErrorRef.current = true;
      void startLoad(true);
      return true;
    }
    return false;
  }, [isRemoteDelivery, startLoad]);

  const downloadUrl =
    attachment.kind === "link"
      ? null
      : isRemoteDelivery
        ? url
        : localAttachmentUrlFromPrimitives(scopeCompanyId, scopeChatId, attachment.id, true);

  const onDownloadClick = useCallback(
    (event: React.MouseEvent<HTMLAnchorElement>) => {
      if (isRemoteDelivery || !downloadUrl || isLocalSessionFresh(token)) {
        return;
      }
      event.preventDefault();
      const targetUrl = downloadUrl;
      const fileName = attachment.title || "attachment";
      void ensureLocalMediaSession(token, true).then((ok) => {
        if (!ok) return;
        const a = document.createElement("a");
        a.href = targetUrl;
        a.download = fileName;
        a.style.display = "none";
        document.body.appendChild(a);
        a.click();
        document.body.removeChild(a);
      });
    },
    [attachment.title, downloadUrl, isRemoteDelivery, token],
  );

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
    handleMediaError,
    onDownloadClick,
  };
}
