/** Layout pieces shared by the Settings sections: a titled card, its rows and a "Saved" note. */
import { useEffect, useId, useState, type ReactNode } from "react";
import { IconCheck } from "@tabler/icons-react";
import { Card } from "../../ui";
import s from "./settings.module.css";

/** A short title and one-line description above a card of rows. */
export function SettingsSection({ title, description, children }: { title: string; description: string; children: ReactNode }) {
  const id = useId();
  return (
    <section className={s.section} aria-labelledby={id}>
      <div className={s.sectionHead}>
        <h2 id={id}>{title}</h2>
        <p>{description}</p>
      </div>
      <Card padded={false}>{children}</Card>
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

/** A card section that holds a form or other full-width content. */
export function Block({ children }: { children: ReactNode }) {
  return <div className={s.block}>{children}</div>;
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
