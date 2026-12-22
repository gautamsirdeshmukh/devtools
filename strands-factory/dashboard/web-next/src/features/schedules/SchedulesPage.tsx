/**
 * Schedules: each job as a card (what runs when, a strip of its last runs from the ledger, the
 * next run, how the last one went, and its switch), failing and unsynced jobs first; the check
 * jobs a chat armed; and "New schedule", whose form is this page with `?new` (`&from=<id>` copies a job).
 */
import { useMemo, useState } from "react";
import { Link, useNavigate, useSearchParams } from "react-router-dom";
import { IconAlertCircle, IconAlertTriangle, IconCheck, IconChevronRight, IconClock, IconMinus, IconPlus, IconX } from "@tabler/icons-react";
import { useApi } from "../../api/ApiContext";
import type { Schedule, ScheduleList, ScheduleRun } from "../../api/types";
import { relTimeAgo } from "../../lib/format";
import { ROUTES, scheduleLink } from "../../lib/links";
import { useBack } from "../../lib/useBack";
import { useAsync } from "../../lib/useAsync";
import { Button, EmptyState, Frog, PageHeader, StatusPill } from "../../ui";
import { defaultDestination } from "./draft";
import { BackLink, Notice, RowSwitch, Section, SkeletonRows, useFlash, type Flash } from "./parts";
import {
  apiErrorMessage,
  canToggle,
  creatorText,
  defaultForm,
  describeCadence,
  formFromJob,
  isCheck,
  isConflict,
  newestJob,
  nextRunText,
  relFutureWords,
  specFromForm,
} from "./schedule";
import { lastOutcome, orderJobs, runCounts, runMoment, runStrip, runWord, scheduleWords, STRIP_RUNS, type RunDot } from "./runs";
import { ScheduleForm } from "./ScheduleForm";
import { useJobRuns } from "./useJobRuns";
import classes from "./schedules.module.css";

/** The new-schedule form's address: this page with `?new`. */
export const NEW_SCHEDULE = { pathname: ROUTES.schedules, search: "?new" };

const DOT_WORDS: Record<RunDot, string> = { done: "Done", failed: "Failed", running: "Running", skipped: "Skipped", none: "No run" };

/** A job's last runs, oldest to newest; a failed dot carries a mark so it never relies on color. */
export function RunStrip({ runs, once }: { runs: ScheduleRun[] | null | undefined; once?: boolean }) {
  const loaded = runs !== undefined;
  const list = runs ?? [];
  const dots = once && list.length === 0 ? (["none"] as RunDot[]) : runStrip(list, once ? Math.max(1, list.length) : STRIP_RUNS);
  const sum = !loaded ? "Loading runs" : runs === null ? "Couldn't load runs" : once && list.length === 0 ? "Runs once" : runCounts(list);
  const newestFirst = [...list].slice(0, dots.length).reverse();
  const pad = dots.length - newestFirst.length;
  return (
    <div className={classes.runs}>
      <span className={classes.dots} role="img" aria-label={`Last runs: ${sum}`}>
        {dots.map((d, i) => (
          <i key={i} className={classes[`dot_${d}`]} title={d === "none" ? DOT_WORDS.none : runWord(newestFirst[i - pad]?.status ?? "")} />
        ))}
      </span>
      <span className={classes.runSum} aria-hidden>
        {sum}
      </span>
    </div>
  );
}

const OUTCOME_ICON = { done: IconCheck, failed: IconX, needs: IconAlertCircle, running: IconClock, none: IconMinus } as const;

/** "ThrottlingException: Rate exceeded" → "rate exceeded". */
function syncWords(error: string | null): string {
  const short = (error ?? "the scheduler does not match this job yet").replace(/^\w+(Exception|Error):\s*/, "");
  return short.charAt(0).toLowerCase() + short.slice(1);
}

function nextText(job: Schedule): string {
  const next = job.next_runs[0];
  if (job.status !== "active" || !next) return nextRunText(job);
  const soon = Date.parse(next) - Date.now() < 86_400_000;
  return `Next: ${runMoment(next, job.timezone)}${soon ? ` (${relFutureWords(next)})` : ""}`;
}

function JobCard({
  job,
  runs,
  enabled,
  busy,
  onToggle,
}: {
  job: Schedule;
  runs: ScheduleRun[] | null | undefined;
  enabled: boolean;
  busy: boolean;
  onToggle: (on: boolean) => void;
}) {
  const off = job.status !== "active";
  const last = lastOutcome(job, runs);
  const Icon = OUTCOME_ICON[last.status];
  const never = !job.last_run && !(runs && runs.length);
  return (
    <article className={`${classes.card} ${off ? classes.cardOff : ""}`}>
      <div className={classes.cardTop}>
        <span className={classes.cardIcon} aria-hidden>
          <IconClock size={18} stroke={1.8} />
        </span>
        <div className={classes.cardName}>
          <span className={classes.cardTitle}>
            <Link to={scheduleLink(job.id)} className={classes.cardLink}>
              {job.name}
            </Link>
            {off ? <StatusPill status="plain">{job.status.charAt(0).toUpperCase() + job.status.slice(1)}</StatusPill> : null}
          </span>
          <small>{scheduleWords(job)}</small>
        </div>
        {canToggle(job) ? (
          <span className={classes.cardSwitch}>
            <RowSwitch label={`${job.name} on schedule`} isSelected={enabled} onChange={onToggle} isDisabled={busy} />
          </span>
        ) : null}
      </div>
      <RunStrip runs={runs} once={job.kind === "once"} />
      {job.sync_state === "unsynced" ? (
        <p className={classes.cardWarn}>
          <IconAlertCircle size={16} stroke={1.8} aria-hidden />
          Not synced: {syncWords(job.sync_error)}. Strandly retries every hour.
        </p>
      ) : null}
      <div className={classes.cardBottom}>
        <span className={classes.cardNext}>
          <IconClock size={15} stroke={1.8} aria-hidden />
          {nextText(job)}
        </span>
        {never && off ? (
          <span className={classes.cardLast}>{creatorText(job.created_by.actor)}</span>
        ) : (
          <span className={`${classes.cardLast} ${last.status === "failed" ? classes.cardLastBad : ""}`}>
            {never ? null : <Icon size={15} stroke={2} aria-hidden />}
            {last.label}
          </span>
        )}
      </div>
    </article>
  );
}

function CheckRow({ job }: { job: Schedule }) {
  const check = job.check!;
  const cadence = describeCadence(job.expression);
  return (
    <div className={`${classes.row} ${job.status === "active" ? "" : classes.rowOff}`}>
      <div className={classes.rowMain}>
        <div className={classes.rowTitle}>
          <Link to={scheduleLink(job.id)} className={classes.rowLink}>
            {job.name}
          </Link>
        </div>
        <div className={classes.rowSub}>
          Checks {cadence.charAt(0).toLowerCase() + cadence.slice(1)} · {check.fires} of {check.max_fires} wake-ups used
        </div>
      </div>
      <div className={classes.rowWhen}>
        <span className={classes.rowNext}>{nextRunText(job)}</span>
        <span className={classes.rowLastPlain}>{check.last_check ? `Checked ${relTimeAgo(check.last_check.at)}` : "Not checked yet"}</span>
      </div>
      <div className={classes.rowEnd}>
        <IconChevronRight size={18} stroke={1.8} className={classes.chevron} aria-hidden />
      </div>
    </div>
  );
}

function NewSchedule({ list, error, reload }: { list: ScheduleList | null; error: string | null; reload: () => void }) {
  const api = useApi();
  const navigate = useNavigate();
  const back = useBack(ROUTES.schedules);
  const [params] = useSearchParams();
  const from = params.get("from");
  const source = list?.jobs.find((j) => j.id === from) ?? null;
  // A copy starts from the job's definition under a new name, switched on; a new job DMs the viewer.
  const initial = useMemo(
    () => (source ? { ...formFromJob(source), name: `${source.name} copy` } : { ...defaultForm(), ...defaultDestination(list?.recipients ?? []) }),
    [source, list],
  );
  const backLink = <BackLink to={ROUTES.schedules}>Schedules</BackLink>;
  return (
    <div className={`${classes.page} ${classes.pageForm}`}>
      {list ? (
        <ScheduleForm
          key={source?.id ?? "new"}
          initial={initial}
          skills={list.skills}
          sessionModes={list.session_modes}
          limits={list.limits}
          recipients={list.recipients ?? []}
          back={backLink}
          submitLabel="Create schedule"
          onCancel={back}
          onSubmit={async (form) => {
            const job = await api.createSchedule(specFromForm(form));
            const flash: Flash = {
              tone: "done",
              title: "Schedule created",
              detail: job.next_runs[0] ? `It first runs ${relFutureWords(job.next_runs[0])}.` : "It is paused until you turn it on.",
            };
            navigate(scheduleLink(job.id), { replace: true, state: { flash } });
          }}
        />
      ) : (
        <>
          {backLink}
          {error ? <LoadError error={error} onRetry={reload} /> : <SkeletonRows rows={4} label="Loading the form" />}
        </>
      )}
    </div>
  );
}

function LoadError({ error, onRetry }: { error: string; onRetry: () => void }) {
  return (
    <div className={classes.emptyBox}>
      <EmptyState
        icon={<IconAlertTriangle size={26} stroke={1.7} />}
        title="Couldn't load schedules"
        action={
          <Button variant="secondary" onPress={onRetry}>
            Try again
          </Button>
        }
      >
        {apiErrorMessage(error)}
      </EmptyState>
    </div>
  );
}

export function SchedulesPage() {
  const api = useApi();
  const navigate = useNavigate();
  const [params] = useSearchParams();
  const { data, loading, error, reload } = useAsync(() => api.listSchedules(), []);
  const [flash, setFlash] = useFlash();
  // Switch positions asked for while their write is in flight, and jobs as those writes returned them.
  const [pending, setPending] = useState<Record<string, boolean>>({});
  const [written, setWritten] = useState<Record<string, Schedule>>({});
  const jobs = (data?.jobs ?? []).map((j) => newestJob(j, written[j.id]) ?? j);
  const agentJobs = jobs.filter((j) => !isCheck(j));
  const runs = useJobRuns(agentJobs.filter((j) => j.last_run).map((j) => j.id));
  const runsFor = (id: string) => (jobs.find((j) => j.id === id)?.last_run ? runs[id] : []);

  if (params.has("new")) return <NewSchedule list={data} error={error} reload={reload} />;

  const toggle = async (job: Schedule, on: boolean) => {
    setPending((p) => ({ ...p, [job.id]: on }));
    const settle = () => setPending(({ [job.id]: _settled, ...rest }) => rest);
    try {
      const updated = on ? await api.resumeSchedule(job.id, job.version) : await api.pauseSchedule(job.id, job.version);
      setWritten((w) => ({ ...w, [job.id]: updated }));
      settle();
    } catch (e) {
      settle();
      setFlash(
        isConflict(e)
          ? { tone: "needs", title: `${job.name} changed since this list loaded`, detail: "The list is up to date now. Try again." }
          : { tone: "failed", title: `Couldn't ${on ? "resume" : "pause"} ${job.name}`, detail: apiErrorMessage(e) },
      );
    }
    reload();
  };

  const ordered = orderJobs(agentJobs, runsFor);
  const checks = jobs.filter(isCheck);
  const newButton = (
    <Button variant="primary" icon={<IconPlus size={16} stroke={2} />} onPress={() => navigate(NEW_SCHEDULE)} className={classes.newButton} aria-label="New schedule">
      <span className={classes.newLabel}>New schedule</span>
    </Button>
  );

  return (
    <div className={`${classes.page} ${classes.pageWide}`}>
      <PageHeader
        title="Schedules"
        subtitle="Things Strandly does for the team on its own. Failing jobs come first."
        actions={data && jobs.length === 0 ? undefined : newButton}
      />

      {flash ? (
        <Notice
          tone={flash.tone}
          title={flash.title}
          onDismiss={() => setFlash(null)}
          action={flash.link ? <Button href={flash.link.to}>{flash.link.label}</Button> : undefined}
        >
          {flash.detail}
        </Notice>
      ) : null}

      {loading && !data ? (
        <div className={classes.grid} role="status" aria-label="Loading schedules">
          {[0, 1, 2, 3].map((i) => (
            <div key={i} className={`${classes.card} ${classes.cardSkeleton}`} aria-hidden>
              <SkeletonRows rows={2} label="" />
            </div>
          ))}
        </div>
      ) : error && !data ? (
        <LoadError error={error} onRetry={reload} />
      ) : (
        <>
          {ordered.length ? (
            <div className={classes.grid}>
              {ordered.map((job) => (
                <JobCard
                  key={job.id}
                  job={job}
                  runs={runsFor(job.id)}
                  enabled={pending[job.id] ?? job.enabled}
                  busy={job.id in pending}
                  onToggle={(on) => void toggle(job, on)}
                />
              ))}
            </div>
          ) : (
            <div className={classes.emptyBox}>
              <EmptyState
                icon={<Frog size={40} />}
                title="No schedules yet"
                action={
                  <Button variant="primary" icon={<IconPlus size={16} stroke={2} />} onPress={() => navigate(NEW_SCHEDULE)}>
                    New schedule
                  </Button>
                }
              >
                Give Strandly work to do on its own: a daily triage sweep, a weekly dependency report, or a one-off
                reminder.
              </EmptyState>
            </div>
          )}
          {checks.length ? (
            <Section title="Waiting and checking" hint="Strandly set these up in a chat, and picks that chat back up when something changes.">
              <div className={classes.checkList}>
                {checks.map((job) => (
                  <CheckRow key={job.id} job={job} />
                ))}
              </div>
            </Section>
          ) : null}
        </>
      )}
    </div>
  );
}
