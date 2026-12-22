/**
 * Demo task artifacts for the mock API: the Rust port's progress report and the stream fix's review
 * summary (several versions each) and the parity job's latest report, written the way the agent's `update_artifact` tool writes them
 * (static HTML and CSS that use the theme variables the portal injects).
 */
import { DEMO_CHATS, PARITY_RUN_AGO, PARITY_SESSION } from "./fixtures";
import type { ArtifactAction, ArtifactPage, ArtifactProgress, TaskArtifact } from "./types";
import { itemToSessionId } from "../lib/sessionId";

export const STREAM_FIX_SESSION = itemToSessionId("strands-agents/harness-sdk", "pr", 2963);

const minutesAgo = (m: number) => new Date(Date.now() - m * 60_000).toISOString();

const CHECK = '<svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path d="M3.5 8.5l3 3 6-7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>';
const CROSS = '<svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path d="M4.5 4.5l7 7m0-7l-7 7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>';
const DOTS = '<svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><circle cx="8" cy="8" r="5" fill="none" stroke="currentColor" stroke-width="2" stroke-dasharray="4 3"/></svg>';

const STYLE = `<style>
.a{padding:28px 32px 40px;max-width:880px}
.eb{font-size:12px;font-weight:650;color:var(--muted);letter-spacing:.02em}
h1{font-size:24px;line-height:1.2;letter-spacing:-.015em;margin:6px 0 4px}
.sub{color:var(--text-2);margin:0 0 20px}
h2{font-size:14px;margin:26px 0 10px}
h2 span{color:var(--muted);font-weight:600;margin-left:6px}
.stats{display:grid;grid-template-columns:repeat(3,1fr);gap:10px}
.st{border:1px solid var(--border);border-radius:14px;padding:12px 16px;background:var(--bg)}
.st b{display:block;font-size:24px;font-weight:720}.st b small{font-size:15px;font-weight:600;color:var(--text-2)}
.st span{font-size:13px;color:var(--text-2)}.st.bad b{color:var(--failed)}.st.run b{color:var(--running)}
.steps{border:1px solid var(--border);border-radius:14px;overflow:hidden}
.sp{display:grid;grid-template-columns:24px 1fr auto;gap:12px;padding:11px 16px;border-top:1px solid var(--border);align-items:start}
.sp:first-child{border-top:0}.sp b{font-weight:650}.sp small{display:block;color:var(--text-2);font-size:13px;margin-top:2px}
.sp .t{font-size:12px;color:var(--muted);white-space:nowrap}
.ic{width:22px;height:22px;border-radius:50%;display:grid;place-items:center;border:1.5px dashed var(--border)}
.ic.done{background:var(--done-bg);color:var(--done);border:0}.ic.failed{background:var(--failed);color:var(--surface);border:0}
.ic.running{background:var(--running-bg);color:var(--running);border:0}
.sp.failed{background:var(--failed-bg)}.sp.todo b{font-weight:500;color:var(--text-2)}
code{font-family:var(--mono);font-size:.88em;background:var(--hover);padding:1px 5px;border-radius:5px}
.two{display:grid;grid-template-columns:1fr 1fr;gap:20px}
table{width:100%;border-collapse:separate;border-spacing:0;border:1px solid var(--border);border-radius:14px;overflow:hidden;font-size:13px}
th{text-align:left;font-weight:650;font-size:12px;color:var(--muted);padding:8px 14px;background:var(--bg);border-bottom:1px solid var(--border)}
td{padding:8px 14px;border-bottom:1px solid var(--border)}tr:last-child td{border-bottom:0}.num{text-align:right}
.ok{color:var(--done);font-weight:650}.mut{color:var(--muted)}
.bar{display:grid;grid-template-columns:96px 1fr;gap:10px;align-items:center;font-size:12px;margin:6px 0}
.bar i{display:block;height:9px;border-radius:5px;margin:3px 0}.py{background:var(--muted)}.rs{background:var(--accent)}
.chart{border:1px solid var(--border);border-radius:14px;padding:14px 16px}
.note{font-size:12px;color:var(--muted);margin-top:8px}
.verdict{display:flex;gap:14px;align-items:center;padding:14px 16px;border-radius:14px;background:var(--done-bg)}
.verdict .vi{width:34px;height:34px;border-radius:50%;background:var(--done);color:var(--surface);display:grid;place-items:center;flex:none}
.verdict b{display:block;font-size:15px}.verdict small{font-size:13px;color:var(--text-2)}
.prose{line-height:1.6;color:var(--text-2);margin:0}
.diff{border:1px solid var(--border);border-radius:14px;overflow:hidden;font:12.5px/1.6 var(--mono);margin-bottom:10px}
.diff .fh{padding:7px 12px;background:var(--bg);border-bottom:1px solid var(--border);color:var(--text-2)}
.ln{display:grid;grid-template-columns:40px 1fr;white-space:pre;overflow:hidden}.ln .no{color:var(--muted);text-align:right;padding-right:10px}
.ln.add{background:var(--done-bg)}.ln.del{background:var(--failed-bg)}.ln.hunk{color:var(--muted);background:var(--hover)}
.ready{display:grid;gap:8px}.rd{display:grid;grid-template-columns:24px 140px 1fr;gap:10px;align-items:center}
.rd small{color:var(--text-2);font-size:13px}.ic.needs{background:var(--needs-bg);color:var(--needs);border:0}
.checks{display:grid;grid-template-columns:repeat(2,1fr);gap:6px 18px;font-size:13px}
.ck{display:flex;gap:8px;align-items:center}.ck svg{color:var(--done)}.ck .t{margin-left:auto;color:var(--muted)}
@media (max-width:640px){.a{padding:18px 16px 40px}h1{font-size:22px}.two,.checks{grid-template-columns:1fr}.stats{gap:8px}.st{padding:10px 12px}.st b{font-size:20px}.rd{grid-template-columns:24px 1fr}.rd small{grid-column:2}}
</style>`;

type StepState = "done" | "failed" | "running" | "todo";

function step(state: StepState, title: string, sub = "", time = ""): string {
  const icon = state === "done" ? CHECK : state === "failed" ? CROSS : state === "running" ? DOTS : "";
  return `<div class="sp ${state}"><span class="ic ${state}">${icon}</span><div><b>${title}</b>${sub ? `<small>${sub}</small>` : ""}</div><span class="t">${time}</span></div>`;
}

const RUST_STEPS: [string, string, string][] = [
  ["Map the Python runner's CLI flags and report format", "14 flags, 3 exit codes, 9 report fields", "Sat 4:02 PM"],
  ["Scaffold <code>runner-rs</code> with clap", "Same flag names and defaults", "4:09 PM"],
  ["Port the case loader and scorer", "<code>loader.rs</code>, <code>scorer.rs</code>", "4:31 PM"],
  ["Port the report writer", "serde, fields in the Python order", "4:44 PM"],
  ["Run the tests", "12 of 12 pass, including <code>flags_match_python</code>", "4:52 PM"],
];
const RUST_TODO = ["Compare timings on the 200-case suite", "Port the parallel runner", "Open a draft PR with the timing table"];

/** The Rust port's report after `done` steps; `sixth` is the release build's state once it started. */
function rustPage(done: number, sixth?: "failed" | "running"): string {
  const steps = RUST_STEPS.map(([t, s, time], i) => (i < done ? step("done", t, s, time) : step("todo", t)));
  const build = "Release build: <code>cargo build --release</code>";
  steps.push(
    sixth === "failed"
      ? step("failed", build, "No space left on device (os error 28). The sandbox has 8 GB; a release build with LTO needs about 12.", "Today 3:18 PM")
      : sixth === "running"
        ? step("running", build, "Retrying on a 40 GB volume. Compiling 212 of 268 crates.", "now")
        : step("todo", build),
  );
  steps.push(...RUST_TODO.map((t) => step("todo", t)));
  const tests = done >= 5 ? "12 <small>of 12</small>" : done >= 3 ? "7 <small>of 12</small>" : "0 <small>of 12</small>";
  const third =
    sixth === "failed"
      ? '<div class="st bad"><b>Step 6</b><span>Failed: out of disk</span></div>'
      : sixth === "running"
        ? '<div class="st run"><b>Step 6</b><span>Retrying with 40 GB</span></div>'
        : `<div class="st"><b>Step ${done + 1}</b><span>Up next</span></div>`;
  const summary = sixth === "failed" ? "5 done, 1 failed" : sixth === "running" ? "5 done, 1 running" : `${done} done`;
  const modules: [string, string, string][] = [
    ["cli.py", "cli.rs", done >= 2 ? "4 / 4" : "Step 2"],
    ["loader.py", "loader.rs", done >= 3 ? "3 / 3" : "Step 3"],
    ["scorer.py", "scorer.rs", done >= 3 ? "3 / 3" : "Step 3"],
    ["report.py", "report.rs", done >= 4 ? "2 / 2" : "Step 4"],
    ["parallel.py", "runner.rs", "Step 8"],
  ];
  const rows = modules
    .map(([a, b, c]) => `<tr><td><code>${a}</code></td><td><code>${b}</code></td><td class="num">${c.includes("/") ? `<span class="ok">${c}</span>` : `<span class="mut">${c}</span>`}</td></tr>`)
    .join("");
  const bars: [string, number, number][] = [["Load cases", 3.1, 0.4], ["Score", 34.6, 8.7], ["Write report", 3.5, 0.7]];
  const chart =
    done >= 5
      ? `<div class="chart">${bars.map(([l, py, rs]) => `<div class="bar"><span>${l}</span><div><i class="py" style="width:${(py / 34.6) * 90}%"></i><i class="rs" style="width:${(rs / 34.6) * 90}%"></i></div></div>`).join("")}<div class="note">Gray: Python 41.2 s. Green: Rust 9.8 s. Release build timings come in step 7.</div></div>`
      : '<div class="chart"><div class="note">Timings come after the tests pass.</div></div>';
  return `${STYLE}<div class="a"><div class="eb">evals/runner-rs · branch port/evals-rs</div>
<h1>Port the eval runner to Rust</h1><p class="sub">Progress report. The CLI keeps every flag and exit code of the Python runner.</p>
<div class="stats"><div class="st"><b>${done} <small>of 9</small></b><span>Steps done</span></div><div class="st"><b>${tests}</b><span>Tests pass</span></div>${third}</div>
<h2>Steps<span>${summary}</span></h2><div class="steps">${steps.join("")}</div>
<div class="two"><div><h2>Ported modules</h2><table><tr><th>Python</th><th>Rust</th><th class="num">Tests</th></tr>${rows}</table></div>
<div><h2>Timing<span>debug build, 200 cases</span></h2>${chart}</div></div></div>`;
}

function streamPage(rebased: boolean): string {
  const ln = (c: string, n: string, t: string) => `<div class="ln ${c}"><span class="no">${n}</span><span>${t}</span></div>`;
  const checks = ["Lint", "Types", "Unit · 3.10", "Unit · 3.11", "Unit · 3.12", "Unit · 3.13", "Integ · Bedrock", "Integ · OpenAI", "Integ · Anthropic", "Integ · Ollama", "Docs build", "Package", "CodeQL", "Coverage 91%"];
  const times = ["41s", "1m 12s", "2m 03s", "2m 01s", "1m 58s", "2m 10s", "4m 40s", "3m 12s", "3m 30s", "2m 44s", "1m 05s", "48s", "3m 20s", "2m 15s"];
  const rd = (state: string, t: string, s: string) => `<div class="rd"><span class="ic ${state}">${state === "done" ? CHECK : "?"}</span><b>${t}</b><small>${s}</small></div>`;
  return `${STYLE}<div class="a"><div class="eb">harness-sdk #2963 · fix/stream-final-delta into main</div>
<h1>Fix dropped final delta in stream handler</h1><p class="sub">Review summary. Strandly keeps it current as the PR and main change.</p>
<div class="verdict"><span class="vi">${CHECK}</span><div><b>Ready once you approve</b><small>14 of 14 checks pass · no conflicts · ${rebased ? "rebased on main 12 min ago" : "up to date with main"}</small></div></div>
<h2>Root cause</h2><p class="prose">When <code>messageStop</code> arrives in the same chunk as the last <code>contentBlockDelta</code>, <code>_drain</code> returned before applying the delta, so streamed replies lost their last sentence. It started when #2931 split chunk parsing; nightly triage caught it in #2961.</p>
<h2>The fix<span>2 files, +21 −2</span></h2>
<div class="diff"><div class="fh">src/strands/streaming/handler.py · +3 −2</div>${ln("hunk", "", "@@ -118,8 +118,9 @@ async def _drain(self, chunk: bytes) -> None:")}${ln("", "118", "    for event in parse_events(chunk):")}${ln("del", "119", '-       if event.type == "messageStop":')}${ln("del", "120", "-           return self._finish()")}${ln("", "119", "        self._apply(event)")}${ln("add", "120", '+       if event.type == "messageStop":')}${ln("add", "121", "+           self._flush_pending()")}${ln("add", "122", "+           return self._finish()")}</div>
<div class="diff"><div class="fh">tests/streaming/test_handler.py · +18</div>${ln("hunk", "", "@@ +212,6 @@")}${ln("add", "212", "+async def test_final_delta_kept_when_stop_shares_chunk():")}${ln("add", "213", '+    chunk = delta("last sentence.") + message_stop()')}${ln("add", "214", "+    reply = await collect(handler, [chunk])")}${ln("add", "215", '+    assert reply.text.endswith("last sentence.")')}</div>
<h2>Merge readiness</h2><div class="ready">${rd("done", "Checks", "14 of 14 pass")}${rd("done", "Regression test", "fails on main, passes here")}${rd("done", "Conflicts", "none with main")}${rd("done", "Changelog", "entry under Fixed")}${rd("needs", "Review", "waiting on you")}</div>
<h2>Checks<span>14 of 14 pass</span></h2><div class="checks">${checks.map((c, i) => `<div class="ck">${CHECK}<span>${c}</span><span class="t">${times[i]}</span></div>`).join("")}</div></div>`;
}

function parityPage(): string {
  const rows: [string, string, string][] = [
    ["#4231", "Cap retry backoff at 20 s", "Matches"],
    ["#4229", "Keep tool results in the final message", "Opened #612"],
    ["#4228", "Docs: session manager examples", "No code"],
    ["#4226", "Pass the region to the Bedrock client", "Matches"],
    ["#4225", "Stream stop reason on cancel", "Opened #613"],
    ["#4223", "Test: flaky retry timing", "No code"],
    ["#4220", "Rename the OTEL span attributes", "Matches"],
  ];
  const cell = (status: string) =>
    status.startsWith("Opened") ? `<span class="ok">${status}</span>` : status === "Matches" ? status : `<span class="mut">${status}</span>`;
  return `${STYLE}<div class="a"><div class="eb">daily-parity-sync · harness-sdk → sdk-typescript</div>
<h1>Parity report</h1><p class="sub">PRs merged to harness-sdk yesterday, checked against the TypeScript SDK.</p>
<div class="stats"><div class="st"><b>7</b><span>PRs merged</span></div><div class="st"><b>3</b><span>Already match</span></div><div class="st"><b>2</b><span>Ported, PRs open</span></div></div>
<h2>PRs<span>2 need a port, 2 have no code change</span></h2>
<table><thead><tr><th>PR</th><th>Change</th><th>TypeScript SDK</th></tr></thead><tbody>${rows
    .map(([n, t, st]) => `<tr><td><code>${n}</code></td><td>${t}</td><td>${cell(st)}</td></tr>`)
    .join("")}</tbody></table></div>`;
}

interface DemoVersion {
  summary: string;
  minutesAgo: number;
  html: () => string;
  progress?: ArtifactProgress;
  step?: string;
  actions?: ArtifactAction[];
}

const RUST_RETRY: ArtifactAction[] = [
  { id: "retry", label: "Retry with more disk", message: "Retry with more disk." },
  { id: "no-lto", label: "Build without LTO", message: "Build the release without LTO instead." },
];

/** Oldest first; a version's number is its position + 1. */
const RUST: DemoVersion[] = [
  { summary: "Plan: 9 steps", minutesAgo: 60 * 50, html: () => rustPage(0), progress: { done: 0, total: 9 }, step: "Mapping the Python CLI" },
  ...[1, 1, 2, 2, 3, 3, 3, 4, 4, 5].map((done, i) => ({
    summary: ["Step 1: CLI mapped", "14 flags listed", "Step 2: scaffolded", "clap flags match", "Step 3: loader ported", "Scorer ported", "Step 3: loader and scorer ported", "Report writer drafted", "Step 4: report writer ported", "Step 5: 12 of 12 tests pass"][i],
    minutesAgo: 60 * 49 - i * 25,
    html: () => rustPage(done),
    progress: { done, total: 9 },
    step: done < 5 ? "Porting the next module" : undefined,
  })),
  { summary: "Step 6 failed: out of disk", minutesAgo: 120, html: () => rustPage(5, "failed"), progress: { done: 5, total: 9 }, actions: RUST_RETRY },
];
const RUST_RETRYING: DemoVersion = {
  summary: "Retrying step 6 with 40 GB",
  minutesAgo: 0,
  html: () => rustPage(5, "running"),
  progress: { done: 5, total: 9 },
  step: "Retrying the release build",
};

const STREAM_ACTIONS: ArtifactAction[] = [
  { id: "rebase", label: "Rebase and re-run checks", message: "Rebase #2963 on main and re-run the checks." },
  { id: "edge-test", label: "Add an edge-case test", message: "Add a test where messageStop arrives alone in the next chunk." },
];

const STREAM: DemoVersion[] = [
  ...["Triage: replies lose their last sentence", "Reproduced on Bedrock", "Traced to _drain", "Root cause found", "Fix pushed, 14 of 14 checks", "Regression test added"].map((summary, i) => ({
    summary,
    minutesAgo: 60 * 28 - i * 15,
    html: () => streamPage(false),
    progress: { done: Math.min(i + 1, 5), total: 6 },
  })),
  { summary: "Review summary for #2963", minutesAgo: 60 * 26, html: () => streamPage(false), progress: { done: 6, total: 6 }, actions: STREAM_ACTIONS },
  { summary: "Rebased on main, checks re-ran", minutesAgo: 12, html: () => streamPage(true), progress: { done: 6, total: 6 }, actions: STREAM_ACTIONS },
];

const PARITY: DemoVersion[] = [
  { summary: "Checking 7 PRs", minutesAgo: PARITY_RUN_AGO - 2, html: parityPage, progress: { done: 3, total: 7 } },
  { summary: "7 PRs checked, 2 ported", minutesAgo: Math.max(PARITY_RUN_AGO - 9, 0), html: parityPage, progress: { done: 7, total: 7 } },
];

const TITLES: Record<string, string> = {
  [PARITY_SESSION]: "Parity report",
  [DEMO_CHATS.evalRunner]: "Port the eval runner to Rust",
  [STREAM_FIX_SESSION]: "Fix dropped final delta in stream handler",
};

/** The demo versions of a session's artifact, oldest first; `retrying` adds the Rust retry. */
function demoVersions(sessionId: string, retrying: boolean): DemoVersion[] | null {
  if (sessionId === DEMO_CHATS.evalRunner) return retrying ? [...RUST, RUST_RETRYING] : RUST;
  if (sessionId === STREAM_FIX_SESSION) return STREAM;
  if (sessionId === PARITY_SESSION) return PARITY;
  return null;
}

/** The mock's GET /api/sessions/{id}/artifact. `retrying`: a run was launched on the session here. */
export function demoArtifact(sessionId: string, version: number | undefined, retrying: boolean): TaskArtifact | null {
  const all = demoVersions(sessionId, retrying);
  if (!all) return null;
  const title = TITLES[sessionId] ?? "";
  const meta = (v: DemoVersion, i: number) => ({
    version: i + 1,
    title,
    summary: v.summary,
    created_at: minutesAgo(v.minutesAgo),
    bytes: 0,
    ...(v.step ? { step: v.step } : {}),
    ...(v.progress ? { progress: v.progress } : {}),
  });
  const index = version === undefined ? all.length - 1 : version - 1;
  const picked = all[index];
  if (!picked) return null;
  const html = picked.html();
  const latest: ArtifactPage = { ...meta(picked, index), bytes: html.length, html, actions: picked.actions ?? [] };
  return { versions: all.map(meta).reverse(), latest };
}
