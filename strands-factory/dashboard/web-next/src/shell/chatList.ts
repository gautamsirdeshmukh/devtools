/**
 * The session list's pure logic, shared by the sidebar and the Chats page: which sessions it shows
 * (whose, and from where), each one's status line and mark, and the status groups they sit in.
 * No React, no fetch.
 */
import type { SessionSummary } from "../api/types";
import { buildNeeds, isFailedSession, isFailing, type NeedKind } from "../features/overview/data";
import type { OverviewGitHubFacts } from "../features/overview/github";
import { isItemSession, isOwnedBy, primaryLabel, sortByActivity } from "../features/strandly/filters";
import { isPortalSession, itemToSessionId } from "../lib/sessionId";

/** Where a session came from. `other` (the CLI, an editor) shows only under All. */
export type SessionSource = "portal" | "slack" | "github" | "schedules" | "other";

export interface SessionFilter {
  show: "mine" | "everyone";
  source: "all" | Exclude<SessionSource, "other">;
}

export const DEFAULT_FILTER: SessionFilter = { show: "mine", source: "all" };

export const SHOW_OPTIONS: readonly { value: SessionFilter["show"]; label: string }[] = [
  { value: "mine", label: "Mine" },
  { value: "everyone", label: "Everyone" },
];

export const SOURCE_OPTIONS: readonly { value: SessionFilter["source"]; label: string }[] = [
  { value: "all", label: "All" },
  { value: "portal", label: "Portal" },
  { value: "slack", label: "Slack" },
  { value: "github", label: "GitHub" },
  { value: "schedules", label: "Schedules" },
];

/** A stored filter, with anything unknown back at its default. */
export function parseFilter(value: unknown): SessionFilter {
  const v = (value ?? {}) as Partial<Record<keyof SessionFilter, unknown>>;
  return {
    show: SHOW_OPTIONS.find((o) => o.value === v.show)?.value ?? DEFAULT_FILTER.show,
    source: SOURCE_OPTIONS.find((o) => o.value === v.source)?.value ?? DEFAULT_FILTER.source,
  };
}

export function isDefaultFilter(filter: SessionFilter): boolean {
  return filter.show === DEFAULT_FILTER.show && filter.source === DEFAULT_FILTER.source;
}

/** The id's prefix names the surface that keyed the session; the latest run's trigger names the rest. */
export function sourceOf(session: SessionSummary): SessionSource {
  const id = session.session_id;
  const trigger = session.trigger_source ?? "";
  if (isItemSession(id)) return "github";
  if (id.startsWith("sched-") || trigger.startsWith("scheduled:")) return "schedules";
  if (id.startsWith("slack-") || trigger.startsWith("slack:")) return "slack";
  if (isPortalSession(id) || trigger.startsWith("portal:")) return "portal";
  return "other";
}

/** The row's mark: a spinner, an amber dot, a red dot, a check, or a quiet dot. */
export type RowKind = "working" | "needs" | "failed" | "done" | "waiting";

export interface RowStatus {
  kind: RowKind;
  /** The status line under the title. */
  label: string;
}

/** What the session list alone can't say: the Overview's Needs-you items and your open PRs. */
export interface StatusFacts {
  needs: ReadonlyMap<string, NeedKind>;
  /** Sessions of your open PRs whose checks aren't failing. */
  inReview: ReadonlySet<string>;
}

export const NO_FACTS: StatusFacts = { needs: new Map(), inReview: new Set() };

const NEED_LABEL: Partial<Record<NeedKind, string>> = {
  review: "Ready for review",
  ci: "Checks failing",
  mention: "Mentioned you",
};

/** The facts for {@link rowStatus}, by the Overview's own Needs-you rules (schedules aside). */
export function statusFacts(input: {
  login: string;
  sessions: readonly SessionSummary[];
  github: OverviewGitHubFacts | null;
  now: number;
}): StatusFacts {
  const needs = new Map<string, NeedKind>();
  for (const n of buildNeeds({ ...input, schedules: [], scheduleActor: null })) if (!needs.has(n.sessionId)) needs.set(n.sessionId, n.kind);
  const inReview = new Set(
    (input.github?.mine ?? []).filter((pr) => !isFailing(pr.checks)).map((pr) => itemToSessionId(pr.repo, "pr", pr.number)),
  );
  return { needs, inReview };
}

/** A session's status: running first, then what needs you, a failure, then how it rests. */
export function rowStatus(session: SessionSummary, facts: StatusFacts = NO_FACTS): RowStatus {
  if (session.last_status === "running") return { kind: "working", label: "Working" };
  const need = facts.needs.get(session.session_id);
  const needLabel = need ? NEED_LABEL[need] : undefined;
  if (needLabel) return { kind: "needs", label: needLabel };
  if (isFailedSession(session)) return { kind: "failed", label: "Something went wrong" };
  if (facts.inReview.has(session.session_id)) return { kind: "waiting", label: "In review" };
  if (session.last_status === "completed") return { kind: "done", label: "Done" };
  if (session.last_status === "cancelled") return { kind: "waiting", label: "Stopped" };
  return { kind: "waiting", label: "Waiting" };
}

/** Your sessions: your own chats and every GitHub item's (all of them when nobody is signed in). */
export function listedSessions(sessions: readonly SessionSummary[], login: string | null | undefined): SessionSummary[] {
  return sessions.filter((s) => isItemSession(s.session_id) || !login || isOwnedBy(s.session_id, login));
}

/** The sessions the filter keeps. */
export function filteredSessions(sessions: readonly SessionSummary[], filter: SessionFilter, login: string | null | undefined): SessionSummary[] {
  const shown = filter.show === "mine" ? listedSessions(sessions, login) : [...sessions];
  return filter.source === "all" ? shown : shown.filter((s) => sourceOf(s) === filter.source);
}

export interface ChatRowModel {
  session: SessionSummary;
  title: string;
  status: RowStatus;
}

export interface ChatGroup {
  /** Stable, so a collapsed group stays collapsed. */
  id: string;
  title: string;
  rows: ChatRowModel[];
}

const STATUS_SECTIONS: { id: string; title: string; kinds: RowKind[] }[] = [
  { id: "status:needs", title: "Needs you", kinds: ["needs", "failed"] },
  { id: "status:working", title: "Working", kinds: ["working"] },
  { id: "status:waiting", title: "Waiting", kinds: ["waiting"] },
  { id: "status:done", title: "Done", kinds: ["done"] },
];

/** The list's status groups in a fixed order, rows newest first. Empty groups are left out. */
export function groupChats(sessions: readonly SessionSummary[], facts: StatusFacts): ChatGroup[] {
  const rows = sortByActivity([...sessions]).map((session): ChatRowModel => ({
    session,
    title: primaryLabel(session),
    status: rowStatus(session, facts),
  }));
  return STATUS_SECTIONS.map((s) => ({ id: s.id, title: s.title, rows: rows.filter((r) => s.kinds.includes(r.status.kind)) })).filter(
    (s) => s.rows.length > 0,
  );
}
