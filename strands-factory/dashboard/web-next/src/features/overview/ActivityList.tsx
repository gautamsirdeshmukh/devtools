/** A compact list of conversations (Working on, Done today); a row opens that chat. */
import { useState } from "react";
import { Link } from "react-router-dom";
import { relTime } from "../../lib/format";
import { sessionLink } from "../../lib/links";
import { StatusMark } from "../../ui";
import type { ActivityRow } from "./data";
import classes from "./Overview.module.css";

/** Rows shown before "Show more". */
export const ACTIVITY_LIMIT = 5;

export function ActivityList({ rows, status }: { rows: readonly ActivityRow[]; status: "running" | "done" }) {
  const [all, setAll] = useState(false);
  const shown = all ? rows : rows.slice(0, ACTIVITY_LIMIT);
  const more = rows.length - shown.length;
  return (
    <>
      <ul className={classes.list}>
        {shown.map((r) => (
          <li key={r.key}>
            <Link to={sessionLink(r.sessionId)} className={classes.row}>
              <StatusMark status={status} label={status === "running" ? "Working" : "Done"} />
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
      {more > 0 ? (
        <button type="button" className={classes.more} onClick={() => setAll(true)}>
          Show {more} more
        </button>
      ) : null}
    </>
  );
}

export function ActivitySkeleton() {
  return (
    <div className={classes.list} aria-hidden>
      {[0, 1].map((i) => (
        <div key={i} className={classes.row}>
          <span className={classes.bone} style={{ width: 16, height: 16, borderRadius: "50%" }} />
          <span className={classes.rowText}>
            <span className={classes.bone} style={{ width: i ? "40%" : "55%", height: 13 }} />
            <span className={classes.bone} style={{ width: i ? "30%" : "45%", height: 11, marginTop: 7 }} />
          </span>
          <span />
        </div>
      ))}
    </div>
  );
}
