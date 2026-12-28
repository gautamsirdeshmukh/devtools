/**
 * Pipelines: the factory's runs (GET /api/pipelines/runs), newest first, 20 at a time with
 * "Load more". A run waiting on the owner says so and links straight to its packet. Only the
 * deployment's owner may see them; anyone else gets the owner-only state.
 */
import { useState } from "react";
import { IconLock } from "@tabler/icons-react";
import { Link } from "react-router-dom";
import { useApi } from "../../api/ApiContext";
import type { RunSummary } from "../../api/types";
import { relTimeAgo } from "../../lib/format";
import { pipelineRunLink } from "../../lib/links";
import { useAsync } from "../../lib/useAsync";
import { Button, EmptyState, PageHeader, Spinner, StatusPill } from "../../ui";
import { isOwnerOnly, mergeRuns, PIPELINE_LABELS, STATUS_BADGES, subjectLabel } from "./pipeline";
import classes from "./pipelines.module.css";

const PAGE_SIZE = 20;

export function OwnerOnlyBlock() {
  return (
    <EmptyState icon={<IconLock size={20} />} title="Only the owner can see pipelines">
      Pipelines belong to this deployment's owner. Sign in as the owner to see runs and decide packets.
    </EmptyState>
  );
}

export function ErrorBlock({ error }: { error: string }) {
  return (
    <EmptyState title="Couldn't load this">
      <span role="alert">{error}</span>
    </EmptyState>
  );
}

export function LoadingBlock({ label }: { label: string }) {
  return (
    <div className={classes.dim} role="status">
      <Spinner label={label} /> {label}
    </div>
  );
}

export function RunRow({ run }: { run: RunSummary }) {
  const status = STATUS_BADGES[run.status];
  return (
    <div className={classes.row}>
      <Link to={pipelineRunLink(run.run_id)} className={classes.rowTitle}>
        {subjectLabel(run.subject)}
      </Link>
      <div className={classes.chips}>
        <StatusPill status="plain">{PIPELINE_LABELS[run.pipeline] ?? run.pipeline}</StatusPill>
        <StatusPill status={status?.tone ?? "none"}>{status?.label ?? run.status}</StatusPill>
        {run.awaiting !== null ? (
          <Button variant="chip" size="sm" href={pipelineRunLink(run.run_id, run.awaiting)}>
            Needs your decision
          </Button>
        ) : null}
      </div>
      {run.notes ? <div className={classes.notes}>{run.notes}</div> : null}
      <div className={classes.meta}>
        <span>{run.trigger}</span>
        <span>· started {relTimeAgo(run.created_at)}</span>
      </div>
    </div>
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
    <div className={classes.page}>
      <PageHeader title="Pipelines" subtitle="The factory's runs. A run that waits on you says so." />
      {first.loading && !first.data ? (
        <LoadingBlock label="Loading runs" />
      ) : isOwnerOnly(first.failure) ? (
        <OwnerOnlyBlock />
      ) : first.error ? (
        <ErrorBlock error={first.error} />
      ) : runs.length === 0 ? (
        <EmptyState title="No pipeline runs yet" />
      ) : (
        <div className={classes.list}>
          {runs.map((run) => (
            <RunRow key={run.run_id} run={run} />
          ))}
          {more.error ? <ErrorBlock error={more.error} /> : null}
          {cursor ? (
            <Button onPress={() => void loadMore()} isDisabled={more.loading}>
              {more.loading ? "Loading…" : "Load more"}
            </Button>
          ) : null}
        </div>
      )}
    </div>
  );
}
