/**
 * Start a new chat from anywhere (the Overview composer, New chat): mint a portal session id and
 * open it with the first message, which the chat sends once (see features/strandly/navState.ts).
 */
import type { NavigateFunction } from "react-router-dom";
import { sessionLink } from "../../lib/links";
import { newPortalSessionId } from "../../lib/sessionId";
import type { SessionNavState } from "../strandly/navState";
import type { PersonalityId } from "../../ui/personalities";

export function startNewChat(
  navigate: NavigateFunction,
  login: string | null | undefined,
  first: { message: string; personality?: PersonalityId },
): string {
  const sessionId = newPortalSessionId(login);
  const state: SessionNavState = { firstMessage: first.message, personality: first.personality };
  navigate(sessionLink(sessionId), { state });
  return sessionId;
}
