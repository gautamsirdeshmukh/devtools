/**
 * One pipeline run (GET /api/pipelines/runs/{run_id}): what it works on, its packets (opening on
 * `?packet=<seq>`, else the one it waits on, else the newest) and its event timeline.
 */
import { useState, type ReactNode } from "react";
import { IconArrowLeft } from "@tabler/icons-react";
import { Link, useParams, useSearchParams } from "react-router-dom";
import { useApi } from "../../api/ApiContext";
import type { RunEvent } from "../../api/types";
import { relTimeAgo } from "../../lib/format";
import { ROUTES } from "../../lib/links";
import { useAsync } from "../../lib/useAsync";
import { useBack } from "../../lib/useBack";
import { Button, IconButton, StatusPill } from "../../ui";
import { PacketView } from "./PacketView";
import { Section } from "./parts";
import { ErrorBlock, LoadingBlock, OwnerOnlyBlock } from "./PipelinesPage";
import { defaultPacketSeq, eventDetail, isOwnerOnly, PIPELINE_LABELS, STATUS_BADGES, subjectLabel, subjectLink, VERDICT_BADGES } from "./pipeline";
import classes from "./pipelines.module.css";

const TIMELINE_WINDOW = 50;

function Timeline({ events }: { events: RunEvent[] }) {
  const [all, setAll] = useState(false);
  const shown = all ? events : events.slice(-TIMELINE_WINDOW);
  const hidden = events.length - shown.length;
  if (!events.length) return <p className={classes.dim}>Nothing has happened yet.</p>;
  return (
    <div>
      {hidden > 0 ? (
        <Button variant="ghost" size="sm" onPress={() => setAll(true)}>
          Show {hidden} earlier events
        </Button>
      ) : null}
      <dl className={classes.timeline}>
        {shown.map((e) => {
          const detail = eventDetail(e.detail);
          return (
            <div key={e.seq} style={{ display: "contents" }}>
              <dt>#{e.seq}</dt>
              <dd>
                {e.kind.replace(/_/g, " ")}
                {e.job ? <span className={classes.dim}> · {e.job}</span> : null}
                {detail ? <div className={classes.dim}>{detail}</div> : null}
              </dd>
            </div>
          );
        })}
      </dl>
    </div>
  );
}

export function RunPage() {
  const { runId = "" } = useParams();
  const [params, setParams] = useSearchParams();
  const api = useApi();
  const goBack = useBack(ROUTES.pipelines);
  const runState = useAsync(() => api.getPipelineRun(runId), [api, runId]);
  const detail = runState.data?.run.run_id === runId ? runState.data : null;
  const seq = detail ? defaultPacketSeq(detail, params.get("packet")) : null;
  const packetState = useAsync(() => (seq === null ? Promise.resolve(null) : api.getPipelinePacket(runId, seq)), [api, runId, seq]);
  const view = packetState.data?.run_id === runId && packetState.data.seq === seq ? packetState.data : null;

  const openPacket = (next: number) => setParams({ packet: String(next) }, { replace: true });

  let body: ReactNode;
  if (runState.loading && !detail) body = <LoadingBlock label="Loading run" />;
  else if (isOwnerOnly(runState.failure)) body = <OwnerOnlyBlock />;
  else if (runState.error) body = <ErrorBlock error={runState.error} />;
  if (body || !detail) return <div className={classes.page}>{body}</div>;

  const { run, packets, events } = detail;
  const status = STATUS_BADGES[run.status];
  const onReload = () => {
    if (seq !== null) openPacket(seq);
    runState.reload();
    packetState.reload();
  };

  return (
    <div className={classes.page}>
      <div className={classes.header}>
        <IconButton label="Back" onPress={goBack}>
          <IconArrowLeft size={20} />
        </IconButton>
        <h1 className={classes.title}>{subjectLabel(run.subject)}</h1>
        <StatusPill status={status?.tone ?? "none"}>{status?.label ?? run.status}</StatusPill>
      </div>
      <div className={classes.meta}>
        <span>{PIPELINE_LABELS[run.pipeline] ?? run.pipeline}</span>
        <span>· {run.trigger}</span>
        <span>· started {relTimeAgo(run.created_at)}</span>
        <span>· {run.run_id}</span>
        <Link to={subjectLink(run.subject)}>· open the {run.subject.pull_request ? "PR" : "issue"}</Link>
      </div>
      {run.notes ? <pre className={classes.plain}>{run.notes}</pre> : null}

      {packets.length > 1 ? (
        <div className={classes.chips} role="group" aria-label="Packets" style={{ marginTop: 16 }}>
          {packets.map((p) => (
            <Button key={p.seq} variant={p.seq === seq ? "primary" : "chip"} size="sm" aria-pressed={p.seq === seq} onPress={() => openPacket(p.seq)}>
              {`#${p.seq} ${p.seq === run.awaiting ? "Needs your decision" : (VERDICT_BADGES[p.verdict]?.label ?? p.verdict)}`}
            </Button>
          ))}
        </div>
      ) : null}

      {seq === null ? (
        <p className={classes.dim}>No packet yet: the run has not reached you.</p>
      ) : isOwnerOnly(packetState.failure) ? (
        <OwnerOnlyBlock />
      ) : packetState.error ? (
        <ErrorBlock error={packetState.error} />
      ) : view ? (
        <PacketView key={`${runId}/${seq}`} run={run} view={view} onReload={onReload} />
      ) : (
        <LoadingBlock label="Loading packet" />
      )}

      <Section title="Timeline">
        <Timeline events={events} />
      </Section>
    </div>
  );
}
