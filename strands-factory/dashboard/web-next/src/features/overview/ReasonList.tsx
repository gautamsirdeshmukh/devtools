/**
 * Every open issue and PR with one reason, newest first: a row opens the item's page, and Ask
 * Strandly opens the item's own conversation.
 */
import { useCallback } from "react";
import { Link, useNavigate } from "react-router-dom";
import { IconCircleDot, IconExternalLink, IconGitPullRequest, IconGitPullRequestDraft } from "@tabler/icons-react";
import { relTime, relTimeAgo } from "../../lib/format";
import { itemLink, itemSessionLink } from "../../lib/links";
import { Button, Frog, StatusMark } from "../../ui";
import { ciMark, personKind } from "../pulls/view";
import { REASON_META, REASONS, type Reason, type ReasonRow } from "./buckets";
import { shortRef } from "./data";
import ov from "./Overview.module.css";
import classes from "./Reasons.module.css";

function Author({ login, viewer }: { login: string | null; viewer: string | null }) {
  if (!login) return null;
  const kind = personKind(login, viewer);
  return (
    <span className={classes.by}>
      by {kind === "agent" ? <Frog size={13} /> : null}
      {kind === "agent" ? "Strandly" : kind === "you" ? "you" : login}
    </span>
  );
}

function Row({ row, reason, viewer, onAsk }: { row: ReasonRow; reason: Reason; viewer: string | null; onAsk: (row: ReasonRow) => void }) {
  const Icon = row.kind === "issue" ? IconCircleDot : row.isDraft ? IconGitPullRequestDraft : IconGitPullRequest;
  const kindLabel = row.kind === "issue" ? "Issue" : row.isDraft ? "Draft pull request" : "Pull request";
  const mark = row.ci ? ciMark(row.ci) : null;
  const also = REASONS.filter((r) => r !== reason && row.reasons.has(r));
  const updated = new Date(row.updatedAt).toLocaleString();
  return (
    <li className={classes.item}>
      <span className={classes.kind} role="img" aria-label={kindLabel} title={kindLabel}>
        <Icon size={18} stroke={1.8} />
      </span>
      <div className={classes.body}>
        <Link to={itemLink(row.repo, row.kind, row.number, row.url)} className={classes.title}>
          {row.title}
        </Link>
        <div className={classes.meta}>
          <span className={classes.ref}>
            {shortRef(row.repo, row.number)}
            {mark ? (
              <span className={classes.ci} title={mark.label}>
                <StatusMark status={mark.status} label={mark.label} />
              </span>
            ) : null}
          </span>
          <Author login={row.author} viewer={viewer} />
          <time className={classes.metaTime} dateTime={row.updatedAt} title={updated}>
            {relTimeAgo(row.updatedAt)}
          </time>
          {row.isDraft ? <span className={classes.tag}>Draft</span> : null}
          {also.map((r) => (
            <span key={r} className={classes.tag}>
              {REASON_META[r].label}
            </span>
          ))}
        </div>
      </div>
      <div className={classes.end}>
        <time className={classes.time} dateTime={row.updatedAt} title={updated}>
          {relTime(row.updatedAt)}
        </time>
        <Button variant="ghost" size="sm" className={classes.ask} icon={<Frog size={16} />} onPress={() => onAsk(row)} aria-label={`Ask Strandly about ${row.title}`}>
          <span className={classes.askText}>Ask Strandly</span>
        </Button>
      </div>
    </li>
  );
}

export function ReasonList({
  reason,
  rows,
  total,
  viewer,
  moreHref,
}: {
  reason: Reason;
  /** This reason's rows, newest first. */
  rows: readonly ReasonRow[];
  /** Every match on GitHub; more than `rows` when the first page was full. */
  total: number;
  viewer: string | null;
  /** The same search on github.com. */
  moreHref: string;
}) {
  const navigate = useNavigate();
  const ask = useCallback(
    (row: ReasonRow) => navigate(itemSessionLink(row.repo, row.kind, row.number), { state: { viewing: { type: row.kind, repo: row.repo, number: row.number, url: row.url } } }),
    [navigate],
  );
  if (!rows.length) return <p className={ov.quiet}>{REASON_META[reason].empty}</p>;
  return (
    <>
      <ul className={ov.list}>
        {rows.map((row) => (
          <Row key={row.key} row={row} reason={reason} viewer={viewer} onAsk={ask} />
        ))}
      </ul>
      {total > rows.length ? (
        <a className={`${ov.note} ${classes.more}`} href={moreHref} target="_blank" rel="noopener noreferrer">
          <IconExternalLink size={16} stroke={1.7} aria-hidden />
          <span>
            Showing the newest {rows.length} of {total}. See all on GitHub
          </span>
        </a>
      ) : null}
    </>
  );
}

export function ReasonSkeleton() {
  return (
    <div className={ov.list} aria-busy="true" aria-label="Loading your issues and pull requests">
      {[62, 48, 56, 40].map((w, i) => (
        <div key={i} className={classes.item}>
          <span className={ov.bone} style={{ width: 18, height: 18, borderRadius: "50%" }} />
          <span className={classes.body}>
            <span className={ov.bone} style={{ width: `${w}%`, height: 14 }} />
            <span className={ov.bone} style={{ width: `${w - 18}%`, height: 11, marginTop: 9 }} />
          </span>
          <span />
        </div>
      ))}
    </div>
  );
}
