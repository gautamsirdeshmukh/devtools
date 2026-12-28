"""The pipelines' Slack head: rendering, owner-only interactions, delivery and decisions."""

from __future__ import annotations

import base64
import hashlib
import hmac
import json
import time
import urllib.parse
from typing import Any

import pytest

from strandly.ops.lambdas.slack_ingress import handler
from strandly.ops.pipelines import slack_head
from strandly.ops.pipelines.api_client import PipelinesClient, token_route
from strandly.ops.pipelines.slack_head import (
    APPROVE,
    DETAILS,
    DISCARD,
    ITEM_BLOCK,
    NOTES_BLOCK,
    SEND_BACK,
    SlackApi,
    SlackHead,
    Unauthorized,
    parse_interaction,
)

OWNER = "U0OWNER1"
RUN = "r-" + "a" * 32
EPIC = "r-" + "b" * 32
SECRET = "signing-secret"


def _token(run_id: str = RUN, seq: int = 3) -> str:
    claims = (
        base64.urlsafe_b64encode(json.dumps({"run_id": run_id, "seq": seq}).encode())
        .decode()
        .rstrip("=")
    )
    return f"v1.{claims}.mac"


def _packet(**overrides: Any) -> dict[str, Any]:
    packet = {
        "run_id": RUN,
        "pipeline": "implement",
        "subject": {
            "repo": "o/r",
            "number": 7,
            "title": "Fix <!channel> retries",
            "url": "https://github.com/o/r/issues/7",
        },
        "verdict": "ready",
        "headline": "Ready to merge: retries timeouts",
        "needs_you": [],
        "details": {"changes": ["retry on timeout"], "checks": ["tests 10/10"], "findings": []},
        "on_approve": [
            {
                "kind": "open_pull_request",
                "repo": "o/r",
                "head": "f:b",
                "base": "main",
                "title": "t",
                "body": "b",
            }
        ],
    }
    packet.update(overrides)
    return packet


class FakeApi:
    def __init__(
        self, record: dict[str, Any] | None = None, digest: dict[str, Any] | None = None
    ) -> None:
        self.record = record or {
            "run_id": RUN,
            "seq": 3,
            "packet": _packet(),
            "token": _token(),
            "state": "waiting",
        }
        self.digest = digest
        self.deliveries: list[tuple[Any, ...]] = []
        self.decisions: list[dict[str, Any]] = []

    def get_packet(self, run_id: str, seq: int, *, timeout: float = 10) -> dict[str, Any]:
        return self.record

    def get_digest(self, run_id: str) -> dict[str, Any]:
        assert self.digest is not None
        return self.digest

    def record_delivery(self, run_id: str, seq: int, channel: str, ts: str) -> None:
        self.deliveries.append(("packet", run_id, seq, channel, ts))

    def record_digest_delivery(self, run_id: str, channel: str, ts: str) -> None:
        self.deliveries.append(("digest", run_id, channel, ts))

    def decide(self, run_id: str, seq: int, body: dict[str, Any]) -> dict[str, Any]:
        self.decisions.append(body)
        return {
            "status": "accepted",
            "decision": {"decision": body["decision"], "decided_by": f"slack:{OWNER}"},
        }


class FakeSlack:
    def __init__(self) -> None:
        self.calls: list[tuple[str, dict[str, Any]]] = []

    def __call__(self, method: str, payload: dict[str, Any], token: str) -> dict[str, Any]:
        assert token == "xoxb-test"
        self.calls.append((method, payload))
        return {"ok": True, "channel": payload.get("channel", "D1"), "ts": "1700000000.000100"}


def _head(api: FakeApi, slack: FakeSlack) -> SlackHead:
    return SlackHead(owner=OWNER, slack=SlackApi("xoxb-test", slack), api=api)  # type: ignore[arg-type]


def _click(action_id: str, user: str = OWNER, value: str | None = None) -> dict[str, Any]:
    return {
        "type": "block_actions",
        "user": {"id": user},
        "trigger_id": "trigger-1",
        "container": {"channel_id": "D1", "message_ts": "1.2"},
        "actions": [{"action_id": action_id, "value": value or _token()}],
    }


def _submission(callback: str, values: dict[str, Any], user: str = OWNER) -> dict[str, Any]:
    return {
        "type": "view_submission",
        "user": {"id": user},
        "view": {
            "callback_id": callback,
            "private_metadata": json.dumps({"token": _token(), "channel": "D1", "ts": "1.2"}),
            "state": {"values": values},
        },
    }


# --- rendering ---------------------------------------------------------------------------------


def test_the_face_neutralizes_mentions_and_says_what_approve_publishes() -> None:
    card = slack_head.packet_message({"packet": _packet(), "portal_url": None}, _token())
    text = json.dumps(card)
    assert "<!channel>" not in text
    assert "Approve opens a PR on o/r." in text
    actions = next(b for b in card["blocks"] if b["type"] == "actions")["elements"]
    assert [a["action_id"] for a in actions] == [APPROVE, SEND_BACK, DISCARD, DETAILS]
    assert all(a["value"] == _token() for a in actions)


def test_an_oversized_token_is_refused_rather_than_truncated() -> None:
    with pytest.raises(ValueError, match="2000"):
        slack_head.packet_message({"packet": _packet()}, "v1." + "x" * 2100 + ".m")


def test_the_details_modal_never_exceeds_slacks_block_limit() -> None:
    needs = [
        {"kind": "dispute", "summary": f"item {i}", "detail": "d", "choices": ["a", "b"]}
        for i in range(80)
    ]
    modal = slack_head.details_modal(_packet(needs_you=needs), _token(), "D1", "1.2")
    assert len(modal["blocks"]) <= slack_head.MODAL_BLOCKS
    assert "more items are not shown here" in json.dumps(modal)


def test_a_digest_lists_units_with_their_state_and_dependencies() -> None:
    digest = {
        "run_id": EPIC,
        "subject": {"repo": "o/r", "number": 6037, "title": "Release", "url": "https://x"},
        "headline": "CLI v0.8.0",
        "summary": "Split into units",
        "units": [
            {"id": "u1", "title": "Scroll", "depends_on": [], "status": {"state": "running"}},
            {"id": "u2", "title": "Paste", "depends_on": ["u1"], "status": {"state": "waiting"}},
        ],
        "out_of_scope": ["Gemini voice: no API yet"],
    }
    text = json.dumps(slack_head.digest_message(digest))
    assert ":gear: running" in text and "after u1" in text and "Gemini voice" in text


# --- interactions ------------------------------------------------------------------------------


def test_only_the_owner_can_act() -> None:
    with pytest.raises(Unauthorized):
        parse_interaction(_click(APPROVE, user="U0SOMEONE"), OWNER)


def test_a_click_routes_to_the_tokens_run_and_packet() -> None:
    action = parse_interaction(_click(APPROVE), OWNER)
    assert action.kind == "decide" and action.decision == {"kind": "approve"}
    assert (action.target.run_id, action.target.seq) == token_route(_token())  # type: ignore[union-attr]


def test_send_back_needs_notes_and_other_decisions_refuse_them() -> None:
    assert parse_interaction(_submission(SEND_BACK, {}), OWNER).errors == {
        NOTES_BLOCK: "Add notes so the factory knows what to change."
    }
    with_notes = {
        slack_head.DECISION_BLOCK: {"decision": {"selected_option": {"value": "approve"}}},
        NOTES_BLOCK: {"notes": {"value": "please"}},
    }
    assert NOTES_BLOCK in parse_interaction(_submission(DETAILS, with_notes), OWNER).errors


def test_a_details_submission_carries_item_choices_in_order() -> None:
    values = {
        slack_head.DECISION_BLOCK: {"decision": {"selected_option": {"value": "send_back"}}},
        NOTES_BLOCK: {"notes": {"value": " fix the retry "}},
        f"{ITEM_BLOCK}2": {"choice": {"selected_option": {"value": "1"}}},
        f"{ITEM_BLOCK}0": {"choice": {"selected_option": {"value": "0"}}},
    }
    action = parse_interaction(_submission(DETAILS, values), OWNER)
    assert action.decision == {"kind": "send_back", "notes": "fix the retry"}
    assert action.items == [{"item": 0, "choice": 0}, {"item": 2, "choice": 1}]


def test_a_click_queues_the_decision_and_answers_at_once() -> None:
    queued: list[bool] = []
    status, body = _head(FakeApi(), FakeSlack()).interact(
        _click(APPROVE), lambda: queued.append(True)
    )
    assert (status, body, queued) == (200, {}, [True])


def test_details_opens_a_modal_from_the_api_packet() -> None:
    slack = FakeSlack()
    _head(FakeApi(), slack).interact(_click(DETAILS), lambda: None)
    method, payload = slack.calls[0]
    assert method == "views.open" and payload["view"]["callback_id"] == DETAILS


def test_a_queued_decision_is_recorded_and_the_buttons_go() -> None:
    api, slack = FakeApi(), FakeSlack()
    assert _head(api, slack).decide(_click(DISCARD)) == "decided"
    assert (
        api.decisions[0]["decision"] == {"kind": "discard"}
        and api.decisions[0]["slack_user"] == OWNER
    )
    method, payload = slack.calls[-1]
    assert method == "chat.update" and "actions" not in json.dumps(payload)


# --- delivery ----------------------------------------------------------------------------------


def test_a_packet_is_posted_to_the_owner_once() -> None:
    api, slack = FakeApi(), FakeSlack()
    assert _head(api, slack).deliver_packet({"run_id": RUN, "seq": 3}) == "delivered"
    assert slack.calls[0][1]["channel"] == OWNER and api.deliveries == [
        ("packet", RUN, 3, OWNER, "1700000000.000100")
    ]
    api.record["delivery"] = {"channel": "D1", "ts": "1"}
    assert _head(api, slack).deliver_packet({"run_id": RUN, "seq": 3}) == "already_delivered"


def test_a_unit_packet_waits_for_its_epics_digest_then_threads_under_it() -> None:
    record = {
        "run_id": RUN,
        "seq": 3,
        "packet": _packet(thread=EPIC),
        "token": _token(),
        "state": "waiting",
    }
    api = FakeApi(record, digest={"run_id": EPIC, "delivery": None})
    with pytest.raises(RuntimeError, match="isn't posted yet"):
        _head(api, FakeSlack()).deliver_packet({"run_id": RUN, "seq": 3})
    api.digest = {"run_id": EPIC, "delivery": {"channel": "D9", "ts": "5.5"}}
    slack = FakeSlack()
    _head(api, slack).deliver_packet({"run_id": RUN, "seq": 3})
    assert slack.calls[0][1]["thread_ts"] == "5.5"


def test_a_notice_text_is_written_by_the_head_not_the_job() -> None:
    slack = FakeSlack()
    job = {
        "kind": "worker_offline",
        "worker": "desktop",
        "reason": "heartbeat",
        "since": "2026-01-01T00:00:00Z",
    }
    _head(FakeApi(), slack).deliver_notice(job)
    assert "credentials have likely expired" in slack.calls[0][1]["text"]
    with pytest.raises(ValueError):
        _head(FakeApi(), slack).deliver_notice({**job, "worker": "<@U1>"})


# --- the Slack ingress Lambda as the head --------------------------------------------------------


def _signed(body: str) -> dict[str, str]:
    ts = str(int(time.time()))
    sig = "v0=" + hmac.new(SECRET.encode(), f"v0:{ts}:{body}".encode(), hashlib.sha256).hexdigest()
    return {"x-slack-request-timestamp": ts, "x-slack-signature": sig}


@pytest.fixture
def ingress(monkeypatch: pytest.MonkeyPatch) -> dict[str, Any]:
    state: dict[str, Any] = {"api": FakeApi(), "slack": FakeSlack(), "queued": []}
    monkeypatch.setattr(
        handler, "load_secrets", lambda: {"signing_secret": SECRET, "bot_token": "xoxb-test"}
    )
    monkeypatch.setattr(
        handler, "pipelines_head", lambda secrets: _head(state["api"], state["slack"])
    )
    monkeypatch.setattr(
        handler, "_queue_decision", lambda headers, body: state["queued"].append(body)
    )
    return state


def test_the_lambda_queues_a_signed_click_and_re_verifies_it_later(ingress: dict[str, Any]) -> None:
    body = "payload=" + urllib.parse.quote(json.dumps(_click(APPROVE)))
    response = handler.lambda_handler(
        {"requestContext": {}, "headers": _signed(body), "body": body}
    )
    assert response["statusCode"] == 200 and ingress["queued"] == [body]
    queued = {slack_head.DECISION_JOB: {"headers": _signed(body), "body": body}}
    assert handler.lambda_handler(queued) == {"outcome": "decided"}
    forged = {
        slack_head.DECISION_JOB: {
            "headers": {"x-slack-request-timestamp": "1", "x-slack-signature": "v0=" + "0" * 64},
            "body": body,
        }
    }
    assert handler.lambda_handler(forged) == {"outcome": "rejected"}


def test_the_lambda_refuses_an_unsigned_click(ingress: dict[str, Any]) -> None:
    body = "payload=" + urllib.parse.quote(json.dumps(_click(APPROVE)))
    assert (
        handler.lambda_handler({"requestContext": {}, "headers": {}, "body": body})["statusCode"]
        == 401
    )
    assert ingress["queued"] == []


def test_the_lambda_delivers_on_the_pipelines_invocation(ingress: dict[str, Any]) -> None:
    assert handler.lambda_handler({slack_head.PACKET_JOB: {"run_id": RUN, "seq": 3}}) == {
        "outcome": "delivered"
    }


def test_a_head_needs_its_api_url_owner_and_token(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv(handler.PIPELINES_API_URL_ENV, raising=False)
    assert handler.pipelines_head({"bot_token": "x"}) is None
    monkeypatch.setenv(handler.PIPELINES_API_URL_ENV, "https://abc.lambda-url.us-east-1.on.aws/")
    monkeypatch.setenv(handler.PIPELINES_OWNER_ENV, OWNER)
    assert isinstance(handler.pipelines_head({"bot_token": "x"}), SlackHead)


def test_the_client_refuses_anything_but_a_function_url() -> None:
    with pytest.raises(ValueError):
        PipelinesClient("https://example.com/")
    PipelinesClient("https://abc123.lambda-url.us-east-1.on.aws")
