import { renderToString } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { Schedule } from "../../api/types";
import { MockApi } from "../../api/mock";
import { editChanges, errorField, named, saveEdit } from "./draft";
import { defaultForm, formFromJob, isConflict, previewFromForm, specFromForm, type ScheduleForm as Form } from "./schedule";
import { ScheduleForm } from "./ScheduleForm";

const api = new MockApi();
vi.mock("../../api/ApiContext", () => ({ useApi: () => api }));

const NOW = new Date("2030-01-01T12:00:00Z");
const draft = (over: Partial<Form> = {}): Form => ({
  ...defaultForm(NOW, "UTC"),
  prompt: "Triage new issues in harness-sdk: label each one.",
  ...over,
});
const jobNamed = async (id: string, from = api) => (await from.getSchedule(id)).job as Schedule;

function render(initial: Form, job?: Schedule): string {
  return renderToString(
    <ScheduleForm
      initial={initial}
      skills={["parity-sync"]}
      sessionModes={["daily", "single", "per-run"]}
      limits={{ min_interval_minutes: 60, max_prompt_chars: 20000 }}
      job={job}
      submitLabel="Save"
      onSubmit={async () => {}}
      onCancel={() => {}}
    />,
  );
}

describe("what the form sends", () => {
  it("creates each cadence and destination, named from the prompt when no name is typed", () => {
    const sent = (over: Partial<Form>) => specFromForm(named(draft(over)));
    expect(sent({ kind: "once", onceDate: "2030-01-02", onceTime: "15:30" }).expression).toBe("at(2030-01-02T15:30:00)");
    expect(sent({ preset: "daily", time: "09:00" }).expression).toBe("cron(0 9 * * ? *)");
    expect(sent({ preset: "weekdays", time: "09:00" }).expression).toBe("cron(0 9 ? * MON-FRI *)");
    expect(sent({ preset: "weekly", weekday: "WED", time: "17:45" }).expression).toBe("cron(45 17 ? * WED *)");
    expect(sent({ preset: "hours", everyHours: "6" }).expression).toBe("rate(6 hours)");
    expect(sent({ preset: "custom", custom: " rate(2 hours) " }).expression).toBe("rate(2 hours)");
    expect(sent({}).notify).toBeNull();
    expect(sent({ notifyKind: "github", notifyUrl: "https://github.com/o/r/pull/3" }).notify).toEqual({ kind: "github", url: "https://github.com/o/r/pull/3" });
    expect(sent({}).name).toBe("Triage new issues in harness-sdk");
    expect(sent({ name: "Issue triage" }).name).toBe("Issue triage");
  });

  it("previews with placeholders for what is not filled in yet, and the job's id when editing", () => {
    const blank = previewFromForm(named(draft({ prompt: "", notifyKind: "github", notifyUrl: " " })));
    expect(blank).toMatchObject({ name: "preview", prompt: "preview", notify: null, expression: "cron(0 9 * * ? *)" });
    expect(blank).not.toHaveProperty("id");
    expect(previewFromForm(draft(), "digest-abc123").id).toBe("digest-abc123");
  });

  it("edits send only what changed, at the version the form opened, and a stale version is a conflict", async () => {
    const job = await jobNamed("daily-parity-sync");
    const update = vi.spyOn(api, "updateSchedule");
    expect(await saveEdit(api, job, formFromJob(job))).toBeNull();
    expect(update).not.toHaveBeenCalled();

    const later = { ...formFromJob(job), time: "15:00" };
    expect(editChanges(job, later)).toEqual([{ label: "Time", from: "2 PM UTC", to: "3 PM UTC" }]);
    expect(await saveEdit(api, job, later)).toMatchObject({ expression: "cron(0 15 * * ? *)", version: job.version + 1 });
    expect(update).toHaveBeenCalledWith(job.id, { expression: "cron(0 15 * * ? *)" }, job.version);

    const stale = await saveEdit(api, job, { ...later, time: "16:00" }).catch((e: unknown) => e);
    expect(isConflict(stale)).toBe(true);
    update.mockRestore();
  });

  it("keeps a stored Slack target until another destination is chosen, which clears it", async () => {
    const job = await jobNamed("triage-sweep-a1b2c3");
    const update = vi.spyOn(api, "updateSchedule");
    expect(await saveEdit(api, job, formFromJob(job))).toBeNull();
    await saveEdit(api, job, { ...formFromJob(job), notifyKind: "" });
    expect(update).toHaveBeenCalledWith(job.id, { notify: null }, job.version);
    update.mockRestore();
  });
});

describe("what the form shows", () => {
  it("offers the stored Slack target only when editing a job that has one", async () => {
    const slack = await jobNamed("triage-sweep-a1b2c3", new MockApi());
    const edit = render(formFromJob(slack), slack);
    expect(edit).toContain("Current Slack target");
    expect(edit).toContain("only while it is the team&#x27;s enabled home channel");
    expect(edit).toContain("Changes take effect on the next run.");
    expect(edit).not.toContain("Start turned off");

    const create = render(draft());
    expect(create).toContain("In Strandly");
    expect(create).toContain("A GitHub issue or PR");
    expect(create).not.toContain("Current Slack target");
    expect(create).toContain("Start turned off");
  });

  it("explains that a completed one-shot job needs an explicit resume", async () => {
    const job = { ...(await jobNamed("release-reminder-d4e5f6")), status: "completed" as const };
    expect(render(formFromJob(job), job)).toContain("then select Resume");
  });

  it("puts each server error on the field it is about", () => {
    expect(errorField("prompt is empty")).toBe("prompt");
    expect(errorField("name must be 1-200 characters")).toBe("name");
    expect(errorField("bad GitHub issue/PR/discussion URL 'x'")).toBe("notifyUrl");
    expect(errorField("a job posts to Slack only in the home channel: ask Strandly from the home-channel thread")).toBe("notifyKind");
    expect(errorField("cron needs 6 fields: minutes hours day-of-month month day-of-week year")).toBe("expression");
    expect(errorField("rate(30 minutes) runs more often than once an hour, the minimum interval")).toBe("expression");
    expect(errorField("at(2000-01-01T09:00:00) in UTC is in the past")).toBe("expression");
    expect(errorField("unknown timezone 'Mars/Base'")).toBe("expression");
    expect(errorField("expires_at may be at most 90 days away")).toBe("endDate");
    expect(errorField("unknown skill 'nope'")).toBe("skill");
    expect(errorField("the team already has 3 active jobs (at most 5); pause or delete one first")).toBeNull();
  });
});
