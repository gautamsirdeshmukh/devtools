/**
 * Small pieces the schedules screens share: the back link, section headings, inline notices, the
 * confirm sheet, a row switch with a phone-sized target, and loading placeholders.
 */
import { useEffect, useState, type ReactNode } from "react";
import { Link, useLocation, useNavigate, type To } from "react-router-dom";
import { IconChevronLeft, IconX } from "@tabler/icons-react";
import { hasHistory } from "../../lib/useBack";
import { Button, IconButton, Sheet, StatusMark, Switch } from "../../ui";
import type { Tone } from "./schedule";
import classes from "./schedules.module.css";

/** Back to where the user came from when that is in the app, else to `to`. */
export function BackLink({ to, children }: { to: string; children: ReactNode }) {
  const navigate = useNavigate();
  return (
    <Link
      to={to}
      className={classes.back}
      onClick={(e) => {
        if (e.metaKey || e.ctrlKey || e.shiftKey || !hasHistory(window.history.state)) return;
        e.preventDefault();
        navigate(-1);
      }}
    >
      <IconChevronLeft size={16} stroke={1.8} aria-hidden />
      {children}
    </Link>
  );
}

/** A titled block of a page. */
export function Section({ title, hint, children }: { title: string; hint?: ReactNode; children: ReactNode }) {
  return (
    <section className={classes.section} aria-label={title}>
      <h2 className={classes.sectionTitle}>{title}</h2>
      {hint ? <p className={classes.hint}>{hint}</p> : null}
      {children}
    </section>
  );
}

/** An inline message: what happened, why, and the one thing to do about it. */
export function Notice({
  tone,
  title,
  children,
  action,
  onDismiss,
}: {
  tone: Tone["status"];
  title: ReactNode;
  children?: ReactNode;
  action?: ReactNode;
  onDismiss?: () => void;
}) {
  const urgent = tone === "failed" || tone === "needs";
  return (
    <div className={classes.notice} role={urgent ? "alert" : "status"}>
      <StatusMark status={tone} />
      <div className={classes.noticeText}>
        <b>{title}</b>
        {children ? <small>{children}</small> : null}
      </div>
      <div className={classes.noticeEnd}>
        {action}
        {onDismiss ? (
          <IconButton label="Dismiss" onPress={onDismiss} className={classes.touchIcon}>
            <IconX size={16} stroke={1.8} />
          </IconButton>
        ) : null}
      </div>
    </div>
  );
}

/** A router link that looks like a secondary button ("Open chat"). */
export function LinkButton({ to, children }: { to: To; children: ReactNode }) {
  return (
    <Link to={to} className={classes.linkButton}>
      {children}
    </Link>
  );
}

export interface Confirmation {
  title: string;
  body: ReactNode;
  label: string;
  danger?: boolean;
  run: () => Promise<void>;
}

/** Asks before a delete, cancel or revert; the action runs from the sheet and closes it on success. */
export function ConfirmSheet({
  confirm,
  busy,
  onClose,
  onConfirm,
}: {
  confirm: Confirmation | null;
  busy: boolean;
  onClose: () => void;
  onConfirm: (c: Confirmation) => void;
}) {
  // Keep the last confirmation while the sheet animates closed.
  const [shown, setShown] = useState(confirm);
  useEffect(() => {
    if (confirm) setShown(confirm);
  }, [confirm]);
  return (
    <Sheet isOpen={confirm !== null} onOpenChange={(open) => (!open && !busy ? onClose() : undefined)} title={shown?.title ?? ""}>
      <p className={classes.sheetBody}>{shown?.body}</p>
      <div className={classes.sheetActions}>
        {/* Focus starts on Cancel so Enter never confirms a destructive action by accident. */}
        <Button variant="secondary" onPress={onClose} isDisabled={busy} autoFocus>
          Cancel
        </Button>
        <Button
          variant="primary"
          className={shown?.danger ? classes.danger : undefined}
          onPress={() => confirm && onConfirm(confirm)}
          isDisabled={busy}
        >
          {shown?.label}
        </Button>
      </div>
    </Sheet>
  );
}

/** The enabled switch with a target big enough for a thumb; `label` names it for screen readers. */
export function RowSwitch({
  label,
  isSelected,
  onChange,
  isDisabled,
}: {
  label: string;
  isSelected: boolean;
  onChange: (on: boolean) => void;
  isDisabled?: boolean;
}) {
  return (
    <span className={classes.switchHit}>
      <Switch isSelected={isSelected} onChange={onChange} isDisabled={isDisabled}>
        <span className={classes.srOnly}>{label}</span>
      </Switch>
    </span>
  );
}

/** Grey bars where rows will be, so the page keeps its shape while it loads. */
export function SkeletonRows({ rows = 3, label }: { rows?: number; label: string }) {
  return (
    <div className={classes.skeleton} role="status" aria-label={label}>
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className={classes.skeletonRow} aria-hidden>
          <span style={{ width: `${46 - i * 7}%` }} />
          <span style={{ width: `${30 + i * 5}%` }} />
        </div>
      ))}
    </div>
  );
}

/** A one-shot message carried in navigation state ("Schedule created"), read once then cleared. */
export interface Flash {
  tone: Tone["status"];
  title: string;
  detail?: string;
  link?: { to: string; label: string };
}

export function useFlash(): [Flash | null, (f: Flash | null) => void] {
  const location = useLocation();
  const navigate = useNavigate();
  const carried = (location.state as { flash?: Flash } | null)?.flash ?? null;
  const [flash, setFlash] = useState<Flash | null>(carried);
  useEffect(() => {
    if (!carried) return;
    setFlash(carried);
    // Clear it from history so a reload or Back doesn't show it again.
    navigate({ pathname: location.pathname, search: location.search }, { replace: true, state: null });
  }, [carried, location.pathname, location.search, navigate]);
  return [flash, setFlash];
}
