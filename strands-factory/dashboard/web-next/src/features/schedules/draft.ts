/**
 * What the schedule form derives from a draft, kept pure: the name a job gets when none is typed,
 * which field a server error belongs to, what an edit changes in words, a typed time, the next
 * runs in one line, where results go in words, and saving an edit against the version the form
 * was opened at.
 */
import type { NotifyTarget, PortalApi, Schedule, ScheduleRecipient } from "../../api/types";
import { dayWord, whenParts, zoneWords } from "./runs";
import {
  actorLabel,
  changesFromForm,
  endDateFromExpiry,
  githubRef,
  isSlackDm,
  listWords,
  personNames,
  SESSION_MODE_LABELS,
  specFromForm,
  type ScheduleForm,
} from "./schedule";

const NAME_WORDS = 5;
const NAME_MAX = 48;
const TRAILING_SMALL = /\s+(a|an|and|at|by|for|from|in|of|on|or|the|to|with)$/i;

/** A name from the prompt's first clause, at most five words: "Triage new issues in harness-sdk". */
export function nameFromPrompt(prompt: string): string {
  const clause = prompt.trim().split(/[.!?:;,\n]/)[0].trim();
  let name = clause.split(/\s+/).slice(0, NAME_WORDS).join(" ");
  if (name.length > NAME_MAX) name = name.slice(0, NAME_MAX).replace(/\s+\S*$/, "");
  while (TRAILING_SMALL.test(name)) name = name.replace(TRAILING_SMALL, "");
  return name ? name.charAt(0).toUpperCase() + name.slice(1) : "";
}

/** The form as it is saved and previewed: an empty name is taken from the prompt. */
export function named(form: ScheduleForm): ScheduleForm {
  return form.name.trim() ? form : { ...form, name: nameFromPrompt(form.prompt) };
}

/** Where the form shows a server error: a field, the When row (`expression`), or only the save notice (null). */
export type ErrorField = "prompt" | "name" | "skill" | "sessionMode" | "endDate" | "notifyUrl" | "notifyKind" | "expression";

/** The field a server validation message is about, from the words the API uses. */
export function errorField(message: string): ErrorField | null {
  if (/^prompt\b/.test(message)) return "prompt";
  if (/^name\b/.test(message)) return "name";
  if (/GitHub/.test(message)) return "notifyUrl";
  if (/Slack|notify/.test(message)) return "notifyKind";
  if (/skill/.test(message)) return "skill";
  if (/session_mode/.test(message)) return "sessionMode";
  if (/expires_at|before it expires/.test(message)) return "endDate";
  if (/\b(cron|rate|timezone|day)\b|\bat\(|day-of|expression|interval|in the past|minutes ahead/.test(message)) return "expression";
  return null;
}

/** A server message as a sentence ("Prompt is empty."); one that opens with an expression keeps its case. */
export function sentenceCase(message: string): string {
  const s = message.trim();
  if (!s) return s;
  const head = /^[a-z]+\b(?!\()/.test(s) ? `${s.charAt(0).toUpperCase()}${s.slice(1)}` : s;
  return /[.!?]$/.test(head) ? head : `${head}.`;
}

/** One line of an edit's change list: `from` struck through, then `to`. */
export interface ChangeRow {
  label: string;
  from?: string;
  to: string;
}

/** The most names a sentence lists before it counts the rest. */
const NAMES_SHOWN = 3;

/** Where results go, in a few words: "Only in Strandly", "o/r #12", "DMs Sam and Priya". */
export function destinationWords(notify: NotifyTarget | null | undefined, recipients: ScheduleRecipient[] = []): string {
  if (!notify || isSlackDm(notify)) return "Only in Strandly";
  if (notify.kind === "github") return githubRef(notify.url ?? "") ?? "GitHub";
  if (notify.kind === "slack_dm") return `DMs ${listWords(personNames(notify.people ?? [], recipients), NAMES_SHOWN)}`;
  return notify.thread_ts ? "Home-channel thread" : "Home channel";
}

/** Who a DM job reaches, from the viewer's side: "DMs you", "DMs you and 2 others", "DMs Priya". */
export function dmWords(people: string[], recipients: ScheduleRecipient[]): string {
  const you = recipients.find((r) => r.you)?.person_id;
  if (you && people.includes(you)) {
    const others = people.length - 1;
    return others ? `DMs you and ${others} other${others === 1 ? "" : "s"}` : "DMs you";
  }
  return people.length ? `DMs ${listWords(personNames(people, recipients), NAMES_SHOWN)}` : "DMs no one yet";
}

/** The footer's second line on a new job: where its results go. */
export function resultWords(form: ScheduleForm, recipients: ScheduleRecipient[]): string {
  if (form.notifyKind === "slack_dm") return dmWords(form.notifyPeople, recipients);
  if (form.notifyKind === "github") return `comments on ${githubRef(form.notifyUrl) ?? "a GitHub issue or PR"}`;
  if (form.notifyKind === "slack") return form.notifyThread ? "posts in its home-channel thread" : "posts in the home channel";
  return "keeps the result in Strandly";
}

/** A new job DMs the viewer when they can get one; otherwise its results stay in Strandly. */
export function defaultDestination(recipients: ScheduleRecipient[]): Pick<ScheduleForm, "notifyKind" | "notifyPeople"> {
  const you = recipients.find((r) => r.you);
  return you ? { notifyKind: "slack_dm", notifyPeople: [you.person_id] } : { notifyKind: "", notifyPeople: [] };
}

/**
 * Who a DM says scheduled it: the job's creator (a directory person by name, the deployment's
 * own jobs as Strandly), or for a new job the viewer.
 */
export function scheduledBy(job: Schedule | undefined, recipients: ScheduleRecipient[]): string {
  if (!job) return recipients.find((r) => r.you)?.name ?? "you";
  const actor = job.created_by.actor;
  if (actor.startsWith("system:")) return "Strandly";
  const person = actor.startsWith("person:") ? recipients.find((r) => `person:${r.person_id}` === actor) : undefined;
  return person?.name ?? actorLabel(actor);
}

/** An end date in words: "Mar 20, 2027", or "Latest allowed" when none is set (the server picks the latest it allows). */
export function endWords(date: string): string {
  if (!date) return "Latest allowed";
  const d = new Date(`${date}T12:00:00Z`);
  return Number.isNaN(d.getTime()) ? date : d.toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric", timeZone: "UTC" });
}

const unlead = (lead: string) => lead.replace(/( at|,)$/, "");

/** What saving `form` changes on `job`, in words, in the order the form shows them. */
export function editChanges(job: Schedule, form: ScheduleForm, recipients: ScheduleRecipient[] = []): ChangeRow[] {
  const changes = changesFromForm(job, form);
  const spec = specFromForm(form);
  const rows: ChangeRow[] = [];
  if ("expression" in changes || "timezone" in changes) {
    const was = whenParts(job);
    const now = whenParts(spec);
    if (was.lead !== now.lead) rows.push({ label: "Repeats", from: unlead(was.lead), to: unlead(now.lead) });
    if (was.at && now.at && was.at !== now.at) rows.push({ label: "Time", from: was.at, to: now.at });
  }
  if ("prompt" in changes) rows.push({ label: "Prompt", to: "Edited" });
  if ("notify" in changes) rows.push({ label: "Results", from: destinationWords(job.notify, recipients), to: destinationWords(spec.notify, recipients) });
  if ("skill" in changes) rows.push({ label: "Skill", from: job.skill ?? "None", to: spec.skill ?? "None" });
  if ("session_mode" in changes)
    rows.push({ label: "Conversation", from: SESSION_MODE_LABELS[job.session_mode] ?? job.session_mode, to: SESSION_MODE_LABELS[form.sessionMode] ?? form.sessionMode });
  if ("expires_at" in changes) rows.push({ label: "Ends", from: endWords(endDateFromExpiry(job.expires_at, job.timezone)), to: endWords(form.endDate) });
  if ("name" in changes) rows.push({ label: "Name", from: job.name, to: spec.name });
  return rows;
}

function clockAt(t: number, tz: string): string {
  const fmt = (zone: string) => new Date(t).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit", timeZone: zone });
  try {
    return fmt(tz);
  } catch {
    return fmt("UTC");
  }
}

function dateParts(t: number, tz: string, opts: Intl.DateTimeFormatOptions): string {
  try {
    return new Date(t).toLocaleDateString("en-US", { ...opts, timeZone: tz });
  } catch {
    return new Date(t).toLocaleDateString("en-US", { ...opts, timeZone: "UTC" });
  }
}

const WEEK_MS = 6 * 86_400_000;

/**
 * The next runs in one line: "Next: Wed, Dec 23 at 9:00 AM, then Thu, Fri", with the viewer's
 * time when their zone differs ("Next: Today at 3:00 PM UTC (7:00 AM your time), then Wed, Thu").
 * Runs within the week after the first are named by weekday, later ones by date, and runs at
 * another time of day by their time. "" when there are none.
 */
export function nextRunsLine(nextRuns: string[], tz: string, localZone: string, now: number = Date.now()): string {
  const times = nextRuns.map((iso) => Date.parse(iso)).filter(Number.isFinite);
  if (!times.length) return "";
  const [first, ...rest] = times;
  const day = (t: number) => dateParts(t, tz, { year: "numeric", month: "2-digit", day: "2-digit" });
  const weekday = (t: number, zone = tz) => dateParts(t, zone, { weekday: "short" });
  let line = `Next: ${dayWord(new Date(first).toISOString(), tz, now)} at ${clockAt(first, tz)}`;
  if (localZone !== tz) {
    const otherDay = dateParts(first, localZone, { year: "numeric", month: "2-digit", day: "2-digit" }) !== day(first);
    line += ` ${zoneWords(tz)} (${otherDay ? `${weekday(first, localZone)} ` : ""}${clockAt(first, localZone)} your time)`;
  }
  const later = rest.slice(0, 2);
  if (!later.length) return line;
  const sameClock = later.every((t) => clockAt(t, tz) === clockAt(first, tz));
  const words = later.map((t, i) => {
    const prev = i ? later[i - 1] : first;
    if (!sameClock) return day(t) === day(prev) ? clockAt(t, tz) : `${weekday(t)} ${clockAt(t, tz)}`;
    return t - first <= WEEK_MS ? weekday(t) : dateParts(t, tz, { month: "short", day: "numeric" });
  });
  return `${line}, then ${words.join(", ")}`;
}

const pad2 = (n: number) => String(n).padStart(2, "0");

/** "09:30" (or "09:30:00") → "9:30 AM". */
export function clockLabel(hhmm: string): string {
  const [h, m] = hhmm.split(":").map(Number);
  if (!Number.isFinite(h) || !Number.isFinite(m)) return hhmm;
  return `${h % 12 === 0 ? 12 : h % 12}:${pad2(m)} ${h < 12 ? "AM" : "PM"}`;
}

/** Typed time text without spaces or dots, with "a.m." as "am": "9:30 AM" → "9:30am". */
function squeeze(text: string): string {
  return text.trim().toLowerCase().replace(/\s+/g, "").replace(/([ap])\.?m\.?$/, "$1m").replace(/\./g, ":");
}

const TYPED_RE = /^(\d{1,2}):?(\d{2})?(am|pm|a|p)?$/;

/** An hour typed without AM or PM, read as a work hour: 7 to 11 in the morning, 12 to 6 in the afternoon. */
const likelyHour = (h: number) => (h >= 7 && h <= 11 ? h : h === 12 ? 12 : h + 12);

/**
 * A typed time as "HH:MM": "9:30 am", "9.30pm", "930", "21:30", "9p", "noon"; null when it isn't
 * one. A bare 1 to 12 is read as a work hour ("3" is 3 PM); a leading zero keeps it as written.
 */
export function parseClock(text: string): string | null {
  const s = squeeze(text);
  if (s === "noon") return "12:00";
  if (s === "midnight") return "00:00";
  const m = TYPED_RE.exec(s);
  if (!m) return null;
  let hour = Number(m[1]);
  const minute = m[2] ? Number(m[2]) : 0;
  const meridiem = m[3]?.charAt(0);
  if (minute > 59) return null;
  if (meridiem) {
    if (hour < 1 || hour > 12) return null;
    hour = (hour % 12) + (meridiem === "p" ? 12 : 0);
  } else if (hour > 23) return null;
  else if (hour >= 1 && hour <= 12 && !m[1].startsWith("0")) hour = likelyHour(hour);
  return `${pad2(hour)}:${pad2(minute)}`;
}

/** What the time field suggests before anything is typed. */
const USUAL_TIMES = ["08:00", "09:00", "10:00", "12:00", "15:00", "17:00"];
const PARTIAL_RE = /^(\d{1,2})(?::?(\d{1,2}))?(am|pm|a|p)?$/;

/**
 * Times to offer for what is typed, at most four: "9" → 9:00 AM, 9:30 AM, 9:00 PM, 9:30 PM (the
 * likelier half of the day first). Nothing typed, or the current time's own label, offers the
 * usual times with `current` among them.
 */
export function clockSuggestions(text: string, current: string): string[] {
  const s = squeeze(text);
  if (!s || s === squeeze(clockLabel(current))) {
    const now = /^\d{2}:\d{2}/.test(current) ? current.slice(0, 5) : "";
    return [...new Set([...USUAL_TIMES, ...(now ? [now] : [])])].sort();
  }
  const exact = parseClock(text);
  const only = exact ? [exact] : [];
  const m = PARTIAL_RE.exec(s);
  if (!m) return only;
  const hour = Number(m[1]);
  const minutes = m[2] === undefined ? [0, 30] : m[2].length === 2 ? [Number(m[2])] : [Number(m[2]) * 10];
  const meridiem = m[3]?.charAt(0);
  let hours: number[];
  if (hour > 23 || minutes.some((n) => n > 59)) return only;
  if (meridiem) {
    if (hour < 1 || hour > 12) return only;
    hours = [(hour % 12) + (meridiem === "p" ? 12 : 0)];
  } else if (hour === 0 || hour > 12 || m[1].startsWith("0")) hours = [hour];
  else {
    const likely = likelyHour(hour);
    hours = [likely, likely >= 12 ? likely - 12 : likely + 12];
  }
  const out = hours.flatMap((h) => minutes.map((min) => `${pad2(h)}:${pad2(min)}`));
  return [...new Set(exact && !out.includes(exact) ? [exact, ...out] : out)].slice(0, 4);
}

/**
 * Saves an edit: only the fields that changed, against the version the form was opened at, so a
 * job someone else changed meanwhile is refused (409) instead of overwritten. Null when nothing changed.
 */
export async function saveEdit(api: Pick<PortalApi, "updateSchedule">, job: Schedule, form: ScheduleForm): Promise<Schedule | null> {
  const changes = changesFromForm(job, named(form));
  return Object.keys(changes).length ? api.updateSchedule(job.id, changes, job.version) : null;
}
