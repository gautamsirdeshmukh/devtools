import { describe, expect, it } from "vitest";
import type { Schedule, ScheduleRun } from "../../api/types";
import { clock12, jobSentence, lastOutcome, orderJobs, runCounts, runDot, runLine, runMoment, runStrip, scheduleWords } from "./runs";

const job = (over: Partial<Schedule> = {}): Schedule => ({
  id: "j",
  name: "Job",
  kind: "recurring",
  expression: "cron(0 14 * * ? *)",
  timezone: "UTC",
  prompt: "Run the parity-sync skill over every PR merged to strands-agents/harness-sdk yesterday (UTC).",
  skill: "parity-sync",
  session_mode: "daily",
  notify: null,
  status: "active",
  enabled: true,
  starts_at: null,
  expires_at: null,
  version: 1,
  created_by: { actor: "system:seed", surface: "system" },
  updated_by: { actor: "system:seed", surface: "system" },
  created_at: "2030-01-01T00:00:00Z",
  updated_at: "2030-01-01T00:00:00Z",
  last_run: null,
  sync_state: "synced",
  sync_error: null,
  next_runs: [],
  ...over,
});
const run = (status: string, started_at = "2030-01-10T14:00:00Z", over: Partial<ScheduleRun> = {}): ScheduleRun => ({
  task_id: `t-${status}-${started_at}`,
  session_id: "s",
  status,
  started_at,
  ...over,
});
const text = (parts: { text: string }[]) => parts.map((p) => p.text).join("");

describe("run strip", () => {
  it("maps ledger statuses to dots and never reads the launch outcome", () => {
    expect(["completed", "failed", "error", "running", "cancelled", "rejected"].map(runDot)).toEqual([
      "done",
      "failed",
      "failed",
      "running",
      "skipped",
      "skipped",
    ]);
  });

  it("lists the newest runs oldest first, padded on the left", () => {
    expect(runStrip([run("failed"), run("completed")], 4)).toEqual(["none", "none", "done", "failed"]);
    expect(runStrip(Array.from({ length: 20 }, () => run("completed")), 14)).toHaveLength(14);
  });

  it("counts what the strip shows", () => {
    expect(runCounts([run("completed"), run("failed"), run("completed"), run("rejected")])).toBe("2 done · 1 failed · 1 skipped");
    expect(runCounts([])).toBe("No runs yet");
  });
});

describe("last outcome", () => {
  const launch = (status: string, time = "2030-01-10T14:00:00Z") => ({ time, status, session_id: "s", trigger: "schedule" });

  it("takes a dispatched launch's outcome from its ledger run", () => {
    const j = job({ last_run: launch("dispatched") });
    expect(lastOutcome(j, [run("failed", "2030-01-10T14:00:05Z")]).status).toBe("failed");
    expect(lastOutcome(j, [run("completed", "2030-01-10T14:00:05Z")]).status).toBe("done");
  });

  it("says only that it started when the ledger has no run for the launch yet", () => {
    const j = job({ last_run: launch("dispatched", "2030-01-11T14:00:00Z") });
    const out = lastOutcome(j, [run("completed", "2030-01-10T14:00:00Z")]);
    expect(out.status).toBe("none");
    expect(out.label).toMatch(/^Started /);
  });

  it("reports a launch that didn't start or was skipped", () => {
    expect(lastOutcome(job({ last_run: launch("error", "2030-01-11T14:00:00Z") }), []).status).toBe("failed");
    expect(lastOutcome(job({ last_run: launch("busy", "2030-01-11T14:00:00Z") }), []).label).toMatch(/^Skipped /);
    expect(lastOutcome(job(), []).label).toBe("Not run yet");
  });
});

describe("list order", () => {
  it("puts failing and unsynced jobs first, paused ones last, by name within", () => {
    const failed = job({ id: "f", name: "zeta", last_run: { time: "2030-01-10T14:00:00Z", status: "dispatched", session_id: "s", trigger: "schedule" } });
    const unsynced = job({ id: "u", name: "Omega", status: "paused", sync_state: "unsynced" });
    const ok = job({ id: "o", name: "alpha" });
    const paused = job({ id: "p", name: "Beta", status: "paused" });
    const runs: Record<string, ScheduleRun[]> = { f: [run("failed", "2030-01-10T14:00:01Z")] };
    expect(orderJobs([ok, paused, failed, unsynced], (id) => runs[id] ?? []).map((j) => j.id)).toEqual(["u", "f", "o", "p"]);
  });
});

describe("schedule words and sentence", () => {
  it("says the schedule the way people do", () => {
    expect(clock12("14:00")).toBe("2 PM");
    expect(clock12("00:30")).toBe("12:30 AM");
    expect(scheduleWords(job())).toBe("Every day at 2 PM UTC");
    expect(scheduleWords(job({ expression: "cron(0 9 ? * MON *)", timezone: "America/New_York" }))).toBe("Every Monday at 9 AM New York time");
    expect(scheduleWords(job({ expression: "rate(6 hours)" }))).toBe("Every 6 hours");
    expect(scheduleWords(job({ expression: "cron(30 8 ? * MON-FRI *)" }))).toBe("Every weekday at 8:30 AM UTC");
    expect(scheduleWords(job({ expression: "at(2030-12-24T09:00:00)", kind: "once" }))).toBe("Once, Tuesday, Dec 24 at 9 AM UTC");
  });

  it("names the skill and repository for a skill job", () => {
    const parts = jobSentence(job());
    expect(text(parts)).toBe("Every day at 2 PM UTC, Strandly runs parity-sync in harness-sdk.");
    expect(parts.filter((p) => p.strong).map((p) => p.text)).toEqual(["2 PM UTC", "parity-sync", "harness-sdk"]);
  });

  it("turns an imperative prompt into what Strandly does, and quotes anything else", () => {
    const triage = job({ skill: null, expression: "rate(6 hours)", prompt: "Look for new issues without a first response and draft one. Then stop." });
    expect(text(jobSentence(triage))).toBe("Every 6 hours, Strandly will look for new issues without a first response and draft one.");
    const odd = job({ skill: null, prompt: "Every PR needs a label" });
    expect(text(jobSentence(odd))).toBe("Every day at 2 PM UTC, Strandly works on: “Every PR needs a label.”");
  });

  it("ends with where the results go, and leaves the schedule out until it is valid", () => {
    const github = { kind: "github" as const, url: "https://github.com/example-org/harness-sdk/issues/2961" };
    expect(text(jobSentence(job({ notify: github })))).toBe("Every day at 2 PM UTC, Strandly runs parity-sync in harness-sdk and comments on harness-sdk #2961.");
    const triage = job({ skill: null, prompt: "Triage new issues in harness-sdk: label each one.", notify: github });
    expect(text(jobSentence(triage, { when: false }))).toBe("Strandly will triage new issues in harness-sdk and comment on harness-sdk #2961.");
    const home = job({ notify: { kind: "slack", channel: "C0HOME", thread_ts: "1.2" } });
    expect(text(jobSentence(home))).toBe("Every day at 2 PM UTC, Strandly runs parity-sync in harness-sdk and posts in its home-channel thread.");
    expect(text(jobSentence(job({ notify: { kind: "slack", channel: "D0ALICE" } })))).toBe("Every day at 2 PM UTC, Strandly runs parity-sync in harness-sdk.");
    const dm = { kind: "slack_dm" as const, people: ["p1", "p2"] };
    const team = [
      { person_id: "p1", name: "Sam Rivera", you: true },
      { person_id: "p2", name: "Priya Nair", you: false },
    ];
    expect(text(jobSentence(job({ notify: dm }), { recipients: team }))).toBe("Every day at 2 PM UTC, Strandly runs parity-sync in harness-sdk and DMs Sam and Priya.");
    expect(text(jobSentence(job({ notify: dm })))).toBe("Every day at 2 PM UTC, Strandly runs parity-sync in harness-sdk and DMs 2 people.");
  });
});

describe("timeline lines", () => {
  it("says when and how a run went", () => {
    const now = Date.parse("2030-01-11T06:00:00Z");
    expect(runMoment("2030-01-10T14:00:00Z", "UTC", now)).toBe("Yesterday · 2 PM");
    expect(runMoment("2030-01-11T14:00:00Z", "UTC", now)).toBe("Today · 2 PM");
    expect(runLine(run("completed", undefined, { duration_ms: 240_000 }))).toBe("Done in 4m");
    expect(runLine(run("failed", undefined, { error: "GitHub API returned 502." }))).toBe("Failed · GitHub API returned 502");
  });
});
