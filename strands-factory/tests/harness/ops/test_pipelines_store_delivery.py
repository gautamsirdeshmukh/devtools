"""The control table's conditional writes, as sent to DynamoDB, and packet delivery."""

from __future__ import annotations

import json
from typing import Any

import boto3
import pytest
from botocore.stub import ANY, Stubber

from fake_pipelines import FakeLambda, client_error
from strandly.ops.pipelines.delivery import DIGEST_JOB, PACKET_JOB, deliver
from strandly.ops.pipelines.model import InvalidRequest
from strandly.ops.pipelines.store import Store, decode_cursor, encode_cursor

RUN = "r-" + "a" * 32
KEY = {"pk": {"S": f"run#{RUN}"}, "sk": {"S": "packet#0000000003"}}


@pytest.fixture
def ddb() -> Any:
    return boto3.client(
        "dynamodb", region_name="us-east-1", aws_access_key_id="x", aws_secret_access_key="x"
    )


def _conditional_failure(stub: Stubber, method: str) -> None:
    stub.add_client_error(method, service_error_code="ConditionalCheckFailedException")


def test_a_run_is_created_only_once(ddb: Any) -> None:
    store = Store(ddb, "control")
    with Stubber(ddb) as stub:
        stub.add_response(
            "put_item",
            {},
            {
                "TableName": "control",
                "Item": {
                    "pk": {"S": f"run#{RUN}"},
                    "sk": {"S": "run"},
                    "kind": {"S": "run"},
                    "run_id": {"S": RUN},
                    "created_at": {"S": "t"},
                },
                "ConditionExpression": "attribute_not_exists(pk)",
            },
        )
        _conditional_failure(stub, "put_item")
        assert store.create_run({"run_id": RUN, "created_at": "t"}) is True
        assert store.create_run({"run_id": RUN, "created_at": "t"}) is False


def test_a_decision_is_recorded_only_while_the_packet_awaits_one(ddb: Any) -> None:
    store = Store(ddb, "control")
    with Stubber(ddb) as stub:
        stub.add_response(
            "update_item",
            {},
            {
                "TableName": "control",
                "Key": KEY,
                "UpdateExpression": "SET #state = :decided, decision = :decision, decided_at = :at, decision_sent = :false",
                "ConditionExpression": "#state = :awaiting",
                "ExpressionAttributeNames": {"#state": "state"},
                "ExpressionAttributeValues": {
                    ":decided": {"S": "decided"},
                    ":awaiting": {"S": "awaiting"},
                    ":decision": {"S": "{}"},
                    ":at": {"S": "t"},
                    ":false": {"BOOL": False},
                },
            },
        )
        _conditional_failure(stub, "update_item")
        assert store.record_decision(RUN, 3, "{}", "t") is True
        assert store.record_decision(RUN, 3, "{}", "t") is False


def test_a_delivery_is_recorded_once_and_only_for_an_existing_packet(ddb: Any) -> None:
    store = Store(ddb, "control")
    with Stubber(ddb) as stub:
        stub.add_response(
            "update_item",
            {},
            {
                "TableName": "control",
                "Key": KEY,
                "UpdateExpression": "SET delivery = :delivery",
                "ConditionExpression": "attribute_exists(pk) AND attribute_not_exists(delivery)",
                "ExpressionAttributeValues": {
                    ":delivery": {"M": {"channel": {"S": "D1"}, "ts": {"S": "1.2"}}}
                },
            },
        )
        _conditional_failure(stub, "update_item")
        assert store.record_delivery(RUN, 3, "D1", "1.2") is True
        assert store.record_delivery(RUN, 3, "D1", "1.2") is False


def test_other_errors_are_not_mistaken_for_a_lost_race(ddb: Any) -> None:
    store = Store(ddb, "control")
    with Stubber(ddb) as stub:
        stub.add_client_error(
            "update_item", service_error_code="ProvisionedThroughputExceededException"
        )
        with pytest.raises(Exception, match="ProvisionedThroughputExceeded"):
            store.record_decision(RUN, 3, "{}", "t")


def test_runs_list_newest_first_with_an_opaque_cursor(ddb: Any) -> None:
    store = Store(ddb, "control")
    last = {
        "pk": {"S": f"run#{RUN}"},
        "sk": {"S": "run"},
        "kind": {"S": "run"},
        "created_at": {"S": "t"},
    }
    with Stubber(ddb) as stub:
        stub.add_response(
            "query",
            {
                "Items": [{"run_id": {"S": RUN}, "subject": {"M": {"number": {"N": "7"}}}}],
                "LastEvaluatedKey": last,
            },
            {
                "TableName": "control",
                "IndexName": "by_kind",
                "KeyConditionExpression": "#kind = :kind",
                "ExpressionAttributeNames": {"#kind": "kind"},
                "ExpressionAttributeValues": {":kind": {"S": "run"}},
                "ScanIndexForward": False,
                "Limit": 5,
            },
        )
        items, cursor = store.list_runs(5, None)
    assert items == [{"run_id": RUN, "subject": {"number": 7}}]
    assert cursor is not None and decode_cursor(cursor) == last
    assert encode_cursor(None) is None
    for bad in ("!!", "e30=", encode_cursor({"pk": {"S": "x"}})):
        with pytest.raises(InvalidRequest):
            decode_cursor(bad or "")


def test_the_poller_start_time_is_set_on_the_first_poll_only(ddb: Any) -> None:
    store = Store(ddb, "control")
    with Stubber(ddb) as stub:
        stub.add_response(
            "update_item",
            {"Attributes": {"started_at": {"S": "first"}}},
            {
                "TableName": "control",
                "Key": {"pk": {"S": "poller"}, "sk": {"S": "state"}},
                "UpdateExpression": "SET started_at = if_not_exists(started_at, :now)",
                "ExpressionAttributeValues": {":now": {"S": "now"}},
                "ReturnValues": "ALL_NEW",
            },
        )
        assert store.poller_started_at("now") == "first"


def test_run_events_come_back_oldest_first_with_their_detail(ddb: Any) -> None:
    store = Store(ddb, "control", "runs")
    with Stubber(ddb) as stub:
        stub.add_response(
            "query",
            {
                "Items": [
                    {
                        "seq": {"N": "1"},
                        "kind": {"S": "completed"},
                        "detail": {"S": '{"ok": true}'},
                    },
                    {
                        "seq": {"N": "0"},
                        "kind": {"S": "dispatched"},
                        "job": {"S": "plan/planner"},
                        "detail": {"S": "{}"},
                    },
                ]
            },
            {
                "TableName": "runs",
                "KeyConditionExpression": "run_id = :run",
                "ExpressionAttributeValues": {":run": {"S": RUN}},
                "ScanIndexForward": False,
                "Limit": ANY,
            },
        )
        assert store.run_events(RUN) == [
            {"seq": 0, "at": None, "kind": "dispatched", "job": "plan/planner", "detail": {}},
            {"seq": 1, "at": None, "kind": "completed", "job": None, "detail": {"ok": True}},
        ]


# ---- delivery --------------------------------------------------------------------------------


def _record(event: str, sk: str, seq: str = "3", number: str = "100") -> dict[str, Any]:
    return {
        "eventName": event,
        "dynamodb": {
            "SequenceNumber": number,
            "NewImage": {
                "sk": {"S": sk},
                "run_id": {"S": RUN},
                "seq": {"N": seq},
                "packet": {"S": "{...}"},
                "callback_id": {"S": "cb-secret"},
            },
        },
    }


def test_delivery_hands_only_new_packets_to_the_slack_head_by_address_alone() -> None:
    fake = FakeLambda()
    result = deliver(
        [
            _record("INSERT", "packet#0000000003"),
            _record("MODIFY", "packet#0000000003"),
            _record("INSERT", "run"),
        ],
        fake,
        "relay-arn",
    )
    assert result == {"batchItemFailures": []}
    (invoke,) = fake.invokes
    assert invoke["FunctionName"] == "relay-arn" and invoke["InvocationType"] == "Event"
    assert json.loads(invoke["Payload"]) == {PACKET_JOB: {"run_id": RUN, "seq": 3}}
    assert b"cb-secret" not in invoke["Payload"]


def test_a_packet_a_redrive_replaced_is_handed_over_again_while_it_awaits_the_owner() -> None:
    def revised(state: str) -> dict[str, Any]:
        record = _record("MODIFY", "packet#0000000003")
        image = record["dynamodb"]["NewImage"]
        image.update({"revision": {"N": "1"}, "state": {"S": state}})
        return record

    fake = FakeLambda()
    deliver([revised("awaiting"), revised("decided")], fake, "relay-arn")
    (invoke,) = fake.invokes
    assert json.loads(invoke["Payload"]) == {PACKET_JOB: {"run_id": RUN, "seq": 3}}


def _digest_record(event: str, version: str) -> dict[str, Any]:
    return {
        "eventName": event,
        "dynamodb": {
            "SequenceNumber": "200",
            "NewImage": {
                "sk": {"S": "digest"},
                "run_id": {"S": RUN},
                "version": {"N": version},
                "digest": {"S": "{...}"},
            },
        },
    }


def test_every_digest_write_is_handed_over_by_address_and_version() -> None:
    fake = FakeLambda()
    result = deliver(
        [
            _digest_record("INSERT", "1"),
            _digest_record("MODIFY", "2"),
            _digest_record("REMOVE", "3"),
        ],
        fake,
        "relay-arn",
    )
    assert result == {"batchItemFailures": []}
    assert [json.loads(i["Payload"]) for i in fake.invokes] == [
        {DIGEST_JOB: {"run_id": RUN, "version": 1}},
        {DIGEST_JOB: {"run_id": RUN, "version": 2}},
    ]


def test_a_unit_run_id_is_a_valid_run_id() -> None:
    from strandly.ops.pipelines.model import RUN_ID_RE

    assert RUN_ID_RE.match("u-" + "b" * 32)
    assert RUN_ID_RE.match(RUN)
    assert not RUN_ID_RE.match("x-" + "b" * 32)


def test_a_digest_delivery_is_recorded_once(ddb: Any) -> None:
    store = Store(ddb, "control")
    key = {"pk": {"S": f"run#{RUN}"}, "sk": {"S": "digest"}}
    with Stubber(ddb) as stub:
        stub.add_response(
            "update_item",
            {},
            {
                "TableName": "control",
                "Key": key,
                "UpdateExpression": "SET delivery = :delivery",
                "ConditionExpression": "attribute_exists(pk) AND attribute_not_exists(delivery)",
                "ExpressionAttributeValues": {
                    ":delivery": {"M": {"channel": {"S": "D1"}, "ts": {"S": "1.2"}}}
                },
            },
        )
        _conditional_failure(stub, "update_item")
        assert store.record_digest_delivery(RUN, "D1", "1.2") is True
        assert store.record_digest_delivery(RUN, "D1", "1.3") is False


def test_a_failed_hand_over_is_reported_for_retry() -> None:
    fake = FakeLambda()
    fake.invoke_error = client_error("TooManyRequestsException", "Invoke")
    assert deliver([_record("INSERT", "packet#0000000003", number="7")], fake, "relay-arn") == {
        "batchItemFailures": [{"itemIdentifier": "7"}]
    }


def test_the_worker_state_round_trips(ddb: Any) -> None:
    store = Store(ddb, "control")
    key = {"pk": {"S": "worker#desktop"}, "sk": {"S": "state"}}
    with Stubber(ddb) as stub:
        stub.add_response(
            "get_item", {}, {"TableName": "control", "Key": key, "ConsistentRead": True}
        )
        stub.add_response(
            "put_item",
            {},
            {
                "TableName": "control",
                "Item": {
                    **key,
                    "status": {"S": "offline"},
                    "stale_checks": {"N": "2"},
                    "offline_notified": {"BOOL": True},
                },
            },
        )
        stub.add_response(
            "get_item",
            {"Item": {**key, "status": {"S": "offline"}, "stale_checks": {"N": "2"}}},
            {"TableName": "control", "Key": key, "ConsistentRead": True},
        )
        assert store.worker_state("desktop") is None
        store.put_worker_state(
            "desktop", {"status": "offline", "stale_checks": 2, "offline_notified": True}
        )
        assert store.worker_state("desktop") == {"status": "offline", "stale_checks": 2}
