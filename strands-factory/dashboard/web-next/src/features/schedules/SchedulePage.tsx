/**
 * One scheduled job (GET /api/schedules/{id}): what it does and when it runs next, run now /
 * pause / resume / edit / delete, its past runs (the ledger rows of its sessions, each opening its
 * chat) and its revision history with revert. A deleted job shows its history with "Restore".
 * `?edit` shows the edit form in place of the page.
 */
import { useMemo, useRef, useState, type ReactNode } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router-dom";
import { IconAlertTriangle, IconChevronRight, IconDots, IconPencil, IconPlayerPlay, IconTrash } from "@tabler/icons-react";
import { useApi } from "../../api/ApiContext";
import type { Schedule, ScheduleDetail, ScheduleRevision, ScheduleRuns } from "../../api/types";
import { relTimeAgo } from "../../lib/format";
import { ROUTES, scheduleLink, sessionLink } from "../../lib/links";
import { useAsync } from "../../lib/useAsync";
import { useBack } from "../../lib/useBack";
import { Button, Card, EmptyState, IconButton, Menu, PageHeader, StatusMark, StatusPill } from "../../ui";
import { BackLink, ConfirmSheet, LinkButton, Notice, RowSwitch, Section, SkeletonRows, useFlash, type Confirmation, type Flash } from "./parts";
import {
  actorLabel,
  actsAsValue,
  apiErrorMessage,
  browserTimezone,
  canToggle,
  changedText,
  changesFromForm,
  creatorName,
  dayAndTime,
  durationText,
  formatInZone,
  formFromJob,
  isConflict,
  jobTone,
  launchTone,
  newestJob,
  notifyText,
  revisionChanges,
  revisionLabel,
  revisionSource,
  runTone,
  runWhen,
  scheduleWhen,
  SESSION_MODE_LABELS,
  syncHint,
  zoneLabel,
} from "./schedule";
import { ScheduleForm } from "./ScheduleForm";
import classes from "./schedules.module.css";

const HISTORY_PREVIEW = 5;
const LONG_PROMPT_CHARS = 600;
const LONG_PROMPT_LINES = 10;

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

function jobFacts(job: Schedule): [string, ReactNode][] {
  const github = job.notify?.kind === "github" && job.notify.url ? job.notify.url : null;
  const rows: [string, ReactNode][] = [
    [
      "Posts to",
      github ? (
        <a key="n" href={github} target="_blank" rel="noreferrer" className={classes.inlineLink}>
          {notifyText(job.notify)}
        </a>
      ) : (
        notifyText(job.notify)
      ),
    ],
    ["Conversation", SESSION_MODE_LABELS[job.session_mode] ?? job.session_mode],
    ["Skill", job.skill ?? "None"],
    ["Acts as", actsAsValue(job)],
    ["Expression", <code key="e">{job.expression}</code>],
  ];
  if (job.kind === "recurring" && job.expires_at)
    rows.push(["Ends", `${formatInZone(job.expires_at, job.timezone)}, ${zoneLabel(job.timezone)} time`]);
  rows.push(
    ["Created", `${creatorName(job.created_by.actor)}, ${relTimeAgo(job.created_at)}`],
    ["Last changed", `${actorLabel(job.updated_by.actor)}, ${relTimeAgo(job.updated_at)}`],
    ["ID", <code key="id">{job.id}</code>],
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

function PastRuns({ runs, loading, error }: { runs: ScheduleRuns | null; loading: boolean; error: string | null }) {
  if (loading && !runs) return <Card padded={false} className={classes.list}><SkeletonRows rows={2} label="Loading runs" /></Card>;
  if (error && !runs) return <p className={classes.quiet}>Couldn't load past runs: {apiErrorMessage(error)}</p>;
  if (!runs || runs.runs.length === 0) return <p className={classes.quiet}>No runs in the last {runs?.days ?? 30} days.</p>;
  const tz = browserTimezone();
  return (
    <>
      <Card padded={false} className={classes.list}>
        {runs.runs.map((r) => {
          const t = runTone(r);
          return (
            <Link key={r.task_id} to={sessionLink(r.session_id)} className={classes.runRow}>
              <StatusMark status={t.status} label={t.label} />
              <span className={classes.runText}>
                {runWhen(r.started_at, tz)}
                {t.detail ? <small>{t.detail}</small> : null}
              </span>
              <span className={classes.runEnd}>{r.status === "running" ? "Running" : durationText(r.duration_ms)}</span>
              <IconChevronRight size={16} stroke={1.8} className={classes.chevron} aria-hidden />
            </Link>
          );
        })}
      </Card>
      {runs.complete ? null : <p className={classes.quiet}>Showing the newest runs found; older ones in the last {runs.days} days may not be listed.</p>}
    </>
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

interface RunAlert {
  status: "failed" | "needs";
  title: string;
  detail: string;
  session: string;
}

/** What to say at the top about the last run, when it needs attention. */
function lastRunAlert(job: Schedule, runs: ScheduleRuns | null): RunAlert | null {
  const launch = job.last_run;
  if (launch?.status === "error")
    return { status: "failed", title: "The last run didn't start", detail: relTimeAgo(launch.time), session: launch.session_id };
  if (launch?.status === "maybe-dispatched")
    return {
      status: "needs",
      title: "The last run may not have started",
      detail: `Check its chat before running it again, ${relTimeAgo(launch.time)}`,
      session: launch.session_id,
    };
  const newest = runs?.runs[0];
  if (newest?.status === "failed")
    return {
      status: "failed",
      title: "The last run failed",
      detail: `${newest.error ?? "No reason recorded"}, ${relTimeAgo(newest.started_at)}`,
      session: newest.session_id,
    };
  return null;
}

function EditSchedule({
  detail,
  onSaved,
  reload,
}: {
  detail: ScheduleDetail & { job: Schedule };
  onSaved: (f: Flash, updated: Schedule | null) => void;
  reload: () => void;
}) {
  const api = useApi();
  const job = detail.job;
  const back = useBack(scheduleLink(job.id));
  const meta = useAsync(() => api.listSchedules(), []);
  return (
    <div className={classes.page}>
      <BackLink to={scheduleLink(job.id)}>{job.name}</BackLink>
      <PageHeader title="Edit schedule" />
      {meta.data ? (
        <ScheduleForm
          key={job.version}
          initial={formFromJob(job)}
          skills={meta.data.skills}
          sessionModes={meta.data.session_modes}
          limits={meta.data.limits}
          jobId={job.id}
          status={job.status}
          submitLabel="Save changes"
          onCancel={back}
          onReload={reload}
          onSubmit={async (form) => {
            const changes = changesFromForm(job, form);
            const changed = Object.keys(changes).length > 0;
            const updated = changed ? await api.updateSchedule(job.id, changes, job.version) : null;
            onSaved({ tone: "done", title: changed ? "Changes saved" : "Nothing changed" }, updated);
          }}
        />
      ) : meta.error ? (
        <Notice tone="failed" title="Couldn't load the form" action={<Button variant="secondary" onPress={meta.reload}>Try again</Button>}>
          {apiErrorMessage(meta.error)}
        </Notice>
      ) : (
        <SkeletonRows rows={4} label="Loading the form" />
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
  const [flash, setFlash] = useFlash();
  const [confirm, setConfirm] = useState<Confirmation | null>(null);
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
      <div className={classes.page}>
        <BackLink to={ROUTES.schedules}>Schedules</BackLink>
        <SkeletonRows rows={4} label="Loading schedule" />
      </div>
    );
  }
  if (error && !data) {
    return (
      <div className={classes.page}>
        <BackLink to={ROUTES.schedules}>Schedules</BackLink>
        <div className={classes.emptyBox}>
          {/ → 404: /.test(error) ? (
            <EmptyState
              icon={<IconAlertTriangle size={26} stroke={1.7} />}
              title="This schedule doesn't exist"
              action={<LinkButton to={ROUTES.schedules}>All schedules</LinkButton>}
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

  if (params.has("edit") && job && !job.check) {
    return (
      <EditSchedule
        detail={{ ...data, job }}
        reload={reload}
        onSaved={(f, updated) => {
          if (updated) setWritten(updated);
          navigate(scheduleLink(job.id), { replace: true, state: { flash: f } });
          reload();
        }}
      />
    );
  }

  const tone = jobTone(job);
  const sync = job ? syncHint(job) : null;
  const alert = job && !job.check ? lastRunAlert(job, runs.data) : null;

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

  const askRevert = (r: ScheduleRevision) =>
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

  const subtitle = (
    <span className={classes.meta}>
      <StatusPill status={tone.status}>{tone.label}</StatusPill>
      {sync ? <StatusPill status={sync.status}>{sync.label}</StatusPill> : null}
      {job ? <span>{scheduleWhen(job)}</span> : null}
    </span>
  );

  const actions = !job ? null : job.check ? (
    <div className={classes.actions}>
      <LinkButton to={sessionLink(job.check.session_id)}>Open chat</LinkButton>
      <Button variant="secondary" icon={<IconTrash size={16} stroke={1.8} />} onPress={askDelete} isDisabled={busy} className={classes.dangerText}>
        {job.status === "active" ? "Cancel check" : "Delete"}
      </Button>
    </div>
  ) : (
    <div className={classes.actions}>
      <Button variant="primary" icon={<IconPlayerPlay size={15} stroke={2} />} onPress={runNow} isDisabled={busy} className={classes.grow}>
        {acting === "Run now" ? "Starting…" : "Run now"}
      </Button>
      <Button
        variant="secondary"
        icon={<IconPencil size={16} stroke={1.8} />}
        onPress={() => navigate({ pathname: scheduleLink(job.id), search: "?edit" })}
        isDisabled={busy}
        className={classes.grow}
      >
        Edit
      </Button>
      {canToggle(job) ? null : (
        <Button variant="secondary" onPress={resume} isDisabled={busy} className={classes.grow}>
          Resume
        </Button>
      )}
      <Menu
        label="More actions"
        placement="bottom end"
        trigger={
          <IconButton label="More actions" className={classes.touchIcon}>
            <IconDots size={18} stroke={1.8} />
          </IconButton>
        }
        items={[{ id: "delete", label: "Delete schedule", icon: <IconTrash size={16} stroke={1.8} />, danger: true }]}
        onAction={(a) => a === "delete" && askDelete()}
      />
    </div>
  );

  return (
    <div className={classes.page}>
      <BackLink to={ROUTES.schedules}>Schedules</BackLink>
      <PageHeader
        title={job?.name ?? deletedName(data) ?? id}
        subtitle={subtitle}
        actions={
          job && !job.check && canToggle(job) ? (
            <RowSwitch label={`${job.name} on schedule`} isSelected={enabled} onChange={toggle} isDisabled={busy} />
          ) : undefined
        }
      />
      {actions}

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
      {job && sync?.status === "failed" ? (
        <Notice tone="failed" title="Not synced with the scheduler">
          {sync.detail}. Strandly retries every hour.
        </Notice>
      ) : null}
      {!job ? (
        <Notice tone="none" title="This schedule was deleted">
          Its history stays: restore any version below.
        </Notice>
      ) : null}
      {alert ? (
        <Notice tone={alert.status} title={alert.title} action={<LinkButton to={sessionLink(alert.session)}>Open chat</LinkButton>}>
          {alert.detail}
        </Notice>
      ) : null}

      {job?.check ? (
        <>
          <Section title="What it checks" hint="Runs on its schedule; when it fires, it wakes the conversation that set it up.">
            <Prompt text={job.check.code} code />
          </Section>
          <Section title="Coming up">
            <ComingUp job={job} />
          </Section>
          <Section title="Details">
            <Facts rows={checkFacts(job)} />
          </Section>
        </>
      ) : job ? (
        <>
          <Section title="What Strandly does">
            <Prompt text={job.prompt} />
          </Section>
          <Section title="Coming up" hint={job.next_runs.length && job.timezone !== browserTimezone() ? `${zoneLabel(job.timezone)} time` : undefined}>
            <ComingUp job={job} />
          </Section>
          <Section title="Past runs">
            <PastRuns runs={runs.data} loading={runs.loading} error={runs.error} />
          </Section>
          <Section title="Details">
            <Facts rows={jobFacts(job)} />
          </Section>
        </>
      ) : null}

      <Section title="History">
        <History revisions={data.revisions} current={job} onRevert={askRevert} />
      </Section>

      <ConfirmSheet
        confirm={confirm}
        busy={busy}
        onClose={() => setConfirm(null)}
        // Closes on failure too, so the notice explaining it is not hidden behind the sheet.
        onConfirm={(c) => void act(c.label, c.run).finally(() => setConfirm(null))}
      />
    </div>
  );
}
