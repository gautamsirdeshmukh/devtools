/**
 * The chat list's pure logic, shared by the sidebar and the Chats page: which sessions it shows,
 * each one's status line and mark, and the groups they sit in (by repository, by status, or by
 * when). No React, no fetch.
 */
import type { SessionSummary } from "../api/types";
import { buildNeeds, isFailedSession, isFailing, type NeedKind } from "../features/overview/data";
import type { OverviewGitHubFacts } from "../features/overview/github";
import { isItemSession, isOwnedBy, primaryLabel, sortByActivity } from "../features/strandly/filters";
import { itemToSessionId, parseItemInput, parseSessionId } from "../lib/sessionId";

export type Grouping = "repos" | "status" | "recent";

export const GROUPINGS: readonly { value: Grouping; label: string }[] = [
  { value: "repos", label: "Repos" },
  { value: "status", label: "Status" },
  { value: "recent", label: "Recent" },
];

export function isGrouping(value: unknown): value is Grouping {
  return GROUPINGS.some((g) => g.value === value);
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

/** What the list shows: your own chats and every GitHub item's (all chats when nobody is signed in). */
export function listedSessions(sessions: readonly SessionSummary[], login: string | null | undefined): SessionSummary[] {
  return sessions.filter((s) => isItemSession(s.session_id) || !login || isOwnedBy(s.session_id, login));
}

export interface ChatRowModel {
  session: SessionSummary;
  title: string;
  status: RowStatus;
}

export interface ChatGroup {
  /** Unique across groupings, so one collapsed set serves them all. */
  id: string;
  title: string;
  /** The tooltip: a repository's `owner/repo`. */
  help?: string;
  rows: ChatRowModel[];
}

export const CHATS_GROUP = "chats";

const STATUS_SECTIONS: { id: string; title: string; kinds: RowKind[] }[] = [
  { id: "status:needs", title: "Needs you", kinds: ["needs", "failed"] },
  { id: "status:working", title: "Working", kinds: ["working"] },
  { id: "status:waiting", title: "Waiting", kinds: ["waiting"] },
  { id: "status:done", title: "Done", kinds: ["done"] },
];

const RECENT_SECTIONS = [
  { id: "recent:today", title: "Today" },
  { id: "recent:yesterday", title: "Yesterday" },
  { id: "recent:week", title: "Previous 7 days" },
  { id: "recent:earlier", title: "Earlier" },
] as const;

const DAY_MS = 86_400_000;

/** Local midnight of `time`. */
function startOfDay(time: number): number {
  const d = new Date(time);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

function recentSection(lastActivity: string | null | undefined, now: number): (typeof RECENT_SECTIONS)[number]["id"] {
  const t = Date.parse(lastActivity ?? "");
  if (!Number.isFinite(t)) return "recent:earlier";
  const today = startOfDay(now);
  if (t >= today) return "recent:today";
  if (t >= startOfDay(today - 1)) return "recent:yesterday";
  if (t >= today - 7 * DAY_MS) return "recent:week";
  return "recent:earlier";
}

/** The repository a GitHub item's session belongs to: the id's slug, named from its target URL when known. */
function repoOf(session: SessionSummary): { slug: string; repo: string | null } | null {
  const parsed = parseSessionId(session.session_id);
  if (!parsed) return null;
  const item = session.target ? parseItemInput(session.target) : null;
  return { slug: parsed.repoSlug, repo: item?.repo ?? null };
}

const byTitle = (a: ChatGroup, b: ChatGroup) =>
  a.title.localeCompare(b.title, undefined, {
    numeric: true,
    sensitivity: "base",
  }) || a.id.localeCompare(b.id);

function byRepository(rows: ChatRowModel[]): ChatGroup[] {
  const chats: ChatRowModel[] = [];
  const repos = new Map<string, { repo: string | null; rows: ChatRowModel[] }>();
  for (const row of rows) {
    const where = repoOf(row.session);
    if (!where) {
      chats.push(row);
      continue;
    }
    const group = repos.get(where.slug) ?? { repo: null, rows: [] };
    group.repo ??= where.repo;
    group.rows.push(row);
    repos.set(where.slug, group);
  }
  const short = (g: { repo: string | null }, slug: string) => g.repo?.split("/").pop() ?? slug;
  const counts = new Map<string, number>();
  for (const [slug, g] of repos) counts.set(short(g, slug), (counts.get(short(g, slug)) ?? 0) + 1);
  const groups = [...repos].map(([slug, g]): ChatGroup => {
    const name = short(g, slug);
    // Two repositories of one name (in different orgs) keep their owner.
    const title = (counts.get(name) ?? 0) > 1 && g.repo ? g.repo : name;
    return {
      id: `repo:${slug}`,
      title,
      ...(g.repo ? { help: g.repo } : {}),
      rows: g.rows,
    };
  });
  return [...(chats.length ? [{ id: CHATS_GROUP, title: "Chats", rows: chats }] : []), ...groups.sort(byTitle)];
}

/**
 * The list's groups, rows newest first. Repositories are alphabetical after your Chats; status and
 * recency sections keep a fixed order. Empty groups are left out.
 */
export function groupChats(sessions: readonly SessionSummary[], grouping: Grouping, facts: StatusFacts, now: number): ChatGroup[] {
  const rows = sortByActivity([...sessions]).map((session): ChatRowModel => ({
    session,
    title: primaryLabel(session),
    status: rowStatus(session, facts),
  }));
  if (grouping === "repos") return byRepository(rows);
  const sections =
    grouping === "status"
      ? STATUS_SECTIONS.map((s) => ({
          id: s.id,
          title: s.title,
          rows: rows.filter((r) => s.kinds.includes(r.status.kind)),
        }))
      : RECENT_SECTIONS.map((s) => ({
          id: s.id,
          title: s.title,
          rows: rows.filter((r) => recentSection(r.session.last_activity, now) === s.id),
        }));
  return sections.filter((s) => s.rows.length > 0);
}
