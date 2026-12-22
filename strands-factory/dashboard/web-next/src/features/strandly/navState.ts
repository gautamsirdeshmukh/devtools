/**
 * Router state shared between the sessions list and the chat page — PURE so the parser is testable.
 * `viewing` is the GitHub item the user came from (issue/PR detail → "Open in Strandly"; rides each
 * turn's invocationContext); `firstMessage` is the composer-first FAB's text (sent once on mount)
 * with the files a new chat uploaded before it opened (`attachments`).
 */
import type { ChatAttachment, ViewingRef } from "../../api/types";

export interface SessionNavState {
  viewing?: ViewingRef;
  firstMessage?: string;
  /** The preset personality the first message chose (a PersonalityId); absent is the default. */
  personality?: string;
  /** Files uploaded for the session before it opened; they go out with the first message. */
  attachments?: ChatAttachment[];
}

function isAttachment(a: unknown): a is ChatAttachment {
  if (!a || typeof a !== "object") return false;
  const f = a as Partial<ChatAttachment>;
  return typeof f.uploadId === "string" && typeof f.name === "string" && typeof f.size === "number" && typeof f.contentType === "string";
}

/** Tolerant read of `location.state`: anything malformed (a hand-edited history entry) is dropped. */
export function readNavState(state: unknown): SessionNavState {
  if (!state || typeof state !== "object") return {};
  const s = state as { viewing?: unknown; firstMessage?: unknown; personality?: unknown; attachments?: unknown };
  const v = s.viewing as Partial<ViewingRef> | undefined;
  const viewing =
    v && typeof v === "object" && typeof v.repo === "string" && typeof v.number === "number" ? (v as ViewingRef) : undefined;
  const firstMessage = typeof s.firstMessage === "string" && s.firstMessage.trim() ? s.firstMessage : undefined;
  const personality = typeof s.personality === "string" && /^[a-z]{1,20}$/.test(s.personality) ? s.personality : undefined;
  const files = Array.isArray(s.attachments) ? s.attachments.filter(isAttachment) : [];
  return { viewing, firstMessage, personality, ...(files.length ? { attachments: files } : {}) };
}
