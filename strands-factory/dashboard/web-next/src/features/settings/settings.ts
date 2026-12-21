/** Pure helpers for the Settings screen. */
import type { GithubViewer } from "../../github/types";

/** What the GitHub card says about the browser's token. */
export type TokenState = "demo" | "none" | "checking" | "connected" | "rejected";

/** The token state from the GitHub context: demo identity, no token, or a saved token's check. */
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
  if (gh.tokenError) return "rejected";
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

/** The letter shown in an avatar: the first letter or digit of a name or address, else "?". */
export function initial(text: string): string {
  const m = /[\p{L}\p{N}]/u.exec(text);
  return m ? m[0].toUpperCase() : "?";
}

/** A sentence for a token GitHub refused, from the client's error message. */
export function tokenErrorText(message: string): string {
  if (/\b401\b|bad credentials/i.test(message)) {
    return "GitHub didn't accept it. It may be mistyped, expired or revoked.";
  }
  if (/\b403\b/.test(message)) {
    return "GitHub refused it. It may lack a permission, or have hit a rate limit.";
  }
  if (/failed to fetch|networkerror|load failed/i.test(message)) {
    return "Couldn't reach GitHub. Check your connection, then save it again.";
  }
  const text = message.trim().replace(/[.\s]+$/, "");
  return text ? `${text}. Check the value and its permissions, then save it again.` : "Check the value and its permissions, then save it again.";
}
