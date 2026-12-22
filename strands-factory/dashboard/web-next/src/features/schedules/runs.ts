/**
 * What the schedule cards and the job page say about runs, kept pure: a job's last runs as a strip
 * of dots, the counts beside it, the last outcome, the list order, the schedule in plain words and
 * the one sentence that says what a job does. A run's outcome is always its ledger row's status;
 * `last_run.status` only says whether the launch happened.
 */
import type { NotifyTarget, Schedule, ScheduleRecipient, ScheduleRun } from "../../api/types";
import { relTimeAgo } from "../../lib/format";
import { durationText, isSlackDm, listWords, personNames, presetFor, zoneLabel, type Tone, type Weekday } from "./schedule";

/** How many past runs a card's strip shows. */
export const STRIP_RUNS = 14;

/** One dot of the strip. `none` is a slot with no run (the job is newer or never ran). */
export type RunDot = "done" | "failed" | "running" | "skipped" | "none";

/** A ledger status as a dot: completed is done, failed and error fail, the rest did not finish. */
export function runDot(status: string): RunDot {
  if (status === "completed") return "done";
  if (status === "failed" || status === "error") return "failed";
  if (status === "running") return "running";
  return "skipped";
}

/** A ledger status in one word, for a dot's label and the timeline. */
export function runWord(status: string): string {
  switch (status) {
    case "completed":
      return "Done";
    case "failed":
    case "error":
      return "Failed";
    case "running":
      return "Running";
    case "cancelled":
      return "Stopped";
    case "rejected":
      return "Skipped";
    default:
      return status ? status.charAt(0).toUpperCase() + status.slice(1) : "Unknown";
  }
}

/**
 * The strip for runs listed newest first: the newest `size` runs oldest to newest, padded on the
 * left with `none` so every card's strip has the same length.
 */
export function runStrip(runs: Pick<ScheduleRun, "status">[], size: number = STRIP_RUNS): RunDot[] {
  const dots = runs.slice(0, size).map((r) => runDot(r.status)).reverse();
  return [...Array<RunDot>(Math.max(0, size - dots.length)).fill("none"), ...dots];
}

/** "11 done · 1 failed · 2 skipped" for the runs a strip shows; "No runs yet" when there are none. */
export function runCounts(runs: Pick<ScheduleRun, "status">[], size: number = STRIP_RUNS): string {
  const counts = new Map<string, number>();
  for (const r of runs.slice(0, size)) {
    const word = runWord(r.status).toLowerCase();
    counts.set(word, (counts.get(word) ?? 0) + 1);
  }
  if (!counts.size) return "No runs yet";
  const order = ["done", "failed", "running", "stopped", "skipped"];
  return [...counts.entries()]
    .sort(([a], [b]) => (order.indexOf(a) + 1 || 99) - (order.indexOf(b) + 1 || 99))
    .map(([word, n]) => `${n} ${word}`)
    .join(" · ");
}

/** The newest run counts as the launch's run when it began no earlier than this before the launch. */
const LAUNCH_SKEW_MS = 2 * 60_000;

/**
 * How the job's last run went, for a card's corner. A launch that didn't start (or wasn't
 * confirmed) speaks for itself; otherwise the newest ledger run says how it went. A launch with
 * no ledger run yet only says it started.
 */
export function lastOutcome(job: Schedule, runs: ScheduleRun[] | null | undefined): Tone {
  const launch = job.last_run;
  const newest = runs?.[0];
  const launchedAfter = launch && (!newest || Date.parse(newest.started_at) < Date.parse(launch.time) - LAUNCH_SKEW_MS);
  if (launch && launchedAfter) {
    const ago = relTimeAgo(launch.time);
    if (launch.status === "error") return { status: "failed", label: `Didn't start ${ago}` };
    if (launch.status === "busy") return { status: "none", label: `Skipped ${ago}`, detail: "Its conversation was busy" };
    if (launch.status === "maybe-dispatched") return { status: "needs", label: `Start unconfirmed ${ago}` };
    if (runs) return { status: "none", label: `Started ${ago}` };
  }
  if (!newest) return launch ? { status: "none", label: `Started ${relTimeAgo(launch.time)}` } : { status: "none", label: "Not run yet" };
  const ago = relTimeAgo(newest.started_at);
  switch (runDot(newest.status)) {
    case "done":
      return { status: "done", label: `Done ${ago}` };
    case "failed":
      return { status: "failed", label: `Failed ${ago}`, detail: newest.error };
    case "running":
      return { status: "running", label: `Running, started ${ago}` };
    default:
      return { status: "none", label: `${runWord(newest.status)} ${ago}` };
  }
}

/** Whether a card needs attention: the scheduler is out of sync, or the last run failed or didn't start. */
export function needsAttention(job: Schedule, runs: ScheduleRun[] | null | undefined): boolean {
  return job.sync_state === "unsynced" || lastOutcome(job, runs).status === "failed";
}

/** The list order: jobs that need attention, then running ones, then the rest; by name within each. */
export function orderJobs(jobs: Schedule[], runsFor: (id: string) => ScheduleRun[] | null | undefined): Schedule[] {
  const rank = (j: Schedule) => (needsAttention(j, runsFor(j.id)) ? 0 : j.status === "active" ? 1 : 2);
  return [...jobs].sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
}

const WEEKDAY_NAMES: Record<Weekday, string> = {
  MON: "Monday",
  TUE: "Tuesday",
  WED: "Wednesday",
  THU: "Thursday",
  FRI: "Friday",
  SAT: "Saturday",
  SUN: "Sunday",
};

/** "14:00" → "2 PM", "09:30" → "9:30 AM". */
export function clock12(hhmm: string): string {
  const [h, m] = hhmm.split(":").map(Number);
  if (!Number.isFinite(h) || !Number.isFinite(m)) return hhmm;
  const hour = h % 12 === 0 ? 12 : h % 12;
  return `${hour}${m ? `:${String(m).padStart(2, "0")}` : ""} ${h < 12 ? "AM" : "PM"}`;
}

/** The zone as people say it: "UTC", "New York time". */
export function zoneWords(tz: string): string {
  const label = zoneLabel(tz);
  return label === "UTC" || label.startsWith("Etc/") ? label : `${label} time`;
}

/**
 * When a job runs, split so the time can be emphasized: `lead` then `at`. "Every day at" + "2 PM
 * UTC", "Every 6 hours" alone, "Once, Thursday, Dec 24 at" + "9 AM New York time". A cron the
 * presets don't cover is shown as written.
 */
export function whenParts(job: Pick<Schedule, "expression" | "timezone">): { lead: string; at?: string } {
  const p = presetFor(job.expression);
  const zone = zoneWords(job.timezone);
  if (p.kind === "once" && p.onceDate && p.onceTime) {
    const day = new Date(`${p.onceDate}T12:00:00Z`).toLocaleDateString("en-US", { weekday: "long", month: "short", day: "numeric", timeZone: "UTC" });
    return { lead: `Once, ${day} at`, at: `${clock12(p.onceTime)} ${zone}` };
  }
  if (p.preset === "daily" && p.time) return { lead: "Every day at", at: `${clock12(p.time)} ${zone}` };
  if (p.preset === "weekdays" && p.time) return { lead: "Every weekday at", at: `${clock12(p.time)} ${zone}` };
  if (p.preset === "weekly" && p.weekday && p.time) return { lead: `Every ${WEEKDAY_NAMES[p.weekday]} at`, at: `${clock12(p.time)} ${zone}` };
  if (p.preset === "hours") return { lead: Number(p.everyHours) === 1 ? "Every hour" : `Every ${p.everyHours} hours` };
  const rate = /^rate\((\d+)\s+(minute|minutes|hour|hours|day|days)\)$/.exec(job.expression.trim());
  if (rate) {
    const unit = rate[2].replace(/s$/, "");
    return { lead: Number(rate[1]) === 1 ? `Every ${unit}` : `Every ${rate[1]} ${unit}s` };
  }
  return { lead: `On ${job.expression.trim()},`, at: zone };
}

/** {@link whenParts} as one line: "Every Monday at 9 AM UTC". */
export function scheduleWords(job: Pick<Schedule, "expression" | "timezone">): string {
  const { lead, at } = whenParts(job);
  return at ? `${lead} ${at}` : lead;
}

/** A piece of the job sentence; `strong` pieces are the facts worth scanning for. */
export interface SentencePart {
  text: string;
  strong?: boolean;
}

const REPO_RE = /\b[\w.-]+\/([\w.-]+[\w])\b/;
const SENTENCE_MAX = 140;

/** Imperative openings the sentence can follow with "Strandly will"; others are quoted. */
const VERBS = new Set([
  "audit", "check", "close", "collect", "compare", "compile", "draft", "find", "fix", "generate", "label", "list",
  "look", "monitor", "open", "post", "prepare", "remind", "report", "review", "run", "scan", "send", "summarize",
  "sweep", "sync", "triage", "update", "watch", "write",
]);

/** The prompt's first clause (up to a sentence stop, colon or semicolon), clipped, without its stop. */
function firstClause(prompt: string): string {
  const one = prompt.trim().split(/(?<=[.!?:;])\s|\n/)[0].replace(/[.!?:;]+$/, "").trim();
  return one.length > SENTENCE_MAX ? `${one.slice(0, SENTENCE_MAX - 1).trimEnd()}…` : one;
}

/** `https://github.com/o/harness-sdk/issues/12` → `harness-sdk #12`; null when it is not one. */
function threadRef(url: string): string | null {
  const m = /^https:\/\/github\.com\/[\w.-]+\/([\w.-]+)\/(?:issues|pull|discussions)\/(\d+)$/.exec(url.trim());
  return m ? `${m[1]} #${m[2]}` : null;
}

/**
 * Where the results go, as the sentence's last clause ("comment on **harness-sdk #12**", "DMs
 * **Sam and Priya**"), or nothing when they stay in the run's chat. A stored Slack DM channel is
 * never honored, so it says nothing.
 */
function destinationParts(notify: NotifyTarget | null | undefined, verb: "base" | "s", recipients: ScheduleRecipient[]): SentencePart[] {
  const s = verb === "s" ? "s" : "";
  if (notify?.kind === "github") return [{ text: ` and comment${s} on ` }, { text: threadRef(notify.url ?? "") ?? "a GitHub thread", strong: true }];
  if (notify?.kind === "slack_dm") return [{ text: ` and DM${s} ` }, { text: listWords(personNames(notify.people ?? [], recipients)), strong: true }];
  if (notify?.kind === "slack" && !isSlackDm(notify))
    return [{ text: ` and post${s} in ` }, { text: notify.thread_ts ? "its home-channel thread" : "the home channel", strong: true }];
  return [];
}

/**
 * What the job does in one sentence, from its schedule, skill, prompt and destination, and nothing
 * else: "Every day at **2 PM UTC**, Strandly runs **parity-sync** in **harness-sdk**." A job
 * without a skill says its prompt's first clause ("Strandly will look for …"), or quotes it when
 * it does not open with a known verb. `when: false` leaves the schedule out (it is not valid yet);
 * `recipients` names the people a DM job notifies.
 */
export function jobSentence(
  job: Pick<Schedule, "expression" | "timezone" | "prompt" | "skill"> & { notify?: NotifyTarget | null },
  { when = true, recipients = [] }: { when?: boolean; recipients?: ScheduleRecipient[] } = {},
): SentencePart[] {
  const parts: SentencePart[] = [];
  if (when) {
    const { lead, at } = whenParts(job);
    parts.push(...(at ? [{ text: `${lead} ` }, { text: at, strong: true }] : [{ text: lead }]), { text: ", Strandly " });
  } else {
    parts.push({ text: "Strandly " });
  }
  const repo = REPO_RE.exec(job.prompt)?.[1];
  if (job.skill) {
    parts.push({ text: "runs " }, { text: job.skill, strong: true });
    if (repo) parts.push({ text: " in " }, { text: repo, strong: true });
    parts.push(...destinationParts(job.notify, "s", recipients), { text: "." });
    return parts;
  }
  const first = firstClause(job.prompt);
  const [word, ...rest] = first.split(" ");
  const dest = destinationParts(job.notify, VERBS.has(word?.toLowerCase() ?? "") ? "base" : "s", recipients);
  if (!first) parts.push({ text: "runs your prompt" }, ...dest, { text: "." });
  else if (VERBS.has(word.toLowerCase())) parts.push({ text: `will ${[word.toLowerCase(), ...rest].join(" ")}` }, ...dest, { text: "." });
  else if (dest.length) parts.push({ text: `works on “${first}”` }, ...dest, { text: "." });
  else parts.push({ text: `works on: “${first}.”` });
  return parts;
}

/** "Today", "Yesterday", "Tomorrow", else "Mon, Dec 28", in `tz`. */
export function dayWord(iso: string, tz: string, now: number = Date.now()): string {
  const key = (t: number) => safeFormat(t, tz, { year: "numeric", month: "2-digit", day: "2-digit" });
  const t = Date.parse(iso);
  if (!Number.isFinite(t)) return iso;
  const day = key(t);
  if (day === key(now)) return "Today";
  if (day === key(now - 86_400_000)) return "Yesterday";
  if (day === key(now + 86_400_000)) return "Tomorrow";
  return safeFormat(t, tz, { weekday: "short", month: "short", day: "numeric" });
}

/** A run time for the cards and the timeline: "Today · 2 PM", "Mon, Dec 28 · 9:30 AM". */
export function runMoment(iso: string, tz: string, now: number = Date.now()): string {
  const t = Date.parse(iso);
  if (!Number.isFinite(t)) return iso;
  const hhmm = safeFormat(t, tz, { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
  return `${dayWord(iso, tz, now)} · ${clock12(hhmm)}`;
}

/** The second line of a past run in the timeline: "Done in 4m", "Failed · GitHub API returned 502". */
export function runLine(run: Pick<ScheduleRun, "status" | "duration_ms" | "error">): string {
  const word = runWord(run.status);
  const took = durationText(run.duration_ms);
  if (runDot(run.status) === "failed") return run.error ? `${word} · ${run.error.replace(/\.$/, "")}` : word;
  if (run.status === "completed" && took) return `${word} in ${took}`;
  return word;
}

function safeFormat(t: number, tz: string, opts: Intl.DateTimeFormatOptions): string {
  try {
    return new Date(t).toLocaleString("en-US", { ...opts, timeZone: tz });
  } catch {
    return new Date(t).toLocaleString("en-US", { ...opts, timeZone: "UTC" });
  }
}
