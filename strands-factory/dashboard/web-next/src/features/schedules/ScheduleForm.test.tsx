import { renderToString } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { Schedule, ScheduleRecipient } from "../../api/types";
import { MockApi } from "../../api/mock";
import { clockSuggestions, defaultDestination, editChanges, errorField, named, nextRunsLine, parseClock, resultWords, saveEdit } from "./draft";
import { defaultForm, formErrors, formFromJob, isConflict, previewFromForm, specFromForm, type ScheduleForm as Form } from "./schedule";
import { ScheduleForm } from "./ScheduleForm";

const api = new MockApi();
vi.mock("../../api/ApiContext", () => ({ useApi: () => api }));

const NOW = new Date("2030-01-01T12:00:00Z");
const TEAM: ScheduleRecipient[] = [
  { person_id: "sam-rivera", name: "Sam Rivera", you: true },
  { person_id: "priya-nair", name: "Priya Nair", you: false },
];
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
      recipients={TEAM}
      job={job}
      back={null}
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
    expect(sent({ preset: "weekdays", time: "09:00" }).expression).toBe("cron(0 9 ? * MON-FRI *)");
    expect(sent({ preset: "weekly", weekday: "WED", time: "17:45" }).expression).toBe("cron(45 17 ? * WED *)");
    expect(sent({ preset: "hours", everyHours: "6" }).expression).toBe("rate(6 hours)");
    expect(sent({}).notify).toBeNull();
    expect(sent({ notifyKind: "github", notifyUrl: "https://github.com/o/r/pull/3" }).notify).toEqual({ kind: "github", url: "https://github.com/o/r/pull/3" });
    expect(sent({ notifyKind: "slack_dm", notifyPeople: ["sam-rivera", "priya-nair"] }).notify).toEqual({
      kind: "slack_dm",
      people: ["sam-rivera", "priya-nair"],
    });
    expect(sent({}).name).toBe("Triage new issues in harness-sdk");
    expect(sent({ name: "Issue triage" }).name).toBe("Issue triage");
  });

  it("asks for someone to DM, and previews without a destination until there is one", () => {
    const nobody = draft({ notifyKind: "slack_dm", notifyPeople: [] });
    expect(formErrors(nobody).notifyPeople).toBe("Add someone to DM");
    expect(previewFromForm(named(nobody)).notify).toBeNull();
    expect(previewFromForm(draft({ prompt: "", notifyKind: "github", notifyUrl: " " }))).toMatchObject({ name: "preview", prompt: "preview", notify: null });
  });

  it("sends a typed time as the hour people mean", () => {
    expect(parseClock("9:30 am")).toBe("09:30");
    expect(parseClock("9.30pm")).toBe("21:30");
    expect(parseClock("930")).toBe("09:30");
    expect(parseClock("3")).toBe("15:00");
    expect(parseClock("03:00")).toBe("03:00");
    expect(parseClock("noon")).toBe("12:00");
    expect(parseClock("25")).toBeNull();
    expect(clockSuggestions("9", "09:00")).toEqual(["09:00", "09:30", "21:00", "21:30"]);
    expect(specFromForm(named(draft({ time: parseClock("5:15 pm") ?? "" }))).expression).toBe("cron(15 17 * * ? *)");
    // Text that isn't a time commits as "", which keeps the form from saving.
    expect(formErrors(draft({ time: "" })).time).toBe("Type a time, like 9:30 AM");
  });

  it("edits send only what changed, at the version the form opened, and a stale version is a conflict", async () => {
    const job = await jobNamed("daily-parity-sync");
    const update = vi.spyOn(api, "updateSchedule");
    expect(await saveEdit(api, job, formFromJob(job))).toBeNull();
    expect(update).not.toHaveBeenCalled();

    // The same people in another order are no change.
    const later = { ...formFromJob(job), time: "15:00", notifyPeople: ["priya-nair", "sam-rivera"] };
    expect(editChanges(job, later, TEAM)).toEqual([{ label: "Time", from: "2 PM UTC", to: "3 PM UTC" }]);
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
    await saveEdit(api, job, { ...formFromJob(job), notifyKind: "slack_dm", notifyPeople: ["sam-rivera"] });
    expect(update).toHaveBeenCalledWith(job.id, { notify: { kind: "slack_dm", people: ["sam-rivera"] } }, job.version);
    update.mockRestore();
  });

  it("is refused a DM to someone the directory doesn't know, like the server", async () => {
    const spec = specFromForm(named(draft({ notifyKind: "slack_dm", notifyPeople: ["sam-rivera", "nobody"] })));
    const preview = await new MockApi().previewSchedule(spec);
    expect(preview.ok).toBe(false);
    expect(errorField(preview.errors[0])).toBe("notifyKind");
    await expect(new MockApi().createSchedule(spec)).rejects.toThrow(/no person 'nobody'/);
  });
});

describe("what the form shows", () => {
  it("DMs the viewer by default on a new job, and keeps results in Strandly when they can't get one", () => {
    expect(defaultDestination(TEAM)).toEqual({ notifyKind: "slack_dm", notifyPeople: ["sam-rivera"] });
    expect(defaultDestination([TEAM[1]])).toEqual({ notifyKind: "", notifyPeople: [] });
    const fresh = { ...draft(), ...defaultDestination(TEAM) };
    expect(resultWords(fresh, TEAM)).toBe("DMs you");
    expect(resultWords({ ...fresh, notifyPeople: ["sam-rivera", "priya-nair"] }, TEAM)).toBe("DMs you and 1 other");
    const page = render(fresh);
    expect(page).toContain("Remove Sam Rivera");
    expect(page).toMatch(/Scheduled by (<!-- -->)?Sam Rivera/);
  });

  it("offers the stored Slack target only when editing a job that has one", async () => {
    const slack = await jobNamed("triage-sweep-a1b2c3", new MockApi());
    expect(render(formFromJob(slack), slack)).toContain("Current Slack target");
    expect(render(draft())).not.toContain("Current Slack target");
  });

  it("explains that a completed one-shot job needs an explicit resume", async () => {
    const job = { ...(await jobNamed("release-reminder-d4e5f6")), status: "completed" as const };
    expect(render(formFromJob(job), job)).toContain("then select Resume");
  });

  it("says the next runs in one line, with the viewer's time when their zone differs", () => {
    const runs = ["2030-01-02T15:00:00Z", "2030-01-03T15:00:00Z", "2030-01-04T15:00:00Z"];
    const now = Date.parse("2030-01-01T12:00:00Z");
    expect(nextRunsLine(runs, "UTC", "UTC", now)).toBe("Next: Tomorrow at 3:00 PM, then Thu, Fri");
    expect(nextRunsLine(runs, "UTC", "America/Los_Angeles", now)).toBe("Next: Tomorrow at 3:00 PM UTC (7:00 AM your time), then Thu, Fri");
  });

  it("puts each server error on the field it is about", () => {
    expect(errorField("prompt is empty")).toBe("prompt");
    expect(errorField("name must be 1-200 characters")).toBe("name");
    expect(errorField("bad GitHub issue/PR/discussion URL 'x'")).toBe("notifyUrl");
    expect(errorField("a job posts to Slack only in the home channel: ask Strandly from the home-channel thread")).toBe("notifyKind");
    expect(errorField("cron needs 6 fields: minutes hours day-of-month month day-of-week year")).toBe("expression");
    expect(errorField("rate(30 minutes) runs more often than once an hour, the minimum interval")).toBe("expression");
    expect(errorField("expires_at may be at most 90 days away")).toBe("endDate");
    expect(errorField("unknown skill 'nope'")).toBe("skill");
    expect(errorField("the team already has 3 active jobs (at most 5); pause or delete one first")).toBeNull();
  });
});
