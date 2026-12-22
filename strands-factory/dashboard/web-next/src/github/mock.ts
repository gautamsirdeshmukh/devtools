/**
 * Mock GitHub client — the no-token fallback on the `mock` data source (see GitHubContext). It
 * resolves a demo identity so viewer-dependent UI renders; feature reads (`graphql` / `rest`)
 * reject with MOCK_UNAVAILABLE so every page shows its "add a GitHub token in Settings" state,
 * except the queries answered at the end of this file by operation name. Writes are no-ops that
 * just log.
 */
import { MOCK_UNAVAILABLE, type GitHubClient, type GithubViewer } from "./types";

const delay = (ms = 160) => new Promise((r) => setTimeout(r, ms));

/** The demo identity. */
export const MOCK_VIEWER: GithubViewer = { login: "example-maintainer", name: "Demo account" };

export class MockGitHubClient implements GitHubClient {
  async viewer(): Promise<GithubViewer> {
    await delay(120);
    return MOCK_VIEWER;
  }

  async graphql<T>(query: string): Promise<T> {
    const answer = mockGraphqlAnswer(query);
    if (answer === undefined) throw new Error(MOCK_UNAVAILABLE);
    await delay(240);
    return answer as T;
  }

  async rest<T>(): Promise<T> {
    throw new Error(MOCK_UNAVAILABLE);
  }

  async assign(repo: string, number: number, assignees: string[]): Promise<void> {
    await delay();
    console.info(`[mock] assign ${repo}#${number} → ${assignees.join(", ")}`);
  }

  async addLabels(repo: string, number: number, labels: string[]): Promise<void> {
    await delay();
    console.info(`[mock] label ${repo}#${number} + ${labels.join(", ")}`);
  }

  async removeLabel(repo: string, number: number, label: string): Promise<void> {
    await delay();
    console.info(`[mock] unlabel ${repo}#${number} − ${label}`);
  }

  async postComment(repo: string, number: number, body: string): Promise<void> {
    await delay();
    console.info(`[mock] comment on ${repo}#${number}: ${body.slice(0, 80)}`);
  }
}

// --- Queries the mock answers ---------------------------------------------------------------------

const ago = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();
const HARNESS = { nameWithOwner: "strands-agents/harness-sdk" };
const checksPassing = (n: number) => ({ state: "SUCCESS", contexts: { totalCount: n, checkRunCountsByState: [{ state: "SUCCESS", count: n }], statusContextCountsByState: [] } });

/**
 * The Overview's `OverviewNeedsYou` search (features/overview/github.ts): a review request with a
 * Strandly session, your PR with one failed check, a passing PR of yours, and a recent mention.
 */
function overviewAnswer(login: string) {
  return {
    reviews: {
      nodes: [
        {
          number: 2963,
          title: "Fix dropped final delta in stream handler",
          url: "https://github.com/strands-agents/harness-sdk/pull/2963",
          updatedAt: ago(12),
          author: { login: "dana" },
          repository: HARNESS,
          commits: { nodes: [{ commit: { oid: "9c1e2f04b7a3", committedDate: ago(55), statusCheckRollup: checksPassing(14) } }] },
        },
      ],
    },
    mine: {
      nodes: [
        {
          number: 2954,
          title: "Add jitter to retry backoff",
          url: "https://github.com/strands-agents/harness-sdk/pull/2954",
          updatedAt: ago(34),
          author: { login },
          repository: HARNESS,
          commits: {
            nodes: [
              {
                commit: {
                  oid: "4f2a9b17c0de",
                  committedDate: ago(34),
                  statusCheckRollup: {
                    state: "FAILURE",
                    contexts: {
                      totalCount: 14,
                      checkRunCountsByState: [{ state: "SUCCESS", count: 13 }, { state: "FAILURE", count: 1 }],
                      statusContextCountsByState: [],
                      nodes: [
                        { __typename: "CheckRun", name: "lint", conclusion: "SUCCESS" },
                        { __typename: "CheckRun", name: "test (macos-latest)", conclusion: "FAILURE" },
                        { __typename: "CheckRun", name: "test (ubuntu-latest)", conclusion: "SUCCESS" },
                      ],
                    },
                  },
                },
              },
            ],
          },
        },
        {
          number: 2948,
          title: "Document the retry settings",
          url: "https://github.com/strands-agents/harness-sdk/pull/2948",
          updatedAt: ago(60 * 20),
          author: { login },
          repository: HARNESS,
          commits: { nodes: [{ commit: { oid: "b81d2e9a4c55", committedDate: ago(60 * 21), statusCheckRollup: checksPassing(14) } }] },
        },
      ],
    },
    mentions: {
      nodes: [
        {
          __typename: "Issue",
          number: 2950,
          title: "RFC: session handoff between agents",
          url: "https://github.com/strands-agents/harness-sdk/issues/2950",
          createdAt: ago(60 * 24 * 3),
          updatedAt: ago(300),
          author: { login: "priya" },
          repository: HARNESS,
          comments: {
            totalCount: 23,
            nodes: [
              { author: { login: "marco" }, bodyText: "The transport section is the open question. Streams or polling?", createdAt: ago(60 * 9) },
              {
                author: { login: "priya" },
                bodyText: `Thanks, everyone.\n@${login} would you own the transport section? We need an owner before Friday.`,
                createdAt: ago(300),
              },
            ],
          },
        },
      ],
    },
  };
}

type MockBucket = "mentioned" | "myPrs" | "strandlyPrs" | "assigned" | "reviewRequested";

/** One open item: who wrote it (`you`, `strandly` or a login), its head checks, and the buckets it is in. */
interface MockItem {
  repo: string;
  number: number;
  title: string;
  by: string;
  minutes: number;
  pr?: { checks: "SUCCESS" | "FAILURE" | "PENDING" | null; draft?: boolean };
  in: MockBucket[];
}

/**
 * Everything open that involves you, for the Overview's `OverviewFilters` search: the Needs-you
 * items above plus older mentions, assignments and Strandly's PRs. Review requests match the
 * Needs-you answer (one ready PR, one draft), since every ready request is also a card.
 */
const MOCK_ITEMS: MockItem[] = [
  { repo: "harness-sdk", number: 2963, title: "Fix dropped final delta in stream handler", by: "dana", minutes: 12, pr: { checks: "SUCCESS" }, in: ["reviewRequested"] },
  { repo: "harness-sdk", number: 2971, title: "Move the session store to a pluggable backend", by: "strandly", minutes: 25, pr: { checks: "PENDING", draft: true }, in: ["strandlyPrs", "reviewRequested"] },
  { repo: "harness-sdk", number: 2954, title: "Add jitter to retry backoff", by: "you", minutes: 34, pr: { checks: "FAILURE" }, in: ["myPrs", "assigned"] },
  { repo: "harness-sdk", number: 2968, title: "Bump boto3 to 1.36 and pin botocore", by: "strandly", minutes: 70, pr: { checks: "SUCCESS" }, in: ["strandlyPrs"] },
  { repo: "tools", number: 414, title: "Fix the http_request tool's timeout handling", by: "strandly", minutes: 190, pr: { checks: "FAILURE" }, in: ["strandlyPrs", "mentioned"] },
  { repo: "harness-sdk", number: 2950, title: "RFC: session handoff between agents", by: "priya", minutes: 300, in: ["mentioned", "assigned"] },
  { repo: "harness-sdk", number: 2958, title: "Cap retry backoff so Bedrock 429s don't hang the turn", by: "priya", minutes: 330, pr: { checks: "FAILURE" }, in: ["mentioned"] },
  { repo: "harness-sdk", number: 2966, title: "Stream keepalive for idle Bedrock sockets", by: "strandly", minutes: 420, pr: { checks: "SUCCESS" }, in: ["strandlyPrs"] },
  { repo: "samples", number: 91, title: "Update the samples for the 0.7 release", by: "strandly", minutes: 540, pr: { checks: "PENDING" }, in: ["strandlyPrs"] },
  { repo: "harness-sdk", number: 2948, title: "Document the retry settings", by: "you", minutes: 1200, pr: { checks: "SUCCESS" }, in: ["myPrs"] },
  { repo: "harness-sdk", number: 2960, title: "Add a regression test for dropped stream deltas", by: "strandly", minutes: 1500, pr: { checks: "SUCCESS" }, in: ["strandlyPrs"] },
  { repo: "harness-sdk", number: 2944, title: "Bedrock integ test is slow on a cold start", by: "marco", minutes: 1620, in: ["assigned"] },
  { repo: "tools", number: 405, title: "Stream partial results from the shell tool", by: "you", minutes: 1700, pr: { checks: "PENDING", draft: true }, in: ["myPrs"] },
  { repo: "harness-sdk", number: 2936, title: "Tool calls lose their ids after a retry", by: "ana-costa", minutes: 1900, in: ["mentioned"] },
  { repo: "docs", number: 618, title: "Document the pluggable session backends", by: "strandly", minutes: 2100, pr: { checks: "SUCCESS" }, in: ["strandlyPrs"] },
  { repo: "docs", number: 611, title: "Fix broken links in the MCP tools guide", by: "you", minutes: 2900, pr: { checks: "SUCCESS" }, in: ["myPrs", "mentioned"] },
  { repo: "tools", number: 409, title: "Retry the flaky shell tool tests on macOS", by: "strandly", minutes: 3100, pr: { checks: "FAILURE", draft: true }, in: ["strandlyPrs"] },
  { repo: "docs", number: 615, title: "Draft the 0.7 release notes", by: "strandly", minutes: 4300, pr: { checks: null, draft: true }, in: ["strandlyPrs", "assigned"] },
  { repo: "tools", number: 398, title: "Shell tool hangs on interactive prompts", by: "lee-wong", minutes: 4600, in: ["mentioned"] },
  { repo: "harness-sdk", number: 2921, title: "Add structured output retries to the event loop", by: "you", minutes: 5800, pr: { checks: "SUCCESS" }, in: ["myPrs", "assigned"] },
  { repo: "harness-sdk", number: 2930, title: "Proposal: per-tool timeouts", by: "priya", minutes: 7400, in: ["mentioned"] },
  { repo: "samples", number: 87, title: "Add a multi-agent travel planner sample", by: "you", minutes: 8900, pr: { checks: null }, in: ["myPrs"] },
];

function filtersAnswer(login: string): Record<MockBucket, { issueCount: number; nodes: unknown[] }> {
  const node = (i: MockItem) => {
    const repo = `strands-agents/${i.repo}`;
    return {
      __typename: i.pr ? "PullRequest" : "Issue",
      number: i.number,
      title: i.title,
      url: `https://github.com/${repo}/${i.pr ? "pull" : "issues"}/${i.number}`,
      updatedAt: ago(i.minutes),
      author: { login: i.by === "you" ? login : i.by === "strandly" ? "example-agent" : i.by },
      repository: { nameWithOwner: repo },
      ...(i.pr ? { isDraft: !!i.pr.draft, commits: { nodes: [{ commit: { statusCheckRollup: i.pr.checks ? { state: i.pr.checks } : null } }] } } : {}),
    };
  };
  const bucket = (b: MockBucket) => {
    const nodes = MOCK_ITEMS.filter((i) => i.in.includes(b)).map(node);
    return { issueCount: nodes.length, nodes };
  };
  return {
    mentioned: bucket("mentioned"),
    myPrs: bucket("myPrs"),
    strandlyPrs: bucket("strandlyPrs"),
    assigned: bucket("assigned"),
    reviewRequested: bucket("reviewRequested"),
  };
}

/** The mock's answer to a feature query, by operation name; `undefined` for any query it doesn't answer. */
function mockGraphqlAnswer(query: string): unknown {
  if (/^\s*query\s+OverviewNeedsYou\b/.test(query)) return overviewAnswer(MOCK_VIEWER.login);
  if (/^\s*query\s+OverviewFilters\b/.test(query)) return filtersAnswer(MOCK_VIEWER.login);
  return undefined;
}
