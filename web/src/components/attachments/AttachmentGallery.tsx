import { useEffect, useRef, useState } from "react";
import { Download, ExternalLink, Play, X } from "lucide-react";
import type { Attachment } from "../../api/types";
import {
  extractHostname,
  formatAttachmentBytes,
  safeExternalUrl,
  useAttachmentMedia,
  type AttachmentScope,
} from "../../lib/useAttachmentMedia";
import { AttachmentLightbox } from "./AttachmentLightbox";
import { DeleteAttachment } from "./DeleteAttachment";
import "./attachments.css";

export interface AttachmentGalleryProps {
  attachments: Attachment[];
  scope: AttachmentScope;
  allowDelete?: boolean;
}

export function useMediaInView(trackExit = false): [React.RefObject<HTMLDivElement | null>, boolean] {
  const ref = useRef<HTMLDivElement | null>(null);
  const [visible, setVisible] = useState(() => typeof IntersectionObserver === "undefined");

  useEffect(() => {
    const node = ref.current;
    if (!node || typeof IntersectionObserver === "undefined") {
      setVisible(true);
      return;
    }
    const observer = new IntersectionObserver((entries) => {
      const entry = entries.find((candidate) => candidate.target === node);
      if (!entry) return;
      if (trackExit || entry.isIntersecting) setVisible(entry.isIntersecting);
      if (!trackExit && entry.isIntersecting) observer.disconnect();
    }, { rootMargin: trackExit ? "400px" : "200px" });
    observer.observe(node);
    return () => observer.disconnect();
  }, [trackExit]);

  return [ref, visible];
}

function ImageAttachmentTile({
  attachment,
  scope,
  allowDelete,
  onOpen,
}: {
  attachment: Attachment;
  scope: AttachmentScope;
  allowDelete?: boolean;
  onOpen: () => void;
}) {
  const [containerRef, inView] = useMediaInView();
  const media = useAttachmentMedia(attachment, scope, {
    enabled: inView,
    autoLoad: true,
  });
  const [imgFailed, setImgFailed] = useState(false);

  useEffect(() => {
    setImgFailed(false);
  }, [media.url]);

  return (
    <div ref={containerRef} className="attachment-image-card">
      {media.url && !imgFailed ? (
        <button
          type="button"
          className="attachment-image-trigger"
          onClick={onOpen}
          aria-label={`Open image: ${attachment.title}`}
        >
          <img
            src={media.url}
            alt={attachment.title}
            className="attachment-image-img"
            onError={() => {
              if (!media.handleMediaError()) {
                setImgFailed(true);
              }
            }}
          />
        </button>
      ) : media.error || imgFailed ? (
        <div className="attachment-error">
          <span>Could not load image</span>
          <button
            type="button"
            className="attachment-btn"
            onClick={() => {
              setImgFailed(false);
              media.retry();
            }}
          >
            Retry
          </button>
        </div>
      ) : (
        <div className="attachment-skeleton">Loading image…</div>
      )}

      {(attachment.title || attachment.caption || allowDelete) && (
        <div className="attachment-meta">
          <span className="attachment-title">{attachment.title}</span>
          {attachment.caption && (
            <span className="attachment-caption">{attachment.caption}</span>
          )}
          {allowDelete && <DeleteAttachment attachment={attachment} scope={scope} />}
        </div>
      )}
    </div>
  );
}

function VideoAttachmentCard({
  attachment,
  scope,
  allowDelete,
  onOpen,
}: {
  attachment: Attachment;
  scope: AttachmentScope;
  allowDelete?: boolean;
  onOpen?: () => void;
}) {
  const [containerRef, inView] = useMediaInView();
  // Local videos auto-prepare the session cookie and stream via HTTP Range;
  // remote/Connect videos wait for an explicit click to protect bandwidth.
  const media = useAttachmentMedia(attachment, scope, {
    enabled: inView,
    autoLoad: false,
  });
  const [videoFailed, setVideoFailed] = useState(false);
  const sizeLabel = formatAttachmentBytes(attachment.bytes);

  useEffect(() => {
    setVideoFailed(false);
  }, [media.url]);

  useEffect(() => {
    if (inView && !media.isRemoteDelivery && !media.url && !media.loading && !media.error) {
      media.load();
    }
  }, [inView, media]);

  const pct =
    media.totalBytes > 0
      ? Math.min(100, Math.round((media.loadedBytes / media.totalBytes) * 100))
      : 0;

  return (
    <div ref={containerRef} className="attachment-video-card">
      {media.url && !videoFailed ? (
        <video
          src={media.url}
          controls
          preload="metadata"
          playsInline
          className="attachment-video-player"
          aria-label={attachment.title}
          onError={() => {
            if (!media.handleMediaError()) {
              setVideoFailed(true);
            }
          }}
        />
      ) : onOpen && media.isRemoteDelivery ? (
        <div className="attachment-video-poster">
          <button type="button" className="btn" onClick={onOpen}>
            Preview video{sizeLabel ? ` · ${sizeLabel}` : ""}
          </button>
        </div>
      ) : media.tooLargeForRelay ? (
        <div className="attachment-video-poster">
          <span className="attachment-title">{attachment.title}</span>
          <span className="attachment-caption">
            Video ({sizeLabel}) exceeds the 25 MB remote preview limit. Full playback is available locally.
          </span>
        </div>
      ) : media.loading ? (
        <div className="attachment-video-poster">
          <span className="attachment-title">
            Loading video{media.totalBytes > 0 ? ` · ${pct}%` : "…"}
          </span>
          {media.totalBytes > 0 && (
            <div className="attachment-progress-track">
              <div
                className="attachment-progress-fill"
                style={{ width: `${pct}%` }}
              />
            </div>
          )}
          <button type="button" className="attachment-btn" onClick={media.cancel}>
            <X size={14} aria-hidden="true" />
            <span>Cancel</span>
          </button>
        </div>
      ) : media.error || videoFailed ? (
        <div className="attachment-error">
          <span>Could not load video</span>
          <button
            type="button"
            className="attachment-btn"
            onClick={() => {
              setVideoFailed(false);
              media.retry();
            }}
          >
            Retry
          </button>
        </div>
      ) : (
        <div className="attachment-video-poster">
          <button type="button" className="attachment-btn" onClick={media.load}>
            <Play size={14} aria-hidden="true" />
            <span>Load video{sizeLabel ? ` · ${sizeLabel}` : ""}</span>
          </button>
        </div>
      )}

      <div className="attachment-video-footer">
        <div className="attachment-video-info">
          <span className="attachment-title">{attachment.title}</span>
          {sizeLabel && <span className="attachment-size-badge">{sizeLabel}</span>}
          {attachment.caption && (
            <span className="attachment-caption">{attachment.caption}</span>
          )}
        </div>
        {onOpen && media.url && (
          <button type="button" className="btn btn-plain" onClick={() => {
            containerRef.current?.querySelector("video")?.pause();
            onOpen();
          }}>Preview</button>
        )}
        {allowDelete && <DeleteAttachment attachment={attachment} scope={scope} />}
        {media.downloadUrl && (
          <a
            href={media.downloadUrl}
            download={attachment.title}
            className="attachment-btn"
            onClick={media.onDownloadClick}
          >
            <Download size={14} aria-hidden="true" />
            <span>Download</span>
          </a>
        )}
      </div>
    </div>
  );
}

function LinkAttachmentCard({ attachment }: { attachment: Attachment }) {
  const safeHref = safeExternalUrl(attachment.url);
  if (!safeHref) return null;
  const host = extractHostname(safeHref);

  return (
    <a
      href={safeHref}
      target="_blank"
      rel="noopener noreferrer"
      className="attachment-link-card"
    >
      <div className="attachment-link-body">
        <span className="attachment-title">{attachment.title}</span>
        <span className="attachment-link-host">{host}</span>
        {attachment.caption && (
          <span className="attachment-caption">{attachment.caption}</span>
        )}
      </div>
      <ExternalLink size={15} className="attachment-link-icon" aria-hidden="true" />
    </a>
  );
}

export function AttachmentGallery({ attachments, scope, allowDelete }: AttachmentGalleryProps) {
  const [openId, setOpenId] = useState<string | null>(null);

  if (attachments.length === 0) return null;

  const images = attachments.filter((a) => a.kind === "image");
  const videos = attachments.filter((a) => a.kind === "video");
  const links = attachments.filter((a) => a.kind === "link");

  const previews = allowDelete ? [...images, ...videos] : images;
  const lightboxIndex = previews.findIndex((item) => item.id === openId);

  const imageGridClass =
    images.length === 1
      ? "attachment-image-grid attachment-image-grid--single"
      : images.length === 2
        ? "attachment-image-grid attachment-image-grid--multi"
        : "attachment-image-grid attachment-image-grid--multi attachment-image-grid--three";

  return (
    <div className="attachment-gallery">
      {images.length > 0 && (
        <div className={imageGridClass}>
          {images.map((attachment) => (
            <ImageAttachmentTile
              key={attachment.id}
              attachment={attachment}
              scope={scope}
              allowDelete={allowDelete && !attachment.agent_id}
              onOpen={() => setOpenId(attachment.id)}
            />
          ))}
        </div>
      )}

      {videos.length > 0 && (
        <div className="attachment-video-stack">
          {videos.map((attachment) => (
            <VideoAttachmentCard
              key={attachment.id}
              attachment={attachment}
              scope={scope}
              allowDelete={allowDelete && !attachment.agent_id}
              onOpen={allowDelete ? () => setOpenId(attachment.id) : undefined}
            />
          ))}
        </div>
      )}

      {links.length > 0 && (
        <div className="attachment-link-list">
          {links.map((attachment) => (
            <LinkAttachmentCard key={attachment.id} attachment={attachment} />
          ))}
        </div>
      )}

      {lightboxIndex >= 0 && (
        <AttachmentLightbox
          images={previews}
          index={lightboxIndex}
          scope={scope}
          onIndexChange={(next) => setOpenId(previews[next]!.id)}
          onClose={() => setOpenId(null)}
        />
      )}
    </div>
  );
}
