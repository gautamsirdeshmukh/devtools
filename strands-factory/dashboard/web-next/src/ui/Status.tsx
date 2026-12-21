/**
 * Status marks and pills: a small round mark per status, and a pill with the mark and a label.
 * Every status has a visible label or an accessible name, never color alone.
 */
import { IconCheck, IconLoader2, IconQuestionMark, IconX, IconPoint } from "@tabler/icons-react";
import classes from "./ui.module.css";

export type Status = "needs" | "failed" | "running" | "done" | "none";

const ICON = { needs: IconQuestionMark, failed: IconX, running: IconLoader2, done: IconCheck, none: IconPoint } as const;
const LABEL: Record<Status, string> = {
  needs: "Needs you",
  failed: "Failed",
  running: "Running",
  done: "Done",
  none: "No activity",
};

export function StatusMark({ status, label }: { status: Status; label?: string }) {
  const Icon = ICON[status];
  return (
    <span className={`${classes.mark} ${classes[`st_${status}`]}`} role="img" aria-label={label ?? LABEL[status]}>
      <Icon size={11} stroke={2.6} className={status === "running" ? classes.spin : undefined} />
    </span>
  );
}

export function StatusPill({ status, children }: { status: Status | "plain"; children: string }) {
  if (status === "plain") return <span className={`${classes.pill} ${classes.pill_plain}`}>{children}</span>;
  const Icon = ICON[status];
  return (
    <span className={`${classes.pill} ${classes[`pill_${status}`]}`}>
      <Icon size={11} stroke={2.6} className={status === "running" ? classes.spin : undefined} aria-hidden />
      {children}
    </span>
  );
}

/** A small amber count (Needs you). */
export function Count({ n, label }: { n: number; label?: string }) {
  return (
    <span className={classes.count} aria-label={label ?? `${n} need you`}>
      {n}
    </span>
  );
}
