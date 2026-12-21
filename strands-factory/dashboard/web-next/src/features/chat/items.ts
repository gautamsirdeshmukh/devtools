/**
 * GitHub pull requests and issues a Strandly reply links to, shown as compact cards under it, and
 * the small summary a card and its side panel read from the GitHub issues API.
 */

export interface LinkedItem {
  /** `owner/repo` as written in the link. */
  repo: string;
  kind: "pr" | "issue";
  number: number;
  url: string;
}

/** The identity of an item, case-insensitive like GitHub names. */
export function itemKey(item: Pick<LinkedItem, "repo" | "number">): string {
  return `${item.repo.toLowerCase()}#${item.number}`;
}

const ITEM_URL = /https?:\/\/github\.com\/([A-Za-z0-9-]+)\/([A-Za-z0-9._-]+)\/(pull|issues)\/(\d+)(?!\d)/g;

/** The pull requests and issues `text` links to, in order of first mention, at most `max`. */
export function linkedItems(text: string | undefined, max = 3): LinkedItem[] {
  if (!text) return [];
  const out: LinkedItem[] = [];
  const seen = new Set<string>();
  for (const m of text.matchAll(ITEM_URL)) {
    const [, owner, name, seg, num] = m;
    const repo = `${owner}/${name.replace(/\.git$/, "")}`;
    const number = Number(num);
    const key = itemKey({ repo, number });
    if (seen.has(key)) continue;
    seen.add(key);
    const kind = seg === "pull" ? "pr" : "issue";
    out.push({ repo, kind, number, url: `https://github.com/${repo}/${seg}/${number}` });
    if (out.length >= max) break;
  }
  return out;
}

export type ItemState = "open" | "draft" | "merged" | "closed";

export interface ItemSummary {
  title: string;
  state: ItemState;
  isPr: boolean;
  author?: string;
  updatedAt?: string;
  /** The description, as Markdown. */
  body?: string;
  labels: string[];
  comments?: number;
}

/** A GitHub REST issue (which also describes a pull request) as a summary, or null when unreadable. */
export function summarizeItem(raw: unknown): ItemSummary | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  if (typeof r.title !== "string") return null;
  const pr = r.pull_request && typeof r.pull_request === "object" ? (r.pull_request as Record<string, unknown>) : null;
  const open = r.state === "open";
  const state: ItemState = pr?.merged_at ? "merged" : open ? (r.draft === true ? "draft" : "open") : "closed";
  const user = r.user && typeof r.user === "object" ? (r.user as Record<string, unknown>) : null;
  const labels = Array.isArray(r.labels)
    ? r.labels.flatMap((l) => (l && typeof l === "object" && typeof (l as { name?: unknown }).name === "string" ? [(l as { name: string }).name] : []))
    : [];
  return {
    title: r.title,
    state,
    isPr: !!pr,
    author: typeof user?.login === "string" ? user.login : undefined,
    updatedAt: typeof r.updated_at === "string" ? r.updated_at : undefined,
    body: typeof r.body === "string" && r.body.trim() ? r.body : undefined,
    labels,
    comments: typeof r.comments === "number" ? r.comments : undefined,
  };
}

const STATE_LABEL: Record<ItemState, string> = { open: "Open", draft: "Draft", merged: "Merged", closed: "Closed" };

export function stateLabel(state: ItemState): string {
  return STATE_LABEL[state];
}

/** A description cut to a readable excerpt for the side panel, on a paragraph or line break when one is near. */
export function excerpt(body: string, max = 700): string {
  const text = body.replace(/<!--[\s\S]*?-->/g, "").trim();
  if (text.length <= max) return text;
  const cut = text.slice(0, max);
  const at = Math.max(cut.lastIndexOf("\n\n"), cut.lastIndexOf("\n"));
  return `${(at > max * 0.5 ? cut.slice(0, at) : cut).trimEnd()}…`;
}
