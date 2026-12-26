import type { ReactNode } from "react";
import { renderToString } from "react-dom/server";
import { MantineProvider } from "@mantine/core";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";
import { MockApi } from "../../api/mock";
import type { RunSummary } from "../../api/types";
import { DecisionResult } from "./DecisionPanel";
import { PacketView } from "./PacketView";
import { OwnerOnlyBlock, RunRow } from "./PipelinesPage";

const api = new MockApi();
vi.mock("../../api/ApiContext", () => ({ useApi: () => api }));

const render = (node: ReactNode) =>
  renderToString(
    <MantineProvider>
      <MemoryRouter>{node}</MemoryRouter>
    </MantineProvider>,
  ).replace(/<!-- -->/g, "");

const RUN: RunSummary = {
  run_id: "r-1",
  pipeline: "review-others",
  subject: { repo: "o/r", number: 12, pull_request: true },
  trigger: "github:review_requested",
  notes: null,
  created_at: new Date().toISOString(),
  status: "RUNNING",
  awaiting: 3,
};

async function runWith(predicate: (r: RunSummary) => boolean) {
  const run = (await api.listPipelineRuns(50)).runs.find(predicate)!;
  const { packets } = await api.getPipelineRun(run.run_id);
  return { run, view: await api.getPipelinePacket(run.run_id, run.awaiting ?? packets[packets.length - 1].seq) };
}

describe("RunRow", () => {
  it("marks a run waiting on the owner and links to its packet", () => {
    const html = render(<RunRow run={RUN} />);
    expect(html).toContain("o/r#12");
    expect(html).toContain("Review a PR");
    expect(html).toContain("running");
    expect(html).toContain("github:review_requested");
    expect(html).toContain("Needs your decision");
    expect(html).toContain('href="/pipelines/r-1?packet=3"');
  });

  it("has no marker when the run waits on nobody", () => {
    expect(render(<RunRow run={{ ...RUN, awaiting: null, status: "SUCCEEDED" }} />)).not.toContain("Needs your decision");
  });
});

describe("owner-only state", () => {
  it("explains instead of failing", () => {
    expect(render(<OwnerOnlyBlock />)).toContain("Only the owner can see pipelines");
  });
});

describe("PacketView", () => {
  it("an awaiting packet offers the decision and one choice row per item", async () => {
    const { run, view } = await runWith((r) => r.awaiting !== null && r.pipeline === "implement");
    const html = render(<PacketView run={run} view={view} onReload={() => {}} />);
    expect(html).toContain("Your decision");
    expect(html).toContain("Send back");
    expect(html).toContain("Discard");
    expect(html.match(/aria-pressed="false"/g)).toHaveLength(view.packet.needs_you.reduce((n, i) => n + i.choices.length, 0));
    expect(html).toContain("Open a pull request on strands-agents/harness-sdk");
    expect(html).toContain("2 of 2 items have no choice");
  });

  it("a decided packet shows its decision and no controls", async () => {
    const { run, view } = await runWith((r) => r.status === "SUCCEEDED" && r.pipeline === "review-own");
    const html = render(<PacketView run={run} view={view} onReload={() => {}} />);
    expect(html).toContain("Approved by @example-maintainer in the portal");
    expect(html).not.toContain("Your decision");
    expect(html).not.toContain("aria-pressed");
  });

  it("a packet the run stopped waiting on has no controls", async () => {
    const { run, view } = await runWith((r) => r.status === "TIMED_OUT");
    const html = render(<PacketView run={run} view={view} onReload={() => {}} />);
    expect(html).toContain("Not waiting for a decision");
    expect(html).not.toContain("Your decision");
    expect(html).toContain("Choices: require a manifest · drop runtime discovery");
  });

  it("renders the drafted review with its inline comments", async () => {
    const { run, view } = await runWith((r) => r.pipeline === "review-others");
    const html = render(<PacketView run={run} view={view} onReload={() => {}} />);
    expect(html).toContain("Drafted review (request changes)");
    expect(html).toContain("src/strands_tools/http_request.py:88");
    expect(html).toContain("Post a review requesting changes on strands-agents/tools#331 with 2 inline comments");
  });
});

describe("DecisionResult", () => {
  it("409 shows the winning decision; 410 says the run stopped waiting", () => {
    const won = render(
      <DecisionResult outcome={{ accepted: false, reason: "already_decided", decision: { decision: { kind: "discard" }, items: [], decided_by: "slack:U9" } }} />,
    );
    expect(won).toContain("Already decided");
    expect(won).toContain("Discarded by U9 in Slack first");
    expect(render(<DecisionResult outcome={{ accepted: false, reason: "not_waiting" }} />)).toContain("No longer waiting");
  });
});
