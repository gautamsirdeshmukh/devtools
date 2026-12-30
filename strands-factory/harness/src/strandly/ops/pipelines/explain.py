"""Explain a run: where it is, what it waits on, and what went wrong, from the factory's records.

Deterministic: everything comes from the run item, its run log, its packets and digest, the
desktop worker's heartbeat and the desktop job queue, never from a model. The Slack head's agent
answers status questions with it, and the stall check sends its summary when a run stops moving.
"""

from __future__ import annotations

import json
import logging
import re
import time
from collections.abc import Callable
from datetime import UTC, datetime, timedelta
from typing import Any

logger = logging.getLogger(__name__)

#: No completed job (and no owner wait) for this long is a stall.
STALL_AFTER = timedelta(hours=2)
#: A heartbeat older than this means the worker is offline.
WORKER_STALE = timedelta(minutes=3)
TERMINAL = frozenset({"SUCCEEDED", "FAILED", "TIMED_OUT", "STOPPED"})
#: Events that show a run moving.
PROGRESS = frozenset({"started", "completed", "reused", "decided", "unit_started", "unit_ended"})
LAST_ERRORS = 3
#: How many of a run's latest events explain reads: enough for a long epic's whole attempt.
EVENTS = 3000

_STEP = re.compile(r"^(plan|critique|dialogue|bug-check|round|fix|publish)-(\d+)")
_PHASES = {
    "intake": "intake: resolving the subject",
    "plan": "planning, round {n}: the planner is writing the plan",
    "critique": "plan critique, round {n}: the critics judge the plan",
    "dialogue": "plan critique, round {n}: the critics argue out their objections",
    "bug-check": "planning, round {n}: the critics check the reported bug",
    "build": "building: writing the tests and the change",
    "round": "review round {n}: gates, review lenses and verification",
    "fix": "fix round {n}: the fixer answers the findings",
    "publish": "publishing what the owner approved",
}


def _parse(at: Any) -> datetime | None:
    if not isinstance(at, str):
        return None
    try:
        parsed = datetime.fromisoformat(at.replace("Z", "+00:00"))
    except ValueError:
        return None
    return parsed if parsed.tzinfo else parsed.replace(tzinfo=UTC)


def _ago(now: datetime, then: datetime | None) -> str:
    if then is None:
        return "an unknown time"
    seconds = max(int((now - then).total_seconds()), 0)
    if seconds < 90:
        return f"{seconds}s"
    minutes = seconds // 60
    if minutes < 90:
        return f"{minutes}m"
    return f"{minutes // 60}h {minutes % 60:02d}m"


def _iso(at: datetime | None) -> str | None:
    return at.strftime("%Y-%m-%dT%H:%M:%SZ") if at else None


def current_attempt(events: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """The events of the run's latest attempt: from its last ``started`` event on."""
    starts = [i for i, e in enumerate(events) if e.get("kind") == "started"]
    return events[starts[-1] :] if starts else events


def phase_of(job: str | None, epic: bool) -> tuple[str | None, str]:
    """The step a job belongs to (``critique-5``) and the phase in plain words."""
    if epic:
        return None, "following the epic's units, each its own run"
    if not job:
        return None, "starting"
    step = job.split("/", 1)[0]
    match = _STEP.match(step)
    if match:
        kind, n = match.group(1), match.group(2)
        return f"{kind}-{n}", _PHASES[kind].format(n=n)
    kind = step.split("-", 1)[0]
    return step, _PHASES.get(kind, step)


def in_flight(events: list[dict[str, Any]], now: datetime) -> list[dict[str, Any]]:
    """Jobs this attempt dispatched that haven't completed, oldest first."""
    open_jobs: dict[str, datetime | None] = {}
    for event in events:
        job, kind = event.get("job"), event.get("kind")
        if not job:
            continue
        if kind == "dispatched":
            open_jobs[job] = _parse(event.get("at"))
        elif kind in ("completed", "reused"):
            open_jobs.pop(job, None)
    return [
        {"job": job, "since": _iso(at), "age": _ago(now, at)}
        for job, at in sorted(open_jobs.items(), key=lambda kv: kv[1] or now)
    ]


def worker_state(beat: dict[str, Any] | None, now: datetime) -> dict[str, Any]:
    """The desktop worker as its heartbeat shows it."""
    if beat is None:
        return {"online": False, "seen": False}
    at = beat.get("at")
    at = at if isinstance(at, datetime) else _parse(at)
    body = beat.get("body") or {}
    state = {
        "online": bool(at and now - at <= WORKER_STALE) and not body.get("stopping"),
        "seen": True,
        "heartbeat": _iso(at),
        "heartbeat_age": _ago(now, at),
        "running": body.get("running"),
    }
    for key in ("concurrency", "max_concurrency", "throttles", "backoffs"):
        if key in body:
            state[key] = body[key]
    if isinstance(body.get("last_backoff_at"), int):
        state["last_backoff_at"] = _iso(datetime.fromtimestamp(body["last_backoff_at"], UTC))
    return state


def explain(
    *,
    run: dict[str, Any],
    status: str,
    events: list[dict[str, Any]],
    packets: list[dict[str, Any]],
    digest: dict[str, Any] | None,
    worker: dict[str, Any] | None,
    queue: dict[str, int] | None,
    now: datetime,
) -> dict[str, Any]:
    """Everything a status question needs, and a plain-language summary of it."""
    attempt_events = current_attempt(events)
    jobs = [
        e
        for e in attempt_events
        if e.get("job") and e.get("kind") in ("dispatched", "completed", "reused")
    ]
    last_job = jobs[-1]["job"] if jobs else None
    epic = any(e.get("kind") == "epic" for e in attempt_events)
    step, phase = phase_of(last_job, epic)
    flying = in_flight(attempt_events, now)
    owner = [
        {
            "packet": p.get("seq"),
            "headline": p.get("headline"),
            "since": p.get("created_at"),
            "age": _ago(now, _parse(p.get("created_at"))),
        }
        for p in packets
        if p.get("state") == "awaiting"
    ]
    units = (digest or {}).get("units") or []
    published = {u.get("id") for u in units if (u.get("status") or {}).get("state") == "published"}
    dependencies = [
        {
            "unit": u.get("id"),
            "waits_for": [d for d in u.get("depends_on") or [] if d not in published],
        }
        for u in units
        if (u.get("status") or {}).get("state") == "waiting" and u.get("depends_on")
    ]
    reused = sum(1 for e in attempt_events if e.get("kind") == "reused")
    attempts = [
        {k: a.get(k) for k in ("attempt", "status", "error", "until")}
        for a in run.get("attempts") or []
    ]
    errors = [
        {"at": e.get("at"), "job": e.get("job"), "error": (e.get("detail") or {}).get("error")}
        for e in events
        if e.get("kind") == "failed"
    ][-LAST_ERRORS:]
    # How this attempt ended is its own error, never an earlier attempt's.
    ended_with = [
        (e.get("detail") or {}).get("error") for e in attempt_events if e.get("kind") == "failed"
    ]
    progress = [_parse(e.get("at")) for e in attempt_events if e.get("kind") in PROGRESS]
    last_progress = max((p for p in progress if p), default=None)
    live = worker_state(worker, now)
    taken = (queue or {}).get("taken")
    running = live.get("running") if live.get("online") else 0
    held = max(taken - (running or 0), 0) if isinstance(taken, int) else None
    # An epic waits on its units' own runs, which make their own progress.
    units_running = sum(1 for u in units if (u.get("status") or {}).get("state") == "running")
    stalled = (
        status not in TERMINAL
        and not owner
        and not units_running
        and last_progress is not None
        and now - last_progress >= STALL_AFTER
    )
    facts = {
        "run_id": run.get("run_id"),
        "pipeline": run.get("pipeline"),
        "subject": run.get("subject"),
        "status": status,
        "attempt": int(run.get("attempt") or 0),
        "phase": phase,
        "step": step,
        "last_job": last_job,
        "waiting_on": {
            "owner": owner,
            "jobs": {
                "in_flight": flying,
                "queued": (queue or {}).get("queued"),
                "taken_by_worker": taken,
                "running_on_worker": running,
                "held_by_worker": held,
            },
            "dependencies": dependencies,
            "units_running": units_running,
        },
        "reuse": {"reused_this_attempt": reused, "earlier_attempts": attempts},
        "worker": live,
        "last_errors": errors,
        "attempt_error": ended_with[-1] if ended_with else None,
        "last_progress": _iso(last_progress),
        "stalled": stalled,
    }
    facts["summary"] = summarize(facts, now, last_progress)
    return facts


def summarize(facts: dict[str, Any], now: datetime, last_progress: datetime | None) -> str:
    """The facts in a few plain sentences, the broken and the owner's parts first."""
    subject = facts.get("subject") or {}
    item = f"{subject.get('repo')}#{subject.get('number')}"
    status, waiting = facts["status"], facts["waiting_on"]
    jobs, worker = waiting["jobs"], facts["worker"]
    lines = [
        f"Run {facts['run_id']} ({facts.get('pipeline')} on {item}), attempt {facts['attempt']}: "
        f"{status.lower()}, {facts['phase']}."
    ]
    error = facts.get("attempt_error")
    if status == "STOPPED" and not error:
        lines.append(
            "This attempt was stopped, not broken: it recorded no error (an operator stop, "
            "usually right before a redrive). Redrive it to resume."
        )
    elif status in ("FAILED", "TIMED_OUT", "STOPPED"):
        lines.append(
            f"BROKEN: the run ended {status.lower()} ({error or 'no error recorded'}). It needs a "
            "fix and a retry."
        )
    if not worker.get("online") and jobs["in_flight"]:
        seen = (
            f"last heartbeat {worker['heartbeat_age']} ago" if worker.get("seen") else "never seen"
        )
        lines.append(
            f"BROKEN: the desktop worker is offline ({seen}), so {len(jobs['in_flight'])} jobs "
            "can't run. Likely expired credentials: the owner renews them on the desktop."
        )
    for wait in waiting["owner"]:
        lines.append(
            f'Waiting on the owner: packet {wait["packet"]}, "{wait["headline"]}", '
            f"for {wait['age']}."
        )
    if jobs["in_flight"]:
        steps = sorted({j["job"].split("/", 1)[0] for j in jobs["in_flight"]})
        shown = ", ".join(steps[:3]) + (f" and {len(steps) - 3} more" if len(steps) > 3 else "")
        split = ""
        if isinstance(jobs.get("taken_by_worker"), int):
            split = (
                f" (worker: {jobs['running_on_worker'] or 0} running, "
                f"{jobs['held_by_worker'] or 0} held; queue: {jobs.get('queued') or 0} waiting, "
                "all runs together)"
            )
        lines.append(
            f"{len(jobs['in_flight'])} jobs in flight, the oldest for "
            f"{jobs['in_flight'][0]['age']}: {shown}{split}."
        )
    if waiting["dependencies"]:
        lines.append(f"{len(waiting['dependencies'])} units wait for units they depend on.")
    if worker.get("online"):
        pace = ""
        if "concurrency" in worker:
            pace = f", {worker['concurrency']} at once"
            if worker.get("max_concurrency") and worker["concurrency"] < worker["max_concurrency"]:
                pace += f" of {worker['max_concurrency']} (backed off for model throttling)"
        lines.append(f"The worker is online (heartbeat {worker['heartbeat_age']} ago{pace}).")
    if facts["stalled"]:
        lines.append(
            f"STALLED: nothing has completed for {_ago(now, last_progress)} and nothing waits on "
            "the owner."
        )
    reuse = facts["reuse"]
    if reuse["reused_this_attempt"]:
        lines.append(
            f"This attempt reused {reuse['reused_this_attempt']} jobs from earlier attempts."
        )
    if facts["last_errors"] and status not in ("FAILED", "TIMED_OUT", "STOPPED"):
        last = facts["last_errors"][-1]
        lines.append(f"Last error ({last['at']}): {str(last['error'])[:300]}")
    return " ".join(lines)


class Explainer:
    """Explains runs from the control and run tables, the worker's heartbeat and the job queue."""

    def __init__(
        self,
        store: Any,
        runs: Any,
        *,
        s3: Any = None,
        sqs: Any = None,
        bucket: str | None = None,
        queue_url: str | None = None,
        worker: str = "desktop",
        clock: Callable[[], float] = time.time,
    ) -> None:
        self._store, self._runs = store, runs
        self._s3, self._sqs = s3, sqs
        self._bucket, self._queue_url, self._worker = bucket, queue_url, worker
        self._clock = clock

    def explain(self, run: dict[str, Any]) -> dict[str, Any]:
        run_id = run["run_id"]
        digest = self._store.get_digest(run_id)
        packets = []
        for item in self._store.packets(run_id):
            packet = json.loads(item["packet"])
            packets.append(
                {
                    "seq": item["seq"],
                    "state": item.get("state"),
                    "headline": packet.get("headline"),
                    "created_at": item.get("created_at"),
                }
            )
        return explain(
            run=run,
            status=self._runs.status(run),
            events=self._store.run_events(run_id, limit=EVENTS),
            packets=packets,
            digest=json.loads(digest["digest"]) if digest else None,
            worker=self.heartbeat(),
            queue=self.queue(),
            now=datetime.fromtimestamp(self._clock(), UTC),
        )

    def heartbeat(self) -> dict[str, Any] | None:
        """The desktop worker's last heartbeat, ``None`` when it never beat or can't be read."""
        if self._s3 is None or not self._bucket:
            return None
        try:
            obj = self._s3.get_object(
                Bucket=self._bucket, Key=f"workers/{self._worker}/heartbeat.json"
            )
            body = json.loads(obj["Body"].read())
        except Exception:  # noqa: BLE001 — explain reports what it can read
            logger.warning("pipelines: explain could not read the worker heartbeat", exc_info=True)
            return None
        return {"at": obj["LastModified"], "body": body if isinstance(body, dict) else {}}

    def queue(self) -> dict[str, int] | None:
        """The desktop job queue: jobs waiting for the worker, and jobs it has taken."""
        if self._sqs is None or not self._queue_url:
            return None
        try:
            attrs = self._sqs.get_queue_attributes(
                QueueUrl=self._queue_url,
                AttributeNames=[
                    "ApproximateNumberOfMessages",
                    "ApproximateNumberOfMessagesNotVisible",
                ],
            )["Attributes"]
        except Exception:  # noqa: BLE001 — explain reports what it can read
            logger.warning("pipelines: explain could not read the desktop queue", exc_info=True)
            return None
        return {
            "queued": int(attrs.get("ApproximateNumberOfMessages", 0)),
            "taken": int(attrs.get("ApproximateNumberOfMessagesNotVisible", 0)),
        }
