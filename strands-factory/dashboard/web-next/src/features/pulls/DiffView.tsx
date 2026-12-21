/**
 * DiffView: a GitHub `patch` as a unified diff grid (old and new line numbers, marker, text). Pure
 * presentation over `parsePatch`; `path` picks the grammar for syntax colors (highlight.ts). `wrap`
 * switches between one horizontally scrolling body and wrapped lines. Strandly's findings render
 * under the line they point at (or after the last line when the diff doesn't show it), and
 * `onLineClick` lets the parent render an inline comment box under the active line (`afterLine`).
 */
import { memo, useMemo, type CSSProperties, type ReactNode } from "react";
import { Frog } from "../../ui";
import { Markdown } from "../../components/Markdown";
import type { Finding } from "../../types/workProduct";
import { flattenHunks, parsePatch, type DiffLine } from "./diff";
import { tokenizeDiff, type Token } from "./highlight";
import { SpecTag } from "./parts";
import { findingTag, placeFindings } from "./view";
import classes from "./Pull.module.css";

export interface DiffViewProps {
  patch: string;
  /** File path: picks the syntax grammar and matches findings; omit for plain text. */
  path?: string;
  wrap: boolean;
  /** Index (into the flattened lines) of the highlighted line, if any. */
  activeIndex?: number | null;
  onLineClick?: (line: DiffLine, index: number) => void;
  /** Rendered directly below the active line (an inline comment box). */
  afterLine?: ReactNode;
  /** Strandly's review findings for this file. */
  findings?: readonly Finding[];
}

function lineClass(l: DiffLine): string {
  if (l.type === "add") return classes.lineAdd;
  if (l.type === "del") return classes.lineDel;
  if (l.type === "hunk") return classes.lineHunk;
  return "";
}

function LineText({ text, tokens }: { text: string; tokens: Token[] | null | undefined }) {
  if (!tokens?.length) return <>{text || " "}</>;
  return (
    <>
      {tokens.map((t, k) =>
        t.cls ? (
          <span key={k} className={t.cls}>
            {t.text}
          </span>
        ) : (
          t.text
        ),
      )}
    </>
  );
}

/** One of Strandly's findings, as a note under the line it is about. */
export function FindingNote({ finding, showLine }: { finding: Finding; showLine?: boolean }) {
  return (
    <div className={classes.finding}>
      <div className={classes.findingHead}>
        <Frog size={14} />
        <span>Strandly's finding</span>
        {showLine ? <span className={classes.findingLine}>line {finding.line}</span> : null}
        <SpecTag spec={findingTag(finding.tier)} />
      </div>
      <Markdown text={finding.text} />
    </div>
  );
}

export const DiffView = memo(function DiffView({ patch, path, wrap, activeIndex, onLineClick, afterLine, findings }: DiffViewProps) {
  const lines = useMemo(() => flattenHunks(parsePatch(patch)), [patch]);
  const tokens = useMemo(() => tokenizeDiff(lines, path), [lines, path]);
  const placed = useMemo(() => (findings?.length && path ? placeFindings(lines, findings, path) : null), [lines, findings, path]);
  const maxNo = useMemo(() => lines.reduce((m, l) => Math.max(m, l.oldNo ?? 0, l.newNo ?? 0), 0), [lines]);
  // Width of each number gutter: digits plus a little air, in `em` so it scales with the mono font.
  const lnWidth = `${Math.max(2, String(maxNo).length) + 1.2}em`;
  const clickable = !!onLineClick;
  return (
    <div
      className={`${classes.diff} ${wrap ? classes.wrap : classes.diffScroll}`}
      style={{ "--ln-w": lnWidth } as CSSProperties}
      role="group"
      aria-label={path ? `Changes in ${path}` : "Changes"}
    >
      <div className={classes.lines}>
        {lines.map((l, i) => {
          const isHunk = l.type === "hunk";
          const active = activeIndex === i;
          const cls = [classes.line, lineClass(l), clickable && !isHunk ? classes.clickable : "", active ? classes.lineActive : ""]
            .filter(Boolean)
            .join(" ");
          const notes = placed?.byIndex.get(i);
          return (
            <div key={i}>
              <div className={cls} onClick={clickable && !isHunk ? () => onLineClick?.(l, i) : undefined}>
                <span className={classes.ln}>{l.oldNo ?? ""}</span>
                <span className={classes.ln}>{l.newNo ?? ""}</span>
                <span className={classes.marker}>{l.type === "add" ? "+" : l.type === "del" ? "−" : ""}</span>
                <span className={classes.text}>{isHunk ? l.text : <LineText text={l.text} tokens={tokens?.[i]} />}</span>
              </div>
              {notes ? (
                <div className={classes.annot}>
                  {notes.map((f) => (
                    <FindingNote key={f.id} finding={f} />
                  ))}
                </div>
              ) : null}
              {active && afterLine ? <div className={classes.annot}>{afterLine}</div> : null}
            </div>
          );
        })}
        {placed?.unplaced.length ? (
          <div className={classes.annot}>
            {placed.unplaced.map((f) => (
              <FindingNote key={f.id} finding={f} showLine />
            ))}
          </div>
        ) : null}
      </div>
    </div>
  );
});
