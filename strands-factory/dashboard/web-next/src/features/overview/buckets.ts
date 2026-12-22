/**
 * The Overview's filters: every open issue and PR that involves you, in five reason buckets. One
 * aliased GraphQL `search(type: ISSUE)` query (each bucket org-scoped, `is:open`, `first: 40`),
 * then a merge that dedups by `repo#number`, unions the reasons, and sorts newest first. No React,
 * no fetch.
 */
import { agentQueryLogin } from "../../lib/team";
import { ciState, type CiState } from "../pulls/data";

/** Why an item is listed. An item may carry several. */
export type Reason = "mentioned" | "my-pr" | "strandly-pr" | "assigned" | "review-requested";

/** Filter menu order. */
export const REASONS: readonly Reason[] = ["mentioned", "my-pr", "strandly-pr", "assigned", "review-requested"];

/** `filter` names the filter; `label` tags a row; `empty` is the list's empty state. */
export const REASON_META: Record<Reason, { filter: string; label: string; empty: string }> = {
  mentioned: { filter: "Mentioned", label: "Mentioned", empty: "Nothing open mentions you." },
  "my-pr": { filter: "My PRs", label: "My PR", empty: "You have no open pull requests." },
  "strandly-pr": { filter: "Strandly", label: "Strandly PR", empty: "Strandly has no open pull requests." },
  assigned: { filter: "Assigned", label: "Assigned", empty: "Nothing open is assigned to you." },
  "review-requested": { filter: "Review requested", label: "Review requested", empty: "Nobody is waiting on your review." },
};

/** GraphQL alias per reason: fixed, so the response shape is known. */
const ALIAS: Record<Reason, string> = {
  mentioned: "mentioned",
  "my-pr": "myPrs",
  "strandly-pr": "strandlyPrs",
  assigned: "assigned",
  "review-requested": "reviewRequested",
};

/** The operation name; the mock GitHub client answers this query by name. */
export const BUCKETS_QUERY_NAME = "OverviewFilters";

export const PAGE_SIZE = 40;

/** `"all"` (the Needs-you view) or one reason. */
export type Filter = "all" | Reason;

/** A filter's name: the heading and its menu item. */
export function filterLabel(f: Filter): string {
  return f === "all" ? "Needs you" : REASON_META[f].filter;
}

/** A `?filter=` value as a filter; anything unknown is `"all"`. */
export function parseFilter(value: string | null | undefined): Filter {
  return (REASONS as readonly string[]).includes(value ?? "") ? (value as Reason) : "all";
}

const orgClause = (orgs: string[]): string => (orgs.length ? orgs : ["__unconfigured__"]).map((o) => `org:${o}`).join(" ");

/** The search string for one reason bucket. */
export function bucketQuery(reason: Reason, login: string, orgs: string[]): string {
  const base = `${orgClause(orgs)} is:open sort:updated-desc`;
  switch (reason) {
    case "mentioned":
      return `${base} mentions:${login}`;
    case "my-pr":
      return `${base} is:pr author:${login}`;
    case "strandly-pr":
      return `${base} is:pr author:${agentQueryLogin()}`;
    case "assigned":
      return `${base} assignee:${login}`;
    case "review-requested":
      return `${base} is:pr review-requested:${login}`;
  }
}

/** The same search on github.com, for the items past the first page. */
export function bucketSearchUrl(reason: Reason, login: string, orgs: string[]): string {
  return `https://github.com/search?type=issues&q=${encodeURIComponent(bucketQuery(reason, login, orgs))}`;
}

// Only what a row renders: five buckets of 40 nodes make every extra connection a real search cost.
const NODE_FIELDS = `
  __typename
  ... on Issue {
    number title url updatedAt
    author { login }
    repository { nameWithOwner }
  }
  ... on PullRequest {
    number title url updatedAt isDraft
    author { login }
    repository { nameWithOwner }
    commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
  }`;

/** The single aliased query. Search strings travel as variables ({@link bucketVariables}), so the document is constant. */
export const BUCKETS_QUERY = `query ${BUCKETS_QUERY_NAME}(${REASONS.map((r) => `$${ALIAS[r]}: String!`).join(", ")}) {
${REASONS.map((r) => `  ${ALIAS[r]}: search(type: ISSUE, first: ${PAGE_SIZE}, query: $${ALIAS[r]}) { issueCount nodes {${NODE_FIELDS}\n  } }`).join("\n")}
}`;

/** Variables for {@link BUCKETS_QUERY}: alias to search string. */
export function bucketVariables(login: string, orgs: string[]): Record<string, string> {
  return Object.fromEntries(REASONS.map((r) => [ALIAS[r], bucketQuery(r, login, orgs)]));
}

// --- Response shape --------------------------------------------------------------------------------

export interface SearchNode {
  __typename: "Issue" | "PullRequest";
  number: number;
  title: string;
  url: string;
  updatedAt: string;
  author: { login: string } | null;
  repository: { nameWithOwner: string };
  isDraft?: boolean;
  commits?: { nodes?: ({ commit?: { statusCheckRollup?: { state?: string } | null } | null } | null)[] | null } | null;
}

export interface SearchBucket {
  issueCount?: number;
  nodes: (SearchNode | null)[] | null;
}

/** Response of {@link BUCKETS_QUERY}: one bucket per alias. */
export type BucketsResponse = Partial<Record<string, SearchBucket | null>>;

// --- Rows -------------------------------------------------------------------------------------------

export interface ReasonRow {
  /** `owner/repo#number`. */
  key: string;
  kind: "issue" | "pr";
  repo: string;
  number: number;
  title: string;
  url: string;
  updatedAt: string;
  author: string | null;
  isDraft: boolean;
  /** The head commit's combined checks; null for issues and PRs without checks. */
  ci: CiState;
  reasons: Set<Reason>;
}

function toRow(n: SearchNode, reason: Reason): ReasonRow {
  const repo = n.repository.nameWithOwner;
  const pr = n.__typename === "PullRequest";
  return {
    key: `${repo}#${n.number}`,
    kind: pr ? "pr" : "issue",
    repo,
    number: n.number,
    title: n.title,
    url: n.url,
    updatedAt: n.updatedAt,
    author: n.author?.login ?? null,
    isDraft: n.isDraft ?? false,
    ci: pr ? ciState(n.commits?.nodes?.[0]?.commit?.statusCheckRollup?.state) : null,
    reasons: new Set([reason]),
  };
}

/** Newest-updated first; ties by `repo#number` for stability. */
export function sortRows(rows: ReasonRow[]): ReasonRow[] {
  return [...rows].sort((a, b) => {
    const d = Date.parse(b.updatedAt) - Date.parse(a.updatedAt);
    if (d !== 0 && Number.isFinite(d)) return d;
    return a.key.localeCompare(b.key);
  });
}

/**
 * Merge the buckets into one deduped, sorted list. The same `repo#number` from several buckets
 * becomes one row whose `reasons` is the union; the freshest `updatedAt` wins for the row data.
 */
export function mergeBuckets(res: BucketsResponse): ReasonRow[] {
  const byKey = new Map<string, ReasonRow>();
  for (const reason of REASONS) {
    for (const n of res[ALIAS[reason]]?.nodes ?? []) {
      if (!n || !n.repository?.nameWithOwner || typeof n.number !== "number") continue;
      const row = toRow(n, reason);
      const prev = byKey.get(row.key);
      if (!prev) {
        byKey.set(row.key, row);
        continue;
      }
      prev.reasons.add(reason);
      if (Date.parse(row.updatedAt) > Date.parse(prev.updatedAt)) byKey.set(row.key, { ...row, reasons: prev.reasons });
    }
  }
  return sortRows([...byKey.values()]);
}

export function filterRows(rows: readonly ReasonRow[], reason: Reason): ReasonRow[] {
  return rows.filter((r) => r.reasons.has(reason));
}

const loaded = (bucket: SearchBucket | null | undefined): number => (bucket?.nodes ?? []).filter(Boolean).length;

/** Each chip's count: GitHub's `issueCount` for the bucket (every match, past the first page too). */
export function bucketCounts(res: BucketsResponse): Record<Reason, number> {
  const out = {} as Record<Reason, number>;
  for (const reason of REASONS) {
    const bucket = res[ALIAS[reason]];
    out[reason] = typeof bucket?.issueCount === "number" ? bucket.issueCount : loaded(bucket);
  }
  return out;
}

/** Reasons whose first page was full (`issueCount` above the nodes returned): older items are only on GitHub. */
export function cappedReasons(res: BucketsResponse): Reason[] {
  return REASONS.filter((reason) => {
    const bucket = res[ALIAS[reason]];
    return !!bucket && typeof bucket.issueCount === "number" && bucket.issueCount > loaded(bucket);
  });
}
