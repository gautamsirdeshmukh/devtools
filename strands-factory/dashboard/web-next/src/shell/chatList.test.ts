import { describe, expect, it } from "vitest";
import type { SessionSummary } from "../api/types";
import { itemToSessionId } from "../lib/sessionId";
import { groupChats, listedSessions, rowStatus, type StatusFacts } from "./chatList";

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

describe("groupChats", () => {
  const sessions = [
    s("portal-sam-20261221-0123abcd", { last_activity: ago(1), last_status: "running" }),
    s(PR, { last_activity: ago(30), last_status: "completed", target: "https://github.com/acme/widgets/pull/7" }),
    s(itemToSessionId("acme/apps", "issue", 3), { last_activity: ago(200), last_status: "failed" }),
  ];
  const facts: StatusFacts = { needs: new Map(), inReview: new Set() };
  const shape = (grouping: "repos" | "status" | "recent") =>
    groupChats(sessions, grouping, facts, NOW).map((g) => [g.title, g.rows.length]);

  it.each([
    ["repos", [["Chats", 1], ["acme-apps", 1], ["widgets", 1]]],
    ["status", [["Needs you", 1], ["Working", 1], ["Done", 1]]],
    ["recent", [["Today", 1], ["Yesterday", 1], ["Earlier", 1]]],
  ] as const)("by %s", (grouping, expected) => {
    expect(shape(grouping)).toEqual(expected);
  });
});
