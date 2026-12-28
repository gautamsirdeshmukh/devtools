"""The worker check: tell the owner, through the Slack head, when the desktop worker is offline.

When the cloud desktop's sign-in expires, the worker has no AWS credentials and can't report its
own outage, so it is checked from here instead, every few minutes. The worker is offline when its
heartbeat object (``workers/<id>/heartbeat.json`` in the artifacts bucket, rewritten every minute)
is missing or stale, or when a desktop job has waited unclaimed on the queue too long. On the first
check that finds it offline, and again on the first that finds it back, this asynchronously
invokes the Slack head's relay with ``{"__strands_factory_notice": {...}}``. The notice carries
only its kind, the worker and a reason code; the relay writes the message itself.
"""

from __future__ import annotations

import json
import logging
import os
from datetime import UTC, datetime, timedelta
from typing import Any

from strandly.ops.pipelines.store import Store

logger = logging.getLogger(__name__)

NOTICE_JOB = "__strands_factory_notice"
#: A heartbeat older than this means the worker is offline.
HEARTBEAT_STALE = timedelta(minutes=15)
#: A desktop job unclaimed for longer than this means the worker is offline.
UNCLAIMED = timedelta(minutes=10)


def heartbeat_key(worker: str) -> str:
    return f"workers/{worker}/heartbeat.json"


def offline_reason(
    now: datetime, heartbeat_at: datetime | None, oldest_unclaimed: timedelta | None
) -> str | None:
    """Why the worker is offline (``never_seen``, ``heartbeat`` or ``unclaimed_jobs``), or ``None``
    when online. ``never_seen``: no heartbeat was ever written, so the worker never started."""
    if heartbeat_at is None:
        return "never_seen"
    if now - heartbeat_at > HEARTBEAT_STALE:
        return "heartbeat"
    if oldest_unclaimed is not None and oldest_unclaimed > UNCLAIMED:
        return "unclaimed_jobs"
    return None


def last_heartbeat(s3: Any, bucket: str, worker: str) -> datetime | None:
    """When the heartbeat object was last written, or ``None`` when there is none."""
    try:
        head = s3.head_object(Bucket=bucket, Key=heartbeat_key(worker))
    except Exception as e:  # noqa: BLE001 — only a missing object means "never beat"
        if getattr(e, "response", {}).get("Error", {}).get("Code") in {
            "404",
            "NoSuchKey",
            "NotFound",
        }:
            return None
        raise
    at: datetime = head["LastModified"]
    return at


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
    """Check the worker once and notify the owner on a change of status."""
    reason = offline_reason(
        now, last_heartbeat(s3, bucket, worker), oldest_unclaimed(cloudwatch, queue_name, now)
    )
    status = "online" if reason is None else "offline"
    # A worker never seen before counts as online, so its first outage is reported.
    previous = store.worker_status(worker) or "online"
    if status == previous:
        return {"status": status, "notified": False}
    lambda_client.invoke(
        FunctionName=relay,
        InvocationType="Event",
        Payload=json.dumps(
            {
                NOTICE_JOB: {
                    "kind": f"worker_{status}",
                    "worker": worker,
                    "reason": reason or "recovered",
                    "since": now.isoformat(),
                }
            }
        ).encode(),
    )
    # Recorded after the notice is handed over: a failed invoke retries on the next check.
    store.set_worker_status(worker, status, now.isoformat(), reason or "recovered")
    logger.info("pipelines: worker %s is %s (%s)", worker, status, reason or "recovered")
    return {"status": status, "notified": True}


def lambda_handler(event: dict[str, Any], context: Any = None) -> dict[str, Any]:
    import boto3

    relay = os.environ["PIPELINES_RELAY_FUNCTION"]
    region = relay.split(":")[3] if relay.startswith("arn:") else None
    return check(
        store=Store(boto3.client("dynamodb"), os.environ["PIPELINES_CONTROL_TABLE"]),
        s3=boto3.client("s3"),
        cloudwatch=boto3.client("cloudwatch"),
        lambda_client=boto3.client("lambda", region_name=region),
        bucket=os.environ["PIPELINES_ARTIFACTS_BUCKET"],
        queue_name=os.environ["PIPELINES_DESKTOP_QUEUE_NAME"],
        worker=os.environ["PIPELINES_WORKER_ID"],
        relay=relay,
        now=datetime.now(UTC),
    )
