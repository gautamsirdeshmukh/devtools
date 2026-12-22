/**
 * The create / edit form for a scheduled job, on one page: what Strandly should do, when, where
 * results go and, behind More options, the rest. A preview card says the job in one sentence and
 * lists its next runs; the server checks the draft exactly as a save would, so its errors show on
 * the fields before submitting. On phones the card folds into a bar above the save button.
 */
import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import {
  Button as AriaButton,
  Disclosure,
  DisclosurePanel,
  Input,
  Label,
  Text,
  TextArea,
  TextField as AriaTextField,
} from "react-aria-components";
import {
  IconAlertCircle,
  IconBrandGithub,
  IconCheck,
  IconChevronRight,
  IconChevronUp,
  IconClock,
  IconHash,
  IconInfoCircle,
  IconLink,
  IconMessage,
  IconX,
} from "@tabler/icons-react";
import { useApi } from "../../api/ApiContext";
import type { Schedule, ScheduleLimits, SchedulePreview, SessionMode } from "../../api/types";
import { relTimeAgo } from "../../lib/format";
import { Button, Segmented, Select, TextField } from "../../ui";
import { ChoiceCards, ChoiceChips, DayPicker, PillSelect, StartOff, timeOptions, ZoneLink, type CardOption } from "./fields";
import { CONVERSATION_WORDS, editChanges, errorField, named, nameFromPrompt, runRows, sentenceCase, type ChangeRow, type ErrorField } from "./draft";
import { Notice } from "./parts";
import { jobSentence, scheduleWords, zoneWords, type SentencePart } from "./runs";
import {
  apiErrorMessage,
  browserTimezone,
  changesFromForm,
  formErrors,
  isConflict,
  notifyFor,
  previewFromForm,
  zoneLabel,
  type NotifyKind,
  type ScheduleForm as Form,
} from "./schedule";
import classes from "./form.module.css";

const PREVIEW_DEBOUNCE_MS = 400;
/** The prompt's length shows once it passes this share of the limit. */
const COUNTER_FROM = 0.8;

type When = "once" | "daily" | "weekdays" | "weekly" | "hours" | "custom";
const WHEN_OPTIONS: { value: When; label: string }[] = [
  { value: "once", label: "Once" },
  { value: "daily", label: "Every day" },
  { value: "weekdays", label: "Weekdays" },
  { value: "weekly", label: "Weekly" },
  { value: "hours", label: "Every N hours" },
  { value: "custom", label: "Custom" },
];
const HOURS = ["1", "2", "3", "4", "6", "8", "12"];
const MODE_ORDER: SessionMode[] = ["daily", "per-run", "single"];
const MODE_HELP: Record<string, string> = {
  daily: "Runs on the same day continue one conversation.",
  "per-run": "Every run starts a new conversation.",
  single: "Every run continues the same conversation.",
};
const MORE_FIELDS: ErrorField[] = ["name", "skill", "sessionMode", "endDate"];
const WHEN_FIELDS = ["onceDate", "onceTime", "time", "everyHours", "custom"] as const;

/** The minimum interval in words: "hour", "2 hours", "90 minutes". */
function intervalText(minutes: number): string {
  if (minutes === 60) return "hour";
  return minutes % 60 === 0 ? `${minutes / 60} hours` : `${minutes} minutes`;
}

/** What the server said about the draft; `unreachable` holds why the check itself failed. */
interface Check {
  result: SchedulePreview | null;
  checking: boolean;
  unreachable: string | null;
}

export function ScheduleForm({
  initial,
  skills,
  sessionModes,
  limits,
  job,
  submitLabel,
  onSubmit,
  onCancel,
  onReload,
}: {
  initial: Form;
  skills: string[];
  sessionModes: SessionMode[];
  limits?: ScheduleLimits;
  /** Set when editing: the preview keeps that job's phase, and the form shows what changed. */
  job?: Schedule;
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
  const [moreOpen, setMoreOpen] = useState(false);
  const [dockOpen, setDockOpen] = useState(false);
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

  // What the form is missing shows after a save attempt; what the server said shows on its field at once.
  const missing = useMemo(() => (tried ? formErrors(form, limits) : {}), [tried, form, limits]);
  const serverErrors = useMemo(() => {
    const out = new Map<ErrorField, string>();
    const said = [...(check.result && !check.result.ok ? check.result.errors : []), ...(saveError && !saveError.conflict ? [saveError.message] : [])];
    for (const message of said) {
      const field = errorField(message);
      if (field && !out.has(field)) out.set(field, sentenceCase(message));
    }
    return out;
  }, [check.result, saveError]);
  const whenError = WHEN_FIELDS.map((k) => missing[k]).find(Boolean) ?? serverErrors.get("expression");
  const promptError = missing.prompt ?? serverErrors.get("prompt");
  const urlError = missing.notifyUrl ?? serverErrors.get("notifyUrl");
  const endError = missing.endDate ?? serverErrors.get("endDate");
  const moreError = MORE_FIELDS.some((f) => serverErrors.has(f)) || Boolean(missing.endDate);

  const changes = useMemo(() => (job ? changesFromForm(job, draft) : {}), [job, draft]);
  const changed = (...keys: string[]) => keys.some((k) => k in changes);

  const submit = async () => {
    setTried(true);
    setSaveError(null);
    const errors = formErrors(form, limits);
    if (Object.keys(errors).length > 0) {
      if (errors.endDate) setMoreOpen(true);
      // After the errors render, move focus to the first field that has one.
      requestAnimationFrame(() => formRef.current?.querySelector<HTMLElement>("[aria-invalid=true]")?.focus());
      return;
    }
    setSaving(true);
    try {
      await onSubmit(draft);
    } catch (e) {
      const message = apiErrorMessage(e);
      setSaveError({ message, conflict: isConflict(e) });
      const field = errorField(message);
      if (field && MORE_FIELDS.includes(field)) setMoreOpen(true);
    } finally {
      setSaving(false);
    }
  };

  const keptSlack = initial.notifyKind === "slack" && Boolean(initial.notifyChannel);
  const destinations: CardOption<NotifyKind>[] = [
    { value: "", icon: <IconMessage size={15} stroke={1.8} aria-hidden />, title: "In Strandly", description: "Read it in the run's chat" },
    // A home-channel target is set only from that thread; here it can only be kept or cleared.
    ...(keptSlack
      ? [
          {
            value: "slack" as const,
            icon: <IconHash size={15} stroke={1.8} aria-hidden />,
            title: "Current Slack target",
            description: initial.notifyThread ? "Its home-channel thread" : "The home channel",
          },
        ]
      : []),
    { value: "github", icon: <IconBrandGithub size={15} stroke={1.8} aria-hidden />, title: "A GitHub issue or PR", description: "Comments there each run" },
  ];
  const modes = MODE_ORDER.filter((m) => sessionModes.includes(m));
  const hours = HOURS.includes(form.everyHours) || !form.everyHours ? HOURS : [...HOURS, form.everyHours].sort((a, b) => Number(a) - Number(b));
  const refused = Boolean(check.result && !check.result.ok);
  const nearLimit = limits && form.prompt.length >= limits.max_prompt_chars * COUNTER_FROM;
  const whenErrorId = `${id}-when-help`;

  const preview = (
    <PreviewBody
      check={check}
      draft={draft}
      expression={spec.expression}
      job={job}
      changes={job ? editChanges(job, draft) : []}
      startsOff={!job && !form.enabled}
    />
  );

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
      {job?.status === "completed" ? (
        <Notice tone="none" title="This one-shot job has completed">
          Editing its details or time does not schedule it again. To run it again automatically, choose a future
          time, save, then select Resume.
        </Notice>
      ) : null}
      <div className={classes.cols}>
        <div className={classes.main}>
          <section className={classes.section}>
            <h2 className={classes.question}>
              <span id={`${id}-prompt`}>What should Strandly do?</span>
              {changed("prompt") ? <ChangedTag /> : null}
            </h2>
            <AriaTextField
              aria-labelledby={`${id}-prompt`}
              value={form.prompt}
              onChange={(v) => set("prompt", v)}
              isInvalid={Boolean(promptError)}
              className={`${classes.promptBox} ${promptError ? classes.promptBad : ""}`}
            >
              <TextArea
                rows={3}
                className={classes.promptInput}
                placeholder="Look for tests that failed and then passed on main in the last day. Open an issue for each new one."
              />
              <div className={classes.promptFoot}>
                {promptError ? (
                  <Text slot="errorMessage" className={classes.footError}>
                    <IconAlertCircle size={14} stroke={1.8} aria-hidden />
                    {promptError}
                  </Text>
                ) : (
                  <Text slot="description" className={classes.footHint}>
                    <IconInfoCircle size={14} stroke={1.8} aria-hidden />
                    Strandly gets this as a message on every run.
                  </Text>
                )}
                {nearLimit ? (
                  <span className={classes.counter}>
                    {form.prompt.length.toLocaleString()} of {limits.max_prompt_chars.toLocaleString()}
                  </span>
                ) : null}
              </div>
            </AriaTextField>
          </section>

          <section className={classes.section}>
            <h2 className={classes.heading}>
              <span id={`${id}-when`}>When</span>
              {changed("expression", "timezone") ? <ChangedTag /> : null}
            </h2>
            <ChoiceChips labelledBy={`${id}-when`} value={when} onChange={setWhen} options={WHEN_OPTIONS} />
            <div className={classes.whenRow}>
              {when === "once" ? (
                <>
                  <span className={classes.word}>On</span>
                  <input
                    type="date"
                    aria-label="Date"
                    value={form.onceDate}
                    onChange={(e) => set("onceDate", e.target.value)}
                    aria-invalid={missing.onceDate || serverErrors.has("expression") ? true : undefined}
                    aria-describedby={whenError ? whenErrorId : undefined}
                    className={`${classes.pill} ${classes.dateInput}`}
                  />
                  <span className={classes.word}>at</span>
                  <TimePill value={form.onceTime} onChange={(v) => set("onceTime", v)} />
                </>
              ) : when === "hours" ? (
                <>
                  <span className={classes.word}>Every</span>
                  <PillSelect label="Hours between runs" value={form.everyHours} onChange={(v) => set("everyHours", v)} options={hours.map((h) => ({ id: h, label: h }))} />
                  <span className={classes.word}>{form.everyHours === "1" ? "hour" : "hours"}</span>
                </>
              ) : when === "custom" ? (
                <AriaTextField
                  aria-label="Cron or rate expression"
                  aria-describedby={whenErrorId}
                  value={form.custom}
                  onChange={(v) => set("custom", v)}
                  isInvalid={Boolean(whenError)}
                  className={classes.cronField}
                >
                  <Input className={classes.cronInput} placeholder="cron(0 9 ? * MON-FRI *)" spellCheck={false} autoCorrect="off" autoCapitalize="none" />
                  {whenError ? <IconAlertCircle size={16} stroke={1.8} className={classes.cronMark} aria-hidden /> : null}
                </AriaTextField>
              ) : (
                <>
                  {when === "weekly" ? (
                    <>
                      <span className={`${classes.word} ${classes.wideOnly}`}>On</span>
                      <DayPicker value={form.weekday} onChange={(d) => set("weekday", d)} />
                      <span className={classes.break} aria-hidden />
                    </>
                  ) : null}
                  <span className={classes.word}>at</span>
                  <TimePill value={form.time} onChange={(v) => set("time", v)} />
                </>
              )}
              {when === "hours" ? null : <ZoneLink value={form.timezone} onChange={(tz) => set("timezone", tz)} />}
            </div>
            {whenError ? (
              <p id={whenErrorId} className={classes.fieldError}>
                {whenError}
              </p>
            ) : when === "custom" ? (
              <p id={whenErrorId} className={classes.help}>
                A cron or rate expression, like <code>rate(2 hours)</code>. It runs at most once every{" "}
                {intervalText(limits?.min_interval_minutes ?? 60)}.
              </p>
            ) : null}
          </section>

          <section className={classes.section}>
            <h2 className={classes.heading}>
              <span id={`${id}-where`}>Where results go</span>
              {changed("notify") ? <ChangedTag /> : null}
            </h2>
            <ChoiceCards labelledBy={`${id}-where`} value={form.notifyKind} onChange={(v) => set("notifyKind", v)} options={destinations} />
            {form.notifyKind === "github" ? (
              <GithubLink value={form.notifyUrl} onChange={(v) => set("notifyUrl", v)} error={urlError} />
            ) : form.notifyKind === "slack" ? (
              <p className={classes.help}>
                Runs post to {form.notifyChannel}
                {form.notifyThread ? ` (thread ${form.notifyThread})` : ""} only while it is the team&apos;s enabled home channel.
              </p>
            ) : keptSlack ? (
              <p className={classes.help}>Saving removes its Slack target.</p>
            ) : null}
            {serverErrors.get("notifyKind") ? <p className={classes.fieldError}>{serverErrors.get("notifyKind")}</p> : null}
          </section>

          <Disclosure isExpanded={moreOpen} onExpandedChange={setMoreOpen} className={classes.more}>
            <AriaButton slot="trigger" className={classes.moreButton}>
              <IconChevronRight size={15} stroke={1.8} className={classes.moreChevron} aria-hidden />
              More options
              {changed("name", "skill", "session_mode", "expires_at") ? <ChangedTag /> : null}
              {moreError ? (
                <small className={classes.moreError}>Check these options</small>
              ) : (
                <small className={classes.moreHint}>Skill, conversation, end date, name</small>
              )}
            </AriaButton>
            <DisclosurePanel className={classes.morePanel}>
              <div className={classes.moreGrid}>
                <div>
                  <Select
                    label="Skill"
                    description="Loaded before the prompt."
                    value={form.skill}
                    onChange={(v) => set("skill", v)}
                    options={[{ id: "", label: "None" }, ...skills.map((s) => ({ id: s, label: s }))]}
                  />
                  {serverErrors.get("skill") ? <p className={classes.fieldError}>{serverErrors.get("skill")}</p> : null}
                </div>
                {form.kind === "recurring" ? (
                  <TextField
                    type="date"
                    label="Ends"
                    value={form.endDate}
                    onChange={(v) => set("endDate", v)}
                    error={endError}
                    description={`The last day it runs, in ${zoneLabel(form.timezone)} time. Empty: as long as the deployment allows.`}
                  />
                ) : null}
                <div className={classes.full} role="group" aria-labelledby={`${id}-mode`}>
                  <span className={classes.label} id={`${id}-mode`}>
                    Conversation
                  </span>
                  <Segmented
                    label="Conversation"
                    fullWidth
                    value={form.sessionMode}
                    onChange={(v) => set("sessionMode", v)}
                    options={modes.map((m) => ({ value: m, label: CONVERSATION_WORDS[m] ?? m }))}
                  />
                  <small className={serverErrors.has("sessionMode") ? classes.fieldError : classes.help}>
                    {serverErrors.get("sessionMode") ?? MODE_HELP[form.sessionMode]}
                  </small>
                </div>
                <TextField
                  label="Name"
                  value={form.name}
                  onChange={(v) => set("name", v)}
                  error={serverErrors.get("name")}
                  placeholder={nameFromPrompt(form.prompt) || "Flaky test sweep"}
                  description="Empty: named from the prompt."
                  className={classes.full}
                />
              </div>
            </DisclosurePanel>
          </Disclosure>

          {job ? null : <StartOff isSelected={!form.enabled} onChange={(off) => set("enabled", !off)} className={classes.phoneOnly} />}
        </div>

        <aside className={classes.side} aria-label="Preview">
          <div className={classes.summary}>
            <PreviewHead draft={draft} job={job} />
            {preview}
          </div>
        </aside>
      </div>

      {dockOpen ? <div className={classes.scrim} onClick={() => setDockOpen(false)} aria-hidden /> : null}
      <div
        className={`${classes.bar} ${dockOpen ? classes.barOpen : ""}`}
        onKeyDown={(e) => {
          if (e.key === "Escape" && dockOpen) setDockOpen(false);
        }}
      >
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
          <DockSummary check={check} draft={draft} expression={spec.expression} job={job} open={dockOpen} panelId={`${id}-dock`} onToggle={() => setDockOpen((o) => !o)} />
          {dockOpen ? (
            <div className={classes.dockPanel} id={`${id}-dock`}>
              {preview}
            </div>
          ) : null}
          {job ? (
            <span className={classes.barNote}>
              <IconInfoCircle size={14} stroke={1.8} aria-hidden />
              Changes take effect on the next run.
            </span>
          ) : (
            <StartOff isSelected={!form.enabled} onChange={(off) => set("enabled", !off)} className={classes.wideOnly} />
          )}
          <div className={classes.barActions}>
            <Button variant="secondary" onPress={onCancel} isDisabled={saving} className={classes.wideOnly}>
              Cancel
            </Button>
            <Button type="submit" variant="primary" isDisabled={saving || refused} className={classes.save}>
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

function TimePill({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const options = useMemo(() => timeOptions(value), [value]);
  return <PillSelect label="Time" value={value} onChange={onChange} options={options} icon={<IconClock size={15} stroke={1.8} aria-hidden />} />;
}

function GithubLink({ value, onChange, error }: { value: string; onChange: (v: string) => void; error?: string }) {
  return (
    <AriaTextField value={value} onChange={onChange} isInvalid={Boolean(error)} type="url" className={classes.linkField}>
      <Label className={classes.label}>Issue or PR link</Label>
      <div className={classes.linkBox}>
        <IconLink size={15} stroke={1.8} aria-hidden />
        <Input className={classes.linkInput} placeholder="https://github.com/owner/repo/issues/123" spellCheck={false} />
      </div>
      {error ? (
        <Text slot="errorMessage" className={classes.fieldError}>
          {error}
        </Text>
      ) : null}
    </AriaTextField>
  );
}

function Sentence({ parts }: { parts: SentencePart[] }) {
  return (
    <p className={classes.sentence}>
      {parts.map((p, i) => (p.strong ? <b key={i}>{p.text}</b> : <span key={i}>{p.text}</span>))}
    </p>
  );
}

/** The job's state for the preview's header: "Starts on", "On · last run 2h ago". */
function stateLine(draft: Form, job?: Schedule): string {
  if (!job) return draft.enabled ? "Starts on" : "Starts turned off";
  const state = job.status === "active" ? "On" : job.status.charAt(0).toUpperCase() + job.status.slice(1);
  return job.last_run ? `${state} · last run ${relTimeAgo(job.last_run.time)}` : state;
}

function PreviewHead({ draft, job }: { draft: Form; job?: Schedule }) {
  return (
    <div className={classes.cardHead}>
      <span className={classes.cardIcon} aria-hidden>
        <IconClock size={18} stroke={1.8} />
      </span>
      <span className={classes.cardName}>
        <b>{draft.name || "New schedule"}</b>
        <small>{stateLine(draft, job)}</small>
      </span>
      <span className={classes.previewTag}>Preview</span>
    </div>
  );
}

function quietRuns(job: Schedule | undefined, startsOff: boolean): string {
  if (startsOff) return "It starts turned off, so it won't run until you turn it on.";
  if (job?.status === "paused") return "It is paused, so it won't run until you turn it on.";
  if (job?.status === "completed") return "It has run. Saving doesn't schedule it again.";
  if (job?.status === "expired") return "It has expired, so it won't run again.";
  return "No upcoming runs.";
}

/** The sentence, the next runs or the server's refusal, an edit's changes, and how fresh the check is. */
function PreviewBody({
  check,
  draft,
  expression,
  job,
  changes,
  startsOff,
}: {
  check: Check;
  draft: Form;
  expression: string;
  job?: Schedule;
  changes: ChangeRow[];
  startsOff: boolean;
}) {
  const { result } = check;
  const valid = Boolean(result?.ok);
  const sentence = jobSentence(
    { expression, timezone: draft.timezone, prompt: draft.prompt, skill: draft.skill || null, notify: notifyFor(draft) },
    { when: valid },
  );
  const rows = result?.ok ? runRows(result.next_runs, draft.timezone, browserTimezone()) : [];
  const local = rows.some((r) => r.local);
  let runs: ReactNode;
  if (result && !result.ok) {
    runs = (
      <div className={classes.refused}>
        <IconAlertCircle size={18} stroke={1.8} aria-hidden />
        <div>
          <b>The server can&apos;t use this schedule</b>
          {result.errors.map((e) => (
            <p key={e}>{sentenceCase(e)}</p>
          ))}
        </div>
      </div>
    );
  } else if (check.unreachable) {
    runs = <p className={classes.quiet}>{sentenceCase(check.unreachable)}</p>;
  } else if (!result) {
    runs = <p className={classes.quiet}>{expression ? "Checking the next runs…" : "Pick when it runs to see its next runs."}</p>;
  } else if (!rows.length) {
    runs = <p className={classes.quiet}>{quietRuns(job, startsOff)}</p>;
  } else {
    runs = (
      <table className={classes.runs}>
        <thead>
          <tr>
            <th scope="col">{rows.length === 1 ? "Runs once" : `Next ${rows.length} runs`}</th>
            <th scope="col">{zoneLabel(draft.timezone)}</th>
            {local ? <th scope="col">Your time</th> : null}
          </tr>
        </thead>
        <tbody>
          {rows.map((r) => (
            <tr key={r.key}>
              <td>{r.day}</td>
              <td>{r.time}</td>
              {local ? <td className={classes.localTime}>{r.local}</td> : null}
            </tr>
          ))}
        </tbody>
      </table>
    );
  }
  return (
    <>
      <Sentence parts={sentence} />
      <div className={classes.cardBlock}>
        {runs}
        {!job && valid && rows.length && /^rate\(/.test(expression) ? <p className={classes.note}>Counted from when you save it.</p> : null}
      </div>
      {changes.length ? (
        <div className={classes.cardBlock}>
          <h3 className={classes.blockTitle}>{changes.length === 1 ? "1 change" : `${changes.length} changes`}</h3>
          <dl className={classes.changes}>
            {changes.map((c) => (
              <div key={c.label} className={classes.change}>
                <dt>{c.label}</dt>
                <dd>
                  {c.from !== undefined ? (
                    <>
                      <s>{c.from}</s>
                      <IconChevronRight size={12} stroke={1.8} aria-label="to" />
                    </>
                  ) : null}
                  <b>{c.to}</b>
                </dd>
              </div>
            ))}
          </dl>
        </div>
      ) : null}
      <p className={classes.checked} aria-live="polite">
        {check.checking ? (
          <>
            <span className={classes.spin} aria-hidden />
            Checking with the server…
          </>
        ) : result && !result.ok ? (
          <>
            <IconX size={14} stroke={2} className={classes.checkedBad} aria-hidden />
            Fix the schedule to {job ? "save" : "create"} it
          </>
        ) : check.unreachable ? (
          <>
            <IconAlertCircle size={14} stroke={1.8} className={classes.checkedBad} aria-hidden />
            Couldn&apos;t check it with the server
          </>
        ) : result ? (
          <>
            <IconCheck size={14} stroke={2} className={classes.checkedOk} aria-hidden />
            Checked with the server just now
          </>
        ) : null}
      </p>
    </>
  );
}

/** Phones: the preview as one line above the save button; pressing it opens the whole preview. */
function DockSummary({
  check,
  draft,
  expression,
  job,
  open,
  panelId,
  onToggle,
}: {
  check: Check;
  draft: Form;
  expression: string;
  job?: Schedule;
  open: boolean;
  panelId: string;
  onToggle: () => void;
}) {
  const { result } = check;
  const bad = Boolean(result && !result.ok);
  let text: ReactNode;
  if (result && !result.ok) {
    text = (
      <>
        <b>Can&apos;t {job ? "save" : "create"}:</b> {sentenceCase(result.errors[0] ?? "")}
      </>
    );
  } else if (result?.ok) {
    const next = result.next_runs[0] ? runRows([result.next_runs[0]], draft.timezone, draft.timezone)[0] : undefined;
    // The zone is in the full preview; the one line keeps to the schedule.
    const words = scheduleWords({ expression, timezone: draft.timezone }).replace(` ${zoneWords(draft.timezone)}`, "");
    text = (
      <>
        <b>{words}</b>
        <span> · {next ? `next ${next.day.slice(0, 3)} ${next.time.replace(":00 ", " ")}` : "no runs yet"}</span>
      </>
    );
  } else {
    text = <b>{check.checking ? "Checking…" : expression ? "Couldn't check it" : "Pick when it runs"}</b>;
  }
  return (
    <AriaButton
      className={`${classes.dockBar} ${bad ? classes.dockBad : ""}`}
      aria-expanded={open}
      aria-controls={open ? panelId : undefined}
      onPress={onToggle}
    >
      {bad ? <IconAlertCircle size={18} stroke={1.8} aria-hidden /> : <IconClock size={18} stroke={1.8} aria-hidden />}
      <span className={classes.dockText}>{text}</span>
      <IconChevronUp size={18} stroke={1.8} aria-hidden className={classes.dockChevron} />
    </AriaButton>
  );
}
