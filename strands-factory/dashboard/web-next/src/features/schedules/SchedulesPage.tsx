/**
 * Schedules: the scheduled jobs (GET /api/schedules) with when each runs next, how its last run
 * went (linked to its chat), who made it, a sync hint and an enabled switch; the check jobs a chat
 * armed; and "New schedule", whose form is this page with `?new`.
 */
import { useMemo, useState } from "react";
import { Link, useNavigate, useSearchParams } from "react-router-dom";
import { IconChevronRight, IconPlus, IconAlertTriangle } from "@tabler/icons-react";
import { useApi } from "../../api/ApiContext";
import type { Schedule, ScheduleList, SessionSummary } from "../../api/types";
import { relTimeAgo } from "../../lib/format";
import { ROUTES, scheduleLink, sessionLink } from "../../lib/links";
import { useBack } from "../../lib/useBack";
import { useAsync } from "../../lib/useAsync";
import { Button, Card, EmptyState, Frog, PageHeader, StatusMark, StatusPill } from "../../ui";
import { BackLink, LinkButton, Notice, RowSwitch, Section, SkeletonRows, useFlash, type Flash } from "./parts";
import {
  apiErrorMessage,
  canToggle,
  creatorText,
  defaultForm,
  describeCadence,
  isCheck,
  isConflict,
  lastRunOutcome,
  newestJob,
  nextRunText,
  relFutureWords,
  scheduleWhen,
  specFromForm,
  syncHint,
} from "./schedule";
import { ScheduleForm } from "./ScheduleForm";
import classes from "./schedules.module.css";

/** The new-schedule form's address: this page with `?new`. */
export const NEW_SCHEDULE = { pathname: ROUTES.schedules, search: "?new" };

function JobRow({
  job,
  session,
  enabled,
  busy,
  onToggle,
}: {
  job: Schedule;
  session?: SessionSummary;
  enabled: boolean;
  busy: boolean;
  onToggle: (on: boolean) => void;
}) {
  const sync = syncHint(job);
  const last = lastRunOutcome(job, session);
  return (
    <div className={`${classes.row} ${job.status === "active" ? "" : classes.rowOff}`}>
      <div className={classes.rowMain}>
        <div className={classes.rowTitle}>
          <Link to={scheduleLink(job.id)} className={classes.rowLink}>
            {job.name}
          </Link>
          {sync ? <StatusPill status={sync.status}>{sync.label}</StatusPill> : null}
        </div>
        <div className={classes.rowSub}>
          {scheduleWhen(job)} · {creatorText(job.created_by.actor)}
        </div>
      </div>
      <div className={classes.rowWhen}>
        <span className={classes.rowNext}>{nextRunText(job)}</span>
        {last && job.last_run ? (
          <Link to={sessionLink(job.last_run.session_id)} className={classes.rowLast} aria-label={`Last run: ${last.label}. Open its chat`}>
            <StatusMark status={last.status} label={last.label} />
            {last.label}
          </Link>
        ) : (
          <span className={classes.rowLastPlain}>Never run</span>
        )}
      </div>
      <div className={classes.rowEnd}>
        {canToggle(job) ? (
          <RowSwitch label={`${job.name} on schedule`} isSelected={enabled} onChange={onToggle} isDisabled={busy} />
        ) : (
          <IconChevronRight size={18} stroke={1.8} className={classes.chevron} aria-hidden />
        )}
      </div>
    </div>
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

/** "Next up: Nightly triage, in 14 hours." for the soonest active job, or nothing. */
function nextUp(jobs: Schedule[]): string {
  const soonest = jobs
    .filter((j) => j.status === "active" && j.next_runs[0])
    .sort((a, b) => a.next_runs[0].localeCompare(b.next_runs[0]))[0];
  return soonest ? `Next up: ${soonest.name}, ${relFutureWords(soonest.next_runs[0])}.` : "";
}

function NewSchedule({ list, error, reload }: { list: ScheduleList | null; error: string | null; reload: () => void }) {
  const api = useApi();
  const navigate = useNavigate();
  const back = useBack(ROUTES.schedules);
  const initial = useMemo(() => defaultForm(), []);
  return (
    <div className={classes.page}>
      <BackLink to={ROUTES.schedules}>Schedules</BackLink>
      <PageHeader title="New schedule" />
      {list ? (
        <ScheduleForm
          initial={initial}
          skills={list.skills}
          sessionModes={list.session_modes}
          limits={list.limits}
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
      ) : error ? (
        <LoadError error={error} onRetry={reload} />
      ) : (
        <SkeletonRows rows={4} label="Loading the form" />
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
  // The launch outcome is all a job records; its chat says how the run went. Fails open.
  const { data: sessionList } = useAsync(() => api.listSessions(200).catch(() => [] as SessionSummary[]), []);
  const sessions = useMemo(() => new Map((sessionList ?? []).map((s) => [s.session_id, s])), [sessionList]);
  const [flash, setFlash] = useFlash();
  // Switch positions asked for while their write is in flight, and jobs as those writes returned them.
  const [pending, setPending] = useState<Record<string, boolean>>({});
  const [written, setWritten] = useState<Record<string, Schedule>>({});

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

  const jobs = (data?.jobs ?? []).map((j) => newestJob(j, written[j.id]) ?? j);
  const agentJobs = jobs.filter((j) => !isCheck(j));
  const checks = jobs.filter(isCheck);
  const soon = nextUp(agentJobs);
  const newButton = (
    <>
      <span className={classes.wideOnly}>
        <Button variant="primary" icon={<IconPlus size={16} stroke={2} />} onPress={() => navigate(NEW_SCHEDULE)}>
          New schedule
        </Button>
      </span>
      <span className={classes.phoneOnly}>
        <Button variant="primary" className={classes.fab} aria-label="New schedule" onPress={() => navigate(NEW_SCHEDULE)}>
          <IconPlus size={20} stroke={2} />
        </Button>
      </span>
    </>
  );

  return (
    <div className={classes.page}>
      <PageHeader
        title="Schedules"
        subtitle={
          <>
            Things Strandly does for the team on its own.
            {soon ? <span className={classes.wideOnly}> {soon}</span> : null}
          </>
        }
        actions={data && jobs.length === 0 ? undefined : newButton}
      />

      {flash ? (
        <Notice
          tone={flash.tone}
          title={flash.title}
          onDismiss={() => setFlash(null)}
          action={flash.link ? <LinkButton to={flash.link.to}>{flash.link.label}</LinkButton> : undefined}
        >
          {flash.detail}
        </Notice>
      ) : null}

      {loading && !data ? (
        <Card padded={false} className={classes.list}>
          <SkeletonRows label="Loading schedules" />
        </Card>
      ) : error && !data ? (
        <LoadError error={error} onRetry={reload} />
      ) : (
        <>
          {agentJobs.length ? (
            <div className={classes.section}>
              <Card padded={false} className={classes.list}>
                {agentJobs.map((job) => (
                  <JobRow
                    key={job.id}
                    job={job}
                    session={job.last_run ? sessions.get(job.last_run.session_id) : undefined}
                    enabled={pending[job.id] ?? job.enabled}
                    busy={job.id in pending}
                    onToggle={(on) => void toggle(job, on)}
                  />
                ))}
              </Card>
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
              <Card padded={false} className={classes.list}>
                {checks.map((job) => (
                  <CheckRow key={job.id} job={job} />
                ))}
              </Card>
            </Section>
          ) : null}
        </>
      )}
    </div>
  );
}
