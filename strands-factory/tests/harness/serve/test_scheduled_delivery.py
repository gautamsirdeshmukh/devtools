"""A ``slack_dm`` job's final reply: the platform posts it to each recipient once the run completes,
and only on a scheduled run of the job the payload names."""

from __future__ import annotations

import asyncio
from typing import Any

import pytest

from strandly.core.config import Config
from strandly.serve import scheduled_delivery

DELIVERY = {
    "slackUsers": ["U0ALICE", "U0BOB", "U0CAROL"],
    "jobId": "digest",
    "jobName": "Daily <!channel> digest",
    "scheduledBy": "Alice",
    "editedBy": "Bob",
}


def _payload(**overrides: Any) -> dict[str, Any]:
    return {
        "prompt": "summarize", "sessionId": "sched-digest-20300101", "queueStrategy": "reject",
        "triggerSource": "scheduled:digest", "scheduledDelivery": DELIVERY, **overrides,
    }


def _app(monkeypatch, reply: str) -> tuple[Any, list[dict[str, Any]]]:
    """The AgentCore app with a turn that answers ``reply`` and a Slack API that fails for Bob."""
    pytest.importorskip("bedrock_agentcore")
    import strandly.serve.agentcore_app as ac
    import strandly.tools.slack as slack
    from strandly.core.events import HarnessEvent

    posts: list[dict[str, Any]] = []

    def slack_api(method: str, payload: dict[str, Any], token: str) -> dict[str, Any]:
        posts.append({"method": method, "token": token, **payload})
        if payload["channel"] == "U0BOB":
            return {"ok": False, "error": "channel_not_found"}
        return {"ok": True, "channel": "D0DM", "ts": "1893499200.000100"}

    def run_turn(config, user_input, ctx, *, model=None, **_):
        async def events():
            yield HarnessEvent(kind="text", text=reply)
            yield HarnessEvent(kind="done", data={"usage": {"inputTokens": 1, "outputTokens": 2}})

        return events()

    monkeypatch.setattr(slack, "_slack_api", slack_api)
    monkeypatch.setattr(ac, "run_turn", run_turn)
    monkeypatch.delenv("GITHUB_CONTEXT", raising=False)
    return ac.build_app(Config(values={"STRANDLY_SLACK_BOT_TOKEN": "xoxb-1"})), posts


async def _settle(app: Any, task_id: str) -> dict[str, Any]:
    """The run's poll once its background task, delivery included, has ended."""
    for _ in range(500):
        if app.get_async_task_info()["active_count"] == 0:
            return await app.handlers["main"]({"action": "poll", "taskId": task_id})
        await asyncio.sleep(0.01)
    raise AssertionError("the run never finished")


@pytest.mark.asyncio
async def test_a_scheduled_run_posts_its_final_reply_to_each_recipient(monkeypatch, caplog):
    app, posts = _app(monkeypatch, "*3 PRs* need review")
    res = await app.handlers["main"](_payload())
    assert (await _settle(app, res["taskId"]))["status"] == "completed"
    assert [p["channel"] for p in posts] == ["U0ALICE", "U0BOB", "U0CAROL"]  # Bob's failure stops no one
    first = posts[0]
    assert (first["method"], first["token"]) == ("chat.postMessage", "xoxb-1")
    assert first["blocks"] == [
        {"type": "section", "text": {"type": "mrkdwn", "text": "*Daily &lt;!channel&gt; digest*"}},
        {"type": "section", "text": {"type": "mrkdwn", "text": "*3 PRs* need review"}},
        {"type": "context", "elements": [{"type": "mrkdwn", "text": "Scheduled by Alice · edited by Bob"}]},
    ]
    assert first["text"] == "Daily &lt;!channel&gt; digest: *3 PRs* need review"
    assert "job 'digest' to U0BOB failed: Slack API error: channel_not_found" in caplog.text
    assert "xoxb-1" not in caplog.text


@pytest.mark.asyncio
async def test_a_chat_run_carrying_the_key_posts_nothing(monkeypatch):
    app, posts = _app(monkeypatch, "hello")
    res = await app.handlers["main"](_payload(triggerSource="portal:chat", sessionId="portal-1"))
    assert (await _settle(app, res["taskId"]))["status"] == "completed"
    assert posts == []


@pytest.mark.parametrize("overrides", [
    {"triggerSource": "portal:chat"},
    {"triggerSource": "message:sched-digest-20300101"},
    {"triggerSource": "scheduled:other-job"},
    {"triggerSource": "scheduled:digest", "watchId": "chk-wait-abc123"},  # a check job's wake-up
    {"scheduledDelivery": {**DELIVERY, "slackUsers": ["U0ALICE", "D0OTHERDM"]}},
    {"scheduledDelivery": {**DELIVERY, "slackUsers": [f"U0{n:04d}" for n in range(11)]}},
    {"scheduledDelivery": "U0ALICE"},
])
def test_delivery_is_honored_only_on_a_scheduled_run_of_its_job(overrides):
    assert scheduled_delivery.delivery_of(_payload(**overrides)) is None
    for source in ("scheduled:digest", "scheduled:digest:manual", "scheduled:digest:late"):
        assert scheduled_delivery.delivery_of(_payload(triggerSource=source)) is not None


def test_a_long_reply_is_cut_into_sections_and_marked():
    delivery = scheduled_delivery.delivery_of(_payload())
    assert delivery is not None
    blocks = scheduled_delivery.message(delivery, "line\n" * 4000)["blocks"]
    sections = [b["text"]["text"] for b in blocks[1:-1]]
    assert all(len(text) <= 3000 for text in sections) and len(sections) == 5
    assert sections[-1].endswith("the whole reply is in the run's session._")
