/**
 * Files tab: REST `/pulls/:n/files` (paged to 300) as collapsible file cards over `DiffView`, with a
 * toolbar (count, diff stat, expand or collapse all, Wrap, on by default on phones). With write
 * access and the head sha, a click on a line opens a comment box for it (the user's own words).
 * Strandly's review findings sit under the lines they point at. The tab's state lives in
 * `useFilesState`, held by the page, so it survives switching tabs.
 */
import { memo, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { IconAlertCircle, IconChevronRight, IconFiles } from "@tabler/icons-react";
import { Button as AriaButton } from "react-aria-components";
import type { GitHubClient } from "../../github/types";
import type { Finding } from "../../types/workProduct";
import { Button, Frog, Switch } from "../../ui";
import { fetchPullFiles, type PullFile } from "./data";
import { splitPath, type DiffLine } from "./diff";
import { DiffView } from "./DiffView";
import { CommentBox, DiffStat, ListMessage, ListSkeleton, SpecTag } from "./parts";
import { errorText, fileStatusTag, plural } from "./view";
import classes from "./Pull.module.css";

/** Files start collapsed when a PR changes more than this many (except files with findings). */
const COLLAPSE_OVER = 20;

export interface InlineTarget {
  path: string;
  index: number;
  line: number;
  side: "LEFT" | "RIGHT";
}

export interface FilesState {
  files: PullFile[] | null;
  truncated: boolean;
  error: string | null;
  reload: () => void;
  open: Record<string, boolean>;
  setOpen: (next: Record<string, boolean>) => void;
  wrapPick: boolean | null;
  setWrapPick: (v: boolean) => void;
  target: InlineTarget | null;
  setTarget: (t: InlineTarget | null) => void;
  draft: string;
  setDraft: (v: string) => void;
}

/**
 * The Files tab's data and view state. Fetches only once `enabled` (the tab was opened) and again
 * when the head commit changes: the read-cache entry is keyed by head too (`vary`), so a list fetched
 * under an older head is never shown under the new one.
 */
export function useFilesState(client: GitHubClient | null, repo: string, number: number, headOid: string | null, enabled: boolean): FilesState {
  const [files, setFiles] = useState<PullFile[] | null>(null);
  const [truncated, setTruncated] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<Record<string, boolean>>({});
  const [wrapPick, setWrapPick] = useState<boolean | null>(null);
  const [target, setTarget] = useState<InlineTarget | null>(null);
  const [draft, setDraft] = useState("");
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    if (!client || !enabled) return;
    let live = true;
    setFiles(null);
    setError(null);
    fetchPullFiles(client, repo, number, { vary: headOid ?? undefined, fresh: attempt > 0 })
      .then((r) => {
        if (!live) return;
        setFiles(r.files);
        setTruncated(r.truncated);
        setOpen({});
        setTarget(null);
      })
      .catch((e) => live && setError(errorText(e)));
    return () => {
      live = false;
    };
  }, [client, repo, number, headOid, enabled, attempt]);

  const reload = useCallback(() => setAttempt((n) => n + 1), []);
  return { files, truncated, error, reload, open, setOpen, wrapPick, setWrapPick, target, setTarget, draft, setDraft };
}

/** A path that wraps after its slashes before it breaks inside a name. */
function BreakablePath({ path }: { path: string }) {
  const parts = path.split("/");
  return (
    <>
      {parts.map((p, i) => (
        <span key={i}>
          {p}
          {i < parts.length - 1 ? (
            <>
              /<wbr />
            </>
          ) : null}
        </span>
      ))}
    </>
  );
}

const FileCard = memo(function FileCard({
  file,
  open,
  onToggle,
  wrap,
  findings,
  target,
  onTarget,
  inlineBox,
}: {
  file: PullFile;
  open: boolean;
  onToggle: (path: string) => void;
  wrap: boolean;
  findings: readonly Finding[] | undefined;
  /** The active inline comment target when it is in this file. */
  target: InlineTarget | null;
  onTarget: ((path: string, line: DiffLine, index: number) => void) | undefined;
  inlineBox: ReactNode;
}) {
  const { dir, base } = splitPath(file.filename);
  const onLineClick = useMemo(() => (onTarget ? (l: DiffLine, i: number) => onTarget(file.filename, l, i) : undefined), [onTarget, file.filename]);
  return (
    <section className={`${classes.fileCard} ${open ? classes.open : ""}`} aria-label={file.filename}>
      <AriaButton className={classes.fileHead} onPress={() => onToggle(file.filename)} aria-expanded={open}>
        <IconChevronRight size={15} stroke={2} className={classes.chev} aria-hidden />
        <span className={classes.filePath}>
          {file.previousFilename ? (
            <>
              <BreakablePath path={file.previousFilename} /> → <span className={classes.fileBase}><BreakablePath path={file.filename} /></span>
            </>
          ) : (
            <>
              <BreakablePath path={dir} />
              <span className={classes.fileBase}>{base}</span>
            </>
          )}
        </span>
        <SpecTag spec={fileStatusTag(file.status)} />
        {findings?.length ? (
          <span className={classes.fileFindings} aria-label={plural(findings.length, "finding from Strandly", "findings from Strandly")}>
            <Frog size={13} />
            {findings.length}
          </span>
        ) : null}
        <span className={classes.fileStat}>
          <DiffStat additions={file.additions} deletions={file.deletions} />
        </span>
      </AriaButton>
      {open ? (
        file.patch ? (
          <DiffView
            patch={file.patch}
            path={file.filename}
            wrap={wrap}
            findings={findings}
            activeIndex={target?.index ?? null}
            onLineClick={onLineClick}
            afterLine={target ? inlineBox : null}
          />
        ) : (
          <div className={classes.noPatch}>
            No text diff for this file (binary or too large).{" "}
            <a href={file.blobUrl} target="_blank" rel="noopener noreferrer">
              View on GitHub
            </a>
          </div>
        )
      ) : null}
    </section>
  );
});

export function FilesTab({
  state,
  isPhone,
  findings,
  onLineComment,
}: {
  state: FilesState;
  isPhone: boolean;
  /** Strandly's visible review findings for the whole PR. */
  findings: readonly Finding[];
  /** Posts a line comment; undefined when the viewer can't comment. Rejects with GitHub's error. */
  onLineComment?: (path: string, line: number, side: "LEFT" | "RIGHT", body: string) => Promise<void>;
}) {
  const { files, truncated, error, open, setOpen, wrapPick, setWrapPick, target, setTarget, draft, setDraft } = state;
  const wrap = wrapPick ?? isPhone;

  const byFile = useMemo(() => {
    const m = new Map<string, Finding[]>();
    for (const f of findings) m.set(f.file, [...(m.get(f.file) ?? []), f]);
    return m;
  }, [findings]);

  const many = (files?.length ?? 0) > COLLAPSE_OVER;
  const isOpen = useCallback((f: PullFile) => open[f.filename] ?? (!many || byFile.has(f.filename)), [open, many, byFile]);
  const allOpen = !!files?.length && files.every(isOpen);

  const onToggle = useCallback(
    (path: string) => {
      const f = files?.find((x) => x.filename === path);
      if (f) setOpen({ ...open, [path]: !isOpen(f) });
    },
    [files, open, setOpen, isOpen],
  );

  // Read through a ref so the handler stays stable and a click doesn't re-render every open diff.
  const targetRef = useRef(target);
  targetRef.current = target;
  const canComment = !!onLineComment;
  const onTarget = useMemo(
    () =>
      canComment
        ? (path: string, l: DiffLine, index: number) => {
            const cur = targetRef.current;
            if (cur?.path === path && cur.index === index) setTarget(null);
            else if (l.type === "del" && l.oldNo) setTarget({ path, index, line: l.oldNo, side: "LEFT" });
            else if (l.newNo) setTarget({ path, index, line: l.newNo, side: "RIGHT" });
          }
        : undefined,
    [canComment, setTarget],
  );

  const totals = useMemo(
    () => (files ?? []).reduce((a, f) => ({ additions: a.additions + f.additions, deletions: a.deletions + f.deletions }), { additions: 0, deletions: 0 }),
    [files],
  );

  const inlineBox =
    target && onLineComment ? (
      <CommentBox
        autoFocus
        value={draft}
        onChange={setDraft}
        label={`Comment on line ${target.line}`}
        placeholder={`Comment on ${target.side === "LEFT" ? "old" : "new"} line ${target.line}`}
        note="Posts to GitHub as you"
        onCancel={() => setTarget(null)}
        onSubmit={async (body) => {
          await onLineComment(target.path, target.line, target.side, body);
          setTarget(null);
        }}
      />
    ) : null;

  if (error)
    return (
      <ListMessage
        icon={<IconAlertCircle size={26} stroke={1.6} />}
        title="Couldn't load the changed files"
        action={
          <Button variant="secondary" onPress={state.reload}>
            Try again
          </Button>
        }
      >
        {error}
      </ListMessage>
    );
  if (!files) return <ListSkeleton label="Loading changed files" rows={3} />;
  if (files.length === 0) return <ListMessage icon={<IconFiles size={26} stroke={1.6} />} title="No changed files" />;

  return (
    <div>
      <div className={classes.filesBar}>
        <b>
          {plural(files.length, "file")}
          {truncated ? "+" : ""}
        </b>
        <DiffStat additions={totals.additions} deletions={totals.deletions} />
        {truncated ? <span>Showing the first 300</span> : null}
        <span className={classes.filesTools}>
          <Button variant="ghost" size="sm" onPress={() => setOpen(Object.fromEntries(files.map((f) => [f.filename, !allOpen])))}>
            {allOpen ? "Collapse all" : "Expand all"}
          </Button>
          <Switch isSelected={wrap} onChange={setWrapPick}>
            Wrap lines
          </Switch>
        </span>
      </div>
      {onLineComment ? <p className={classes.filesHint}>{isPhone ? "Tap" : "Click"} a line to comment on it.</p> : null}
      {files.map((f) => (
        <FileCard
          key={f.sha + f.filename}
          file={f}
          open={isOpen(f)}
          onToggle={onToggle}
          wrap={wrap}
          findings={byFile.get(f.filename)}
          target={target?.path === f.filename ? target : null}
          onTarget={onTarget}
          inlineBox={target?.path === f.filename ? inlineBox : null}
        />
      ))}
    </div>
  );
}
