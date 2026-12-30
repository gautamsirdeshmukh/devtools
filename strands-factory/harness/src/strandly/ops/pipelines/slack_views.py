"""The Slack head's kept screens: every packet's and digest's modals, rendered when they are
delivered and kept in the pipelines control table, so a click opens its modal from one item read.

Slack gives a click's ``trigger_id`` three seconds. Reading a packet through the Pipelines API can
take longer (the API is a Lambda of its own, sometimes cold), so the screens a click opens are
rendered ahead, at delivery (:func:`slack_blocks.packet_views`), and kept under their own partition
key, ``slack-view#<run_id>``, which is all the Slack head may read or write in that table. The sort
keys (``view#packet#<seq>``, ``view#digest``) match none of the delivery stream's filters.

A kept screen only picks what to show; every decision still goes through the API with the
button's token.
"""

from __future__ import annotations

import json
import logging
from typing import Any

logger = logging.getLogger(__name__)

PK_PREFIX = "slack-view#"


def packet_key(seq: int) -> str:
    return f"packet#{seq:010}"


DIGEST_KEY = "digest"


class ViewStore:
    """Keeps and reads rendered screens; a failed read is a miss, never an error."""

    def __init__(self, client: Any, table: str) -> None:
        self._client, self._table = client, table

    def _key(self, run_id: str, key: str) -> dict[str, Any]:
        return {"pk": {"S": f"{PK_PREFIX}{run_id}"}, "sk": {"S": f"view#{key}"}}

    def get(self, run_id: str, key: str) -> dict[str, Any] | None:
        try:
            item = self._client.get_item(TableName=self._table, Key=self._key(run_id, key)).get(
                "Item"
            )
        except Exception:  # noqa: BLE001 — a miss: the modal reads the packet instead
            logger.warning("pipelines: reading the kept view %s/%s failed", run_id, key, exc_info=True)
            return None
        if not item:
            return None
        try:
            doc = json.loads(item["doc"]["S"])
        except (KeyError, TypeError, json.JSONDecodeError):
            return None
        return doc if isinstance(doc, dict) else None

    def put(self, run_id: str, key: str, doc: dict[str, Any]) -> None:
        self._client.put_item(
            TableName=self._table,
            Item={
                **self._key(run_id, key),
                "doc": {"S": json.dumps(doc, separators=(",", ":"))},
            },
        )
