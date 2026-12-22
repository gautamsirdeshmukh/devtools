/**
 * Schedules page logic, kept pure so it unit-tests without a DOM: the create/edit form model and its
 * mapping to and from EventBridge Scheduler expressions (presets for the common cadences, a raw
 * cron/rate box for the rest), human-readable descriptions, and the status each row shows.
 *
 * Expressions follow the Scheduler dialect the API validates: `at(yyyy-mm-ddThh:mm:ss)` in the
 * job's timezone; `cron(min hour day-of-month month day-of-week year)` with exactly one `?` day
 * field; `rate(N unit)` with a singular unit for 1.
 */
import { ApiError } from "../../api/errors";
import type {
  NotifyTarget,
  Schedule,
  ScheduleChanges,
  ScheduleKind,
  ScheduleLimits,
  ScheduleRecipient,
  ScheduleRevision,
  ScheduleRun,
  ScheduleSpec,
  SessionMode,
  SessionSummary,
} from "../../api/types";
import { relTimeAgo } from "../../lib/format";
import type { Status } from "../../ui";

export const WEEKDAYS = ["MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"] as const;
export type Weekday = (typeof WEEKDAYS)[number];
const WEEKDAY_NAMES: Record<Weekday, string> = {
  MON: "Monday",
  TUE: "Tuesday",
  WED: "Wednesday",
  THU: "Thursday",
  FRI: "Friday",
  SAT: "Saturday",
  SUN: "Sunday",
};
/** Scheduler cron numbers day-of-week 1-7 = SUN-SAT. */
const CRON_DAY_NUMBERS: Record<string, Weekday> = {
  "1": "SUN",
  "2": "MON",
  "3": "TUE",
  "4": "WED",
  "5": "THU",
  "6": "FRI",
  "7": "SAT",
};

export type RecurringPreset = "daily" | "weekdays" | "weekly" | "hours" | "custom";

export const PRESETS: { value: RecurringPreset; label: string }[] = [
  { value: "daily", label: "Daily" },
  { value: "weekdays", label: "Weekdays" },
  { value: "weekly", label: "Weekly" },
  { value: "hours", label: "Every N hours" },
  { value: "custom", label: "Cron / rate" },
];

export const SESSION_MODE_LABELS: Record<SessionMode, string> = {
  daily: "One chat per day",
  single: "One chat forever",
  "per-run": "New chat each run",
};

/**
 * Where results go: "" stays in Strandly. "slack" only keeps the job's current home-channel
 * target: the portal never names a Slack channel.
 */
export type NotifyKind = "" | "slack" | "github" | "slack_dm";

/** The create/edit form's state. Strings throughout so inputs bind directly. */
export interface ScheduleForm {
  name: string;
  prompt: string;
  /** "" = no skill. */
  skill: string;
  kind: ScheduleKind;
  /** once: local date (YYYY-MM-DD) and time (HH:MM) in `timezone`. */
  onceDate: string;
  onceTime: string;
  preset: RecurringPreset;
  /** daily / weekdays / weekly: HH:MM in `timezone`. */
  time: string;
  weekday: Weekday;
  everyHours: string;
  /** custom: a raw `cron(...)` / `rate(...)`. */
  custom: string;
  timezone: string;
  sessionMode: SessionMode;
  notifyKind: NotifyKind;
  notifyChannel: string;
  notifyThread: string;
  notifyUrl: string;
  /** slack_dm: the people-directory ids that get a DM. */
  notifyPeople: string[];
  /** Recurring only: the last local date (YYYY-MM-DD) it runs on; "" = the longest the server allows. */
  endDate: string;
  /** Create only: start paused when false. */
  enabled: boolean;
}

const pad = (n: number) => String(n).padStart(2, "0");
const TIME_RE = /^([01]\d|2[0-3]):([0-5]\d)$/;
const ONCE_TIME_RE = /^([01]\d|2[0-3]):([0-5]\d)(?::([0-5]\d))?$/;
const DATE_RE = /^\d{4}-\d{2}-\d{2}$/;

/** The browser's IANA timezone, else UTC. */
export function browserTimezone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

/** Every IANA timezone the browser knows (UTC first), for the timezone picker. */
export function timezoneOptions(current?: string): string[] {
  const intl = Intl as unknown as { supportedValuesOf?: (key: string) => string[] };
  let zones: string[] = [];
  try {
    zones = intl.supportedValuesOf?.("timeZone") ?? [];
  } catch {
    zones = [];
  }
  const all = new Set(["UTC", ...zones]);
  if (current) all.add(current);
  return [...all];
}

/** The local date (YYYY-MM-DD) of `when` in `tz`. */
export function localDate(when: Date, tz: string): string {
  try {
    const parts = new Intl.DateTimeFormat("en-CA", { timeZone: tz, year: "numeric", month: "2-digit", day: "2-digit" })
      .formatToParts(when);
    const get = (t: string) => parts.find((p) => p.type === t)?.value ?? "";
    return `${get("year")}-${get("month")}-${get("day")}`;
  } catch {
    return when.toISOString().slice(0, 10);
  }
}

export function defaultForm(now: Date = new Date(), timezone: string = browserTimezone()): ScheduleForm {
  return {
    name: "",
    prompt: "",
    skill: "",
    kind: "recurring",
    onceDate: localDate(new Date(now.getTime() + 86_400_000), timezone),
    onceTime: "09:00",
    preset: "daily",
    time: "09:00",
    weekday: "MON",
    everyHours: "6",
    custom: "",
    timezone,
    sessionMode: "daily",
    notifyKind: "",
    notifyChannel: "",
    notifyThread: "",
    notifyUrl: "",
    notifyPeople: [],
    endDate: "",
    enabled: true,
  };
}

/** The Scheduler expression the form describes ("" when a needed part is missing). */
export function expressionFor(form: ScheduleForm): string {
  if (form.kind === "once") {
    if (!DATE_RE.test(form.onceDate) || !ONCE_TIME_RE.test(form.onceTime)) return "";
    return `at(${form.onceDate}T${form.onceTime.length === 5 ? `${form.onceTime}:00` : form.onceTime})`;
  }
  if (form.preset === "custom") return form.custom.trim();
  if (form.preset === "hours") {
    const n = Number(form.everyHours);
    if (!Number.isInteger(n) || n < 1) return "";
    return `rate(${n} ${n === 1 ? "hour" : "hours"})`;
  }
  const m = TIME_RE.exec(form.time);
  if (!m) return "";
  const [hour, minute] = [Number(m[1]), Number(m[2])];
  if (form.preset === "weekly") return `cron(${minute} ${hour} ? * ${form.weekday} *)`;
  if (form.preset === "weekdays") return `cron(${minute} ${hour} ? * MON-FRI *)`;
  return `cron(${minute} ${hour} * * ? *)`;
}

type PresetFields = Pick<ScheduleForm, "kind" | "onceDate" | "onceTime" | "preset" | "time" | "weekday" | "everyHours" | "custom">;

const AT_RE = /^at\((\d{4}-\d{2}-\d{2})T(\d{2}):(\d{2}):(\d{2})\)$/;
const RATE_RE = /^rate\(([1-9]\d*) (minute|minutes|hour|hours|day|days)\)$/;
const CRON_RE = /^cron\((.*)\)$/;
const NUM_RE = /^\d{1,2}$/;

/** The form fields an existing expression maps to: a preset when it is one, else the raw box. */
export function presetFor(expression: string): Partial<PresetFields> {
  const expr = expression.trim();
  const at = AT_RE.exec(expr);
  if (at) return { kind: "once", onceDate: at[1], onceTime: `${at[2]}:${at[3]}${at[4] === "00" ? "" : `:${at[4]}`}` };
  const rate = RATE_RE.exec(expr);
  if (rate && rate[2].startsWith("hour")) return { kind: "recurring", preset: "hours", everyHours: rate[1] };
  const cron = CRON_RE.exec(expr);
  if (cron) {
    const f = cron[1].trim().split(/\s+/);
    if (f.length === 6 && NUM_RE.test(f[0]) && NUM_RE.test(f[1]) && f[3] === "*" && f[5] === "*") {
      const [minute, hour] = [Number(f[0]), Number(f[1])];
      if (minute <= 59 && hour <= 23) {
        const time = `${pad(hour)}:${pad(minute)}`;
        if (f[2] === "*" && f[4] === "?") return { kind: "recurring", preset: "daily", time };
        if (f[2] === "?" && (f[4] === "MON-FRI" || f[4] === "2-6")) return { kind: "recurring", preset: "weekdays", time };
        const day = (WEEKDAYS as readonly string[]).includes(f[4]) ? (f[4] as Weekday) : CRON_DAY_NUMBERS[f[4]];
        if (f[2] === "?" && day) return { kind: "recurring", preset: "weekly", time, weekday: day };
      }
    }
  }
  return { kind: "recurring", preset: "custom", custom: expr };
}

/** The form for editing `job`. */
export function formFromJob(job: Schedule, now: Date = new Date()): ScheduleForm {
  const base = defaultForm(now, job.timezone);
  return {
    ...base,
    ...presetFor(job.expression),
    name: job.name,
    prompt: job.prompt,
    skill: job.skill ?? "",
    timezone: job.timezone,
    sessionMode: job.session_mode,
    // A stored Slack DM channel is never honored, so the form shows (and saving sends) the default.
    notifyKind: isSlackDm(job.notify) ? "" : job.notify?.kind ?? "",
    notifyChannel: isSlackDm(job.notify) ? "" : job.notify?.channel ?? "",
    notifyThread: isSlackDm(job.notify) ? "" : job.notify?.thread_ts ?? "",
    notifyUrl: job.notify?.url ?? "",
    notifyPeople: job.notify?.kind === "slack_dm" ? [...(job.notify.people ?? [])] : [],
    endDate: job.kind === "recurring" ? endDateFromExpiry(job.expires_at, job.timezone) : "",
    enabled: job.enabled,
  };
}

/** A Slack DM channel as a `slack` target: never honored (a DM job names people instead). */
export const isSlackDm = (t: NotifyTarget | null | undefined) => t?.kind === "slack" && (t.channel ?? "").startsWith("D");

export function notifyFor(form: ScheduleForm): NotifyTarget | null {
  if (form.notifyKind === "slack_dm") return { kind: "slack_dm", people: [...form.notifyPeople] };
  if (form.notifyKind === "slack") {
    const target: NotifyTarget = { kind: "slack", channel: form.notifyChannel.trim() };
    if (form.notifyThread.trim()) target.thread_ts = form.notifyThread.trim();
    return target;
  }
  if (form.notifyKind === "github") return { kind: "github", url: form.notifyUrl.trim() };
  return null;
}

/** Local calendar fields of instant `t` in `tz`, as if they were UTC (UTC when `tz` is unknown). */
function wallClock(t: number, tz: string): number {
  let parts: Intl.DateTimeFormatPart[];
  try {
    parts = new Intl.DateTimeFormat("en-US", {
      timeZone: tz, hourCycle: "h23", year: "numeric", month: "2-digit", day: "2-digit",
      hour: "2-digit", minute: "2-digit", second: "2-digit",
    }).formatToParts(new Date(t));
  } catch {
    return t;
  }
  const get = (key: string) => Number(parts.find((p) => p.type === key)?.value);
  return Date.UTC(get("year"), get("month") - 1, get("day"), get("hour"), get("minute"), get("second"));
}

/** The instant local midnight starts `date` (YYYY-MM-DD) in `tz`, as UTC ISO without milliseconds. */
function zonedMidnight(date: string, tz: string): string | null {
  const wall = Date.parse(`${date}T00:00:00Z`);
  if (!DATE_RE.test(date) || Number.isNaN(wall)) return null;
  let t = wall - (wallClock(wall, tz) - wall);
  t = wall - (wallClock(t, tz) - t);
  return new Date(t).toISOString().replace(/\.\d{3}Z$/, "Z");
}

/** `expires_at` for the form's end date: the job stops when that local day ends. */
export function expiresFor(form: ScheduleForm): string | null {
  if (form.kind !== "recurring" || !DATE_RE.test(form.endDate)) return null;
  const next = new Date(`${form.endDate}T00:00:00Z`);
  next.setUTCDate(next.getUTCDate() + 1);
  return zonedMidnight(next.toISOString().slice(0, 10), form.timezone || "UTC");
}

/** The last local date (YYYY-MM-DD) a job with `expiresAt` runs on in `tz`; "" when it has none. */
export function endDateFromExpiry(expiresAt: string | null | undefined, tz: string): string {
  const t = expiresAt ? Date.parse(expiresAt) : NaN;
  return Number.isNaN(t) ? "" : localDate(new Date(t - 1), tz);
}

/** The create (and preview) request body. */
export function specFromForm(form: ScheduleForm): ScheduleSpec {
  const expires = expiresFor(form);
  return {
    name: form.name.trim(),
    expression: expressionFor(form),
    prompt: form.prompt,
    timezone: form.timezone || "UTC",
    skill: form.skill || null,
    session_mode: form.sessionMode,
    notify: notifyFor(form),
    ...(expires ? { expires_at: expires } : {}),
    enabled: form.enabled,
  };
}

/**
 * The preview request: about when it runs, so placeholders stand in for a name, prompt or GitHub
 * link not filled in yet. The existing job id keeps an edit's status and rate phase.
 */
export function previewFromForm(form: ScheduleForm, id?: string): ScheduleSpec & { id?: string } {
  const spec = specFromForm(form);
  const unlinked = (form.notifyKind === "github" && !form.notifyUrl.trim()) || (form.notifyKind === "slack_dm" && !form.notifyPeople.length);
  const preview = { ...spec, name: spec.name || "preview", prompt: spec.prompt || "preview", ...(unlinked ? { notify: null } : {}) };
  return id ? { ...preview, id } : preview;
}

/** Same destination (fields the server does not return compare as absent; DM order does not matter). */
const notifyPlace = (t: NotifyTarget | null) =>
  t ? JSON.stringify([t.kind, t.channel ?? null, t.thread_ts ?? null, t.url ?? null, [...(t.people ?? [])].sort()]) : "null";
const sameNotify = (a: NotifyTarget | null, b: NotifyTarget | null) => notifyPlace(a) === notifyPlace(b);

/** An edit's request body: only what differs from `job` (empty when nothing changed). */
export function changesFromForm(job: Schedule, form: ScheduleForm): ScheduleChanges {
  const spec = specFromForm(form);
  const changes: ScheduleChanges = {};
  if (spec.name !== job.name) changes.name = spec.name;
  if (spec.prompt !== job.prompt) changes.prompt = spec.prompt;
  if ((spec.skill ?? null) !== (job.skill ?? null)) changes.skill = spec.skill ?? null;
  if (spec.expression !== job.expression) changes.expression = spec.expression;
  if (spec.timezone !== job.timezone) changes.timezone = spec.timezone;
  if (spec.session_mode !== job.session_mode) changes.session_mode = spec.session_mode;
  if (!sameNotify(spec.notify ?? null, job.notify)) changes.notify = spec.notify ?? null;
  // An unchanged end date is no change, even when the timezone moved; clearing it asks for the default.
  if (form.kind === "recurring" && form.endDate !== endDateFromExpiry(job.expires_at, job.timezone))
    changes.expires_at = spec.expires_at ?? null;
  return changes;
}

const TIME_ERROR = "Type a time, like 9:30 AM";

/**
 * What the form is missing before it can ask the server, which validates everything else (the
 * name, when empty, comes from the prompt).
 */
export function formErrors(form: ScheduleForm, limits?: ScheduleLimits): Partial<Record<keyof ScheduleForm, string>> {
  const errors: Partial<Record<keyof ScheduleForm, string>> = {};
  if (!form.prompt.trim()) errors.prompt = "Say what Strandly should do";
  else if (limits && form.prompt.length > limits.max_prompt_chars)
    errors.prompt = `At most ${limits.max_prompt_chars.toLocaleString()} characters`;
  if (form.kind === "once") {
    if (!DATE_RE.test(form.onceDate)) errors.onceDate = "Pick a date";
    if (!ONCE_TIME_RE.test(form.onceTime)) errors.onceTime = TIME_ERROR;
  } else if (form.preset === "custom") {
    if (!form.custom.trim()) errors.custom = "Write a cron(...) or rate(...) expression";
  } else if (form.preset === "hours") {
    const n = Number(form.everyHours);
    if (!Number.isInteger(n) || n < 1) errors.everyHours = "Pick how many hours";
  } else if (!TIME_RE.test(form.time)) errors.time = TIME_ERROR;
  if (form.notifyKind === "github" && !form.notifyUrl.trim()) errors.notifyUrl = "Paste the issue or PR link";
  if (form.notifyKind === "slack_dm" && !form.notifyPeople.length) errors.notifyPeople = "Add someone to DM";
  if (form.kind === "recurring" && form.endDate && !DATE_RE.test(form.endDate)) errors.endDate = "Pick a date, or leave it empty";
  return errors;
}

// --- display ---------------------------------------------------------------------------------------

function formatAt(date: string, time: string): string {
  const d = new Date(`${date}T00:00:00Z`);
  const day = Number.isNaN(d.getTime())
    ? date
    : d.toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric", timeZone: "UTC" });
  return `${day} at ${time}`;
}

/** "Daily at 14:00 (UTC)", "Weekly on Monday at 09:00 (Europe/Berlin)", "Once on Jan 2, 2030 at 09:00 (…)". */
export function describeSchedule(expression: string, timezone: string): string {
  const p = presetFor(expression);
  const tz = ` (${timezone || "UTC"})`;
  if (p.kind === "once" && p.onceDate && p.onceTime) return `Once on ${formatAt(p.onceDate, p.onceTime)}${tz}`;
  if (p.preset === "daily") return `Daily at ${p.time}${tz}`;
  if (p.preset === "weekdays") return `Weekdays at ${p.time}${tz}`;
  if (p.preset === "weekly" && p.weekday) return `Weekly on ${WEEKDAY_NAMES[p.weekday]} at ${p.time}${tz}`;
  if (p.preset === "hours") return Number(p.everyHours) === 1 ? "Every hour" : `Every ${p.everyHours} hours`;
  const rate = RATE_RE.exec(expression.trim());
  if (rate) {
    const unit = rate[2].replace(/s$/, "");
    return Number(rate[1]) === 1 ? `Every ${unit}` : `Every ${rate[1]} ${unit}s`;
  }
  return `${expression.trim()}${tz}`;
}

/** `iso` as a wall-clock time in `tz` ("Tue, Jan 7, 09:00"); the raw string when unparsable. */
export function formatInZone(iso: string, tz: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const opts: Intl.DateTimeFormatOptions = {
    weekday: "short",
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  };
  try {
    return d.toLocaleString("en-US", { ...opts, timeZone: tz });
  } catch {
    return d.toLocaleString("en-US", { ...opts, timeZone: "UTC" });
  }
}

/** "in 5m", "in 3h", "in 2d" (or "now"); "" when unparsable. */
export function relFuture(iso: string | null | undefined, now: number = Date.now()): string {
  if (!iso) return "";
  const ms = Date.parse(iso) - now;
  if (!Number.isFinite(ms)) return "";
  const min = Math.round(ms / 60_000);
  if (min < 1) return "now";
  if (min < 60) return `in ${min}m`;
  const hr = Math.round(min / 60);
  if (hr < 48) return `in ${hr}h`;
  return `in ${Math.round(hr / 24)}d`;
}

/** "in 45 minutes", "in 14 hours", "in 3 days" (or "in under a minute"); "" when unparsable. */
export function relFutureWords(iso: string | null | undefined, now: number = Date.now()): string {
  if (!iso) return "";
  const ms = Date.parse(iso) - now;
  if (!Number.isFinite(ms)) return "";
  const unit = (n: number, word: string) => `in ${n} ${word}${n === 1 ? "" : "s"}`;
  const min = Math.round(ms / 60_000);
  if (min < 1) return "in under a minute";
  if (min < 60) return unit(min, "minute");
  const hr = Math.round(min / 60);
  if (hr < 36) return unit(hr, "hour");
  return unit(Math.round(hr / 24), "day");
}

const WEEKDAY_PLURALS: Record<Weekday, string> = {
  MON: "Mondays",
  TUE: "Tuesdays",
  WED: "Wednesdays",
  THU: "Thursdays",
  FRI: "Fridays",
  SAT: "Saturdays",
  SUN: "Sundays",
};

/** When a job runs, without its zone: "Every day at 14:00", "Mondays at 09:00", "Every 6 hours". */
export function describeCadence(expression: string): string {
  const p = presetFor(expression);
  if (p.kind === "once" && p.onceDate && p.onceTime) return `Once on ${formatAt(p.onceDate, p.onceTime)}`;
  if (p.preset === "daily") return `Every day at ${p.time}`;
  if (p.preset === "weekdays") return `Weekdays at ${p.time}`;
  if (p.preset === "weekly" && p.weekday) return `${WEEKDAY_PLURALS[p.weekday]} at ${p.time}`;
  if (p.preset === "hours") return Number(p.everyHours) === 1 ? "Every hour" : `Every ${p.everyHours} hours`;
  const rate = RATE_RE.exec(expression.trim());
  if (rate) {
    const unit = rate[2].replace(/s$/, "");
    return Number(rate[1]) === 1 ? `Every ${unit}` : `Every ${rate[1]} ${unit}s`;
  }
  return expression.trim();
}

/** A zone's city for display: `America/New_York` → `New York`; `UTC` as is. */
export function zoneLabel(tz: string): string {
  if (!tz) return "UTC";
  if (tz.startsWith("Etc/") || !tz.includes("/")) return tz;
  return tz.slice(tz.lastIndexOf("/") + 1).replace(/_/g, " ");
}

/** A job's schedule in words with its zone when the zone matters: "Mondays at 09:00 · New York". */
export function scheduleWhen(job: Pick<Schedule, "expression" | "timezone">): string {
  const words = describeCadence(job.expression);
  return job.expression.trim().startsWith("rate(") ? words : `${words} · ${zoneLabel(job.timezone)}`;
}

/** A run time split for the "Coming up" chips: { day: "Mon, Dec 28", time: "09:00" }. */
export function dayAndTime(iso: string, tz: string): { day: string; time: string } {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return { day: iso, time: "" };
  const fmt = (zone: string) => ({
    day: d.toLocaleDateString("en-US", { weekday: "short", month: "short", day: "numeric", timeZone: zone }),
    time: d.toLocaleTimeString("en-US", { hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: zone }),
  });
  try {
    return fmt(tz);
  } catch {
    return fmt("UTC");
  }
}

/** When a past run started, in `tz`: "Today, 09:00", "Yesterday, 17:30", else "Mon, Dec 14, 09:00". */
export function runWhen(iso: string, tz: string, now: number = Date.now()): string {
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return iso;
  const { time } = dayAndTime(iso, tz);
  const day = localDate(new Date(t), tz);
  if (day === localDate(new Date(now), tz)) return `Today, ${time}`;
  if (day === localDate(new Date(now - 86_400_000), tz)) return `Yesterday, ${time}`;
  return formatInZone(iso, tz);
}

/** "45s", "6m", "1h 5m"; "" when unknown. */
export function durationText(ms: number | undefined): string {
  if (ms === undefined || !Number.isFinite(ms) || ms < 0) return "";
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s}s`;
  const m = Math.round(s / 60);
  if (m < 60) return `${m}m`;
  return `${Math.floor(m / 60)}h ${m % 60}m`;
}

/** A status mark or pill: its tone and the words that say it. */
export interface Tone {
  status: Status;
  label: string;
  /** A second line (an error, a reason). */
  detail?: string;
}

/** The job's state for its page header. */
export function jobTone(job: Schedule | null): { status: Status | "plain"; label: string } {
  if (!job) return { status: "plain", label: "Deleted" };
  if (job.status === "active") return { status: "done", label: "Active" };
  return { status: "plain", label: job.status.charAt(0).toUpperCase() + job.status.slice(1) };
}

/** The list's "when" line: "Next in 14 hours", or why there is no next run. */
export function nextRunText(job: Schedule, now: number = Date.now()): string {
  if (job.status === "paused") return "Paused";
  if (job.status === "completed") return "Completed";
  if (job.status === "expired") return "Expired";
  const next = job.next_runs[0];
  return next ? `Next ${relFutureWords(next, now)}` : "No upcoming run";
}

/** The sync hint, or null when Scheduler matches the job. */
export function syncHint(job: Pick<Schedule, "sync_state" | "sync_error">): Tone | null {
  if (job.sync_state === "unsynced")
    return { status: "failed", label: "Not synced", detail: job.sync_error ?? "Scheduler does not match this job yet" };
  if (job.sync_state === "pending") return { status: "running", label: "Syncing" };
  return null;
}

/** A session's newest run is taken as the scheduled run when it started no earlier than this before the launch. */
const LAUNCH_SKEW_MS = 2 * 60_000;

/**
 * How the job's last run went. `last_run.status` is only the launch; once it launched, the outcome
 * is its session's newest run, used only when that run is this job's and began at or after the
 * launch. Otherwise the row says it started, never that it worked. Null when it never ran.
 */
export function lastRunOutcome(job: Schedule, session?: SessionSummary | null): Tone | null {
  const run = job.last_run;
  if (!run) return null;
  const ago = relTimeAgo(run.time);
  if (run.status === "error") return { status: "failed", label: `Didn't start ${ago}` };
  if (run.status === "busy") return { status: "none", label: `Skipped ${ago}`, detail: "Its conversation was busy" };
  if (run.status === "maybe-dispatched")
    return { status: "needs", label: `Start unconfirmed ${ago}`, detail: "Check its chat before running it again" };
  const source = session?.trigger_source;
  const ours = !source || source === `scheduled:${job.id}` || source.startsWith(`scheduled:${job.id}:`);
  const began = Date.parse(session?.last_activity ?? "");
  const fresh = Number.isFinite(began) && began >= Date.parse(run.time) - LAUNCH_SKEW_MS;
  if (session && ours && fresh) {
    switch (session.last_status) {
      case "completed":
        return { status: "done", label: `Finished ${ago}` };
      case "failed":
        return { status: "failed", label: `Failed ${ago}`, detail: session.error ?? undefined };
      case "running":
        return { status: "running", label: `Running, started ${ago}` };
      case "cancelled":
        return { status: "none", label: `Stopped ${ago}` };
    }
  }
  return { status: "none", label: `Started ${ago}` };
}

/** One past run (a ledger row, so its status is the run's own). */
export function runTone(run: Pick<ScheduleRun, "status" | "error" | "trigger_source">): Tone {
  const how = runTrigger(run.trigger_source);
  const note = how === "manual" ? "Run manually" : how === "late" ? "Ran late" : undefined;
  switch (run.status) {
    case "completed":
      return { status: "done", label: "Finished", detail: note };
    case "failed":
      return { status: "failed", label: "Failed", detail: run.error ?? note };
    case "running":
      return { status: "running", label: "Running", detail: note };
    case "cancelled":
      return { status: "none", label: "Stopped", detail: note };
    default:
      return { status: "none", label: run.status || "Unknown", detail: note };
  }
}

/** What Run now's launch outcome means for the person who pressed it. */
export function launchTone(status: string): Tone {
  switch (status) {
    case "dispatched":
      return { status: "done", label: "Run started" };
    case "busy":
      return { status: "none", label: "Skipped", detail: "Its conversation is busy with another run. Try again when it finishes." };
    case "maybe-dispatched":
      return { status: "needs", label: "Start unconfirmed", detail: "The run may have started. Check its chat before running it again." };
    default:
      return { status: "failed", label: "The run didn't start" };
  }
}

/** Where a job's results go, in words; `recipients` names the people a DM job notifies. */
export function notifyText(notify: NotifyTarget | null, recipients: ScheduleRecipient[] = []): string {
  if (!notify) return "The team's home channel, when it has one";
  if (notify.kind === "github") return githubRef(notify.url ?? "") ?? notify.url ?? "GitHub";
  if (notify.kind === "slack_dm") {
    const people = notify.people ?? [];
    return `${people.length === 1 ? "A Slack DM" : "Slack DMs"} to ${listWords(personNames(people, recipients, "full"))}`;
  }
  if (isSlackDm(notify)) return "Nowhere: a job never posts to a Slack DM channel";
  return `Slack ${notify.channel}${notify.thread_ts ? ` (a thread)` : ""}, while it is the home channel`;
}

/** "Sam", "Sam and Priya", "Sam, Priya and Alice"; past `max` words, "Sam, Priya and 3 others". */
export function listWords(words: string[], max: number = Infinity): string {
  const shown = words.length > max ? [...words.slice(0, max - 1), `${words.length - max + 1} others`] : words;
  if (shown.length <= 1) return shown[0] ?? "";
  return `${shown.slice(0, -1).join(", ")} and ${shown[shown.length - 1]}`;
}

/**
 * The names of `ids` (first or full names) in their order; ids the directory doesn't list count
 * together as "1 other person" / "2 other people" at the end.
 */
export function personNames(ids: string[], recipients: ScheduleRecipient[], style: "first" | "full" = "first"): string[] {
  const names: string[] = [];
  let unknown = 0;
  for (const id of ids) {
    const name = recipients.find((r) => r.person_id === id)?.name.trim();
    if (name) names.push(style === "first" ? name.split(/\s+/)[0] : name);
    else unknown += 1;
  }
  if (unknown) names.push(names.length ? `${unknown} other ${unknown === 1 ? "person" : "people"}` : `${unknown} ${unknown === 1 ? "person" : "people"}`);
  return names;
}

/** `https://github.com/o/r/issues/12` → `o/r #12`; null when it is not one. */
export function githubRef(url: string): string | null {
  const m = /^https:\/\/github\.com\/([\w.-]+\/[\w.-]+)\/(?:issues|pull|discussions)\/(\d+)$/.exec(url.trim());
  return m ? `${m[1]} #${m[2]}` : null;
}

const REVISION_ACTIONS: Record<string, string> = {
  create: "Created",
  update: "Edited",
  pause: "Paused",
  resume: "Resumed",
  revert: "Reverted",
  delete: "Deleted",
};

/** A revision's action in words: "Created", "Paused", … */
export function revisionLabel(action: string): string {
  return REVISION_ACTIONS[action] ?? (action ? action.charAt(0).toUpperCase() + action.slice(1) : "Changed");
}

const FIELD_WORDS: Record<string, string> = {
  name: "name",
  expression: "schedule",
  timezone: "timezone",
  prompt: "instructions",
  skill: "skill",
  session_mode: "conversation",
  notify: "where it posts",
  status: "status",
  expires_at: "end date",
};

/** {@link revisionChanges}' field names in words: "changed schedule and timezone". */
export function changedText(fields: string[]): string {
  const words = fields.map((f) => FIELD_WORDS[f] ?? f);
  if (!words.length) return "";
  const list = words.length === 1 ? words[0] : `${words.slice(0, -1).join(", ")} and ${words[words.length - 1]}`;
  return `changed ${list}`;
}

/** A write rejected because the job changed since the view read it (409). */
export function isConflict(e: unknown): boolean {
  if (e instanceof ApiError) return e.status === 409;
  return / → 409: /.test(e instanceof Error ? e.message : String(e));
}

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/**
 * The actor id without its namespace for display: `portal:alice@x` → `alice@x`. A portal actor
 * is a Cognito `sub` the portal cannot name, so it shows as "Portal user" and the sub's first block.
 */
export function actorLabel(actor: string | undefined): string {
  if (!actor) return "unknown";
  const [ns, ...rest] = actor.split(":");
  const id = rest.join(":");
  if (!id) return actor;
  if (ns === "portal") return UUID_RE.test(id) ? `Portal user ${id.slice(0, 8)}` : id;
  return `${id} (${ns})`;
}

/** Who made a job: "Built in" for the deployment's own jobs, else the actor. */
export function creatorName(actor: string | undefined): string {
  return actor?.startsWith("system:") ? "Built in" : actorLabel(actor);
}

/** {@link creatorName} for a row: "Built in" or "by <actor>". */
export function creatorText(actor: string | undefined): string {
  return actor?.startsWith("system:") ? "Built in" : `by ${actorLabel(actor)}`;
}

export function runStatusLabel(status: string | undefined): string {
  if (status === "maybe-dispatched") return "acceptance unknown";
  if (status === "busy") return "skipped (busy)";
  return status || "unknown";
}

/** How a past run started: `scheduled:<id>[:manual|:late]` → schedule / manual / late, else as is. */
export function runTrigger(source: string | undefined): string {
  if (!source) return "";
  const [ns, , how] = source.split(":");
  if (ns !== "scheduled") return source;
  return how || "schedule";
}

/**
 * The fresher of a job as last read and as a write returned it. Every write bumps `version`, so
 * the next write sends the newest one even before the reload lands; a job the read no longer has
 * stays gone.
 */
export function newestJob(read: Schedule | null, written: Schedule | null | undefined): Schedule | null {
  if (!read || !written || read.id !== written.id) return read;
  return written.version > read.version ? written : read;
}

/** Whether the enabled switch applies (a completed or expired job is resumed from its page). */
export function canToggle(job: Schedule): boolean {
  return job.status === "active" || job.status === "paused";
}

const DEFINITION_KEYS = ["name", "expression", "timezone", "prompt", "skill", "session_mode", "notify", "status", "expires_at"];

/** Where a revision came from beyond its actor: a job's own scheduled run, or nothing. */
export function revisionSource(rev: ScheduleRevision): string {
  return rev.via?.job_id ? `from job ${rev.via.job_id}'s run` : "";
}

/**
 * What each revision changed relative to the one before it (revisions are newest first): the
 * definition fields whose value differs. The oldest revision lists nothing (it is the start).
 */
export function revisionChanges(revisions: ScheduleRevision[]): Map<number, string[]> {
  const out = new Map<number, string[]>();
  for (let i = 0; i < revisions.length; i++) {
    const cur = revisions[i];
    const prev = revisions[i + 1];
    if (!prev) {
      out.set(cur.rev, []);
      continue;
    }
    out.set(
      cur.rev,
      DEFINITION_KEYS.filter((k) => JSON.stringify(cur.snapshot[k] ?? null) !== JSON.stringify(prev.snapshot[k] ?? null)),
    );
  }
  return out;
}

/** A failed write's message without the request line the client prefixes (`PUT /api/… → 400: `). */
export function apiErrorMessage(e: unknown): string {
  const raw = e instanceof Error ? e.message : String(e);
  const body = raw.replace(/^[A-Z]+ \S+ → \d+: /, "");
  try {
    const parsed = JSON.parse(body) as { error?: string };
    if (parsed && typeof parsed.error === "string") return parsed.error;
  } catch {
    // not JSON: the message as is
  }
  return body;
}

/** A check job runs as the requester who armed it, in that conversation; it can only be cancelled. */
export function isCheck(job: Schedule): boolean {
  return Boolean(job.check);
}

/** Who a job's runs act as, for the list and detail views. */
export function actsAsLabel(job: Schedule): string {
  return job.check ? `Acts as ${actorLabel(job.created_by.actor)} in their conversation` : "Acts as the team";
}

/** {@link actsAsLabel} as a detail value: "The team", "alice in their conversation". */
export function actsAsValue(job: Schedule): string {
  return job.check ? `${actorLabel(job.created_by.actor)}, in their conversation` : "The team";
}
