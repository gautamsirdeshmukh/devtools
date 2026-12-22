/**
 * The Overview's rail: what Strandly is working on (a card per task with its latest line, progress
 * when the task reports it, and room for a thumbnail) and what it finished today (compact rows).
 * Each opens that task.
 */
import type { ReactNode } from "react";
import { Link } from "react-router-dom";
import { IconCheck } from "@tabler/icons-react";
import { relTime, relTimeAgo } from "../../lib/format";
import { sessionLink } from "../../lib/links";
import { Frog, personality } from "../../ui";
import type { ActivityRow } from "./data";
import classes from "./Rail.module.css";

function Progress({ done, total }: { done: number; total: number }) {
  const pct = total > 0 ? Math.min(100, Math.max(0, (done / total) * 100)) : 0;
  return (
    <>
      <span className={classes.bar} aria-hidden>
        <i style={{ width: `${pct}%` }} />
      </span>
      <span>
        {done} of {total}
      </span>
      <span aria-hidden>·</span>
    </>
  );
}

export function WorkCard({ row, thumb }: { row: ActivityRow; thumb?: ReactNode }) {
  const voice = personality(row.personality);
  const steps = row.progress ? `, ${row.progress.done} of ${row.progress.total} steps` : "";
  return (
    <Link
      to={sessionLink(row.sessionId)}
      className={`${classes.work} ${thumb ? classes.withThumb : ""}`}
      aria-label={[`${row.title}, working${steps}`, row.fact, relTimeAgo(row.at)].filter(Boolean).join(", ")}
    >
      <span className={classes.workText}>
        <span className={classes.workTop}>
          <Frog size={18} color={voice.color} />
          <b>{row.title}</b>
        </span>
        <span className={classes.step}>
          <span className={classes.spin} aria-hidden />
          <span className={classes.stepText}>{row.fact || "Working"}</span>
          {row.progress ? null : <time dateTime={row.at}>{relTime(row.at)}</time>}
        </span>
        {row.progress ? (
          <span className={classes.meta}>
            <Progress done={row.progress.done} total={row.progress.total} />
            <time dateTime={row.at}>{relTime(row.at)}</time>
          </span>
        ) : null}
      </span>
      {thumb ? <span className={classes.thumb}>{thumb}</span> : null}
    </Link>
  );
}

export function DoneList({ rows }: { rows: readonly ActivityRow[] }) {
  return (
    <ul className={classes.list}>
      {rows.map((r) => (
        <li key={r.key}>
          <Link to={sessionLink(r.sessionId)} className={classes.row} aria-label={[`${r.title}, done`, r.fact, relTimeAgo(r.at)].filter(Boolean).join(", ")}>
            <span className={classes.check} aria-hidden>
              <IconCheck size={14} stroke={2.4} />
            </span>
            <span className={classes.rowText}>
              <b>{r.title}</b>
              {r.fact ? <small>{r.fact}</small> : null}
            </span>
            <time className={classes.time} dateTime={r.at}>
              {relTime(r.at)}
            </time>
          </Link>
        </li>
      ))}
    </ul>
  );
}

export function WorkSkeleton() {
  return (
    <div aria-hidden>
      {[0, 1].map((i) => (
        <div key={i} className={classes.work}>
          <span className={classes.workText}>
            <span className={classes.bone} style={{ width: i ? "50%" : "65%", height: 13 }} />
            <span className={classes.bone} style={{ width: i ? "40%" : "55%", height: 11, marginTop: 9 }} />
            <span className={classes.bone} style={{ width: "25%", height: 9, marginTop: 9 }} />
          </span>
        </div>
      ))}
    </div>
  );
}

export function DoneSkeleton() {
  return (
    <div className={classes.list} aria-hidden>
      {[0, 1, 2].map((i) => (
        <div key={i} className={classes.row}>
          <span className={classes.bone} style={{ width: 14, height: 14, borderRadius: "50%" }} />
          <span className={classes.rowText}>
            <span className={classes.bone} style={{ width: i % 2 ? "50%" : "70%", height: 12 }} />
            <span className={classes.bone} style={{ width: i % 2 ? "35%" : "55%", height: 10, marginTop: 6 }} />
          </span>
          <span />
        </div>
      ))}
    </div>
  );
}
