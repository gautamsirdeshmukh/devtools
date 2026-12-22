/**
 * Fake data layer — canned WorkProducts + diffs so the app runs and demos with no backend.
 * Toggle with VITE_DATA_SOURCE=mock (default) or config.json `dataSource: "mock"`.
 *
 * The shapes here are exactly the contract's (§1/§3/§4). Keep them realistic — they double as a
 * reference for the backend serializer. Repos reflect the current layout: the SDK monorepo
 * `strands-agents/harness-sdk`, plus `tools` / `samples` and the `strands-labs` org.
 */
import type { WorkProduct } from "../types/workProduct";
import { itemToSessionId } from "../lib/sessionId";
import type { Schedule, ScheduleActor, ScheduleRecipient, SessionSearchHit, SessionSummary } from "./types";

function iso(minutesAgo: number): string {
  return new Date(Date.now() - minutesAgo * 60_000).toISOString();
}

/** `YYYYMMDD` (UTC) of the moment `minutesAgo` before now, as schedule session ids spell it. */
function day(minutesAgo: number): string {
  return iso(minutesAgo).slice(0, 10).replace(/-/g, "");
}

/** The mock viewer as the schedules API records them: a portal subject with its issuer. */
export const MOCK_PORTAL_ACTOR: ScheduleActor = {
  actor: "portal:11111111-2222-3333-4444-555555555555",
  surface: "dashboard",
  issuer: "https://cognito-idp.us-west-2.amazonaws.com/us-west-2_demo",
};

/** The mock viewer's GitHub login (github/mock.ts `MOCK_VIEWER`), which their portal session ids carry. */
const VIEWER = "example-maintainer";

/** The viewer's weekly job whose last run failed (its session is in {@link mockConversations}). */
const DEPENDENCY_REPORT_ID = "weekly-dependency-report";
const DEPENDENCY_REPORT_SESSION = `sched-${DEPENDENCY_REPORT_ID}-${day(180)}`;

/** Minutes since the parity job's latest 2 PM UTC launch, and that run's session. */
export const PARITY_RUN_AGO = (() => {
  const now = new Date();
  const at = new Date(now);
  at.setUTCHours(14, 0, 0, 0);
  if (at > now) at.setUTCDate(at.getUTCDate() - 1);
  return Math.floor((now.getTime() - at.getTime()) / 60_000);
})();
export const PARITY_SESSION = `sched-daily-parity-sync-${day(PARITY_RUN_AGO)}`;

const REVIEW_1: WorkProduct = {
  work_product_id: "wp_review_0001",
  session_id: "gh-strands-agents-harness-sdk-e0b64059-pr-4212",
  kind: "review",
  status: "draft",
  created_at: iso(18),
  updated_at: iso(18),
  verdict: "changes-requested",
  title: "Cap retry backoff so Bedrock 429s don't hang the turn",
  target_url: "https://github.com/strands-agents/harness-sdk/pull/4212",
  repo: "strands-agents/harness-sdk",
  number: 4212,
  tldr:
    "One real correctness bug: the retry backoff overflows on the 10th attempt and the session " +
    "manager can drop the final assistant message. Tests pass but don't cover the overflow path. " +
    "Two nits suppressed (linter-owned).",
  evidence_ledger: { branch_sha: "a1b2c3d", tests_cmd: "pytest", tests_passed: 214, repros: 1 },
  findings: [
    {
      id: "f1",
      file: "src/agent/retry.py",
      line: 42,
      tier: "block",
      category: "correctness",
      confidence: 0.92,
      text:
        "`2 ** attempt` with `attempt` unbounded overflows the float cap at attempt≈1024 and, more " +
        "immediately, produces a >17-minute sleep by attempt 10. Clamp the exponent (e.g. " +
        "`min(attempt, MAX_BACKOFF_EXP)`).",
      suggestion: "        delay = base * (2 ** min(attempt, MAX_BACKOFF_EXP))",
      reachability: "Hit whenever Bedrock throttles ≥10× in one turn — observed in the throttle repro.",
      suppressed: false,
    },
    {
      id: "f2",
      file: "src/memory/session.py",
      line: 133,
      tier: "should-fix",
      category: "correctness",
      confidence: 0.71,
      text:
        "`events[:100]` truncates before the final assistant message is appended on long runs, so " +
        "the persisted transcript can miss the answer. Paginate or append before slicing.",
      reachability: "Runs longer than 100 events (multi-tool reviews).",
      suppressed: false,
    },
    {
      id: "f3",
      file: "src/agent/retry.py",
      line: 8,
      tier: "nit",
      category: "style",
      confidence: 0.35,
      text: "Prefer `logging.getLogger(__name__)` over the module-level root logger.",
      suppressed: true,
      suppress_reason: "Owned by ruff (rule already enforced elsewhere); not worth a review line.",
    },
    {
      id: "f4",
      file: "src/memory/session.py",
      line: 201,
      tier: "nit",
      category: "docs",
      confidence: 0.28,
      text: "Docstring says 'oldest-first' but the code returns newest-first.",
      suppressed: true,
      suppress_reason: "Cosmetic; folded into the should-fix comment above.",
    },
  ],
  recommended_labels: [],
  run_task_id: "task_9f3a21",
};

const REVIEW_2: WorkProduct = {
  work_product_id: "wp_review_0002",
  session_id: "gh-strands-agents-tools-a2986840-pr-318",
  kind: "review",
  status: "draft",
  created_at: iso(95),
  updated_at: iso(95),
  verdict: "approve",
  title: "Add use_google search tool",
  target_url: "https://github.com/strands-agents/tools/pull/318",
  repo: "strands-agents/tools",
  number: 318,
  tldr: "Clean addition of the `use_google` tool. Good tests, no correctness concerns. Approving.",
  evidence_ledger: { branch_sha: "ff01aa9", tests_cmd: "pytest tests/tools", tests_passed: 41, repros: 0 },
  findings: [
    {
      id: "g1",
      file: "src/strands_tools/use_google.py",
      line: 57,
      tier: "nit",
      category: "api-shape",
      confidence: 0.4,
      text: "Consider defaulting `num_results` to 5 to match `use_github`'s convention.",
      suppressed: false,
    },
  ],
  recommended_labels: [],
  run_task_id: "task_7c1b02",
};

const TRIAGE_1: WorkProduct = {
  work_product_id: "wp_triage_0001",
  session_id: "gh-strands-agents-harness-sdk-e0b64059-issue-4198",
  kind: "triage",
  status: "draft",
  created_at: iso(35),
  updated_at: iso(35),
  verdict: "accept",
  title: "Streaming stops mid-tool-call when the Bedrock socket idles",
  target_url: "https://github.com/strands-agents/harness-sdk/issues/4198",
  repo: "strands-agents/harness-sdk",
  number: 4198,
  tldr: "Real bug: streaming stops mid-tool-call on Bedrock when the socket idles. Repro attached.",
  suspected_area: "src/agent/streaming.py",
  repro_status: "reproduced",
  priority: "P1",
  recommended_labels: ["bug", "area/streaming", "size/M"],
  duplicates: [],
  draft_comment:
    "Thanks for the detailed repro! Confirmed — the stream terminates when the Bedrock socket idles " +
    "past 30s during a long tool call. Tracking as a P1; a keepalive on the event stream should fix it.",
  run_task_id: "task_a11c90",
};

const TRIAGE_2: WorkProduct = {
  work_product_id: "wp_triage_0002",
  session_id: "gh-strands-agents-harness-sdk-e0b64059-issue-4200",
  kind: "triage",
  status: "draft",
  created_at: iso(52),
  updated_at: iso(52),
  verdict: "duplicate" as WorkProduct["verdict"],
  title: "Stream terminates on idle (Bedrock)",
  target_url: "https://github.com/strands-agents/harness-sdk/issues/4200",
  repo: "strands-agents/harness-sdk",
  number: 4200,
  tldr: "Duplicate of #4198 (same idle-stream symptom).",
  repro_status: "not-reproduced",
  recommended_labels: ["duplicate"],
  duplicates: ["strands-agents/harness-sdk#4198"],
  draft_comment: "This looks like a duplicate of #4198 — closing in favor of that thread. Please follow along there.",
  run_task_id: "task_a11c91",
};

const TRIAGE_3: WorkProduct = {
  work_product_id: "wp_triage_0003",
  session_id: "gh-strands-agents-samples-ddde89b6-issue-77",
  kind: "triage",
  status: "draft",
  created_at: iso(70),
  updated_at: iso(70),
  verdict: "redirect",
  title: "SDK feature request filed on the samples repo",
  target_url: "https://github.com/strands-agents/samples/issues/77",
  repo: "strands-agents/samples",
  number: 77,
  tldr: "Feature request belongs on the harness-sdk monorepo, not samples. Suggest redirect.",
  suspected_area: "wrong-repo",
  repro_status: "needs-info",
  recommended_labels: ["needs-info", "wrong-repo"],
  duplicates: [],
  draft_comment: "This is an SDK feature request rather than a samples issue — could you re-file on strands-agents/harness-sdk?",
  run_task_id: "task_a11c92",
};

const FIRST_RESPONSE_1: WorkProduct = {
  work_product_id: "wp_fr_0001",
  session_id: "gh-strands-labs-robots-f48f7171-disc-512",
  kind: "first-response",
  status: "draft",
  created_at: iso(12),
  updated_at: iso(12),
  verdict: "needs-info",
  title: "Bedrock auth error running the robots sample",
  target_url: "https://github.com/strands-labs/robots/discussions/512",
  repo: "strands-labs/robots",
  number: 512,
  tldr: "Discussion awaiting reply — asker hit a Bedrock auth error; need region + model id to help.",
  suspected_area: "auth/region config",
  repro_status: "needs-info",
  recommended_labels: ["question"],
  duplicates: [],
  draft_comment:
    "Happy to help! Could you share the region you're calling and the model id? A `ValidationException` " +
    "here usually means the model isn't enabled in that region's Bedrock console.",
  run_task_id: "task_b22d01",
};

const FIRST_RESPONSE_2: WorkProduct = {
  work_product_id: "wp_fr_0002",
  session_id: "gh-strands-agents-harness-sdk-e0b64059-issue-4177",
  kind: "first-response",
  status: "draft",
  created_at: iso(240),
  updated_at: iso(240),
  verdict: "confirmed-bug",
  title: "Agent crashes on an empty tool result",
  target_url: "https://github.com/strands-agents/harness-sdk/issues/4177",
  repo: "strands-agents/harness-sdk",
  number: 4177,
  tldr: "P0: agent crashes on empty tool result. SLA breach risk — awaiting reply 4h.",
  suspected_area: "src/event_loop/loop.py",
  repro_status: "reproduced",
  priority: "P0",
  recommended_labels: ["bug", "P0", "area/tools"],
  duplicates: [],
  draft_comment:
    "Confirmed and reproduced — an empty tool result raises `IndexError` in the event loop. This is a " +
    "P0 for us; a fix is going up now. Thanks for flagging.",
  run_task_id: "task_b22d02",
};

export const MOCK_WORK_PRODUCTS: WorkProduct[] = [
  FIRST_RESPONSE_2, // P0, oldest → should sort to top by priority heuristic
  REVIEW_1,
  FIRST_RESPONSE_1,
  TRIAGE_1,
  TRIAGE_2,
  TRIAGE_3,
  REVIEW_2,
];

// A few already-curated/posted rows, so history + non-draft filters have something to show.
export const MOCK_HISTORY: WorkProduct[] = [
  {
    ...REVIEW_1,
    work_product_id: "wp_review_0001_prev",
    status: "posted",
    created_at: iso(1440),
    updated_at: iso(1400),
    posted_at: iso(1400),
    github_review_id: "PRR_kwABC123",
    curated_by: "example-maintainer",
    tldr: "Initial review posted; author addressed the backoff bug in a follow-up commit.",
  },
];

/** The viewer's older chat that session search finds by a keyword (also in {@link mockConversations}). */
const OLDER_CHAT = `portal-${VIEWER}-20260101-0123abcd`;

/** The chats with long tool-using transcripts (api/demoChats.ts), one per status. */
export const DEMO_CHATS = {
  retryTests: `portal-${VIEWER}-20261221-b2c3d4e5`,
  docsLinks: `portal-${VIEWER}-20261221-c3d4e5f6`,
  evalRunner: `portal-${VIEWER}-20261219-a1b2c3d4`,
  jitterPr: itemToSessionId("strands-agents/harness-sdk", "pr", 2954),
} as const;

// Session search matches (GET /api/sessions/search): a summary match, then a keyword match.
export const MOCK_SESSION_SEARCH: SessionSearchHit[] = [
  {
    session_id: REVIEW_1.session_id,
    title: "Bedrock retry backoff",
    last_activity: iso(18),
    snippet: "We reviewed the retry backoff fix: the backoff overflowed on the 10th attempt and Bedrock 429s hung the turn.",
  },
  {
    session_id: OLDER_CHAT,
    title: "Bedrock retry loop after a throttle",
    last_activity: iso(2880),
    snippet: "…why does the Bedrock retry loop spin after a throttle?",
  },
];

// --- Scheduled jobs --------------------------------------------------------------------------------

/** The model the mock deployment runs when a chat names none (the harness default). */
export const MOCK_DEFAULT_MODEL = "bedrock/global.anthropic.claude-opus-5-5";

/** The model providers the harness model resolution knows (strands_harness.models). */
export const MOCK_MODEL_PROVIDERS = ["anthropic", "bedrock", "bedrock-mantle", "google", "litellm", "ollama", "openai"];

/** The skills the mock's schedule form offers. */
export const MOCK_SCHEDULE_SKILLS = ["dependabot-review", "parity-sync", "test-simplify"];

/** The people the mock's schedule form can DM; the viewer is Sam. */
export const MOCK_SCHEDULE_RECIPIENTS: ScheduleRecipient[] = [
  { person_id: "sam-rivera", name: "Sam Rivera", you: true },
  { person_id: "priya-nair", name: "Priya Nair", you: false },
  { person_id: "alice-chen", name: "Alice Chen", you: false },
  { person_id: "dana-brooks", name: "Dana Brooks", you: false },
];

/** Canned jobs, timed relative to now: two built-ins, a paused portal job and a once reminder. */
export function mockSchedules(): Schedule[] {
  const seed = { actor: "system:seed", surface: "system" };
  const alice = { actor: "portal:alice@example.com", surface: "dashboard" };
  const base = {
    starts_at: null,
    expires_at: null,
    manual_run_at: null,
    sync_state: "synced" as const,
    sync_error: null,
    next_runs: [],
  };
  return [
    {
      ...base,
      id: "daily-parity-sync",
      name: "daily-parity-sync",
      kind: "recurring",
      expression: "cron(0 14 * * ? *)",
      timezone: "UTC",
      prompt: "Run the parity-sync skill over every PR merged to strands-agents/harness-sdk yesterday (UTC).",
      skill: "parity-sync",
      session_mode: "daily",
      notify: { kind: "slack_dm", people: ["sam-rivera", "priya-nair"] },
      status: "active",
      enabled: true,
      version: 2,
      created_by: seed,
      updated_by: alice,
      created_at: iso(60 * 24 * 20),
      updated_at: iso(60 * 24 * 2),
      last_run: {
        time: iso(PARITY_RUN_AGO),
        status: "dispatched",
        session_id: PARITY_SESSION,
        trigger: "schedule",
      },
    },
    {
      ...base,
      id: "weekly-test-simplify",
      name: "weekly-test-simplify",
      kind: "recurring",
      expression: "cron(0 15 ? * MON *)",
      timezone: "UTC",
      prompt: "Run the test-simplify skill over the SDK and evals suites; keep at most 3 PRs open.",
      skill: "test-simplify",
      session_mode: "daily",
      notify: null,
      status: "active",
      enabled: true,
      version: 1,
      created_by: seed,
      updated_by: seed,
      created_at: iso(60 * 24 * 20),
      updated_at: iso(60 * 24 * 20),
      last_run: { time: iso(60 * 24 * 3), status: "busy", session_id: "sched-weekly-test-simplify-20300101", trigger: "schedule" },
    },
    {
      ...base,
      id: "triage-sweep-a1b2c3",
      name: "Triage sweep",
      kind: "recurring",
      expression: "rate(6 hours)",
      timezone: "Europe/Istanbul",
      prompt: "Look for new issues without a first response in strands-agents/harness-sdk and draft one.",
      skill: null,
      session_mode: "single",
      notify: { kind: "slack", channel: "C0123ABCD" },
      status: "paused",
      enabled: false,
      version: 3,
      created_by: alice,
      updated_by: alice,
      created_at: iso(60 * 24 * 5),
      updated_at: iso(60 * 5),
      last_run: null,
      sync_state: "unsynced",
      sync_error: "ThrottlingException: Rate exceeded",
    },
    {
      ...base,
      id: "release-reminder-d4e5f6",
      name: "Release notes reminder",
      kind: "once",
      expression: `at(${new Date(Date.now() + 2 * 86_400_000).toISOString().slice(0, 10)}T09:00:00)`,
      timezone: "America/New_York",
      prompt: "Draft the release notes for the next harness-sdk release and post them on the tracking issue.",
      skill: null,
      session_mode: "per-run",
      notify: { kind: "github", url: "https://github.com/strands-agents/harness-sdk/issues/4100" },
      status: "active",
      enabled: true,
      version: 1,
      created_by: alice,
      updated_by: alice,
      created_at: iso(90),
      updated_at: iso(90),
      last_run: null,
    },
    {
      ...base,
      id: DEPENDENCY_REPORT_ID,
      name: "Weekly dependency report",
      kind: "recurring",
      expression: "cron(0 9 ? * MON *)",
      timezone: "UTC",
      prompt: "Summarize new Dependabot alerts across the SDK repositories and update the tracking issue.",
      skill: null,
      session_mode: "daily",
      notify: null,
      status: "active",
      enabled: true,
      version: 4,
      created_by: MOCK_PORTAL_ACTOR,
      updated_by: MOCK_PORTAL_ACTOR,
      created_at: iso(60 * 24 * 45),
      updated_at: iso(60 * 24 * 6),
      last_run: { time: iso(180), status: "dispatched", session_id: DEPENDENCY_REPORT_SESSION, trigger: "schedule" },
    },
  ];
}

// --- Conversations ---------------------------------------------------------------------------------

const HARNESS = "strands-agents/harness-sdk";
const pr = (repo: string, n: number) => ({ session_id: itemToSessionId(repo, "pr", n), target: `https://github.com/${repo}/pull/${n}` });

/**
 * Ledger-shaped sessions beyond the work products' (see MockApi.listSessions): the viewer's chats
 * (one failed, one running, one done), the team's running work, today's finished work, the failed
 * run of the viewer's schedule, and Strandly's takes on the PRs the mock GitHub client reports.
 */
export function mockConversations(): SessionSummary[] {
  const row = (s: Partial<SessionSummary> & { session_id: string; last_activity: string; last_status: string }): SessionSummary => ({
    runs: 1,
    tokens_total: 0,
    latest_prompt: null,
    target: null,
    description: null,
    title: null,
    result_summary: null,
    error: null,
    trigger_source: "portal:chat",
    personality: null,
    ...s,
  });
  return [
    row({
      session_id: DEMO_CHATS.evalRunner,
      title: "Port the eval runner to Rust",
      description: "Port the eval runner to Rust and keep the CLI flags the same.",
      last_activity: iso(120),
      last_status: "failed",
      runs: 3,
      error: "Sandbox out of disk during `cargo build --release`: No space left on device (os error 28).",
      personality: "hype",
    }),
    row({
      session_id: DEMO_CHATS.retryTests,
      description: "Check the other retry tests for the same pattern",
      latest_prompt: "Yes, fix all four and run the retry suite.",
      runs: 2,
      last_activity: iso(0),
      last_status: "running",
    }),
    row({
      session_id: DEMO_CHATS.docsLinks,
      title: "Docs links broke on main",
      description: "The docs link checker is red on main. Find the broken links and fix them.",
      last_activity: iso(50),
      last_status: "completed",
      result_summary: "Fixed 3 broken links in `docs/` and opened #2971.",
      personality: "terse",
    }),
    row({
      session_id: OLDER_CHAT,
      title: "Bedrock retry loop after a throttle",
      description: "Why does the Bedrock retry loop spin after a throttle?",
      last_activity: iso(2880),
      last_status: "completed",
      runs: 2,
      result_summary:
        "The backoff resets to zero after the first 429, so every retry fires at once. Capping it and keeping the attempt count fixes it; #4212 does that.",
      personality: "chill",
    }),
    row({
      session_id: "slack-T0EXAMPLE-C0EXAMPLE-1766330000-000100",
      title: "Why is the Bedrock integ test so slow?",
      last_activity: iso(1),
      last_status: "running",
      trigger_source: "slack:C0EXAMPLE",
      personality: "chill",
    }),
    row({
      session_id: "portal-priya-20261221-d4e5f6a7",
      title: "Draft the 0.7 release notes",
      last_activity: iso(4),
      last_status: "running",
      personality: "terse",
    }),
    row({
      ...pr(HARNESS, 2966),
      title: "Mock the Bedrock stream in the integ test",
      last_activity: iso(20),
      last_status: "completed",
      result_summary: "PR open, checks passing. The test takes 2 s now.",
      personality: "chill",
    }),
    row({
      ...pr("strands-agents/devtools", 141),
      title: "Review: sandbox volume mounts",
      last_activity: iso(65),
      last_status: "completed",
      result_summary: "Reviewed: 2 suggestions, 1 question.",
    }),
    row({
      session_id: PARITY_SESSION,
      title: "daily-parity-sync",
      last_activity: iso(Math.max(PARITY_RUN_AGO - 9, 0)),
      last_status: "completed",
      runs: 1,
      trigger_source: "scheduled:daily-parity-sync",
      result_summary:
        "Checked 7 harness-sdk PRs merged yesterday. 3 already match the TypeScript SDK and 2 change no code; opened #612 and #613 for the other 2.",
    }),
    row({
      session_id: DEPENDENCY_REPORT_SESSION,
      title: "Weekly dependency report",
      last_activity: iso(178),
      last_status: "failed",
      trigger_source: `scheduled:${DEPENDENCY_REPORT_ID}`,
      error: "GitHub API rate limit exceeded (HTTP 403) while listing Dependabot alerts.",
    }),
    row({
      ...pr(HARNESS, 2963),
      title: "Fix dropped final delta in stream handler",
      last_activity: iso(60 * 26),
      last_status: "completed",
      result_summary:
        "Strandly found this regression in nightly triage: streamed replies lost their last sentence. The fix has a regression test, and 14 of 14 checks pass.",
    }),
    row({
      ...pr(HARNESS, 2948),
      title: "Document the retry settings",
      last_activity: iso(60 * 30),
      last_status: "completed",
      result_summary: "Opened #2948 with a page for the retry settings. Waiting on review.",
    }),
    row({
      ...pr(HARNESS, 2954),
      title: "Add jitter to retry backoff",
      last_activity: iso(30),
      last_status: "completed",
      result_summary: "`test_retry` timed out on the macOS runner. It's flaky, not your change: it failed on main twice this week.",
    }),
  ];
}
