/**
 * Connecting GitHub: the prefilled token pages on GitHub, the permissions they ask for, what a
 * pasted value is, plain words for what went wrong, and this browser's note about its saved token.
 */
import type { TokenCheck } from "../github/types";

/** What the token is for: reading only, or also reviewing, merging and rerunning checks. */
export type TokenAccess = "read" | "write";

/** The kind of value pasted, from GitHub's token prefixes. */
export type TokenKind = "fine-grained" | "classic" | "oauth" | "app" | "unknown";

const TOKEN_NAME = "Strandly portal";
const EXPIRES_IN_DAYS = 90;
const FINE_GRAINED_NEW = "https://github.com/settings/personal-access-tokens/new";
const CLASSIC_NEW = "https://github.com/settings/tokens/new";

/** GitHub's own names for the permissions, as its token form shows them. */
const READ_REPO = ["Actions", "Commit statuses", "Contents", "Issues", "Metadata", "Pull requests"];
const WRITE_REPO = ["Actions", "Contents", "Issues", "Pull requests"];

export function tokenKind(raw: string): TokenKind {
  const t = raw.trim();
  if (/^github_pat_[A-Za-z0-9_]{20,}$/.test(t)) return "fine-grained";
  if (/^ghp_[A-Za-z0-9]{30,}$/.test(t) || /^[0-9a-f]{40}$/.test(t)) return "classic";
  if (/^gho_[A-Za-z0-9]{30,}$/.test(t)) return "oauth";
  if (/^gh[usr]_[A-Za-z0-9]{20,}$/.test(t)) return "app";
  return "unknown";
}

/** True for a value worth sending to GitHub: a personal access token or an OAuth token. */
export function isUsableKind(kind: TokenKind): boolean {
  return kind === "fine-grained" || kind === "classic" || kind === "oauth";
}

/** Why a pasted value can't be used, before asking GitHub, or null when it can. */
export function kindProblem(kind: TokenKind): string | null {
  if (kind === "app") return "That's a GitHub App token, which stops working within hours. Create a personal access token instead.";
  if (kind === "unknown") return "That doesn't look like a GitHub token. Personal access tokens start with github_pat_ or ghp_.";
  return null;
}

/** Plain words for a failed check of a pasted token, from the client's error message. */
export function checkProblem(message: string): string {
  if (/\b401\b|bad credentials/i.test(message)) {
    return "GitHub doesn't recognize this token. Copy it again, or create a new one if it expired.";
  }
  if (/rate limit/i.test(message)) return "GitHub is limiting requests right now. Wait a minute, then paste it again.";
  if (/\b403\b/.test(message)) {
    return "GitHub refused this token. If your organization approves new tokens, an owner may need to approve it first.";
  }
  if (/failed to fetch|networkerror|load failed/i.test(message)) return "Couldn't reach GitHub. Check your connection, then paste it again.";
  const text = message.trim().replace(/[.\s]+$/, "");
  return text ? `GitHub said: ${text}.` : "GitHub couldn't check this token. Paste it again.";
}

/** The permissions a token for `access` asks for, grouped by level, in GitHub's words. */
export function tokenPermissions(access: TokenAccess, withOrg: boolean): { level: string; names: string[] }[] {
  const members = withOrg ? ["Members (organization)"] : [];
  if (access === "read") return [{ level: "Read-only", names: [...READ_REPO, ...members] }];
  return [
    { level: "Read and write", names: WRITE_REPO },
    { level: "Read-only", names: [...READ_REPO.filter((n) => !WRITE_REPO.includes(n)), ...members] },
  ];
}

/**
 * GitHub's new fine-grained token page, prefilled through its documented URL parameters: name,
 * description, owner, expiry and each permission. Organization permissions need an organization
 * owner, so Members is asked for only with one.
 */
export function fineGrainedTokenUrl({ access, owner, origin }: { access: TokenAccess; owner?: string; origin?: string }): string {
  const level = access === "write" ? "write" : "read";
  const params = new URLSearchParams({
    name: TOKEN_NAME,
    description: `Lets the Strandly portal${origin ? ` at ${origin}` : ""} ${
      access === "write" ? "read, review, merge and rerun checks" : "read pull requests, issues and checks"
    } as you. The token stays in your browser.`,
    expires_in: String(EXPIRES_IN_DAYS),
  });
  if (owner) params.set("target_name", owner);
  params.set("pull_requests", level);
  params.set("issues", level);
  params.set("contents", level);
  params.set("actions", level);
  params.set("statuses", "read");
  if (owner) params.set("members", "read");
  return `${FINE_GRAINED_NEW}?${params.toString()}`;
}

/** The classic token page with its scopes ticked: `read:org` to read, plus `repo` to act. */
export function classicTokenUrl(access: TokenAccess): string {
  const scopes = access === "write" ? "repo,read:org" : "read:org";
  return `${CLASSIC_NEW}?${new URLSearchParams({ description: TOKEN_NAME, scopes }).toString()}`;
}

/** What this browser remembers about its saved token: never the token itself. */
export interface TokenInfo {
  login: string;
  name: string;
  avatarUrl?: string;
  kind: TokenKind;
  /** The access the token was created for here; a classic token's scopes override it. */
  access: TokenAccess;
  scopes: string[] | null;
}

/** The note to keep after `check` succeeded for a token of `kind` set up for `access`. */
export function tokenInfo(check: TokenCheck, kind: TokenKind, access: TokenAccess): TokenInfo {
  return {
    login: check.viewer.login,
    name: check.viewer.name,
    ...(check.viewer.avatarUrl ? { avatarUrl: check.viewer.avatarUrl } : {}),
    kind,
    access,
    scopes: kind === "fine-grained" ? null : check.scopes,
  };
}

/** One sentence on what the saved token lets the portal do. */
export function abilityText(info: TokenInfo): string {
  if (info.scopes) {
    const acts = info.scopes.includes("repo") || info.scopes.includes("public_repo");
    const teams = info.scopes.some((s) => s === "read:org" || s === "write:org" || s === "admin:org");
    const base = acts ? "Reads and acts on pull requests, issues and checks." : "Reads pull requests, issues and checks. It can't change anything.";
    return teams ? base : `${base} It can't see your organization's teams; add the read:org scope for that.`;
  }
  return info.access === "write"
    ? "Reads pull requests, issues and checks, and can review, merge and rerun checks as you."
    : "Reads pull requests, issues and checks. It can't change anything.";
}

export function kindLabel(kind: TokenKind): string {
  if (kind === "fine-grained") return "Fine-grained token";
  if (kind === "classic") return "Classic token";
  if (kind === "oauth") return "OAuth token";
  return "Token";
}

// The saved token's note, a localStorage value with the same get / set / subscribe trio as the
// token store (github/token.ts).

const INFO_KEY = "strandly.github_token_info";
const listeners = new Set<() => void>();
let cachedRaw: string | null = null;
let cached: TokenInfo | null = null;

function parseInfo(raw: string | null): TokenInfo | null {
  if (!raw) return null;
  try {
    const v = JSON.parse(raw) as Partial<TokenInfo>;
    if (typeof v.login !== "string" || !v.login) return null;
    return {
      login: v.login,
      name: typeof v.name === "string" && v.name ? v.name : v.login,
      ...(typeof v.avatarUrl === "string" && /^https:\/\//.test(v.avatarUrl) ? { avatarUrl: v.avatarUrl } : {}),
      kind: v.kind === "fine-grained" || v.kind === "classic" || v.kind === "oauth" ? v.kind : "unknown",
      access: v.access === "write" ? "write" : "read",
      scopes: Array.isArray(v.scopes) ? v.scopes.filter((s): s is string => typeof s === "string") : null,
    };
  } catch {
    return null;
  }
}

/** The saved note, or null. The same object until the stored value changes. */
export function getTokenInfo(): TokenInfo | null {
  let raw: string | null = null;
  try {
    raw = localStorage.getItem(INFO_KEY);
  } catch {
    return null;
  }
  if (raw !== cachedRaw) {
    cachedRaw = raw;
    cached = parseInfo(raw);
  }
  return cached;
}

/** Save the note, or clear it with null. */
export function setTokenInfo(info: TokenInfo | null): void {
  try {
    if (info) localStorage.setItem(INFO_KEY, JSON.stringify(info));
    else localStorage.removeItem(INFO_KEY);
  } catch {
    // storage unavailable: the note just won't persist this session
  }
  listeners.forEach((l) => l());
}

export function subscribeTokenInfo(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** A checked token: the note to keep about it, or the sentence that says why it can't be used. */
export type CheckResult = { ok: true; info: TokenInfo } | { ok: false; problem: string };

/** Checks a pasted value: its shape here, then whose it is with `check` (GitHub). */
export async function checkToken(raw: string, access: TokenAccess, check: (token: string) => Promise<TokenCheck>): Promise<CheckResult> {
  const token = raw.trim();
  const kind = tokenKind(token);
  const problem = kindProblem(kind);
  if (problem) return { ok: false, problem };
  try {
    return { ok: true, info: tokenInfo(await check(token), kind, access) };
  } catch (e) {
    return { ok: false, problem: checkProblem(e instanceof Error ? e.message : String(e)) };
  }
}
