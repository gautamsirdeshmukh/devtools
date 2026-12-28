import type { WorkProduct } from "../types/workProduct";

/**
 * One normalized streamed chat event, mirroring the runtime's `HarnessEvent` as the poll route
 * relays it in `events[]` (see dashboard/api/handler.py `_chat`). `kind` drives rendering; the payload varies by kind:
 *   - "turn_start"  — `data.reason` names the boundary ("start" | "resume" | …)
 *   - "text"        — `text` is a streamed delta of the agent's reply
 *   - "tool_start"  — `tool` name + `toolUseId`; `data.input` is the (possibly partial) arguments
 *   - "tool_input"  — the call's COMPLETE arguments, keyed by the same `toolUseId`
 *   - "tool_result" — `data.status` + `data.content` (a list of `{text}` blocks)
 *   - "retry"       — a transient model error; the turn is being re-run
 *   - "status"      — `text`: a runtime step before the agent's output (copying attachments)
 */
export interface ChatEvent {
  kind: string;
  text?: string;
  tool?: string;
  toolUseId?: string;
  data?: {
    reason?: string;
    input?: string;
    status?: string;
    content?: { text?: string }[];
    /** tool_stream payload: the nested event's own kind ("tool_start" | "tool_result" | "text"). */
    kind?: string;
    /** tool_stream payload: the SUBAGENT's tool name (the outer `tool` is the streaming parent's). */
    tool?: string;
    /** tool_stream payload: a narration delta from the subagent. */
    text?: string;
    [k: string]: unknown;
  };
}

/** POST /api/chat launch result — a fire-and-forget turn on the session. */
export interface ChatLaunch {
  taskId: string;
  // "starting": sent, but the session is cold-starting — no task id yet (the run appears shortly).
  // A run already going on the session is superseded by this one (it ends "cancelled").
  status: string; // "accepted" | "rejected" | "starting"
  reason?: string;
  error?: string;
}

/**
 * GET /api/chat poll result, with the since-cursor streaming fields. `events` are the run's
 * buffered events at/after the cursor we sent; `nextSeq` is the cursor to send next. `result` /
 * `lastTurnResult` carry the finished turn's text on a terminal poll.
 */
export interface ChatPoll {
  // "cancelled": stopped, or superseded by a newer message on the session.
  status: string; // "running" | "completed" | "cancelled" | "failed" | "unknown"
  events: ChatEvent[];
  nextSeq?: number;
  result?: string;
  lastTurnResult?: string | null;
  error?: string;
}

/** The GitHub item a portal view has on screen — the `viewing` half of `InvocationContext`. */
export interface ViewingRef {
  type: "issue" | "pr" | "discussion";
  /** "owner/repo" */
  repo: string;
  number: number;
  url?: string;
}

/**
 * Ambient UI state sent with a chat turn — what the user is CURRENTLY viewing (the issue/PR of the
 * triage/review pane), so "what do you think about this one?" reaches the agent without a pasted
 * URL. Forwarded by /api/chat as the invoke payload's `invocationContext`; the runtime injects it
 * per turn as a clearly-labeled block. Purely additive: nothing is gated on it, and chat works identically
 * without it.
 */
export interface InvocationContext {
  /** The calling application, e.g. "maintainer-portal". */
  surface: string;
  /** The view within it, e.g. "triage" | "review" | "chat". */
  view?: string;
  viewing?: ViewingRef;
  /**
   * Who is talking — the signed-in maintainer's GitHub identity (the `viewer` of their browser
   * token, cached in auth.tsx), so the agent knows whose "I"/"me" it is hearing. Stamped centrally
   * by AgentChat at send time; anonymous (no token) turns simply omit it.
   */
  user?: { login: string; name?: string };
  /**
   * The user's Personalization text from Settings — free text about who they are / how they
   * want answers (see lib/userContext). Rendered by the runtime inside the same labeled ambient
   * block; clamped client-side to USER_CONTEXT_MAX_CHARS.
   */
  userContext?: string;
}

/** Options for launching a chat turn from the portal. */
export interface StartChatOptions {
  /** Provenance recorded on the run ledger. Defaults to "portal:chat". Never "post" (that is the publish path). */
  triggerSource?: string;
  /** Ambient UI state (what the user is viewing) to ride along with this turn. */
  invocationContext?: InvocationContext;
  /** This turn's harness model string, passed through; omitted runs the deployment's default. */
  model?: string;
  /** This turn's harness effort, passed through; omitted runs the model's default effort. */
  effort?: string;
  /** Files already uploaded with `createUpload` + `uploadFile`; the agent gets them in its sandbox. */
  attachments?: ChatAttachment[];
  /**
   * A preset personality id (`terse`, `chill`, `hype`) for this turn's voice; omitted is the
   * deployment's default voice. The runtime owns the voice text.
   */
  personality?: string;
  /**
   * `true` for one-tap actions (Overview and chat buttons): if the session is already running, the
   * runtime answers `rejected` instead of superseding that run. Typed messages leave it unset.
   */
  noInterrupt?: boolean;
}

/** One uploaded file a chat message carries (POST /api/chat `attachments`). */
export interface ChatAttachment {
  uploadId: string;
  /** The server-sanitized file name: what the agent sees under `uploads/<uploadId>/`. */
  name: string;
  size: number;
  contentType: string;
}

/** A presigned upload (POST /api/chat/uploads): form-POST `fields` + the file to `url`. */
export interface UploadTicket extends ChatAttachment {
  key: string;
  url: string;
  fields: Record<string, string>;
}

/** One run of a session as the ledger recorded it: which model and effort answered. */
export interface SessionRun {
  taskId: string;
  startedAt?: string;
  status?: string;
  model?: string;
  effort?: string;
  /** The preset personality the run used; absent for the default voice. */
  personality?: string;
}

/**
 * One nested line of a streaming tool's subagent activity (a `tool_stream` event's rendering):
 * the child's tool calls/results and a rolling tail of its narration, shown indented under the
 * parent call — proof the call is alive and what it is doing.
 */
export interface SubActivityLine {
  kind: "tool" | "result" | "text";
  text: string;
  failed?: boolean;
}

/**
 * One ordered piece of an agent message: a stretch of text, a tool call (name + input; expandable
 * to the full arguments, with a streaming tool's subagent progress nested under it), or a tool
 * result (status + output). A message's blocks are in the order they streamed — text, the tool
 * calls that followed it, their results, more text — so the panel shows the work as it happened
 * instead of every tool first and all the text merged after.
 */
export type ChatBlock =
  /** `failed`: this block is an error caption (a run's failure), styled as such on its own. */
  | { kind: "text"; text: string; failed?: boolean }
  | { kind: "tool"; id?: string; name: string; input?: string; sub?: SubActivityLine[] }
  /** `id`: the call's tool-use id when known — the ONLY thing that pairs a result with its call. */
  | { kind: "result"; id?: string; status: string; text: string }
  /**
   * Text the agent added to a turn (an SDK `injected` block such as the caller context or the
   * environment, or a summary of earlier history), never the user's or the model's words. `source`
   * names what added it. Shown as a collapsed chip.
   */
  | { kind: "context"; source: string; text: string };

/** One rendered message in a chat transcript — loaded from history, or built live from a stream. */
export interface ChatMessage {
  role: "user" | "agent";
  /** The message's whole text (every text block joined) — what a plain bubble renders. */
  text: string;
  /** Ordered content (text + tool activity). When present it is what renders; `text` alone otherwise. */
  blocks?: ChatBlock[];
  timestamp?: string;
  /** True while the agent's reply is still streaming into this bubble. */
  streaming?: boolean;
  /** True when the turn ended in an error (rendered as an error bubble). */
  failed?: boolean;
  /** A small caption under the bubble — what happened to THIS message (not sent / joined mid-run / stopped). */
  note?: string;
  /** Renders `note` in the error tone (a send that failed). */
  noteFailed?: boolean;
  /** Panel-local identity so a caption can be updated after an async launch resolves. */
  id?: number;
  /** Files this (user) message carried, shown as chips under it. */
  attachments?: ChatAttachment[];
  /**
   * The server's stable message id (paginated GET /api/sessions/{id}) — what an older page is
   * deduplicated against when it is prepended. Absent on live-streamed bubbles and legacy loads.
   */
  historyId?: string;
  /**
   * Every server id this row stands for when it was folded from several stored messages (an agent
   * turn's calls + results + follow-up — see chatView `foldToolTurns`). Page dedup checks all of them.
   */
  historyIds?: string[];
}

/**
 * GET /api/sessions/{id} distilled for the chat panel: the rendered transcript plus the session's
 * in-flight run when the ledger shows one (see lib/chat `sessionDetailActiveRun`). `activeTaskId`
 * is what lets the panel ATTACH to a run it did not launch — a mid-run reload, a colleague's
 * shared link, a mention-triggered run — and stream it like its own.
 */
export interface SessionSnapshot {
  messages: ChatMessage[];
  activeTaskId?: string;
  /**
   * Opaque cursor for the page BEFORE `messages` (`loadSession(id, { before })`), or `null` at the
   * beginning of the accessible history. Legacy (unpaginated) reads are the whole transcript → null.
   */
  nextCursor: string | null;
  /**
   * Why the accessible history ends where it does, when it is not the real beginning:
   * `memory_event_limit` (the Memory scan hit its event ceiling) or `ledger_window` (the ledger
   * fallback only covers the recent global window). Null/undefined when the history is complete.
   */
  historyBoundary?: HistoryBoundary | null;
  /** The session's human-readable title (set in the portal or by the agent), null when it has none. */
  title?: string | null;
  /** The session's recent runs, oldest first, with the model each one recorded. */
  runs?: SessionRun[];
}

export type HistoryBoundary = "memory_event_limit" | "ledger_window";

/** How much of a transcript to load (paginated GET /api/sessions/{id}?limit&before). */
export interface SessionHistoryQuery {
  /** Newest-N page size, 1–200 (server default 50). */
  limit?: number;
  /** Load the page BEFORE this opaque cursor (`SessionSnapshot.nextCursor`). */
  before?: string;
}

/**
 * One grouped session from GET /api/sessions (see dashboard/api/handler.py `_sessions`): a recent
 * window of runs collapsed by `session_id`, newest-active first. `description` is the session's
 * ORIGINATING prompt (oldest run in the window); `target` is the GitHub item URL when the run
 * carried one. Used by the Sessions list + the "talk to Strandly" picker so a session id never has
 * to be hand-typed.
 */
export interface SessionSummary {
  session_id: string;
  runs: number;
  tokens_total: number;
  last_activity?: string | null;
  last_status?: string | null;
  latest_prompt?: string | null;
  target?: string | null;
  description?: string | null;
  /** Human-readable title (renamed in the portal or set by the agent's tool); null when untitled. */
  title?: string | null;
  /** The latest run's result, clipped (the ledger's `result_summary`); null when it has none. */
  result_summary?: string | null;
  /** The latest run's error, clipped (the ledger's `error`); set when it failed. */
  error?: string | null;
  /** The latest run's provenance (`portal:chat`, `slack:<id>`, `scheduled:<job>`, …). */
  trigger_source?: string | null;
  /** The latest run's preset personality; null for the default voice. */
  personality?: string | null;
  /** The session's task artifact, newest version (read for the newest 20 sessions); null without one. */
  artifact?: ArtifactSummary | null;
}

// --- Task artifacts (GET /api/sessions/{id}/artifact, tools/artifact.py) ------------------------

/** Steps done out of the plan's total, as the agent last reported them. */
export interface ArtifactProgress {
  done: number;
  total: number;
}

/** A session's newest artifact version as GET /api/sessions lists it. */
export interface ArtifactSummary {
  version: number;
  title: string;
  summary: string;
  updated_at: string | null;
  /** What the agent is doing now; absent when it finished or waits on the person. */
  step?: string;
  progress?: ArtifactProgress;
}

/** One stored version of a task artifact (no page). */
export interface ArtifactVersion {
  version: number;
  title: string;
  summary: string;
  created_at: string | null;
  bytes: number;
  step?: string;
  progress?: ArtifactProgress;
}

/** A button the artifact declares. Pressing it only sends `message` to the artifact's own session. */
export interface ArtifactAction {
  id: string;
  label: string;
  message: string;
}

/** One version with its page: untrusted HTML that is sanitized and sandboxed before it renders. */
export interface ArtifactPage extends ArtifactVersion {
  html: string;
  actions: ArtifactAction[];
}

/** A session's artifact: every version (newest first) and the page asked for (the newest by default). */
export interface TaskArtifact {
  versions: ArtifactVersion[];
  latest: ArtifactPage;
}

/** One GET /api/sessions/search match (strandly.ops.session_search): best first. */
export interface SessionSearchHit {
  session_id: string;
  title?: string | null;
  last_activity?: string | null;
  /** The matching summary text, or the matching prompt/result line. */
  snippet: string;
}

// --- Scheduled jobs (/api/schedules*, ops/lambdas/schedules_api) ----------------------------------

export type ScheduleKind = "once" | "recurring";
export type ScheduleStatus = "active" | "paused" | "completed" | "expired";
export type SessionMode = "daily" | "single" | "per-run";
export type SyncState = "synced" | "pending" | "unsynced";

/** Immutable requester identity plus the interface surface used for limits and audit. */
export interface ScheduleActor {
  actor: string;
  surface: string;
  /** Verified Cognito issuer for portal subjects; absent on legacy audit records. */
  issuer?: string;
}

/**
 * Where a run posts its result: a Slack channel (optionally a thread), a GitHub thread, or a Slack
 * DM to each of `people` (people-directory ids, 1 to 10).
 */
export interface NotifyTarget {
  kind: "slack" | "github" | "slack_dm";
  channel?: string;
  thread_ts?: string;
  url?: string;
  people?: string[];
}

export interface ScheduleLastRun {
  time: string;
  /**
   * The LAUNCH outcome: dispatched | busy | maybe-dispatched | error. "dispatched" only means the
   * run started; whether it succeeded is the run's own status in its session (`session_id`).
   */
  status: string;
  session_id: string;
  /** schedule | manual | late */
  trigger: string;
}

/** One scheduled job. `expression` is `at(...)` (once), `cron(...)` or `rate(...)` (recurring). */
export interface Schedule {
  id: string;
  name: string;
  kind: ScheduleKind;
  expression: string;
  timezone: string;
  prompt: string;
  skill: string | null;
  session_mode: SessionMode;
  notify: NotifyTarget | null;
  status: ScheduleStatus;
  enabled: boolean;
  starts_at: string | null;
  expires_at: string | null;
  /** Optimistic-concurrency token: send it back on every write. */
  version: number;
  created_by: ScheduleActor;
  updated_by: ScheduleActor;
  created_at: string;
  updated_at: string;
  last_run: ScheduleLastRun | null;
  manual_run_at?: string | null;
  /** Whether EventBridge Scheduler matches the row (`unsynced`: the reconcile tick will retry). */
  sync_state: SyncState;
  sync_error: string | null;
  /** The next fire times (UTC ISO), empty unless active. */
  next_runs: string[];
  /**
   * Whose identity its runs carry: `team` (an agent job), or `requester` (a check job: its
   * wake-ups run as `created_by`, in the conversation that armed it).
   */
  acts_as?: "team" | "requester";
  /** A check job's check and progress; absent for an agent job. */
  check?: ScheduleCheck | null;
}

/** A check job: Monty code that runs on the schedule and wakes `session_id` when it fires. */
export interface ScheduleCheck {
  code: string;
  session_id: string;
  fires: number;
  max_fires: number;
  errors: number;
  last_check: { at: string; outcome: string; detail?: string } | null;
  /** A wake-up is waiting for the conversation to be free. */
  pending: boolean;
  /** How it ended: done | exhausted | failed | expired | undelivered. */
  outcome: string | null;
}

export interface ScheduleLimits {
  min_interval_minutes: number;
  max_prompt_chars: number;
}

/** Someone a job can DM: a people-directory row with a Slack account. `you` is the viewer. */
export interface ScheduleRecipient {
  person_id: string;
  name: string;
  you: boolean;
}

/** GET /api/schedules: the jobs plus what the create/edit form needs. */
export interface ScheduleList {
  jobs: Schedule[];
  skills: string[];
  session_modes: SessionMode[];
  limits: ScheduleLimits;
  /** Who a Slack DM job can be sent to. */
  recipients: ScheduleRecipient[];
  now: string;
}

export interface ScheduleRevision {
  rev: number;
  /** create | update | pause | resume | revert | delete | ... */
  action: string;
  actor: ScheduleActor;
  at: string;
  /** The job definition after this change. */
  snapshot: Record<string, unknown>;
  /** Set when a job's own scheduled run made this change. */
  via?: { kind: string; job_id: string; session_id?: string; trigger?: string };
}

/** GET /api/schedules/{id}: `job` is null for a deleted job (its history stays). */
export interface ScheduleDetail {
  job: Schedule | null;
  revisions: ScheduleRevision[];
}

/** What create / preview send. */
export interface ScheduleSpec {
  name: string;
  expression: string;
  prompt: string;
  timezone: string;
  skill?: string | null;
  session_mode?: SessionMode;
  notify?: NotifyTarget | null;
  expires_at?: string | null;
  enabled?: boolean;
}

/** An edit: only the fields that change (`null` clears skill / notify / expires_at). */
export type ScheduleChanges = Partial<Omit<ScheduleSpec, "enabled">>;

export interface SchedulePreview {
  ok: boolean;
  errors: string[];
  kind: ScheduleKind | null;
  next_runs: string[];
}

export interface ScheduleRunOutcome {
  /** dispatched | busy | maybe-dispatched | error */
  status: string;
  session_id: string;
  task_id?: string;
  detail?: string;
}

/** One past run: a run-ledger row in one of the job's sessions. */
export interface ScheduleRun {
  task_id: string;
  session_id: string;
  status: string;
  started_at: string;
  ended_at?: string;
  duration_ms?: number;
  trigger_source?: string;
  error?: string;
}

export interface ScheduleRuns {
  runs: ScheduleRun[];
  /** Days of ledger history searched. */
  days: number;
  scanned: number;
  /** False when older matching runs may exist beyond what was read. */
  complete: boolean;
}

// --- Pipelines (/api/pipelines/*): the factory's runs and the packets that wait on the owner ------

export type PipelineName = "implement" | "port" | "review-own" | "review-others";
export type RunStatus = "PENDING" | "RUNNING" | "SUCCEEDED" | "FAILED" | "TIMED_OUT" | "STOPPED";

/** The issue or PR a run works on. */
export interface RunSubject {
  /** "owner/repo" */
  repo: string;
  number: number;
  pull_request: boolean;
}

export interface RunSummary {
  run_id: string;
  pipeline: PipelineName;
  subject: RunSubject;
  /** Who started it, such as `github:labeled` or `desktop`. */
  trigger: string;
  notes: string | null;
  created_at: string;
  status: RunStatus;
  /** The seq of the packet waiting for the owner, or null when the run waits on nobody. */
  awaiting: number | null;
}

/** GET /api/pipelines/runs: newest first. */
export interface RunsPage {
  runs: RunSummary[];
  next_cursor: string | null;
}

/** One thing that happened in a run, such as `dispatched`, `gate_failed` or `awaiting_owner`. */
export interface RunEvent {
  seq: number;
  kind: string;
  /** The step and role it is about (`plan/planner`), if any. */
  job: string | null;
  detail: Record<string, unknown>;
}

type PacketState = "awaiting" | "decided";
export type PacketVerdict = "ready" | "needs_decision" | "stopped" | "review_ready";

/** The owner's overall decision on a packet. */
export type PacketDecision = { kind: "approve" } | { kind: "send_back"; notes: string } | { kind: "discard" };

/** A recorded decision: the needs-you choices by item id and option text, and who decided. */
export interface OwnerDecision {
  decision: PacketDecision;
  items: { id: string; choice: string }[];
  /** `portal:<login>`, `slack:<user>` or `iam:<role>`. */
  decided_by: string;
}

export interface PacketSummary {
  seq: number;
  created_at: string;
  verdict: PacketVerdict;
  headline: string;
  state: PacketState;
  decision: OwnerDecision | null;
}

/** GET /api/pipelines/runs/{run_id}. */
export interface RunDetail {
  run: RunSummary;
  events: RunEvent[];
  packets: PacketSummary[];
}

export interface NeedsYouItem {
  id: string;
  kind: "dispute" | "open_question" | "unverified_risk" | "stuck" | "parity_gap";
  summary: string;
  /** Both sides of it. */
  detail: string;
  choices: string[];
}

export type FindingTier = "red" | "yellow" | "white";

export interface PacketFinding {
  id: string;
  tier: FindingTier;
  title: string;
  status: "open" | "fixed" | "withdrawn" | "disputed";
}

interface IssueDraft {
  repo: string;
  title: string;
  body: string;
}

interface ReviewDraft {
  /** approve | request_changes | comment */
  event: string;
  body: string;
  comments: { path: string; line: number; body: string }[];
}

/** One thing Approve publishes. */
export type PublishAction =
  | { kind: "push_branch"; repo: string; branch: string; commit: string }
  | { kind: "open_pull_request"; repo: string; head: string; base: string; title: string; body: string }
  | { kind: "post_review"; repo: string; number: number; commit_id: string; review: ReviewDraft }
  | { kind: "reply_to_thread"; repo: string; number: number; comment_id: number; body: string }
  | { kind: "comment"; repo: string; number: number; body: string }
  | { kind: "file_issue"; issue: IssueDraft };

/** What a run hands the owner. Every text field is agent-written. */
export interface Packet {
  run_id: string;
  pipeline: PipelineName;
  subject: { repo: string; number: number; title: string; url: string };
  verdict: PacketVerdict;
  headline: string;
  needs_you: NeedsYouItem[];
  details: {
    changes: string[];
    checks: string[];
    findings: PacketFinding[];
    issue_drafts: IssueDraft[];
    review: ReviewDraft | null;
    diff_url: string | null;
  };
  on_approve: PublishAction[];
}

/** GET /api/pipelines/runs/{run_id}/packets/{seq}. */
export interface PacketView {
  run_id: string;
  seq: number;
  created_at: string;
  packet: Packet;
  /** Sent back with a decision: proves which packet the owner saw. */
  digest: string;
  state: PacketState;
  decision: OwnerDecision | null;
  decided_at: string | null;
}

/** POST .../decision: `items` index `packet.needs_you` and each item's `choices`. */
export interface DecisionRequest {
  decision: PacketDecision;
  items: { item: number; choice: number }[];
  digest: string;
}

/** 200 accepted, 409 already decided (the first decision wins), 410 the run no longer waits on it. */
export type DecisionOutcome =
  | { accepted: true; decision: OwnerDecision }
  | { accepted: false; reason: "already_decided"; decision: OwnerDecision }
  | { accepted: false; reason: "not_waiting" };

/**
 * The one interface every view programs against. `live` (src/api/client.ts) and `mock`
 * (src/api/mock.ts) both implement it; src/api/index.ts picks one from RuntimeConfig.dataSource.
 */
export interface PortalApi {
  /**
   * The newest DRAFT review WorkProduct for a PR's session, or null when Strandly hasn't drafted one
   * (GET /api/workproducts?session_id=&kind=review&limit=20). The PR page's "Strandly's review" card.
   */
  getReviewForSession(sessionId: string): Promise<WorkProduct | null>;
  /**
   * The newest DRAFT triage-family WorkProduct (kind `triage`, preferred, else `first-response`)
   * for an issue's session, or null (GET /api/workproducts?session_id=&limit=20). The issue page's
   * "Strandly's take" card.
   */
  getTriageForSession(sessionId: string): Promise<WorkProduct | null>;

  /**
   * Talk to the agent that owns this session. Launches a fire-and-forget chat turn (POST /api/chat,
   * `trigger_source: "portal:chat"`) and returns the task id to poll. The agent runs against its own
   * memory at `sessionId`, so "re-check finding 3 against the new commit" reaches the same agent
   * that produced the work product.
   */
  startChat(sessionId: string, message: string, opts?: StartChatOptions): Promise<ChatLaunch>;
  /** Poll a launched chat turn with an incremental since-cursor (GET /api/chat). */
  pollChat(taskId: string, sessionId: string, since?: number): Promise<ChatPoll>;
  /** Stop the session's in-flight turn (POST /api/chat `action: "cancel"`). */
  cancelChat(sessionId: string): Promise<{ status: string }>;
  /** Presign one attachment for this session (POST /api/chat/uploads); 400/413 name what is wrong. */
  createUpload(sessionId: string, file: { name: string; size: number; contentType: string }): Promise<UploadTicket>;
  /** Send the file to its presigned URL, reporting progress as a 0..1 fraction. Rejects on failure or abort. */
  uploadFile(ticket: UploadTicket, file: Blob, onProgress?: (fraction: number) => void, signal?: AbortSignal): Promise<void>;
  /**
   * The transcript PLUS the session's in-flight run (if any) in one read (GET /api/sessions/{id}) —
   * what AgentChat mounts on, so a session whose agent is mid-run attaches and streams instead of
   * freezing. With a `query` it returns ONE page — the newest `limit` messages, or the page before
   * an opaque cursor — plus `nextCursor` to walk back. Without one it is the legacy full response.
   * A missing/fresh session (404 on the first page) is `{ messages: [], nextCursor: null }`; an
   * older page whose cursor no longer matches history rejects with `CursorExpiredError`
   * (src/api/errors.ts) so the panel can offer a reload; other failures propagate.
   */
  loadSession(sessionId: string, query?: SessionHistoryQuery): Promise<SessionSnapshot>;
  /**
   * One page of recent sessions (GET /api/sessions; 200 ledger runs grouped, newest-active-first)
   * and the cursor for the next, older page (null at the end). A session can span two pages.
   */
  listSessions(limit?: number): Promise<SessionSummary[]>;
  /**
   * Past sessions matching free text (GET /api/sessions/search): Memory session summaries by
   * meaning, then recent runs by keyword. Rejects with ApiError on a bad query (400).
   */
  searchSessions(query: string, limit?: number): Promise<SessionSearchHit[]>;
  /**
   * Set (or, with an empty string, clear) a session's title (PATCH /api/sessions/{id}). Resolves to
   * the title the server stored (normalized, or null when cleared); rejects with ApiError otherwise.
   */
  renameSession(sessionId: string, title: string): Promise<string | null>;
  /**
   * The session's task artifact (GET /api/sessions/{id}/artifact[?version=N]): its versions and the
   * newest page, or version N's. Null when the session has none (404); other failures reject.
   */
  getArtifact(sessionId: string, version?: number): Promise<TaskArtifact | null>;

  // Scheduled jobs. Writes take the `version` the view last read and reject with ApiError 409
  // (`code: "conflict"`) when the job changed meanwhile; 400 (`code: "invalid"`) carries the reason.
  /** Every job with its next runs, plus the skills / session modes / limits the form offers. */
  listSchedules(): Promise<ScheduleList>;
  /** One job and its revisions (`job: null` when it was deleted). */
  getSchedule(id: string): Promise<ScheduleDetail>;
  createSchedule(spec: ScheduleSpec): Promise<Schedule>;
  updateSchedule(id: string, changes: ScheduleChanges, expectedVersion: number): Promise<Schedule>;
  pauseSchedule(id: string, expectedVersion?: number): Promise<Schedule>;
  resumeSchedule(id: string, expectedVersion?: number): Promise<Schedule>;
  /** Launch the job now (its session per its session mode). */
  runSchedule(id: string): Promise<ScheduleRunOutcome>;
  /** Restore revision `rev`'s definition (re-creates a deleted job). */
  revertSchedule(id: string, rev: number, expectedVersion?: number): Promise<Schedule>;
  deleteSchedule(id: string, expectedVersion?: number): Promise<void>;
  /** Stop the job's DMs to the viewer; returns the job as it is now. */
  unsubscribeSchedule(id: string): Promise<Schedule>;
  /** Validate a spec without saving: errors, or the next 5 runs. `id` previews an edit of that job. */
  previewSchedule(spec: ScheduleSpec & { id?: string }): Promise<SchedulePreview>;
  /** Past runs: the ledger rows of the job's sessions, newest first. */
  listScheduleRuns(id: string, opts?: { days?: number; limit?: number }): Promise<ScheduleRuns>;

  // Pipelines. Only the deployment's owner may read or decide: anyone else gets ApiError 403.
  /** One page of runs, newest first, and the cursor for the next (null at the end). */
  listPipelineRuns(limit: number, cursor?: string): Promise<RunsPage>;
  /** A run with its event log and its packets. */
  getPipelineRun(runId: string): Promise<RunDetail>;
  getPipelinePacket(runId: string, seq: number): Promise<PacketView>;
  /** Decide an awaiting packet; 409 and 410 resolve as outcomes, other failures reject with ApiError. */
  decidePipelinePacket(runId: string, seq: number, request: DecisionRequest): Promise<DecisionOutcome>;
}
