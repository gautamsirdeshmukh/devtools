"""The worker check: tell the owner, through the Slack head, when the desktop worker is offline.

When the cloud desktop's sign-in expires, the worker has no AWS credentials and can't report its
own outage, so it is checked from here instead, every few minutes. Offline means one thing: the
worker's heartbeat object (``workers/<id>/heartbeat.json`` in the artifacts bucket, rewritten every
minute) is missing or older than :data:`HEARTBEAT_STALE`. A queue backlog while the heartbeat is
fresh is a busy worker, not an offline one: it is logged and emitted as a metric, never sent.

Notices are deliberately rare:

- ``worker_offline`` is sent only once the heartbeat has been stale on :data:`CONFIRMATIONS`
  consecutive checks, and at most once per :data:`OFFLINE_COOLDOWN`, unless the worker came back
  and stayed up for :data:`STABLE_ONLINE` in between.
- ``worker_online`` is sent only to answer an offline notice that was actually sent.
- A worker that wrote a ``stopping`` heartbeat on its way down (a planned restart) gets
  :data:`RESTART_GRACE` on top of the stale threshold.

Each check logs one JSON decision line (``state``, heartbeat ``age``, ``backlog``, ``notified``).
A notice asynchronously invokes the Slack head's relay with ``{"__strands_factory_notice": {...}}``,
carrying only its kind, the worker and a reason code; the relay writes the message itself.
"""

from __future__ import annotations

import json
import logging
import os
from dataclasses import asdict, dataclass, replace
from datetime import UTC, datetime, timedelta
from typing import Any

from strandly.ops import metrics
from strandly.ops.pipelines.store import Store

logger = logging.getLogger(__name__)

NOTICE_JOB = "__strands_factory_notice"
#: A heartbeat older than this is stale.
HEARTBEAT_STALE = timedelta(minutes=15)
#: Extra time a worker that announced a restart gets before its heartbeat counts as stale.
RESTART_GRACE = timedelta(minutes=10)
#: Consecutive stale checks before the owner hears about it.
CONFIRMATIONS = 2
#: At most one offline notice in this window...
OFFLINE_COOLDOWN = timedelta(hours=6)
#: ...unless the worker recovered after that notice and stayed up at least this long.
STABLE_ONLINE = timedelta(hours=1)
#: A desktop job waiting longer than this on a live worker is logged as a backlog.
BACKLOG = timedelta(minutes=10)


def heartbeat_key(worker: str) -> str:
    return f"workers/{worker}/heartbeat.json"


@dataclass(frozen=True)
class Beat:
    """The worker's last heartbeat: when it was written, and whether it said it was stopping."""

    at: datetime
    stopping: bool = False


@dataclass(frozen=True)
class WorkerState:
    """What the check remembers between runs (the control table's ``worker#<id>/state`` item)."""

    status: str = "online"
    #: Consecutive checks that found the heartbeat stale.
    stale_checks: int = 0
    #: Whether an offline notice was sent for the current outage (so recovery is announced).
    offline_notified: bool = False
    #: When the last offline notice was sent.
    last_offline_notice: str | None = None
    #: When the worker was last seen coming back (or first seen) online.
    online_since: str | None = None
    #: When the current outage was first noticed.
    offline_since: str | None = None
    reason: str = "recovered"

    @classmethod
    def from_item(cls, item: dict[str, Any] | None) -> WorkerState:
        if not item:
            return cls()
        status = str(item.get("status") or "online")
        # An item written before these fields existed recorded an offline notice as status offline.
        notified = item.get("offline_notified")
        return cls(
            status=status,
            stale_checks=int(item.get("stale_checks") or 0),
            offline_notified=status == "offline" if notified is None else bool(notified),
            last_offline_notice=item.get("last_offline_notice"),
            online_since=item.get("online_since"),
            offline_since=item.get("offline_since"),
            reason=str(item.get("reason") or "recovered"),
        )

    def to_item(self) -> dict[str, Any]:
        return {k: v for k, v in asdict(self).items() if v is not None}


def stale_reason(now: datetime, beat: Beat | None) -> str | None:
    """Why the heartbeat counts as stale (``never_seen`` or ``heartbeat``), or ``None``."""
    if beat is None:
        return "never_seen"
    limit = HEARTBEAT_STALE + (RESTART_GRACE if beat.stopping else timedelta(0))
    return "heartbeat" if now - beat.at > limit else None


def decide(now: datetime, reason: str | None, state: WorkerState) -> tuple[WorkerState, str | None]:
    """The next state, and the notice to send (``worker_offline``/``worker_online``) if any."""
    stamp = now.isoformat()
    if reason is None:
        notice = "worker_online" if state.offline_notified else None
        online_since = (
            state.online_since if state.status == "online" and state.online_since else stamp
        )
        return (
            WorkerState(
                status="online",
                last_offline_notice=state.last_offline_notice,
                online_since=online_since,
                reason="recovered",
            ),
            notice,
        )
    checks = state.stale_checks + 1
    offline_since = (
        state.offline_since if state.status == "offline" and state.offline_since else stamp
    )
    stale = replace(
        state, status="offline", stale_checks=checks, offline_since=offline_since, reason=reason
    )
    if checks < CONFIRMATIONS or state.offline_notified or not _may_notify(state, offline_since):
        return stale, None
    return replace(stale, offline_notified=True, last_offline_notice=stamp), "worker_offline"


def _may_notify(state: WorkerState, offline_since: str) -> bool:
    """Outside the cooldown, or the worker came back after the last notice and stayed up."""
    if state.last_offline_notice is None:
        return True
    last = datetime.fromisoformat(state.last_offline_notice)
    if datetime.fromisoformat(offline_since) - last >= OFFLINE_COOLDOWN:
        return True
    if state.online_since is None:
        return False
    up = datetime.fromisoformat(state.online_since)
    return up > last and datetime.fromisoformat(offline_since) - up >= STABLE_ONLINE


def last_heartbeat(s3: Any, bucket: str, worker: str) -> Beat | None:
    """The worker's last heartbeat, or ``None`` when there is none."""
    try:
        obj = s3.get_object(Bucket=bucket, Key=heartbeat_key(worker))
    except Exception as e:  # noqa: BLE001 — only a missing object means "never beat"
        if getattr(e, "response", {}).get("Error", {}).get("Code") in {
            "404",
            "NoSuchKey",
            "NotFound",
        }:
            return None
        raise
    at: datetime = obj["LastModified"]
    try:
        body = json.loads(obj["Body"].read())
    except (ValueError, TypeError):
        body = {}
    return Beat(at=at, stopping=isinstance(body, dict) and body.get("stopping") is True)


def oldest_unclaimed(cloudwatch: Any, queue_name: str, now: datetime) -> timedelta | None:
    """The age of the oldest desktop job over the last few minutes, or ``None`` with no data."""
    response = cloudwatch.get_metric_data(
        MetricDataQueries=[
            {
                "Id": "age",
                "MetricStat": {
                    "Metric": {
                        "Namespace": "AWS/SQS",
                        "MetricName": "ApproximateAgeOfOldestMessage",
                        "Dimensions": [{"Name": "QueueName", "Value": queue_name}],
                    },
                    "Period": 60,
                    "Stat": "Maximum",
                },
            }
        ],
        StartTime=now - timedelta(minutes=5),
        EndTime=now,
    )
    values = [
        v for result in response.get("MetricDataResults", []) for v in result.get("Values", [])
    ]
    return timedelta(seconds=max(values)) if values else None


def check(
    *,
    store: Store,
    s3: Any,
    cloudwatch: Any,
    lambda_client: Any,
    bucket: str,
    queue_name: str,
    worker: str,
    relay: str,
    now: datetime,
) -> dict[str, Any]:
    """Check the worker once; notify the owner only as :func:`decide` allows."""
    beat = last_heartbeat(s3, bucket, worker)
    reason = stale_reason(now, beat)
    backlog = oldest_unclaimed(cloudwatch, queue_name, now)
    state, notice = decide(now, reason, WorkerState.from_item(store.worker_state(worker)))
    if notice is not None:
        lambda_client.invoke(
            FunctionName=relay,
            InvocationType="Event",
            Payload=json.dumps(
                {
                    NOTICE_JOB: {
                        "kind": notice,
                        "worker": worker,
                        "reason": state.reason,
                        "since": now.isoformat(),
                    }
                }
            ).encode(),
        )
    # Recorded after the notice is handed over: a failed invoke retries on the next check.
    store.put_worker_state(worker, state.to_item())
    backlogged = reason is None and backlog is not None and backlog > BACKLOG
    if backlogged and backlog is not None:
        metrics.emit({"WorkerBacklogSeconds": (backlog.total_seconds(), "Seconds")})
    decision = {
        "worker": worker,
        "state": state.status,
        "reason": state.reason,
        "stale_checks": state.stale_checks,
        "stopping": bool(beat and beat.stopping),
        "age": None if beat is None else round((now - beat.at).total_seconds()),
        "backlog": None if backlog is None else round(backlog.total_seconds()),
        "backlogged": backlogged,
        "notified": notice,
    }
    print(json.dumps({"worker_check": decision}))  # noqa: T201 — the decision log, always on
    return {"status": state.status, "notified": notice is not None}


def lambda_handler(event: dict[str, Any], context: Any = None) -> dict[str, Any]:
    import boto3

    relay = os.environ["PIPELINES_RELAY_FUNCTION"]
    region = relay.split(":")[3] if relay.startswith("arn:") else None
    now = datetime.now(UTC)
    if os.environ.get("PIPELINES_RUN_TABLE"):
        _check_stalls(boto3, now)
    return check(
        store=Store(boto3.client("dynamodb"), os.environ["PIPELINES_CONTROL_TABLE"]),
        s3=boto3.client("s3"),
        cloudwatch=boto3.client("cloudwatch"),
        lambda_client=boto3.client("lambda", region_name=region),
        bucket=os.environ["PIPELINES_ARTIFACTS_BUCKET"],
        queue_name=os.environ["PIPELINES_DESKTOP_QUEUE_NAME"],
        worker=os.environ["PIPELINES_WORKER_ID"],
        relay=relay,
        now=now,
    )


def _check_stalls(boto3: Any, now: datetime) -> None:
    """Alert the runs that stopped moving; a failure here never stops the worker check."""
    from strandly.ops.pipelines import stalls
    from strandly.ops.pipelines.explain import Explainer
    from strandly.ops.pipelines.runs import Runs

    try:
        store = Store(
            boto3.client("dynamodb"),
            os.environ["PIPELINES_CONTROL_TABLE"],
            os.environ["PIPELINES_RUN_TABLE"],
        )
        explainer = Explainer(
            store,
            Runs(store, boto3.client("lambda"), os.environ["PIPELINES_ORCHESTRATOR"]),
            s3=boto3.client("s3"),
            sqs=boto3.client("sqs"),
            bucket=os.environ["PIPELINES_ARTIFACTS_BUCKET"],
            queue_url=os.environ.get("PIPELINES_DESKTOP_QUEUE_URL"),
            worker=os.environ["PIPELINES_WORKER_ID"],
        )
        stalls.check(store, explainer, now)
    except Exception:  # noqa: BLE001 — logged; the next check tries again
        logger.exception("pipelines: the stall check failed")
