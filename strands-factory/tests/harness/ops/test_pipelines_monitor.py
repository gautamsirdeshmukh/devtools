"""The worker check: offline detection from the heartbeat and the queue, one notice per change."""

from __future__ import annotations

import json
from datetime import UTC, datetime, timedelta
from typing import Any

import pytest

from fake_pipelines import FakeLambda, client_error
from strandly.ops.pipelines.monitor import (
    HEARTBEAT_STALE,
    NOTICE_JOB,
    UNCLAIMED,
    check,
    heartbeat_key,
    offline_reason,
)

NOW = datetime(2026, 12, 27, 12, 0, tzinfo=UTC)
RELAY = "arn:aws:lambda:us-west-2:111111111111:function:example-relay"


class FakeS3:
    def __init__(self, last_modified: datetime | None) -> None:
        self.last_modified = last_modified
        self.heads: list[dict[str, Any]] = []

    def head_object(self, **kwargs: Any) -> dict[str, Any]:
        self.heads.append(kwargs)
        if self.last_modified is None:
            raise client_error("404", "HeadObject")
        return {"LastModified": self.last_modified}


class FakeCloudWatch:
    def __init__(self, ages: list[float]) -> None:
        self.ages = ages
        self.queries: list[dict[str, Any]] = []

    def get_metric_data(self, **kwargs: Any) -> dict[str, Any]:
        self.queries.append(kwargs)
        return {"MetricDataResults": [{"Id": "age", "Values": self.ages}]}


class StatusStore:
    def __init__(self, status: str | None = None) -> None:
        self.status = status
        self.writes: list[tuple[str, str, str, str]] = []

    def worker_status(self, worker: str) -> str | None:
        return self.status

    def set_worker_status(self, worker: str, status: str, at: str, reason: str) -> None:
        self.status = status
        self.writes.append((worker, status, at, reason))


def _check(store: StatusStore, s3: FakeS3, cw: FakeCloudWatch, lam: FakeLambda) -> dict[str, Any]:
    return check(
        store=store,  # type: ignore[arg-type]
        s3=s3,
        cloudwatch=cw,
        lambda_client=lam,
        bucket="artifacts",
        queue_name="example-desktop",
        worker="desktop",
        relay=RELAY,
        now=NOW,
    )


def _notices(lam: FakeLambda) -> list[dict[str, Any]]:
    return [json.loads(call["Payload"])[NOTICE_JOB] for call in lam.invokes]


@pytest.mark.parametrize(
    ("heartbeat_age", "oldest", "reason"),
    [
        (timedelta(minutes=1), None, None),
        (timedelta(minutes=1), UNCLAIMED, None),
        (HEARTBEAT_STALE, None, None),
        (HEARTBEAT_STALE + timedelta(seconds=1), None, "heartbeat"),
        (None, None, "never_seen"),
        (timedelta(minutes=1), UNCLAIMED + timedelta(seconds=1), "unclaimed_jobs"),
    ],
)
def test_offline_reason(
    heartbeat_age: timedelta | None, oldest: timedelta | None, reason: str | None
) -> None:
    heartbeat_at = None if heartbeat_age is None else NOW - heartbeat_age
    assert offline_reason(NOW, heartbeat_at, oldest) == reason


def test_a_worker_that_never_wrote_a_heartbeat_is_reported_never_seen() -> None:
    store, lam, s3 = StatusStore(), FakeLambda(), FakeS3(None)

    assert _check(store, s3, FakeCloudWatch([]), lam) == {"status": "offline", "notified": True}
    (invoke,) = lam.invokes
    notice = json.loads(invoke["Payload"])[NOTICE_JOB]
    assert notice["kind"] == "worker_offline"
    assert notice["reason"] == "never_seen"
    assert store.writes[-1][3] == "never_seen"
    assert s3.heads == [{"Bucket": "artifacts", "Key": "workers/desktop/heartbeat.json"}]


def test_a_stale_heartbeat_notifies_once_then_recovery_notifies_once() -> None:
    store, lam, cw = StatusStore(), FakeLambda(), FakeCloudWatch([])
    stale = FakeS3(NOW - timedelta(hours=1))

    assert _check(store, stale, cw, lam) == {"status": "offline", "notified": True}
    assert _check(store, stale, cw, lam) == {"status": "offline", "notified": False}
    fresh = FakeS3(NOW - timedelta(seconds=30))
    assert _check(store, fresh, cw, lam) == {"status": "online", "notified": True}
    assert _check(store, fresh, cw, lam) == {"status": "online", "notified": False}

    assert _notices(lam) == [
        {
            "kind": "worker_offline",
            "worker": "desktop",
            "reason": "heartbeat",
            "since": NOW.isoformat(),
        },
        {
            "kind": "worker_online",
            "worker": "desktop",
            "reason": "recovered",
            "since": NOW.isoformat(),
        },
    ]
    assert all(
        call["FunctionName"] == RELAY and call["InvocationType"] == "Event" for call in lam.invokes
    )
    assert stale.heads[0] == {"Bucket": "artifacts", "Key": heartbeat_key("desktop")}


def test_unclaimed_jobs_mark_a_beating_worker_offline() -> None:
    store, lam = StatusStore("online"), FakeLambda()
    cw = FakeCloudWatch([30.0, (UNCLAIMED + timedelta(minutes=1)).total_seconds()])

    assert _check(store, FakeS3(NOW), cw, lam) == {"status": "offline", "notified": True}
    assert _notices(lam)[0]["reason"] == "unclaimed_jobs"
    dims = cw.queries[0]["MetricDataQueries"][0]["MetricStat"]["Metric"]["Dimensions"]
    assert dims == [{"Name": "QueueName", "Value": "example-desktop"}]


def test_a_failed_notice_is_retried_on_the_next_check() -> None:
    store, lam, cw = StatusStore("online"), FakeLambda(), FakeCloudWatch([])
    lam.invoke_error = client_error("ServiceException", "Invoke")
    with pytest.raises(Exception, match="ServiceException"):
        _check(store, FakeS3(None), cw, lam)
    assert store.status == "online"

    lam.invoke_error = None
    assert _check(store, FakeS3(None), cw, lam) == {"status": "offline", "notified": True}


def test_other_s3_errors_are_not_read_as_a_missing_heartbeat() -> None:
    class Denied(FakeS3):
        def head_object(self, **kwargs: Any) -> dict[str, Any]:
            raise client_error("AccessDenied", "HeadObject")

    with pytest.raises(Exception, match="AccessDenied"):
        _check(StatusStore(), Denied(None), FakeCloudWatch([]), FakeLambda())
