/**
 * The create / edit form for a scheduled job, with a live preview of the next 5 runs (the server
 * validates the spec exactly as a save would, so its errors show before submitting).
 */
import { useEffect, useMemo, useRef, useState } from "react";
import { Button as AriaButton, Disclosure, DisclosurePanel } from "react-aria-components";
import { IconChevronRight } from "@tabler/icons-react";
import { useApi } from "../../api/ApiContext";
import type { ScheduleLimits, SchedulePreview, ScheduleStatus, SessionMode } from "../../api/types";
import { Button, Segmented, Select, StatusMark, Switch, TextField } from "../../ui";
import { DayPicker, ZoneField } from "./fields";
import { Notice } from "./parts";
import {
  apiErrorMessage,
  browserTimezone,
  formatInZone,
  formErrors,
  githubRef,
  isConflict,
  SESSION_MODE_LABELS,
  previewFromForm,
  timezoneOptions,
  zoneLabel,
  type NotifyKind,
  type ScheduleForm as Form,
} from "./schedule";
import classes from "./schedules.module.css";

const PREVIEW_DEBOUNCE_MS = 400;

type When = "once" | "daily" | "weekly" | "hours" | "custom";
const WHEN_OPTIONS: { value: When; label: string }[] = [
  { value: "once", label: "Once" },
  { value: "daily", label: "Daily" },
  { value: "weekly", label: "Weekly" },
  { value: "hours", label: "Hourly" },
  { value: "custom", label: "Custom" },
];

/** The minimum interval in words: "hour", "2 hours", "90 minutes". */
function intervalText(minutes: number): string {
  if (minutes === 60) return "hour";
  return minutes % 60 === 0 ? `${minutes / 60} hours` : `${minutes} minutes`;
}

/** Where results go, as the end of "Each run acts as the team and posts to …". */
function postsTo(form: Form): string {
  if (form.notifyKind === "github") return githubRef(form.notifyUrl) ?? "a GitHub thread";
  if (form.notifyKind === "slack") return "its Slack target, while that is the home channel";
  return "the team's home channel, when it has one";
}

export function ScheduleForm({
  initial,
  skills,
  sessionModes,
  limits,
  jobId,
  status,
  submitLabel,
  onSubmit,
  onCancel,
  onReload,
}: {
  initial: Form;
  skills: string[];
  sessionModes: SessionMode[];
  limits?: ScheduleLimits;
  /** Set when editing: the preview keeps that job's phase. */
  jobId?: string;
  status?: ScheduleStatus;
  submitLabel: string;
  onSubmit: (form: Form) => Promise<void>;
  onCancel: () => void;
  /** Editing: drop these edits and load the job as it is now (offered after a 409). */
  onReload?: () => void;
}) {
  const api = useApi();
  const [form, setForm] = useState<Form>(initial);
  const [showErrors, setShowErrors] = useState(false);
  const [saving, setSaving] = useState(false);
  const [serverError, setServerError] = useState<{ message: string; conflict: boolean } | null>(null);
  const [preview, setPreview] = useState<SchedulePreview | null>(null);
  const [previewing, setPreviewing] = useState(false);
  const [moreOpen, setMoreOpen] = useState(false);
  const formRef = useRef<HTMLFormElement>(null);
  const set = <K extends keyof Form>(key: K, value: Form[K]) => setForm((f) => ({ ...f, [key]: value }));

  const errors = useMemo(() => formErrors(form, limits), [form, limits]);
  const shown = (key: keyof Form) => (showErrors ? errors[key] : undefined);
  const zones = useMemo(() => timezoneOptions(form.timezone), [form.timezone]);
  const localZone = browserTimezone();
  const when: When = form.kind === "once" ? "once" : form.preset;
  const setWhen = (w: When) =>
    setForm((f) => (w === "once" ? { ...f, kind: "once" } : { ...f, kind: "recurring", preset: w }));

  // The preview is about WHEN: placeholder name/prompt keep "fill these in" out of its errors.
  const spec = previewFromForm(form, jobId);
  const previewKey = JSON.stringify(spec);
  useEffect(() => {
    setPreviewing(Boolean(spec.expression));
    if (!spec.expression) {
      setPreview(null);
      return;
    }
    let live = true;
    const timer = setTimeout(() => {
      api
        .previewSchedule({ ...JSON.parse(previewKey) })
        .then((p) => live && setPreview(p))
        .catch((e) => live && setPreview({ ok: false, errors: [apiErrorMessage(e)], kind: null, next_runs: [] }))
        .finally(() => live && setPreviewing(false));
    }, PREVIEW_DEBOUNCE_MS);
    return () => {
      live = false;
      clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api, previewKey]);

  const submit = async () => {
    setShowErrors(true);
    setServerError(null);
    if (Object.keys(errors).length > 0) {
      if (errors.endDate) setMoreOpen(true);
      // After the errors render, move focus to the first field that has one.
      requestAnimationFrame(() => formRef.current?.querySelector<HTMLElement>("[aria-invalid=true]")?.focus());
      return;
    }
    setSaving(true);
    try {
      await onSubmit(form);
    } catch (e) {
      setServerError({ message: apiErrorMessage(e), conflict: isConflict(e) });
    } finally {
      setSaving(false);
    }
  };

  const notifyOptions: { id: NotifyKind; label: string }[] = [
    { id: "", label: "The team's home channel" },
    // A home-channel thread is set only from that thread; here it can only be kept.
    ...(initial.notifyKind === "slack" && initial.notifyChannel ? [{ id: "slack" as const, label: "Current Slack target" }] : []),
    { id: "github", label: "A GitHub issue or PR" },
  ];
  const moreSummary = [
    form.skill || "No skill",
    SESSION_MODE_LABELS[form.sessionMode] ?? form.sessionMode,
    ...(form.kind === "recurring" && form.endDate ? [`ends ${form.endDate}`] : []),
  ].join(" · ");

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
      {status === "completed" ? (
        <Notice tone="none" title="This one-shot job has completed">
          Editing its details or time does not schedule it again. To run it again automatically, choose a future
          time, save, then select Resume.
        </Notice>
      ) : null}
      <div className={classes.formGrid}>
        <div className={classes.formTop}>
          <div className={classes.field}>
            <TextField
              label="What should Strandly do?"
              multiline
              value={form.prompt}
              onChange={(v) => set("prompt", v)}
              error={shown("prompt")}
              placeholder="Look for tests that failed and then passed on main in the last day. Open an issue for each new one."
              description={limits ? `${form.prompt.length.toLocaleString()} of ${limits.max_prompt_chars.toLocaleString()} characters` : undefined}
              className={classes.promptField}
            />
          </div>
          <div className={classes.field}>
            <TextField label="Name" value={form.name} onChange={(v) => set("name", v)} error={shown("name")} placeholder="Flaky test sweep" />
          </div>

          <div className={classes.field} role="group" aria-labelledby="schedule-when">
            <span className={classes.label} id="schedule-when">
              When
            </span>
            <div className={classes.whenSeg}>
              <Segmented label="How often" options={WHEN_OPTIONS} value={when} onChange={setWhen} fullWidth />
            </div>
            {when === "once" ? (
              <>
                <div className={classes.two}>
                  <TextField type="date" label="Date" value={form.onceDate} onChange={(v) => set("onceDate", v)} error={shown("onceDate")} />
                  <TextField type="time" label="Time" value={form.onceTime} onChange={(v) => set("onceTime", v)} error={shown("onceTime")} />
                </div>
                <div className={classes.one}>
                  <ZoneField label="Timezone" value={form.timezone} onChange={(tz) => set("timezone", tz)} zones={zones} />
                </div>
              </>
            ) : when === "daily" || when === "weekly" ? (
              <>
                {when === "weekly" ? <DayPicker value={form.weekday} onChange={(d) => set("weekday", d)} /> : null}
                <div className={classes.two}>
                  <TextField type="time" label="Time" value={form.time} onChange={(v) => set("time", v)} error={shown("time")} />
                  <ZoneField label="Timezone" value={form.timezone} onChange={(tz) => set("timezone", tz)} zones={zones} />
                </div>
              </>
            ) : when === "hours" ? (
              <div className={classes.every}>
                <span aria-hidden>Every</span>
                <TextField
                  type="number"
                  min={1}
                  step={1}
                  inputMode="numeric"
                  aria-label="Hours between runs"
                  value={form.everyHours}
                  onChange={(v) => set("everyHours", v)}
                  error={shown("everyHours")}
                  className={classes.everyInput}
                />
                <span aria-hidden>hours</span>
              </div>
            ) : (
              <>
                <div className={classes.one}>
                  <TextField
                    label="Expression"
                    value={form.custom}
                    onChange={(v) => set("custom", v)}
                    error={shown("custom")}
                    placeholder="cron(0 9 ? * MON-FRI *)"
                    spellCheck={false}
                    autoCorrect="off"
                    autoCapitalize="none"
                    description={`A cron(...) or rate(...) expression in EventBridge Scheduler syntax; at most once every ${intervalText(limits?.min_interval_minutes ?? 60)}`}
                    className={classes.mono}
                  />
                </div>
                <div className={classes.one}>
                  <ZoneField label="Timezone" value={form.timezone} onChange={(tz) => set("timezone", tz)} zones={zones} />
                </div>
              </>
            )}
          </div>
        </div>

        <div className={classes.previewSlot}>
          <PreviewCard
            preview={preview}
            loading={previewing}
            timezone={form.timezone}
            localZone={localZone}
            paused={!jobId && !form.enabled}
            footer={`Each run acts as the team and posts to ${postsTo(form)}.`}
          />
        </div>

        <div className={classes.formBottom}>
          <div className={classes.field}>
            <Select label="Post results to" value={form.notifyKind} onChange={(v) => set("notifyKind", v)} options={notifyOptions} />
            {form.notifyKind === "slack" ? (
              <p className={classes.fieldHint}>
                Keeps the Slack target {form.notifyChannel}
                {form.notifyThread ? ` (thread ${form.notifyThread})` : ""}. Runs post there only while it is the enabled
                home channel. A home-channel thread is set by asking Strandly there.
              </p>
            ) : form.notifyKind === "github" ? (
              <div className={classes.one}>
                <TextField
                  label="Issue, PR or discussion URL"
                  type="url"
                  placeholder="https://github.com/owner/repo/issues/123"
                  value={form.notifyUrl}
                  onChange={(v) => set("notifyUrl", v)}
                  error={shown("notifyUrl")}
                />
              </div>
            ) : (
              <p className={classes.fieldHint}>
                The team&apos;s Slack home channel when the deployment has one, else nowhere. Scheduled jobs never post to
                a Slack DM.
              </p>
            )}
          </div>

          <Disclosure isExpanded={moreOpen} onExpandedChange={setMoreOpen} className={classes.more}>
            <AriaButton slot="trigger" className={classes.moreButton}>
              <IconChevronRight size={16} stroke={1.8} className={classes.moreChevron} aria-hidden />
              More options
              <small>{moreSummary}</small>
            </AriaButton>
            <DisclosurePanel className={classes.morePanel}>
              <div className={classes.field}>
                <Select
                  label="Skill"
                  description="Activated before the prompt"
                  value={form.skill}
                  onChange={(v) => set("skill", v)}
                  options={[{ id: "", label: "None" }, ...skills.map((s) => ({ id: s, label: s }))]}
                />
              </div>
              <div className={classes.field}>
                <Select
                  label="Conversation"
                  description="Which conversation each run continues"
                  value={form.sessionMode}
                  onChange={(v) => set("sessionMode", v)}
                  options={sessionModes.map((m) => ({ id: m, label: SESSION_MODE_LABELS[m] ?? m }))}
                />
              </div>
              {form.kind === "recurring" ? (
                <div className={classes.field}>
                  <TextField
                    type="date"
                    label="End date"
                    value={form.endDate}
                    onChange={(v) => set("endDate", v)}
                    error={shown("endDate")}
                    description={`The last day it runs, in ${zoneLabel(form.timezone)} time. Empty: the latest end date the deployment allows.`}
                  />
                </div>
              ) : null}
            </DisclosurePanel>
          </Disclosure>

          {jobId ? null : (
            <div className={classes.field}>
              <Switch isSelected={form.enabled} onChange={(on) => set("enabled", on)}>
                Turn it on now
              </Switch>
              <p className={classes.switchHint}>Off: create it paused</p>
            </div>
          )}

          {serverError ? (
            <Notice
              tone="failed"
              title={serverError.conflict ? "Someone else changed this schedule" : "Not saved"}
              action={
                serverError.conflict && onReload ? (
                  <Button variant="secondary" onPress={onReload}>
                    Reload
                  </Button>
                ) : undefined
              }
            >
              {serverError.conflict
                ? "It changed after you opened it, so your edits were not saved. Reload to see the latest version, then make your change again."
                : serverError.message}
            </Notice>
          ) : null}

          <div className={classes.formActions}>
            <Button type="submit" variant="primary" isDisabled={saving}>
              {saving ? "Saving…" : submitLabel}
            </Button>
            <Button variant="secondary" onPress={onCancel} isDisabled={saving}>
              Cancel
            </Button>
          </div>
        </div>
      </div>
    </form>
  );
}

function PreviewCard({
  preview,
  loading,
  timezone,
  localZone,
  paused,
  footer,
}: {
  preview: SchedulePreview | null;
  loading: boolean;
  timezone: string;
  localZone: string;
  paused: boolean;
  footer: string;
}) {
  let body;
  if (!preview) {
    body = <p className={classes.previewQuiet}>{loading ? "Checking…" : "Fill in when it runs to see its next runs."}</p>;
  } else if (!preview.ok) {
    body = (
      <div className={classes.previewError}>
        <StatusMark status="failed" label="Refused" />
        <div>
          <b>This schedule would be refused</b>
          {preview.errors.map((e) => (
            <p key={e}>{e}</p>
          ))}
        </div>
      </div>
    );
  } else if (preview.next_runs.length === 0) {
    body = <p className={classes.previewQuiet}>{paused ? "It starts paused, so it won't run until you turn it on." : "No upcoming runs."}</p>;
  } else {
    body = (
      <ol className={classes.previewRuns}>
        {preview.next_runs.map((t) => (
          <li key={t}>
            {formatInZone(t, timezone)}
            {localZone !== timezone ? <small>{formatInZone(t, localZone)} your time</small> : null}
          </li>
        ))}
      </ol>
    );
  }
  return (
    <aside className={classes.preview} aria-label="Preview" aria-live="polite" aria-busy={loading}>
      <h3>
        Next runs
        {loading && preview ? <span className={classes.previewUpdating}>Updating…</span> : null}
      </h3>
      {preview?.ok && preview.next_runs.length ? <p className={classes.previewZone}>{zoneLabel(timezone)} time</p> : null}
      {body}
      <p className={classes.previewFoot}>{footer}</p>
    </aside>
  );
}
