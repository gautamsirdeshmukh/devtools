"""Stall alerts: a run stuck for two hours wakes the agent in its origin, at most every six hours."""

from __future__ import annotations

import json
from datetime import UTC, datetime, timedelta
from typing import Any

from fake_pipelines import MemoryStore
from strandly.ops.pipelines import stalls
from strandly.ops.pipelines.explain import Explainer

NOW = datetime(2026, 12, 29, 21, 0, tzinfo=UTC)


class _Runs:
    def __init__(self, status: str = "RUNNING") -> None:
        self.status_of = status

    def status(self, run: dict[str, Any]) -> str:
        return self.status_of


def _store(minutes_since_progress: float, *, awaiting: bool = False) -> MemoryStore:
    store = MemoryStore()
    store.create_run(
        {
            "run_id": "r-1",
            "created_at": "2026-12-29T10:00:00Z",
            "pipeline": "implement",
            "subject": {"repo": "acme/widgets", "number": 6224},
            "trigger": "slack:head",
            "invoked": True,
        }
    )
    last = (NOW - timedelta(minutes=minutes_since_progress)).strftime("%Y-%m-%dT%H:%M:%SZ")
    store.events["r-1"] = [
        {"seq": 0, "at": last, "kind": "started", "job": None, "detail": None},
        {"seq": 1, "at": last, "kind": "dispatched", "job": "plan-6/planner", "detail": None},
    ]
    if awaiting:
        store.add_packet("r-1", 1, {"headline": "Needs your call", "needs_you": []})
    return store


def _check(store: MemoryStore, now: datetime = NOW, status: str = "RUNNING") -> list[str]:
    explainer = Explainer(store, _Runs(status), clock=lambda: now.timestamp())
    return stalls.check(store, explainer, now)


def test_a_run_stuck_for_two_hours_wakes_the_agent_with_the_explain_summary() -> None:
    store = _store(130)

    assert _check(store) == ["r-1"]

    ((key, notice),) = store.notice_items.items()
    assert key[1] >= stalls.SEQ_BASE
    assert notice["notice"] == "stalled"
    facts = json.loads(notice["facts"])
    assert "STALLED: nothing has completed for 2h 10m" in facts["summary"]
    assert facts["phase"] == "planning, round 6: the planner is writing the plan"


def test_a_stall_alerts_at_most_once_every_six_hours() -> None:
    store = _store(130)
    assert _check(store) == ["r-1"]
    assert _check(store, NOW + timedelta(hours=1)) == []
    assert _check(store, NOW + timedelta(hours=6, minutes=1)) == ["r-1"]
    assert len(store.notice_items) == 2


def test_moving_runs_owner_waits_and_finished_runs_are_not_stalls() -> None:
    assert _check(_store(60)) == []
    assert _check(_store(300, awaiting=True)) == []
    assert _check(_store(300), status="FAILED") == []
