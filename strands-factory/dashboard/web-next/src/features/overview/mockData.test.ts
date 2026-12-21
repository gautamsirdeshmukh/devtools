import { describe, expect, it } from "vitest";
import { MOCK_PORTAL_ACTOR } from "../../api/fixtures";
import { MockApi } from "../../api/mock";
import { MOCK_VIEWER, MockGitHubClient } from "../../github/mock";
import { MOCK_UNAVAILABLE, type GitHubClient } from "../../github/types";
import { buildActivity, buildNeeds, visibleNeeds } from "./data";
import { OVERVIEW_QUERY, overviewVariables, parseOverview, type OverviewResponse } from "./github";

describe("the mock Overview", () => {
  it("has one item of every kind, things running, and things done", async () => {
    const api = new MockApi();
    const gh: GitHubClient = new MockGitHubClient();
    const login = MOCK_VIEWER.login;
    const [sessions, schedules, res] = await Promise.all([
      api.listSessions(),
      api.listSchedules(),
      gh.graphql<OverviewResponse>(OVERVIEW_QUERY, overviewVariables(login, [], Date.now())),
    ]);
    const github = parseOverview(res, login);
    const now = Date.now();
    const all = buildNeeds({ login, sessions, schedules: schedules.jobs, scheduleActor: MOCK_PORTAL_ACTOR.actor, github, now });
    expect(all.map((n) => n.kind)).toEqual(["review", "ci", "run", "schedule", "mention"]);
    expect(all.filter((n) => n.take).map((n) => n.kind)).toEqual(["review", "ci"]);
    const visible = visibleNeeds(all, {}, {});
    const { working, done } = buildActivity({ login, sessions, all, visible, acted: {}, github, now });
    expect(working.length).toBeGreaterThanOrEqual(2);
    expect(done.length).toBeGreaterThanOrEqual(3);
  });

  it("a schedule run started on the page is running, not failed", async () => {
    const api = new MockApi();
    const job = (await api.listSchedules()).jobs.find((j) => j.created_by.actor === MOCK_PORTAL_ACTOR.actor)!;
    const out = await api.runSchedule(job.id);
    const run = (await api.listSessions()).find((s) => s.session_id === out.session_id);
    expect(run).toMatchObject({ last_status: "running", error: null });
  });

  it("other GitHub queries still answer with the add-a-token message", async () => {
    await expect(new MockGitHubClient().graphql("query Today { viewer { login } }")).rejects.toThrow(MOCK_UNAVAILABLE);
  });
});
