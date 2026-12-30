"""Run milestones that wake the agent in the run's origin conversation, and retrying a run."""

from __future__ import annotations

import json
from typing import Any

import pytest

from fake_pipelines import FakeKms, FakeLambda, MemoryStore
from strandly.ops.pipelines import delivery, model, slack_head
from strandly.ops.pipelines.api import Api, Caller, Settings
from strandly.ops.pipelines.decisions import Decisions
from strandly.ops.pipelines.runs import Runs
from strandly.ops.pipelines.slack_head import SlackApi, SlackHead, wake_prompt
from strandly.ops.pipelines.tokens import Tokens
from strandly.serve.agentcore_app import verify_pipeline_wake

ORCHESTRATOR = "arn:aws:lambda:us-east-1:111111111111:function:orch:live"
OWNER_SLACK = "U0OWNER1"
AGENT = Caller("agent", "iam:HeadRuntimeRole", "slack:head")
RELAY = Caller("relay", "iam:HeadRelayRole", "")
OWNER = Caller("owner", "iam:OwnerDesktop", "desktop")
NOW_ISO = "2026-12-29T00:00:00Z"
SLACK_ORIGIN = {
    "kind": "slack",
    "team": "T016M3G1GHZ",
    "channel": "D0BJEMS8GCT",
    "thread_ts": "1798495420.345359",
    "session_id": "slack-T016M3G1GHZ-D0BJEMS8GCT-1798495420-345359",
}
START = {
    "pipeline": "implement",
    "subject": {"repo": "acme/widgets", "number": 7, "pull_request": False},
    "notes": None,
    "request_id": "turn-1",
}


class Harness:
    def __init__(self) -> None:
        self.store = MemoryStore()
        self.lambda_ = FakeLambda()
        self.runs = Runs(self.store, self.lambda_, ORCHESTRATOR)  # type: ignore[arg-type]
        self.api = Api(
            self.store,  # type: ignore[arg-type]
            self.runs,
            Decisions(self.store, self.lambda_),  # type: ignore[arg-type]
            Settings(
                repos=frozenset({"acme/widgets"}),
                owner_slack_user=OWNER_SLACK,
                portal_url=None,
                artifacts_bucket="artifacts",
            ),
            tokens=Tokens(FakeKms(), "key-1"),
        )

    def call(
        self, method: str, path: str, caller: Caller, body: Any = None
    ) -> tuple[int, dict[str, Any]]:
        return self.api.handle(method, [s for s in path.split("/") if s], {}, body, caller)

    def run(self, origin: dict[str, Any] | None) -> str:
        status, body = self.call("POST", "runs", AGENT, {**START, "origin": origin})
        assert status == 202, body
        return body["run_id"]


@pytest.fixture
def h() -> Harness:
    return Harness()


# ---- delivery -------------------------------------------------------------------------------


def _insert(sk: str, run_id: str = "r-1", seq: int = 4) -> dict[str, Any]:
    return {
        "eventName": "INSERT",
        "dynamodb": {
            "NewImage": {"sk": {"S": sk}, "run_id": {"S": run_id}, "seq": {"N": str(seq)}}
        },
    }


def test_a_new_notice_is_handed_to_the_slack_head_by_address_only() -> None:
    class Lambda:
        def __init__(self) -> None:
            self.payloads: list[dict[str, Any]] = []

        def invoke(self, **kwargs: Any) -> dict[str, Any]:
            self.payloads.append(json.loads(kwargs["Payload"]))
            return {"StatusCode": 202}

    lam = Lambda()
    modified = {**_insert("notice#0000000004"), "eventName": "MODIFY"}
    delivery.deliver([_insert("notice#0000000004"), modified], lam, "relay")
    assert lam.payloads == [{delivery.WAKE_JOB: {"run_id": "r-1", "seq": 4}}]


# ---- the API: notices and wake targets --------------------------------------------------------


def test_a_notice_carries_its_runs_recorded_origin(h: Harness) -> None:
    run_id = h.run(SLACK_ORIGIN)
    h.store.add_notice(run_id, 5, "plan_ready", {"units": 3})
    status, body = h.call("GET", f"runs/{run_id}/notices/5", RELAY)
    assert status == 200
    assert (body["notice"], body["facts"], body["origin"]) == (
        "plan_ready",
        {"units": 3},
        SLACK_ORIGIN,
    )
    assert h.call("GET", f"runs/{run_id}/notices/5", OWNER)[0] == 403
    assert h.call("GET", f"runs/{run_id}/notices/6", RELAY)[0] == 404


def test_a_slack_origin_is_woken_only_in_its_own_thread(h: Harness) -> None:
    run_id = h.run(SLACK_ORIGIN)
    h.store.add_notice(run_id, 5, "finished", {})
    forged = {**SLACK_ORIGIN, "channel": "D0ATTACKER1"}
    assert h.call("PUT", f"runs/{run_id}/notices/5/wake", RELAY, {"wake": forged})[0] == 400
    dm = {"kind": "dm", "team": "T1", "channel": "D2", "thread_ts": "1.2", "session_id": "s"}
    assert h.call("PUT", f"runs/{run_id}/notices/5/wake", RELAY, {"wake": dm})[0] == 400
    # Only the Slack head records a wake.
    assert h.call("PUT", f"runs/{run_id}/notices/5/wake", AGENT, {"wake": SLACK_ORIGIN})[0] == 403
    status, body = h.call("PUT", f"runs/{run_id}/notices/5/wake", RELAY, {"wake": SLACK_ORIGIN})
    assert (status, body["claimed"]) == (200, True)
    # A second claim keeps the first target.
    again = h.call("PUT", f"runs/{run_id}/notices/5/wake", RELAY, {"wake": SLACK_ORIGIN})[1]
    assert again == {"claimed": False, "wake": {"kind": "slack", **SLACK_ORIGIN}}


def test_a_github_origin_is_woken_in_a_dm_thread_never_a_channel(h: Harness) -> None:
    run_id = h.run({"kind": "github", "repo": "acme/widgets", "number": 7, "comment_id": 9})
    h.store.add_notice(run_id, 2, "needs_you", {})
    channel = {
        "kind": "dm",
        "team": "T016M3G1GHZ",
        "channel": "C0PUBLIC1",
        "thread_ts": "1798500000.000100",
        "session_id": "pipeline-run",
    }
    assert h.call("PUT", f"runs/{run_id}/notices/2/wake", RELAY, {"wake": channel})[0] == 400
    dm = {**channel, "channel": "D0OWNER11"}
    assert h.call("PUT", f"runs/{run_id}/notices/2/wake", RELAY, {"wake": dm})[1]["claimed"]


# ---- the Slack head wakes the agent ------------------------------------------------------------


class FakeApi:
    def __init__(self, notice: dict[str, Any]) -> None:
        self.notice = notice
        self.claims: list[dict[str, Any]] = []
        self.woken: list[tuple[str, int]] = []

    def get_notice(self, run_id: str, seq: int) -> dict[str, Any]:
        return self.notice

    def claim_wake(self, run_id: str, seq: int, wake: dict[str, Any]) -> dict[str, Any]:
        self.claims.append(wake)
        if self.notice.get("wake"):
            return {"claimed": False, "wake": self.notice["wake"]}
        self.notice["wake"] = wake
        return {"claimed": True, "wake": wake}

    def record_woken(self, run_id: str, seq: int) -> None:
        self.woken.append((run_id, seq))


class FakeSlack:
    def __init__(self) -> None:
        self.calls: list[tuple[str, dict[str, Any]]] = []

    def __call__(self, method: str, payload: dict[str, Any], token: str) -> dict[str, Any]:
        self.calls.append((method, payload))
        if method == "auth.test":
            return {"ok": True, "team_id": "T016M3G1GHZ"}
        return {"ok": True, "channel": "D0OWNERDM1", "ts": "1798500000.000100"}


def _notice(origin: dict[str, Any] | None, **extra: Any) -> dict[str, Any]:
    return {
        "run_id": "r-1",
        "seq": 4,
        "notice": "plan_ready",
        "facts": {"units": 3, "titles": ["<!channel> a", "b", "c"]},
        "pipeline": "implement",
        "subject": {"repo": "acme/widgets", "number": 7, "pull_request": False},
        "origin": origin,
        "wake": None,
        "woken": None,
        **extra,
    }


def _head(
    api: FakeApi, slack: FakeSlack, wakes: list[tuple[str, str, dict[str, Any]]]
) -> SlackHead:
    return SlackHead(
        owner=OWNER_SLACK,
        slack=SlackApi("xoxb", slack),
        api=api,  # type: ignore[arg-type]
        wake_agent=lambda session, prompt, context: wakes.append((session, prompt, context)),
    )


def test_a_slack_origin_wakes_the_agent_in_that_same_thread_and_session() -> None:
    api, slack, wakes = FakeApi(_notice(SLACK_ORIGIN)), FakeSlack(), []
    assert _head(api, slack, wakes).deliver_wake({"run_id": "r-1", "seq": 4}) == "woken"
    assert slack.calls == []  # nothing posted by the head; the agent answers in the thread
    ((session, prompt, context),) = wakes
    assert session == SLACK_ORIGIN["session_id"]
    assert context == {
        "triggerSource": "pipeline:r-1:plan_ready",
        "triggerId": "notice:r-1:4",
        "pipelineNotice": {"run_id": "r-1", "seq": 4},
        "slackTeamId": SLACK_ORIGIN["team"],
        "slackChannelId": SLACK_ORIGIN["channel"],
        "slackUserId": OWNER_SLACK,
        "slackThreadTs": SLACK_ORIGIN["thread_ts"],
    }
    assert "not a message from the owner" in prompt
    assert api.woken == [("r-1", 4)]


def test_a_github_origin_opens_one_dm_thread_and_a_retry_reuses_it() -> None:
    api, slack, wakes = (
        FakeApi(_notice({"kind": "github", "repo": "acme/widgets", "number": 7})),
        FakeSlack(),
        [],
    )
    head = _head(api, slack, wakes)
    head.deliver_wake({"run_id": "r-1", "seq": 4})
    posts = [c for c in slack.calls if c[0] == "chat.postMessage"]
    assert len(posts) == 1 and posts[0][1]["channel"] == OWNER_SLACK
    assert wakes[0][0] == "pipeline-r-1"
    assert wakes[0][2]["slackChannelId"] == "D0OWNERDM1"
    assert wakes[0][2]["slackThreadTs"] == "1798500000.000100"
    # The delivery is retried (the woken mark was lost): the recorded wake is reused, no new thread.
    api.woken.clear()
    head.deliver_wake({"run_id": "r-1", "seq": 4})
    assert len([c for c in slack.calls if c[0] == "chat.postMessage"]) == 1
    assert wakes[1][2]["slackThreadTs"] == wakes[0][2]["slackThreadTs"]


def test_a_woken_notice_wakes_nothing_and_a_malformed_job_is_refused() -> None:
    api, slack, wakes = FakeApi(_notice(SLACK_ORIGIN, woken=NOW_ISO)), FakeSlack(), []
    assert _head(api, slack, wakes).deliver_wake({"run_id": "r-1", "seq": 4}) == "already_woken"
    assert wakes == []
    with pytest.raises(ValueError):
        _head(api, slack, wakes).deliver_wake({"run_id": "r-1", "seq": 4, "origin": SLACK_ORIGIN})


def test_the_wake_prompt_is_built_from_the_factorys_record() -> None:
    prompt = wake_prompt(_notice(None))
    assert "Run r-1 (implement on acme/widgets#7): plan ready." in prompt
    assert "factory_pipeline explain" in prompt


# ---- the runtime checks a pipeline turn against the factory ------------------------------------


class NoticeClient:
    def __init__(
        self, notice: dict[str, Any] | None = None, error: Exception | None = None
    ) -> None:
        self.notice, self.error = notice, error

    def get_notice(self, run_id: str, seq: int) -> dict[str, Any]:
        if self.error is not None:
            raise self.error
        assert self.notice is not None
        return self.notice


def _wake_payload(**overrides: Any) -> dict[str, Any]:
    return {
        "prompt": "[Factory pipeline update]",
        "sessionId": SLACK_ORIGIN["session_id"],
        "triggerSource": "pipeline:r-1:plan_ready",
        "pipelineNotice": {"run_id": "r-1", "seq": 4},
        "slackChannelId": SLACK_ORIGIN["channel"],
        "slackThreadTs": SLACK_ORIGIN["thread_ts"],
        **overrides,
    }


def _recorded() -> NoticeClient:
    return NoticeClient(_notice(SLACK_ORIGIN, wake={"kind": "slack", **SLACK_ORIGIN}))


def test_a_recorded_pipeline_wake_runs() -> None:
    assert verify_pipeline_wake(None, _wake_payload(), _recorded()) is None  # type: ignore[arg-type]


@pytest.mark.parametrize(
    ("overrides", "reason"),
    [
        ({"triggerSource": "pipeline:r-1:finished"}, "trigger"),
        ({"slackChannelId": "D0ATTACKER1"}, "channel"),
        ({"slackThreadTs": "1.1"}, "thread"),
        ({"sessionId": "slack-other"}, "session"),
        ({"pipelineNotice": None}, "name its notice"),
        ({"pipelineNotice": {"run_id": "r-1", "seq": "4"}}, "name its notice"),
    ],
)
def test_a_forged_pipeline_wake_is_refused(overrides: dict[str, Any], reason: str) -> None:
    refusal = verify_pipeline_wake(None, _wake_payload(**overrides), _recorded())  # type: ignore[arg-type]
    assert refusal is not None and reason in refusal


def test_a_wake_the_factory_never_recorded_or_cannot_confirm_is_refused() -> None:
    unrecorded = NoticeClient(_notice(SLACK_ORIGIN))
    assert "no wake" in (verify_pipeline_wake(None, _wake_payload(), unrecorded) or "")  # type: ignore[arg-type]
    failing = NoticeClient(error=RuntimeError("404"))
    assert "didn't confirm" in (verify_pipeline_wake(None, _wake_payload(), failing) or "")  # type: ignore[arg-type]


def test_only_pipeline_turns_may_name_a_notice() -> None:
    plain = {"prompt": "hi", "sessionId": "s", "triggerSource": "slack:U1"}
    assert verify_pipeline_wake(None, plain, NoticeClient()) is None  # type: ignore[arg-type]
    smuggled = {**plain, "pipelineNotice": {"run_id": "r-1", "seq": 4}}
    assert verify_pipeline_wake(None, smuggled, NoticeClient()) is not None  # type: ignore[arg-type]


# ---- retry --------------------------------------------------------------------------------------


def test_retrying_a_run_still_going_starts_nothing(h: Harness) -> None:
    run_id = h.run(SLACK_ORIGIN)
    h.lambda_.statuses[run_id] = "RUNNING"
    assert h.call("POST", f"runs/{run_id}/retry", AGENT) == (
        200,
        {"action": "none", "run_id": run_id, "status": "RUNNING"},
    )
    assert len(h.lambda_.invokes) == 1


def test_a_run_that_failed_before_the_owner_is_redriven_in_place(h: Harness) -> None:
    run_id = h.run(SLACK_ORIGIN)
    h.lambda_.statuses[run_id] = "FAILED"
    status, body = h.call("POST", f"runs/{run_id}/retry", AGENT)
    assert (status, body) == (202, {"action": "redrive", "run_id": run_id, "attempt": 1})
    assert h.lambda_.invokes[-1]["DurableExecutionName"] == f"{run_id}-r1"


def test_a_discarded_run_is_retried_as_a_new_run_with_the_same_request_and_origin(
    h: Harness,
) -> None:
    run_id = h.run(SLACK_ORIGIN)
    h.store.add_packet(run_id, 3, {"headline": "x"})
    h.store.events[run_id] = [{"kind": "ended", "detail": {"end": "discarded"}}]
    h.lambda_.statuses[run_id] = "SUCCEEDED"
    status, body = h.call("POST", f"runs/{run_id}/retry", AGENT)
    assert (status, body["action"], body["retry_of"]) == (202, "new_run", run_id)
    new = h.store.runs[body["run_id"]]
    old = h.store.runs[run_id]
    assert json.loads(new["start"])["origin"] == SLACK_ORIGIN
    assert (new["pipeline"], new["subject"], new["retry_of"]) == (
        old["pipeline"],
        old["subject"],
        run_id,
    )
    assert old["retried_as"] == [body["run_id"]]
    # A second retry of the same run is another new run, never the first again.
    h.lambda_.statuses[body["run_id"]] = "SUCCEEDED"
    second = h.call("POST", f"runs/{run_id}/retry", AGENT)[1]
    assert second["run_id"] not in (run_id, body["run_id"])


def test_a_run_that_finished_with_a_result_is_not_retried(h: Harness) -> None:
    run_id = h.run(SLACK_ORIGIN)
    h.store.add_packet(run_id, 3, {"headline": "x"})
    h.store.events[run_id] = [{"kind": "ended", "detail": {"end": "approved", "published": 2}}]
    h.lambda_.statuses[run_id] = "SUCCEEDED"
    assert h.call("POST", f"runs/{run_id}/retry", AGENT)[0] == 400
    assert h.call("POST", f"runs/{run_id}/retry", RELAY)[0] == 403
    assert h.call("POST", "runs/r-missing/retry", OWNER)[0] == 404


def test_the_tool_retries_a_run_for_the_owner() -> None:
    from strandly.tools.pipelines import make_factory_pipeline

    class Client:
        def __init__(self) -> None:
            self.retried: list[str] = []

        def retry_run(self, run_id: str) -> dict[str, Any]:
            self.retried.append(run_id)
            return {"action": "redrive", "run_id": run_id, "attempt": 1}

    client = Client()

    class Config:
        def get(self, key: str) -> str:
            return {"STRANDLY_PIPELINES_OWNER_SLACK_USER": OWNER_SLACK}.get(key, "")

        def boto_session(self) -> None:
            return None

    from strandly.core.context import RuntimeContext

    ctx = RuntimeContext(
        session_id="s",
        event={
            "slackChannelId": "D0OWNERDM1",
            "slackUserId": OWNER_SLACK,
            "triggerSource": "slack:x",
        },
    )
    tool = make_factory_pipeline(Config(), ctx, client)  # type: ignore[arg-type]
    result = tool(action="retry", run_id="r-1")
    assert result["status"] == "success" and client.retried == ["r-1"]
    assert tool(action="retry")["status"] == "error"
    assert model.NOTICES == ("plan_ready", "needs_you", "finished")


# ---- a needs-you notice: one line and the packet's link, once ----------------------------------


class PacketApi(FakeApi):
    def __init__(self, notice: dict[str, Any], deliveries: list[dict[str, str] | None]) -> None:
        super().__init__(notice)
        self.deliveries = deliveries

    def get_packet(self, run_id: str, seq: int) -> dict[str, Any]:
        assert (run_id, seq) == ("r-1", 1)
        delivery = self.deliveries.pop(0) if len(self.deliveries) > 1 else self.deliveries[0]
        return {"delivery": delivery, "portal_url": "https://portal.example/#/pipelines/r-1?packet=1"}


class LinkSlack(FakeSlack):
    def __call__(self, method: str, payload: dict[str, Any], token: str) -> dict[str, Any]:
        if method == "chat.getPermalink":
            self.calls.append((method, payload))
            return {"ok": True, "permalink": "https://acme.slack.com/archives/D0OWNERDM1/p1"}
        return super().__call__(method, payload, token)


NEEDS_YOU_FACTS = {
    "headline": "Needs your call: 15 design questions on 18 parts (#7)",
    "items": ["a long question " * 10] * 5,
    "packet": 1,
}


def _needs_you(origin: dict[str, Any] | None) -> dict[str, Any]:
    return _notice(origin, notice="needs_you", facts=NEEDS_YOU_FACTS)


def test_a_needs_you_notice_is_one_line_with_the_packets_link_and_no_agent_turn() -> None:
    sleeps: list[float] = []
    api = PacketApi(_needs_you(None), [None, {"channel": "D0OWNERDM1", "ts": "1.5"}])
    slack, wakes = LinkSlack(), []
    head = SlackHead(
        owner=OWNER_SLACK, slack=SlackApi("xoxb", slack), api=api,  # type: ignore[arg-type]
        wake_agent=lambda *a: wakes.append(a), sleep=sleeps.append,
    )
    assert head.deliver_wake({"run_id": "r-1", "seq": 4}) == "notified"
    (post,) = [p for m, p in slack.calls if m == "chat.postMessage"]
    assert post["channel"] == OWNER_SLACK
    assert post["text"] == (
        "*widgets#7* needs you: 15 design questions on 18 parts"
        " · <https://acme.slack.com/archives/D0OWNERDM1/p1|Open the packet ▸>"
    )
    assert "\n" not in post["text"] and wakes == [] and api.woken == [("r-1", 4)]
    assert sleeps == [slack_head.PACKET_POLL_SECONDS]  # it waited once for the packet's message
    # A retried delivery (the woken mark was lost) posts nothing new.
    api.notice["woken"] = None
    head.deliver_wake({"run_id": "r-1", "seq": 4})
    assert len([m for m, _ in slack.calls if m == "chat.postMessage"]) == 1


def test_a_needs_you_notice_links_the_portal_when_the_packet_is_not_posted_in_time() -> None:
    api = PacketApi(_needs_you(SLACK_ORIGIN), [None])
    slack = LinkSlack()
    head = SlackHead(
        owner=OWNER_SLACK, slack=SlackApi("xoxb", slack), api=api,  # type: ignore[arg-type]
        wake_agent=lambda *a: None, sleep=lambda s: None,
    )
    head.deliver_wake({"run_id": "r-1", "seq": 4})
    (post,) = [p for m, p in slack.calls if m == "chat.postMessage"]
    # In the run's origin thread, not the DM root.
    assert (post["channel"], post["thread_ts"]) == (SLACK_ORIGIN["channel"], SLACK_ORIGIN["thread_ts"])
    assert post["text"].endswith("<https://portal.example/#/pipelines/r-1?packet=1|Open the packet ▸>")


def test_a_second_delivery_of_the_same_notice_deletes_its_own_dm_post() -> None:
    api = PacketApi(_needs_you(None), [{"channel": "D0OWNERDM1", "ts": "1.5"}])
    api.claim_wake = lambda run_id, seq, wake: {  # type: ignore[method-assign]
        "claimed": False,
        "wake": {**wake, "thread_ts": "1798400000.000001"},
    }
    slack = LinkSlack()
    head = SlackHead(owner=OWNER_SLACK, slack=SlackApi("xoxb", slack), api=api, sleep=lambda s: None)  # type: ignore[arg-type]
    head.deliver_wake({"run_id": "r-1", "seq": 4})
    assert ("chat.delete", {"channel": "D0OWNERDM1", "ts": "1798500000.000100"}) in slack.calls
