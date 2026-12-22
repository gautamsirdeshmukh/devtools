/** Layout pieces the Settings panels share: a titled group, its rows, a notice and a "Saved" note. */
import { useEffect, useId, useState, type ReactNode } from "react";
import { IconAlertTriangle, IconCheck, IconInfoCircle } from "@tabler/icons-react";
import { Card } from "../../ui";
import s from "./settings.module.css";

/**
 * A small heading (with an optional action at its right, and one line under it) over a card of
 * rows. `bare` leaves out the card, for content that brings its own cards.
 */
export function Group({
  title,
  hint,
  action,
  bare,
  children,
}: {
  title?: string;
  hint?: string;
  action?: ReactNode;
  bare?: boolean;
  children: ReactNode;
}) {
  const id = useId();
  return (
    <section className={s.group} aria-labelledby={title ? id : undefined}>
      {title ? (
        <div className={s.groupHead}>
          <h3 id={id}>{title}</h3>
          {action}
        </div>
      ) : null}
      {hint ? <p className={s.groupHint}>{hint}</p> : null}
      {bare ? children : <Card padded={false}>{children}</Card>}
    </section>
  );
}

/**
 * One line of a card: an optional leading mark, a title with a second line, and controls at the
 * end. `stack` moves the controls under the text on phones.
 */
export function Row({
  lead,
  title,
  sub,
  end,
  stack,
}: {
  lead?: ReactNode;
  title: ReactNode;
  sub?: ReactNode;
  end?: ReactNode;
  stack?: boolean;
}) {
  return (
    <div className={`${s.row} ${stack ? s.stack : ""}`}>
      {lead}
      <div className={s.rowText}>
        <div className={s.rowTitle}>{title}</div>
        {sub ? <p className={s.rowSub}>{sub}</p> : null}
      </div>
      {end ? <div className={s.rowEnd}>{end}</div> : null}
    </div>
  );
}

/** The title line of a block: a name with an optional action at its right, and one line under it. */
export function BlockHead({ title, sub, action }: { title: string; sub?: string; action?: ReactNode }) {
  return (
    <div className={s.blockHead}>
      <div className={s.rowText}>
        <div className={s.rowTitle}>{title}</div>
        {sub ? <p className={s.rowSub}>{sub}</p> : null}
      </div>
      {action}
    </div>
  );
}

/** A card section that holds a form or other full-width content. */
export function Block({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={`${s.block} ${className ?? ""}`}>{children}</div>;
}

/** A line above a panel's cards: something to know (`info`) or to fix (`needs`). */
export function Notice({ tone, title, children }: { tone: "info" | "needs"; title: string; children?: ReactNode }) {
  const Icon = tone === "needs" ? IconAlertTriangle : IconInfoCircle;
  return (
    <div className={`${s.notice} ${tone === "needs" ? s.noticeNeeds : ""}`} role={tone === "needs" ? "alert" : undefined}>
      <Icon size={17} stroke={1.8} aria-hidden />
      <div>
        <b>{title}</b>
        {children ? <p>{children}</p> : null}
      </div>
    </div>
  );
}

/** True for a moment after `flash()`; reading it shows a "Saved" note. */
export function useSavedFlash(): [boolean, () => void] {
  const [at, setAt] = useState(0);
  useEffect(() => {
    if (!at) return;
    const t = setTimeout(() => setAt(0), 2400);
    return () => clearTimeout(t);
  }, [at]);
  return [at > 0, () => setAt(Date.now())];
}

/** A polite live region that says "Saved" while `shown`. */
export function SavedNote({ shown }: { shown: boolean }) {
  return (
    <span className={s.saved} role="status">
      {shown ? (
        <>
          <IconCheck size={14} stroke={2.4} aria-hidden />
          Saved
        </>
      ) : null}
    </span>
  );
}
