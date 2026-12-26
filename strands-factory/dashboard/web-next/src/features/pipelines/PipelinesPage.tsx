/**
 * Pipelines — the factory's runs (GET /api/pipelines/runs), newest first, 20 at a time with
 * "Load more". A run waiting on the owner says so and links straight to its packet. Only the
 * deployment's owner may see them; anyone else gets the owner-only state.
 */
import { useState } from "react";
import { Alert, Anchor, Badge, Button, Group, Paper, Stack, Text, Title } from "@mantine/core";
import { IconLock } from "@tabler/icons-react";
import { Link } from "react-router-dom";
import { useApi } from "../../api/ApiContext";
import type { RunSummary } from "../../api/types";
import { EmptyBlock, ErrorBlock, LoadingBlock } from "../../components/StateBlock";
import { relTimeAgo } from "../../lib/format";
import { pipelineRunLink } from "../../lib/links";
import { useAsync } from "../../lib/useAsync";
import { isOwnerOnly, mergeRuns, PIPELINE_LABELS, STATUS_BADGES, subjectLabel } from "./pipeline";
import classes from "./pipelines.module.css";

const PAGE_SIZE = 20;

export function OwnerOnlyBlock() {
  return (
    <Alert color="gray" variant="light" icon={<IconLock size={18} />} title="Only the owner can see pipelines" my="md">
      Pipelines belong to this deployment's owner. Sign in as the owner to see runs and decide packets.
    </Alert>
  );
}

export function RunRow({ run }: { run: RunSummary }) {
  const status = STATUS_BADGES[run.status];
  return (
    <Paper className={classes.row} p="sm">
      <Anchor component={Link} to={pipelineRunLink(run.run_id)} fw={600} className={classes.rowTitle}>
        {subjectLabel(run.subject)}
      </Anchor>
      <Group gap={6}>
        <Badge size="sm" variant="light" radius="sm" color="gray">
          {PIPELINE_LABELS[run.pipeline] ?? run.pipeline}
        </Badge>
        <Badge size="sm" variant="light" radius="sm" color={status?.color ?? "gray"}>
          {status?.label ?? run.status}
        </Badge>
        {run.awaiting !== null ? (
          <Button component={Link} to={pipelineRunLink(run.run_id, run.awaiting)} size="compact-sm" color="orange" radius="xl">
            Needs your decision
          </Button>
        ) : null}
      </Group>
      {run.notes ? (
        <Text size="sm" c="dimmed" lineClamp={1}>
          {run.notes}
        </Text>
      ) : null}
      <div className={classes.meta}>
        <span>{run.trigger}</span>
        <span>· started {relTimeAgo(run.created_at)}</span>
      </div>
    </Paper>
  );
}

export function PipelinesPage() {
  const api = useApi();
  const first = useAsync(() => api.listPipelineRuns(PAGE_SIZE), [api]);
  const [older, setOlder] = useState<{ runs: RunSummary[]; cursor: string | null } | null>(null);
  const [more, setMore] = useState<{ loading: boolean; error: string | null }>({ loading: false, error: null });

  const runs = mergeRuns(first.data?.runs ?? [], older?.runs ?? []);
  const cursor = older ? older.cursor : (first.data?.next_cursor ?? null);

  const loadMore = async () => {
    if (!cursor || more.loading) return;
    setMore({ loading: true, error: null });
    try {
      const page = await api.listPipelineRuns(PAGE_SIZE, cursor);
      setOlder((prev) => ({ runs: mergeRuns(prev?.runs ?? [], page.runs), cursor: page.next_cursor }));
      setMore({ loading: false, error: null });
    } catch (e) {
      setMore({ loading: false, error: e instanceof Error ? e.message : String(e) });
    }
  };

  return (
    <Stack gap="md">
      <Title order={2}>Pipelines</Title>
      {first.loading && !first.data ? (
        <LoadingBlock label="Loading runs…" />
      ) : isOwnerOnly(first.failure) ? (
        <OwnerOnlyBlock />
      ) : first.error ? (
        <ErrorBlock error={first.error} />
      ) : runs.length === 0 ? (
        <EmptyBlock label="No pipeline runs yet." />
      ) : (
        <>
          <Stack gap={6}>
            {runs.map((run) => (
              <RunRow key={run.run_id} run={run} />
            ))}
          </Stack>
          {more.error ? <ErrorBlock error={more.error} /> : null}
          {cursor ? (
            <Button variant="light" color="gray" radius="xl" onClick={() => void loadMore()} loading={more.loading} h={40} fullWidth>
              Load more
            </Button>
          ) : null}
        </>
      )}
    </Stack>
  );
}
