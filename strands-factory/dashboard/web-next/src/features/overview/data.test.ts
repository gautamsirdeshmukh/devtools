import { describe, expect, it } from "vitest";
import type { Schedule, SessionSummary } from "../../api/types";
import { itemToSessionId } from "../../lib/sessionId";
import {
  ACTED_GRACE_MS,
  ACTED_TTL_MS,
  ASK,
  ASKED,
  DISMISSED_TTL_MS,
  actedEntry,
  buildActivity,
  buildNeeds,
  checksSentence,
  clip,
  eventId,
  firstName,
  greeting,
  launchOutcome,
  parseActed,
  parseDismissed,
  plainText,
  portalActor,
  pruneActed,
  pruneDismissed,
  summarySentence,
  visibleNeeds,
  whereFor,
  type NeedsInput,
} from "./data";
import type { CheckSummary, MentionFacts, OverviewGitHubFacts, PullFacts } from "./github";

const NOW = Date.parse("2030-01-08T15:00:00Z");
const ago = (min: number) => new Date(NOW - min * 60_000).toISOString();
const ME = "sam";
const ACTOR = "portal:11111111-2222-3333-4444-555555555555";
const mine = (suffix: string) => `portal-sam-20300108-${suffix}`;

const session = (s: Partial<SessionSummary> & { session_id: string }): SessionSummary => ({
  runs: 1,
  tokens_total: 0,
  last_activity: ago(10),
  last_status: "completed",
  ...s,
});

const checks = (c: Partial<CheckSummary>): CheckSummary => ({ state: "SUCCESS", total: 14, failed: 0, pending: 0, failedNames: [], ...c });

const pr = (n: number, p: Partial<PullFacts> = {}): PullFacts => ({
  repo: "acme/app",
  number: n,
  title: `PR ${n}`,
  url: `https://github.com/acme/app/pull/${n}`,
  updatedAt: ago(30),
  author: "dana",
  headSha: `sha${n}`,
  headAt: ago(40),
  checks: checks({}),
  ...p,
});

const mention = (n: number, m: Partial<MentionFacts> = {}): MentionFacts => ({
  repo: "acme/app",
  number: n,
  kind: "issue",
  title: `Issue ${n}`,
  url: `https://github.com/acme/app/issues/${n}`,
  createdAt: ago(60 * 24 * 20),
  updatedAt: ago(60),
  author: "priya",
  comments: 4,
  mention: { by: "priya", at: ago(60), quote: "Would you own transport?" },
  replied: false,
  ...m,
});

const job = (j: Partial<Schedule> = {}): Schedule => ({
  id: "deps",
  name: "Weekly dependency report",
  kind: "recurring",
  expression: "cron(0 9 ? * MON *)",
  timezone: "UTC",
  prompt: "p",
  skill: null,
  session_mode: "daily",
  notify: null,
  status: "active",
  enabled: true,
  starts_at: null,
  expires_at: null,
  version: 1,
  created_by: { actor: ACTOR, surface: "dashboard" },
  updated_by: { actor: ACTOR, surface: "dashboard" },
  created_at: ago(9999),
  updated_at: ago(9999),
  last_run: { time: ago(180), status: "dispatched", session_id: "sched-deps-20300108", trigger: "schedule" },
  sync_state: "synced",
  sync_error: null,
  next_runs: [],
  ...j,
});

const github = (g: Partial<OverviewGitHubFacts> = {}): OverviewGitHubFacts => ({ reviews: [], mine: [], mentions: [], ...g });

const input = (i: Partial<NeedsInput> = {}): NeedsInput => ({
  login: ME,
  sessions: [],
  schedules: [],
  scheduleActor: ACTOR,
  github: github(),
  now: NOW,
  ...i,
});

describe("buildNeeds: GitHub", () => {
  it("raises your PR when its head commit's checks fail, with facts when Strandly has no take", () => {
    const failing = pr(7, { checks: checks({ state: "FAILURE", failed: 1, failedNames: ["test (macos)"] }) });
    const [item, ...rest] = buildNeeds(input({ github: github({ mine: [failing, pr(8)] }) }));
    expect(rest).toEqual([]);
    expect(item).toMatchObject({
      id: "ci:acme/app#7:sha7",
      kind: "ci",
      reason: "CI failed",
      where: "app #7 · your PR",
      text: "1 of 14 checks failed: test (macos).",
      take: false,
      sessionId: itemToSessionId("acme/app", "pr", 7),
      viewing: { type: "pr", repo: "acme/app", number: 7 },
      primary: { type: "ask", label: "Ask Strandly why", message: ASK.ci },
      secondary: { type: "open", label: "Open PR", to: "/pulls/acme/app/7" },
    });
  });

  it("counts ERROR rollups as failing too", () => {
    expect(buildNeeds(input({ github: github({ mine: [pr(7, { checks: checks({ state: "ERROR" }) })] }) }))).toHaveLength(1);
  });

  it("uses Strandly's take on checks only when it is newer than the head commit", () => {
    const failing = pr(7, { headAt: ago(40), checks: checks({ state: "FAILURE", failed: 1 }) });
    const take = (minutesAgo: number) =>
      session({ session_id: itemToSessionId("acme/app", "pr", 7), last_activity: ago(minutesAgo), result_summary: "It's **flaky**, not [your change](https://x)." });
    const fresh = buildNeeds(input({ sessions: [take(30)], github: github({ mine: [failing] }) }))[0];
    expect(fresh).toMatchObject({ text: "It's flaky, not your change.", take: true });
    const stale = buildNeeds(input({ sessions: [take(50)], github: github({ mine: [failing] }) }))[0];
    expect(stale).toMatchObject({ text: "1 of 14 checks failed.", take: false });
  });

  it("raises review requests with Strandly's take, else the author and checks", () => {
    const withTake = session({ session_id: itemToSessionId("acme/app", "pr", 3), result_summary: "Small, safe fix." });
    const [a, b] = buildNeeds(input({ sessions: [withTake], github: github({ reviews: [pr(3, { updatedAt: ago(5) }), pr(4)] }) }));
    expect(a).toMatchObject({ id: "review:acme/app#3", text: "Small, safe fix.", take: true, reason: "Your review requested" });
    expect(a.primary).toEqual({ type: "open", label: "Review changes", to: "/pulls/acme/app/3" });
    expect(a.secondary).toMatchObject({ type: "ask", label: "Ask Strandly", message: ASK.review });
    expect(b).toMatchObject({ id: "review:acme/app#4", text: "Opened by @dana. 14 of 14 checks pass.", take: false });
  });

  it("raises recent mentions you have not answered", () => {
    const items = buildNeeds(
      input({
        github: github({
          mentions: [
            mention(1),
            mention(2, { replied: true }),
            mention(3, { mention: { by: "priya", at: ago(60 * 24 * 8), quote: "old" } }),
            mention(4, { mention: null, createdAt: ago(60 * 24 * 2) }),
            mention(5, { mention: null }),
          ],
        }),
      }),
    );
    expect(items.map((i) => i.id)).toEqual([`mention:acme/app#1:${ago(60)}`, `mention:acme/app#4:${ago(60 * 24 * 2)}`]);
    expect(items[0]).toMatchObject({ reason: "@priya mentioned you", text: "“Would you own transport?”", secondary: { type: "external", href: "https://github.com/acme/app/issues/1" } });
    expect(items[1]).toMatchObject({ reason: "You were mentioned", text: "In @priya's issue, with 4 comments." });
  });

  it("gives one card per thread: failing checks, then review, then mention", () => {
    const failing = pr(7, { checks: checks({ state: "FAILURE" }) });
    const items = buildNeeds(input({ github: github({ mine: [failing], reviews: [pr(7)], mentions: [mention(7, { kind: "pr" })] }) }));
    expect(items.map((i) => i.kind)).toEqual(["ci"]);
  });

  it("shows nothing from GitHub without facts or a login", () => {
    expect(buildNeeds(input({ github: null }))).toEqual([]);
    expect(buildNeeds(input({ login: "", github: github({ reviews: [pr(1)] }) }))).toEqual([]);
  });
});

describe("buildNeeds: runs and schedules", () => {
  it("raises your own failed runs from the last week, with the clipped error", () => {
    const sessions = [
      session({ session_id: mine("aaaaaaaa"), title: "Port the runner", last_status: "failed", error: "Out of disk during `cargo build`", last_activity: ago(120) }),
      session({ session_id: mine("bbbbbbbb"), last_status: "completed", error: "stale error" }),
      session({ session_id: mine("cccccccc"), last_status: "failed", last_activity: ago(60 * 24 * 8) }),
      session({ session_id: "portal-dana-20300108-dddddddd", last_status: "failed" }),
      session({ session_id: mine("eeeeeeee"), last_status: "failed", error: null, result_summary: "Stopped at step 3.", last_activity: ago(5) }),
      session({ session_id: mine("ffffffff"), last_status: "running", error: "transient" }),
    ];
    const items = buildNeeds(input({ sessions }));
    expect(items.map((i) => i.sessionId)).toEqual([mine("eeeeeeee"), mine("bbbbbbbb"), mine("aaaaaaaa")]);
    const port = items[2];
    expect(port).toMatchObject({
      id: `run:${mine("aaaaaaaa")}:${ago(120)}`,
      title: "Port the runner",
      reason: "Your run failed",
      where: "Your chat",
      text: "Out of disk during `cargo build`",
      primary: { type: "ask", label: "Try again", message: ASK.retry, done: `${ASKED} to try again` },
      secondary: { type: "open", to: `/chat/${mine("aaaaaaaa")}` },
    });
    expect(items[0].text).toBe("Stopped at step 3.");
  });

  it("raises your schedule when its last run's session failed, not on the launch status", () => {
    const failedRun = session({ session_id: "sched-deps-20300108", last_status: "failed", error: "Rate limit (HTTP 403)" });
    const [item] = buildNeeds(input({ sessions: [failedRun], schedules: [job()] }));
    expect(item).toMatchObject({
      id: `sched:deps:${ago(180)}`,
      kind: "schedule",
      reason: "Last run failed",
      where: "Your schedule · Weekly on Monday at 09:00 (UTC)",
      text: "Rate limit (HTTP 403)",
      sessionId: "sched-deps-20300108",
      primary: { type: "run", label: "Run now", scheduleId: "deps" },
      secondary: { type: "open", label: "Edit schedule", to: "/schedules/deps" },
    });
    const ok = session({ session_id: "sched-deps-20300108", last_status: "completed" });
    expect(buildNeeds(input({ sessions: [ok], schedules: [job()] }))).toEqual([]);
  });

  it("raises a launch that errored even without a session", () => {
    const errored = job({ last_run: { time: ago(5), status: "error", session_id: "sched-deps-x", trigger: "schedule" } });
    expect(buildNeeds(input({ schedules: [errored] }))[0]).toMatchObject({ text: "The run didn't start." });
  });

  it("skips other people's jobs, check jobs, and an unknown viewer", () => {
    const failedRun = session({ session_id: "sched-deps-20300108", last_status: "failed" });
    const theirs = job({ created_by: { actor: "portal:other", surface: "dashboard" } });
    const check = job({ check: { code: "", session_id: "s", fires: 0, max_fires: 1, errors: 0, last_check: null, pending: false, outcome: null } });
    expect(buildNeeds(input({ sessions: [failedRun], schedules: [theirs, check] }))).toEqual([]);
    expect(buildNeeds(input({ sessions: [failedRun], schedules: [job()], scheduleActor: null }))).toEqual([]);
  });

  it("does not repeat a schedule's failed session as a failed run", () => {
    const failedRun = session({ session_id: "sched-deps-sam-20300108", last_status: "failed" });
    const items = buildNeeds(input({ sessions: [failedRun], schedules: [job({ last_run: { time: ago(1), status: "dispatched", session_id: failedRun.session_id, trigger: "schedule" } })] }));
    expect(items.map((i) => i.kind)).toEqual(["schedule"]);
  });

  it("sorts every item newest first", () => {
    const run = session({ session_id: mine("aaaaaaaa"), last_status: "failed", last_activity: ago(20) });
    const items = buildNeeds(input({ sessions: [run], github: github({ reviews: [pr(1, { updatedAt: ago(5) }), pr(2, { updatedAt: ago(50) })] }) }));
    expect(items.map((i) => i.kind)).toEqual(["review", "run", "review"]);
  });
});

describe("dismiss and acted memory", () => {
  const items = buildNeeds(input({ github: github({ reviews: [pr(1), pr(2)] }) }));
  const [one, two] = items;

  it("hides dismissed and acted events only", () => {
    expect(visibleNeeds(items, { [one.id]: NOW }, {}).map((i) => i.id)).toEqual([two.id]);
    const acted = { [two.id]: actedEntry(two, two.secondary as Extract<typeof two.secondary, { done: string }>, NOW) };
    expect(visibleNeeds(items, {}, acted).map((i) => i.id)).toEqual([one.id]);
  });

  it("dismisses one event: a new head commit is a new event", () => {
    const failing = (sha: string) => pr(7, { headSha: sha, checks: checks({ state: "FAILURE" }) });
    const first = buildNeeds(input({ github: github({ mine: [failing("a")] }) }));
    const next = buildNeeds(input({ github: github({ mine: [failing("b")] }) }));
    expect(visibleNeeds(next, { [first[0].id]: NOW }, {})).toHaveLength(1);
    expect(eventId.ci("acme/app", 7, "b")).toBe(next[0].id);
  });

  it("forgets dismissals after their TTL", () => {
    expect(pruneDismissed({ a: NOW - DISMISSED_TTL_MS, b: NOW - 1000 }, NOW)).toEqual({ b: NOW - 1000 });
  });

  it("keeps an acted entry while its event is open or its conversation runs, and drops it after 6 hours", () => {
    const settledAt = NOW - ACTED_GRACE_MS;
    const entry = (sessionId: string, at = settledAt) => ({ at, sessionId, title: "t", where: "w", label: ASKED });
    const acted = {
      [one.id]: entry(one.sessionId),
      gone: entry("s-running"),
      done: entry("s-done"),
      fresh: entry("s-done", NOW - 1000),
      old: entry(one.sessionId, NOW - ACTED_TTL_MS),
    };
    const sessions = [session({ session_id: "s-running", last_status: "running" }), session({ session_id: "s-done" })];
    expect(Object.keys(pruneActed(acted, NOW, items, sessions)).sort()).toEqual([one.id, "fresh", "gone"].sort());
    expect(Object.keys(pruneActed(acted, NOW)).sort()).toEqual([one.id, "done", "fresh", "gone"].sort());
  });

  it("reads stored maps tolerantly", () => {
    expect(parseDismissed({ a: 1, b: "x", c: Number.NaN })).toEqual({ a: 1 });
    expect(parseDismissed("nope")).toEqual({});
    expect(parseActed({ a: { at: 1, sessionId: "s" }, b: { at: "1", sessionId: "s" }, c: null })).toEqual({
      a: { at: 1, sessionId: "s", title: "", where: "", label: ASKED },
    });
  });

  it("reads a launch's answer", () => {
    expect(launchOutcome("chat", "accepted")).toBe("acted");
    expect(launchOutcome("chat", "starting")).toBe("acted");
    expect(launchOutcome("chat", "rejected")).toBe("busy");
    expect(launchOutcome("schedule", "dispatched")).toBe("acted");
    expect(launchOutcome("schedule", "maybe-dispatched")).toBe("acted");
    expect(launchOutcome("schedule", "busy")).toBe("busy");
    expect(launchOutcome("schedule", "error")).toBe("failed");
  });
});

describe("buildActivity", () => {
  const review = pr(3, { title: "Fix the stream handler" });
  const reviewSession = itemToSessionId("acme/app", "pr", 3);
  const g = github({ reviews: [review] });

  it("lists acted items, then running conversations, once each, newest first", () => {
    const all = buildNeeds(input({ github: g }));
    const acted = { [all[0].id]: { at: NOW - 60_000, sessionId: reviewSession, title: "Fix the stream handler", where: "app #3", label: ASKED } };
    const sessions = [
      session({ session_id: reviewSession, last_status: "running", last_activity: ago(0) }),
      session({ session_id: "portal-dana-20300108-aaaaaaaa", title: "Release notes", last_status: "running", last_activity: ago(4), personality: "terse" }),
      session({ session_id: "slack-T1-C1-1", title: "Slow test", last_status: "running", last_activity: ago(0.5), trigger_source: "slack:C1" }),
    ];
    const { working } = buildActivity({ login: ME, sessions, all, visible: [], acted, github: g, now: NOW });
    expect(working.map((r) => [r.title, r.fact])).toEqual([
      ["Slow test", "Slack"],
      ["Fix the stream handler", "You asked Strandly · app #3"],
      ["Release notes", "dana's chat · Terse"],
    ]);
  });

  it("lists what completed today, minus anything already shown above", () => {
    const sessions = [
      session({ session_id: mine("aaaaaaaa"), title: "Docs links", result_summary: "Fixed 3 links in `docs/`.", last_activity: ago(30) }),
      session({ session_id: reviewSession, result_summary: "Reviewed.", last_activity: ago(20), target: "https://github.com/acme/app/pull/3" }),
      session({ session_id: itemToSessionId("acme/app", "pr", 5), last_activity: ago(10), target: "https://github.com/acme/app/pull/5" }),
      session({ session_id: mine("bbbbbbbb"), title: "Yesterday", last_activity: ago(60 * 24) }),
      session({ session_id: mine("cccccccc"), title: "Cancelled", last_status: "cancelled" }),
    ];
    const all = buildNeeds(input({ sessions, github: g }));
    const withCard = buildActivity({ login: ME, sessions, all, visible: all, acted: {}, github: g, now: NOW });
    expect(withCard.done.map((r) => [r.title, r.fact])).toEqual([
      ["app #5", ""],
      ["Docs links", "Fixed 3 links in docs/. · Your chat"],
    ]);
    const dismissed = buildActivity({ login: ME, sessions, all, visible: [], acted: {}, github: g, now: NOW });
    expect(dismissed.done.map((r) => r.title)).toContain("Fix the stream handler");
  });
});

describe("text helpers", () => {
  it("flattens Markdown to one line and keeps code spans", () => {
    expect(plainText("## Result\n- **Fixed** the [retry](https://x) in `retry.py`\n- see _notes_\n```py\nx\n```")).toBe(
      "Result Fixed the retry in `retry.py` see notes",
    );
    expect(plainText("keeps test_retry and snake_case")).toBe("keeps test_retry and snake_case");
    expect(plainText(null)).toBe("");
  });

  it("clips at a word", () => {
    expect(clip("one two three four five", 16)).toBe("one two three…");
    expect(clip("short", 12)).toBe("short");
  });

  it("states checks plainly", () => {
    expect(checksSentence(checks({ failed: 2, failedNames: ["a", "b", "c"] }))).toBe("2 of 14 checks failed: a, b and 1 more.");
    expect(checksSentence(checks({ pending: 3 }))).toBe("3 of 14 checks still running.");
    expect(checksSentence(checks({}))).toBe("14 of 14 checks pass.");
    expect(checksSentence(checks({ total: 1 }))).toBe("1 of 1 check passes.");
    expect(checksSentence(checks({ total: 0 }))).toBe("");
    expect(checksSentence(null)).toBe("");
  });

  it("says where a session happens", () => {
    expect(whereFor(session({ session_id: mine("aaaaaaaa") }), ME)).toBe("Your chat");
    expect(whereFor(session({ session_id: "portal-dana-20300108-aaaaaaaa" }), ME)).toBe("dana's chat");
    expect(whereFor(session({ session_id: "portal-anon-20300108-aaaaaaaa" }), ME)).toBe("Chat");
    expect(whereFor(session({ session_id: itemToSessionId("acme/app", "pr", 4), target: "https://github.com/acme/app/pull/4" }), ME)).toBe("app #4");
    expect(whereFor(session({ session_id: "sched-deps-20300108" }), ME)).toBe("Schedule");
    expect(whereFor(session({ session_id: "slack-T1-C1-1" }), ME)).toBe("Slack");
    expect(whereFor(session({ session_id: "x", trigger_source: "acp:zed" }), ME)).toBe("Editor");
  });
});

describe("header", () => {
  it("summarizes what needs you and what is running", () => {
    expect(summarySentence(5, 2)).toBe("5 things need you. Strandly is working on 2 more.");
    expect(summarySentence(1, 0)).toBe("1 thing needs you.");
    expect(summarySentence(0, 0)).toBe("Nothing needs you right now.");
    expect(summarySentence(0, 1)).toBe("Nothing needs you right now. Strandly is working on 1 thing.");
    expect(summarySentence(0, 3)).toBe("Nothing needs you right now. Strandly is working on 3 things.");
  });

  it("greets by the hour", () => {
    expect([0, 4, 5, 11, 12, 17, 18, 23].map(greeting)).toEqual([
      "Good evening",
      "Good evening",
      "Good morning",
      "Good morning",
      "Good afternoon",
      "Good afternoon",
      "Good evening",
      "Good evening",
    ]);
  });

  it("uses a first name only when there is a real display name", () => {
    expect(firstName({ login: "sam", name: "Sam Rivera" })).toBe("Sam");
    expect(firstName({ login: "sam", name: "sam" })).toBeNull();
    expect(firstName({ login: "", name: "Not signed in" })).toBeNull();
    expect(firstName({ login: "srivera", name: "Sam (mock)" })).toBe("Sam");
  });

  it("names the schedules API's actor for a portal user by their Cognito sub", () => {
    const identity = { email: "sam@example.com", username: "sam@example.com", sub: "11111111-2222-3333-4444-555555555555" };
    expect(portalActor(identity)).toBe(ACTOR);
    expect(portalActor({ ...identity, sub: "" })).toBeNull();
    expect(portalActor(null)).toBeNull();
  });
});
