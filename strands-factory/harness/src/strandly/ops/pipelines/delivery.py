"""Delivery: hand each new packet to the Slack head, which posts it with its own bot.

The orchestrator writes a packet item (with its callback id) to the control table; the table's
stream delivers new packet items here, filtered to inserts of ``packet#`` items. For each, this
asynchronously invokes the Slack head's relay with only the packet's address,
``{"__strands_factory_packet": {"run_id", "seq"}}``. The relay fetches the packet, and the decision
token its buttons carry, from the Pipelines API as itself, so the invoke payload is never trusted
for content. No Slack credential exists on this side.
"""

from __future__ import annotations

import json
import logging
import os
from typing import Any

logger = logging.getLogger(__name__)

PACKET_JOB = "__strands_factory_packet"


def packet_address(record: dict[str, Any]) -> tuple[str, int] | None:
    """``(run_id, seq)`` of a stream record that inserted a packet, else ``None``."""
    if record.get("eventName") != "INSERT":
        return None
    image = (record.get("dynamodb") or {}).get("NewImage") or {}
    sk = (image.get("sk") or {}).get("S") or ""
    run_id = (image.get("run_id") or {}).get("S")
    seq = (image.get("seq") or {}).get("N")
    if not sk.startswith("packet#") or not run_id or seq is None:
        return None
    return run_id, int(seq)


def deliver(records: list[dict[str, Any]], lambda_client: Any, relay: str) -> dict[str, Any]:
    """Invoke the relay for every packet insert; failed records are reported for a retry."""
    failures = []
    for record in records:
        address = packet_address(record)
        if address is None:
            continue
        run_id, seq = address
        try:
            lambda_client.invoke(
                FunctionName=relay,
                InvocationType="Event",
                Payload=json.dumps({PACKET_JOB: {"run_id": run_id, "seq": seq}}).encode(),
            )
        except Exception:  # noqa: BLE001 — reported as a batch item failure, so the stream retries it
            logger.exception("pipelines: delivering packet %s/%s failed", run_id, seq)
            failures.append(
                {"itemIdentifier": (record.get("dynamodb") or {}).get("SequenceNumber")}
            )
        else:
            logger.info("pipelines: packet %s/%s handed to the Slack head", run_id, seq)
    return {"batchItemFailures": failures}


def lambda_handler(event: dict[str, Any], context: Any = None) -> dict[str, Any]:
    import boto3

    relay = os.environ["PIPELINES_RELAY_FUNCTION"]
    # The relay runs in the Slack head's region, which its ARN names.
    region = relay.split(":")[3] if relay.startswith("arn:") else None
    return deliver(event.get("Records") or [], boto3.client("lambda", region_name=region), relay)
