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
from strandly.ops.pipelines.slack_blocks import NOTES_BLOCK
from strandly.ops.pipelines.slack_head import (
    APPROVE,
    DETAILS,
    DISCARD,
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


# --- rendering: every packet type is snapshotted in test_pipelines_slack_blocks.py --------------


def test_the_face_neutralizes_mentions_and_approve_says_what_it_publishes() -> None:
    card = slack_head.packet_message({"packet": _packet(), "portal_url": None}, _token())
    text = json.dumps(card)
    assert "<!channel>" not in text
    actions = next(b for b in card["blocks"] if b["type"] == "actions")["elements"]
    assert [a["action_id"] for a in actions] == [APPROVE, DETAILS, SEND_BACK, DISCARD]
    assert actions[0]["style"] == "primary"
    assert actions[0]["confirm"]["text"]["text"] == "Approve opens a PR on o/r."
    assert all(a["value"] == _token() for a in actions)


def test_an_oversized_token_is_refused_rather_than_truncated() -> None:
    with pytest.raises(ValueError, match="2000"):
        slack_head.packet_message({"packet": _packet()}, "v1." + "x" * 2100 + ".m")


# --- interactions ------------------------------------------------------------------------------


def test_only_the_owner_can_act() -> None:
    with pytest.raises(Unauthorized):
        parse_interaction(_click(APPROVE, user="U0SOMEONE"), OWNER)


def test_a_click_routes_to_the_tokens_run_and_packet() -> None:
    action = parse_interaction(_click(APPROVE), OWNER)
    assert action.kind == "decide" and action.decision == {"kind": "approve"}
    assert (action.target.run_id, action.target.seq) == token_route(_token())  # type: ignore[union-attr]


def test_send_back_needs_notes() -> None:
    assert parse_interaction(_submission(SEND_BACK, {}), OWNER).errors == {
        NOTES_BLOCK: "Add notes so the factory knows what to change."
    }
    notes = {NOTES_BLOCK: {"notes": {"value": " fix the retry "}}}
    action = parse_interaction(_submission(SEND_BACK, notes), OWNER)
    assert action.decision == {"kind": "send_back", "notes": "fix the retry"}


def test_a_click_queues_the_decision_and_answers_at_once() -> None:
    queued: list[bool] = []
    status, body = _head(FakeApi(), FakeSlack()).interact(
        _click(APPROVE), lambda: queued.append(True)
    )
    assert (status, body, queued) == (200, {}, [True])


def test_details_opens_at_once_and_fills_in_from_the_api_packet() -> None:
    slack = FakeSlack()
    _head(FakeApi(), slack).interact(_click(DETAILS), lambda: None)
    (opened, loading), (updated, filled) = slack.calls
    assert (opened, loading["trigger_id"]) == ("views.open", "trigger-1")
    assert loading["view"]["title"]["text"] == "Loading"
    assert updated == "views.update" and filled["view"]["callback_id"] == DETAILS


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


def test_a_packet_a_redrive_replaced_is_re_rendered_in_its_message() -> None:
    api, slack = FakeApi(), FakeSlack()
    api.record.update({"delivery": {"channel": "D1", "ts": "1.5"}, "revision": 1})
    assert _head(api, slack).deliver_packet({"run_id": RUN, "seq": 3}) == "updated"
    method, payload = slack.calls[0]
    assert (method, payload["channel"], payload["ts"]) == ("chat.update", "D1", "1.5")
    assert any(b["type"] == "actions" for b in payload["blocks"]) and api.deliveries == []
    api.record["state"] = "decided"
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
        handler,
        "pipelines_head",
        lambda secrets: state.get("head") or _head(state["api"], state["slack"]),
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


# --- kept screens: a click opens its modal inside Slack's three seconds --------------------------

QUESTIONS_PACKET = _packet(
    verdict="needs_decision",
    headline="Needs your call: 2 design questions on 3 parts (#7)",
    on_approve=[],
    needs_you=[
        {
            "id": f"question-{k}",
            "kind": "open_question",
            "summary": f"Which loader carries the callbacks, number {k}?",
            "choices": ["two keywords", "one mapping"],
            "face": {
                "topic": "Loader API",
                "question": f"Which loader carries the callbacks, number {k}?",
                "options": [
                    {"label": "two keywords", "recommended": True},
                    {"label": "one mapping", "recommended": False},
                ],
                "why": "Keeps the call sites short.",
            },
            "parts": ["a", "b", "c", "d"],
        }
        for k in range(2)
    ],
)


def _digest_token(digest: str, run_id: str = RUN, seq: int = 3) -> str:
    claims = json.dumps({"run_id": run_id, "seq": seq, "digest": digest, "exp": 1}).encode()
    return f"v1.{base64.urlsafe_b64encode(claims).decode().rstrip('=')}.mac"


class FakeViews:
    def __init__(self) -> None:
        self.items: dict[tuple[str, str], dict[str, Any]] = {}
        self.reads: list[tuple[str, str]] = []

    def get(self, run_id: str, key: str) -> dict[str, Any] | None:
        self.reads.append((run_id, key))
        return self.items.get((run_id, key))

    def put(self, run_id: str, key: str, doc: dict[str, Any]) -> None:
        self.items[(run_id, key)] = json.loads(json.dumps(doc))


class SlowApi(FakeApi):
    """An API that answers after Slack's deadline, and counts the calls."""

    def __init__(self, record: dict[str, Any], clock: list[float]) -> None:
        super().__init__(record)
        self.clock, self.reads = clock, 0

    def get_packet(self, run_id: str, seq: int, *, timeout: float = 10) -> dict[str, Any]:
        self.reads += 1
        self.clock[0] += 4.0
        return self.record


def _questions_record() -> dict[str, Any]:
    return {
        "run_id": RUN,
        "seq": 3,
        "packet": QUESTIONS_PACKET,
        "digest": "d" * 64,
        "token": _digest_token("d" * 64),
        "state": "awaiting",
        "portal_url": "https://portal.example/#/pipelines/r?packet=3",
    }


def _kept_head(api: FakeApi, slack: FakeSlack, views: FakeViews) -> SlackHead:
    return SlackHead(
        owner=OWNER, slack=SlackApi("xoxb-test", slack), api=api, views=views  # type: ignore[arg-type]
    )


def test_delivery_keeps_the_packets_screens_and_a_redelivery_fills_in_an_older_packet() -> None:
    api, slack, views = FakeApi(_questions_record()), FakeSlack(), FakeViews()
    assert _kept_head(api, slack, views).deliver_packet({"run_id": RUN, "seq": 3}) == "delivered"
    kept = views.items[(RUN, "packet#0000000003")]
    assert kept["digest"] == "d" * 64 and len(kept["step"]["items"]) == 2
    # A packet delivered before screens were kept gets them on a re-delivery, and no new message.
    views.items.clear()
    api.record["delivery"] = {"channel": "D1", "ts": "1.2"}
    assert _kept_head(api, slack, views).deliver_packet({"run_id": RUN, "seq": 3}) == "already_delivered"
    assert (RUN, "packet#0000000003") in views.items
    assert [m for m, _ in slack.calls] == ["chat.postMessage"]


def test_review_one_by_one_opens_from_the_kept_screens_before_any_api_read(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    clock = [0.0]
    monkeypatch.setattr(slack_head.time, "monotonic", lambda: clock[0])
    views, slack = FakeViews(), FakeSlack()
    _kept_head(FakeApi(_questions_record()), FakeSlack(), views).deliver_packet(
        {"run_id": RUN, "seq": 3}
    )
    api = SlowApi(_questions_record(), clock)
    opened_at: list[float] = []

    def timed(method: str, payload: dict[str, Any], token: str) -> dict[str, Any]:
        opened_at.append(clock[0])
        return slack(method, payload, token)

    head = SlackHead(owner=OWNER, slack=SlackApi("xoxb-test", timed), api=api, views=views)  # type: ignore[arg-type]
    status, _ = head.interact(_click(slack_head.STEP, value=_digest_token("d" * 64)), lambda: None)
    assert status == 200
    ((method, payload),) = slack.calls
    assert (method, payload["trigger_id"]) == ("views.open", "trigger-1")
    # The first question itself, not a placeholder, and nothing read from the slow API.
    assert payload["view"]["callback_id"] == slack_head.STEP
    assert "Which loader carries the callbacks, number 0?" in json.dumps(payload["view"])
    assert api.reads == 0 and opened_at == [0.0]
    # Next: the second screen, in place, from the kept screens again.
    view = {**payload["view"], "id": "V1", "hash": "h1"}
    nxt = {
        "type": "block_actions",
        "user": {"id": OWNER},
        "view": view,
        "actions": [{"action_id": "strands_factory_step_choose_0", "value": "0"}],
    }
    head.interact(nxt, lambda: None)
    method, update = slack.calls[-1]
    assert (method, update["view_id"], update["hash"]) == ("views.update", "V1", "h1")
    assert "number 1?" in json.dumps(update["view"])
    meta = json.loads(update["view"]["private_metadata"])
    assert (meta["at"], meta["answers"]) == (1, [0, None])
    back = {**nxt, "view": {**update["view"], "id": "V1", "hash": "h2"}}
    back["actions"] = [{"action_id": "strands_factory_step_back", "value": "1"}]
    head.interact(back, lambda: None)
    assert "number 0?" in json.dumps(slack.calls[-1][1]["view"])
    assert api.reads == 0


def test_a_kept_screen_of_another_packet_version_is_not_shown() -> None:
    views, slack = FakeViews(), FakeSlack()
    _kept_head(FakeApi(_questions_record()), FakeSlack(), views).deliver_packet(
        {"run_id": RUN, "seq": 3}
    )
    api = FakeApi(_questions_record())
    _kept_head(api, slack, views).interact(
        _click(slack_head.STEP, value=_digest_token("e" * 64)), lambda: None
    )
    # The placeholder, then the packet read from the API.
    (opened, loading), (updated, _) = slack.calls
    assert (opened, updated) == ("views.open", "views.update")
    assert loading["view"]["title"]["text"] == "Loading"


def test_every_kept_screen_fits_slacks_limits() -> None:
    record = _questions_record()
    record["packet"] = {
        **QUESTIONS_PACKET,
        "needs_you": [
            {**QUESTIONS_PACKET["needs_you"][0], "id": f"question-{k}"} for k in range(15)
        ],
    }
    views = FakeViews()
    _kept_head(FakeApi(record), FakeSlack(), views).deliver_packet({"run_id": RUN, "seq": 3})
    kept = views.items[(RUN, "packet#0000000003")]
    meta = slack_head.step_start(kept["step"], _digest_token("d" * 64), "D0OWNERDM1", "1700000000.000100")
    for at in range(16):
        view = slack_head.step_view(kept["step"], {**meta, "at": at})
        assert len(view["blocks"]) <= 100 and len(view["private_metadata"]) <= 3000
        assert all(len(json.dumps(b)) < 3000 for b in view["blocks"])
    assert len(json.dumps(kept)) < 50_000


def test_the_parts_modal_opens_from_the_digests_kept_screens() -> None:
    digest = {
        "run_id": EPIC,
        "subject": {"repo": "o/r", "number": 9, "title": "Epic", "url": "https://github.com/o/r/issues/9"},
        "units": [{"id": "u1", "title": "One", "status": {"state": "waiting"}, "depends_on": []}],
        "out_of_scope": [],
        "summary": "",
        "version": 1,
    }
    api = FakeApi(digest={"run_id": EPIC, "digest": digest, "delivery": {"channel": "D1", "ts": "5.5"}})
    views, slack = FakeViews(), FakeSlack()
    head = _kept_head(api, slack, views)
    assert head.deliver_digest({"run_id": EPIC, "version": 1}) == "updated"
    api.digest = None  # the click must not read the API
    head.interact(_click(slack_head.PARTS, value=EPIC), lambda: None)
    method, payload = slack.calls[-1]
    assert method == "views.open" and payload["view"]["callback_id"] == slack_head.PARTS


# --- one message per packet and per digest, whatever retries and redrives -------------------------


class RacingApi(FakeApi):
    """Another delivery recorded its message first."""

    def record_delivery(self, run_id: str, seq: int, channel: str, ts: str) -> dict[str, Any]:
        return {"recorded": False, "delivery": {"channel": "D1", "ts": "1.1"}}

    def record_digest_delivery(self, run_id: str, channel: str, ts: str) -> dict[str, Any]:
        return {"recorded": False, "delivery": {"channel": "D1", "ts": "1.1"}}


def test_a_packet_delivery_that_loses_the_race_deletes_its_own_post() -> None:
    slack = FakeSlack()
    assert _head(RacingApi(), slack).deliver_packet({"run_id": RUN, "seq": 3}) == "already_delivered"
    assert [m for m, _ in slack.calls] == ["chat.postMessage", "chat.delete"]
    assert slack.calls[1][1] == {"channel": OWNER, "ts": "1700000000.000100"}


def _digest_record(delivery: dict[str, str] | None) -> dict[str, Any]:
    digest = {
        "run_id": EPIC,
        "subject": {"repo": "o/r", "number": 9, "title": "Epic", "url": "https://github.com/o/r/issues/9"},
        "units": [],
        "version": 2,
    }
    return {"run_id": EPIC, "digest": digest, "delivery": delivery}


def test_an_epic_has_one_digest_message_that_every_update_edits() -> None:
    api, slack = FakeApi(digest=_digest_record(None)), FakeSlack()
    assert _head(api, slack).deliver_digest({"run_id": EPIC, "version": 1}) == "delivered"
    # Every later version, a redrive's included, finds the recorded message and edits it.
    api.digest = _digest_record({"channel": "D1", "ts": "1700000000.000100"})
    for version in (2, 1_000_001, 1_000_002):
        assert _head(api, slack).deliver_digest({"run_id": EPIC, "version": version}) == "updated"
    assert [m for m, _ in slack.calls] == ["chat.postMessage"] + ["chat.update"] * 3
    assert {p["ts"] for m, p in slack.calls if m == "chat.update"} == {"1700000000.000100"}


def test_a_digest_whose_recorded_message_an_older_orchestrator_dropped_keeps_its_message() -> None:
    api, slack, views = FakeApi(digest=_digest_record(None)), FakeSlack(), FakeViews()
    head = _kept_head(api, slack, views)
    assert head.deliver_digest({"run_id": EPIC, "version": 1}) == "delivered"
    # The digest item is replaced without its delivery (a put), as before the update fix.
    for version in (2, 3):
        api.digest = _digest_record(None)
        assert head.deliver_digest({"run_id": EPIC, "version": version}) == "updated"
    assert [m for m, _ in slack.calls] == ["chat.postMessage", "chat.update", "chat.update"]
    assert {p["ts"] for m, p in slack.calls if m == "chat.update"} == {"1700000000.000100"}
    # ...and the message is recorded with the API again.
    assert api.deliveries[-1] == ("digest", EPIC, OWNER, "1700000000.000100")


def test_a_digest_delivery_that_loses_the_race_edits_the_recorded_message() -> None:
    slack = FakeSlack()
    api = RacingApi(digest=_digest_record(None))
    assert _head(api, slack).deliver_digest({"run_id": EPIC, "version": 1}) == "updated"
    assert [m for m, _ in slack.calls] == ["chat.postMessage", "chat.delete", "chat.update"]
    assert slack.calls[2][1]["ts"] == "1.1"


def test_the_lambda_opens_a_kept_step_through_on_a_signed_click(
    ingress: dict[str, Any],
) -> None:
    views = FakeViews()
    _kept_head(FakeApi(_questions_record()), FakeSlack(), views).deliver_packet(
        {"run_id": RUN, "seq": 3}
    )
    ingress["head"] = _kept_head(SlowApi(_questions_record(), [0.0]), ingress["slack"], views)
    body = "payload=" + urllib.parse.quote(
        json.dumps(_click(slack_head.STEP, value=_digest_token("d" * 64)))
    )
    response = handler.lambda_handler({"requestContext": {}, "headers": _signed(body), "body": body})
    assert response["statusCode"] == 200
    ((method, payload),) = ingress["slack"].calls
    assert method == "views.open" and payload["view"]["callback_id"] == slack_head.STEP


def test_a_cold_container_reads_its_secret_and_makes_its_clients_during_init(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    made: list[str] = []
    monkeypatch.setattr(handler, "load_secrets", lambda: made.append("secret") or {})
    monkeypatch.setattr(handler, "_client", lambda service: made.append(service))
    monkeypatch.delenv("AWS_LAMBDA_FUNCTION_NAME", raising=False)
    handler._warm()
    assert made == []  # not outside Lambda (tests, local runs)
    monkeypatch.setenv("AWS_LAMBDA_FUNCTION_NAME", "fn")
    monkeypatch.setenv(handler.PIPELINES_CONTROL_TABLE_ENV, "control")
    handler._warm()
    assert made == ["secret", "dynamodb"]
