import { renderToString } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { ScheduleStatus } from "../../api/types";
import { MockApi } from "../../api/mock";
import { defaultForm, type ScheduleForm as Form } from "./schedule";
import { ScheduleForm } from "./ScheduleForm";

const api = new MockApi();
vi.mock("../../api/ApiContext", () => ({ useApi: () => api }));

function render(over: Partial<Form>, jobId?: string, status?: ScheduleStatus): string {
  return renderToString(
    <ScheduleForm
      initial={{ ...defaultForm(new Date("2030-01-01T12:00:00Z"), "UTC"), ...over }}
      skills={["parity-sync"]}
      sessionModes={["daily", "single", "per-run"]}
      limits={{ min_interval_minutes: 60, max_prompt_chars: 20000 }}
      jobId={jobId}
      status={status}
      submitLabel="Save"
      onSubmit={async () => {}}
      onCancel={() => {}}
    />,
  );
}

describe("ScheduleForm renders every schedule kind", () => {
  it("explains that completed jobs require an explicit resume", () => {
    const html = render({ kind: "once" }, "job-1", "completed");
    expect(html).toContain("Editing its details or time does not schedule it again");
    expect(html).toContain("then select Resume");
  });

  it("once: date, time and timezone", () => {
    const html = render({ kind: "once" });
    expect(html).toContain('type="date"');
    expect(html).toContain('type="time"');
    expect(html).toContain("Timezone");
  });

  it("recurring presets and the raw expression box", () => {
    expect(render({ preset: "weekly" })).toContain("Day of the week");
    expect(render({ preset: "daily" })).not.toContain("Day of the week");
    expect(render({ preset: "hours" })).toContain("Hours between runs");
    expect(render({ preset: "hours" })).not.toContain("Timezone");
    expect(render({ preset: "custom" })).toContain("EventBridge Scheduler syntax; at most once every hour");
  });

  it("offers an end date for recurring jobs only", () => {
    expect(render({ preset: "daily" })).toContain("End date");
    expect(render({ kind: "once" })).not.toContain("End date");
  });

  it("notify targets, and the enabled switch only when creating", () => {
    expect(render({ notifyKind: "github" })).toContain("Issue, PR or discussion URL");
    expect(render({})).toContain("home channel when the deployment has one");
    expect(render({})).toContain("never post to a Slack DM");
    expect(render({})).not.toContain("Current Slack target");
    expect(render({})).not.toContain("Channel id");
    expect(render({})).not.toContain("Thread ts");
    expect(render({})).toContain("Off: create it paused");
    expect(render({}, "job-1")).not.toContain("Off: create it paused");
  });

  it("keeps a job's home-channel target but offers no Slack channel field", () => {
    const html = render({ notifyKind: "slack", notifyChannel: "C0HOME", notifyThread: "1.2" }, "job-1");
    expect(html).toContain("Current Slack target");
    expect(html).toContain("Keeps the Slack target");
    expect(html).toContain("only while it is the enabled home channel");
    expect(html).toContain("C0HOME");
    expect(html).not.toContain("Channel id");
    expect(html).not.toContain("Thread ts");
  });

  it("says where each run posts", () => {
    expect(render({})).toContain("Each run acts as the team and posts to the team&#x27;s home channel");
    expect(render({ notifyKind: "github", notifyUrl: "https://github.com/o/r/issues/9" })).toContain("posts to o/r #9");
  });
});
