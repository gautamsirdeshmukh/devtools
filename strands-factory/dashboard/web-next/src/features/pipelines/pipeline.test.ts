import { describe, expect, it } from "vitest";
import { ApiError } from "../../api/errors";
import type { OwnerDecision, PacketSummary, RunDetail, RunSummary } from "../../api/types";
import {
  buildDecision,
  canDecide,
  deciderLabel,
  defaultPacketSeq,
  eventDetail,
  findingsByTier,
  isOwnerOnly,
  mergeRuns,
  notesError,
  NOTES_MAX,
  outcomeSummary,
  publishSummary,
  safeHttpUrl,
} from "./pipeline";

const RUN: RunSummary = {
  run_id: "r-1",
  pipeline: "implement",
  subject: { repo: "o/r", number: 1, pull_request: false },
  trigger: "github:labeled",
  notes: null,
  created_at: "2026-12-26T10:00:00Z",
  status: "RUNNING",
  awaiting: null,
};

function packet(seq: number): PacketSummary {
  return { seq, created_at: "2026-12-26T10:00:00Z", verdict: "ready", headline: "h", state: "decided", decision: null };
}

function detail(seqs: number[], awaiting: number | null = null): RunDetail {
  return { run: { ...RUN, awaiting }, events: [], packets: seqs.map(packet) };
}

const APPROVED: OwnerDecision = { decision: { kind: "approve" }, items: [], decided_by: "slack:U123" };

describe("defaultPacketSeq", () => {
  it("honours ?packet= when the run has that packet", () => {
    expect(defaultPacketSeq(detail([2, 5, 9], 9), "5")).toBe(5);
  });
  it("falls back to the awaiting packet, then the newest", () => {
    expect(defaultPacketSeq(detail([2, 5, 9], 5), null)).toBe(5);
    expect(defaultPacketSeq(detail([2, 9, 5]), null)).toBe(9);
  });
  it("ignores a ?packet= that is not one of the run's packets", () => {
    expect(defaultPacketSeq(detail([2, 5], 2), "7")).toBe(2);
    expect(defaultPacketSeq(detail([2, 5]), "abc")).toBe(5);
    expect(defaultPacketSeq(detail([2, 5]), "")).toBe(5);
  });
  it("is null before the run has a packet", () => {
    expect(defaultPacketSeq(detail([], null), "3")).toBeNull();
  });
});

describe("canDecide", () => {
  it("only when the packet awaits and the run waits on it", () => {
    expect(canDecide({ ...RUN, awaiting: 3 }, { seq: 3, state: "awaiting" })).toBe(true);
    expect(canDecide({ ...RUN, awaiting: null }, { seq: 3, state: "awaiting" })).toBe(false);
    expect(canDecide({ ...RUN, awaiting: 4 }, { seq: 3, state: "awaiting" })).toBe(false);
    expect(canDecide({ ...RUN, awaiting: 3 }, { seq: 3, state: "decided" })).toBe(false);
  });
});

describe("buildDecision", () => {
  it("approve and discard carry the digest and no items", () => {
    expect(buildDecision({ kind: "approve" }, {}, "abc")).toEqual({ decision: { kind: "approve" }, items: [], digest: "abc" });
    expect(buildDecision({ kind: "discard" }, {}, "abc")).toEqual({ decision: { kind: "discard" }, items: [], digest: "abc" });
  });
  it("maps the chosen options to {item, choice} indexes, in item order", () => {
    expect(buildDecision({ kind: "approve" }, { 2: 0, 0: 1 }, "d").items).toEqual([
      { item: 0, choice: 1 },
      { item: 2, choice: 0 },
    ]);
  });
  it("send back carries the trimmed notes", () => {
    expect(buildDecision({ kind: "send_back", notes: "  keep the flag \n" }, {}, "d").decision).toEqual({ kind: "send_back", notes: "keep the flag" });
  });
});

describe("notesError", () => {
  it("requires notes, at most NOTES_MAX characters", () => {
    expect(notesError("")).not.toBeNull();
    expect(notesError("   \n")).not.toBeNull();
    expect(notesError("x".repeat(NOTES_MAX + 1))).not.toBeNull();
    expect(notesError("x".repeat(NOTES_MAX))).toBeNull();
    expect(notesError("rename it")).toBeNull();
  });
});

describe("outcomeSummary", () => {
  it("an accepted decision says what happens next", () => {
    expect(outcomeSummary({ accepted: true, decision: { ...APPROVED, decided_by: "portal:me" } })).toMatchObject({ tone: "done", title: "Approved" });
    expect(outcomeSummary({ accepted: true, decision: { decision: { kind: "send_back", notes: "n" }, items: [], decided_by: "portal:me" } }).title).toBe("Sent back");
  });
  it("409 shows the decision that won", () => {
    const s = outcomeSummary({ accepted: false, reason: "already_decided", decision: APPROVED });
    expect(s.title).toBe("Already decided");
    expect(s.message).toBe("Approved by U123 in Slack first; that decision stands.");
  });
  it("410 says the run stopped waiting", () => {
    expect(outcomeSummary({ accepted: false, reason: "not_waiting" })).toMatchObject({ title: "No longer waiting" });
  });
});

describe("deciderLabel", () => {
  it("names the surface", () => {
    expect(deciderLabel("portal:alice")).toBe("@alice in the portal");
    expect(deciderLabel("iam:owner-desktop")).toBe("owner-desktop (IAM)");
    expect(deciderLabel("someone")).toBe("someone");
  });
});

describe("publishSummary", () => {
  it("says what each action publishes in plain words", () => {
    expect(publishSummary({ kind: "push_branch", repo: "o/r", branch: "fix", commit: "0123456789abcdef" })).toEqual({
      summary: "Push commit 0123456 to fix on o/r",
    });
    expect(publishSummary({ kind: "open_pull_request", repo: "o/r", head: "me:fix", base: "main", title: "Fix it", body: "Fixes #1" })).toEqual({
      summary: "Open a pull request on o/r from me:fix into main: “Fix it”",
      body: "Fixes #1",
    });
    expect(
      publishSummary({ kind: "post_review", repo: "o/r", number: 4, commit_id: "c".repeat(40), review: { event: "request_changes", body: "b", comments: [{ path: "a", line: 1, body: "c" }] } }).summary,
    ).toBe("Post a review requesting changes on o/r#4 with 1 inline comment");
    expect(publishSummary({ kind: "reply_to_thread", repo: "o/r", number: 4, comment_id: 9, body: "done" }).summary).toBe("Reply on a review thread of o/r#4");
    expect(publishSummary({ kind: "comment", repo: "o/r", number: 4, body: "hi" }).summary).toBe("Comment on o/r#4");
    expect(publishSummary({ kind: "file_issue", issue: { repo: "o/r", title: "Bug", body: "b" } }).summary).toBe("File an issue on o/r: “Bug”");
  });
});

describe("helpers", () => {
  it("isOwnerOnly is a 403 from the API", () => {
    expect(isOwnerOnly(new ApiError("x", 403))).toBe(true);
    expect(isOwnerOnly(new ApiError("x", 404))).toBe(false);
    expect(isOwnerOnly(new Error("403"))).toBe(false);
  });
  it("findingsByTier orders red, yellow, white and drops empty tiers", () => {
    const f = (id: string, tier: "red" | "yellow" | "white") => ({ id, tier, title: id, status: "open" as const });
    expect(findingsByTier([f("w", "white"), f("r", "red"), f("r2", "red")]).map(([t, l]) => [t, l.map((x) => x.id)])).toEqual([
      ["red", ["r", "r2"]],
      ["white", ["w"]],
    ]);
  });
  it("safeHttpUrl only passes http(s)", () => {
    expect(safeHttpUrl("https://github.com/o/r")).toBe("https://github.com/o/r");
    expect(safeHttpUrl("javascript:alert(1)")).toBeNull();
    expect(safeHttpUrl(null)).toBeNull();
  });
  it("mergeRuns appends without duplicates", () => {
    expect(mergeRuns([RUN], [RUN, { ...RUN, run_id: "r-2" }]).map((r) => r.run_id)).toEqual(["r-1", "r-2"]);
  });
  it("eventDetail is one line of key: value", () => {
    expect(eventDetail({ gate: "lint", errors: 3, more: { a: 1 } })).toBe('gate: lint · errors: 3 · more: {"a":1}');
    expect(eventDetail({})).toBe("");
  });
});
