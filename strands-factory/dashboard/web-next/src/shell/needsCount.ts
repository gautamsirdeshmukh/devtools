/**
 * How many Needs-you items are open, for the sidebar and tab-bar badges. The Overview's data
 * layer publishes it; the shell only reads it. `null` means not loaded yet (no badge).
 */
import { useSyncExternalStore } from "react";

let count: number | null = null;
const listeners = new Set<() => void>();

export function setNeedsCount(next: number | null): void {
  if (next === count) return;
  count = next;
  listeners.forEach((l) => l());
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useNeedsCount(): number | null {
  return useSyncExternalStore(subscribe, () => count, () => null);
}
