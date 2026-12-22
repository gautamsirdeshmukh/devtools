/**
 * The session list's remembered choices, kept in the browser: its filter, and which groups are
 * collapsed. The sidebar and the Chats page read the same values, so a choice in one shows in both.
 */
import { useSyncExternalStore } from "react";
import { parseFilter, type SessionFilter } from "./chatList";

const FILTER_KEY = "strandly.sessions.filter";
const COLLAPSED_KEY = "strandly.chats.collapsed";

const listeners = new Set<() => void>();

function read(key: string): unknown {
  try {
    return JSON.parse(localStorage.getItem(key) ?? "null");
  } catch {
    return null;
  }
}

function write(key: string, value: unknown): void {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // storage unavailable: the choice holds for this page only
  }
}

let filter: SessionFilter = parseFilter(read(FILTER_KEY));

let collapsed: ReadonlySet<string> = (() => {
  const stored = read(COLLAPSED_KEY);
  return new Set(Array.isArray(stored) ? stored.filter((id): id is string => typeof id === "string") : []);
})();

function emit(): void {
  listeners.forEach((l) => l());
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function setFilter(change: Partial<SessionFilter>): void {
  const next = { ...filter, ...change };
  if (next.show === filter.show && next.source === filter.source) return;
  filter = next;
  write(FILTER_KEY, next);
  emit();
}

/** Collapse some groups and expand others, leaving every group not named as it was. */
export function updateCollapsed(collapse: Iterable<string>, expand: Iterable<string>): void {
  const next = new Set(collapsed);
  for (const id of collapse) next.add(id);
  for (const id of expand) next.delete(id);
  if (next.size === collapsed.size && [...next].every((id) => collapsed.has(id))) return;
  collapsed = next;
  write(COLLAPSED_KEY, [...next]);
  emit();
}

export function useFilter(): SessionFilter {
  return useSyncExternalStore(
    subscribe,
    () => filter,
    () => filter,
  );
}

export function useCollapsed(): ReadonlySet<string> {
  return useSyncExternalStore(
    subscribe,
    () => collapsed,
    () => collapsed,
  );
}
