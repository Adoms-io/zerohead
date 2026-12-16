import { useState } from "react";
import { useDeleteAttachment } from "../../api/hooks";
import type { Attachment } from "../../api/types";
import { formatErrorMessage } from "../../lib/errors";
import type { AttachmentScope } from "../../lib/useAttachmentMedia";
import "../../styles/media.css";

export function DeleteAttachment({ attachment, scope }: {
  attachment: Attachment;
  scope: AttachmentScope;
}) {
  const [confirm, setConfirm] = useState(false);
  const remove = useDeleteAttachment();
  if (!confirm) {
    return (
      <button type="button" className="btn" aria-label={`Delete ${attachment.title}`}
        onClick={() => setConfirm(true)}>Delete</button>
    );
  }
  return (
    <div className="media-actions">
      <span>Delete this attachment?</span>
      <button type="button" className="btn" disabled={remove.isPending}
        onClick={() => remove.mutate({
          attachment_id: attachment.id,
          ...("companyId" in scope ? { company_id: scope.companyId } : { chat_id: scope.chatId }),
        }, { onSuccess: () => setConfirm(false) })}>
        Confirm delete
      </button>
      <button type="button" className="btn btn-plain" disabled={remove.isPending}
        onClick={() => { remove.reset(); setConfirm(false); }}>Cancel</button>
      {remove.isError && <p role="alert">{formatErrorMessage(remove.error, "Could not delete this attachment.")}</p>}
    </div>
  );
}
