import { describe, expect, it } from "vitest";
import type { Schedule, ScheduleRevision, SessionSummary } from "../../api/types";
import { ApiError } from "../../api/errors";
import {
  actorLabel,
  actsAsLabel,
  actsAsValue,
  isCheck,
  apiErrorMessage,
  canToggle,
  changedText,
  changesFromForm,
  creatorName,
  creatorText,
  dayAndTime,
  defaultForm,
  describeCadence,
  describeSchedule,
  durationText,
  endDateFromExpiry,
  expiresFor,
  expressionFor,
  formatInZone,
  formErrors,
  formFromJob,
  githubRef,
  isConflict,
  jobTone,
  lastRunOutcome,
  launchTone,
  newestJob,
  nextRunText,
  notifyText,
  presetFor,
  previewFromForm,
  relFuture,
  relFutureWords,
  revisionChanges,
  revisionLabel,
  revisionSource,
  runStatusLabel,
  runTone,
  runTrigger,
  runWhen,
  scheduleWhen,
  specFromForm,
  syncHint,
  zoneLabel,
  type ScheduleForm,
} from "./schedule";

const NOW = new Date("2030-01-01T12:00:00Z");
const form = (over: Partial<ScheduleForm> = {}): ScheduleForm => ({
  ...defaultForm(NOW, "UTC"),
  name: "Digest",
  prompt: "summarize",
  ...over,
});

const job = (over: Partial<Schedule> = {}): Schedule => ({
  id: "digest-abc123",
  name: "Digest",
  kind: "recurring",
  expression: "cron(0 9 * * ? *)",
  timezone: "Europe/Istanbul",
  prompt: "summarize",
  skill: null,
  session_mode: "daily",
  notify: null,
  status: "active",
  enabled: true,
  starts_at: null,
  expires_at: null,
  version: 3,
  created_by: { actor: "portal:alice@example.com", surface: "dashboard" },
  updated_by: { actor: "portal:alice@example.com", surface: "dashboard" },
  created_at: "2029-12-01T00:00:00Z",
  updated_at: "2029-12-02T00:00:00Z",
  last_run: null,
  sync_state: "synced",
  sync_error: null,
  next_runs: [],
  ...over,
});

describe("expressions from the form", () => {
  it("builds once / daily / weekly / every-N-hours / custom", () => {
    expect(expressionFor(form({ kind: "once", onceDate: "2030-01-02", onceTime: "15:30" }))).toBe("at(2030-01-02T15:30:00)");
    expect(expressionFor(form({ preset: "daily", time: "09:05" }))).toBe("cron(5 9 * * ? *)");
    expect(expressionFor(form({ preset: "weekly", time: "17:00", weekday: "FRI" }))).toBe("cron(0 17 ? * FRI *)");
    expect(expressionFor(form({ preset: "hours", everyHours: "1" }))).toBe("rate(1 hour)");
    expect(expressionFor(form({ preset: "hours", everyHours: "6" }))).toBe("rate(6 hours)");
    expect(expressionFor(form({ preset: "custom", custom: "  rate(30 minutes) " }))).toBe("rate(30 minutes)");
  });

  it("is empty while a needed part is missing", () => {
    expect(expressionFor(form({ kind: "once", onceDate: "" }))).toBe("");
    expect(expressionFor(form({ preset: "daily", time: "25:00" }))).toBe("");
    expect(expressionFor(form({ preset: "hours", everyHours: "1.5" }))).toBe("");
  });

  it("defaults to tomorrow 09:00 and daily at 09:00 in the given zone", () => {
    const f = defaultForm(NOW, "Pacific/Auckland");
    expect(f).toMatchObject({ kind: "recurring", preset: "daily", time: "09:00", onceTime: "09:00", timezone: "Pacific/Auckland" });
    expect(f.onceDate).toBe("2030-01-03"); // tomorrow in Auckland (UTC+13)
  });
});

describe("presets from an expression (editing)", () => {
  it("round-trips every preset", () => {
    for (const f of [
      form({ kind: "once", onceDate: "2030-02-03", onceTime: "08:15" }),
      form({ preset: "daily", time: "14:00" }),
      form({ preset: "weekly", weekday: "MON", time: "15:00" }),
      form({ preset: "hours", everyHours: "12" }),
    ]) {
      const expr = expressionFor(f);
      expect(expressionFor({ ...form(), ...presetFor(expr) })).toBe(expr);
    }
  });

  it("reads numeric cron days and leaves anything else to the raw box", () => {
    expect(presetFor("cron(0 15 ? * 2 *)")).toMatchObject({ preset: "weekly", weekday: "MON", time: "15:00" });
    expect(presetFor("cron(0 9 ? * MON-FRI *)")).toEqual({ kind: "recurring", preset: "custom", custom: "cron(0 9 ? * MON-FRI *)" });
    expect(presetFor("rate(1 day)")).toMatchObject({ preset: "custom" });
    expect(presetFor("cron(0/30 * * * ? *)")).toMatchObject({ preset: "custom" });
  });

  it("fills the form from a job", () => {
    const f = formFromJob(
      job({ expression: "cron(0 15 ? * MON *)", skill: "parity-sync", notify: { kind: "slack", channel: "C1234", thread_ts: "1.2" } }),
      NOW,
    );
    expect(f).toMatchObject({
      preset: "weekly",
      weekday: "MON",
      time: "15:00",
      skill: "parity-sync",
      timezone: "Europe/Istanbul",
      notifyKind: "slack",
      notifyChannel: "C1234",
      notifyThread: "1.2",
    });
  });
});

describe("request bodies", () => {
  it("create sends the spec with nulls for no skill / notify", () => {
    expect(specFromForm(form({ name: "  Digest  ", timezone: "" }))).toEqual({
      name: "Digest",
      expression: "cron(0 9 * * ? *)",
      prompt: "summarize",
      timezone: "UTC",
      skill: null,
      session_mode: "daily",
      notify: null,
      enabled: true,
    });
    expect(specFromForm(form({ notifyKind: "github", notifyUrl: " https://github.com/o/r/issues/1 " })).notify).toEqual({
      kind: "github",
      url: "https://github.com/o/r/issues/1",
    });
  });

  it("edit sends only what changed", () => {
    const j = job();
    expect(changesFromForm(j, formFromJob(j, NOW))).toEqual({});
    const edited = { ...formFromJob(j, NOW), prompt: "new", time: "10:00", notifyKind: "github" as const,
      notifyUrl: "https://github.com/o/r/issues/2" };
    expect(changesFromForm(j, edited)).toEqual({
      prompt: "new",
      expression: "cron(0 10 * * ? *)",
      notify: { kind: "github", url: "https://github.com/o/r/issues/2" },
    });
    // A kept home-channel target is no change; clearing it is.
    const home = job({ notify: { kind: "slack", channel: "C0HOME", thread_ts: "1.2" } });
    expect(changesFromForm(home, formFromJob(home, NOW))).toEqual({});
    expect(changesFromForm(home, { ...formFromJob(home, NOW), notifyKind: "" })).toEqual({ notify: null });
    // A stored DM target is never offered: the form shows the default, and saving clears it.
    const dm = job({ notify: { kind: "slack", channel: "D0ALICE", thread_ts: "1.2" } });
    expect(formFromJob(dm, NOW).notifyKind).toBe("");
    expect(changesFromForm(dm, formFromJob(dm, NOW))).toEqual({ notify: null });
    const cleared = changesFromForm(job({ skill: "parity-sync" }), { ...formFromJob(j, NOW), skill: "" });
    expect(cleared).toEqual({ skill: null });
  });
});

describe("form validation", () => {
  const limits = { min_interval_minutes: 60, max_prompt_chars: 10 };
  it("flags missing and malformed fields", () => {
    expect(formErrors(form(), limits)).toEqual({});
    expect(Object.keys(formErrors(form({ name: " ", prompt: "" })))).toEqual(["name", "prompt"]);
    expect(formErrors(form({ prompt: "x".repeat(11) }), limits).prompt).toMatch(/At most 10/);
    expect(formErrors(form({ preset: "custom", custom: "every day" })).custom).toBeTruthy();
    expect(formErrors(form({ preset: "hours", everyHours: "0" })).everyHours).toBeTruthy();
    expect(formErrors(form({ kind: "once", onceDate: "" })).onceDate).toBeTruthy();
    expect(formErrors(form({ notifyKind: "github", notifyUrl: "https://github.com/o/r" })).notifyUrl).toBeTruthy();
    expect(formErrors(form({ notifyKind: "github", notifyUrl: "https://github.com/o/r/pull/3" }))).toEqual({});
  });
});

describe("display", () => {
  it("describes schedules in words", () => {
    expect(describeSchedule("cron(0 14 * * ? *)", "UTC")).toBe("Daily at 14:00 (UTC)");
    expect(describeSchedule("cron(30 9 ? * MON *)", "Europe/Berlin")).toBe("Weekly on Monday at 09:30 (Europe/Berlin)");
    expect(describeSchedule("rate(1 hour)", "UTC")).toBe("Every hour");
    expect(describeSchedule("rate(6 hours)", "UTC")).toBe("Every 6 hours");
    expect(describeSchedule("rate(1 day)", "UTC")).toBe("Every day");
    expect(describeSchedule("rate(30 minutes)", "UTC")).toBe("Every 30 minutes");
    expect(describeSchedule("at(2030-01-02T09:00:00)", "America/New_York")).toBe("Once on Jan 2, 2030 at 09:00 (America/New_York)");
    expect(describeSchedule("cron(0 9 ? * MON-FRI *)", "UTC")).toBe("cron(0 9 ? * MON-FRI *) (UTC)");
  });

  it("formats times in the job's zone and relative to now", () => {
    expect(formatInZone("2030-01-07T14:00:00Z", "America/New_York")).toBe("Mon, Jan 7, 09:00");
    expect(formatInZone("2030-01-07T14:00:00Z", "Not/AZone")).toBe("Mon, Jan 7, 14:00");
    expect(formatInZone("garbage", "UTC")).toBe("garbage");
    const now = NOW.getTime();
    expect(relFuture("2030-01-01T12:00:20Z", now)).toBe("now");
    expect(relFuture("2030-01-01T12:45:00Z", now)).toBe("in 45m");
    expect(relFuture("2030-01-02T12:00:00Z", now)).toBe("in 24h");
    expect(relFuture("2030-01-05T12:00:00Z", now)).toBe("in 4d");
    expect(relFuture(null, now)).toBe("");
  });

  it("labels actors, statuses, triggers and sync state", () => {
    expect(actorLabel("portal:alice@example.com")).toBe("alice@example.com");
    expect(actorLabel("system:seed")).toBe("seed (system)");
    expect(actorLabel("slack:U1")).toBe("U1 (slack)");
    expect(runStatusLabel("maybe-dispatched")).toBe("acceptance unknown");
    expect(runStatusLabel("busy")).toBe("skipped (busy)");
    expect(runTrigger("scheduled:j")).toBe("schedule");
    expect(runTrigger("scheduled:j:manual")).toBe("manual");
    expect(runTrigger("portal:chat")).toBe("portal:chat");
    expect(syncHint({ sync_state: "synced", sync_error: null })).toBeNull();
    expect(syncHint({ sync_state: "unsynced", sync_error: "ThrottlingException" })).toEqual({
      status: "failed",
      label: "Not synced",
      detail: "ThrottlingException",
    });
    expect(syncHint({ sync_state: "pending", sync_error: null })).toMatchObject({ status: "running", label: "Syncing" });
    expect(canToggle(job({ status: "paused" }))).toBe(true);
    expect(canToggle(job({ status: "completed" }))).toBe(false);
  });

  it("lists what each revision changed", () => {
    const rev = (n: number, action: string, snapshot: Record<string, unknown>): ScheduleRevision => ({
      rev: n,
      action,
      actor: { actor: "portal:a", surface: "dashboard" },
      at: "2030-01-01T00:00:00Z",
      snapshot,
    });
    const base = { name: "n", expression: "rate(1 day)", prompt: "p", status: "active" };
    const changes = revisionChanges([
      rev(3, "pause", { ...base, prompt: "q", status: "paused" }),
      rev(2, "update", { ...base, prompt: "q" }),
      rev(1, "create", base),
    ]);
    expect(changes.get(3)).toEqual(["status"]);
    expect(changes.get(2)).toEqual(["prompt"]);
    expect(changes.get(1)).toEqual([]);
  });

  it("labels a revision a job's own scheduled run made", () => {
    const base = { rev: 2, action: "pause", actor: { actor: "slack:U1", surface: "agent" }, at: "2030-01-01T00:00:00Z", snapshot: {} };
    expect(revisionSource(base)).toBe("");
    expect(revisionSource({ ...base, via: { kind: "scheduled-run", job_id: "digest-abc123" } })).toBe(
      "from job digest-abc123's run",
    );
  });

  it("extracts the server's error message", () => {
    expect(apiErrorMessage(new Error('PUT /api/schedules/x → 409: {"error":"changed","code":"conflict"}'))).toBe("changed");
    expect(apiErrorMessage(new Error("GET /api/schedules → 502: Bad Gateway"))).toBe("Bad Gateway");
    expect(apiErrorMessage("plain")).toBe("plain");
  });
});

describe("edit preview payload", () => {
  it("uses id, never jobId, to preserve the existing job's state and rate phase", () => {
    const payload = previewFromForm(form(), "digest-abc123");
    expect(payload.id).toBe("digest-abc123");
    expect(payload).not.toHaveProperty("jobId");
    expect(previewFromForm(form())).not.toHaveProperty("id");
  });

  it("does not alter a completed one-shot's time when only its metadata changes", () => {
    const completed = job({ kind: "once", expression: "at(2000-01-01T09:15:37)", status: "completed", enabled: false });
    const edited = { ...formFromJob(completed), prompt: "new prompt" };
    expect(changesFromForm(completed, edited)).toEqual({ prompt: "new prompt" });
    expect(previewFromForm(edited, completed.id).expression).toBe(completed.expression);
    expect(formErrors(edited)).toEqual({});
  });
});

describe("check jobs", () => {
  const check = {
    code: "None",
    session_id: "slack-T1-D1-1.2",
    fires: 1,
    max_fires: 10,
    errors: 0,
    last_check: null,
    pending: false,
    outcome: null,
  };

  it("say whose identity their runs carry", () => {
    expect(isCheck(job())).toBe(false);
    expect(actsAsLabel(job())).toBe("Acts as the team");
    const armed = job({ acts_as: "requester", check, created_by: { actor: "slack:U1", surface: "agent" } });
    expect(isCheck(armed)).toBe(true);
    expect(actsAsLabel(armed)).toBe(`Acts as ${actorLabel("slack:U1")} in their conversation`);
  });
});

describe("newest job", () => {
  it("prefers what a write returned until a read catches up", () => {
    const read = job({ version: 3, enabled: true });
    const written = job({ version: 4, enabled: false, status: "paused" });
    expect(newestJob(read, written)).toBe(written);
    expect(newestJob(job({ version: 5 }), written)?.version).toBe(5);
    expect(newestJob(read, undefined)).toBe(read);
    expect(newestJob(read, job({ id: "other", version: 9 }))).toBe(read);
    expect(newestJob(null, written)).toBeNull();
  });
});

describe("end date", () => {
  it("ends when the chosen local day ends, and reads back as that day", () => {
    // New York is on daylight time (UTC-4) on Mar 21, 2030.
    const f = form({ endDate: "2030-03-21", timezone: "America/New_York" });
    expect(expiresFor(f)).toBe("2030-03-22T04:00:00Z");
    expect(endDateFromExpiry("2030-03-22T04:00:00Z", "America/New_York")).toBe("2030-03-21");
    expect(expiresFor(form({ endDate: "2030-01-15", timezone: "UTC" }))).toBe("2030-01-16T00:00:00Z");
    expect(endDateFromExpiry(null, "UTC")).toBe("");
  });

  it("applies to recurring jobs only, and an empty one leaves the server default", () => {
    expect(expiresFor(form({ kind: "once", endDate: "2030-03-21" }))).toBeNull();
    expect(specFromForm(form())).not.toHaveProperty("expires_at");
    expect(specFromForm(form({ endDate: "2030-01-15", timezone: "UTC" })).expires_at).toBe("2030-01-16T00:00:00Z");
    expect(formErrors(form({ endDate: "soon" })).endDate).toBeTruthy();
    expect(formErrors(form({ kind: "once", endDate: "soon" })).endDate).toBeUndefined();
  });

  it("is sent on edit only when the day changed, and clearing it asks for the default", () => {
    const j = job({ timezone: "UTC", expires_at: "2030-03-01T09:12:00Z" });
    const f = formFromJob(j, NOW);
    expect(f.endDate).toBe("2030-03-01");
    expect(changesFromForm(j, f)).toEqual({});
    expect(changesFromForm(j, { ...f, timezone: "Asia/Tokyo" })).toEqual({ timezone: "Asia/Tokyo" });
    expect(changesFromForm(j, { ...f, endDate: "2030-02-01" })).toEqual({ expires_at: "2030-02-02T00:00:00Z" });
    expect(changesFromForm(j, { ...f, endDate: "" })).toEqual({ expires_at: null });
    expect(formFromJob(job({ kind: "once", expression: "at(2030-02-03T08:15:00)", expires_at: null }), NOW).endDate).toBe("");
  });
});

describe("wording", () => {
  it("says when a job runs, with its zone when the zone matters", () => {
    expect(describeCadence("cron(0 14 * * ? *)")).toBe("Every day at 14:00");
    expect(describeCadence("cron(30 9 ? * MON *)")).toBe("Mondays at 09:30");
    expect(describeCadence("rate(1 hour)")).toBe("Every hour");
    expect(describeCadence("rate(6 hours)")).toBe("Every 6 hours");
    expect(describeCadence("rate(10 minutes)")).toBe("Every 10 minutes");
    expect(describeCadence("at(2030-01-02T09:00:00)")).toBe("Once on Jan 2, 2030 at 09:00");
    expect(describeCadence("cron(0 9 ? * MON-FRI *)")).toBe("cron(0 9 ? * MON-FRI *)");
    expect(zoneLabel("America/New_York")).toBe("New York");
    expect(zoneLabel("America/Argentina/Buenos_Aires")).toBe("Buenos Aires");
    expect(zoneLabel("UTC")).toBe("UTC");
    expect(zoneLabel("Etc/GMT+5")).toBe("Etc/GMT+5");
    expect(scheduleWhen({ expression: "cron(30 9 ? * MON *)", timezone: "America/New_York" })).toBe("Mondays at 09:30 · New York");
    expect(scheduleWhen({ expression: "rate(6 hours)", timezone: "Europe/Istanbul" })).toBe("Every 6 hours");
  });

  it("says times in words", () => {
    const now = NOW.getTime();
    expect(relFutureWords("2030-01-01T12:00:20Z", now)).toBe("in under a minute");
    expect(relFutureWords("2030-01-01T12:01:00Z", now)).toBe("in 1 minute");
    expect(relFutureWords("2030-01-02T02:00:00Z", now)).toBe("in 14 hours");
    expect(relFutureWords("2030-01-08T12:00:00Z", now)).toBe("in 7 days");
    expect(relFutureWords(undefined, now)).toBe("");
    expect(runWhen("2030-01-01T09:00:00Z", "UTC", now)).toBe("Today, 09:00");
    expect(runWhen("2029-12-31T17:30:00Z", "UTC", now)).toBe("Yesterday, 17:30");
    expect(runWhen("2029-12-14T09:00:00Z", "UTC", now)).toBe("Fri, Dec 14, 09:00");
    expect(dayAndTime("2030-01-07T14:00:00Z", "America/New_York")).toEqual({ day: "Mon, Jan 7", time: "09:00" });
    expect(durationText(45_000)).toBe("45s");
    expect(durationText(240_000)).toBe("4m");
    expect(durationText(3_900_000)).toBe("1h 5m");
    expect(durationText(undefined)).toBe("");
  });

  it("names people, targets and changes", () => {
    expect(actorLabel("portal:11111111-2222-3333-4444-555555555555")).toBe("Portal user 11111111");
    expect(creatorText("system:seed")).toBe("Built in");
    expect(creatorText("portal:alice@example.com")).toBe("by alice@example.com");
    expect(creatorName("system:seed")).toBe("Built in");
    expect(actsAsValue(job())).toBe("The team");
    expect(notifyText(null)).toBe("The team's home channel, when it has one");
    expect(notifyText({ kind: "github", url: "https://github.com/o/r/issues/12" })).toBe("o/r #12");
    expect(notifyText({ kind: "slack", channel: "D0ALICE" })).toMatch(/never post to a Slack DM/);
    expect(githubRef("https://github.com/o/r/pull/3")).toBe("o/r #3");
    expect(githubRef("https://example.com")).toBeNull();
    expect(revisionLabel("pause")).toBe("Paused");
    expect(revisionLabel("reconcile")).toBe("Reconcile");
    expect(changedText([])).toBe("");
    expect(changedText(["expression"])).toBe("changed schedule");
    expect(changedText(["expression", "timezone", "session_mode"])).toBe("changed schedule, timezone and conversation");
  });

  it("states a job's status and next run", () => {
    expect(jobTone(job())).toEqual({ status: "done", label: "Active" });
    expect(jobTone(job({ status: "paused" }))).toEqual({ status: "plain", label: "Paused" });
    expect(jobTone(null)).toEqual({ status: "plain", label: "Deleted" });
    const now = NOW.getTime();
    expect(nextRunText(job({ next_runs: ["2030-01-02T02:00:00Z"] }), now)).toBe("Next in 14 hours");
    expect(nextRunText(job({ status: "paused" }), now)).toBe("Paused");
    expect(nextRunText(job({ status: "expired" }), now)).toBe("Expired");
    expect(nextRunText(job(), now)).toBe("No upcoming run");
  });

  it("recognises a conflict", () => {
    expect(isConflict(new ApiError("PUT /api/schedules/x → 409: {}", 409, "conflict"))).toBe(true);
    expect(isConflict(new ApiError("PUT /api/schedules/x → 400: {}", 400, "invalid"))).toBe(false);
    expect(isConflict('PUT /api/schedules/x → 409: {"error":"changed"}')).toBe(true);
    expect(isConflict(new Error("boom"))).toBe(false);
  });
});

describe("run outcomes", () => {
  const launched = (status: string, minutesAgo = 60) => ({
    time: new Date(Date.now() - minutesAgo * 60_000).toISOString(),
    status,
    session_id: "sched-digest-abc123-20300101",
    trigger: "schedule",
  });
  const session = (over: Partial<SessionSummary> = {}): SessionSummary => ({
    session_id: "sched-digest-abc123-20300101",
    runs: 1,
    tokens_total: 0,
    last_activity: new Date(Date.now() - 59 * 60_000).toISOString(),
    last_status: "completed",
    trigger_source: "scheduled:digest-abc123",
    ...over,
  });

  it("reports the launch when the run never started", () => {
    expect(lastRunOutcome(job())).toBeNull();
    expect(lastRunOutcome(job({ last_run: launched("error") }))).toEqual({ status: "failed", label: "Didn't start 1h ago" });
    expect(lastRunOutcome(job({ last_run: launched("busy") }))).toMatchObject({ status: "none", label: "Skipped 1h ago" });
    expect(lastRunOutcome(job({ last_run: launched("maybe-dispatched") }))).toMatchObject({ status: "needs" });
  });

  it("takes a launched run's outcome from its session", () => {
    const j = job({ last_run: launched("dispatched") });
    expect(lastRunOutcome(j, session())).toEqual({ status: "done", label: "Finished 1h ago" });
    expect(lastRunOutcome(j, session({ last_status: "failed", error: "rate limited" }))).toEqual({
      status: "failed",
      label: "Failed 1h ago",
      detail: "rate limited",
    });
    expect(lastRunOutcome(j, session({ last_status: "running" }))).toMatchObject({ status: "running" });
    expect(lastRunOutcome(j, session({ last_status: "cancelled" }))).toMatchObject({ status: "none", label: "Stopped 1h ago" });
    expect(lastRunOutcome(j, session({ trigger_source: "scheduled:digest-abc123:manual" }))).toMatchObject({ status: "done" });
  });

  it("never claims success it cannot see", () => {
    const j = job({ last_run: launched("dispatched") });
    expect(lastRunOutcome(j)).toEqual({ status: "none", label: "Started 1h ago" });
    // The session's newest run began before this launch: it is an earlier run.
    const earlier = session({ last_activity: new Date(Date.now() - 3 * 3_600_000).toISOString() });
    expect(lastRunOutcome(j, earlier)).toEqual({ status: "none", label: "Started 1h ago" });
    // Someone chatted in the run's session afterwards: its status is that chat's.
    expect(lastRunOutcome(j, session({ trigger_source: "portal:chat" }))).toEqual({ status: "none", label: "Started 1h ago" });
  });

  it("labels past runs and Run now results", () => {
    expect(runTone({ status: "completed", trigger_source: "scheduled:j" })).toEqual({ status: "done", label: "Finished", detail: undefined });
    expect(runTone({ status: "completed", trigger_source: "scheduled:j:manual" }).detail).toBe("Run manually");
    expect(runTone({ status: "failed", error: "boom", trigger_source: "scheduled:j:late" })).toEqual({
      status: "failed",
      label: "Failed",
      detail: "boom",
    });
    expect(runTone({ status: "cancelled" })).toMatchObject({ status: "none", label: "Stopped" });
    expect(launchTone("dispatched")).toEqual({ status: "done", label: "Run started" });
    expect(launchTone("maybe-dispatched").status).toBe("needs");
    expect(launchTone("error").status).toBe("failed");
  });
});
