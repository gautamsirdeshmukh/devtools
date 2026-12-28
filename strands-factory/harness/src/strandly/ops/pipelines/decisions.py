"""The owner's decision on a packet: first decision wins, then the run resumes.

The decision is recorded on the packet item with a conditional write, so of any number of clicks,
submissions and retries exactly one decision is ever recorded. Only then is the packet's callback
completed with that decision. A recorded decision whose callback was not confirmed (a crash or
throttle in between) is sent again by the next decision request on the packet, which still answers
"already decided".
"""

from __future__ import annotations

import json
import logging
from collections.abc import Callable
from typing import Any

from strandly.ops.pipelines import model
from strandly.ops.pipelines.store import Store

logger = logging.getLogger(__name__)

#: Callback errors that mean the run no longer waits on this packet.
_NOT_WAITING = frozenset(
    {"ResourceNotFoundException", "CallbackTimeoutException", "InvalidParameterValueException"}
)


class NotFound(Exception):
    pass


def _error_code(error: Exception) -> str | None:
    return getattr(error, "response", {}).get("Error", {}).get("Code")


class Decisions:
    def __init__(self, store: Store, lambda_client: Any) -> None:
        self._store = store
        self._lambda = lambda_client

    def decide(
        self,
        run_id: str,
        seq: int,
        body: dict[str, Any],
        *,
        decided_by: str,
        prove: Callable[[str], None],
        now: str,
    ) -> tuple[int, dict[str, Any]]:
        """Record and deliver the decision in ``body``; ``prove(digest)`` raises if it isn't proven.

        Raises :class:`NotFound` for an unknown packet, ``InvalidRequest`` for a bad body, and
        whatever ``prove`` raises.
        """
        item = self._store.get_packet(run_id, seq)
        if item is None:
            raise NotFound(f"run {run_id} has no packet {seq}")
        prove(model.digest(item["packet"]))
        decision = model.owner_decision(body, json.loads(item["packet"]), decided_by)
        if item.get("state") != "awaiting" or not self._store.record_decision(
            run_id, seq, model.canonical_json(decision), now
        ):
            return self._already_decided(run_id, seq)
        if not self._send(item, run_id, seq, decision):
            return 410, {"accepted": False, "reason": "not_waiting"}
        logger.info(
            "pipelines: %s decided packet %s/%s: %s",
            decided_by,
            run_id,
            seq,
            decision["decision"]["kind"],
        )
        return 200, {"accepted": True, "decision": decision}

    def _already_decided(self, run_id: str, seq: int) -> tuple[int, dict[str, Any]]:
        item = self._store.get_packet(run_id, seq) or {}
        recorded = json.loads(item["decision"]) if item.get("decision") else None
        if (
            recorded is not None
            and item.get("decision_sent") is False
            and not item.get("decision_error")
        ):
            if not self._send(item, run_id, seq, recorded):
                return 410, {"accepted": False, "reason": "not_waiting"}
        return 409, {"accepted": False, "reason": "already_decided", "decision": recorded}

    def _send(self, item: dict[str, Any], run_id: str, seq: int, decision: dict[str, Any]) -> bool:
        """Complete the packet's callback; ``False`` when the run no longer waits on it."""
        try:
            self._lambda.send_durable_execution_callback_success(
                CallbackId=item["callback_id"], Result=model.canonical_json(decision).encode()
            )
        except Exception as e:
            code = _error_code(e)
            if code not in _NOT_WAITING:
                raise
            logger.warning("pipelines: packet %s/%s callback is gone (%s)", run_id, seq, code)
            self._store.mark_decision_sent(run_id, seq, error=code)
            return False
        self._store.mark_decision_sent(run_id, seq)
        return True
