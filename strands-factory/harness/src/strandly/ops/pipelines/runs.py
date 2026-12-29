"""Starting runs and reading their status.

A run starts as an asynchronous durable invocation of the orchestrator whose execution name is the
run id, itself derived from the trigger's dedup key. The run item is written first and its stored
``StartRun`` is what every invocation sends, so a repeated trigger reaches Lambda with the same
name and payload, which Lambda answers with the existing execution instead of a second run.
"""

from __future__ import annotations

import json
import logging
from typing import Any

from strandly.ops.pipelines import model
from strandly.ops.pipelines.store import Store

logger = logging.getLogger(__name__)

TERMINAL = frozenset({"SUCCEEDED", "FAILED", "TIMED_OUT", "STOPPED"})
#: How a run can end that a redrive may start again.
REDRIVABLE = frozenset({"FAILED", "TIMED_OUT", "STOPPED"})


def execution_name(run_id: str, attempt: int) -> str:
    """The durable execution of a run's ``attempt``: the run id for the first, then
    ``<run_id>-r<attempt>`` (Lambda returns an existing execution for a name it has seen)."""
    return run_id if attempt == 0 else f"{run_id}-r{attempt}"


#: Lambda's answer to a name already used with a different payload: the run exists.
_ALREADY_STARTED = "DurableExecutionAlreadyStartedException"


def _error_code(error: Exception) -> str | None:
    return getattr(error, "response", {}).get("Error", {}).get("Code")


class RunStartFailed(RuntimeError):
    """The orchestrator refused a run. The run is recorded ``FAILED`` with the error."""


def is_qualified(arn: str) -> bool:
    """Whether ``arn`` names a function version or alias: the only way a durable function can be
    invoked (``arn:aws:lambda:<region>:<account>:function:<name>:<qualifier>``)."""
    parts = arn.split(":")
    return (
        len(parts) == 8
        and parts[0] == "arn"
        and parts[2] == "lambda"
        and parts[5] == "function"
        and all(parts[6:8])
    )


class Runs:
    def __init__(self, store: Store, lambda_client: Any, orchestrator: str) -> None:
        """``orchestrator`` is the orchestrator's alias ARN: a durable function can't be invoked
        unqualified, so an unqualified one is refused here, at startup, not on the first run."""
        if not is_qualified(orchestrator):
            raise ValueError(
                f"the orchestrator must be a version or alias ARN, not {orchestrator!r}"
            )
        self._store = store
        self._lambda = lambda_client
        self._orchestrator = orchestrator
        # Executions are listed by the function; the alias qualifies only the invoke.
        self._function = orchestrator.rsplit(":", 1)[0]

    def start(
        self,
        *,
        pipeline: Any,
        subject: Any,
        notes: Any,
        trigger: str,
        dedup_key: str,
        now: str,
        port_target: Any = None,
        origin: Any = None,
    ) -> tuple[str, bool]:
        """Start the run for ``dedup_key`` once; returns its id and whether this call created it.

        Raises :class:`~strandly.ops.pipelines.model.InvalidRequest` for an invalid request.
        """
        start = model.start_run(
            pipeline=pipeline,
            subject=subject,
            notes=notes,
            trigger=trigger,
            dedup_key=dedup_key,
            port_target=port_target,
            origin=origin,
        )
        run_id = start["run_id"]
        payload = model.canonical_json(start)
        created = self._store.create_run(
            {
                "run_id": run_id,
                "created_at": now,
                "pipeline": start["pipeline"],
                "subject": start["subject"],
                "notes": start["notes"],
                "trigger": trigger,
                "dedup_key": dedup_key,
                # Where notifications go: read by the notifier from here, never from a payload.
                "origin": start["origin"],
                "start": payload,
                "invoked": False,
            }
        )
        if not created:
            run = self._store.get_run(run_id) or {}
            if run.get("invoked"):
                return run_id, False
            # An earlier start wrote the run but did not reach Lambda: send the stored request.
            payload = run.get("start") or payload
        try:
            self._invoke(run_id, payload)
        except Exception as e:
            # Never leave a run pending forever: record why it didn't start.
            error = f"{type(e).__name__}: {e}"[:1000]
            self._store.update_run(run_id, status="FAILED", error=error)
            logger.exception("pipelines: run %s could not be started", run_id)
            raise RunStartFailed(f"run {run_id} could not be started: {error}") from e
        # A retry that reaches Lambda clears an earlier failed start.
        self._store.update_run(run_id, invoked=True, status="INVOKED", error=None)
        logger.info("pipelines: run %s (%s) started by %s", run_id, start["pipeline"], trigger)
        return run_id, created

    def redrive(self, run_id: str, now: str) -> int:
        """Start a run that ended in failure again, as a new attempt; returns the attempt.

        Lambda answers a durable name it has seen, with the same payload, with that existing
        execution, so attempt ``n`` runs as execution ``<run_id>-r<n>`` with the stored request:
        the same run id, payload and dedup key, so nothing is duplicated. Earlier attempts stay
        in Lambda and on the run item, and the orchestrator appends to the run's log. Only a run
        that never put a packet in front of the owner is redriven. An epic's digest doesn't count:
        units start, and the digest is posted, while the epic is still planning, and the new
        attempt replays the same digest versions, which the store keeps only when newer. Raises :class:`~strandly.ops.pipelines.model.InvalidRequest`
        for a run that isn't over or didn't fail, and when another redrive got there first.
        """
        run = self._store.get_run(run_id)
        if run is None:
            raise model.InvalidRequest("no such run")
        status = self.status(run)
        if status not in REDRIVABLE:
            raise model.InvalidRequest(f"only a failed run can be redriven; this one is {status}")
        if self._store.packets(run_id):
            # A new attempt would number its packets from the start again, over what the owner
            # was shown; such a run is the owner's to decide on, not to redrive.
            raise model.InvalidRequest("this run reached the owner; it can't be redriven")
        attempt = int(run.get("attempt") or 0)
        previous = {"attempt": attempt, "status": status, "error": run.get("error"), "until": now}
        if not self._store.advance_attempt(run_id, attempt, previous):
            raise model.InvalidRequest("this run is already being redriven")
        try:
            self._invoke(execution_name(run_id, attempt + 1), run["start"])
        except Exception as e:
            error = f"{type(e).__name__}: {e}"[:1000]
            self._store.update_run(run_id, status="FAILED", error=error)
            raise RunStartFailed(f"run {run_id} could not be redriven: {error}") from e
        self._store.update_run(run_id, invoked=True, status="INVOKED", error=None)
        logger.info("pipelines: run %s redriven as attempt %d", run_id, attempt + 1)
        return attempt + 1

    def retry(self, run_id: str, now: str) -> dict[str, Any]:
        """Try a run that ended without a result again; what happened, for the caller.

        - A run still pending or running: ``{"action": "none", "status": …}``, nothing started.
        - A run that failed before reaching the owner: redriven as its next attempt, same run id
          (``{"action": "redrive", "run_id", "attempt"}``).
        - A run that ended after reaching the owner (expired, discarded, or failed later): a new run
          with the same request and origin (``{"action": "new_run", "run_id", "retry_of"}``).

        Raises :class:`~strandly.ops.pipelines.model.InvalidRequest` for an unknown run, a unit of
        an epic (retry the epic), and a run that finished with a result.
        """
        run = self._store.get_run(run_id)
        if run is None:
            raise model.InvalidRequest("no such run")
        if run.get("parent"):
            raise model.InvalidRequest("this run is a unit of an epic; retry the epic instead")
        status = self.status(run)
        if status not in TERMINAL:
            return {"action": "none", "run_id": run_id, "status": status}
        reached_owner = bool(self._store.packets(run_id))
        if status in REDRIVABLE and not reached_owner:
            attempt = self.redrive(run_id, now)
            return {"action": "redrive", "run_id": run_id, "attempt": attempt}
        end = self._end(run_id)
        if status == "SUCCEEDED" and end not in ("expired", "discarded"):
            raise model.InvalidRequest(f"this run finished ({end or 'succeeded'}); nothing to retry")
        start = json.loads(run["start"])
        retries = int(run.get("retries") or 0)
        dedup_key = f"{run['dedup_key']}#retry{retries + 1}"
        new_id = model.run_id_for(dedup_key)
        if not self._store.claim_retry(run_id, retries, new_id):
            raise model.InvalidRequest("this run is already being retried")
        new_run, _ = self.start(
            pipeline=start["pipeline"],
            subject=start["subject"],
            notes=start.get("notes"),
            trigger=run.get("trigger") or start.get("trigger") or "retry",
            dedup_key=dedup_key,
            now=now,
            port_target=start.get("port_target"),
            origin=start.get("origin"),
        )
        self._store.update_run(new_run, retry_of=run_id)
        logger.info("pipelines: run %s retried as new run %s", run_id, new_run)
        return {"action": "new_run", "run_id": new_run, "retry_of": run_id}

    def _end(self, run_id: str) -> str | None:
        """How the run's last attempt ended, from its last ``ended`` event, if any."""
        ends = [e for e in self._store.run_events(run_id) if e.get("kind") == "ended"]
        if not ends:
            return None
        detail = ends[-1].get("detail")
        if isinstance(detail, str):
            try:
                detail = json.loads(detail)
            except json.JSONDecodeError:
                return None
        return detail.get("end") if isinstance(detail, dict) else None

    def status(self, run: dict[str, Any]) -> str:
        """The run's durable execution status; ``PENDING`` until Lambda has the execution."""
        if run.get("status") in TERMINAL:
            return str(run["status"])
        if not run.get("invoked"):
            return "PENDING"
        response = self._lambda.list_durable_executions_by_function(
            FunctionName=self._function,
            DurableExecutionName=execution_name(run["run_id"], int(run.get("attempt") or 0)),
            MaxItems=1,
        )
        executions = response.get("DurableExecutions") or []
        if not executions:
            return "PENDING"
        status = str(executions[0].get("Status") or "PENDING")
        if status in TERMINAL:
            self._store.update_run(run["run_id"], status=status)
        return status

    def _invoke(self, run_id: str, payload: str) -> None:
        try:
            self._lambda.invoke(
                FunctionName=self._orchestrator,
                InvocationType="Event",
                DurableExecutionName=run_id,
                Payload=payload.encode(),
            )
        except Exception as e:
            if _error_code(e) != _ALREADY_STARTED:
                raise
            logger.info("pipelines: run %s already has an execution", run_id)
