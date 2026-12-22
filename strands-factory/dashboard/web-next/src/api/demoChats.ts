/**
 * The demo chats' transcripts: several turns each where Strandly reads files, runs commands, fails
 * a build or a test and fixes it, calls GitHub and hands work to a subagent, stored the way the SDK
 * stores a turn (the call message, then a user-role message of results). One chat is still running:
 * its live turn streams tool activity, a subagent's nested steps, and a call that never finishes.
 */
import type { ChatEvent, ChatMessage } from "./types";
import { DEMO_CHATS } from "./fixtures";

export interface DemoCall {
  name: string;
  /** The call's arguments as the model sent them (JSON text). */
  input: string;
  status?: "success" | "error";
  result: string;
}

/** One model step: optional narration, its tool calls, and their results. */
export interface DemoStep {
  say?: string;
  calls: DemoCall[];
}

export interface DemoTurn {
  /** When the ask was sent. */
  minutesAgo: number;
  ask: string;
  steps: DemoStep[];
  /** Absent while the turn is still running. */
  reply?: string;
  /** The run ended in an error: `reply` is its caption. */
  failed?: boolean;
}

const STEP_MS = 25_000;

/** `turns` as stored messages: each ask, each step's calls and results, the reply. */
export function storedTurns(sessionId: string, turns: DemoTurn[], now = Date.now()): ChatMessage[] {
  const out: ChatMessage[] = [];
  for (const turn of turns) {
    let at = now - turn.minutesAgo * 60_000;
    const push = (m: Omit<ChatMessage, "historyId" | "timestamp">) => {
      out.push({ ...m, historyId: `${sessionId}#${out.length}`, timestamp: new Date(at).toISOString() });
      at += STEP_MS;
    };
    push({ role: "user", text: turn.ask, blocks: [{ kind: "text", text: turn.ask }] });
    turn.steps.forEach((step, s) => {
      const ids = step.calls.map((_, c) => `${sessionId}-${out.length}-${s}-${c}`);
      push({
        role: "agent",
        text: step.say ?? "",
        blocks: [
          ...(step.say ? [{ kind: "text" as const, text: step.say }] : []),
          ...step.calls.map((call, c) => ({ kind: "tool" as const, id: ids[c], name: call.name, input: call.input })),
        ],
      });
      push({
        role: "user",
        text: "",
        blocks: step.calls.map((call, c) => ({ kind: "result" as const, id: ids[c], status: call.status ?? "success", text: call.result })),
      });
    });
    if (turn.reply === undefined) continue;
    const failed = turn.failed ? { failed: true } : {};
    push({ role: "agent", text: turn.reply, blocks: [{ kind: "text", text: turn.reply, ...failed }], ...failed });
  }
  return out;
}

// --- Call shapes -----------------------------------------------------------------------------------

const REPO = "/mnt/workspace/harness-sdk";
const shell = (command: string, extra: Record<string, unknown> = {}) => JSON.stringify({ command, ...extra });
const out = (output: string, exit_code = 0, error = "") => JSON.stringify({ output, error, exit_code });
const json = (v: unknown) => JSON.stringify(v);
const wrote = (path: string, content: string) => `Wrote ${content.replace(/\n$/, "").split("\n").length} lines to ${path}.`;
/** A `read` result: `cat -n` lines from `from`, then the window note. */
const numbered = (from: number, body: string[], total: number) =>
  body.map((l, i) => `${String(from + i).padStart(6)}\t${l}`).join("\n") +
  `\n[Showing lines ${from}-${from + body.length - 1} of ${total}. Use offset/limit to read more.]`;

// --- Docs links broke on main (done, terse) ------------------------------------------------------

const DOCS_LINKS: DemoTurn[] = [
  {
    minutesAgo: 57,
    ask: "The docs link checker is red on main. Find the broken links and fix them.",
    steps: [
      {
        say: "Running the checker.",
        calls: [
          {
            name: "shell",
            input: shell(`cd ${REPO} && npm run --silent docs:links`),
            result: out(
              "Checked 214 files, 1,882 links.\n\n" +
                "✗ docs/user-guide/concepts/tools.md:42\n  ../agents/session-management.md (file not found)\n" +
                "✗ docs/user-guide/deploy/lambda.md:18\n  https://docs.aws.amazon.com/lambda/latest/dg/python-package.html#python-package-create-dependencies (anchor not found)\n" +
                "✗ docs/api-reference/models.md:7\n  ./bedrock.md#configuration (anchor not found)\n\n3 broken links.\n",
              1,
            ),
          },
        ],
      },
      {
        say: "Three links point at moved targets. Finding where they went.",
        calls: [
          {
            name: "shell",
            input: shell(`cd ${REPO} && git log --oneline -3 --stat -- docs/user-guide/concepts/agents docs/api-reference/bedrock.md`),
            result: out(
              "e41b2c0 docs: move session management under state/\n docs/user-guide/concepts/{agents => state}/session-management.md | 0\n" +
                "9a07d13 docs(bedrock): rename the Configuration section to Config\n docs/api-reference/bedrock.md | 4 ++--\n",
            ),
          },
          {
            name: "read",
            input: json({ path: `${REPO}/docs/user-guide/concepts/tools.md`, offset: 38, limit: 8 }),
            result: numbered(
              38,
              [
                "## Tool state",
                "",
                "A tool can read and write the agent's state through the tool context.",
                "",
                "State outlives a single call. To keep it across process restarts, see",
                "[session management](../agents/session-management.md).",
                "",
                "```python",
              ],
              131,
            ),
          },
        ],
      },
      {
        say: "Fixing each link.",
        calls: [
          {
            name: "edit",
            input: json({
              path: `${REPO}/docs/user-guide/concepts/tools.md`,
              old_str: "[session management](../agents/session-management.md).",
              new_str: "[session management](../state/session-management.md).",
            }),
            result: `Edited ${REPO}/docs/user-guide/concepts/tools.md.`,
          },
          {
            name: "edit",
            input: json({
              path: `${REPO}/docs/user-guide/deploy/lambda.md`,
              old_str: "python-package.html#python-package-create-dependencies",
              new_str: "python-package.html#python-package-dependencies",
            }),
            result: `Edited ${REPO}/docs/user-guide/deploy/lambda.md.`,
          },
          {
            name: "edit",
            input: json({
              path: `${REPO}/docs/api-reference/models.md`,
              old_str: "(./bedrock.md#configuration)",
              new_str: "(./bedrock.md#config)",
            }),
            result: `Edited ${REPO}/docs/api-reference/models.md.`,
          },
        ],
      },
      {
        say: "Re-checking, then pushing a branch.",
        calls: [
          {
            name: "shell",
            input: shell(`cd ${REPO} && npm run --silent docs:links`),
            result: out("Checked 214 files, 1,882 links.\n\n✓ No broken links.\n"),
          },
          {
            name: "shell",
            input: shell(
              `cd ${REPO} && git checkout -qb agent-tasks/docs-links && git commit -qam "docs: fix three links that moved" && git push -q origin HEAD && git log --oneline -1`,
            ),
            result: out("c7d0e5a docs: fix three links that moved\n"),
          },
        ],
      },
      {
        say: "Pushed. Opening the PR.",
        calls: [
          {
            name: "use_github",
            input: json({
              label: "Open the docs fix",
              rest_method: "POST",
              rest_path: "/repos/strands-agents/harness-sdk/pulls",
              rest_body: {
                head: "agent-tasks/docs-links",
                base: "main",
                title: "docs: fix three links that moved",
                body: "The link checker fails on main: three targets moved in e41b2c0 and 9a07d13 and on the AWS docs site. This points each link at its new place.",
              },
            }),
            result: json({
              number: 2971,
              html_url: "https://github.com/strands-agents/harness-sdk/pull/2971",
              state: "open",
              draft: false,
            }),
          },
        ],
      },
    ],
    reply:
      "Fixed 3 links:\n\n" +
      "- `concepts/tools.md`: session management moved to `concepts/state/`.\n" +
      "- `deploy/lambda.md`: the AWS anchor is now `#python-package-dependencies`.\n" +
      "- `api-reference/models.md`: `#configuration` is `#config`.\n\n" +
      "Checker passes. Opened [#2971](https://github.com/strands-agents/harness-sdk/pull/2971).",
  },
];

// --- Port the eval runner to Rust (failed, hype) ---------------------------------------------------

const RUNNER = `${REPO}/evals/runner-rs`;

const CARGO_TOML =
  '[package]\nname = "eval-runner"\nversion = "0.1.0"\nedition = "2024"\n\n' +
  '[dependencies]\nclap = { version = "4.5", features = ["derive"] }\ntokio = { version = "1", features = ["rt-multi-thread", "macros"] }\n' +
  'serde = { version = "1", features = ["derive"] }\n';

const MAIN_RS = [
  "//! The eval runner: runs a suite of cases against a model and writes a JSON report.",
  "use clap::Parser;",
  "",
  "mod cli;",
  "mod report;",
  "",
  "#[tokio::main]",
  "async fn main() -> anyhow::Result<()> {",
  "    let args = cli::Args::parse();",
  "    let cases = report::load_cases(&args.suite)?;",
  "    let results = report::run(cases, args.max_concurrency, args.timeout).await;",
  "    report::write(&args.out, &results)?;",
  "    Ok(())",
  "}",
  "",
].join("\n");

const EVAL_RUNNER: DemoTurn[] = [
  {
    minutesAgo: 205,
    ask: "Port the eval runner to Rust and keep the CLI flags the same.",
    steps: [
      {
        say: "Ooh, a port! Let me see what the Python runner does first.",
        calls: [
          {
            name: "update_artifact",
            input: json({ title: "Port the eval runner to Rust", summary: "Plan: 9 steps", progress: { done: 0, total: 9 }, html: "<h1>Port the eval runner to Rust</h1>" }),
            result: "Artifact updated to v1: Plan: 9 steps",
          },
          {
            name: "shell",
            input: shell(`cd ${REPO} && wc -l evals/runner/*.py && rg -n "add_argument" evals/runner/cli.py`),
            result: out(
              "   88 evals/runner/cli.py\n  214 evals/runner/report.py\n  141 evals/runner/run.py\n  443 total\n" +
                '14:    parser.add_argument("suite", help="Path to the suite file")\n' +
                '15:    parser.add_argument("--model", default="bedrock/global.anthropic.claude-opus-5-5")\n' +
                '16:    parser.add_argument("--max-concurrency", type=int, default=4)\n' +
                '17:    parser.add_argument("--timeout", type=float, default=120.0)\n' +
                '18:    parser.add_argument("--out", default="report.json")\n',
            ),
          },
          {
            name: "read",
            input: json({ path: `${REPO}/evals/runner/run.py`, offset: 30, limit: 12 }),
            result: numbered(
              30,
              [
                "async def run_cases(cases, max_concurrency, timeout):",
                "    gate = asyncio.Semaphore(max_concurrency)",
                "",
                "    async def one(case):",
                "        async with gate:",
                "            try:",
                "                return await asyncio.wait_for(case.run(), timeout)",
                "            except asyncio.TimeoutError:",
                "                return CaseResult.timed_out(case)",
                "",
                "    return await asyncio.gather(*(one(c) for c in cases))",
                "",
              ],
              141,
            ),
          },
        ],
      },
      {
        say: "A subagent can list everything the port has to keep while I plan the crate.",
        calls: [
          {
            name: "subagent",
            input: json({
              task: "List every behavior of the Python eval runner in evals/runner/ that a Rust port must keep: flags and defaults, exit codes, the report's JSON fields and their order, and how timeouts count. Read only; report a checklist.",
              model: "fast",
              tools: ["shell", "read"],
            }),
            result:
              "Checklist (evals/runner):\n" +
              "- Flags: suite (positional), --model, --max-concurrency (4), --timeout (120.0 s), --out (report.json).\n" +
              "- Exit code 0 when every case passes, 1 when any fails, 2 on a bad suite file.\n" +
              "- report.json: {suite, model, started_at, cases: [{id, status, duration_ms, error?}]}, keys in that order.\n" +
              '- A timed-out case counts as failed with error "timeout".',
          },
        ],
      },
      {
        say: "Got the checklist. Writing the crate.",
        calls: [
          {
            name: "write",
            input: json({ path: `${RUNNER}/Cargo.toml`, content: CARGO_TOML }),
            result: wrote(`${RUNNER}/Cargo.toml`, CARGO_TOML),
          },
          {
            name: "write",
            input: json({ path: `${RUNNER}/src/main.rs`, content: MAIN_RS }),
            result: wrote(`${RUNNER}/src/main.rs`, MAIN_RS),
          },
        ],
      },
      {
        say: "First build.",
        calls: [
          {
            name: "shell",
            input: shell(`cd ${RUNNER} && cargo build -q`, { timeout: 600 }),
            result: out(
              "",
              101,
              'error[E0433]: failed to resolve: use of undeclared crate or module `anyhow`\n --> src/main.rs:8:22\n  |\n8 | async fn main() -> anyhow::Result<()> {\n  |                    ^^^^^^ use of undeclared crate or module `anyhow`\n\nerror: could not compile `eval-runner` (bin "eval-runner") due to 1 previous error\n',
            ),
          },
        ],
      },
      {
        say: "Forgot `anyhow` and `serde_json`. Adding them, then running the tests.",
        calls: [
          {
            name: "edit",
            input: json({
              path: `${RUNNER}/Cargo.toml`,
              old_str: 'serde = { version = "1", features = ["derive"] }\n',
              new_str: 'serde = { version = "1", features = ["derive"] }\nserde_json = "1"\nanyhow = "1"\n',
            }),
            result: `Edited ${RUNNER}/Cargo.toml.`,
          },
          {
            name: "shell",
            input: shell(`cd ${RUNNER} && cargo test -q 2>&1 | tail -15`, { timeout: 600 }),
            result: out(
              "\nrunning 12 tests\n...........F\nfailures:\n\n---- cli::tests::flags_match_python stdout ----\n" +
                "thread 'cli::tests::flags_match_python' panicked at src/cli.rs:61:9:\nassertion `left == right` failed\n" +
                '  left: ["suite", "--model", "--max_concurrency", "--timeout", "--out"]\n' +
                ' right: ["suite", "--model", "--max-concurrency", "--timeout", "--out"]\n\n' +
                "test result: FAILED. 11 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.41s\n",
              101,
            ),
          },
        ],
      },
      {
        say: "The flag test caught it: clap kept the underscore. One attribute fixes that.",
        calls: [
          {
            name: "edit",
            input: json({
              path: `${RUNNER}/src/cli.rs`,
              old_str: "    #[arg(long, default_value_t = 4)]\n    pub max_concurrency: usize,",
              new_str: '    #[arg(long = "max-concurrency", default_value_t = 4)]\n    pub max_concurrency: usize,',
            }),
            result: `Edited ${RUNNER}/src/cli.rs.`,
          },
          {
            name: "shell",
            input: shell(`cd ${RUNNER} && cargo test -q 2>&1 | tail -4`, { timeout: 600 }),
            result: out(
              "\nrunning 12 tests\n............\ntest result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.38s\n",
            ),
          },
        ],
      },
      {
        say: "All 12 pass. Updating the report.",
        calls: [
          {
            name: "update_artifact",
            input: json({ title: "Port the eval runner to Rust", summary: "Step 5: 12 of 12 tests pass", progress: { done: 5, total: 9 }, html: "<h1>Port the eval runner to Rust</h1>" }),
            result: "Artifact updated to v11: Step 5: 12 of 12 tests pass",
          },
        ],
      },
    ],
    reply:
      "The Rust runner builds and all 12 tests pass, including one that checks every flag against the Python CLI! 🎉\n\n" +
      "| Kept | How |\n|---|---|\n| Flags and defaults | `clap` derive, checked by `flags_match_python` |\n| Exit codes 0, 1, 2 | `report::exit_code` |\n| Report fields, in order | `serde` struct order |\n\n" +
      "Next up is a release build and a timing comparison. Want me to go for it?",
  },
  {
    minutesAgo: 124,
    ask: "Yes, do the release build and compare timings.",
    steps: [
      {
        say: "On it! Release build first.",
        calls: [
          {
            name: "shell",
            input: shell(`cd ${RUNNER} && cargo build --release`, { timeout: 900 }),
            result: out(
              "   Compiling proc-macro2 v1.0.92\n   Compiling tokio v1.43.0\n   Compiling clap_builder v4.5.23\n",
              101,
              "error: failed to write /mnt/workspace/harness-sdk/evals/runner-rs/target/release/deps/libtokio-4f1d2a.rlib: No space left on device (os error 28)\n\nerror: could not compile `tokio` (lib) due to 1 previous error\n",
            ),
          },
          {
            name: "shell",
            input: shell("df -h /mnt/workspace"),
            result: out("Filesystem      Size  Used Avail Use% Mounted on\n/dev/nvme1n1     20G   20G     0 100% /mnt/workspace\n"),
          },
        ],
      },
      {
        say: "Out of disk. I'll note it in the report so you can pick the fix.",
        calls: [
          {
            name: "update_artifact",
            input: json({ title: "Port the eval runner to Rust", summary: "Step 6 failed: out of disk", progress: { done: 5, total: 9 }, html: "<h1>Port the eval runner to Rust</h1>" }),
            result: "Artifact updated to v12: Step 6 failed: out of disk",
          },
        ],
      },
    ],
    reply: "The run failed: Sandbox out of disk during `cargo build --release`: No space left on device (os error 28).",
    failed: true,
  },
];

// --- Add jitter to retry backoff, PR #2954 (needs you: checks failing) ------------------------------

const JITTER_PR: DemoTurn[] = [
  {
    minutesAgo: 33,
    ask: "Why did CI fail on my PR #2954?",
    steps: [
      {
        say: "Checking the PR's checks.",
        calls: [
          {
            name: "use_github",
            input: json({
              label: "Checks on #2954",
              query_type: "query",
              query:
                "query($owner: String!, $repo: String!, $n: Int!) { repository(owner: $owner, name: $repo) { pullRequest(number: $n) { commits(last: 1) { nodes { commit { oid statusCheckRollup { state contexts(first: 50) { nodes { ... on CheckRun { name conclusion detailsUrl } } } } } } } } } }",
              variables: { owner: "strands-agents", repo: "harness-sdk", n: 2954 },
            }),
            result: json({
              state: "FAILURE",
              failed: [
                {
                  name: "test (macos-latest)",
                  conclusion: "FAILURE",
                  detailsUrl: "https://github.com/strands-agents/harness-sdk/actions/runs/12931/job/31877420113",
                },
              ],
              passed: 13,
            }),
          },
          {
            name: "use_github",
            input: json({
              label: "Failed job log",
              rest_method: "GET",
              rest_path: "/repos/strands-agents/harness-sdk/actions/jobs/31877420113/logs",
            }),
            result:
              "2026-12-21T19:41:07Z tests/retry/test_retry.py::test_retry_backoff_fires FAILED\n" +
              "2026-12-21T19:41:07Z E   TimeoutError: backoff did not fire within 2.0 s (took 2.31 s)\n" +
              "2026-12-21T19:41:07Z FAILED tests/retry/test_retry.py::test_retry_backoff_fires - TimeoutError\n" +
              "2026-12-21T19:41:08Z ===== 1 failed, 612 passed, 4 skipped in 184.22s =====\n",
          },
        ],
      },
      {
        say: "One test timed out on macOS. Checking whether your change touches it.",
        calls: [
          {
            name: "shell",
            input: shell(`cd ${REPO} && git fetch -q origin pull/2954/head:pr-2954 && git diff --stat main...pr-2954`),
            result: out(
              " src/strands/retry/backoff.py      | 18 ++++++++++++++----\n tests/retry/test_backoff_jitter.py | 41 +++++++++++++++++++++++++++++++++\n 2 files changed, 55 insertions(+), 4 deletions(-)\n",
            ),
          },
          {
            name: "read",
            input: json({ path: `${REPO}/tests/retry/test_retry.py`, offset: 44, limit: 10 }),
            result: numbered(
              44,
              [
                "async def test_retry_backoff_fires(fake_model):",
                "    fake_model.fail_next(2, status=429)",
                '    task = asyncio.create_task(agent.invoke_async("hi"))',
                "    # The first retry waits about 1 s; leave room for it.",
                "    await asyncio.sleep(2.0)",
                '    assert fake_model.calls == 3, "backoff did not fire"',
                "    await task",
                "",
                "",
                "async def test_retry_gives_up(fake_model):",
              ],
              118,
            ),
          },
        ],
      },
      {
        say: "Your diff doesn't touch that test. Checking main for the same failure.",
        calls: [
          {
            name: "use_github",
            input: json({
              label: "Recent runs of this test on main",
              rest_method: "GET",
              rest_path: "/repos/strands-agents/harness-sdk/actions/runs?branch=main&status=failure&created=>2026-12-14",
            }),
            result: json({
              total_count: 2,
              workflow_runs: [
                {
                  id: 12890,
                  head_sha: "77ae1c2",
                  created_at: "2026-12-19T08:12:44Z",
                  failed_test: "test_retry_backoff_fires (macos-latest)",
                },
                {
                  id: 12811,
                  head_sha: "c02f9d8",
                  created_at: "2026-12-16T15:03:10Z",
                  failed_test: "test_retry_backoff_fires (macos-latest)",
                },
              ],
            }),
          },
        ],
      },
    ],
    reply:
      "The `test_retry` job timed out on the macOS runner. The test waits a fixed 2 seconds for the backoff to fire, and that runner took 2.3.\n\n" +
      "Your change didn't cause it: it doesn't touch `test_retry.py`, and the same test failed on main twice this week.\n\n" +
      "Want me to rerun the job, or make the test wait on the backoff event instead of sleeping?",
  },
];

// --- Retry tests that sleep (working) --------------------------------------------------------------

const RETRY_TESTS: DemoTurn[] = [
  {
    minutesAgo: 16,
    ask: "Check the other retry tests for the same pattern as #2954: a fixed sleep instead of waiting on the backoff.",
    steps: [
      {
        say: "Looking for retry tests that sleep a fixed time.",
        calls: [
          {
            name: "shell",
            input: shell(`cd ${REPO} && rg -n "(time|asyncio)\\.sleep\\(" tests | rg -i "retry|throttl"`),
            result: out(
              "tests/retry/test_retry.py:48:    await asyncio.sleep(2.0)\n" +
                "tests/retry/test_backoff.py:91:    await asyncio.sleep(2)\n" +
                "tests/retry/test_throttle.py:37:    time.sleep(1.5)\n" +
                "tests/integ/test_bedrock_retry.py:112:    await asyncio.sleep(5)\n",
            ),
          },
          {
            name: "read",
            input: json({ path: `${REPO}/tests/retry/test_throttle.py`, offset: 30, limit: 10 }),
            result: numbered(
              30,
              [
                "def test_throttle_backs_off(fake_model):",
                "    fake_model.fail_next(1, status=429)",
                "    started = time.monotonic()",
                '    thread = threading.Thread(target=agent, args=("hi",))',
                "    thread.start()",
                "    # One retry, about 1 s.",
                "    time.sleep(1.5)",
                "    assert fake_model.calls == 2",
                "    thread.join()",
                "",
              ],
              64,
            ),
          },
        ],
      },
    ],
    reply:
      "Four tests sleep instead of waiting:\n\n" +
      "| Test | Sleeps | Waits for |\n|---|---|---|\n" +
      "| `test_retry.py:48` | 2 s | one retry (the #2954 failure) |\n| `test_backoff.py:91` | 2 s | two retries |\n| `test_throttle.py:37` | 1.5 s | one retry |\n| `integ/test_bedrock_retry.py:112` | 5 s | a real 429 from Bedrock |\n\n" +
      "Each one fails on a slow runner. Want me to switch all four to wait on the backoff event?",
  },
  // Still being answered: see LIVE_RETRY_TESTS.
  { minutesAgo: 4, ask: "Yes, fix all four and run the retry suite.", steps: [] },
];

/** The stored transcript of a demo chat, or null for a session without one. */
export function demoTranscript(sessionId: string, now = Date.now()): ChatMessage[] | null {
  switch (sessionId) {
    case DEMO_CHATS.docsLinks:
      return storedTurns(sessionId, DOCS_LINKS, now);
    case DEMO_CHATS.evalRunner:
      return storedTurns(sessionId, EVAL_RUNNER, now);
    case DEMO_CHATS.jitterPr:
      return storedTurns(sessionId, JITTER_PR, now);
    case DEMO_CHATS.retryTests:
      return storedTurns(sessionId, RETRY_TESTS, now);
    default:
      return null;
  }
}

// --- The running chat's live turn ------------------------------------------------------------------

/** Text split into a few deltas, the way a reply streams. */
function say(text: string): ChatEvent[] {
  const words = text.split(" ");
  const chunks: ChatEvent[] = [];
  for (let i = 0; i < words.length; i += 6)
    chunks.push({ kind: "text", text: words.slice(i, i + 6).join(" ") + (i + 6 < words.length ? " " : "") });
  return chunks;
}

function call(id: string, tool: string, input: string): ChatEvent[] {
  return [
    { kind: "tool_start", tool, toolUseId: id, data: { input: "" } },
    { kind: "tool_input", tool, toolUseId: id, data: { input } },
  ];
}

function result(id: string, text: string, status = "success"): ChatEvent {
  return { kind: "tool_result", toolUseId: id, data: { status, content: [{ text }] } };
}

/** One of the subagent's own steps, nested under its call. */
function sub(id: string, data: ChatEvent["data"]): ChatEvent {
  return { kind: "tool_stream", tool: "subagent", toolUseId: id, data };
}

const LIVE_RETRY_TESTS: ChatEvent[] = [
  { kind: "turn_start", data: { reason: "start" } },
  ...say("Switching the three unit tests to wait on the backoff event."),
  ...call(
    "live-edit-1",
    "edit",
    json({
      path: `${REPO}/tests/retry/test_retry.py`,
      old_str: "    await asyncio.sleep(2.0)\n    assert fake_model.calls == 3",
      new_str: "    await fake_model.wait_for_calls(3, timeout=10)",
    }),
  ),
  result("live-edit-1", `Edited ${REPO}/tests/retry/test_retry.py.`),
  ...call(
    "live-edit-2",
    "edit",
    json({
      path: `${REPO}/tests/retry/test_backoff.py`,
      old_str: "    await asyncio.sleep(2)\n",
      new_str: "    await fake_model.wait_for_calls(3, timeout=10)\n",
    }),
  ),
  result("live-edit-2", `Edited ${REPO}/tests/retry/test_backoff.py.`),
  ...call(
    "live-edit-3",
    "edit",
    json({
      path: `${REPO}/tests/retry/test_throttle.py`,
      old_str: "    time.sleep(1.5)\n    assert fake_model.calls == 2",
      new_str: "    assert fake_model.wait_for_calls_sync(2, timeout=10)",
    }),
  ),
  result("live-edit-3", `Edited ${REPO}/tests/retry/test_throttle.py.`),
  ...say("The integ test talks to Bedrock, so a subagent moves it onto the stub while I run the unit suite."),
  ...call(
    "live-sub-1",
    "subagent",
    json({
      task: "In tests/integ/test_bedrock_retry.py, replace the 5 s sleep at line 112 with a wait on the stub's call count, the way tests/retry/test_retry.py now waits. Run that test against the stub (-k stub) and report the result.",
      tools: ["shell", "read", "edit"],
    }),
  ),
  result("live-sub-1", "Started background task bg-7f3c. Its report arrives when it finishes."),
  sub("live-sub-1", { kind: "tool_start", tool: "read", input: "tests/integ/test_bedrock_retry.py" }),
  sub("live-sub-1", { kind: "tool_result", tool: "read", status: "success" }),
  sub("live-sub-1", { kind: "text", text: "The stub answers 429 twice, then 200. Waiting on three calls." }),
  sub("live-sub-1", { kind: "tool_start", tool: "edit", input: "tests/integ/test_bedrock_retry.py" }),
  sub("live-sub-1", { kind: "tool_result", tool: "edit", status: "success" }),
  sub("live-sub-1", { kind: "tool_start", tool: "shell", input: "pytest -q tests/integ/test_bedrock_retry.py -k stub" }),
  ...say("Running the retry suite."),
  ...call("live-shell-1", "shell", shell(`cd ${REPO} && pytest -q tests/retry`, { timeout: 600 })),
];

/** The running demo chat's live turn: it streams these, then keeps running. */
export function demoLiveEvents(sessionId: string): ChatEvent[] | null {
  return sessionId === DEMO_CHATS.retryTests ? LIVE_RETRY_TESTS : null;
}
