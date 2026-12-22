/**
 * One scheduled job (GET /api/schedules/{id}): one sentence saying what it does, its latest run as
 * the main content (outcome, result, Open chat), and one timeline of the next runs and past runs
 * (each opening its chat). Run now, Edit and the switch sit in the header; Details, History,
 * Duplicate and Delete open on demand. A deleted job shows its history with "Restore", a check job
 * what it checks. `?edit` shows the edit form in place of the page.
 */
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router-dom";
import {
  IconAlertTriangle,
  IconCheck,
  IconChevronDown,
  IconChevronRight,
  IconCopy,
  IconDots,
  IconHistory,
  IconLoader2,
  IconMessage,
  IconMinus,
  IconPencil,
  IconPlayerPlay,
  IconTrash,
  IconX,
} from "@tabler/icons-react";
import { useApi } from "../../api/ApiContext";
import type { Schedule, ScheduleDetail, ScheduleList, ScheduleRecipient, ScheduleRevision, ScheduleRun, ScheduleRuns, SessionSummary } from "../../api/types";
import { ArtifactFrame } from "../../components/artifact/ArtifactFrame";
import { useArtifact } from "../../components/artifact/useArtifact";
import { Markdown } from "../../components/Markdown";
import { relTimeAgo } from "../../lib/format";
import { ROUTES, scheduleLink, sessionLink } from "../../lib/links";
import { useAsync } from "../../lib/useAsync";
import { useBack } from "../../lib/useBack";
import { Button, Card, EmptyState, IconButton, Menu, PageHeader, Sheet, StatusMark, Switch } from "../../ui";
import { BackLink, ConfirmSheet, Notice, Section, SkeletonRows, useFlash, type Confirmation, type Flash } from "./parts";
import {
  actorLabel,
  actsAsValue,
  apiErrorMessage,
  canToggle,
  changedText,
  creatorName,
  dayAndTime,
  durationText,
  formatInZone,
  formFromJob,
  isConflict,
  launchTone,
  newestJob,
  notifyText,
  relFutureWords,
  revisionChanges,
  revisionLabel,
  revisionSource,
  SESSION_MODE_LABELS,
  syncHint,
  zoneLabel,
} from "./schedule";
import { saveEdit } from "./draft";
import { jobSentence, runDot, runLine, runMoment, runWord, zoneWords, type RunDot } from "./runs";
import { NEW_SCHEDULE } from "./SchedulesPage";
import { ScheduleForm, type LatestResult } from "./ScheduleForm";
import classes from "./schedules.module.css";

const HISTORY_PREVIEW = 5;
const NO_RECIPIENTS: ScheduleRecipient[] = [];
const LONG_PROMPT_CHARS = 600;
const LONG_PROMPT_LINES = 10;
const UPCOMING = 3;
const PAST_PREVIEW = 6;

function Facts({ rows }: { rows: [string, ReactNode][] }) {
  return (
    <dl className={classes.facts}>
      {rows.map(([k, v]) => (
        <div key={k} className={classes.fact}>
          <dt>{k}</dt>
          <dd>{v}</dd>
        </div>
      ))}
    </dl>
  );
}

/** The Details disclosure's rows: how it is scheduled and by whom. */
function jobFacts(job: Schedule, recipients: ScheduleRecipient[]): [string, ReactNode][] {
  const github = job.notify?.kind === "github" && job.notify.url ? job.notify.url : null;
  const rows: [string, ReactNode][] = [
    [
      "Schedule",
      <>
        <code key="e">{job.expression}</code> {zoneWords(job.timezone)}
      </>,
    ],
    ["ID", <code key="id">{job.id}</code>],
    ["Skill", job.skill ?? "None"],
    [
      "Posts to",
      github ? (
        <a key="n" href={github} target="_blank" rel="noreferrer" className={classes.inlineLink}>
          {notifyText(job.notify, recipients)}
        </a>
      ) : (
        notifyText(job.notify, recipients)
      ),
    ],
    ["Conversation", SESSION_MODE_LABELS[job.session_mode] ?? job.session_mode],
    ["Acts as", actsAsValue(job)],
  ];
  if (job.kind === "recurring" && job.expires_at)
    rows.push(["Ends", `${formatInZone(job.expires_at, job.timezone)}, ${zoneLabel(job.timezone)} time`]);
  rows.push(
    ["Created", `${creatorName(job.created_by.actor)}, ${relTimeAgo(job.created_at)}`],
    ["Changed", `${actorLabel(job.updated_by.actor)}, ${relTimeAgo(job.updated_at)}`],
  );
  return rows;
}

function checkFacts(job: Schedule): [string, ReactNode][] {
  const check = job.check!;
  const rows: [string, ReactNode][] = [
    ["Acts as", actsAsValue(job)],
    ["Wake-ups", `${check.fires} of ${check.max_fires} used${check.pending ? ", one waiting for the conversation to be free" : ""}`],
    ["Last check", check.last_check ? `${check.last_check.outcome}, ${relTimeAgo(check.last_check.at)}` : "Not yet"],
    ["Armed", relTimeAgo(job.created_at)],
  ];
  if (check.outcome) rows.push(["Ended", check.outcome]);
  if (job.expires_at) rows.push(["Ends", `${formatInZone(job.expires_at, job.timezone)}, ${zoneLabel(job.timezone)} time`]);
  rows.push(["ID", <code key="id">{job.id}</code>]);
  return rows;
}

function Prompt({ text, code }: { text: string; code?: boolean }) {
  const long = text.length > LONG_PROMPT_CHARS || text.split("\n").length > LONG_PROMPT_LINES;
  const [open, setOpen] = useState(false);
  return (
    <Card className={classes.promptCard}>
      <pre className={`${classes.prompt} ${code ? classes.promptCode : ""} ${long && !open ? classes.promptClamped : ""}`}>{text}</pre>
      {long ? (
        <Button variant="ghost" size="sm" onPress={() => setOpen((o) => !o)} className={classes.promptToggle}>
          {open ? "Show less" : "Show all"}
        </Button>
      ) : null}
    </Card>
  );
}

function ComingUp({ job }: { job: Schedule }) {
  if (!job.next_runs.length) {
    const why = job.status === "paused" ? "None while it is paused." : job.status === "active" ? "No upcoming runs." : `None: it has ${job.status}.`;
    return <p className={classes.quiet}>{why}</p>;
  }
  return (
    <ul className={classes.chips}>
      {job.next_runs.map((t) => {
        const { day, time } = dayAndTime(t, job.timezone);
        return (
          <li key={t} className={classes.chip}>
            {day}
            <small>{time}</small>
          </li>
        );
      })}
    </ul>
  );
}

function History({ revisions, current, onRevert }: { revisions: ScheduleRevision[]; current: Schedule | null; onRevert: (r: ScheduleRevision) => void }) {
  const [all, setAll] = useState(false);
  const changed = useMemo(() => revisionChanges(revisions), [revisions]);
  const shown = all ? revisions : revisions.slice(0, HISTORY_PREVIEW);
  if (!revisions.length) return <p className={classes.quiet}>No changes recorded.</p>;
  return (
    <>
      <Card padded={false} className={classes.list}>
        {shown.map((r, i) => {
          // The newest revision IS the current definition; a delete has nothing to restore.
          const isCurrent = current !== null && i === 0;
          const restorable = r.action !== "delete" && !isCurrent;
          const source = revisionSource(r);
          const what = changedText(changed.get(r.rev) ?? []);
          return (
            <div key={r.rev} className={classes.revRow}>
              <div className={classes.revText}>
                <span>
                  <b>{revisionLabel(r.action)}</b> <span className={classes.revNumber}>version {r.rev}</span>
                </span>
                <small>
                  {[actorLabel(r.actor.actor), source, relTimeAgo(r.at), what].filter(Boolean).join(" · ")}
                </small>
              </div>
              {isCurrent ? (
                <span className={classes.revCurrent}>Current</span>
              ) : restorable ? (
                <Button variant="secondary" size="sm" onPress={() => onRevert(r)}>
                  {current ? "Revert" : "Restore"}
                </Button>
              ) : null}
            </div>
          );
        })}
      </Card>
      {revisions.length > HISTORY_PREVIEW ? (
        <Button variant="ghost" size="sm" onPress={() => setAll((a) => !a)} className={classes.showAll}>
          {all ? "Show fewer" : `Show all ${revisions.length} changes`}
        </Button>
      ) : null}
    </>
  );
}

/** A deleted job's name, from the newest revision that recorded one. */
function deletedName(detail: ScheduleDetail): string | null {
  const named = detail.revisions.find((r) => typeof r.snapshot.name === "string" && r.snapshot.name);
  return named ? String(named.snapshot.name) : null;
}

/** The job in one sentence, its facts in bold. */
function Sentence({ job, recipients }: { job: Schedule; recipients: ScheduleRecipient[] }) {
  return (
    <p className={classes.sentence}>
      {jobSentence(job, { recipients }).map((part, i) => (part.strong ? <b key={i}>{part.text}</b> : <span key={i}>{part.text}</span>))}
    </p>
  );
}

const DOT_ICON: Record<RunDot, typeof IconCheck | null> = { done: IconCheck, failed: IconX, running: IconLoader2, skipped: IconMinus, none: null };

function TimelineDot({ dot }: { dot: RunDot | "upcoming" }) {
  if (dot === "upcoming") return <span className={`${classes.tlDot} ${classes.tlUp}`} aria-hidden />;
  const Icon = DOT_ICON[dot];
  return <span className={`${classes.tlDot} ${classes[`tl_${dot}`]}`} aria-hidden>{Icon ? <Icon size={12} stroke={2.4} /> : null}</span>;
}

/** The next runs (furthest first), a NOW line, then past runs newest first, each opening its chat. */
function Timeline({ job, runs, shown }: { job: Schedule; runs: ScheduleRuns | null; shown: string | null }) {
  const [all, setAll] = useState(false);
  const tz = job.timezone;
  const upcoming = job.next_runs.slice(0, UPCOMING).reverse();
  const past = runs?.runs ?? [];
  const pastShown = all ? past : past.slice(0, PAST_PREVIEW);
  return (
    <section className={classes.tl} aria-label="Runs">
      <h2 className={classes.tlTitle}>Runs</h2>
      <ol className={classes.tlList}>
        {upcoming.map((t, i) => {
          const next = i === upcoming.length - 1;
          return (
            <li key={t} className={`${classes.tlItem} ${classes.tlItemUp}`}>
              <TimelineDot dot="upcoming" />
              <div className={classes.tlText}>
                <b>
                  {runMoment(t, tz)}
                  {next ? <span className={classes.tlTag}>Next</span> : null}
                </b>
                {next ? <small>{relFutureWords(t).replace(/^in/, "In")}</small> : null}
              </div>
            </li>
          );
        })}
        {upcoming.length === 0 ? (
          <li className={`${classes.tlItem} ${classes.tlItemUp}`}>
            <TimelineDot dot="upcoming" />
            <div className={classes.tlText}>
              <small>{job.status === "paused" ? "No upcoming runs while it is paused" : job.status === "active" ? "No upcoming runs" : `No upcoming runs: it has ${job.status}`}</small>
            </div>
          </li>
        ) : null}
      </ol>
      <div className={classes.nowLine} aria-hidden>
        NOW
      </div>
      {runs === null ? null : past.length === 0 ? (
        <p className={classes.quiet}>No runs in the last {runs.days} days.</p>
      ) : (
        <ol className={classes.tlList}>
          {pastShown.map((r) => (
            <li key={r.task_id} className={classes.tlItem}>
              <TimelineDot dot={runDot(r.status)} />
              <Link to={sessionLink(r.session_id)} className={classes.tlLink} aria-label={`${runMoment(r.started_at, tz)}: ${runLine(r)}. Open its chat`}>
                <b>
                  {runMoment(r.started_at, tz)}
                  {r.task_id === shown ? <span className={classes.tlTag}>Shown</span> : null}
                </b>
                <small>{runLine(r)}</small>
              </Link>
            </li>
          ))}
        </ol>
      )}
      {past.length > PAST_PREVIEW ? (
        <Button variant="ghost" size="sm" onPress={() => setAll((a) => !a)} className={classes.tlMore}>
          {all ? "Fewer runs" : "Older runs"}
        </Button>
      ) : null}
    </section>
  );
}

/** Cron, ID, skill and the rest, closed until asked for. */
function Details({ rows }: { rows: [string, ReactNode][] }) {
  const [open, setOpen] = useState(false);
  return (
    <div className={classes.disc}>
      <button type="button" className={classes.discButton} aria-expanded={open} aria-controls="job-details" onClick={() => setOpen((o) => !o)}>
        {open ? <IconChevronDown size={15} stroke={1.8} aria-hidden /> : <IconChevronRight size={15} stroke={1.8} aria-hidden />}
        Details
        {open ? null : <span className={classes.discHint}>Cron, skill, posts to</span>}
      </button>
      {open ? (
        <dl id="job-details" className={classes.discList}>
          {rows.map(([k, v]) => (
            <div key={k} className={classes.discRow}>
              <dt>{k}</dt>
              <dd>{v}</dd>
            </div>
          ))}
        </dl>
      ) : null}
    </div>
  );
}

/** "Yesterday at 2 PM · done in 4m" over the latest run. */
function latestCaption(run: ScheduleRun, tz: string): string {
  const [day, time] = runMoment(run.started_at, tz).split(" · ");
  const took = durationText(run.duration_ms);
  const how = runWord(run.status).toLowerCase();
  return `${day} at ${time} · ${run.status === "completed" && took ? `${how} in ${took}` : how}`;
}

/**
 * The latest run: what it produced. A session's artifact goes in this frame once sessions carry
 * one; until then it shows the run's result summary, or its error.
 */
/** The run's task artifact when it has one (its buttons live in the run's chat), else `fallback`. */
function RunArtifact({ sessionId, running, fallback }: { sessionId: string; running: boolean; fallback: ReactNode }) {
  const art = useArtifact(sessionId, running);
  const task = art.artifact;
  if (!task) return <div className={classes.frame}>{fallback}</div>;
  const shown = art.version !== null && art.viewing ? art.viewing.latest : task.latest;
  return (
    <div className={classes.artifactSlot}>
      <ArtifactFrame page={shown} versions={task.versions} isLatest={shown.version === task.latest.version} onSelectVersion={art.select} busy={running} />
    </div>
  );
}

function LatestRun({
  job,
  runs,
  loading,
  error,
  session,
}: {
  job: Schedule;
  runs: ScheduleRuns | null;
  loading: boolean;
  error: string | null;
  session: SessionSummary | undefined;
}) {
  const run = runs?.runs[0];
  const tz = job.timezone;
  return (
    <section className={classes.latest} aria-label="Latest run">
      <div className={classes.latestHead}>
        <h2>Latest run</h2>
        {run ? <small>{latestCaption(run, tz)}</small> : null}
        {run ? (
          <Button size="sm" icon={<IconMessage size={15} stroke={1.8} />} href={sessionLink(run.session_id)} className={classes.latestChat}>
            Open chat
          </Button>
        ) : null}
      </div>
      {run ? (
        <RunArtifact key={run.session_id} sessionId={run.session_id} running={run.status === "running"} fallback={<RunSummary job={job} run={run} session={session} />} />
      ) : (
        <div className={classes.frame}>
          {loading && !runs ? (
            <SkeletonRows rows={3} label="Loading the latest run" />
          ) : error && !runs ? (
            <p className={classes.frameEmpty}>Couldn't load runs: {apiErrorMessage(error)}</p>
          ) : (
            <div className={classes.frameEmpty}>
              <b>{job.next_runs[0] ? `It first runs ${relFutureWords(job.next_runs[0])}` : "It hasn't run yet"}</b>
              <span>What it produces shows here after its first run. Run now to see it sooner.</span>
            </div>
          )}
        </div>
      )}
    </section>
  );
}

/** The latest run's outcome and summary, for a run without an artifact. */
function RunSummary({ job, run, session }: { job: Schedule; run: ScheduleRun; session: SessionSummary | undefined }) {
  const tz = job.timezone;
  return (
    <>
      <div className={classes.frameBar}>
        <StatusMark status={runTone(run)} label={runWord(run.status)} />
        <span className={classes.frameLabel}>{runWord(run.status)}</span>
        <span className={classes.frameMeta}>{runMoment(run.started_at, tz)}</span>
      </div>
      <div className={classes.frameBody}>
        {runDot(run.status) === "failed" ? (
          <p className={classes.frameError}>{run.error ?? session?.error ?? "The run failed without a recorded reason."}</p>
        ) : null}
        {session?.result_summary && session.session_id === run.session_id ? (
          <div className={classes.frameText}>
            <Markdown text={session.result_summary} />
          </div>
        ) : runDot(run.status) === "failed" ? null : (
          <p className={classes.frameQuiet}>
            {run.status === "running" ? "Strandly is still working on this run." : "This run left no summary. Its chat has everything Strandly did."}
          </p>
        )}
      </div>
    </>
  );
}

function runTone(run: ScheduleRun): "done" | "failed" | "running" | "none" {
  const dot = runDot(run.status);
  return dot === "done" || dot === "failed" || dot === "running" ? dot : "none";
}

/** What to say at the top when the last launch didn't start or isn't confirmed. */
function launchAlert(job: Schedule): { status: "failed" | "needs"; title: string; detail: string; session: string } | null {
  const launch = job.last_run;
  if (launch?.status === "error")
    return { status: "failed", title: "The last run didn't start", detail: relTimeAgo(launch.time), session: launch.session_id };
  if (launch?.status === "maybe-dispatched")
    return {
      status: "needs",
      title: "The last run may not have started",
      detail: `${relTimeAgo(launch.time)} · Check its chat before running it again`,
      session: launch.session_id,
    };
  return null;
}

function EditSchedule({
  detail,
  meta,
  latest,
  notice,
  onHistory,
  onSaved,
  reload,
}: {
  detail: ScheduleDetail & { job: Schedule };
  /** The schedule list's form data (skills, modes, limits, recipients). */
  meta: { data: ScheduleList | null; error: string | null; reload: () => void };
  latest?: LatestResult;
  /** A message about what just happened here (a revert from the history). */
  notice: ReactNode;
  onHistory: () => void;
  onSaved: (f: Flash, updated: Schedule | null) => void;
  reload: () => void;
}) {
  const api = useApi();
  const job = detail.job;
  const back = useBack(scheduleLink(job.id));
  const backLink = <BackLink to={scheduleLink(job.id)}>{job.name}</BackLink>;
  return (
    <div className={`${classes.page} ${classes.pageForm}`}>
      {meta.data ? (
        <ScheduleForm
          key={job.version}
          initial={formFromJob(job)}
          skills={meta.data.skills}
          sessionModes={meta.data.session_modes}
          limits={meta.data.limits}
          recipients={meta.data.recipients ?? []}
          job={job}
          latest={latest}
          back={backLink}
          titleActions={
            <Button variant="ghost" size="sm" onPress={onHistory} icon={<IconHistory size={16} stroke={1.8} />}>
              History
            </Button>
          }
          notice={notice}
          submitLabel="Save changes"
          onCancel={back}
          onReload={reload}
          onSubmit={async (form) => {
            const updated = await saveEdit(api, job, form);
            onSaved({ tone: "done", title: updated ? "Changes saved" : "Nothing changed" }, updated);
          }}
        />
      ) : (
        <>
          {backLink}
          {notice}
          {meta.error ? (
            <Notice tone="failed" title="Couldn't load the form" action={<Button variant="secondary" onPress={meta.reload}>Try again</Button>}>
              {apiErrorMessage(meta.error)}
            </Notice>
          ) : (
            <SkeletonRows rows={4} label="Loading the form" />
          )}
        </>
      )}
    </div>
  );
}

export function SchedulePage() {
  const { id = "" } = useParams();
  const [params] = useSearchParams();
  const api = useApi();
  const navigate = useNavigate();
  const { data, loading, error, reload } = useAsync(() => api.getSchedule(id), [id]);
  const [runsNonce, setRunsNonce] = useState(0);
  const runs = useAsync(() => api.listScheduleRuns(id), [id, runsNonce]);
  // The latest run's result lives on its session; the read fails open.
  const latestSession = runs.data?.runs[0]?.session_id ?? null;
  const sessions = useAsync(
    () => (latestSession ? api.listSessions(200).catch(() => [] as SessionSummary[]) : Promise.resolve([] as SessionSummary[])),
    [latestSession],
  );
  const session = sessions.data?.find((s) => s.session_id === latestSession);
  const [flash, setFlash] = useFlash();
  const editing = params.has("edit");
  // The form's options and the people a DM job names come from the schedule list, read only when needed.
  const needsList = editing || data?.job?.notify?.kind === "slack_dm";
  const meta = useAsync(() => (needsList ? api.listSchedules() : Promise.resolve(null)), [needsList]);
  const recipients = meta.data?.recipients ?? NO_RECIPIENTS;
  // A message about the job page does not follow into the edit form.
  useEffect(() => {
    if (editing) setFlash(null);
  }, [editing, setFlash]);
  const [confirm, setConfirm] = useState<Confirmation | null>(null);
  const [historyOpen, setHistoryOpen] = useState(false);
  // The action in flight ("Run now", "Pause", …), or null.
  const [acting, setActing] = useState<string | null>(null);
  const busy = acting !== null;
  const actionPending = useRef(false);
  // The job as the last write returned it, used until the reload catches up.
  const [written, setWritten] = useState<Schedule | null>(null);
  // The switch position asked for, shown while that write is in flight.
  const [wanted, setWanted] = useState<{ version: number; on: boolean } | null>(null);

  const job = newestJob(data?.job ?? null, written);
  const enabled = wanted && job && wanted.version === job.version ? wanted.on : (job?.enabled ?? false);
  const facts = useMemo(() => (job && !job.check ? jobFacts(job, recipients) : []), [job, recipients]);

  const act = async (label: string, fn: () => Promise<void>): Promise<boolean> => {
    if (actionPending.current) return false;
    actionPending.current = true;
    setActing(label);
    try {
      await fn();
      return true;
    } catch (e) {
      if (isConflict(e)) {
        setFlash({ tone: "needs", title: "This schedule changed since you opened it", detail: "The page shows the latest version now. Try again." });
        reload();
      } else {
        const runNow = label === "Run now";
        setFlash({
          tone: "failed",
          title: `${label} failed`,
          detail: runNow
            ? `${apiErrorMessage(e)}. It may still have started: check its chat and past runs before running it again.`
            : apiErrorMessage(e),
        });
      }
      return false;
    } finally {
      actionPending.current = false;
      setActing(null);
    }
  };

  if (loading && !data) {
    return (
      <div className={`${classes.page} ${classes.pageJob}`}>
        <BackLink to={ROUTES.schedules}>Schedules</BackLink>
        <SkeletonRows rows={4} label="Loading schedule" />
      </div>
    );
  }
  if (error && !data) {
    return (
      <div className={`${classes.page} ${classes.pageJob}`}>
        <BackLink to={ROUTES.schedules}>Schedules</BackLink>
        <div className={classes.emptyBox}>
          {/ → 404: /.test(error) ? (
            <EmptyState
              icon={<IconAlertTriangle size={26} stroke={1.7} />}
              title="This schedule doesn't exist"
              action={<Button href={ROUTES.schedules}>All schedules</Button>}
            >
              No schedule has the id {id}. Check the link, or find it in the list.
            </EmptyState>
          ) : (
            <EmptyState
              icon={<IconAlertTriangle size={26} stroke={1.7} />}
              title="Couldn't load this schedule"
              action={<Button variant="secondary" onPress={reload}>Try again</Button>}
            >
              {apiErrorMessage(error)}
            </EmptyState>
          )}
        </div>
      </div>
    );
  }
  if (!data) return null;

  const sync = job ? syncHint(job) : null;
  const latestRun = runs.data?.runs[0];
  const alert = job && !job.check ? launchAlert(job) : null;

  const runNow = () =>
    void act("Run now", async () => {
      if (!job) return;
      const run = await api.runSchedule(job.id);
      const t = launchTone(run.status);
      setFlash({ tone: t.status, title: t.label, detail: t.detail ?? run.detail, link: { to: sessionLink(run.session_id), label: "Open chat" } });
      reload();
      setRunsNonce((n) => n + 1);
    });

  const toggle = (on: boolean) => {
    if (!job) return;
    setWanted({ version: job.version, on });
    void act(on ? "Resume" : "Pause", async () => {
      setWritten(on ? await api.resumeSchedule(job.id, job.version) : await api.pauseSchedule(job.id, job.version));
    }).then((ok) => {
      if (!ok) setWanted(null);
      reload();
    });
  };

  const resume = () =>
    void act("Resume", async () => {
      if (!job) return;
      setWritten(await api.resumeSchedule(job.id, job.version));
      setFlash({ tone: "done", title: "Resumed" });
      reload();
    });

  const askDelete = () => {
    if (!job) return;
    const cancelling = Boolean(job.check) && job.status === "active";
    setConfirm({
      title: cancelling ? `Cancel ${job.name}?` : `Delete ${job.name}?`,
      body: job.check
        ? "Its schedule is removed and it won't wake its conversation again."
        : "Its schedule is removed and it stops running. Its history stays, so you can restore it.",
      label: cancelling ? "Cancel check" : "Delete",
      danger: true,
      run: async () => {
        await api.deleteSchedule(job.id, job.version);
        const done: Flash = job.check
          ? { tone: "done", title: `${cancelling ? "Cancelled" : "Deleted"} ${job.name}` }
          : { tone: "done", title: `Deleted ${job.name}`, detail: "Its history stays, so you can restore it.", link: { to: scheduleLink(job.id), label: "View history" } };
        navigate(ROUTES.schedules, { state: { flash: done } });
      },
    });
  };

  const askRevert = (r: ScheduleRevision) => {
    setHistoryOpen(false);
    setConfirm({
      title: job ? `Go back to version ${r.rev}?` : `Restore version ${r.rev}?`,
      body: job
        ? "Its schedule, instructions, skill, conversation and where it posts go back to how they were in that version."
        : "The schedule is created again with that version's definition.",
      label: job ? "Revert" : "Restore",
      run: async () => {
        setWritten(await api.revertSchedule(id, r.rev, job ? job.version : data.revisions[0]?.rev));
        setFlash({ tone: "done", title: job ? `Back to version ${r.rev}` : "Restored" });
        reload();
        setRunsNonce((n) => n + 1);
      },
    });
  };

  const flashNotice = flash ? (
    <Notice
      tone={flash.tone}
      title={flash.title}
      onDismiss={() => setFlash(null)}
      action={flash.link ? <Button href={flash.link.to}>{flash.link.label}</Button> : undefined}
    >
      {flash.detail}
    </Notice>
  ) : null;

  const notices = (
    <>
      {flashNotice}
      {job && sync?.status === "failed" ? (
        <Notice tone="failed" title="Not synced with the scheduler">
          {sync.detail}. Strandly retries every hour.
        </Notice>
      ) : null}
      {alert ? (
        <Notice tone={alert.status} title={alert.title} action={<Button href={sessionLink(alert.session)}>Open chat</Button>}>
          {alert.detail}
        </Notice>
      ) : null}
    </>
  );

  const sheets = (
    <>
      <Sheet isOpen={historyOpen} onOpenChange={setHistoryOpen} title="History">
        <History revisions={data.revisions} current={job} onRevert={askRevert} />
      </Sheet>
      <ConfirmSheet
        confirm={confirm}
        busy={busy}
        onClose={() => setConfirm(null)}
        // Closes on failure too, so the notice explaining it is not hidden behind the sheet.
        onConfirm={(c) => void act(c.label, c.run).finally(() => setConfirm(null))}
      />
    </>
  );

  if (editing && job && !job.check) {
    return (
      <>
        <EditSchedule
          detail={{ ...data, job }}
          meta={meta}
          latest={latestRun ? { text: session?.result_summary ?? null, at: latestRun.ended_at ?? session?.last_activity ?? latestRun.started_at } : undefined}
          reload={reload}
          notice={flashNotice}
          onHistory={() => setHistoryOpen(true)}
          onSaved={(f, updated) => {
            if (updated) setWritten(updated);
            navigate(scheduleLink(job.id), { replace: true, state: { flash: f } });
            reload();
          }}
        />
        {sheets}
      </>
    );
  }

  if (!job) {
    return (
      <div className={`${classes.page} ${classes.pageJob}`}>
        <BackLink to={ROUTES.schedules}>Schedules</BackLink>
        <PageHeader title={deletedName(data) ?? id} />
        {notices}
        <Notice tone="none" title="This schedule was deleted">
          Its history stays: restore any version below.
        </Notice>
        <Section title="History">
          <History revisions={data.revisions} current={null} onRevert={askRevert} />
        </Section>
        {sheets}
      </div>
    );
  }

  if (job.check) {
    return (
      <div className={`${classes.page} ${classes.pageJob}`}>
        <BackLink to={ROUTES.schedules}>Schedules</BackLink>
        <PageHeader
          title={job.name}
          actions={
            <>
              <Button href={sessionLink(job.check.session_id)}>Open chat</Button>
              <Button variant="secondary" icon={<IconTrash size={16} stroke={1.8} />} onPress={askDelete} isDisabled={busy} danger>
                {job.status === "active" ? "Cancel check" : "Delete"}
              </Button>
            </>
          }
        />
        {notices}
        <Section title="What it checks" hint="Runs on its schedule; when it fires, it wakes the conversation that set it up.">
          <Prompt text={job.check.code} code />
        </Section>
        <Section title="Coming up">
          <ComingUp job={job} />
        </Section>
        <Section title="Details">
          <Facts rows={checkFacts(job)} />
        </Section>
        <Section title="History">
          <History revisions={data.revisions} current={job} onRevert={askRevert} />
        </Section>
        {sheets}
      </div>
    );
  }

  const menu = (
    <Menu
      label="More actions"
      placement="bottom end"
      width={220}
      trigger={
        <IconButton label="More actions">
          <IconDots size={18} stroke={1.8} />
        </IconButton>
      }
      items={[
        { id: "history", label: "History", icon: <IconHistory size={16} stroke={1.8} /> },
        { id: "duplicate", label: "Duplicate", icon: <IconCopy size={16} stroke={1.8} /> },
        "separator",
        { id: "delete", label: "Delete", icon: <IconTrash size={16} stroke={1.8} />, danger: true },
      ]}
      onAction={(a) => {
        if (a === "history") setHistoryOpen(true);
        else if (a === "duplicate") navigate({ pathname: NEW_SCHEDULE.pathname, search: `${NEW_SCHEDULE.search}&from=${encodeURIComponent(job.id)}` });
        else if (a === "delete") askDelete();
      }}
    />
  );
  const actions = (
    <>
      <Button variant="primary" icon={<IconPlayerPlay size={15} stroke={2} />} onPress={runNow} isDisabled={busy}>
        {acting === "Run now" ? "Starting…" : "Run now"}
      </Button>
      <Button
        variant="secondary"
        icon={<IconPencil size={16} stroke={1.8} />}
        onPress={() => navigate({ pathname: scheduleLink(job.id), search: "?edit" })}
        isDisabled={busy}
      >
        Edit
      </Button>
      {canToggle(job) ? (
        <span className={classes.onSwitch}>
          <Switch isSelected={enabled} onChange={toggle} isDisabled={busy} aria-label={`${job.name} on schedule`}>
            {enabled ? "On" : "Off"}
          </Switch>
        </span>
      ) : (
        <Button variant="secondary" onPress={resume} isDisabled={busy}>
          Resume
        </Button>
      )}
    </>
  );

  return (
    <div className={`${classes.page} ${classes.pageJob}`}>
      <BackLink to={ROUTES.schedules}>Schedules</BackLink>
      <header className={classes.jobHead}>
        <h1>{job.name}</h1>
        <div className={`${classes.jobActions} ${classes.wideActions}`}>{actions}</div>
        {menu}
      </header>
      <Sentence job={job} recipients={recipients} />
      <div className={`${classes.jobActions} ${classes.phoneActions}`}>{actions}</div>
      {notices}
      <div className={classes.jobCols}>
        <LatestRun job={job} runs={runs.data} loading={runs.loading} error={runs.error} session={session} />
        <div className={classes.jobSide}>
          <Timeline job={job} runs={runs.data} shown={runs.data?.runs[0]?.task_id ?? null} />
          <Details rows={facts} />
        </div>
      </div>
      {sheets}
    </div>
  );
}
