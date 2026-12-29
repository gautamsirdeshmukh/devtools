"""Delivery: hand each new packet, and every epic digest update, to the Slack head, which posts
them with its own bot.

The orchestrator writes a packet item (with its callback id) to the control table; the table's
stream delivers new packet items here, filtered to inserts of ``packet#`` items, and to changes of
a packet a redriven run replaced before the owner decided it (it carries a ``revision``), which
the relay re-renders in place. For each, this
asynchronously invokes the Slack head's relay with only the packet's address,
``{"__strands_factory_packet": {"run_id", "seq"}}``. The relay fetches the packet, and the decision
token its buttons carry, from the Pipelines API as itself, so the invoke payload is never trusted
for content. No Slack credential exists on this side.

A run milestone (plan ready, needs you, finished) is a ``notice#`` item; each insert is handed over as
``{"__strands_factory_wake": {"run_id", "seq"}}``, and the Slack head wakes the agent in the run's
origin conversation.

An epic's digest item is written again on every update; each insert or modify is handed over as
``{"__strands_factory_digest": {"run_id", "version"}}``, and the relay posts or updates the epic's
one message. A unit's packets carry the epic's run as their ``thread``, so the relay posts them in
that message's thread.
"""

from __future__ import annotations

import json
import logging
import os
from typing import Any

logger = logging.getLogger(__name__)

PACKET_JOB = "__strands_factory_packet"
DIGEST_JOB = "__strands_factory_digest"
WAKE_JOB = "__strands_factory_wake"


def packet_address(record: dict[str, Any]) -> tuple[str, int] | None:
    """``(run_id, seq)`` of a stream record that inserted a packet, or changed one a redriven run
    replaced (it has a ``revision``) while it still awaits the owner, else ``None``."""
    image = (record.get("dynamodb") or {}).get("NewImage") or {}
    revised = (
        record.get("eventName") == "MODIFY"
        and "revision" in image
        and (image.get("state") or {}).get("S") == "awaiting"
    )
    if record.get("eventName") != "INSERT" and not revised:
        return None
    sk = (image.get("sk") or {}).get("S") or ""
    run_id = (image.get("run_id") or {}).get("S")
    seq = (image.get("seq") or {}).get("N")
    if not sk.startswith("packet#") or not run_id or seq is None:
        return None
    return run_id, int(seq)


def digest_address(record: dict[str, Any]) -> tuple[str, int] | None:
    """``(run_id, version)`` of a stream record that wrote an epic digest, else ``None``."""
    if record.get("eventName") not in ("INSERT", "MODIFY"):
        return None
    image = (record.get("dynamodb") or {}).get("NewImage") or {}
    run_id = (image.get("run_id") or {}).get("S")
    version = (image.get("version") or {}).get("N")
    if (image.get("sk") or {}).get("S") != "digest" or not run_id or version is None:
        return None
    return run_id, int(version)


def notice_address(record: dict[str, Any]) -> tuple[str, int] | None:
    """``(run_id, seq)`` of a stream record that inserted a run milestone notice, else ``None``."""
    if record.get("eventName") != "INSERT":
        return None
    image = (record.get("dynamodb") or {}).get("NewImage") or {}
    sk = (image.get("sk") or {}).get("S") or ""
    run_id = (image.get("run_id") or {}).get("S")
    seq = (image.get("seq") or {}).get("N")
    if not sk.startswith("notice#") or not run_id or seq is None:
        return None
    return run_id, int(seq)


def _job(record: dict[str, Any]) -> tuple[str, dict[str, Any]] | None:
    """What to hand the relay for ``record``: its description and payload, or ``None``."""
    packet = packet_address(record)
    if packet is not None:
        run_id, seq = packet
        return f"packet {run_id}/{seq}", {PACKET_JOB: {"run_id": run_id, "seq": seq}}
    notice = notice_address(record)
    if notice is not None:
        run_id, seq = notice
        return f"notice {run_id}/{seq}", {WAKE_JOB: {"run_id": run_id, "seq": seq}}
    digest = digest_address(record)
    if digest is not None:
        run_id, version = digest
        return f"digest {run_id}@{version}", {DIGEST_JOB: {"run_id": run_id, "version": version}}
    return None


def deliver(records: list[dict[str, Any]], lambda_client: Any, relay: str) -> dict[str, Any]:
    """Invoke the relay for every packet insert and digest write; failed records are reported for
    a retry."""
    failures = []
    for record in records:
        job = _job(record)
        if job is None:
            continue
        what, payload = job
        try:
            lambda_client.invoke(
                FunctionName=relay,
                InvocationType="Event",
                Payload=json.dumps(payload).encode(),
            )
        except Exception:  # noqa: BLE001 — reported as a batch item failure, so the stream retries it
            logger.exception("pipelines: delivering %s failed", what)
            failures.append(
                {"itemIdentifier": (record.get("dynamodb") or {}).get("SequenceNumber")}
            )
        else:
            logger.info("pipelines: %s handed to the Slack head", what)
    return {"batchItemFailures": failures}


def lambda_handler(event: dict[str, Any], context: Any = None) -> dict[str, Any]:
    import boto3

    relay = os.environ["PIPELINES_RELAY_FUNCTION"]
    # The relay runs in the Slack head's region, which its ARN names.
    region = relay.split(":")[3] if relay.startswith("arn:") else None
    return deliver(event.get("Records") or [], boto3.client("lambda", region_name=region), relay)
