import { useEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { ChevronLeft, ChevronRight, Download, X } from "lucide-react";
import type { Attachment } from "../../api/types";
import {
  formatAttachmentBytes,
  useAttachmentMedia,
  type AttachmentScope,
} from "../../lib/useAttachmentMedia";

export interface AttachmentLightboxProps {
  images: Attachment[];
  index: number;
  scope: AttachmentScope;
  onIndexChange: (nextIndex: number) => void;
  onClose: () => void;
  actions?: ReactNode;
}

const FOCUSABLE_SELECTOR =
  'a[href], video[controls], button:not([disabled]), textarea:not([disabled]), input:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])';

export function AttachmentLightbox({
  images,
  index,
  scope,
  onIndexChange,
  onClose,
  actions,
}: AttachmentLightboxProps) {
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const current = images[index];
  const isVideo = current?.kind === "video";
  const navLabel = images.some((item) => item.kind === "video") ? "attachment" : "image";
  const hasMultiple = images.length > 1;
  const [imgFailed, setImgFailed] = useState(false);

  const media = useAttachmentMedia(
    current ?? images[0]!,
    scope,
    { enabled: Boolean(current), explicitVideoRequest: isVideo },
  );

  useEffect(() => {
    setImgFailed(false);
  }, [current?.id, media.url]);

  // Close cleanly if the active image was deleted live while the lightbox was open.
  useEffect(() => {
    if (images.length === 0 || index >= images.length) {
      onClose();
    }
  }, [images.length, index, onClose]);

  // Focus the dialog so its navigation keys work immediately.
  useEffect(() => {
    const previouslyFocused = document.activeElement as HTMLElement | null;
    dialogRef.current?.focus();
    return () => {
      previouslyFocused?.focus?.();
    };
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        onClose();
      } else if (hasMultiple && (event.key === "ArrowLeft" || event.key === "ArrowRight")) {
        if (event.target instanceof Element &&
            event.target.closest("video, input, textarea, select, button, [contenteditable]")) return;
        event.preventDefault();
        const step = event.key === "ArrowLeft" ? -1 : 1;
        onIndexChange((index + step + images.length) % images.length);
      } else if (event.key === "Tab") {
        const container = dialogRef.current;
        if (!container) return;
        const focusables = Array.from(
          container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR),
        );
        if (focusables.length === 0) return;
        const first = focusables[0]!;
        const last = focusables[focusables.length - 1]!;
        const active = document.activeElement as HTMLElement | null;
        if (event.shiftKey) {
          if (!active || active === first || active === container || !container.contains(active)) {
            event.preventDefault();
            last.focus();
          }
        } else if (!active || active === last || !container.contains(active)) {
          event.preventDefault();
          first.focus();
        }
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [hasMultiple, images.length, index, onClose, onIndexChange]);

  if (!current) return null;

  const sizeLabel = formatAttachmentBytes(current.bytes);

  function handleError() {
    if (!media.handleMediaError()) setImgFailed(true);
  }

  return createPortal(
    <div
      ref={dialogRef}
      className="attachment-lightbox-backdrop"
      role="dialog"
      tabIndex={-1}
      aria-modal="true"
      aria-label={current.title}
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="attachment-lightbox-header">
        <div className="attachment-lightbox-title-wrap">
          <span className="attachment-title">{current.title}</span>
          {sizeLabel && <span className="attachment-size-badge">{sizeLabel}</span>}
          {hasMultiple && (
            <span className="attachment-size-badge">
              {index + 1} / {images.length}
            </span>
          )}
        </div>
        <div className="attachment-lightbox-actions">
          {media.downloadUrl && (
            <a
              href={media.downloadUrl}
              download={current.title}
              className="attachment-btn"
              onClick={media.onDownloadClick}
            >
              <Download size={15} aria-hidden="true" />
              <span>Download</span>
            </a>
          )}
          {actions}
          <button
            type="button"
            className="attachment-btn"
            onClick={onClose}
            aria-label={isVideo ? "Close video preview" : "Close image preview"}
          >
            <X size={16} aria-hidden="true" />
            <span>Close</span>
          </button>
        </div>
      </div>

      <div
        className="attachment-lightbox-stage"
        onClick={(e) => {
          if (e.target === e.currentTarget) onClose();
        }}
      >
        {hasMultiple && (
          <button
            type="button"
            className="attachment-lightbox-nav attachment-lightbox-nav--prev"
            aria-label={`Previous ${navLabel}`}
            onClick={() => onIndexChange((index - 1 + images.length) % images.length)}
          >
            <ChevronLeft size={20} aria-hidden="true" />
          </button>
        )}

        {media.url && !imgFailed ? (
          isVideo ? (
            <video
              className="attachment-lightbox-img"
              controls
              tabIndex={0}
              playsInline
              src={media.url}
              aria-label={current.title}
              onError={handleError}
            />
          ) : (
            <img
              src={media.url}
              alt={current.title}
              className="attachment-lightbox-img"
              onError={handleError}
            />
          )
        ) : media.error || imgFailed ? (
          <div className="attachment-error">
            <span>Could not load {current.kind}</span>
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
          <div className="attachment-skeleton">Loading {current.kind}…</div>
        )}

        {hasMultiple && (
          <button
            type="button"
            className="attachment-lightbox-nav attachment-lightbox-nav--next"
            aria-label={`Next ${navLabel}`}
            onClick={() => onIndexChange((index + 1) % images.length)}
          >
            <ChevronRight size={20} aria-hidden="true" />
          </button>
        )}
      </div>

      {current.caption && (
        <div className="attachment-lightbox-footer">{current.caption}</div>
      )}
    </div>,
    document.body,
  );
}
