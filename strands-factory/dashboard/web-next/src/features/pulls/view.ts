/**
 * Pure view logic for the GitHub section (pull requests and issues): which tag a row shows, how a
 * check reads, where Strandly's review findings sit in a diff, and how a failed read is told apart
 * from the demo client's "no token" answer. No React, no I/O.
 */
import { MOCK_UNAVAILABLE } from "../../github/types";
import { AGENT_LOGIN } from "../../lib/team";
import type { Finding, Verdict } from "../../types/workProduct";
import type { CheckContext, CiState, PullState, ReviewDecision, Reviewer, ReviewState } from "./data";
import type { DiffLine } from "./diff";

/** A tag's color family. Every tag also carries its words, so status never rests on color alone. */
export type Tone = "plain" | "needs" | "failed" | "running" | "done";

export interface TagSpec {
  tone: Tone;
  label: string;
}

/** The message of a rejected read. */
export function errorText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/**
 * True when a GraphQL error means "no such item": GitHub pairs a null issue, pull request or
 * repository with "Could not resolve to …".
 */
export function isNotFoundError(message: string): boolean {
  return /could not resolve to an? (issue|pullrequest|pull request|repository)\b/i.test(message);
}

/** True when a read failed only because the demo client has no GitHub data (no token saved). */
export function isMockUnavailable(e: unknown): boolean {
  return errorText(e) === MOCK_UNAVAILABLE;
}

/** What to say when GitHub rejected the saved token: its own words, unless it only said 401. */
export function tokenProblem(tokenError: string): string {
  if (/\b401\b|bad credentials/i.test(tokenError)) return "GitHub says the saved token is invalid. It may have expired or been revoked.";
  return tokenError;
}

/** True when `login` is the deployment's agent account (its GitHub App form `name[bot]` too). */
export function isAgentLogin(login: string | null | undefined): boolean {
  if (!login || !AGENT_LOGIN) return false;
  const l = login.toLowerCase();
  const agent = AGENT_LOGIN.toLowerCase();
  return l === agent || l === `${agent}[bot]`;
}

/** How a person reads in a meta line: "you" for the viewer, "Strandly" for the agent, else the login. */
export function personKind(login: string | null | undefined, viewer: string | null | undefined): "you" | "agent" | "other" {
  if (login && viewer && login.toLowerCase() === viewer.toLowerCase()) return "you";
  return isAgentLogin(login) ? "agent" : "other";
}

/** The one tag a PR row shows: draft, failing checks, then the review decision. */
export function pullRowTag(row: { isDraft: boolean; ci: CiState; reviewDecision: ReviewDecision }): TagSpec | null {
  if (row.isDraft) return { tone: "plain", label: "Draft" };
  if (row.ci === "failure") return { tone: "failed", label: "Checks failed" };
  switch (row.reviewDecision) {
    case "CHANGES_REQUESTED":
      return { tone: "plain", label: "Changes requested" };
    case "APPROVED":
      return { tone: "done", label: "Approved" };
    case "REVIEW_REQUIRED":
      return { tone: "plain", label: "Needs review" };
    default:
      return null;
  }
}

/** A PR's combined CI state as a status mark and its accessible name. */
export function ciMark(ci: CiState): { status: "done" | "failed" | "running" | "none"; label: string } {
  switch (ci) {
    case "success":
      return { status: "done", label: "Checks passed" };
    case "failure":
      return { status: "failed", label: "Checks failed" };
    case "pending":
      return { status: "running", label: "Checks running" };
    default:
      return { status: "none", label: "No checks" };
  }
}

/** A PR's combined CI state as a header tag, or null when no checks report. */
export function ciTag(ci: CiState): TagSpec | null {
  if (ci === "success") return { tone: "done", label: "Checks passed" };
  if (ci === "failure") return { tone: "failed", label: "Checks failed" };
  if (ci === "pending") return { tone: "running", label: "Checks running" };
  return null;
}

export function pullStateTag(state: PullState): TagSpec {
  switch (state) {
    case "merged":
      return { tone: "done", label: "Merged" };
    case "closed":
      return { tone: "plain", label: "Closed" };
    case "draft":
      return { tone: "plain", label: "Draft" };
    default:
      return { tone: "done", label: "Open" };
  }
}

export function decisionTag(decision: ReviewDecision): TagSpec | null {
  if (decision === "APPROVED") return { tone: "done", label: "Approved" };
  if (decision === "CHANGES_REQUESTED") return { tone: "failed", label: "Changes requested" };
  if (decision === "REVIEW_REQUIRED") return { tone: "needs", label: "Review required" };
  return null;
}

export function reviewStateTag(state: ReviewState | "REQUESTED"): TagSpec {
  switch (state) {
    case "APPROVED":
      return { tone: "done", label: "Approved" };
    case "CHANGES_REQUESTED":
      return { tone: "failed", label: "Changes requested" };
    case "COMMENTED":
      return { tone: "plain", label: "Commented" };
    case "DISMISSED":
      return { tone: "plain", label: "Dismissed" };
    case "REQUESTED":
      return { tone: "needs", label: "Requested" };
    default:
      return { tone: "plain", label: "Pending" };
  }
}

/** A changed file's status as a tag; plain modifications get none. */
export function fileStatusTag(status: string): TagSpec | null {
  switch (status) {
    case "added":
      return { tone: "done", label: "Added" };
    case "copied":
      return { tone: "plain", label: "Copied" };
    case "removed":
      return { tone: "failed", label: "Removed" };
    case "renamed":
      return { tone: "plain", label: "Renamed" };
    default:
      return null;
  }
}

const REVIEW_GROUPS: { state: ReviewState | "REQUESTED"; label: string }[] = [
  { state: "CHANGES_REQUESTED", label: "Changes requested by" },
  { state: "APPROVED", label: "Approved by" },
  { state: "REQUESTED", label: "Waiting on" },
  { state: "COMMENTED", label: "Comments from" },
];

/**
 * Reviewers grouped by where their review stands, in words ("Approved by dana"), so the header
 * reads as one quiet line. The viewer reads "you"; requested teams wait with the people.
 */
export function reviewerGroups(
  reviewers: readonly Reviewer[],
  teamRequests: readonly string[],
  viewer: string | null | undefined,
): { label: string; names: string[] }[] {
  const name = (login: string) => (personKind(login, viewer) === "you" ? "you" : login);
  return REVIEW_GROUPS.map(({ state, label }) => ({
    label,
    names: [...reviewers.filter((r) => r.state === state).map((r) => name(r.login)), ...(state === "REQUESTED" ? teamRequests : [])],
  })).filter((g) => g.names.length > 0);
}

/** One check's normalized status word (see `checkStatus` in data.ts) as a mark status. */
export function checkTone(status: string): "done" | "failed" | "running" | "none" {
  switch (status) {
    case "success":
      return "done";
    case "failure":
    case "error":
    case "timed_out":
    case "action_required":
    case "startup_failure":
      return "failed";
    case "pending":
    case "expected":
    case "in_progress":
    case "queued":
      return "running";
    default:
      return "none";
  }
}

/** A check's status in words ("Passed", "Failed", "Running", "Skipped"). */
export function checkWord(status: string): string {
  switch (checkTone(status)) {
    case "done":
      return "Passed";
    case "failed":
      return status === "failure" ? "Failed" : capitalize(status.replace(/_/g, " "));
    case "running":
      return status === "queued" ? "Queued" : "Running";
    default:
      return capitalize(status.replace(/_/g, " "));
  }
}

export interface CheckSummary {
  total: number;
  passed: number;
  failed: number;
  running: number;
  other: number;
}

export function summarizeChecks(checks: readonly CheckContext[]): CheckSummary {
  const s: CheckSummary = { total: checks.length, passed: 0, failed: 0, running: 0, other: 0 };
  for (const c of checks) {
    const t = checkTone(c.status);
    if (t === "done") s.passed++;
    else if (t === "failed") s.failed++;
    else if (t === "running") s.running++;
    else s.other++;
  }
  return s;
}

/** The summary as one line: "12 passed, 1 failed, 1 running". */
export function checkSummaryText(s: CheckSummary): string {
  const parts: string[] = [];
  if (s.failed) parts.push(`${s.failed} failed`);
  if (s.running) parts.push(`${s.running} running`);
  if (s.passed) parts.push(`${s.passed} passed`);
  if (s.other) parts.push(`${s.other} skipped or neutral`);
  return parts.join(", ");
}

const CHECK_ORDER = { failed: 0, running: 1, none: 2, done: 3 } as const;

/** Failures first, then running, then the rest, then passes; the API's order within each group. */
export function sortChecks(checks: readonly CheckContext[]): CheckContext[] {
  return checks
    .map((c, i) => ({ c, i }))
    .sort((a, b) => CHECK_ORDER[checkTone(a.c.status)] - CHECK_ORDER[checkTone(b.c.status)] || a.i - b.i)
    .map((x) => x.c);
}

/** Findings a reviewer should see: the ones Strandly did not suppress. */
export function visibleFindings(findings: readonly Finding[] | undefined): Finding[] {
  return (findings ?? []).filter((f) => !f.suppressed);
}

export function findingTag(tier: Finding["tier"]): TagSpec {
  if (tier === "block") return { tone: "failed", label: "Blocking" };
  if (tier === "should-fix") return { tone: "needs", label: "Should fix" };
  return { tone: "plain", label: "Nit" };
}

/**
 * Where a file's findings sit in its diff: under the line whose new-side number matches, keyed by
 * the line's index in `lines`. Findings on lines the diff does not show come back as `unplaced`.
 */
export function placeFindings(
  lines: readonly DiffLine[],
  findings: readonly Finding[],
  path: string,
): { byIndex: Map<number, Finding[]>; unplaced: Finding[] } {
  const byIndex = new Map<number, Finding[]>();
  const unplaced: Finding[] = [];
  const indexOfNew = new Map<number, number>();
  lines.forEach((l, i) => {
    if (l.type !== "hunk" && l.newNo !== undefined) indexOfNew.set(l.newNo, i);
  });
  for (const f of findings) {
    if (f.file !== path) continue;
    const i = indexOfNew.get(f.line);
    if (i === undefined) unplaced.push(f);
    else byIndex.set(i, [...(byIndex.get(i) ?? []), f]);
  }
  return { byIndex, unplaced };
}

/** A work product verdict in words: "changes-requested" reads "Changes requested". */
export function verdictLabel(verdict: Verdict): string {
  return capitalize(String(verdict).replace(/-/g, " "));
}

export function verdictTone(verdict: Verdict): Tone {
  switch (verdict) {
    case "approve":
    case "accept":
    case "confirmed-bug":
      return "done";
    case "changes-requested":
    case "reject":
    case "escalate":
      return "failed";
    case "needs-info":
    case "defer":
      return "needs";
    default:
      return "plain";
  }
}

/** A stable hue (0 to 359) for a login, so a person's initial keeps its color everywhere. */
export function hueFor(login: string): number {
  let h = 0;
  for (const ch of login.toLowerCase()) h = (h * 31 + ch.charCodeAt(0)) % 360;
  return h;
}

/** Relative time in words for conversation entries: "just now", "8 minutes ago", "3 days ago". */
export function longTimeAgo(iso: string | undefined, now = Date.now()): string {
  if (!iso) return "";
  const ms = now - Date.parse(iso);
  if (!Number.isFinite(ms)) return "";
  const min = Math.round(ms / 60_000);
  if (min < 1) return "just now";
  if (min < 60) return `${plural(min, "minute")} ago`;
  const hr = Math.round(min / 60);
  if (hr < 24) return `${plural(hr, "hour")} ago`;
  const day = Math.round(hr / 24);
  if (day < 30) return `${plural(day, "day")} ago`;
  return `on ${new Date(iso).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" })}`;
}

/** "1 comment", "4 comments". */
export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}

function capitalize(s: string): string {
  return s ? s[0].toUpperCase() + s.slice(1) : s;
}
