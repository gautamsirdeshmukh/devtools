/**
 * One pipeline run (GET /api/pipelines/runs/{run_id}): what it works on, its packets (opening on
 * `?packet=<seq>`, else the one it waits on, else the newest) and its event timeline.
 */
import { useState } from "react";
import { ActionIcon, Anchor, Badge, Button, Group, Stack, Text, Title } from "@mantine/core";
import { IconArrowLeft } from "@tabler/icons-react";
import { Link, useParams, useSearchParams } from "react-router-dom";
import { useApi } from "../../api/ApiContext";
import type { RunEvent } from "../../api/types";
import { Section } from "../../components/Section";
import { ErrorBlock, LoadingBlock } from "../../components/StateBlock";
import { relTimeAgo } from "../../lib/format";
import { ROUTES } from "../../lib/links";
import { useAsync } from "../../lib/useAsync";
import { useBack } from "../../lib/useBack";
import { PacketView } from "./PacketView";
import { OwnerOnlyBlock } from "./PipelinesPage";
import { defaultPacketSeq, eventDetail, isOwnerOnly, PIPELINE_LABELS, STATUS_BADGES, subjectLabel, subjectLink, VERDICT_BADGES } from "./pipeline";
import classes from "./pipelines.module.css";

const TIMELINE_WINDOW = 50;

function Timeline({ events }: { events: RunEvent[] }) {
  const [all, setAll] = useState(false);
  const shown = all ? events : events.slice(-TIMELINE_WINDOW);
  const hidden = events.length - shown.length;
  if (!events.length)
    return (
      <Text size="sm" c="dimmed">
        Nothing has happened yet.
      </Text>
    );
  return (
    <Stack gap={6}>
      {hidden > 0 ? (
        <Button variant="subtle" size="compact-sm" onClick={() => setAll(true)} style={{ alignSelf: "flex-start" }}>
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
                {e.job ? <Text span c="dimmed" size="sm"> · {e.job}</Text> : null}
                {detail ? (
                  <Text size="xs" c="dimmed">
                    {detail}
                  </Text>
                ) : null}
              </dd>
            </div>
          );
        })}
      </dl>
    </Stack>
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

  if (runState.loading && !detail) return <LoadingBlock label="Loading run…" />;
  if (isOwnerOnly(runState.failure)) return <OwnerOnlyBlock />;
  if (runState.error) return <ErrorBlock error={runState.error} />;
  if (!detail) return null;
  const { run, packets, events } = detail;
  const status = STATUS_BADGES[run.status];

  const onReload = () => {
    if (seq !== null) openPacket(seq);
    runState.reload();
    packetState.reload();
  };

  return (
    <Stack gap="md">
      <Group gap="xs" wrap="nowrap" align="center">
        <ActionIcon variant="subtle" color="gray" size={40} aria-label="Back" onClick={goBack}>
          <IconArrowLeft size={20} />
        </ActionIcon>
        <Title order={3} style={{ minWidth: 0, overflowWrap: "anywhere" }}>
          {subjectLabel(run.subject)}
        </Title>
        <Badge variant="light" radius="sm" color={status?.color ?? "gray"} style={{ flexShrink: 0 }}>
          {status?.label ?? run.status}
        </Badge>
      </Group>
      <div className={classes.meta}>
        <span>{PIPELINE_LABELS[run.pipeline] ?? run.pipeline}</span>
        <span>· {run.trigger}</span>
        <span>· started {relTimeAgo(run.created_at)}</span>
        <span>· {run.run_id}</span>
        <Anchor component={Link} to={subjectLink(run.subject)} size="xs">
          · open the {run.subject.pull_request ? "PR" : "issue"}
        </Anchor>
      </div>
      {run.notes ? <pre className={classes.plain}>{run.notes}</pre> : null}

      {packets.length > 1 ? (
        <Group gap={6} role="group" aria-label="Packets">
          {packets.map((p) => (
            <Button
              key={p.seq}
              size="compact-sm"
              radius="xl"
              variant={p.seq === seq ? "filled" : "default"}
              color={p.seq === run.awaiting ? "orange" : undefined}
              aria-pressed={p.seq === seq}
              onClick={() => openPacket(p.seq)}
            >
              #{p.seq} {p.seq === run.awaiting ? "Needs your decision" : (VERDICT_BADGES[p.verdict]?.label ?? p.verdict)}
            </Button>
          ))}
        </Group>
      ) : null}

      {seq === null ? (
        <Text size="sm" c="dimmed">
          No packet yet: the run has not reached you.
        </Text>
      ) : isOwnerOnly(packetState.failure) ? (
        <OwnerOnlyBlock />
      ) : packetState.error ? (
        <ErrorBlock error={packetState.error} />
      ) : view ? (
        <PacketView key={`${runId}/${seq}`} run={run} view={view} onReload={onReload} />
      ) : (
        <LoadingBlock label="Loading packet…" />
      )}

      <Section title="Timeline">
        <Timeline events={events} />
      </Section>
    </Stack>
  );
}
