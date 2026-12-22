import { describe, expect, it } from "vitest";
import type { SessionSummary } from "../api/types";
import { itemToSessionId } from "../lib/sessionId";
import { filteredSessions, groupChats, listedSessions, rowStatus, type SessionFilter, type StatusFacts } from "./chatList";

const NOW = Date.parse("2026-12-21T15:00:00Z");
const ago = (h: number) => new Date(NOW - h * 3_600_000).toISOString();
const s = (session_id: string, extra: Partial<SessionSummary> = {}): SessionSummary => ({ session_id, runs: 1, tokens_total: 0, ...extra });
const PR = itemToSessionId("acme/widgets", "pr", 7);

describe("rowStatus", () => {
  const facts: StatusFacts = { needs: new Map([[PR, "ci"]]), inReview: new Set(["review-me"]) };
  it.each([
    [s(PR, { last_status: "running" }), "working", "Working"],
    [s(PR, { last_status: "completed" }), "needs", "Checks failing"],
    [s("x", { last_status: "failed" }), "failed", "Something went wrong"],
    [s("x", { last_status: "completed", error: "boom" }), "failed", "Something went wrong"],
    [s("review-me", { last_status: "completed" }), "waiting", "In review"],
    [s("x", { last_status: "completed" }), "done", "Done"],
    [s("x", { last_status: "cancelled" }), "waiting", "Stopped"],
    [s("x"), "waiting", "Waiting"],
  ])("%#", (session, kind, label) => {
    expect(rowStatus(session, facts)).toEqual({ kind, label });
  });
});

describe("listedSessions", () => {
  it("keeps your chats and every GitHub item's", () => {
    const all = [s("portal-sam-20261221-0123abcd"), s("portal-dana-20261221-0123abcd"), s(PR)];
    expect(listedSessions(all, "sam").map((x) => x.session_id)).toEqual(["portal-sam-20261221-0123abcd", PR]);
    expect(listedSessions(all, "")).toHaveLength(3);
  });
});

describe("filteredSessions", () => {
  const all = [
    s("portal-sam-20261221-0123abcd"),
    s("portal-dana-20261221-0123abcd"),
    s(PR),
    s("slack-T0-C0-1766330000-000100", { trigger_source: "slack:C0" }),
    s("sched-daily-sync-20261221", { trigger_source: "scheduled:daily-sync" }),
  ];
  it.each([
    [{ show: "mine", source: "all" }, ["portal-sam-20261221-0123abcd", PR]],
    [{ show: "everyone", source: "portal" }, ["portal-sam-20261221-0123abcd", "portal-dana-20261221-0123abcd"]],
    [{ show: "everyone", source: "github" }, [PR]],
    [{ show: "everyone", source: "slack" }, ["slack-T0-C0-1766330000-000100"]],
    [{ show: "everyone", source: "schedules" }, ["sched-daily-sync-20261221"]],
  ] as [SessionFilter, string[]][])("%o", (filter, expected) => {
    expect(filteredSessions(all, filter, "sam").map((x) => x.session_id)).toEqual(expected);
  });
});

describe("groupChats", () => {
  it("groups by status, newest first", () => {
    const sessions = [
      s("portal-sam-20261221-0123abcd", { last_activity: ago(1), last_status: "running" }),
      s("done-old", { last_activity: ago(30), last_status: "completed" }),
      s("done-new", { last_activity: ago(2), last_status: "completed" }),
      s(itemToSessionId("acme/apps", "issue", 3), { last_activity: ago(200), last_status: "failed" }),
      s("x", { last_activity: ago(5), last_status: "cancelled" }),
    ];
    const groups = groupChats(sessions, { needs: new Map(), inReview: new Set() });
    expect(groups.map((g) => [g.title, g.rows.map((r) => r.session.session_id)])).toEqual([
      ["Needs you", [itemToSessionId("acme/apps", "issue", 3)]],
      ["Working", ["portal-sam-20261221-0123abcd"]],
      ["Waiting", ["x"]],
      ["Done", ["done-new", "done-old"]],
    ]);
  });
});
