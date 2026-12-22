import { afterEach, describe, expect, it } from "vitest";
import { MOCK_UNAVAILABLE } from "../../github/types";
import { configurePortalIdentity } from "../../lib/team";
import type { Finding } from "../../types/workProduct";
import { flattenHunks, parsePatch } from "./diff";
import {
  checkSummaryText,
  checkWord,
  ciMark,
  fileStatusTag,
  hueFor,
  isAgentLogin,
  isMockUnavailable,
  isNotFoundError,
  longTimeAgo,
  personKind,
  placeFindings,
  pullRowTag,
  reviewerGroups,
  sortChecks,
  summarizeChecks,
  tokenProblem,
  verdictLabel,
  visibleFindings,
} from "./view";

const finding = (over: Partial<Finding>): Finding => ({
  id: "f",
  file: "a.py",
  line: 1,
  tier: "nit",
  category: "style",
  confidence: 0.5,
  text: "t",
  ...over,
});

afterEach(() => configurePortalIdentity());

describe("isMockUnavailable", () => {
  it("is true only for the demo client's no-data answer", () => {
    expect(isMockUnavailable(new Error(MOCK_UNAVAILABLE))).toBe(true);
    expect(isMockUnavailable(new Error("GitHub GraphQL 502: bad gateway"))).toBe(false);
    expect(isMockUnavailable("nope")).toBe(false);
  });
});

describe("tokenProblem", () => {
  it("replaces GitHub's bare 401 with words, and keeps other messages", () => {
    expect(tokenProblem('GitHub GraphQL 401: {"message":"Bad credentials"}')).toMatch(/invalid/);
    expect(tokenProblem("GitHub GraphQL: Resource not accessible by personal access token")).toBe(
      "GitHub GraphQL: Resource not accessible by personal access token",
    );
  });
});

describe("people", () => {
  it("knows the agent account, its [bot] form, and nobody when unconfigured", () => {
    expect(isAgentLogin("example-agent")).toBe(false);
    configurePortalIdentity({ agentLogin: "Example-Agent" });
    expect(isAgentLogin("example-agent")).toBe(true);
    expect(isAgentLogin("example-agent[bot]")).toBe(true);
    expect(isAgentLogin("someone")).toBe(false);
    expect(isAgentLogin(null)).toBe(false);
  });

  it("reads the viewer as you, case-insensitively", () => {
    configurePortalIdentity({ agentLogin: "bot" });
    expect(personKind("Sam", "sam")).toBe("you");
    expect(personKind("bot", "sam")).toBe("agent");
    expect(personKind("dana", "sam")).toBe("other");
    expect(personKind("dana", null)).toBe("other");
  });

  it("gives each login one stable hue", () => {
    expect(hueFor("dana")).toBe(hueFor("Dana"));
    expect(hueFor("dana")).not.toBe(hueFor("marco"));
    expect(hueFor("x")).toBeGreaterThanOrEqual(0);
    expect(hueFor("x")).toBeLessThan(360);
  });
});

describe("pullRowTag", () => {
  const row = { isDraft: false, ci: null, reviewDecision: null } as const;
  it("prefers draft, then failing checks, then the review decision", () => {
    expect(pullRowTag({ ...row, isDraft: true, ci: "failure" })?.label).toBe("Draft");
    expect(pullRowTag({ ...row, ci: "failure", reviewDecision: "APPROVED" })).toEqual({ tone: "failed", label: "Checks failed" });
    expect(pullRowTag({ ...row, reviewDecision: "APPROVED" })).toEqual({ tone: "done", label: "Approved" });
    expect(pullRowTag({ ...row, reviewDecision: "CHANGES_REQUESTED" })?.label).toBe("Changes requested");
    expect(pullRowTag({ ...row, reviewDecision: "REVIEW_REQUIRED" })?.label).toBe("Needs review");
    expect(pullRowTag(row)).toBeNull();
  });

  it("names every CI state for the row mark", () => {
    expect(ciMark("success")).toEqual({ status: "done", label: "Checks passed" });
    expect(ciMark("failure").status).toBe("failed");
    expect(ciMark("pending").status).toBe("running");
    expect(ciMark(null)).toEqual({ status: "none", label: "No checks" });
  });
});

describe("checks", () => {
  const checks = [
    { name: "lint", status: "success", url: null },
    { name: "unit", status: "failure", url: null },
    { name: "docs", status: "skipped", url: null },
    { name: "integ", status: "in_progress", url: null },
    { name: "types", status: "success", url: null },
    { name: "e2e", status: "timed_out", url: null },
  ];

  it("summarizes by outcome", () => {
    const s = summarizeChecks(checks);
    expect(s).toEqual({ total: 6, passed: 2, failed: 2, running: 1, other: 1 });
    expect(checkSummaryText(s)).toBe("2 failed, 1 running, 2 passed, 1 skipped or neutral");
    expect(checkSummaryText(summarizeChecks([]))).toBe("");
  });

  it("sorts failures first and passes last, keeping the API order within a group", () => {
    expect(sortChecks(checks).map((c) => c.name)).toEqual(["unit", "e2e", "integ", "docs", "lint", "types"]);
  });

  it("words each status", () => {
    expect(checkWord("success")).toBe("Passed");
    expect(checkWord("failure")).toBe("Failed");
    expect(checkWord("timed_out")).toBe("Timed out");
    expect(checkWord("queued")).toBe("Queued");
    expect(checkWord("in_progress")).toBe("Running");
    expect(checkWord("skipped")).toBe("Skipped");
  });
});

describe("findings", () => {
  const patch = ["@@ -10,3 +10,4 @@ def f", " a", "-b", "+c", "+d", " e"].join("\n");
  const lines = flattenHunks(parsePatch(patch));

  it("hides suppressed findings", () => {
    expect(visibleFindings([finding({ id: "a" }), finding({ id: "b", suppressed: true })]).map((f) => f.id)).toEqual(["a"]);
    expect(visibleFindings(undefined)).toEqual([]);
  });

  it("places a finding under the line with its new-side number, and keeps the rest unplaced", () => {
    const found = [finding({ id: "on-add", line: 11 }), finding({ id: "on-ctx", line: 13 }), finding({ id: "off", line: 40 }), finding({ id: "other-file", file: "b.py", line: 11 })];
    const { byIndex, unplaced } = placeFindings(lines, found, "a.py");
    // lines: 0 hunk, 1 ctx(10/10), 2 del(11), 3 add(11), 4 add(12), 5 ctx(12/13)
    expect([...byIndex.entries()].map(([i, fs]) => [i, fs.map((f) => f.id)])).toEqual([
      [3, ["on-add"]],
      [5, ["on-ctx"]],
    ]);
    expect(unplaced.map((f) => f.id)).toEqual(["off"]);
  });
});

describe("words", () => {
  it("tags only notable file statuses", () => {
    expect(fileStatusTag("added")?.label).toBe("Added");
    expect(fileStatusTag("removed")?.tone).toBe("failed");
    expect(fileStatusTag("modified")).toBeNull();
  });

  it("spells verdicts", () => {
    expect(verdictLabel("changes-requested")).toBe("Changes requested");
    expect(verdictLabel("approve")).toBe("Approve");
  });

  it("says relative time in words", () => {
    const now = Date.parse("2026-12-21T12:00:00Z");
    expect(longTimeAgo("2026-12-21T11:59:45Z", now)).toBe("just now");
    expect(longTimeAgo("2026-12-21T11:59:00Z", now)).toBe("1 minute ago");
    expect(longTimeAgo("2026-12-21T11:12:00Z", now)).toBe("48 minutes ago");
    expect(longTimeAgo("2026-12-21T09:00:00Z", now)).toBe("3 hours ago");
    expect(longTimeAgo("2026-12-18T12:00:00Z", now)).toBe("3 days ago");
    expect(longTimeAgo("2026-10-01T12:00:00Z", now)).toMatch(/^on /);
    expect(longTimeAgo(undefined, now)).toBe("");
  });
});

describe("reviewerGroups", () => {
  it("groups reviewers by state in a fixed order, with the viewer as you and teams waiting", () => {
    const reviewers = [
      { login: "marco", avatarUrl: "", state: "COMMENTED" as const },
      { login: "lena", avatarUrl: "", state: "APPROVED" as const },
      { login: "Sam", avatarUrl: "", state: "REQUESTED" as const },
      { login: "dana", avatarUrl: "", state: "CHANGES_REQUESTED" as const },
      { login: "old", avatarUrl: "", state: "DISMISSED" as const },
    ];
    expect(reviewerGroups(reviewers, ["maintainers"], "sam")).toEqual([
      { label: "Changes requested by", names: ["dana"] },
      { label: "Approved by", names: ["lena"] },
      { label: "Waiting on", names: ["you", "maintainers"] },
      { label: "Comments from", names: ["marco"] },
    ]);
    expect(reviewerGroups([], [], null)).toEqual([]);
  });
});

describe("isNotFoundError", () => {
  it("recognises GitHub's resolve errors for issues, pull requests and repositories only", () => {
    expect(isNotFoundError("GitHub GraphQL: Could not resolve to an Issue with the number of 9.")).toBe(true);
    expect(isNotFoundError("GitHub GraphQL: Could not resolve to a PullRequest with the number of 99999.")).toBe(true);
    expect(isNotFoundError("Could not resolve to a Repository with the name 'o/r'.")).toBe(true);
    expect(isNotFoundError("GitHub GraphQL 401: Bad credentials")).toBe(false);
    expect(isNotFoundError("API rate limit exceeded")).toBe(false);
  });
});
