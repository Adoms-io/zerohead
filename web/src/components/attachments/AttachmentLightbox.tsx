import { useEffect, useRef } from "react";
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
}

export function AttachmentLightbox({
  images,
  index,
  scope,
  onIndexChange,
  onClose,
}: AttachmentLightboxProps) {
  const closeButtonRef = useRef<HTMLButtonElement | null>(null);
  const current = images[index];
  const hasMultiple = images.length > 1;

  const media = useAttachmentMedia(
    current ?? images[0]!,
    scope,
    { enabled: Boolean(current), autoLoad: true },
  );

  useEffect(() => {
    closeButtonRef.current?.focus();
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onClose();
      } else if (event.key === "ArrowLeft" && hasMultiple) {
        event.preventDefault();
        onIndexChange((index - 1 + images.length) % images.length);
      } else if (event.key === "ArrowRight" && hasMultiple) {
        event.preventDefault();
        onIndexChange((index + 1) % images.length);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [hasMultiple, images.length, index, onClose, onIndexChange]);

  if (!current) return null;

  const sizeLabel = formatAttachmentBytes(current.bytes);

  return (
    <div
      className="attachment-lightbox-backdrop"
      role="dialog"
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
            >
              <Download size={15} aria-hidden="true" />
              <span>Download</span>
            </a>
          )}
          <button
            ref={closeButtonRef}
            type="button"
            className="attachment-btn"
            onClick={onClose}
            aria-label="Close image preview"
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
            aria-label="Previous image"
            onClick={() => onIndexChange((index - 1 + images.length) % images.length)}
          >
            <ChevronLeft size={20} aria-hidden="true" />
          </button>
        )}

        {media.url ? (
          <img
            src={media.url}
            alt={current.title}
            className="attachment-lightbox-img"
          />
        ) : media.error ? (
          <div className="attachment-error">
            <span>Could not load image</span>
            <button type="button" className="attachment-btn" onClick={media.retry}>
              Retry
            </button>
          </div>
        ) : (
          <div className="attachment-skeleton">Loading image…</div>
        )}

        {hasMultiple && (
          <button
            type="button"
            className="attachment-lightbox-nav attachment-lightbox-nav--next"
            aria-label="Next image"
            onClick={() => onIndexChange((index + 1) % images.length)}
          >
            <ChevronRight size={20} aria-hidden="true" />
          </button>
        )}
      </div>

      {current.caption && (
        <div className="attachment-lightbox-footer">{current.caption}</div>
      )}
    </div>
  );
}
