"""The pipelines control table, and the read side of the orchestrator's run table.

Control table: partition ``pk``, sort ``sk``; GSI ``by_kind`` (``kind``, ``created_at``) lists runs
and watches newest first.

=========================  ==========  =====================================================
pk                         sk          item
=========================  ==========  =====================================================
``run#<run_id>``           ``run``     a run: its ``StartRun`` (``start``), trigger, whether the
                                       orchestrator was invoked, and its terminal status once seen
``run#<run_id>``           ``packet#`` a packet, written by the orchestrator with its
                           ``<seq>``   ``callback_id``; later the owner's decision (first wins),
                                       the Slack delivery and what publishing did
``run#<run_id>``           ``notice#`` a milestone (plan ready, needs you, finished), written by the
                           ``<seq>``   orchestrator; the Slack head records where it woke the agent
                                       (``wake``) and that it did (``woken``)
``watch#<repo>#<number>``  ``watch``   a pull request a pipeline published to, watched for new CI
                                       failures and review comments
``poller``                 ``state``   when the GitHub poller first ran: older events never start runs
=========================  ==========  =====================================================

The run table (the orchestrator's run log) is ``run_id`` + ``seq`` with ``kind``, ``job`` and
``detail`` (JSON text).
"""

from __future__ import annotations

import base64
import binascii
import json
from decimal import Decimal
from typing import Any

from boto3.dynamodb.types import TypeDeserializer, TypeSerializer

from strandly.ops.pipelines.model import InvalidRequest, notice_sk, packet_sk, run_pk

KIND_INDEX = "by_kind"
_SERIALIZER = TypeSerializer()
_DESERIALIZER = TypeDeserializer()
_CURSOR_KEYS = frozenset({"pk", "sk", "kind", "created_at"})


def _plain(value: Any) -> Any:
    if isinstance(value, Decimal):
        return int(value)
    if isinstance(value, dict):
        return {k: _plain(v) for k, v in value.items()}
    if isinstance(value, list):
        return [_plain(v) for v in value]
    return value


def _item(raw: dict[str, Any] | None) -> dict[str, Any] | None:
    if not raw:
        return None
    return _plain({k: _DESERIALIZER.deserialize(v) for k, v in raw.items()})


def _attrs(values: dict[str, Any]) -> dict[str, Any]:
    return {k: _SERIALIZER.serialize(v) for k, v in values.items()}


def _conditional_failed(error: Exception) -> bool:
    code = getattr(error, "response", {}).get("Error", {}).get("Code")
    return code == "ConditionalCheckFailedException"


def encode_cursor(key: dict[str, Any] | None) -> str | None:
    if not key:
        return None
    plain = {k: _DESERIALIZER.deserialize(v) for k, v in key.items()}
    return base64.urlsafe_b64encode(json.dumps(plain, sort_keys=True).encode()).decode()


def decode_cursor(raw: str) -> dict[str, Any]:
    try:
        value = json.loads(base64.urlsafe_b64decode(raw.encode()))
    except (binascii.Error, ValueError, UnicodeError) as e:
        raise InvalidRequest("invalid cursor") from e
    if (
        not isinstance(value, dict)
        or set(value) != _CURSOR_KEYS
        or not all(isinstance(v, str) for v in value.values())
    ):
        raise InvalidRequest("invalid cursor")
    return _attrs(value)


class Store:
    """Typed access to the control table (and reads of the run table) over a boto3 client."""

    def __init__(self, client: Any, table: str, run_table: str | None = None) -> None:
        self._client = client
        self._table = table
        self._run_table = run_table

    # ---- runs ----------------------------------------------------------------------------

    def create_run(self, item: dict[str, Any]) -> bool:
        """Write a new run item; ``False`` when the run already exists."""
        try:
            self._client.put_item(
                TableName=self._table,
                Item=_attrs({"pk": run_pk(item["run_id"]), "sk": "run", "kind": "run", **item}),
                ConditionExpression="attribute_not_exists(pk)",
            )
        except Exception as e:
            if _conditional_failed(e):
                return False
            raise
        return True

    def get_run(self, run_id: str) -> dict[str, Any] | None:
        return _item(
            self._client.get_item(
                TableName=self._table,
                Key=_attrs({"pk": run_pk(run_id), "sk": "run"}),
                ConsistentRead=True,
            ).get("Item")
        )

    def update_run(self, run_id: str, **values: Any) -> None:
        self._update({"pk": run_pk(run_id), "sk": "run"}, values)

    def advance_attempt(self, run_id: str, attempt: int, previous: dict[str, Any]) -> bool:
        """Move the run from ``attempt`` to the next one, keeping ``previous`` in its
        ``attempts``; ``False`` when the run is no longer at ``attempt`` (another redrive won)."""
        current = "attribute_not_exists(attempt)" if attempt == 0 else "attempt = :at"
        values: dict[str, Any] = {":next": attempt + 1, ":prev": [previous], ":empty": []}
        if attempt:
            values[":at"] = attempt
        try:
            self._client.update_item(
                TableName=self._table,
                Key=_attrs({"pk": run_pk(run_id), "sk": "run"}),
                UpdateExpression=(
                    "SET attempt = :next, attempts = list_append(if_not_exists(attempts, :empty), :prev)"
                ),
                ConditionExpression=f"attribute_exists(pk) AND {current}",
                ExpressionAttributeValues=_attrs(values),
            )
        except Exception as e:
            if _conditional_failed(e):
                return False
            raise
        return True

    def claim_retry(self, run_id: str, retries: int, retry_id: str) -> bool:
        """Move the run from ``retries`` retries to the next, naming the new run; ``False`` when
        another retry got there first."""
        current = "attribute_not_exists(retries)" if retries == 0 else "retries = :n"
        values: dict[str, Any] = {":next": retries + 1, ":id": [retry_id], ":empty": []}
        if retries:
            values[":n"] = retries
        try:
            self._client.update_item(
                TableName=self._table,
                Key=_attrs({"pk": run_pk(run_id), "sk": "run"}),
                UpdateExpression=(
                    "SET retries = :next, retried_as = list_append(if_not_exists(retried_as, :empty), :id)"
                ),
                ConditionExpression=f"attribute_exists(pk) AND {current}",
                ExpressionAttributeValues=_attrs(values),
            )
        except Exception as e:
            if _conditional_failed(e):
                return False
            raise
        return True

    def list_runs(self, limit: int, cursor: str | None) -> tuple[list[dict[str, Any]], str | None]:
        args: dict[str, Any] = {
            "TableName": self._table,
            "IndexName": KIND_INDEX,
            "KeyConditionExpression": "#kind = :kind",
            "ExpressionAttributeNames": {"#kind": "kind"},
            "ExpressionAttributeValues": _attrs({":kind": "run"}),
            "ScanIndexForward": False,
            "Limit": limit,
        }
        if cursor:
            args["ExclusiveStartKey"] = decode_cursor(cursor)
        response = self._client.query(**args)
        items = [i for i in (_item(raw) for raw in response.get("Items", [])) if i]
        return items, encode_cursor(response.get("LastEvaluatedKey"))

    def run_events(self, run_id: str, limit: int = 500) -> list[dict[str, Any]]:
        """The run's latest ``limit`` events from the orchestrator's run log, oldest first."""
        if not self._run_table:
            return []
        response = self._client.query(
            TableName=self._run_table,
            KeyConditionExpression="run_id = :run",
            ExpressionAttributeValues=_attrs({":run": run_id}),
            ScanIndexForward=False,
            Limit=limit,
        )
        events = []
        for raw in reversed(response.get("Items", [])):
            item = _item(raw) or {}
            try:
                detail = json.loads(item.get("detail") or "null")
            except ValueError:
                detail = item.get("detail")
            events.append(
                {
                    "seq": item.get("seq"),
                    "at": item.get("at"),
                    "kind": item.get("kind"),
                    "job": item.get("job"),
                    "detail": detail,
                }
            )
        return events

    # ---- packets ---------------------------------------------------------------------------

    def packets(self, run_id: str) -> list[dict[str, Any]]:
        response = self._client.query(
            TableName=self._table,
            KeyConditionExpression="pk = :pk AND begins_with(sk, :packet)",
            ExpressionAttributeValues=_attrs({":pk": run_pk(run_id), ":packet": "packet#"}),
            ConsistentRead=True,
        )
        return [i for i in (_item(raw) for raw in response.get("Items", [])) if i]

    def get_packet(self, run_id: str, seq: int) -> dict[str, Any] | None:
        return _item(
            self._client.get_item(
                TableName=self._table,
                Key=_attrs({"pk": run_pk(run_id), "sk": packet_sk(seq)}),
                ConsistentRead=True,
            ).get("Item")
        )

    def record_decision(self, run_id: str, seq: int, decision: str, decided_at: str) -> bool:
        """Record the owner's decision if the packet still awaits one: the first decision wins."""
        try:
            self._client.update_item(
                TableName=self._table,
                Key=_attrs({"pk": run_pk(run_id), "sk": packet_sk(seq)}),
                UpdateExpression=(
                    "SET #state = :decided, decision = :decision, decided_at = :at, "
                    "decision_sent = :false"
                ),
                ConditionExpression="#state = :awaiting",
                ExpressionAttributeNames={"#state": "state"},
                ExpressionAttributeValues=_attrs(
                    {
                        ":decided": "decided",
                        ":awaiting": "awaiting",
                        ":decision": decision,
                        ":at": decided_at,
                        ":false": False,
                    }
                ),
            )
        except Exception as e:
            if _conditional_failed(e):
                return False
            raise
        return True

    def mark_decision_sent(self, run_id: str, seq: int, error: str | None = None) -> None:
        values: dict[str, Any] = {"decision_sent": error is None}
        if error is not None:
            values["decision_error"] = error
        self._update({"pk": run_pk(run_id), "sk": packet_sk(seq)}, values)

    def record_delivery(self, run_id: str, seq: int, channel: str, ts: str) -> bool:
        """Record where the packet was posted; ``False`` when a delivery is already recorded."""
        try:
            self._client.update_item(
                TableName=self._table,
                Key=_attrs({"pk": run_pk(run_id), "sk": packet_sk(seq)}),
                UpdateExpression="SET delivery = :delivery",
                ConditionExpression="attribute_exists(pk) AND attribute_not_exists(delivery)",
                ExpressionAttributeValues=_attrs({":delivery": {"channel": channel, "ts": ts}}),
            )
        except Exception as e:
            if _conditional_failed(e):
                return False
            raise
        return True

    # ---- notices --------------------------------------------------------------------------

    def get_notice(self, run_id: str, seq: int) -> dict[str, Any] | None:
        return _item(
            self._client.get_item(
                TableName=self._table,
                Key=_attrs({"pk": run_pk(run_id), "sk": notice_sk(seq)}),
                ConsistentRead=True,
            ).get("Item")
        )

    def put_notice(self, run_id: str, seq: int, notice: str, facts: dict[str, Any]) -> None:
        """Store a milestone notice from outside the orchestrator (a stall), once per seq."""
        try:
            self._client.put_item(
                TableName=self._table,
                Item=_attrs(
                    {
                        "pk": run_pk(run_id),
                        "sk": notice_sk(seq),
                        "run_id": run_id,
                        "seq": seq,
                        "notice": notice,
                        "facts": json.dumps(facts),
                    }
                ),
                ConditionExpression="attribute_not_exists(pk)",
            )
        except Exception as e:
            if not _conditional_failed(e):
                raise

    def claim_stall_alert(self, run_id: str, now: str, before: str) -> bool:
        """Record a stall alert for the run at ``now`` unless one was sent at ``before`` or later;
        ``False`` when one was."""
        try:
            self._client.update_item(
                TableName=self._table,
                Key=_attrs({"pk": run_pk(run_id), "sk": "run"}),
                UpdateExpression="SET stall_alerted_at = :now",
                ConditionExpression=(
                    "attribute_exists(pk) AND "
                    "(attribute_not_exists(stall_alerted_at) OR stall_alerted_at < :before)"
                ),
                ExpressionAttributeValues=_attrs({":now": now, ":before": before}),
            )
        except Exception as e:
            if _conditional_failed(e):
                return False
            raise
        return True

    def claim_wake(self, run_id: str, seq: int, wake: dict[str, Any]) -> bool:
        """Record where the agent is woken for this notice; ``False`` when another delivery already
        recorded one (that one is the notice's wake target, kept)."""
        try:
            self._client.update_item(
                TableName=self._table,
                Key=_attrs({"pk": run_pk(run_id), "sk": notice_sk(seq)}),
                UpdateExpression="SET wake = :wake",
                ConditionExpression="attribute_exists(pk) AND attribute_not_exists(wake)",
                ExpressionAttributeValues=_attrs({":wake": wake}),
            )
        except Exception as e:
            if _conditional_failed(e):
                return False
            raise
        return True

    def mark_woken(self, run_id: str, seq: int, at: str) -> None:
        self._update({"pk": run_pk(run_id), "sk": notice_sk(seq)}, {"woken": at})

    # ---- checks jobs ----------------------------------------------------------------------

    def put_checks_job(self, item: dict[str, Any]) -> None:
        """Record a job sent to the checks runtime; a resend of the same job keeps the first."""
        try:
            self._client.put_item(
                TableName=self._table,
                Item=_attrs(
                    {
                        "pk": run_pk(item["run_id"]),
                        "sk": f"checks#{item['job_id']}",
                        "kind": "checks_job",
                        **item,
                    }
                ),
                ConditionExpression="attribute_not_exists(pk)",
            )
        except Exception as e:
            if not _conditional_failed(e):
                raise

    def get_checks_job(self, run_id: str, job_id: str) -> dict[str, Any] | None:
        return _item(
            self._client.get_item(
                TableName=self._table,
                Key=_attrs({"pk": run_pk(run_id), "sk": f"checks#{job_id}"}),
                ConsistentRead=True,
            ).get("Item")
        )

    def finish_checks_job(self, run_id: str, job_id: str, state: str) -> bool:
        """Mark the job ``state`` (``succeeded``/``failed``) once; ``False`` if it already ended."""
        try:
            self._client.update_item(
                TableName=self._table,
                Key=_attrs({"pk": run_pk(run_id), "sk": f"checks#{job_id}"}),
                UpdateExpression="SET #s = :s",
                ConditionExpression="attribute_exists(pk) AND #s = :sent",
                ExpressionAttributeNames={"#s": "state"},
                ExpressionAttributeValues=_attrs({":s": state, ":sent": "sent"}),
            )
        except Exception as e:
            if _conditional_failed(e):
                return False
            raise
        return True

    # ---- epic digests ----------------------------------------------------------------------

    def get_digest(self, run_id: str) -> dict[str, Any] | None:
        """The epic's latest digest item (written by the orchestrator), with its delivery."""
        return _item(
            self._client.get_item(
                TableName=self._table,
                Key=_attrs({"pk": run_pk(run_id), "sk": "digest"}),
                ConsistentRead=True,
            ).get("Item")
        )

    def record_digest_delivery(self, run_id: str, channel: str, ts: str) -> bool:
        """Record where the digest was posted; ``False`` when a delivery is already recorded."""
        try:
            self._client.update_item(
                TableName=self._table,
                Key=_attrs({"pk": run_pk(run_id), "sk": "digest"}),
                UpdateExpression="SET delivery = :delivery",
                ConditionExpression="attribute_exists(pk) AND attribute_not_exists(delivery)",
                ExpressionAttributeValues=_attrs({":delivery": {"channel": channel, "ts": ts}}),
            )
        except Exception as e:
            if _conditional_failed(e):
                return False
            raise
        return True

    def record_published(self, run_id: str, seq: int, published: list[dict[str, Any]]) -> None:
        self._update({"pk": run_pk(run_id), "sk": packet_sk(seq)}, {"published": published})

    # ---- watches ---------------------------------------------------------------------------

    def watch(self, repo: str, number: int, *, run_id: str, pipeline: str, since: str) -> bool:
        """Start watching a pull request; ``False`` when it is already watched (kept as it is)."""
        try:
            self._client.put_item(
                TableName=self._table,
                Item=_attrs(
                    {
                        "pk": _watch_pk(repo, number),
                        "sk": "watch",
                        "kind": "watch",
                        "created_at": since,
                        "repo": repo,
                        "number": number,
                        "run_id": run_id,
                        "pipeline": pipeline,
                        "since": since,
                    }
                ),
                ConditionExpression="attribute_not_exists(pk)",
            )
        except Exception as e:
            if _conditional_failed(e):
                return False
            raise
        return True

    def get_watch(self, repo: str, number: int) -> dict[str, Any] | None:
        return _item(
            self._client.get_item(
                TableName=self._table,
                Key=_attrs({"pk": _watch_pk(repo, number), "sk": "watch"}),
                ConsistentRead=True,
            ).get("Item")
        )

    def watches(self) -> list[dict[str, Any]]:
        items: list[dict[str, Any]] = []
        args: dict[str, Any] = {
            "TableName": self._table,
            "IndexName": KIND_INDEX,
            "KeyConditionExpression": "#kind = :kind",
            "ExpressionAttributeNames": {"#kind": "kind"},
            "ExpressionAttributeValues": _attrs({":kind": "watch"}),
        }
        while True:
            response = self._client.query(**args)
            items.extend(i for i in (_item(raw) for raw in response.get("Items", [])) if i)
            if not response.get("LastEvaluatedKey"):
                return items
            args["ExclusiveStartKey"] = response["LastEvaluatedKey"]

    def update_watch(self, repo: str, number: int, **values: Any) -> None:
        self._update({"pk": _watch_pk(repo, number), "sk": "watch"}, values)

    def end_watch(self, repo: str, number: int) -> None:
        self._client.delete_item(
            TableName=self._table, Key=_attrs({"pk": _watch_pk(repo, number), "sk": "watch"})
        )

    # ---- poller ----------------------------------------------------------------------------

    def poller_started_at(self, now: str) -> str:
        """When the poller first ran, recording ``now`` on its first run."""
        response = self._client.update_item(
            TableName=self._table,
            Key=_attrs({"pk": "poller", "sk": "state"}),
            UpdateExpression="SET started_at = if_not_exists(started_at, :now)",
            ExpressionAttributeValues=_attrs({":now": now}),
            ReturnValues="ALL_NEW",
        )
        return str((_item(response.get("Attributes")) or {})["started_at"])

    # ---- desktop worker ----------------------------------------------------------------------

    def worker_state(self, worker: str) -> dict[str, Any] | None:
        """The worker check's remembered state for ``worker`` (see ``monitor.WorkerState``)."""
        item = _item(
            self._client.get_item(
                TableName=self._table,
                Key=_attrs({"pk": f"worker#{worker}", "sk": "state"}),
                ConsistentRead=True,
            ).get("Item")
        )
        if item is None:
            return None
        return {k: v for k, v in item.items() if k not in {"pk", "sk"}}

    def put_worker_state(self, worker: str, state: dict[str, Any]) -> None:
        self._client.put_item(
            TableName=self._table,
            Item=_attrs({"pk": f"worker#{worker}", "sk": "state", **state}),
        )

    # ---- internals -------------------------------------------------------------------------

    def _update(self, key: dict[str, Any], values: dict[str, Any]) -> None:
        names = {f"#a{i}": name for i, name in enumerate(values)}
        self._client.update_item(
            TableName=self._table,
            Key=_attrs(key),
            UpdateExpression="SET " + ", ".join(f"{n} = :v{n[2:]}" for n in names),
            ConditionExpression="attribute_exists(pk)",
            ExpressionAttributeNames=names,
            ExpressionAttributeValues=_attrs(
                {f":v{i}": value for i, value in enumerate(values.values())}
            ),
        )


def _watch_pk(repo: str, number: int) -> str:
    return f"watch#{repo}#{number}"
