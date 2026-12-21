/**
 * Light, dark or the system's choice. The choice persists in localStorage; the resolved scheme is
 * written to `<html data-color-scheme>` (the tokens key on it) and to `color-scheme` (so native
 * controls and CSS `light-dark()` follow). Apply it before the first render to avoid a flash.
 */
import { useSyncExternalStore } from "react";

export type ColorScheme = "light" | "dark" | "auto";
export type ResolvedScheme = "light" | "dark";

// The key earlier portal builds stored the choice under, so a saved choice survives the update.
const STORAGE_KEY = "mantine-color-scheme-value";
const listeners = new Set<() => void>();

function readChoice(): ColorScheme {
  try {
    const v = localStorage.getItem(STORAGE_KEY);
    return v === "light" || v === "dark" || v === "auto" ? v : "auto";
  } catch {
    return "auto";
  }
}

function systemScheme(): ResolvedScheme {
  return typeof matchMedia === "function" && matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

let choice: ColorScheme = typeof window === "undefined" ? "auto" : readChoice();

export function resolveScheme(c: ColorScheme, system: ResolvedScheme): ResolvedScheme {
  return c === "auto" ? system : c;
}

function apply(): void {
  if (typeof document === "undefined") return;
  const resolved = resolveScheme(choice, systemScheme());
  document.documentElement.dataset.colorScheme = resolved;
  document.documentElement.style.colorScheme = resolved;
}

function notify(): void {
  apply();
  listeners.forEach((l) => l());
}

/** Write the current scheme to the document and follow the system while the choice is "auto". */
export function initColorScheme(): void {
  apply();
  if (typeof matchMedia === "function") {
    matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => {
      if (choice === "auto") notify();
    });
  }
  window.addEventListener("storage", (e) => {
    if (e.key === STORAGE_KEY) {
      choice = readChoice();
      notify();
    }
  });
}

export function setColorScheme(next: ColorScheme): void {
  choice = next;
  try {
    localStorage.setItem(STORAGE_KEY, next);
  } catch {
    // Storage unavailable: the choice holds for this tab only.
  }
  notify();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** The saved choice and the scheme in use. */
export function useColorScheme(): { colorScheme: ColorScheme; resolved: ResolvedScheme; setColorScheme: (c: ColorScheme) => void } {
  const colorScheme = useSyncExternalStore(subscribe, () => choice, () => "auto" as ColorScheme);
  const resolved = useSyncExternalStore(
    subscribe,
    () => resolveScheme(choice, systemScheme()),
    () => "light" as ResolvedScheme,
  );
  return { colorScheme, resolved, setColorScheme };
}
