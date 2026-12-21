/**
 * The Overview's GitHub reads: one aliased `search(type: ISSUE)` query for the viewer's review
 * requests, their own open PRs (for failing checks) and recent mentions, plus the pure parser that
 * turns the response into facts. No React, no fetch.
 */

/** The operation name; the mock GitHub client answers this query by name. */
export const OVERVIEW_QUERY_NAME = "OverviewNeedsYou";

export const OVERVIEW_PAGE_SIZE = 20;
/** Mentions older than this are not shown. */
export const MENTION_WINDOW_DAYS = 7;
/** Comments read per mentioned thread, to find who mentioned you and whether you replied. */
export const MENTION_COMMENTS = 5;

const orgClause = (orgs: string[]): string => (orgs.length ? orgs : ["__unconfigured__"]).map((o) => `org:${o}`).join(" ");

/** The three search strings, keyed by alias. */
export function overviewVariables(login: string, orgs: string[], now: number): { reviews: string; mine: string; mentions: string } {
  const base = `${orgClause(orgs)} is:open`;
  const since = new Date(now - MENTION_WINDOW_DAYS * 86_400_000).toISOString().slice(0, 10);
  return {
    reviews: `${base} is:pr draft:false review-requested:${login} sort:updated-desc`,
    mine: `${base} is:pr author:${login} sort:updated-desc`,
    mentions: `${base} mentions:${login} updated:>=${since} sort:updated-desc`,
  };
}

const PULL_FIELDS = "number title url updatedAt author { login } repository { nameWithOwner }";
const ROLLUP_COUNTS = "totalCount checkRunCountsByState { state count } statusContextCountsByState { state count }";
const THREAD_FIELDS = `number title url createdAt updatedAt author { login } repository { nameWithOwner }
    comments(last: ${MENTION_COMMENTS}) { totalCount nodes { author { login } bodyText createdAt } }`;

/**
 * The single query. Review requests read only check counts; your own PRs also read the first 50
 * checks, to name the failed ones. Search strings travel as variables, so the document is constant.
 */
export const OVERVIEW_QUERY = `query ${OVERVIEW_QUERY_NAME}($reviews: String!, $mine: String!, $mentions: String!) {
  reviews: search(type: ISSUE, first: ${OVERVIEW_PAGE_SIZE}, query: $reviews) { nodes { ...OverviewReview } }
  mine: search(type: ISSUE, first: ${OVERVIEW_PAGE_SIZE}, query: $mine) { nodes { ...OverviewMine } }
  mentions: search(type: ISSUE, first: ${OVERVIEW_PAGE_SIZE}, query: $mentions) {
    nodes { __typename ... on Issue { ${THREAD_FIELDS} } ... on PullRequest { ${THREAD_FIELDS} } }
  }
}
fragment OverviewReview on PullRequest {
  ${PULL_FIELDS}
  commits(last: 1) { nodes { commit { oid committedDate statusCheckRollup { state contexts(first: 1) { ${ROLLUP_COUNTS} } } } } }
}
fragment OverviewMine on PullRequest {
  ${PULL_FIELDS}
  commits(last: 1) { nodes { commit { oid committedDate statusCheckRollup { state contexts(first: 50) {
    ${ROLLUP_COUNTS}
    nodes { __typename ... on CheckRun { name conclusion } ... on StatusContext { context state } }
  } } } } }
}`;

// --- Response shape --------------------------------------------------------------------------------

interface StateCount {
  state: string;
  count: number;
}

interface RawContext {
  __typename?: string;
  name?: string;
  conclusion?: string | null;
  context?: string;
  state?: string;
}

interface RawPull {
  number?: number;
  title?: string;
  url?: string;
  updatedAt?: string;
  author?: { login: string } | null;
  repository?: { nameWithOwner: string } | null;
  commits?: {
    nodes?: ({
      commit?: {
        oid?: string;
        committedDate?: string;
        statusCheckRollup?: {
          state?: string;
          contexts?: {
            totalCount?: number;
            checkRunCountsByState?: StateCount[] | null;
            statusContextCountsByState?: StateCount[] | null;
            nodes?: (RawContext | null)[] | null;
          } | null;
        } | null;
      } | null;
    } | null)[] | null;
  } | null;
}

interface RawThread {
  __typename?: string;
  number?: number;
  title?: string;
  url?: string;
  createdAt?: string;
  updatedAt?: string;
  author?: { login: string } | null;
  repository?: { nameWithOwner: string } | null;
  comments?: {
    totalCount?: number;
    nodes?: ({ author?: { login: string } | null; bodyText?: string; createdAt?: string } | null)[] | null;
  } | null;
}

/** Response of {@link OVERVIEW_QUERY}. */
export interface OverviewResponse {
  reviews?: { nodes?: (RawPull | null)[] | null } | null;
  mine?: { nodes?: (RawPull | null)[] | null } | null;
  mentions?: { nodes?: (RawThread | null)[] | null } | null;
}

// --- Facts ------------------------------------------------------------------------------------------

/** A head commit's checks. `state` is GitHub's rollup state (SUCCESS, FAILURE, ERROR, PENDING, ...). */
export interface CheckSummary {
  state: string;
  total: number;
  failed: number;
  pending: number;
  /** Names of failed checks among those read (at most the first 50 contexts). */
  failedNames: string[];
}

export interface PullFacts {
  repo: string;
  number: number;
  title: string;
  url: string;
  updatedAt: string;
  author: string | null;
  headSha: string | null;
  /** When the head commit was made: Strandly's take on its checks must be newer. */
  headAt: string | null;
  checks: CheckSummary | null;
}

export interface MentionFacts {
  repo: string;
  number: number;
  kind: "issue" | "pr";
  title: string;
  url: string;
  createdAt: string;
  updatedAt: string;
  author: string | null;
  comments: number;
  /** The newest comment that mentions you, when it is among the last few. */
  mention: { by: string; at: string; quote: string } | null;
  /** You commented after the mention. */
  replied: boolean;
}

export interface OverviewGitHubFacts {
  reviews: PullFacts[];
  mine: PullFacts[];
  mentions: MentionFacts[];
}

const FAILED_RUN = new Set(["FAILURE", "TIMED_OUT", "STARTUP_FAILURE", "ACTION_REQUIRED", "CANCELLED"]);
const PENDING_RUN = new Set(["IN_PROGRESS", "QUEUED", "PENDING", "WAITING", "REQUESTED"]);
const FAILED_STATUS = new Set(["FAILURE", "ERROR"]);
const PENDING_STATUS = new Set(["PENDING", "EXPECTED"]);

function sum(counts: StateCount[] | null | undefined, states: Set<string>): number {
  return (counts ?? []).reduce((n, c) => (states.has(c.state) ? n + (c.count || 0) : n), 0);
}

function parseChecks(raw: NonNullable<NonNullable<NonNullable<RawPull["commits"]>["nodes"]>[number]>["commit"]): CheckSummary | null {
  const rollup = raw?.statusCheckRollup;
  if (!rollup?.state) return null;
  const ctx = rollup.contexts;
  const runs = ctx?.checkRunCountsByState;
  const statuses = ctx?.statusContextCountsByState;
  const failedNames: string[] = [];
  for (const n of ctx?.nodes ?? []) {
    if (!n) continue;
    if (n.__typename === "CheckRun" && n.name && n.conclusion && FAILED_RUN.has(n.conclusion)) failedNames.push(n.name);
    if (n.__typename === "StatusContext" && n.context && n.state && FAILED_STATUS.has(n.state)) failedNames.push(n.context);
  }
  return {
    state: rollup.state,
    total: ctx?.totalCount ?? 0,
    failed: sum(runs, FAILED_RUN) + sum(statuses, FAILED_STATUS),
    pending: sum(runs, PENDING_RUN) + sum(statuses, PENDING_STATUS),
    failedNames,
  };
}

function parsePull(n: RawPull | null): PullFacts | null {
  const repo = n?.repository?.nameWithOwner;
  if (!n || !repo || typeof n.number !== "number") return null;
  const commit = n.commits?.nodes?.[0]?.commit ?? null;
  return {
    repo,
    number: n.number,
    title: n.title ?? "",
    url: n.url ?? `https://github.com/${repo}/pull/${n.number}`,
    updatedAt: n.updatedAt ?? "",
    author: n.author?.login ?? null,
    headSha: commit?.oid ?? null,
    headAt: commit?.committedDate ?? null,
    checks: parseChecks(commit),
  };
}

const sameLogin = (a: string | null | undefined, b: string) => !!a && a.toLowerCase() === b.toLowerCase();

/** Does `text` mention `@login` as a whole handle? */
export function mentions(text: string, login: string): boolean {
  const escaped = login.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`(^|[^\\w-])@${escaped}(?![\\w-])`, "i").test(text);
}

/**
 * The line of a comment that mentions `@login`, without the handle, trimmed to `max` characters:
 * `"@sam would you own transport?"` → `"Would you own transport?"`.
 */
export function mentionQuote(text: string, login: string, max = 160): string {
  const line = text.split(/\r?\n/).find((l) => mentions(l, login)) ?? text;
  const escaped = login.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  let quote = line
    .replace(new RegExp(`@${escaped}(?![\\w-])`, "ig"), "")
    .replace(/\s+/g, " ")
    .replace(/^[\s,:;.!-]+/, "")
    .trim();
  if (!quote) return "";
  quote = quote[0].toUpperCase() + quote.slice(1);
  return quote.length > max ? `${quote.slice(0, max - 1).trimEnd()}…` : quote;
}

function parseThread(n: RawThread | null, login: string): MentionFacts | null {
  const repo = n?.repository?.nameWithOwner;
  if (!n || !repo || typeof n.number !== "number") return null;
  const comments = (n.comments?.nodes ?? []).filter((c): c is NonNullable<typeof c> => !!c);
  let mentionIdx = -1;
  comments.forEach((c, i) => {
    if (!sameLogin(c.author?.login, login) && mentions(c.bodyText ?? "", login)) mentionIdx = i;
  });
  const mine = (i: number) => sameLogin(comments[i]?.author?.login, login);
  const replied = comments.some((_, i) => i > mentionIdx && mine(i));
  const hit = mentionIdx >= 0 ? comments[mentionIdx] : null;
  const kind = n.__typename === "PullRequest" ? "pr" : "issue";
  return {
    repo,
    number: n.number,
    kind,
    title: n.title ?? "",
    url: n.url ?? `https://github.com/${repo}/${kind === "pr" ? "pull" : "issues"}/${n.number}`,
    createdAt: n.createdAt ?? "",
    updatedAt: n.updatedAt ?? "",
    author: n.author?.login ?? null,
    comments: n.comments?.totalCount ?? comments.length,
    mention: hit ? { by: hit.author?.login ?? "someone", at: hit.createdAt ?? "", quote: mentionQuote(hit.bodyText ?? "", login) } : null,
    replied,
  };
}

/** Turn the query's response into facts; malformed nodes are skipped. */
export function parseOverview(res: OverviewResponse | null | undefined, login: string): OverviewGitHubFacts {
  const pulls = (nodes: (RawPull | null)[] | null | undefined) =>
    (nodes ?? []).map(parsePull).filter((p): p is PullFacts => !!p);
  return {
    reviews: pulls(res?.reviews?.nodes),
    mine: pulls(res?.mine?.nodes),
    mentions: (res?.mentions?.nodes ?? []).map((n) => parseThread(n, login)).filter((m): m is MentionFacts => !!m),
  };
}
