/**
 * The create / edit form for a scheduled job, one column read top to bottom: its name as the
 * title (renamed in place), what Strandly should do (with its skill and conversation), when it
 * runs as one sentence over its next runs, and where results go with a preview of what arrives. A
 * pinned footer says the job (or, editing, what changes) beside the buttons. The server checks the
 * draft exactly as a save would, so its errors show on the fields before submitting.
 */
import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { Button as AriaButton, Input, TextArea, TextField as AriaTextField } from "react-aria-components";
import {
  IconAlertCircle,
  IconBrandGithub,
  IconBrandSlack,
  IconCheck,
  IconHash,
  IconLink,
  IconMessage,
  IconPencil,
  IconWand,
} from "@tabler/icons-react";
import { useApi } from "../../api/ApiContext";
import type { Schedule, ScheduleLimits, SchedulePreview, ScheduleRecipient, SessionMode } from "../../api/types";
import { Button, Frog, IconButton, Segmented } from "../../ui";
import { DeliveryPreview } from "./DeliveryPreview";
import { EndDate, People, PillSelect, TimeField, ZoneLink } from "./fields";
import {
  defaultDestination,
  editChanges,
  errorField,
  named,
  nameFromPrompt,
  nextRunsLine,
  resultWords,
  scheduledBy,
  sentenceCase,
  type ChangeRow,
  type ErrorField,
} from "./draft";
import { Notice } from "./parts";
import { scheduleWords } from "./runs";
import {
  apiErrorMessage,
  browserTimezone,
  changesFromForm,
  formErrors,
  isConflict,
  localDate,
  previewFromForm,
  SESSION_MODE_LABELS,
  WEEKDAYS,
  type NotifyKind,
  type ScheduleForm as Form,
  type Weekday,
} from "./schedule";
import classes from "./form.module.css";

const PREVIEW_DEBOUNCE_MS = 400;
/** The prompt's length shows once it passes this share of the limit. */
const COUNTER_FROM = 0.8;

type When = "once" | "daily" | "weekdays" | "weekly" | "hours" | "custom";
const FREQUENCIES: { id: When; label: string }[] = [
  { id: "once", label: "Once" },
  { id: "daily", label: "Every day" },
  { id: "weekdays", label: "Every weekday" },
  { id: "weekly", label: "Every week" },
  { id: "hours", label: "Every few hours" },
  { id: "custom", label: "Custom (cron)" },
];
const DAY_NAMES: Record<Weekday, string> = {
  MON: "Monday",
  TUE: "Tuesday",
  WED: "Wednesday",
  THU: "Thursday",
  FRI: "Friday",
  SAT: "Saturday",
  SUN: "Sunday",
};
const DAYS = WEEKDAYS.map((d) => ({ id: d, label: DAY_NAMES[d] }));
const HOURS = ["1", "2", "3", "4", "6", "8", "12"];
const MODE_ORDER: SessionMode[] = ["daily", "per-run", "single"];
/** React Aria keys are never empty: this stands for "no skill". */
const NO_SKILL = "__none";
type Dest = "slack_dm" | "github" | "strandly" | "slack";
const WHEN_FIELDS = ["onceDate", "custom", "everyHours", "endDate"] as const;

/** What the server said about the draft; `unreachable` holds why the check itself failed. */
interface Check {
  result: SchedulePreview | null;
  checking: boolean;
  unreachable: string | null;
}

/** The latest run's result, which an edit's preview shows as what arrives. */
export interface LatestResult {
  text: string | null;
  /** When it finished (ISO). */
  at: string | null;
}

const localClock = (iso: string | null | undefined) => {
  const t = iso ? Date.parse(iso) : NaN;
  return Number.isFinite(t) ? new Date(t).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" }) : "";
};

export function ScheduleForm({
  initial,
  skills,
  sessionModes,
  limits,
  recipients,
  job,
  latest,
  back,
  titleActions,
  notice,
  submitLabel,
  onSubmit,
  onCancel,
  onReload,
}: {
  initial: Form;
  skills: string[];
  sessionModes: SessionMode[];
  limits?: ScheduleLimits;
  /** Who a DM can go to (the viewer is `you`). */
  recipients: ScheduleRecipient[];
  /** Set when editing: the preview keeps that job's phase, and the footer says what changes. */
  job?: Schedule;
  latest?: LatestResult;
  /** The back link above the title. */
  back: ReactNode;
  /** Beside the title (History). */
  titleActions?: ReactNode;
  /** Under the title: what just happened here. */
  notice?: ReactNode;
  submitLabel: string;
  onSubmit: (form: Form) => Promise<void>;
  onCancel: () => void;
  /** Editing: drop these edits and load the job as it is now (offered after a 409). */
  onReload?: () => void;
}) {
  const api = useApi();
  const id = useId();
  const [form, setForm] = useState<Form>(initial);
  const [tried, setTried] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<{ message: string; conflict: boolean } | null>(null);
  const [check, setCheck] = useState<Check>({ result: null, checking: false, unreachable: null });
  const formRef = useRef<HTMLFormElement>(null);
  const set = <K extends keyof Form>(key: K, value: Form[K]) => setForm((f) => ({ ...f, [key]: value }));

  const draft = useMemo(() => named(form), [form]);
  const when: When = form.kind === "once" ? "once" : form.preset;
  const setWhen = (w: When) => setForm((f) => (w === "once" ? { ...f, kind: "once" } : { ...f, kind: "recurring", preset: w }));

  const spec = previewFromForm(draft, job?.id);
  const previewKey = JSON.stringify(spec);
  useEffect(() => {
    if (!spec.expression) {
      setCheck({ result: null, checking: false, unreachable: null });
      return;
    }
    setCheck((c) => ({ ...c, checking: true }));
    let live = true;
    const timer = setTimeout(() => {
      api
        .previewSchedule(JSON.parse(previewKey))
        .then((result) => live && setCheck({ result, checking: false, unreachable: null }))
        .catch((e) => live && setCheck({ result: null, checking: false, unreachable: apiErrorMessage(e) }));
    }, PREVIEW_DEBOUNCE_MS);
    return () => {
      live = false;
      clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api, previewKey]);

  // A typed time that isn't one shows at once; what else is missing shows after a save attempt;
  // what the server said shows on its field at once, and what it says about no field under When.
  const local = useMemo(() => formErrors(form, limits), [form, limits]);
  const missing = tried ? local : {};
  const { serverErrors, unplaced } = useMemo(() => {
    const out = new Map<ErrorField, string>();
    const rest: string[] = [];
    for (const message of check.result && !check.result.ok ? check.result.errors : []) {
      const field = errorField(message);
      if (!field) rest.push(sentenceCase(message));
      else if (!out.has(field)) out.set(field, sentenceCase(message));
    }
    if (saveError && !saveError.conflict) {
      const field = errorField(saveError.message);
      if (field && !out.has(field)) out.set(field, sentenceCase(saveError.message));
    }
    return { serverErrors: out, unplaced: rest };
  }, [check.result, saveError]);
  const whenError =
    local.time ?? local.onceTime ?? WHEN_FIELDS.map((k) => missing[k]).find(Boolean) ?? serverErrors.get("expression") ?? serverErrors.get("endDate");
  const promptError = missing.prompt ?? serverErrors.get("prompt");
  const urlError = missing.notifyUrl ?? serverErrors.get("notifyUrl");
  const peopleError = missing.notifyPeople ?? (form.notifyKind === "slack_dm" ? serverErrors.get("notifyKind") : undefined);
  const destError = form.notifyKind === "slack_dm" ? undefined : serverErrors.get("notifyKind");
  const optionError = serverErrors.get("skill") ?? serverErrors.get("sessionMode");

  const changes = useMemo(() => (job ? changesFromForm(job, draft) : {}), [job, draft]);
  const changed = (...keys: string[]) => keys.some((k) => k in changes);
  const changeRows = useMemo(() => (job ? editChanges(job, draft, recipients) : []), [job, draft, recipients]);

  const submit = async () => {
    setTried(true);
    setSaveError(null);
    if (Object.keys(formErrors(form, limits)).length > 0) {
      // After the errors render, move focus to the first field that has one.
      requestAnimationFrame(() => formRef.current?.querySelector<HTMLElement>("[aria-invalid=true]")?.focus());
      return;
    }
    setSaving(true);
    try {
      await onSubmit(draft);
    } catch (e) {
      setSaveError({ message: apiErrorMessage(e), conflict: isConflict(e) });
    } finally {
      setSaving(false);
    }
  };

  // A home-channel target is set only from that thread; here it can only be kept or cleared.
  const keptSlack = initial.notifyKind === "slack" && Boolean(initial.notifyChannel);
  const dest: Dest = form.notifyKind === "" ? "strandly" : form.notifyKind;
  const setDest = (d: Dest) =>
    setForm((f) => {
      const kind: NotifyKind = d === "strandly" ? "" : d;
      const people = kind === "slack_dm" && !f.notifyPeople.length ? defaultDestination(recipients).notifyPeople : f.notifyPeople;
      return { ...f, notifyKind: kind, notifyPeople: people };
    });
  const destinations: { value: Dest; label: ReactNode }[] = [
    ...(recipients.length || form.notifyKind === "slack_dm"
      ? [{ value: "slack_dm" as const, label: <DestLabel icon={<IconBrandSlack size={15} stroke={1.8} aria-hidden />} long="Slack DM" short="Slack DM" /> }]
      : []),
    // Four choices fit the column only with the shorter GitHub label.
    {
      value: "github",
      label: <DestLabel icon={<IconBrandGithub size={15} stroke={1.8} aria-hidden />} long={keptSlack ? "GitHub" : "GitHub issue or PR"} short="GitHub" />,
    },
    { value: "strandly", label: <DestLabel icon={<Frog size={15} />} long="Only in Strandly" short="Strandly" /> },
    ...(keptSlack
      ? [{ value: "slack" as const, label: <DestLabel icon={<IconHash size={15} stroke={1.8} aria-hidden />} long="Current Slack target" short="Channel" /> }]
      : []),
  ];

  const modes = MODE_ORDER.filter((m) => sessionModes.includes(m) || m === form.sessionMode);
  const skillOptions = [
    { id: NO_SKILL, label: "No skill" },
    ...[...new Set([...skills, ...(form.skill ? [form.skill] : [])])].map((s) => ({ id: s, label: s })),
  ];
  const hours = HOURS.includes(form.everyHours) || !form.everyHours ? HOURS : [...HOURS, form.everyHours].sort((a, b) => Number(a) - Number(b));
  const refused = Boolean(check.result && !check.result.ok);
  const nearLimit = limits && form.prompt.length >= limits.max_prompt_chars * COUNTER_FROM;
  const whenStatusId = `${id}-when-status`;
  const today = localDate(new Date(), form.timezone || "UTC");
  const timeInvalid = Boolean(local.time || local.onceTime || serverErrors.has("expression"));

  const previewBody = job ? (latest?.text ?? null) : null;
  const previewTime = job && latest?.text ? localClock(latest.at) : localClock(check.result?.ok ? check.result.next_runs[0] : null);

  return (
    <form
      ref={formRef}
      className={classes.form}
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
      noValidate
    >
      <header className={classes.head}>
        {back}
        <div className={classes.titleRow}>
          <NameTitle
            name={form.name}
            auto={nameFromPrompt(form.prompt)}
            revert={job?.name ?? ""}
            onRename={(name) => set("name", name)}
            error={serverErrors.get("name")}
          />
          {titleActions}
        </div>
        {serverErrors.get("name") ? <p className={classes.fieldError}>{serverErrors.get("name")}</p> : null}
      </header>
      {notice}
      {job?.status === "completed" ? (
        <Notice tone="none" title="This one-shot job has completed">
          Editing its details or time does not schedule it again. To run it again automatically, choose a future
          time, save, then select Resume.
        </Notice>
      ) : null}

      <section className={classes.section}>
        <h2 className={classes.heading}>
          <span id={`${id}-prompt`}>What should Strandly do?</span>
          {changed("prompt", "skill", "session_mode") ? <ChangedTag /> : null}
        </h2>
        <div className={`${classes.promptBox} ${promptError ? classes.promptBad : ""}`}>
          <AriaTextField aria-labelledby={`${id}-prompt`} value={form.prompt} onChange={(v) => set("prompt", v)} isInvalid={Boolean(promptError)}>
            <TextArea
              rows={3}
              className={classes.promptInput}
              aria-describedby={promptError ? `${id}-prompt-error` : undefined}
              placeholder="Look for tests that failed and then passed on main in the last day. Open an issue for each new one."
            />
          </AriaTextField>
          <div className={classes.promptBar}>
            <PillSelect
              variant="chip"
              label="Skill"
              icon={<IconWand size={15} stroke={1.8} aria-hidden />}
              value={form.skill || NO_SKILL}
              onChange={(v) => set("skill", v === NO_SKILL ? "" : v)}
              options={skillOptions}
              isInvalid={serverErrors.has("skill")}
            />
            <PillSelect
              variant="chip"
              label="Conversation"
              icon={<IconMessage size={15} stroke={1.8} aria-hidden />}
              value={form.sessionMode}
              onChange={(v) => set("sessionMode", v)}
              options={modes.map((m) => ({ id: m, label: SESSION_MODE_LABELS[m] ?? m }))}
              isInvalid={serverErrors.has("sessionMode")}
            />
            {nearLimit ? (
              <span className={classes.counter}>
                {form.prompt.length.toLocaleString()} of {limits.max_prompt_chars.toLocaleString()}
              </span>
            ) : null}
          </div>
        </div>
        {promptError || optionError ? (
          <p id={`${id}-prompt-error`} className={classes.fieldError}>
            {promptError ?? optionError}
          </p>
        ) : null}
      </section>

      <section className={classes.section}>
        <h2 className={classes.heading}>
          <span id={`${id}-when`}>When</span>
          {changed("expression", "timezone", "expires_at") ? <ChangedTag /> : null}
        </h2>
        <div className={classes.sentence} role="group" aria-labelledby={`${id}-when`}>
          <span className={classes.lead}>
            <PillSelect variant="strong" label="Repeats" value={when} onChange={setWhen} options={FREQUENCIES} />
          </span>
          {when === "once" ? (
            <>
              <span className={classes.word}>on</span>
              <input
                type="date"
                aria-label="Date"
                value={form.onceDate}
                min={today}
                onChange={(e) => set("onceDate", e.target.value)}
                aria-invalid={missing.onceDate || serverErrors.has("expression") ? true : undefined}
                aria-describedby={whenStatusId}
                className={`${classes.pill} ${classes.dateInput}`}
              />
              <span className={classes.word}>at</span>
              <TimeField value={form.onceTime} onChange={(v) => set("onceTime", v)} isInvalid={timeInvalid} describedBy={whenStatusId} />
            </>
          ) : when === "hours" ? (
            <>
              <PillSelect label="Hours apart" value={form.everyHours} onChange={(v) => set("everyHours", v)} options={hours.map((h) => ({ id: h, label: h }))} />
              <span className={classes.word}>{form.everyHours === "1" ? "hour apart" : "hours apart"}</span>
            </>
          ) : when === "custom" ? (
            <AriaTextField
              aria-label="Cron or rate expression"
              aria-describedby={whenStatusId}
              value={form.custom}
              onChange={(v) => set("custom", v)}
              isInvalid={Boolean(whenError)}
              className={classes.cronField}
            >
              <Input className={classes.cronInput} placeholder="cron(0 9 ? * MON-FRI *)" spellCheck={false} autoCorrect="off" autoCapitalize="none" />
            </AriaTextField>
          ) : (
            <>
              {when === "weekly" ? (
                <>
                  <span className={classes.word}>on</span>
                  <PillSelect label="Day" value={form.weekday} onChange={(d) => set("weekday", d)} options={DAYS} />
                </>
              ) : null}
              <span className={classes.word}>at</span>
              <TimeField value={form.time} onChange={(v) => set("time", v)} isInvalid={timeInvalid} describedBy={whenStatusId} />
            </>
          )}
          {when === "hours" ? null : <ZoneLink value={form.timezone} onChange={(tz) => set("timezone", tz)} />}
          {form.kind === "recurring" ? (
            <span className={classes.unit}>
              <span className={classes.word}>until</span>
              <EndDate value={form.endDate} onChange={(d) => set("endDate", d)} min={today} isInvalid={Boolean(missing.endDate || serverErrors.has("endDate"))} />
            </span>
          ) : null}
        </div>
        <WhenStatus id={whenStatusId} error={whenError ?? unplaced[0]} check={check} expression={spec.expression} timezone={draft.timezone} job={job} />
      </section>

      <section className={classes.section}>
        <h2 className={classes.heading}>
          <span>Send results to</span>
          {changed("notify") ? <ChangedTag /> : null}
        </h2>
        <Segmented label="Send results to" value={dest} onChange={setDest} options={destinations} className={classes.dest} />
        {dest === "slack_dm" ? (
          <People people={form.notifyPeople} recipients={recipients} onChange={(p) => set("notifyPeople", p)} />
        ) : dest === "github" ? (
          <GithubLink value={form.notifyUrl} onChange={(v) => set("notifyUrl", v)} error={urlError} />
        ) : dest === "slack" ? (
          <p className={classes.data}>
            <IconHash size={15} stroke={1.8} aria-hidden />
            Posts in {form.notifyChannel}
            {form.notifyThread ? `, thread ${form.notifyThread},` : ""} while it is the home channel
          </p>
        ) : null}
        {peopleError || destError ? <p className={classes.fieldError}>{peopleError ?? destError}</p> : null}
        {dest === "strandly" ? null : (
          <div className={classes.preview}>
            <div className={classes.previewLabel}>Preview</div>
            <DeliveryPreview
              kind={dest === "github" ? "github" : "slack"}
              name={draft.name || "New schedule"}
              body={previewBody}
              time={previewTime}
              by={scheduledBy(job, recipients)}
            />
          </div>
        )}
      </section>

      <div className={classes.bar}>
        {saveError ? (
          <div className={classes.barNotice}>
            <Notice
              tone="failed"
              title={saveError.conflict ? "Someone else changed this schedule" : "Not saved"}
              action={
                saveError.conflict && onReload ? (
                  <Button variant="secondary" onPress={onReload}>
                    Reload
                  </Button>
                ) : undefined
              }
            >
              {saveError.conflict
                ? "It changed after you opened it, so your edits were not saved. Reload to see the latest version, then make your change again."
                : sentenceCase(saveError.message)}
            </Notice>
          </div>
        ) : null}
        <div className={classes.barIn}>
          {job ? (
            <EditSummary rows={changeRows} />
          ) : (
            <span className={classes.summary} aria-live="polite">
              <b>{spec.expression ? scheduleWords({ expression: spec.expression, timezone: draft.timezone }) : "Not scheduled yet"}</b>
              <span>{resultWords(form, recipients)}</span>
            </span>
          )}
          <div className={classes.barActions}>
            <Button variant="secondary" onPress={onCancel} isDisabled={saving} className={classes.cancel}>
              Cancel
            </Button>
            <Button type="submit" variant="primary" isDisabled={saving || refused || (job !== undefined && !changeRows.length)} className={classes.save}>
              {saving ? "Saving…" : submitLabel}
            </Button>
          </div>
        </div>
      </div>
    </form>
  );
}

function ChangedTag() {
  return <span className={classes.changed}>Changed</span>;
}

function DestLabel({ icon, long, short }: { icon: ReactNode; long: string; short: string }) {
  return (
    <>
      {icon}
      <span className={classes.long}>{long}</span>
      <span className={classes.short}>{short}</span>
    </>
  );
}

/**
 * The job's name as the page title, renamed in place. An empty name shows the one taken from the
 * prompt; clearing a new job's name goes back to it, and clearing an edit's keeps the old one.
 */
function NameTitle({
  name,
  auto,
  revert,
  onRename,
  error,
}: {
  name: string;
  auto: string;
  revert: string;
  onRename: (name: string) => void;
  error?: string;
}) {
  const [editing, setEditing] = useState(false);
  const [text, setText] = useState("");
  const shown = name || auto;
  const done = (keep: boolean) => {
    setEditing(false);
    if (!keep) return;
    const next = text.trim();
    // Confirming the name taken from the prompt keeps following the prompt.
    onRename(!next ? revert : !name && next === auto ? "" : next);
  };
  if (editing) {
    return (
      <AriaTextField aria-label="Name" value={text} onChange={setText} isInvalid={Boolean(error)} className={classes.titleField} autoFocus>
        <Input
          className={classes.titleInput}
          placeholder={auto || "New schedule"}
          maxLength={200}
          onFocus={(e) => e.currentTarget.select()}
          onBlur={() => done(true)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              done(true);
            } else if (e.key === "Escape") {
              e.preventDefault();
              done(false);
            }
          }}
        />
      </AriaTextField>
    );
  }
  const start = () => {
    setText(shown);
    setEditing(true);
  };
  return (
    <h1 className={classes.title}>
      <AriaButton className={`${classes.titleText} ${shown ? "" : classes.titleEmpty}`} onPress={start}>
        {shown || "New schedule"}
      </AriaButton>
      <IconButton label="Rename" onPress={start} className={classes.pencil}>
        <IconPencil size={18} stroke={1.8} />
      </IconButton>
    </h1>
  );
}

function GithubLink({ value, onChange, error }: { value: string; onChange: (v: string) => void; error?: string }) {
  return (
    <AriaTextField aria-label="Issue or PR link" value={value} onChange={onChange} isInvalid={Boolean(error)} type="url" className={classes.linkField}>
      <div className={classes.linkBox}>
        <IconLink size={15} stroke={1.8} aria-hidden />
        <Input className={classes.linkInput} placeholder="https://github.com/owner/repo/issues/123" spellCheck={false} />
      </div>
      {error ? <p className={classes.fieldError}>{error}</p> : null}
    </AriaTextField>
  );
}

function quietRuns(job?: Schedule): string {
  if (job?.status === "paused") return "No runs while it is paused";
  if (job?.status === "completed") return "It has run, and saving doesn't schedule it again";
  if (job?.status === "expired") return "No runs: it has expired";
  return "No upcoming runs";
}

/** The one line under When: an error, the check in flight, or the next runs. */
function WhenStatus({
  id,
  error,
  check,
  expression,
  timezone,
  job,
}: {
  id: string;
  error?: string;
  check: Check;
  expression: string;
  timezone: string;
  job?: Schedule;
}) {
  const { result } = check;
  let body: ReactNode = null;
  let bad = false;
  if (error) {
    bad = true;
    body = (
      <>
        <IconAlertCircle size={15} stroke={1.8} aria-hidden />
        <span>{error}</span>
      </>
    );
  } else if (!expression || (result && !result.ok)) {
    body = null;
  } else if (check.unreachable) {
    bad = true;
    body = (
      <>
        <IconAlertCircle size={15} stroke={1.8} aria-hidden />
        <span>Couldn&apos;t check the schedule: {sentenceCase(check.unreachable)}</span>
      </>
    );
  } else if (!result) {
    body = (
      <>
        <span className={classes.spin} aria-hidden />
        <span>Checking the next runs…</span>
      </>
    );
  } else {
    const line = nextRunsLine(result.next_runs, timezone, browserTimezone());
    body = line ? (
      <>
        <IconCheck size={15} stroke={2} className={classes.statusOk} aria-hidden />
        <span>{line}</span>
      </>
    ) : (
      <span>{quietRuns(job)}</span>
    );
  }
  return (
    <p
      id={id}
      className={`${classes.status} ${bad ? classes.statusBad : ""}`}
      aria-live="polite"
      aria-busy={check.checking}
      data-stale={check.checking && result ? true : undefined}
    >
      {body}
    </p>
  );
}

/** Editing: how many changes, and each as old struck through then new. */
function EditSummary({ rows }: { rows: ChangeRow[] }) {
  return (
    <span className={classes.summary} aria-live="polite">
      <b>{rows.length ? `${rows.length === 1 ? "1 change" : `${rows.length} changes`} · applies from the next run` : "No changes yet"}</b>
      {rows.length ? (
        <span className={classes.changeList}>
          {rows.map((c, i) => (
            <span key={c.label}>
              {i ? " · " : ""}
              {c.label}:{" "}
              {c.from !== undefined ? (
                <>
                  <s>{c.from}</s> →{" "}
                </>
              ) : null}
              {c.to}
            </span>
          ))}
        </span>
      ) : null}
    </span>
  );
}
