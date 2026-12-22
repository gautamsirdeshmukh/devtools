/**
 * What the schedule form derives from a draft, kept pure: the name a job gets when none is typed,
 * which field a server error belongs to, what an edit changes in words, the preview's run rows,
 * and saving an edit against the version the form was opened at.
 */
import type { NotifyTarget, PortalApi, Schedule } from "../../api/types";
import { whenParts } from "./runs";
import { changesFromForm, endDateFromExpiry, githubRef, isSlackDm, specFromForm, type ScheduleForm } from "./schedule";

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

/** Where the form shows a server error: a field, the When row (`expression`), or only the summary (null). */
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

export const CONVERSATION_WORDS: Record<string, string> = { daily: "One per day", "per-run": "One per run", single: "One forever" };

/** Where results go, in a word or two. */
export function destinationWords(notify: NotifyTarget | null | undefined): string {
  if (!notify || isSlackDm(notify)) return "In Strandly";
  if (notify.kind === "github") return githubRef(notify.url ?? "") ?? "GitHub";
  return notify.thread_ts ? "Home-channel thread" : "Home channel";
}

function dayWords(date: string): string {
  if (!date) return "Latest allowed";
  const d = new Date(`${date}T12:00:00Z`);
  return Number.isNaN(d.getTime()) ? date : d.toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric", timeZone: "UTC" });
}

const unlead = (lead: string) => lead.replace(/( at|,)$/, "");

/** What saving `form` changes on `job`, in words, in the order the form shows them. */
export function editChanges(job: Schedule, form: ScheduleForm): ChangeRow[] {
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
  if ("notify" in changes) rows.push({ label: "Results", from: destinationWords(job.notify), to: destinationWords(spec.notify) });
  if ("skill" in changes) rows.push({ label: "Skill", from: job.skill ?? "None", to: spec.skill ?? "None" });
  if ("session_mode" in changes)
    rows.push({ label: "Conversation", from: CONVERSATION_WORDS[job.session_mode] ?? job.session_mode, to: CONVERSATION_WORDS[form.sessionMode] ?? form.sessionMode });
  if ("expires_at" in changes) rows.push({ label: "Ends", from: dayWords(endDateFromExpiry(job.expires_at, job.timezone)), to: dayWords(form.endDate) });
  if ("name" in changes) rows.push({ label: "Name", from: job.name, to: spec.name });
  return rows;
}

function parts(t: number, tz: string): { day: string; time: string } {
  const fmt = (zone: string) => ({
    day: new Date(t).toLocaleDateString("en-US", { weekday: "short", month: "short", day: "numeric", timeZone: zone }),
    time: new Date(t).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit", timeZone: zone }),
  });
  try {
    return fmt(tz);
  } catch {
    return fmt("UTC");
  }
}

/** One upcoming run in the preview: its day and time in the job's zone, and the viewer's time when that zone differs. */
export interface RunRow {
  key: string;
  day: string;
  time: string;
  /** "7:00 AM", or "Thu 1:00 AM" when the viewer's day differs. */
  local?: string;
}

export function runRows(nextRuns: string[], tz: string, localZone: string): RunRow[] {
  return nextRuns.flatMap((iso) => {
    const t = Date.parse(iso);
    if (!Number.isFinite(t)) return [];
    const there = parts(t, tz);
    if (localZone === tz) return [{ key: iso, ...there }];
    const here = parts(t, localZone);
    return [{ key: iso, ...there, local: here.day === there.day ? here.time : `${here.day.slice(0, 3)} ${here.time}` }];
  });
}

/**
 * Saves an edit: only the fields that changed, against the version the form was opened at, so a
 * job someone else changed meanwhile is refused (409) instead of overwritten. Null when nothing changed.
 */
export async function saveEdit(api: Pick<PortalApi, "updateSchedule">, job: Schedule, form: ScheduleForm): Promise<Schedule | null> {
  const changes = changesFromForm(job, named(form));
  return Object.keys(changes).length ? api.updateSchedule(job.id, changes, job.version) : null;
}
