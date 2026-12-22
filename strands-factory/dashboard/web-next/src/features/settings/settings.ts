/** Pure helpers for the Settings screen. */
import type { GithubViewer } from "../../github/types";

/** What the GitHub panel says about the browser's token. */
export type TokenState = "demo" | "none" | "checking" | "connected" | "expired" | "rejected";

/**
 * The token state from the GitHub context: demo identity, no token, or a saved token's check. A
 * pasted token is checked before it is saved, so a saved one GitHub no longer accepts (401) has
 * expired or been revoked; any other failure is "rejected".
 */
export function tokenState(gh: {
  isMock: boolean;
  hasToken: boolean;
  viewer: GithubViewer | null;
  validating: boolean;
  tokenError: string | null;
}): TokenState {
  if (gh.isMock) return "demo";
  if (!gh.hasToken) return "none";
  if (gh.validating) return "checking";
  if (gh.tokenError) return /\b401\b|bad credentials/i.test(gh.tokenError) ? "expired" : "rejected";
  return gh.viewer ? "connected" : "checking";
}

/**
 * Adds the organizations typed into the Scope field: split on commas and whitespace, trimmed,
 * skipping any already listed (case-insensitive). Returns `current` itself when nothing is new.
 */
export function addOrgs(current: readonly string[], raw: string): readonly string[] {
  const seen = new Set(current.map((o) => o.toLowerCase()));
  const added: string[] = [];
  for (const part of raw.split(/[\s,]+/)) {
    const org = part.trim();
    if (!org || seen.has(org.toLowerCase())) continue;
    seen.add(org.toLowerCase());
    added.push(org);
  }
  return added.length ? [...current, ...added] : current;
}

/** A sentence for a saved token GitHub refused for a reason other than expiry. */
export function tokenErrorText(message: string): string {
  if (/rate limit/i.test(message)) return "GitHub is limiting requests right now. Reload in a minute.";
  if (/\b403\b/.test(message)) return "GitHub refused it. It may lack a permission, or still need an organization owner's approval.";
  if (/failed to fetch|networkerror|load failed/i.test(message)) return "Couldn't reach GitHub to check it. Check your connection, then reload.";
  const text = message.trim().replace(/[.\s]+$/, "");
  return text ? `GitHub said: ${text}.` : "GitHub couldn't check it.";
}
