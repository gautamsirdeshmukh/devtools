/**
 * The Overview's pure logic: Needs-you items built from sessions, schedules and GitHub facts, their
 * event ids, the dismiss and "you asked Strandly" memory with its expiry and clearing rules, the
 * working-on and done-today rows, the summary sentence and the greeting. No React, no fetch.
 */
import type { Schedule, SessionSummary, ViewingRef } from "../../api/types";
import { pullLink, scheduleLink, sessionLink } from "../../lib/links";
import {
  isPortalSession,
  itemToSessionId,
  parseItemInput,
  portalSessionOwner,
  sanitizeLogin,
  sessionLabel,
  type ParsedItem,
} from "../../lib/sessionId";
import { PERSONALITIES } from "../../ui/personalities";
import { describeSchedule, isCheck } from "../schedules/schedule";
import { isItemSession, isOwnedBy, primaryLabel } from "../strandly/filters";
import type { CheckSummary, MentionFacts, OverviewGitHubFacts, PullFacts } from "./github";

export type NeedKind = "review" | "ci" | "run" | "schedule" | "mention";

/** What a card's button does. `done` is the line the item shows under Working on once it is acted on. */
export type NeedAction =
  | { type: "ask"; label: string; message: string; done: string }
  | { type: "run"; label: string; scheduleId: string; done: string }
  | { type: "open"; label: string; to: string }
  | { type: "external"; label: string; href: string };

export interface NeedItem {
  /** The event id: dismissing or acting on an item covers this event only. */
  id: string;
  kind: NeedKind;
  title: string;
  /** The reason chip. */
  reason: string;
  /** Where it happens: `harness-sdk #2963`, `Your chat`, `Your schedule · Daily at 09:00 (UTC)`. */
  where: string;
  /** One line: Strandly's take when it has one, else plain facts. Backticks mark code. */
  text: string;
  /** True when `text` is Strandly's own summary. */
  take: boolean;
  at: string;
  /** The item's own conversation, where its buttons send. */
  sessionId: string;
  /** The GitHub item, for the chat turn's context. */
  viewing?: ViewingRef;
  primary: NeedAction;
  secondary: NeedAction;
}

/** A compact row under Working on or Done today. */
export interface ActivityRow {
  key: string;
  title: string;
  fact: string;
  at: string;
  sessionId: string;
  /** The conversation's preset personality, for its frog. */
  personality?: string | null;
  /** Steps done of the task's total, when its data reports them. */
  progress?: { done: number; total: number };
}

/** An item you acted on, remembered by event id until its state changes or it expires. */
export interface ActedEntry {
  at: number;
  sessionId: string;
  title: string;
  where: string;
  label: string;
}

export type ActedMap = Record<string, ActedEntry>;
export type DismissedMap = Record<string, number>;

export const ACTED_TTL_MS = 6 * 3_600_000;
/** A launched run takes a moment to show as running; until then an acted entry only expires. */
export const ACTED_GRACE_MS = 2 * 60_000;
/** Dismissed events are forgotten after this; long-lived events (a review request) may come back. */
export const DISMISSED_TTL_MS = 30 * 86_400_000;
/** Failed runs and mentions older than this are not news. */
export const NEEDS_WINDOW_MS = 7 * 86_400_000;
export const TEXT_MAX = 280;

export const ASK = {
  review: "I've been asked to review this PR. What should I look at first?",
  ci: "CI failed on my PR. Why did it fail, and is it my change?",
  retry: "That run failed. Please try again.",
  mention: "I was mentioned here. Summarize the thread for me, and what's being asked of me.",
} as const;

export const ASKED = "You asked Strandly";

// --- Event ids --------------------------------------------------------------------------------------

export const eventId = {
  review: (repo: string, n: number) => `review:${repo}#${n}`,
  ci: (repo: string, n: number, headSha: string) => `ci:${repo}#${n}:${headSha}`,
  run: (sessionId: string, lastActivity: string) => `run:${sessionId}:${lastActivity}`,
  schedule: (jobId: string, lastRunTime: string) => `sched:${jobId}:${lastRunTime}`,
  mention: (repo: string, n: number, mentionedAt: string) => `mention:${repo}#${n}:${mentionedAt}`,
};

// --- Text -------------------------------------------------------------------------------------------

/** Markdown to one plain line: links become their text, emphasis and block markers go, code spans stay. */
export function plainText(md: string | null | undefined): string {
  if (!md) return "";
  return md
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/!\[[^\]]*\]\([^)]*\)/g, "")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/^\s{0,3}(?:#{1,6}|>|[-*+]|\d+\.)\s+/gm, "")
    .replace(/(\*\*|__)(.+?)\1/g, "$2")
    .replace(/(^|[^\w*])\*([^*\n]+)\*(?!\w)/g, "$1$2")
    .replace(/(^|\W)_([^_\n]+)_(?!\w)/g, "$1$2")
    .replace(/\s+/g, " ")
    .trim();
}

/** `text` cut to `max` characters at a word, with an ellipsis. */
export function clip(text: string, max = TEXT_MAX): string {
  if (text.length <= max) return text;
  const cut = text.slice(0, max - 1);
  const space = cut.lastIndexOf(" ");
  return `${(space > max * 0.6 ? cut.slice(0, space) : cut).trimEnd()}…`;
}

const plural = (n: number, word: string) => (n === 1 ? word : `${word}s`);

/** `owner/repo`, 12 → `repo #12`. */
export function shortRef(repo: string, n: number): string {
  return `${repo.split("/").pop() ?? repo} #${n}`;
}

/** "1 of 14 checks failed: test (macos).", "14 of 14 checks pass.", or "" when there are none. */
export function checksSentence(c: CheckSummary | null): string {
  if (!c || c.total === 0) return "";
  if (c.failed > 0) {
    const names = c.failedNames.slice(0, 2).join(", ");
    const more = c.failedNames.length > 2 ? ` and ${c.failedNames.length - 2} more` : "";
    return `${c.failed} of ${c.total} ${plural(c.total, "check")} failed${names ? `: ${names}${more}` : ""}.`;
  }
  if (c.pending > 0) return `${c.pending} of ${c.total} ${plural(c.total, "check")} still running.`;
  return c.total === 1 ? "1 of 1 check passes." : `${c.total} of ${c.total} checks pass.`;
}

export function isFailing(c: CheckSummary | null): boolean {
  return c?.state === "FAILURE" || c?.state === "ERROR";
}

export function isFailedSession(s: SessionSummary | undefined): boolean {
  if (!s) return false;
  return s.last_status === "failed" || (!!s.error && s.last_status !== "running");
}

/** Strandly's own summary of a session, when it has one and it is newer than `after`. */
function takeFrom(session: SessionSummary | undefined, after?: string | null): string | null {
  const summary = plainText(session?.result_summary);
  if (!summary) return null;
  if (after) {
    const seen = Date.parse(session?.last_activity ?? "");
    if (!Number.isFinite(seen) || seen < Date.parse(after)) return null;
  }
  return clip(summary);
}

// --- Where a session happens ------------------------------------------------------------------------

function itemRefOf(s: SessionSummary): ParsedItem | null {
  return s.target ? parseItemInput(s.target) : null;
}

/** The personality's name for a non-default voice, else "". */
function voiceName(id: string | null | undefined): string {
  if (!id || id === "strandly") return "";
  return PERSONALITIES.find((p) => p.id === id)?.name ?? "";
}

/** Where a session happens, from your point of view: `Your chat`, `dana's chat`, `harness-sdk #12`, `Slack`. */
export function whereFor(s: SessionSummary, login: string): string {
  const id = s.session_id;
  if (isPortalSession(id)) {
    const owner = portalSessionOwner(id);
    if (owner && login && owner === sanitizeLogin(login)) return "Your chat";
    return owner && owner !== "anon" ? `${owner}'s chat` : "Chat";
  }
  if (isItemSession(id)) {
    const ref = itemRefOf(s);
    return ref ? shortRef(ref.repo, ref.number) : sessionLabel(id);
  }
  const source = s.trigger_source ?? "";
  if (id.startsWith("sched-") || source.startsWith("scheduled:")) return "Schedule";
  if (id.startsWith("slack-") || source.startsWith("slack:")) return "Slack";
  if (source.startsWith("acp:")) return "Editor";
  return "Chat";
}

// --- Needs you --------------------------------------------------------------------------------------

export interface NeedsInput {
  /** The viewer's GitHub login ("" when unknown). */
  login: string;
  sessions: readonly SessionSummary[];
  schedules: readonly Schedule[];
  /** The schedules API's actor for the viewer (`portal:<sub>`), or null when unknown. */
  scheduleActor: string | null;
  /** Null when GitHub is unavailable (no token, or its read failed). */
  github: OverviewGitHubFacts | null;
  now: number;
}

function viewingOf(repo: string, kind: "pr" | "issue", number: number, url: string): ViewingRef {
  return { type: kind, repo, number, url };
}

function ciItem(pr: PullFacts, sessions: Map<string, SessionSummary>): NeedItem {
  const sessionId = itemToSessionId(pr.repo, "pr", pr.number);
  const take = takeFrom(sessions.get(sessionId), pr.headAt);
  return {
    id: eventId.ci(pr.repo, pr.number, pr.headSha ?? ""),
    kind: "ci",
    title: pr.title,
    reason: "CI failed",
    where: `${shortRef(pr.repo, pr.number)} · your PR`,
    text: take ?? (checksSentence(pr.checks) || "Checks failed on the latest commit."),
    take: !!take,
    at: pr.headAt || pr.updatedAt,
    sessionId,
    viewing: viewingOf(pr.repo, "pr", pr.number, pr.url),
    primary: { type: "ask", label: "Ask Strandly why", message: ASK.ci, done: ASKED },
    secondary: { type: "open", label: "Open PR", to: pullLink(pr.repo, pr.number) },
  };
}

function reviewItem(pr: PullFacts, sessions: Map<string, SessionSummary>): NeedItem {
  const sessionId = itemToSessionId(pr.repo, "pr", pr.number);
  const take = takeFrom(sessions.get(sessionId));
  const facts = [pr.author ? `Opened by @${pr.author}.` : "", checksSentence(pr.checks)].filter(Boolean).join(" ");
  return {
    id: eventId.review(pr.repo, pr.number),
    kind: "review",
    title: pr.title,
    reason: "Your review requested",
    where: shortRef(pr.repo, pr.number),
    text: take ?? (facts || "Waiting for your review."),
    take: !!take,
    at: pr.updatedAt,
    sessionId,
    viewing: viewingOf(pr.repo, "pr", pr.number, pr.url),
    primary: { type: "open", label: "Review changes", to: pullLink(pr.repo, pr.number) },
    secondary: { type: "ask", label: "Ask Strandly", message: ASK.review, done: ASKED },
  };
}

function mentionItem(m: MentionFacts): NeedItem {
  const at = m.mention?.at || m.createdAt;
  const kindWord = m.kind === "pr" ? "pull request" : "issue";
  const text = m.mention?.quote
    ? `“${m.mention.quote}”`
    : `In ${m.author ? `@${m.author}'s` : "an"} ${kindWord}, with ${m.comments} ${plural(m.comments, "comment")}.`;
  return {
    id: eventId.mention(m.repo, m.number, at),
    kind: "mention",
    title: m.title,
    reason: m.mention ? `@${m.mention.by} mentioned you` : "You were mentioned",
    where: shortRef(m.repo, m.number),
    text,
    take: false,
    at,
    sessionId: itemToSessionId(m.repo, m.kind, m.number),
    viewing: viewingOf(m.repo, m.kind, m.number, m.url),
    primary: { type: "ask", label: "Summarize for me", message: ASK.mention, done: ASKED },
    secondary: { type: "external", label: "Open on GitHub", href: m.url },
  };
}

function runItem(s: SessionSummary, login: string): NeedItem {
  const text = plainText(s.error) || plainText(s.result_summary);
  return {
    id: eventId.run(s.session_id, s.last_activity ?? ""),
    kind: "run",
    title: primaryLabel(s),
    reason: "Your run failed",
    where: whereFor(s, login),
    text: clip(text || "The run stopped before it finished."),
    take: false,
    at: s.last_activity ?? "",
    sessionId: s.session_id,
    primary: { type: "ask", label: "Try again", message: ASK.retry, done: `${ASKED} to try again` },
    secondary: { type: "open", label: "Open chat", to: sessionLink(s.session_id) },
  };
}

function scheduleItem(job: Schedule, session: SessionSummary | undefined): NeedItem {
  const run = job.last_run!;
  const launchFailed = run.status === "error";
  const text = plainText(session?.error) || (launchFailed ? "The run didn't start." : "The last run failed.");
  return {
    id: eventId.schedule(job.id, run.time),
    kind: "schedule",
    title: job.name,
    reason: "Last run failed",
    where: `Your schedule · ${describeSchedule(job.expression, job.timezone)}`,
    text: clip(text),
    take: false,
    at: run.time,
    sessionId: run.session_id,
    primary: { type: "run", label: "Run now", scheduleId: job.id, done: "You started a run" },
    secondary: { type: "open", label: "Edit schedule", to: scheduleLink(job.id) },
  };
}

/** A schedule run failed: its launch errored, or the session it ran in failed (the launch status alone says nothing). */
export function scheduleFailed(job: Schedule, sessions: Map<string, SessionSummary>): boolean {
  const run = job.last_run;
  if (!run) return false;
  return run.status === "error" || isFailedSession(sessions.get(run.session_id));
}

const within = (iso: string, now: number, ms: number) => {
  const t = Date.parse(iso);
  return Number.isFinite(t) && now - t <= ms;
};

/**
 * Every open Needs-you item, newest first, before dismiss and acted filtering. A GitHub item gets
 * one card: failing checks on your PR, else your review request, else a mention.
 */
export function buildNeeds(input: NeedsInput): NeedItem[] {
  const { login, github, now } = input;
  const sessions = new Map(input.sessions.map((s) => [s.session_id, s]));
  const items: NeedItem[] = [];
  const seenThreads = new Set<string>();
  const add = (repo: string, n: number, item: NeedItem) => {
    const key = `${repo.toLowerCase()}#${n}`;
    if (seenThreads.has(key)) return;
    seenThreads.add(key);
    items.push(item);
  };
  if (github && login) {
    for (const pr of github.mine) if (pr.headSha && isFailing(pr.checks)) add(pr.repo, pr.number, ciItem(pr, sessions));
    for (const pr of github.reviews) add(pr.repo, pr.number, reviewItem(pr, sessions));
    for (const m of github.mentions) {
      if (m.replied || !within(m.mention?.at || m.createdAt, now, NEEDS_WINDOW_MS)) continue;
      add(m.repo, m.number, mentionItem(m));
    }
  }
  const scheduleSessions = new Set<string>();
  if (input.scheduleActor) {
    for (const job of input.schedules) {
      if (job.created_by.actor !== input.scheduleActor || isCheck(job) || !scheduleFailed(job, sessions)) continue;
      scheduleSessions.add(job.last_run!.session_id);
      items.push(scheduleItem(job, sessions.get(job.last_run!.session_id)));
    }
  }
  if (login) {
    for (const s of input.sessions) {
      if (scheduleSessions.has(s.session_id) || !isOwnedBy(s.session_id, login) || !isFailedSession(s)) continue;
      if (!within(s.last_activity ?? "", now, NEEDS_WINDOW_MS)) continue;
      items.push(runItem(s, login));
    }
  }
  return items.sort((a, b) => (Date.parse(b.at) || 0) - (Date.parse(a.at) || 0));
}

/** The items to show: neither dismissed nor acted on. */
export function visibleNeeds(all: readonly NeedItem[], dismissed: DismissedMap, acted: ActedMap): NeedItem[] {
  return all.filter((n) => !(n.id in dismissed) && !(n.id in acted));
}

// --- Memory: dismissed and acted --------------------------------------------------------------------

/** A stored dismissed map, tolerant of anything malformed. */
export function parseDismissed(raw: unknown): DismissedMap {
  const out: DismissedMap = {};
  if (!raw || typeof raw !== "object") return out;
  for (const [k, v] of Object.entries(raw as Record<string, unknown>)) if (typeof v === "number" && Number.isFinite(v)) out[k] = v;
  return out;
}

/** A stored acted map, tolerant of anything malformed. */
export function parseActed(raw: unknown): ActedMap {
  const out: ActedMap = {};
  if (!raw || typeof raw !== "object") return out;
  for (const [k, v] of Object.entries(raw as Record<string, unknown>)) {
    const e = v as Partial<ActedEntry> | null;
    if (!e || typeof e.at !== "number" || typeof e.sessionId !== "string") continue;
    out[k] = {
      at: e.at,
      sessionId: e.sessionId,
      title: typeof e.title === "string" ? e.title : "",
      where: typeof e.where === "string" ? e.where : "",
      label: typeof e.label === "string" ? e.label : ASKED,
    };
  }
  return out;
}

export function pruneDismissed(dismissed: DismissedMap, now: number): DismissedMap {
  return Object.fromEntries(Object.entries(dismissed).filter(([, at]) => now - at < DISMISSED_TTL_MS));
}

/**
 * Acted entries that still apply. An entry clears when it expires, or (after a short grace) when
 * its event is gone and its conversation is no longer running: the review was submitted, checks
 * pass, a retry finished. A retry that fails again is a new event, so it returns on its own.
 */
export function pruneActed(acted: ActedMap, now: number, all?: readonly NeedItem[], sessions?: readonly SessionSummary[]): ActedMap {
  const open = all ? new Set(all.map((n) => n.id)) : null;
  const running = new Set((sessions ?? []).filter((s) => s.last_status === "running").map((s) => s.session_id));
  return Object.fromEntries(
    Object.entries(acted).filter(([id, e]) => {
      if (now - e.at >= ACTED_TTL_MS) return false;
      if (!open || now - e.at < ACTED_GRACE_MS) return true;
      return open.has(id) || running.has(e.sessionId);
    }),
  );
}

/** The entry to remember once an item's action was accepted. */
export function actedEntry(item: NeedItem, action: Extract<NeedAction, { done: string }>, now: number, sessionId = item.sessionId): ActedEntry {
  return { at: now, sessionId, title: item.title, where: item.where, label: action.done };
}

/** A launch's answer: accepted, busy (a turn is already running there), or failed. */
export function launchOutcome(kind: "chat" | "schedule", status: string): "acted" | "busy" | "failed" {
  if (kind === "chat") return status === "rejected" ? "busy" : "acted";
  if (status === "busy") return "busy";
  return status === "error" ? "failed" : "acted";
}

// --- Working on and done today ----------------------------------------------------------------------

export interface ActivityInput {
  login: string;
  sessions: readonly SessionSummary[];
  /** Every open item (before filtering), for titles; `visible` are those on screen. */
  all: readonly NeedItem[];
  visible: readonly NeedItem[];
  /** Already pruned with {@link pruneActed}. */
  acted: ActedMap;
  github: OverviewGitHubFacts | null;
  now: number;
}

export interface Activity {
  working: ActivityRow[];
  done: ActivityRow[];
}

function knownTitles(input: ActivityInput): Map<string, string> {
  const titles = new Map<string, string>();
  for (const pr of [...(input.github?.reviews ?? []), ...(input.github?.mine ?? [])]) titles.set(itemToSessionId(pr.repo, "pr", pr.number), pr.title);
  for (const m of input.github?.mentions ?? []) titles.set(itemToSessionId(m.repo, m.kind, m.number), m.title);
  for (const n of input.all) if (n.kind !== "run" && n.kind !== "schedule") titles.set(n.sessionId, n.title);
  return titles;
}

function sessionRow(s: SessionSummary, input: ActivityInput, titles: Map<string, string>, status: "working" | "done"): ActivityRow {
  const where = whereFor(s, input.login);
  const title = s.title?.trim() || titles.get(s.session_id) || (isItemSession(s.session_id) ? where : primaryLabel(s));
  const voice = voiceName(s.personality);
  const artifact = s.artifact;
  const lead =
    status === "done" ? clip(plainText(s.result_summary || artifact?.summary).replace(/`/g, ""), 140) : clip(artifact?.step ?? "", 80);
  const fact = [lead, title === where ? "" : where, voice].filter(Boolean).join(" · ");
  const progress = status === "working" && artifact?.progress?.total ? artifact.progress : undefined;
  return { key: s.session_id, title, fact, at: s.last_activity ?? "", sessionId: s.session_id, personality: s.personality, ...(progress ? { progress } : {}) };
}

const sameDay = (a: number, b: number) => new Date(a).toDateString() === new Date(b).toDateString();
const newestFirst = (a: ActivityRow, b: ActivityRow) => (Date.parse(b.at) || 0) - (Date.parse(a.at) || 0);

/**
 * Working on: the items you acted on, then every running conversation. Done today: conversations
 * that completed today, minus any that already show above as a Needs-you card or a working row.
 */
export function buildActivity(input: ActivityInput): Activity {
  const titles = knownTitles(input);
  const working: ActivityRow[] = Object.entries(input.acted).map(([id, e]) => ({
    key: `acted:${id}`,
    title: e.title,
    fact: [e.label, e.where].filter(Boolean).join(" · "),
    at: new Date(e.at).toISOString(),
    sessionId: e.sessionId,
  }));
  const shown = new Set(working.map((r) => r.sessionId));
  for (const s of input.sessions) {
    if (s.last_status !== "running" || shown.has(s.session_id)) continue;
    shown.add(s.session_id);
    working.push(sessionRow(s, input, titles, "working"));
  }
  for (const n of input.visible) shown.add(n.sessionId);
  const done = input.sessions
    .filter((s) => s.last_status === "completed" && !shown.has(s.session_id) && sameDay(Date.parse(s.last_activity ?? ""), input.now))
    .map((s) => sessionRow(s, input, titles, "done"));
  return { working: working.sort(newestFirst), done: done.sort(newestFirst) };
}

// --- Header -----------------------------------------------------------------------------------------

/** "5 things need you. Strandly is working on 2 more." */
export function summarySentence(needs: number, working: number): string {
  const head = needs === 0 ? "Nothing needs you right now." : `${needs} ${needs === 1 ? "thing needs" : "things need"} you.`;
  if (working === 0) return head;
  return `${head} Strandly is working on ${working} ${needs === 0 ? plural(working, "thing") : "more"}.`;
}

export function greeting(hour: number): string {
  if (hour >= 5 && hour < 12) return "Good morning";
  if (hour >= 12 && hour < 18) return "Good afternoon";
  return "Good evening";
}

/** The first word of the viewer's display name, or null when there is only a login (or nothing). */
export function firstName(user: { login: string; name: string }): string | null {
  if (!user.login) return null;
  const name = user.name.replace(/\([^)]*\)/g, "").trim();
  if (!name || name.toLowerCase() === user.login.toLowerCase()) return null;
  return name.split(/\s+/)[0] || null;
}

/** A greeting name from a sign-in email's local part ("sam.rivera@x" is "Sam"), or null. */
export function nameFromEmail(email: string | null | undefined): string | null {
  const word = email?.split("@")[0]?.split(/[._+-]/)[0] ?? "";
  return /^[a-z]/i.test(word) ? word[0].toUpperCase() + word.slice(1) : null;
}

/** The schedules API's actor for a signed-in portal user: `portal:` and their Cognito `sub`. */
export function portalActor(identity: { sub: string } | null | undefined): string | null {
  return identity?.sub ? `portal:${identity.sub}` : null;
}
