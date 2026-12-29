"""Starting runs and reading their status.

A run starts as an asynchronous durable invocation of the orchestrator whose execution name is the
run id, itself derived from the trigger's dedup key. The run item is written first and its stored
``StartRun`` is what every invocation sends, so a repeated trigger reaches Lambda with the same
name and payload, which Lambda answers with the existing execution instead of a second run.
"""

from __future__ import annotations

import logging
from typing import Any

from strandly.ops.pipelines import model
from strandly.ops.pipelines.store import Store

logger = logging.getLogger(__name__)

TERMINAL = frozenset({"SUCCEEDED", "FAILED", "TIMED_OUT", "STOPPED"})
#: Lambda's answer to a name already used with a different payload: the run exists.
_ALREADY_STARTED = "DurableExecutionAlreadyStartedException"


def _error_code(error: Exception) -> str | None:
    return getattr(error, "response", {}).get("Error", {}).get("Code")


class Runs:
    def __init__(self, store: Store, lambda_client: Any, orchestrator: str) -> None:
        self._store = store
        self._lambda = lambda_client
        self._orchestrator = orchestrator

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
        self._invoke(run_id, payload)
        self._store.update_run(run_id, invoked=True)
        logger.info("pipelines: run %s (%s) started by %s", run_id, start["pipeline"], trigger)
        return run_id, created

    def status(self, run: dict[str, Any]) -> str:
        """The run's durable execution status; ``PENDING`` until Lambda has the execution."""
        if run.get("status") in TERMINAL:
            return str(run["status"])
        if not run.get("invoked"):
            return "PENDING"
        response = self._lambda.list_durable_executions_by_function(
            FunctionName=self._orchestrator, DurableExecutionName=run["run_id"], MaxItems=1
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
