/**
 * App-wide toasts: short messages in the corner (above the tab bar on phones), announced to
 * screen readers. `showToast` works from anywhere, including before the Toaster mounts.
 */
import { useSyncExternalStore, type ReactNode } from "react";
import { IconX } from "@tabler/icons-react";
import classes from "./Toast.module.css";

export interface Toast {
  id: string;
  message: ReactNode;
  tone?: "info" | "warning" | "danger";
  /** Milliseconds before it hides; `null` stays until dismissed. */
  timeout?: number | null;
  action?: { label: string; onPress: () => void };
}

let toasts: Toast[] = [];
const listeners = new Set<() => void>();
const timers = new Map<string, ReturnType<typeof setTimeout>>();

function emit() {
  listeners.forEach((l) => l());
}

export function dismissToast(id: string): void {
  toasts = toasts.filter((t) => t.id !== id);
  const timer = timers.get(id);
  if (timer) clearTimeout(timer);
  timers.delete(id);
  emit();
}

/** Show (or replace, by id) a toast. */
export function showToast(toast: Toast): void {
  toasts = [...toasts.filter((t) => t.id !== toast.id), toast];
  const timeout = toast.timeout === undefined ? 5000 : toast.timeout;
  const prior = timers.get(toast.id);
  if (prior) clearTimeout(prior);
  if (timeout !== null) timers.set(toast.id, setTimeout(() => dismissToast(toast.id), timeout));
  emit();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function Toaster() {
  const list = useSyncExternalStore(subscribe, () => toasts, () => toasts);
  return (
    <div className={classes.region} role="status" aria-live="polite">
      {list.map((t) => (
        <div key={t.id} className={`${classes.toast} ${t.tone ? classes[t.tone] : ""}`}>
          <div className={classes.message}>{t.message}</div>
          {t.action ? (
            <button type="button" className={classes.action} onClick={t.action.onPress}>
              {t.action.label}
            </button>
          ) : null}
          <button type="button" className={classes.close} aria-label="Dismiss" onClick={() => dismissToast(t.id)}>
            <IconX size={15} stroke={1.8} />
          </button>
        </div>
      ))}
    </div>
  );
}
