import { useInfiniteQuery } from "@tanstack/react-query";
import { ExternalLink, Image, Play } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { queryKeys } from "../api/events";
import { useAgents } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasMediaLibrary } from "../api/serverInfo";
import type { AttachmentsListCompanyParams, MediaLibraryItem, MediaSourceKind } from "../api/types";
import { useMediaInView } from "../components/attachments/AttachmentGallery";
import { AttachmentLightbox } from "../components/attachments/AttachmentLightbox";
import { DeleteAttachment } from "../components/attachments/DeleteAttachment";
import { formatErrorMessage } from "../lib/errors";
import { formatRelativeTime, formatTimestamp } from "../lib/format";
import { mediaSourceRoute } from "../lib/routes";
import {
  extractHostname, formatAttachmentBytes, safeExternalUrl, useAttachmentMedia, type AttachmentScope,
} from "../lib/useAttachmentMedia";
import "../styles/media.css";

const TYPES = { all: "All media", image: "Images", video: "Videos", links: "Links & media" } as const;

function scopeFor(item: MediaLibraryItem, companyId: string): AttachmentScope {
  return item.source_kind === "standalone_chat"
    ? { chatId: item.attachment.chat_id! }
    : { companyId };
}

function sourceLabel(item: MediaLibraryItem) {
  if (item.source_kind === "standalone_chat") return item.chat_title || "Chat";
  if (item.source_kind === "assistant") return item.task_title || "Assistants";
  return [item.task_number != null && `#${item.task_number}`, item.task_title].filter(Boolean).join(" ") || "Task";
}

function MediaTile({ item, companyId, onOpen }: {
  item: MediaLibraryItem;
  companyId: string;
  onOpen: () => void;
}) {
  const { attachment, agent_name, source_kind } = item;
  const { title, kind, created_at, caption } = attachment;
  const scope = scopeFor(item, companyId);
  const { hosted, isRemote } = useApi();
  const [ref, visible] = useMediaInView(hosted || isRemote);
  const [downloading, setDownloading] = useState(false);
  const download = useRef<HTMLAnchorElement>(null);
  const media = useAttachmentMedia(attachment, scope, {
    enabled: visible || downloading,
    autoLoad: downloading || kind !== "video" || !(hosted || isRemote),
    explicitVideoRequest: downloading,
  });
  useEffect(() => {
    if (!downloading) return;
    if (media.downloadUrl) download.current?.click();
    else if (!media.error && !media.tooLargeForRelay) return;
    setDownloading(false);
  }, [downloading, media.downloadUrl, media.error, media.tooLargeForRelay]);

  const uploader = source_kind === "standalone_chat"
    ? agent_name || "Chat"
    : attachment.agent_id ? agent_name || "Agent" : "You";
  const href = safeExternalUrl(attachment.url);
  const [failed, setFailed] = useState(false);
  function handleError() {
    if (!media.handleMediaError()) setFailed(true);
  }

  return (
    <article className="media-tile">
      <div ref={ref}>
        {kind === "link" ? (
          href && <a className="media-preview" href={href} target="_blank" rel="noopener noreferrer">
            <ExternalLink className="icon" aria-hidden="true" />{extractHostname(href)}
          </a>
        ) : (
          <button className="media-preview" type="button" aria-label={`Open ${kind}: ${title}`} onClick={onOpen}>
            {media.url && !failed && (kind === "image"
              ? <img src={media.url} alt={title} onError={handleError} />
              : <video src={media.url} preload="metadata" muted playsInline onError={handleError} />)}
            {kind === "video" ? <Play className="icon" aria-hidden="true" />
              : (!media.url || failed) && <Image className="icon" aria-hidden="true" />}
          </button>
        )}
      </div>
      <h2>{title}</h2>
      {caption && <p className="media-caption">{caption}</p>}
      <Link className="media-source" to={mediaSourceRoute(item)}>{sourceLabel(item)}</Link>
      <p>
        {uploader} · <time dateTime={new Date(created_at).toISOString()} title={formatTimestamp(created_at)}>
          {formatRelativeTime(created_at)}
        </time>
        {attachment.bytes ? ` · ${formatAttachmentBytes(attachment.bytes)}` : ""}
      </p>
      <div className="media-actions">
        {media.downloadUrl ? (
          <a className="btn btn-plain" ref={download} href={media.downloadUrl}
            download={title} onClick={media.onDownloadClick}>Download</a>
        ) : kind !== "link" && (
          <button className="btn btn-plain" type="button" disabled={media.loading}
            onClick={() => { if (media.error) media.retry(); setDownloading(true); }}>
            {media.loading ? "Loading…" : "Download"}
          </button>
        )}
        <DeleteAttachment attachment={attachment} scope={scope} />
      </div>
      {(media.error || failed) && <p role="alert">Could not load preview.</p>}
    </article>
  );
}

function Library({ companyId }: { companyId: string }) {
  const { connection, client } = useApi();
  const agents = useAgents(companyId);
  const [type, setType] = useState<keyof typeof TYPES>("all");
  const [source, setSource] = useState<MediaSourceKind | "">("");
  const [uploader, setUploader] = useState("");
  // A cursor and every page it loads must use the same date cutoff.
  const [range, setRange] = useState<{ days: string; from?: number }>({ days: "" });
  const [search, setSearch] = useState("");
  const [query, setQuery] = useState("");
  const [openId, setOpenId] = useState<string | null>(null);
  useEffect(() => {
    const timer = setTimeout(() => setQuery(search.trim()), 300);
    return () => clearTimeout(timer);
  }, [search]);

  const filtered = Boolean(query || source || uploader || range.days || type !== "all");
  function clear() {
    setSearch("");
    setQuery("");
    setType("all");
    setSource("");
    setUploader("");
    setRange({ days: "" });
  }

  const filters: Partial<AttachmentsListCompanyParams> = {
    ...(type === "image" || type === "video" ? { kind: type } : { media_only: type === "all" }),
    ...(source && { source }),
    ...(uploader === "owner" ? { owner_only: true } : uploader && { agent_id: uploader }),
    ...(query && { query }),
    ...(range.from != null && { from_ts: range.from }),
  };
  const library = useInfiniteQuery({
    queryKey: [...queryKeys.mediaLibrary(companyId), filters],
    enabled: connection.state === "connected",
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => client.rpc("attachments.list_company", {
      company_id: companyId, ...filters,
      ...(pageParam && { cursor: pageParam }),
    }),
    getNextPageParam: (page) => page.next_cursor,
  });
  const total = library.data?.pages[0]?.total_count;
  const items = library.data?.pages.flatMap((page) => page.items) ?? [];
  const previews = items.filter((item) => item.attachment.kind !== "link");
  const index = previews.findIndex((item) => item.attachment.id === openId);
  const current = previews[index];
  useEffect(() => {
    if (openId && !current) setOpenId(null);
  }, [current, openId]);

  return (
    <>
      {total != null && <p className="sub">{total} {total === 1 ? "item" : "items"}</p>}
      <div className="media-filters">
        <input type="search" aria-label="Search media" placeholder="Search titles, captions, tasks and chats"
          value={search} onChange={(e) => setSearch(e.target.value)} />
        <div className="filters" role="group" aria-label="Media type">
          {(Object.keys(TYPES) as (keyof typeof TYPES)[]).map((key) => (
            <button type="button" className="filter" key={key} aria-pressed={type === key}
              onClick={() => setType(key)}>{TYPES[key]}</button>
          ))}
        </div>
        <select aria-label="Source" value={source}
          onChange={(e) => setSource(e.target.value as MediaSourceKind | "")}>
          <option value="">All sources</option>
          <option value="task">Tasks</option>
          <option value="assistant">Assistants</option>
          <option value="standalone_chat">Chat</option>
        </select>
        <select aria-label="Uploader" value={uploader} onChange={(e) => setUploader(e.target.value)}>
          <option value="">Anyone</option>
          <option value="owner">You (Owner)</option>
          {agents.data?.map((agent) => <option key={agent.id} value={agent.id}>{agent.name}</option>)}
        </select>
        <select aria-label="Date range" value={range.days} onChange={(e) => {
          const days = e.target.value;
          setRange({ days, from: days ? Date.now() - Number(days) * 86_400_000 : undefined });
        }}>
          <option value="">Any time</option>
          {[7, 30, 90].map((n) => <option key={n} value={n}>Last {n} days</option>)}
        </select>
        {filtered && <button type="button" className="btn btn-plain" onClick={clear}>Clear filters</button>}
      </div>
      {library.isPending && <p className="home-note">Loading media…</p>}
      {library.isError && (
        <div role="alert" className="home-note">
          {formatErrorMessage(library.error, "Could not load media.")}
          <button type="button" className="btn" onClick={() => void library.refetch()}>Retry</button>
        </div>
      )}
      {library.isSuccess && !items.length && (
        <p className="home-note">{filtered ? "No media matches these filters" : "No media in this company yet"}</p>
      )}
      <div className="media-grid">
        {items.map((item) => (
          <MediaTile key={item.attachment.id} item={item} companyId={companyId}
            onOpen={() => setOpenId(item.attachment.id)} />
        ))}
      </div>
      {library.hasNextPage && (
        <button type="button" className="btn" disabled={library.isFetching}
          onClick={() => void library.fetchNextPage()}>
          {library.isFetchingNextPage ? "Loading…" : "Load more"}
        </button>
      )}
      {current && (
        <AttachmentLightbox
          images={previews.map((item) => item.attachment)}
          scope={scopeFor(current, companyId)}
          index={index}
          onIndexChange={(next) => setOpenId(previews[next]!.attachment.id)}
          onClose={() => setOpenId(null)}
          actions={<>
            <Link className="attachment-btn" to={mediaSourceRoute(current)} onClick={() => setOpenId(null)}>
              {sourceLabel(current)}
            </Link>
            <DeleteAttachment key={current.attachment.id} attachment={current.attachment} scope={scopeFor(current, companyId)} />
          </>}
        />
      )}
    </>
  );
}

export function MediaPage() {
  const { activeCompanyId, connection } = useApi();
  return (
    <div className="home">
      <div className="home-body">
        <div className="col">
          <h1 className="say">Media</h1>
          {hasMediaLibrary(connection.server) && activeCompanyId
            ? <Library companyId={activeCompanyId} />
            : <p className="sub">Update zerohead on this computer to use the media library.</p>}
        </div>
      </div>
    </div>
  );
}
