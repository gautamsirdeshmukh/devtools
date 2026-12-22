import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mockConversations } from "./fixtures";
import { MockApi } from "./mock";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

/** Resolve a mock call: its latency is a timer. */
async function settle<T>(call: Promise<T>): Promise<T> {
  await vi.advanceTimersByTimeAsync(1_000);
  return call;
}

describe("mock chats", () => {
  it("opens every listed chat with its transcript", async () => {
    const api = new MockApi();
    const sessions = await settle(api.listSessions());
    for (const s of sessions) {
      const snap = await settle(api.loadSession(s.session_id, { limit: 50 }));
      expect(snap.messages.length, s.session_id).toBeGreaterThan(0);
      expect(snap.messages[0].text, s.session_id).toBeTruthy();
    }
  });

  it("carries each fixture chat's title and voice", async () => {
    const api = new MockApi();
    for (const c of mockConversations()) {
      const snap = await settle(api.loadSession(c.session_id));
      expect(snap.title ?? null).toBe(c.title ?? null);
      const runs = snap.runs ?? [];
      expect(runs[runs.length - 1]?.personality ?? null).toBe(c.personality ?? null);
    }
    expect(mockConversations().filter((c) => c.session_id.startsWith("portal-example-maintainer-") && c.personality).length).toBeGreaterThan(1);
  });

  it("opens a scheduled run's chat with the job's prompt", async () => {
    const api = new MockApi();
    const job = (await settle(api.listSchedules())).jobs.find((j) => j.last_run?.status === "dispatched" && j.id === "daily-parity-sync")!;
    const snap = await settle(api.loadSession(job.last_run!.session_id));
    expect(snap.messages.map((m) => m.role)).toEqual(["user", "agent"]);
    expect(snap.messages[0].text).toBe(job.prompt);
  });

  it("reopens a chat started on the page with its turns", async () => {
    const api = new MockApi();
    const id = "portal-example-maintainer-20261221-feedf00d";
    const launch = await settle(api.startChat(id, "Why is CI red?"));

    const running = await settle(api.loadSession(id));
    expect(running.messages.map((m) => [m.role, m.text])).toEqual([["user", "Why is CI red?"]]);
    expect(running.activeTaskId).toBe(launch.taskId);

    let poll = await settle(api.pollChat(launch.taskId, id, 0));
    while (poll.status === "running") poll = await settle(api.pollChat(launch.taskId, id, poll.nextSeq));
    const done = await settle(api.loadSession(id));
    expect(done.activeTaskId).toBeUndefined();
    expect(done.messages.map((m) => m.role)).toEqual(["user", "agent"]);
    expect(done.messages[1].text).toBe(poll.lastTurnResult);

    const listed = (await settle(api.listSessions())).find((s) => s.session_id === id);
    expect(listed?.description).toBe("Why is CI red?");
  });
});
