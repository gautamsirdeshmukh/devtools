/**
 * Pipelines — the pure half of the feature: labels, the packet a run page opens on, what Approve
 * publishes in plain words, and the decision request and its outcome. Tested in pipeline.test.ts.
 */
import { ApiError } from "../../api/errors";
import type {
  DecisionOutcome,
  DecisionRequest,
  FindingTier,
  NeedsYouItem,
  OwnerDecision,
  PacketDecision,
  PacketFinding,
  PacketVerdict,
  PipelineName,
  PublishAction,
  RunDetail,
  RunStatus,
  RunSubject,
  RunSummary,
} from "../../api/types";
import { itemLink } from "../../lib/links";
import type { Status } from "../../ui";

export const PIPELINE_LABELS: Record<PipelineName, string> = {
  implement: "Implement",
  port: "Port",
  "review-own": "Review own PR",
  "review-others": "Review a PR",
};

export const STATUS_BADGES: Record<RunStatus, { label: string; tone: Status }> = {
  PENDING: { label: "pending", tone: "none" },
  RUNNING: { label: "running", tone: "running" },
  SUCCEEDED: { label: "succeeded", tone: "done" },
  FAILED: { label: "failed", tone: "failed" },
  TIMED_OUT: { label: "timed out", tone: "failed" },
  STOPPED: { label: "stopped", tone: "none" },
};

export const VERDICT_BADGES: Record<PacketVerdict, { label: string; tone: Status }> = {
  ready: { label: "Ready", tone: "done" },
  needs_decision: { label: "Needs a decision", tone: "needs" },
  stopped: { label: "Stopped", tone: "none" },
  review_ready: { label: "Review ready", tone: "done" },
};

export const NEEDS_YOU_LABELS: Record<NeedsYouItem["kind"], string> = {
  dispute: "Dispute",
  open_question: "Open question",
  unverified_risk: "Unverified risk",
  stuck: "Stuck",
  parity_gap: "Parity gap",
};

export const TIER_TONES: Record<FindingTier, Status> = { red: "failed", yellow: "needs", white: "none" };

const TIERS: FindingTier[] = ["red", "yellow", "white"];

/** `owner/repo#123`. */
export function subjectLabel(subject: Pick<RunSubject, "repo" | "number">): string {
  return `${subject.repo}#${subject.number}`;
}

/** The subject's page in the portal. */
export function subjectLink(subject: RunSubject): string {
  return itemLink(subject.repo, subject.pull_request ? "pr" : "issue", subject.number);
}

/**
 * The packet a run page opens on: `?packet=<seq>` when the run has it, else the packet the run
 * waits on, else the newest. Null while the run has no packet.
 */
export function defaultPacketSeq(detail: RunDetail, requested: string | null): number | null {
  const seqs = detail.packets.map((p) => p.seq);
  if (requested !== null && /^\d+$/.test(requested) && seqs.includes(Number(requested))) return Number(requested);
  const { awaiting } = detail.run;
  if (awaiting !== null && seqs.includes(awaiting)) return awaiting;
  return seqs.length ? Math.max(...seqs) : null;
}

/** Whether the owner can still decide this packet: the run is waiting on it. */
export function canDecide(run: RunSummary, packet: { seq: number; state: string }): boolean {
  return packet.state === "awaiting" && run.awaiting === packet.seq;
}

/** Append a page of runs, dropping any already listed. */
export function mergeRuns(loaded: RunSummary[], page: RunSummary[]): RunSummary[] {
  const seen = new Set(loaded.map((r) => r.run_id));
  return [...loaded, ...page.filter((r) => !seen.has(r.run_id))];
}

const REVIEW_EVENTS: Record<string, string> = {
  approve: "an approving review",
  request_changes: "a review requesting changes",
  comment: "a review comment",
};

function plural(n: number, one: string): string {
  return `${n} ${one}${n === 1 ? "" : "s"}`;
}

/** One `on_approve` action in plain words, plus the text it would post, if any. */
export function publishSummary(action: PublishAction): { summary: string; body?: string } {
  switch (action.kind) {
    case "push_branch":
      return { summary: `Push commit ${action.commit.slice(0, 7)} to ${action.branch} on ${action.repo}` };
    case "open_pull_request":
      return { summary: `Open a pull request on ${action.repo} from ${action.head} into ${action.base}: “${action.title}”`, body: action.body };
    case "post_review": {
      const { event, comments, body } = action.review;
      const inline = comments.length ? ` with ${plural(comments.length, "inline comment")}` : "";
      return { summary: `Post ${REVIEW_EVENTS[event] ?? `a ${event} review`} on ${subjectLabel(action)}${inline}`, body };
    }
    case "reply_to_thread":
      return { summary: `Reply on a review thread of ${subjectLabel(action)}`, body: action.body };
    case "comment":
      return { summary: `Comment on ${subjectLabel(action)}`, body: action.body };
    case "file_issue":
      return { summary: `File an issue on ${action.issue.repo}: “${action.issue.title}”`, body: action.issue.body };
  }
}

function decisionLabel(decision: PacketDecision): string {
  return { approve: "Approved", send_back: "Sent back", discard: "Discarded" }[decision.kind];
}

/** `portal:alice` → `@alice in the portal`; `slack:U1` → `U1 in Slack`; `iam:role` → `role (IAM)`. */
export function deciderLabel(decidedBy: string): string {
  const [source, ...rest] = decidedBy.split(":");
  const who = rest.join(":");
  if (!who) return decidedBy;
  if (source === "portal") return `@${who} in the portal`;
  if (source === "slack") return `${who} in Slack`;
  if (source === "iam") return `${who} (IAM)`;
  return decidedBy;
}

/** "Approved by @alice in the portal". */
export function decisionLine(decision: OwnerDecision): string {
  return `${decisionLabel(decision.decision)} by ${deciderLabel(decision.decided_by)}`;
}

export const NOTES_MAX = 4000;

/** Why these send-back notes can't be sent, or null when they can. */
export function notesError(notes: string): string | null {
  if (!notes.trim()) return "Say what to change.";
  if (notes.trim().length > NOTES_MAX) return `At most ${NOTES_MAX} characters.`;
  return null;
}

/** The decision body: `choices` maps a needs-you item's index to the index of the chosen option. */
export function buildDecision(decision: PacketDecision, choices: Readonly<Record<number, number>>, digest: string): DecisionRequest {
  const items = Object.entries(choices)
    .map(([item, choice]) => ({ item: Number(item), choice }))
    .sort((a, b) => a.item - b.item);
  const body = decision.kind === "send_back" ? { kind: "send_back" as const, notes: decision.notes.trim() } : decision;
  return { decision: body, items, digest };
}

/** What a decision attempt came to, for the result banner. */
export function outcomeSummary(outcome: DecisionOutcome): { tone: Status; title: string; message: string } {
  if (outcome.accepted) {
    const message = {
      approve: "The factory publishes what the packet listed.",
      send_back: "The run goes back into the pipeline with your notes.",
      discard: "The run stops without publishing anything.",
    }[outcome.decision.decision.kind];
    return { tone: "done", title: decisionLabel(outcome.decision.decision), message };
  }
  if (outcome.reason === "already_decided")
    return { tone: "needs", title: "Already decided", message: `${decisionLine(outcome.decision)} first; that decision stands.` };
  return { tone: "none", title: "No longer waiting", message: "The run stopped waiting on this packet, so nothing was recorded." };
}

/** The dashboard API's answer to anyone but the deployment's owner. */
export function isOwnerOnly(e: unknown): boolean {
  return e instanceof ApiError && e.status === 403;
}

/** Findings grouped red, yellow, white; empty tiers left out. */
export function findingsByTier(findings: PacketFinding[]): [FindingTier, PacketFinding[]][] {
  return TIERS.map((tier) => [tier, findings.filter((f) => f.tier === tier)] as [FindingTier, PacketFinding[]]).filter(
    ([, list]) => list.length > 0,
  );
}

/** `url` when it is http(s), so packet text can never supply a `javascript:` link. */
export function safeHttpUrl(url: string | null): string | null {
  return url && /^https?:\/\//i.test(url) ? url : null;
}

/** An event's detail as one line of `key: value` pairs. */
export function eventDetail(detail: Record<string, unknown>): string {
  return Object.entries(detail)
    .map(([k, v]) => `${k}: ${typeof v === "string" ? v : JSON.stringify(v)}`)
    .join(" · ");
}
