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
export const MOCK_VIEWER: GithubViewer = { login: "example-maintainer", name: "Local Maintainer (mock)" };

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

/** The mock's answer to a feature query, by operation name; `undefined` for any query it doesn't answer. */
function mockGraphqlAnswer(query: string): unknown {
  if (/^\s*query\s+OverviewNeedsYou\b/.test(query)) return overviewAnswer(MOCK_VIEWER.login);
  return undefined;
}
