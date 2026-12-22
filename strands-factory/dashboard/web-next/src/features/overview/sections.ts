/**
 * The Overview's three sections (Needs you, Working on, Done today): the rail's caps and the phone's
 * section switch, kept in the URL as `?section=`. No React.
 */
import type { Activity } from "./data";

export type Section = "needs" | "working" | "done";

export const SECTIONS: readonly Section[] = ["needs", "working", "done"];

/** Rows the rail shows; the rest are a tap away under All tasks. */
export const RAIL_WORKING_MAX = 3;
export const RAIL_DONE_MAX = 6;

/** A `?section=` value, with anything unknown back at Needs you. */
export function parseSection(value: string | null | undefined): Section {
  return SECTIONS.find((s) => s === value) ?? "needs";
}

/** The rail's rows: the newest working and done rows, capped. */
export function railRows(activity: Activity): Activity {
  return { working: activity.working.slice(0, RAIL_WORKING_MAX), done: activity.done.slice(0, RAIL_DONE_MAX) };
}

/** The search params with one key set, or removed at its default, keeping the others. */
export function withParam(params: URLSearchParams, key: string, value: string, fallback: string): URLSearchParams {
  const next = new URLSearchParams(params);
  if (value === fallback) next.delete(key);
  else next.set(key, value);
  return next;
}
