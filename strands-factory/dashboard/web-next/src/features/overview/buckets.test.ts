import { beforeEach, describe, expect, it } from "vitest";
import { configurePortalIdentity } from "../../lib/team";
import {
  bucketCounts,
  bucketQuery,
  bucketSearchUrl,
  BUCKETS_QUERY,
  bucketVariables,
  cappedReasons,
  filterRows,
  mergeBuckets,
  parseFilter,
  sortRows,
  type BucketsResponse,
  type SearchNode,
} from "./buckets";

const ORGS = ["acme", "acme-labs"];

function node(over: Partial<SearchNode> & { number: number }): SearchNode {
  return {
    __typename: "Issue",
    title: `Item ${over.number}`,
    url: `https://github.com/acme/app/issues/${over.number}`,
    updatedAt: "2026-01-01T00:00:00Z",
    author: { login: "alice" },
    repository: { nameWithOwner: "acme/app" },
    ...over,
  };
}

const checks = (state: string) => ({ nodes: [{ commit: { statusCheckRollup: { state } } }] });

beforeEach(() => configurePortalIdentity({ agentLogin: "example-agent" }));

describe("query builder", () => {
  it("scopes every bucket to every org, open, updated-desc", () => {
    for (const r of ["mentioned", "my-pr", "strandly-pr", "assigned", "review-requested"] as const) {
      expect(bucketQuery(r, "me", ORGS)).toMatch(/^org:acme org:acme-labs is:open sort:updated-desc /);
    }
  });

  it("uses the right qualifier per bucket", () => {
    expect(bucketQuery("mentioned", "me", ORGS)).toMatch(/ mentions:me$/);
    expect(bucketQuery("my-pr", "me", ORGS)).toMatch(/ is:pr author:me$/);
    expect(bucketQuery("strandly-pr", "me", ORGS)).toMatch(/ is:pr author:example-agent$/);
    expect(bucketQuery("assigned", "me", ORGS)).toMatch(/ assignee:me$/);
    expect(bucketQuery("review-requested", "me", ORGS)).toMatch(/ is:pr review-requested:me$/);
  });

  it("never searches everything when no org or agent is configured", () => {
    configurePortalIdentity({});
    expect(bucketQuery("mentioned", "me", [])).toMatch(/^org:__unconfigured__ /);
    expect(bucketQuery("strandly-pr", "me", ORGS)).toContain("author:__unconfigured__");
  });

  it("asks once for five pages of 40 with their totals, and nothing a row doesn't show (search cost)", () => {
    expect(BUCKETS_QUERY.match(/: search\(type: ISSUE, first: 40, query: \$\w+\) \{ issueCount nodes/g)).toHaveLength(5);
    expect(BUCKETS_QUERY).not.toMatch(/labels\(|comments\(/);
    expect(bucketVariables("me", ORGS).myPrs).toBe(bucketQuery("my-pr", "me", ORGS));
  });

  it("links the same search on github.com", () => {
    const url = new URL(bucketSearchUrl("assigned", "me", ORGS));
    expect(url.origin + url.pathname).toBe("https://github.com/search");
    expect(url.searchParams.get("type")).toBe("issues");
    expect(url.searchParams.get("q")).toBe(bucketQuery("assigned", "me", ORGS));
  });
});

describe("mergeBuckets", () => {
  it("dedups repo#number across buckets and unions the reasons", () => {
    const rows = mergeBuckets({
      mentioned: { nodes: [node({ number: 1 }), node({ number: 2 })] },
      assigned: { nodes: [node({ number: 1 })] },
      reviewRequested: { nodes: [node({ number: 1, __typename: "PullRequest", isDraft: true })] },
    });
    expect(rows).toHaveLength(2);
    expect([...rows.find((r) => r.number === 1)!.reasons].sort()).toEqual(["assigned", "mentioned", "review-requested"]);
    expect(rows.find((r) => r.number === 2)!.reasons).toEqual(new Set(["mentioned"]));
  });

  it("does not collide the same number across different repos", () => {
    const rows = mergeBuckets({
      mentioned: { nodes: [node({ number: 7 })] },
      assigned: { nodes: [node({ number: 7, repository: { nameWithOwner: "acme-labs/robots" } })] },
    });
    expect(rows.map((r) => r.key).sort()).toEqual(["acme-labs/robots#7", "acme/app#7"]);
  });

  it("sorts updatedAt desc", () => {
    const rows = mergeBuckets({
      mentioned: {
        nodes: [
          node({ number: 1, updatedAt: "2026-01-01T00:00:00Z" }),
          node({ number: 2, updatedAt: "2026-01-03T00:00:00Z" }),
          node({ number: 3, updatedAt: "2026-01-02T00:00:00Z" }),
        ],
      },
    });
    expect(rows.map((r) => r.number)).toEqual([2, 3, 1]);
  });

  it("keeps the freshest copy of a duplicated item but preserves the reason union", () => {
    const [row] = mergeBuckets({
      mentioned: { nodes: [node({ number: 1, title: "old", updatedAt: "2026-01-01T00:00:00Z" })] },
      myPrs: { nodes: [node({ number: 1, title: "new", __typename: "PullRequest", updatedAt: "2026-01-05T00:00:00Z" })] },
    });
    expect(row).toMatchObject({ title: "new", kind: "pr" });
    expect([...row.reasons].sort()).toEqual(["mentioned", "my-pr"]);
  });

  it("reads a PR's checks and draft state; issues have neither", () => {
    const rows = mergeBuckets({
      myPrs: {
        nodes: [
          node({ number: 1, __typename: "PullRequest", commits: checks("FAILURE"), updatedAt: "2026-01-04T00:00:00Z" }),
          node({ number: 2, __typename: "PullRequest", isDraft: true, commits: { nodes: [{ commit: { statusCheckRollup: null } }] }, updatedAt: "2026-01-03T00:00:00Z" }),
        ],
      },
      assigned: { nodes: [node({ number: 3, commits: checks("SUCCESS"), updatedAt: "2026-01-02T00:00:00Z" })] },
    });
    expect(rows.map((r) => [r.number, r.ci, r.isDraft])).toEqual([
      [1, "failure", false],
      [2, null, true],
      [3, null, false],
    ]);
  });

  it("tolerates nulls, missing authors and missing buckets", () => {
    const rows = mergeBuckets({ mentioned: { nodes: [null, node({ number: 9, author: null })] }, strandlyPrs: null });
    expect(rows).toHaveLength(1);
    expect(rows[0]).toMatchObject({ key: "acme/app#9", repo: "acme/app", author: null });
    expect(mergeBuckets({})).toEqual([]);
  });
});

describe("filterRows / sortRows / parseFilter", () => {
  const rows = mergeBuckets({
    mentioned: { nodes: [node({ number: 1 }), node({ number: 2 })] },
    myPrs: { nodes: [node({ number: 2, __typename: "PullRequest" })] },
  });

  it("a reason keeps the rows carrying it", () => {
    expect(filterRows(rows, "mentioned").map((r) => r.number).sort()).toEqual([1, 2]);
    expect(filterRows(rows, "my-pr").map((r) => r.number)).toEqual([2]);
    expect(filterRows(rows, "assigned")).toEqual([]);
  });

  it("sortRows is stable on ties and does not mutate", () => {
    const tie = mergeBuckets({ mentioned: { nodes: [node({ number: 5 }), node({ number: 4 })] } });
    const input = [tie[1], tie[0]];
    expect(sortRows(input).map((r) => r.number)).toEqual([4, 5]);
    expect(input.map((r) => r.number)).toEqual([5, 4]);
  });

  it("reads a ?filter= value, anything unknown as all", () => {
    expect(parseFilter("review-requested")).toBe("review-requested");
    expect(parseFilter("everything")).toBe("all");
    expect(parseFilter(null)).toBe("all");
  });
});

describe("bucketCounts and cappedReasons", () => {
  const res: BucketsResponse = {
    mentioned: { issueCount: 41, nodes: [node({ number: 1 })] },
    myPrs: { issueCount: 1, nodes: [node({ number: 2 })] },
    assigned: { issueCount: 2, nodes: [null, node({ number: 3 })] },
    strandlyPrs: { nodes: [node({ number: 4 }), node({ number: 5 })] },
    reviewRequested: null,
  };

  it("counts every match GitHub reports, else the nodes loaded", () => {
    expect(bucketCounts(res)).toEqual({ mentioned: 41, "my-pr": 1, assigned: 2, "strandly-pr": 2, "review-requested": 0 });
  });

  it("flags buckets whose page was full, ignoring nulls", () => {
    expect(cappedReasons(res)).toEqual(["mentioned", "assigned"]);
    expect(cappedReasons({})).toEqual([]);
  });
});
