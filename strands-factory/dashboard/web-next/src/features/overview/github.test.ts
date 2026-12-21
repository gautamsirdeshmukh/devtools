import { describe, expect, it } from "vitest";
import {
  mentionQuote,
  mentions,
  OVERVIEW_QUERY,
  OVERVIEW_QUERY_NAME,
  overviewVariables,
  parseOverview,
  type OverviewResponse,
} from "./github";

const NOW = Date.parse("2030-01-08T12:00:00Z");

describe("overviewVariables", () => {
  it("scopes every search to the orgs and the viewer", () => {
    const v = overviewVariables("sam", ["acme", "acme-labs"], NOW);
    expect(v.reviews).toBe("org:acme org:acme-labs is:open is:pr draft:false review-requested:sam sort:updated-desc");
    expect(v.mine).toBe("org:acme org:acme-labs is:open is:pr author:sam sort:updated-desc");
    expect(v.mentions).toBe("org:acme org:acme-labs is:open mentions:sam updated:>=2030-01-01 sort:updated-desc");
  });

  it("never searches everything when no org is configured", () => {
    expect(overviewVariables("sam", [], NOW).mine).toMatch(/^org:__unconfigured__ /);
  });

  it("names the operation the mock client answers", () => {
    expect(OVERVIEW_QUERY.startsWith(`query ${OVERVIEW_QUERY_NAME}(`)).toBe(true);
    expect(OVERVIEW_QUERY).toContain("type: ISSUE");
  });
});

describe("mentions and mentionQuote", () => {
  it("matches a whole handle only", () => {
    expect(mentions("thanks @sam!", "sam")).toBe(true);
    expect(mentions("@Sam can you look", "sam")).toBe(true);
    expect(mentions("cc @sam-lee", "sam")).toBe(false);
    expect(mentions("mail sam@example.com", "sam")).toBe(false);
  });

  it("quotes the mentioning line without the handle", () => {
    expect(mentionQuote("Thanks all.\n@sam would you own transport?", "sam")).toBe("Would you own transport?");
    expect(mentionQuote("@sam, " + "x".repeat(300), "sam", 20)).toBe(`${"X" + "x".repeat(18)}…`);
  });
});

const rollup = (state: string, counts: [string, number][], nodes: { __typename: string; name?: string; conclusion?: string; context?: string; state?: string }[] = []) => ({
  state,
  contexts: {
    totalCount: counts.reduce((n, [, c]) => n + c, 0),
    checkRunCountsByState: counts.map(([s, count]) => ({ state: s, count })),
    statusContextCountsByState: [],
    nodes,
  },
});

const pull = (number: number, statusCheckRollup: ReturnType<typeof rollup> | null) => ({
  number,
  title: `PR ${number}`,
  url: `https://github.com/acme/app/pull/${number}`,
  updatedAt: "2030-01-08T11:00:00Z",
  author: { login: "dana" },
  repository: { nameWithOwner: "acme/app" },
  commits: { nodes: [{ commit: { oid: `sha${number}`, committedDate: "2030-01-08T10:00:00Z", statusCheckRollup } }] },
});

describe("parseOverview", () => {
  it("counts checks by state and names the failed ones", () => {
    const res: OverviewResponse = {
      mine: {
        nodes: [
          pull(
            7,
            rollup("FAILURE", [["SUCCESS", 12], ["FAILURE", 1], ["TIMED_OUT", 1], ["IN_PROGRESS", 1]], [
              { __typename: "CheckRun", name: "lint", conclusion: "SUCCESS" },
              { __typename: "CheckRun", name: "test (macos)", conclusion: "FAILURE" },
              { __typename: "StatusContext", context: "ci/legacy", state: "ERROR" },
            ]),
          ),
        ],
      },
    };
    const [pr] = parseOverview(res, "sam").mine;
    expect(pr).toMatchObject({ repo: "acme/app", number: 7, author: "dana", headSha: "sha7", headAt: "2030-01-08T10:00:00Z" });
    expect(pr.checks).toEqual({ state: "FAILURE", total: 15, failed: 2, pending: 1, failedNames: ["test (macos)", "ci/legacy"] });
  });

  it("skips malformed nodes and keeps PRs without checks", () => {
    const res = { reviews: { nodes: [null, { title: "no repo" }, { ...pull(3, null), commits: null }] } } as OverviewResponse;
    const { reviews } = parseOverview(res, "sam");
    expect(reviews).toHaveLength(1);
    expect(reviews[0]).toMatchObject({ number: 3, headSha: null, checks: null });
  });

  it("finds who mentioned you and whether you replied after", () => {
    const thread = (comments: { author: string; bodyText: string; createdAt: string }[]) => ({
      __typename: "Issue",
      number: 9,
      title: "RFC",
      url: "https://github.com/acme/app/issues/9",
      createdAt: "2030-01-01T00:00:00Z",
      updatedAt: "2030-01-08T00:00:00Z",
      author: { login: "priya" },
      repository: { nameWithOwner: "acme/app" },
      comments: { totalCount: 12, nodes: comments.map((c) => ({ ...c, author: { login: c.author } })) },
    });
    const asked = thread([
      { author: "sam", bodyText: "Earlier thoughts", createdAt: "2030-01-07T00:00:00Z" },
      { author: "priya", bodyText: "@sam would you own transport?", createdAt: "2030-01-08T00:00:00Z" },
    ]);
    const answered = thread([
      { author: "priya", bodyText: "@sam would you own transport?", createdAt: "2030-01-07T00:00:00Z" },
      { author: "Sam", bodyText: "Yes.", createdAt: "2030-01-08T00:00:00Z" },
    ]);
    const quiet = thread([{ author: "marco", bodyText: "No mention here", createdAt: "2030-01-08T00:00:00Z" }]);
    const [a, b, c] = parseOverview({ mentions: { nodes: [asked, answered, quiet] } }, "sam").mentions;
    expect(a).toMatchObject({ kind: "issue", comments: 12, replied: false, mention: { by: "priya", at: "2030-01-08T00:00:00Z", quote: "Would you own transport?" } });
    expect(b.replied).toBe(true);
    expect(c).toMatchObject({ mention: null, replied: false });
  });
});
