"""The worker check: offline means a stale heartbeat, confirmed, rate-limited, and logged."""

from __future__ import annotations

import io
import json
from datetime import UTC, datetime, timedelta
from typing import Any

import pytest

from fake_pipelines import FakeLambda, client_error
from strandly.ops.pipelines.monitor import (
    BACKLOG,
    CONFIRMATIONS,
    HEARTBEAT_STALE,
    NOTICE_JOB,
    OFFLINE_COOLDOWN,
    RESTART_GRACE,
    STABLE_ONLINE,
    Beat,
    WorkerState,
    check,
    decide,
    heartbeat_key,
    stale_reason,
)

T0 = datetime(2026, 12, 27, 12, 0, tzinfo=UTC)
RELAY = "arn:aws:lambda:us-west-2:111111111111:function:example-relay"
CHECK = timedelta(minutes=5)


class FakeS3:
    """A heartbeat object written at ``at`` (``None``: never written)."""

    def __init__(self, at: datetime | None, stopping: bool = False) -> None:
        self.at, self.stopping = at, stopping
        self.gets: list[dict[str, Any]] = []

    def get_object(self, **kwargs: Any) -> dict[str, Any]:
        self.gets.append(kwargs)
        if self.at is None:
            raise client_error("NoSuchKey", "GetObject")
        body = {"worker": "desktop", "at": 0, "running": 0}
        if self.stopping:
            body["stopping"] = True
        return {"LastModified": self.at, "Body": io.BytesIO(json.dumps(body).encode())}


class FakeCloudWatch:
    def __init__(self, ages: list[float] | None = None) -> None:
        self.ages = ages or []

    def get_metric_data(self, **kwargs: Any) -> dict[str, Any]:
        return {"MetricDataResults": [{"Id": "age", "Values": self.ages}]}


class StateStore:
    def __init__(self, item: dict[str, Any] | None = None) -> None:
        self.item = item

    def worker_state(self, worker: str) -> dict[str, Any] | None:
        return self.item

    def put_worker_state(self, worker: str, state: dict[str, Any]) -> None:
        self.item = state


class Harness:
    """Runs checks on a fake clock, CHECK apart, against a worker whose last beat it controls."""

    def __init__(self) -> None:
        self.store, self.lam = StateStore(), FakeLambda()
        self.now = T0
        self.beat_at: datetime | None = T0
        self.stopping = False

    def tick(self, cw: FakeCloudWatch | None = None) -> dict[str, Any]:
        result = check(
            store=self.store,  # type: ignore[arg-type]
            s3=FakeS3(self.beat_at, self.stopping),
            cloudwatch=cw or FakeCloudWatch(),
            lambda_client=self.lam,
            bucket="artifacts",
            queue_name="example-desktop",
            worker="desktop",
            relay=RELAY,
            now=self.now,
        )
        self.now += CHECK
        return result

    def alive(self) -> None:
        self.beat_at = self.now

    def kinds(self) -> list[str]:
        return [json.loads(call["Payload"])[NOTICE_JOB]["kind"] for call in self.lam.invokes]


def run_down(h: Harness, minutes: int) -> None:
    """The worker stops beating; check until ``minutes`` have passed."""
    end = h.now + timedelta(minutes=minutes)
    while h.now < end:
        h.tick()


def run_up(h: Harness, minutes: int) -> None:
    end = h.now + timedelta(minutes=minutes)
    while h.now < end:
        h.alive()
        h.tick()


@pytest.mark.parametrize(
    ("age", "stopping", "reason"),
    [
        (timedelta(minutes=1), False, None),
        (HEARTBEAT_STALE, False, None),
        (HEARTBEAT_STALE + timedelta(seconds=1), False, "heartbeat"),
        (HEARTBEAT_STALE + RESTART_GRACE, True, None),
        (HEARTBEAT_STALE + RESTART_GRACE + timedelta(seconds=1), True, "heartbeat"),
        (None, False, "never_seen"),
    ],
)
def test_stale_reason(age: timedelta | None, stopping: bool, reason: str | None) -> None:
    beat = None if age is None else Beat(at=T0 - age, stopping=stopping)
    assert stale_reason(T0, beat) == reason


def test_a_backlog_on_a_live_worker_is_never_offline() -> None:
    h = Harness()
    backlog = FakeCloudWatch([(BACKLOG + timedelta(hours=2)).total_seconds()])
    for _ in range(20):
        h.alive()
        assert h.tick(backlog) == {"status": "online", "notified": False}
    assert h.kinds() == []


def test_offline_is_sent_only_after_two_consecutive_stale_checks() -> None:
    h = Harness()
    h.now = T0 + HEARTBEAT_STALE + timedelta(seconds=1)
    assert h.tick() == {"status": "offline", "notified": False}
    assert h.store.item is not None and h.store.item["stale_checks"] == 1
    assert h.tick() == {"status": "offline", "notified": True}
    assert CONFIRMATIONS == 2
    assert h.kinds() == ["worker_offline"]


def test_one_stale_check_then_recovery_sends_nothing() -> None:
    h = Harness()
    h.now = T0 + HEARTBEAT_STALE + timedelta(seconds=1)
    h.tick()
    h.alive()
    assert h.tick() == {"status": "online", "notified": False}
    assert h.kinds() == []


def test_back_online_answers_only_a_sent_offline_notice() -> None:
    h = Harness()
    run_down(h, 30)
    run_up(h, 10)
    assert h.kinds() == ["worker_offline", "worker_online"]


def test_a_quick_restart_with_a_stopping_marker_is_silent() -> None:
    h = Harness()
    h.stopping = True
    # Down 24 minutes: past the stale threshold, inside threshold + restart grace.
    run_down(h, 24)
    h.stopping = False
    run_up(h, 10)
    assert h.kinds() == []


def test_a_restart_that_never_comes_back_is_still_reported() -> None:
    h = Harness()
    h.stopping = True
    run_down(h, 60)
    assert h.kinds() == ["worker_offline"]


def test_flapping_sends_at_most_one_offline_notice_per_cooldown() -> None:
    h = Harness()
    for _ in range(10):  # down 30 minutes, up 20 minutes, ten times (about 8 hours)
        run_down(h, 30)
        run_up(h, 20)
    elapsed = h.now - T0
    offline = h.kinds().count("worker_offline")
    assert offline <= elapsed // OFFLINE_COOLDOWN + 1
    assert h.kinds().count("worker_online") == offline
    # Every recovery notice answers an offline notice.
    assert all(
        k == "worker_online" for k in h.kinds()[1::2]
    ) and all(k == "worker_offline" for k in h.kinds()[::2])


def test_a_new_outage_after_a_stable_hour_is_reported_inside_the_cooldown() -> None:
    h = Harness()
    run_down(h, 30)
    run_up(h, int(STABLE_ONLINE.total_seconds() // 60) + 10)
    run_down(h, 30)
    assert h.now - T0 < OFFLINE_COOLDOWN
    assert h.kinds() == ["worker_offline", "worker_online", "worker_offline"]


def test_a_new_outage_after_a_short_recovery_is_not_reported_inside_the_cooldown() -> None:
    h = Harness()
    run_down(h, 30)
    run_up(h, 20)
    run_down(h, 30)
    assert h.kinds() == ["worker_offline", "worker_online"]


def test_a_worker_that_never_wrote_a_heartbeat_is_reported_never_seen() -> None:
    h = Harness()
    h.beat_at = None
    h.tick()
    h.tick()
    (invoke,) = h.lam.invokes
    notice = json.loads(invoke["Payload"])[NOTICE_JOB]
    assert notice == {
        "kind": "worker_offline",
        "worker": "desktop",
        "reason": "never_seen",
        "since": (T0 + CHECK).isoformat(),
    }
    assert invoke["FunctionName"] == RELAY and invoke["InvocationType"] == "Event"


def test_a_failed_notice_is_retried_on_the_next_check() -> None:
    h = Harness()
    h.now = T0 + HEARTBEAT_STALE + timedelta(seconds=1)
    h.tick()
    h.lam.invoke_error = client_error("ServiceException", "Invoke")
    with pytest.raises(Exception, match="ServiceException"):
        h.tick()
    assert h.store.item is not None and not h.store.item["offline_notified"]
    h.lam.invoke_error = None
    assert h.tick()["notified"] is True


def test_other_s3_errors_are_not_read_as_a_missing_heartbeat() -> None:
    class Denied(FakeS3):
        def get_object(self, **kwargs: Any) -> dict[str, Any]:
            raise client_error("AccessDenied", "GetObject")

    with pytest.raises(Exception, match="AccessDenied"):
        check(
            store=StateStore(),  # type: ignore[arg-type]
            s3=Denied(None),
            cloudwatch=FakeCloudWatch(),
            lambda_client=FakeLambda(),
            bucket="artifacts",
            queue_name="example-desktop",
            worker="desktop",
            relay=RELAY,
            now=T0,
        )


def test_each_check_logs_its_decision(capsys: pytest.CaptureFixture[str]) -> None:
    h = Harness()
    h.alive()
    h.tick(FakeCloudWatch([(BACKLOG + timedelta(minutes=5)).total_seconds()]))
    (line,) = [json.loads(x) for x in capsys.readouterr().out.splitlines() if "worker_check" in x]
    decision = line["worker_check"]
    assert decision["state"] == "online"
    assert decision["age"] == 0
    assert decision["backlog"] == (BACKLOG + timedelta(minutes=5)).total_seconds()
    assert decision["backlogged"] is True
    assert decision["notified"] is None


def test_a_legacy_offline_item_still_gets_its_recovery_notice() -> None:
    state, notice = decide(T0, None, WorkerState.from_item({"status": "offline", "reason": "x"}))
    assert notice == "worker_online"
    assert state.status == "online"


def test_the_heartbeat_key() -> None:
    assert heartbeat_key("desktop") == "workers/desktop/heartbeat.json"
