import { afterEach, describe, expect, it, vi } from "vitest";
import { LiveApi } from "./client";
import { ApiError } from "./errors";
import { MockApi } from "./mock";
import type { DecisionRequest, OwnerDecision } from "./types";

vi.mock("../auth/dashboardToken", () => ({
  getDashboardToken: () => "jwt",
  isDashboardAuthEnabled: () => true,
}));

afterEach(() => vi.unstubAllGlobals());

const api = new LiveApi("https://portal.test");
function respond(body: unknown, status = 200) {
  const fetch = vi.fn().mockImplementation(() => Promise.resolve(new Response(JSON.stringify(body), { status })));
  vi.stubGlobal("fetch", fetch);
  return fetch;
}
const call = (fetch: ReturnType<typeof vi.fn>) => {
  const [url, init] = fetch.mock.calls[0] as [string, RequestInit & { headers: Record<string, string> }];
  return { url, method: init.method ?? "GET", body: init.body ? JSON.parse(String(init.body)) : undefined, auth: init.headers.authorization };
};

const DECIDED: OwnerDecision = { decision: { kind: "discard" }, items: [], decided_by: "slack:U123" };
const REQUEST: DecisionRequest = { decision: { kind: "send_back", notes: "keep it" }, items: [{ item: 0, choice: 1 }], digest: "ab12" };

describe("LiveApi pipelines", () => {
  it("lists runs with limit and an encoded cursor, under the Cognito bearer", async () => {
    const fetch = respond({ runs: [], next_cursor: null });
    expect(await api.listPipelineRuns(20, "c+/=")).toEqual({ runs: [], next_cursor: null });
    expect(call(fetch)).toMatchObject({ url: "https://portal.test/api/pipelines/runs?limit=20&cursor=c%2B%2F%3D", method: "GET", auth: "Bearer jwt" });
  });

  it("reads a run and a packet by encoded id", async () => {
    let fetch = respond({ run: {}, events: [], packets: [] });
    await api.getPipelineRun("r/1");
    expect(call(fetch).url).toBe("https://portal.test/api/pipelines/runs/r%2F1");
    fetch = respond({ seq: 3 });
    await api.getPipelinePacket("r-1", 3);
    expect(call(fetch).url).toBe("https://portal.test/api/pipelines/runs/r-1/packets/3");
  });

  it("POSTs the decision, item indexes and digest", async () => {
    const accepted = { accepted: true, decision: { ...DECIDED, decision: REQUEST.decision } };
    const fetch = respond(accepted);
    expect(await api.decidePipelinePacket("r-1", 3, REQUEST)).toEqual(accepted);
    expect(call(fetch)).toMatchObject({ url: "https://portal.test/api/pipelines/runs/r-1/packets/3/decision", method: "POST", body: REQUEST });
  });

  it("409 and 410 resolve as outcomes", async () => {
    respond({ accepted: false, reason: "already_decided", decision: DECIDED }, 409);
    expect(await api.decidePipelinePacket("r-1", 3, REQUEST)).toEqual({ accepted: false, reason: "already_decided", decision: DECIDED });
    respond({ accepted: false, reason: "not_waiting" }, 410);
    expect(await api.decidePipelinePacket("r-1", 3, REQUEST)).toEqual({ accepted: false, reason: "not_waiting" });
  });

  it("a 409 that is not an outcome rejects with ApiError", async () => {
    respond({ error: "conflict" }, 409);
    const err = await api.decidePipelinePacket("r-1", 3, REQUEST).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect((err as ApiError).status).toBe(409);
    expect((err as ApiError).serverError).toBe("conflict");
  });

  it("403 (not the owner) and 409 on reads reject with ApiError", async () => {
    respond({ error: "only the owner may use pipelines" }, 403);
    const err = await api.decidePipelinePacket("r-1", 3, REQUEST).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect((err as ApiError).status).toBe(403);
    expect((err as ApiError).serverError).toBe("only the owner may use pipelines");
    respond({ error: "x" }, 409);
    await expect(api.getPipelineRun("r-1")).rejects.toBeInstanceOf(ApiError);
  });
});

describe("MockApi pipelines", () => {
  it("pages runs newest first with a cursor", async () => {
    const mock = new MockApi();
    const first = await mock.listPipelineRuns(20);
    expect(first.runs).toHaveLength(20);
    expect(first.next_cursor).not.toBeNull();
    const created = first.runs.map((r) => r.created_at);
    expect(created).toEqual([...created].sort().reverse());
    const second = await mock.listPipelineRuns(20, first.next_cursor!);
    expect(second.next_cursor).toBeNull();
    expect(second.runs.some((r) => first.runs.some((f) => f.run_id === r.run_id))).toBe(false);
  });

  it("accepts the first decision, then answers 409 with it", async () => {
    const mock = new MockApi();
    const run = (await mock.listPipelineRuns(50)).runs.find((r) => r.awaiting !== null && r.pipeline === "implement")!;
    const seq = run.awaiting!;
    const view = await mock.getPipelinePacket(run.run_id, seq);
    const outcome = await mock.decidePipelinePacket(run.run_id, seq, { decision: { kind: "approve" }, items: [{ item: 0, choice: 1 }], digest: view.digest });
    expect(outcome).toMatchObject({
      accepted: true,
      decision: { decision: { kind: "approve" }, items: [{ id: view.packet.needs_you[0].id, choice: view.packet.needs_you[0].choices[1] }] },
    });
    expect((await mock.getPipelineRun(run.run_id)).run.awaiting).toBeNull();
    const again = await mock.decidePipelinePacket(run.run_id, seq, { decision: { kind: "discard" }, items: [], digest: view.digest });
    expect(again).toMatchObject({ accepted: false, reason: "already_decided", decision: { decision: { kind: "approve" } } });
  });

  it("410 when the run no longer waits on the packet", async () => {
    const mock = new MockApi();
    const run = (await mock.listPipelineRuns(50)).runs.find((r) => r.status === "TIMED_OUT")!;
    const { packets } = await mock.getPipelineRun(run.run_id);
    const view = await mock.getPipelinePacket(run.run_id, packets[0].seq);
    expect(view.state).toBe("awaiting");
    expect(await mock.decidePipelinePacket(run.run_id, view.seq, { decision: { kind: "approve" }, items: [], digest: view.digest })).toEqual({
      accepted: false,
      reason: "not_waiting",
    });
  });

  it("rejects a digest of another packet (400, like the server) and empty send-back notes", async () => {
    const mock = new MockApi();
    const run = (await mock.listPipelineRuns(50)).runs.find((r) => r.awaiting !== null)!;
    const view = await mock.getPipelinePacket(run.run_id, run.awaiting!);
    await expect(mock.decidePipelinePacket(run.run_id, view.seq, { decision: { kind: "approve" }, items: [], digest: "stale" })).rejects.toMatchObject({ status: 400 });
    await expect(
      mock.decidePipelinePacket(run.run_id, view.seq, { decision: { kind: "send_back", notes: " " }, items: [], digest: view.digest }),
    ).rejects.toMatchObject({ status: 400 });
  });
});
