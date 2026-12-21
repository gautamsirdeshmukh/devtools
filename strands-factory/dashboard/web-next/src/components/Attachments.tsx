/**
 * Chat attachment chips: the composer's (name, size, upload progress or error, remove) and a sent
 * message's (name and size), plus the overlay shown while files are dragged over the chat.
 */
import { IconFile, IconUpload, IconX } from "@tabler/icons-react";
import type { ChatAttachment } from "../api/types";
import { formatBytes, type PendingAttachment } from "../lib/attachments";
import classes from "./Attachments.module.css";

export function ComposerAttachments({
  items,
  onRemove,
}: {
  items: PendingAttachment[];
  onRemove: (localId: number) => void;
}) {
  if (items.length === 0) return null;
  return (
    <ul className={classes.list} aria-label="Attached files">
      {items.map((a) => (
        <li key={a.localId} className={`${classes.chip} ${a.status === "error" ? classes.failed : ""}`}>
          <span className={classes.icon} aria-hidden>
            <IconFile size={15} stroke={1.7} />
          </span>
          <span className={classes.body}>
            <span className={classes.name} title={a.name}>
              {a.name}
            </span>
            <span className={classes.meta}>
              {a.status === "error" ? (
                <span role="alert">{a.error}</span>
              ) : a.status === "uploading" ? (
                `Uploading ${Math.round(a.progress * 100)}%`
              ) : (
                formatBytes(a.size)
              )}
            </span>
          </span>
          {a.status === "uploading" ? (
            <span
              className={classes.progress}
              role="progressbar"
              aria-label={`Uploading ${a.name}`}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={Math.round(a.progress * 100)}
            >
              <span style={{ width: `${Math.round(a.progress * 100)}%` }} />
            </span>
          ) : null}
          <button type="button" className={classes.remove} onClick={() => onRemove(a.localId)} aria-label={`Remove ${a.name}`}>
            <IconX size={13} stroke={2} />
          </button>
        </li>
      ))}
    </ul>
  );
}

export function SentAttachments({ items }: { items: ChatAttachment[] }) {
  return (
    <ul className={`${classes.list} ${classes.sent}`} aria-label="Attached files">
      {items.map((a) => (
        <li key={a.uploadId} className={classes.chip}>
          <span className={classes.icon} aria-hidden>
            <IconFile size={15} stroke={1.7} />
          </span>
          <span className={classes.body}>
            <span className={classes.name} title={a.name}>
              {a.name}
            </span>
            <span className={classes.meta}>{formatBytes(a.size)}</span>
          </span>
        </li>
      ))}
    </ul>
  );
}

export function DropOverlay() {
  return (
    <div className={classes.drop} aria-hidden>
      <IconUpload size={22} stroke={1.8} />
      <span>Drop files to attach</span>
    </div>
  );
}
