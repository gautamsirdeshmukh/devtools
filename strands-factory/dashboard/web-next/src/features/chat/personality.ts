/**
 * Which preset personality a chat talks in: the choice the user made for this session (kept in
 * this browser), else the voice of the session's latest run, else the default. A change applies
 * from the next message, so the choice is per session, not per message.
 */
import type { SessionRun } from "../../api/types";
import { DEFAULT_PERSONALITY, PERSONALITIES, type PersonalityId } from "../../ui/personalities";

const STORAGE_PREFIX = "portal.personality.";

export function isPersonalityId(value: unknown): value is PersonalityId {
  return typeof value === "string" && PERSONALITIES.some((p) => p.id === value);
}

/** A run's personality: what it recorded, else the default voice. */
export function runPersonality(run: Pick<SessionRun, "personality">): PersonalityId {
  return isPersonalityId(run.personality) ? run.personality : DEFAULT_PERSONALITY;
}

/** The voice of the newest run (runs are oldest first), or null for a session with no runs. */
export function latestRunPersonality(runs: readonly SessionRun[] | undefined): PersonalityId | null {
  const last = runs?.[runs.length - 1];
  return last ? runPersonality(last) : null;
}

/** The personality saved for a session in this browser, or null. */
export function storedPersonality(sessionId: string): PersonalityId | null {
  try {
    const raw = localStorage.getItem(STORAGE_PREFIX + sessionId);
    return isPersonalityId(raw) ? raw : null;
  } catch {
    return null;
  }
}

export function storePersonality(sessionId: string, id: PersonalityId): void {
  try {
    localStorage.setItem(STORAGE_PREFIX + sessionId, id);
  } catch {
    // storage unavailable: the choice holds for this page only
  }
}

/**
 * The personality a chat opens with, from the most to the least specific source: the one a new
 * chat was started with (router state), the one saved for the session, the latest run's.
 */
export function initialPersonality(sources: {
  nav?: string | null;
  stored?: string | null;
  runs?: readonly SessionRun[];
}): PersonalityId {
  if (isPersonalityId(sources.nav)) return sources.nav;
  if (isPersonalityId(sources.stored)) return sources.stored;
  return latestRunPersonality(sources.runs) ?? DEFAULT_PERSONALITY;
}
