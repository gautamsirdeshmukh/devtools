/**
 * Start a new chat from anywhere (the Overview composer, New chat): mint a portal session id (or
 * take the one a composer minted for its uploads) and open it with the first message and files,
 * which the chat sends once (see features/strandly/navState.ts).
 */
import type { NavigateFunction } from "react-router-dom";
import type { ChatAttachment } from "../../api/types";
import { sessionLink } from "../../lib/links";
import { newPortalSessionId } from "../../lib/sessionId";
import type { SessionNavState } from "../strandly/navState";
import type { PersonalityId } from "../../ui/personalities";

export function startNewChat(
  navigate: NavigateFunction,
  login: string | null | undefined,
  first: {
    message: string;
    personality?: PersonalityId;
    /** The id the files were uploaded for; a fresh one when omitted. */
    sessionId?: string;
    attachments?: ChatAttachment[];
  },
): string {
  const sessionId = first.sessionId ?? newPortalSessionId(login);
  const state: SessionNavState = {
    firstMessage: first.message,
    personality: first.personality,
    ...(first.attachments?.length ? { attachments: first.attachments } : {}),
  };
  navigate(sessionLink(sessionId), { state });
  return sessionId;
}
