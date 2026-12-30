"""Explain: a run's phase, what it waits on, its attempts, the worker and its errors, in plain words."""

from __future__ import annotations

import io
import json
from datetime import UTC, datetime, timedelta
from typing import Any

from strandly.ops.pipelines.explain import explain

NOW = datetime(2026, 12, 29, 21, 0, tzinfo=UTC)


def at(minutes_ago: float) -> str:
    return (NOW - timedelta(minutes=minutes_ago)).strftime("%Y-%m-%dT%H:%M:%SZ")


def event(kind: str, minutes_ago: float, job: str | None = None, **detail: Any) -> dict[str, Any]:
    return {"kind": kind, "at": at(minutes_ago), "job": job, "detail": detail or None}


RUN = {
    "run_id": "r-1",
    "pipeline": "implement",
    "subject": {"repo": "acme/widgets", "number": 6224},
    "attempt": 7,
    "attempts": [{"attempt": 6, "status": "FAILED", "error": None, "until": at(70)}],
}


def beat(minutes_ago: float, **body: Any) -> dict[str, Any]:
    return {"at": NOW - timedelta(minutes=minutes_ago), "body": {"worker": "desktop", **body}}


def explained(**overrides: Any) -> dict[str, Any]:
    args: dict[str, Any] = {
        "run": RUN,
        "status": "RUNNING",
        "events": [],
        "packets": [],
        "digest": None,
        "worker": beat(0.5, running=3, concurrency=3, max_concurrency=16),
        "queue": {"queued": 0, "taken": 5},
        "now": NOW,
    }
    args.update(overrides)
    return explain(**args)


def test_a_planning_run_waiting_on_the_owner_while_its_critics_run() -> None:
    events = [
        event("failed", 200, error="job critique-5/plan-critic-correctness failed: 401"),
        event("started", 65),
        event("reused", 64, "plan-5/planner"),
        event("reused", 64, "critique-5/plan-critic-buildability"),
        event("awaiting_owner", 63, "owner-1"),
        event("dispatched", 62, "critique-5/plan-critic-correctness"),
        event("dispatched", 62, "critique-5-a/plan-critic-correctness"),
        event("completed", 20, "critique-5-a/plan-critic-correctness"),
    ]
    packets = [
        {"seq": 1, "state": "awaiting", "headline": "15 design questions", "created_at": at(63)}
    ]

    facts = explained(events=events, packets=packets)

    assert facts["step"] == "critique-5"
    assert facts["phase"] == "plan critique, round 5: the critics judge the plan"
    assert facts["waiting_on"]["owner"] == [
        {"packet": 1, "headline": "15 design questions", "since": at(63), "age": "63m"}
    ]
    jobs = facts["waiting_on"]["jobs"]
    assert [j["job"] for j in jobs["in_flight"]] == ["critique-5/plan-critic-correctness"]
    assert (jobs["running_on_worker"], jobs["held_by_worker"]) == (3, 2)
    assert facts["reuse"]["reused_this_attempt"] == 2
    assert facts["reuse"]["earlier_attempts"][0]["status"] == "FAILED"
    assert "401" in facts["last_errors"][0]["error"]
    assert not facts["stalled"]
    summary = facts["summary"]
    assert summary.startswith(
        "Run r-1 (implement on acme/widgets#6224), attempt 7: running, plan critique"
    )
    assert 'Waiting on the owner: packet 1, "15 design questions", for 63m.' in summary
    assert "1 jobs in flight, the oldest for 62m: critique-5" in summary
    assert "3 at once of 16 (backed off for model throttling)" in summary
    assert "reused 2 jobs" in summary
    assert "BROKEN" not in summary


def test_a_failed_run_and_an_offline_worker_are_called_broken() -> None:
    events = [
        event("started", 30),
        event("dispatched", 25, "plan-6/planner"),
        event("failed", 5, error="job plan-6/planner failed: lost"),
    ]

    failed = explained(status="FAILED", events=events, worker=beat(40, running=1))

    assert failed["worker"]["online"] is False
    assert "BROKEN: the run ended failed (job plan-6/planner failed: lost)" in failed["summary"]
    assert "BROKEN: the desktop worker is offline (last heartbeat 40m ago)" in failed["summary"]
    never = explained(events=events[:2], worker=None)
    assert "desktop worker is offline (never seen)" in never["summary"]


def test_a_stopped_attempt_is_not_blamed_on_an_earlier_attempts_error() -> None:
    events = [
        event("failed", 200, error="AccessDeniedException: not authorized to UpdateItem"),
        event("started", 60),
        event("dispatched", 30, "plan-7/planner"),
        event("completed", 2, "plan-7/planner"),
    ]

    stopped = explained(status="STOPPED", events=events)

    assert stopped["attempt_error"] is None
    assert "AccessDenied" not in stopped["summary"] and "BROKEN" not in stopped["summary"]
    assert "This attempt was stopped, not broken" in stopped["summary"]
    failed = explained(status="FAILED", events=[*events, event("failed", 1, error="lost")])
    assert "BROKEN: the run ended failed (lost)" in failed["summary"]


def test_no_completed_job_and_no_owner_wait_for_two_hours_is_a_stall() -> None:
    events = [event("started", 200), event("dispatched", 150, "plan-6/planner")]

    stalled = explained(events=events)

    assert stalled["stalled"] is True
    assert stalled["last_progress"] == at(200)
    assert "STALLED: nothing has completed for 3h 20m" in stalled["summary"]
    # Waiting on the owner is not a stall, however long.
    waiting = explained(
        events=events,
        packets=[{"seq": 1, "state": "awaiting", "headline": "Ready", "created_at": at(190)}],
    )
    assert waiting["stalled"] is False


def test_an_epic_reports_units_waiting_for_their_dependencies() -> None:
    digest = {
        "units": [
            {"id": "a", "depends_on": [], "status": {"state": "running"}},
            {"id": "b", "depends_on": ["a"], "status": {"state": "waiting"}},
        ]
    }
    facts = explained(events=[event("started", 10), event("epic", 9)], digest=digest)

    assert facts["phase"] == "following the epic's units, each its own run"
    assert facts["waiting_on"]["dependencies"] == [{"unit": "b", "waits_for": ["a"]}]
    assert facts["waiting_on"]["units_running"] == 1
    # Following running units for hours is waiting, not a stall.
    quiet = explained(events=[event("started", 300), event("epic", 299)], digest=digest)
    assert quiet["stalled"] is False
    assert "1 units wait for units they depend on." in facts["summary"]


class _S3:
    def get_object(self, *, Bucket: str, Key: str) -> dict[str, Any]:  # noqa: N803
        assert (Bucket, Key) == ("artifacts", "workers/desktop/heartbeat.json")
        body = json.dumps(
            {"worker": "desktop", "running": 2, "concurrency": 2, "max_concurrency": 16}
        )
        return {
            "LastModified": datetime.fromtimestamp(1_800_000_000 - 30, UTC),
            "Body": io.BytesIO(body.encode()),
        }


class _Sqs:
    def get_queue_attributes(self, *, QueueUrl: str, AttributeNames: list[str]) -> dict[str, Any]:  # noqa: N803
        assert QueueUrl == "https://sqs.example.com/desktop"
        return {
            "Attributes": {
                "ApproximateNumberOfMessages": "4",
                "ApproximateNumberOfMessagesNotVisible": "6",
            }
        }


def test_the_api_explains_a_run_from_its_records_the_heartbeat_and_the_queue() -> None:
    from test_pipelines_api import AGENT, Harness

    from strandly.ops.pipelines.api import Api, Settings

    h = Harness()
    h.run_with_packet()
    run_id = next(iter(h.store.runs))
    h.store.events[run_id] = [
        {"seq": 0, "at": "2027-01-15T07:55:00Z", "kind": "started", "job": None, "detail": None},
        {
            "seq": 1,
            "at": "2027-01-15T07:56:00Z",
            "kind": "dispatched",
            "job": "round-2/gates",
            "detail": None,
        },
    ]
    api = Api(
        h.store,  # type: ignore[arg-type]
        h.runs,
        h.api._decisions,
        Settings(
            repos=frozenset({"acme/widgets"}),
            owner_slack_user="U1",
            portal_url=None,
            artifacts_bucket="artifacts",
            desktop_queue_url="https://sqs.example.com/desktop",
        ),
        s3=_S3(),
        sqs=_Sqs(),
        clock=lambda: 1_800_000_000,
    )

    status, facts = api.handle("GET", ["runs", run_id, "explain"], {}, None, AGENT)

    assert status == 200
    assert facts["step"] == "round-2"
    assert facts["worker"]["online"] is True
    assert facts["worker"]["concurrency"] == 2
    jobs = facts["waiting_on"]["jobs"]
    assert (jobs["queued"], jobs["taken_by_worker"], jobs["held_by_worker"]) == (4, 6, 4)
    assert facts["waiting_on"]["owner"][0]["packet"] == 3
    assert api.handle("GET", ["runs", "r-" + "f" * 32, "explain"], {}, None, AGENT)[0] == 404
