import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MOCK_VIEWER } from "../github/mock";
import { listedSessions } from "../shell/chatList";
import { MockApi } from "./mock";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

/** Resolve a mock call: its latency is a timer. */
async function settle<T>(call: Promise<T>): Promise<T> {
  await vi.advanceTimersByTimeAsync(1_000);
  return call;
}

describe("mock chats", () => {
  it("opens every chat the sidebar lists with its transcript and title", async () => {
    const api = new MockApi();
    for (const s of listedSessions(await settle(api.listSessions()), MOCK_VIEWER.login)) {
      const snap = await settle(api.loadSession(s.session_id, { limit: 50 }));
      expect(snap.messages[0]?.text, s.session_id).toBeTruthy();
      expect(snap.title ?? null, s.session_id).toBe(s.title ?? null);
    }
  });
});
