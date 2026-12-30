"""The owner-assistant tools: factory_pipeline, generate_image, send_file, Block Kit cards, and the
read-only GitHub mode."""

from __future__ import annotations

import asyncio
import base64
import io
import json
from typing import Any

import pytest

from strandly.core.config import Config
from strandly.core.context import GITHUB_READ_ONLY_KEY, RuntimeContext
from strandly.core.prompt.compose import compose
from strandly.tools import media, toolset
from strandly.tools.pipelines import make_factory_pipeline, pipelines_owner
from strandly.tools.slack import _parse_blocks

OWNER_SLACK = "U0OWNER1"
OWNER_GH = "the-owner"
URL = "https://abc123.lambda-url.us-east-1.on.aws/"


def _config(**extra: str) -> Config:
    return Config(
        values={
            "STRANDLY_PIPELINES_API_URL": URL,
            "STRANDLY_PIPELINES_OWNER_SLACK_USER": OWNER_SLACK,
            "STRANDLY_PIPELINES_OWNER_GITHUB": OWNER_GH,
            **extra,
        }
    )


def _dm(user: str = OWNER_SLACK) -> RuntimeContext:
    return RuntimeContext(
        session_id="slack-s",
        event={"slackChannelId": "D123", "slackUserId": user, "slackThreadTs": "1.2"},
    )


def _text(result: dict[str, Any]) -> Any:
    text = result["content"][0]["text"]
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return text


class FakeApi:
    def __init__(self) -> None:
        self.started: list[dict[str, Any]] = []

    def start_run(self, body: dict[str, Any]) -> dict[str, Any]:
        self.started.append(body)
        return {"run_id": "r-" + "a" * 32, "created": True}

    def list_runs(self, limit: int) -> list[dict[str, Any]]:
        return [{"run_id": "r-1"}]

    def get_run(self, run_id: str) -> dict[str, Any]:
        return {"run": {"run_id": run_id}}

    def explain_run(self, run_id: str) -> dict[str, Any]:
        return {"run_id": run_id, "summary": "Run r-1: running, plan critique."}


# --- owner ---------------------------------------------------------------------------------------


def test_only_the_owners_dm_portal_or_mention_runs_are_the_owners() -> None:
    config = _config()
    assert pipelines_owner(config, _dm())
    assert not pipelines_owner(config, _dm("U0SOMEONE"))
    assert pipelines_owner(config, RuntimeContext(event={"triggerSource": "github:@The-Owner"}))
    assert not pipelines_owner(config, RuntimeContext(event={"triggerSource": "github:@someone"}))
    # A scheduled run is the team's, even with the owner's trigger.
    assert not pipelines_owner(
        config, RuntimeContext(session_id="sched-1", event={"triggerSource": "github:@the-owner"})
    )


# --- factory_pipeline ----------------------------------------------------------------------------


def test_start_validates_and_sends_a_stable_request_id() -> None:
    api = FakeApi()
    tool = make_factory_pipeline(_config(), _dm(), client=api)
    first = tool(action="start", pipeline="implement", repo="o/r", number=6037)
    again = tool(action="start", pipeline="implement", repo="O/R", number=6037)
    assert first["status"] == "success" and again["status"] == "success"
    assert api.started[0]["request_id"] == api.started[1]["request_id"]
    assert api.started[0]["subject"] == {"repo": "o/r", "number": 6037, "pull_request": False}


@pytest.mark.parametrize(
    ("kwargs", "error"),
    [
        ({"pipeline": "deploy", "repo": "o/r", "number": 1}, "pipeline must be"),
        ({"pipeline": "port", "repo": "o/r", "number": 1}, "port_target is required"),
        (
            {"pipeline": "implement", "repo": "o/r", "number": 1, "port_target": "rust"},
            "port_target is required",
        ),
        ({"pipeline": "implement", "repo": "nope", "number": 1}, "owner/name"),
    ],
)
def test_start_refuses_malformed_requests(kwargs: dict[str, Any], error: str) -> None:
    api = FakeApi()
    result = make_factory_pipeline(_config(), _dm(), client=api)(action="start", **kwargs)
    assert result["status"] == "error" and error in _text(result) and not api.started


def test_status_reports_from_the_api() -> None:
    tool = make_factory_pipeline(_config(), _dm(), client=FakeApi())
    assert _text(tool(action="status")) == {"runs": [{"run_id": "r-1"}]}


class PacketApi(FakeApi):
    """A run waiting on packet 1: fifteen design questions, with full text far past the faces."""

    def get_run(self, run_id: str) -> dict[str, Any]:
        return {"run": {"run_id": run_id, "awaiting": 1}, "packets": [{"seq": 1}]}

    def get_packet(self, run_id: str, seq: int) -> dict[str, Any]:
        assert seq == 1
        item = {
            "kind": "open_question",
            "summary": "Which loader API should carry the callbacks? " + "Long detail. " * 200,
            "detail": "x" * 5000,
            "choices": ["two keywords", "one defaults mapping"],
            "face": {
                "topic": "Loader API",
                "question": "Which loader API should carry the callbacks?",
                "options": [
                    {"label": "two keywords", "recommended": True},
                    {"label": "one defaults mapping", "recommended": False},
                ],
                "why": "Keeps every call site short.",
            },
            "parts": ["a"],
        }
        return {
            "run_id": run_id,
            "seq": 1,
            "state": "awaiting",
            "packet": {
                "subject": {"repo": "o/r", "number": 6037, "title": "Epic"},
                "verdict": "needs_decision",
                "headline": "Needs your call: 15 design questions on 18 parts (#6037)",
                "needs_you": [{**item, "id": f"question-{k}"} for k in range(15)],
                "details": {},
                "on_approve": [],
            },
            "portal_url": "https://portal.example/#/pipelines/r?packet=1",
        }


def test_packet_shows_the_waiting_packets_face_and_its_buttons_through_the_api() -> None:
    result = make_factory_pipeline(_config(), _dm(), client=PacketApi())(
        action="packet", run_id="r-" + "a" * 32
    )
    face = _text(result)
    assert result["status"] == "success" and face["seq"] == 1
    assert face["what"] == "#6037 needs 15 decisions · 1 part waiting"
    assert face["questions"][0] == {
        "n": 1,
        "topic": "Loader API",
        "question": "Which loader API should carry the callbacks?",
        "options": ["two keywords", "one defaults mapping"],
        "recommendation": "two keywords",
        "why": "Keeps every call site short.",
    }
    assert "Review one by one" in face["decide"]
    # Compact: faces only, never the questions' full text or details.
    assert "Long detail" not in result["content"][0]["text"] and len(result["content"][0]["text"]) < 6000


def test_packet_needs_a_run() -> None:
    result = make_factory_pipeline(_config(), _dm(), client=PacketApi())(action="packet")
    assert result["status"] == "error"


def test_someone_else_cannot_use_the_tool_even_if_it_was_built() -> None:
    result = make_factory_pipeline(_config(), _dm("U0SOMEONE"), client=FakeApi())(action="status")
    assert result["status"] == "error"


# --- toolset gating ------------------------------------------------------------------------------


class FakeSandbox:
    def __init__(self, files: dict[str, bytes] | None = None) -> None:
        self.files = dict(files or {})

    async def read_file(self, path: str, **_: Any) -> bytes:
        return self.files[path]

    async def write_file(self, path: str, content: bytes, **_: Any) -> None:
        self.files[path] = content


def _names(config: Config, ctx: RuntimeContext) -> set[str]:
    tools = toolset.build_tools(config, ctx, FakeSandbox(), mcp_clients=[])  # type: ignore[arg-type]
    return {getattr(t, "tool_name", "") for t in tools}


def test_the_pipeline_tool_appears_only_in_the_owners_runs() -> None:
    assert "factory_pipeline" in _names(_config(), _dm())
    assert "factory_pipeline" not in _names(_config(), _dm("U0SOMEONE"))
    assert "factory_pipeline" not in _names(
        Config(values={"STRANDLY_PIPELINES_OWNER_SLACK_USER": OWNER_SLACK}), _dm()
    )


def test_a_read_only_mention_run_gets_a_github_tool_that_writes_nowhere(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    seen: list[tuple[str, ...]] = []
    monkeypatch.setattr(
        "strandly.tools.github.make_use_github",
        lambda settings: seen.append(settings.allowed_owners) or object(),
    )
    config = _config(STRANDLY_GITHUB_TOKEN="ghp_x", STRANDLY_ALLOWED_OWNERS="mine")
    toolset.build_tools(
        config, RuntimeContext(event={GITHUB_READ_ONLY_KEY: True}), FakeSandbox(), mcp_clients=[]
    )  # type: ignore[arg-type]
    toolset.build_tools(config, RuntimeContext(event={}), FakeSandbox(), mcp_clients=[])  # type: ignore[arg-type]
    assert seen == [(), ("mine",)]


# --- prompt --------------------------------------------------------------------------------------


def test_the_persona_shapes_voice_and_the_capability_block_follows_the_tool() -> None:
    prompt = compose(tool_names=["factory_pipeline"], persona="Address the owner as sir.")
    assert "## Persona" in prompt and "every rule in these instructions still applies" in prompt
    assert "**Factory pipelines**" in prompt
    assert "## Persona" not in compose() and "Factory pipelines" not in compose()


# --- media ---------------------------------------------------------------------------------------


class FakeBedrock:
    def __init__(self, image: bytes) -> None:
        self.image, self.calls = image, []

    def invoke_model(self, **kw: Any) -> dict[str, Any]:
        self.calls.append(kw)
        return {
            "body": io.BytesIO(
                json.dumps({"images": [base64.b64encode(self.image).decode()]}).encode()
            )
        }


def test_generate_image_writes_a_png_into_the_sandbox() -> None:
    sandbox, png = FakeSandbox(), b"\x89PNG\r\n\x1a\n" + b"x"
    result = asyncio.run(
        media.make_generate_image(sandbox, "model-x", FakeBedrock(png))(prompt="a lighthouse")
    )
    path = _text(result)["path"]
    assert sandbox.files[path] == png and path.startswith("artifacts/image-")


def test_generate_image_refuses_a_non_png() -> None:
    result = asyncio.run(
        media.make_generate_image(FakeSandbox(), "m", FakeBedrock(b"GIF89a"))(prompt="x")
    )
    assert result["status"] == "error"


def test_the_blank_sketch_is_a_valid_png() -> None:
    assert base64.b64decode(media.blank_sketch()).startswith(b"\x89PNG\r\n\x1a\n")


def test_send_file_uploads_into_the_runs_own_thread(monkeypatch: pytest.MonkeyPatch) -> None:
    calls: list[tuple[str, dict[str, Any]]] = []
    uploads: list[tuple[str, bytes]] = []

    def slack(
        method: str, payload: dict[str, Any], token: str, *, form: bool = False
    ) -> dict[str, Any]:
        calls.append((method, payload))
        return {"ok": True, "upload_url": "https://files.slack.com/upload/x", "file_id": "F1"}

    sandbox = FakeSandbox({"out/chart.png": b"data"})
    monkeypatch.setattr(media, "_slack_api", slack)
    monkeypatch.setattr(media, "_upload", lambda u, d: uploads.append((u, d)))
    tool = media.make_send_file(sandbox, "xoxb", "D123", "1.2")
    assert asyncio.run(tool(path="out/chart.png"))["status"] == "success"
    assert uploads == [("https://files.slack.com/upload/x", b"data")]
    assert calls[1] == (
        "files.completeUploadExternal",
        {"files": [{"id": "F1", "title": "chart.png"}], "channel_id": "D123", "thread_ts": "1.2"},
    )


def test_send_file_refuses_a_path_outside_the_workspace() -> None:
    tool = media.make_send_file(FakeSandbox(), "xoxb", "D1", None)
    assert asyncio.run(tool(path="../etc/passwd"))["status"] == "error"


def test_send_file_exists_only_in_a_dm_run_once_enabled() -> None:
    assert "send_file" not in _names(_config(STRANDLY_SLACK_BOT_TOKEN="xoxb"), _dm())
    config = _config(STRANDLY_SLACK_BOT_TOKEN="xoxb", STRANDLY_SLACK_FILES_ENABLED="true")
    assert "send_file" in _names(config, _dm())
    assert "send_file" not in _names(config, RuntimeContext(event={}))


# --- Block Kit cards -----------------------------------------------------------------------------


def test_cards_take_display_blocks_and_refuse_interactive_ones() -> None:
    card = json.dumps([{"type": "section", "text": {"type": "mrkdwn", "text": "*hi*"}}])
    assert _parse_blocks(card, "chat.postMessage") == (json.loads(card), "")
    assert (
        "interactive"
        in _parse_blocks(json.dumps([{"type": "actions", "elements": []}]), "chat.postMessage")[1]
    )
    button = [{"type": "section", "accessory": {"type": "button", "action_id": "x"}}]
    assert "interactive" in _parse_blocks(json.dumps(button), "chat.postMessage")[1]
    assert _parse_blocks(card, "reactions.add")[1]
    assert "JSON array" in _parse_blocks("{", "chat.postMessage")[1]


# --- Zoom meetings -------------------------------------------------------------------------------


class FakeLambda:
    def __init__(self, answer: dict[str, Any]) -> None:
        self.answer, self.payloads = answer, []

    def invoke(self, *, FunctionName: str, Payload: bytes) -> dict[str, Any]:
        self.payloads.append(json.loads(Payload))
        return {"Payload": io.BytesIO(json.dumps(self.answer).encode())}


def _meeting(
    user: str = OWNER_SLACK, answer: dict[str, Any] | None = None
) -> tuple[Any, FakeLambda]:
    from strandly.tools.meetings import make_zoom_meeting

    fake = FakeLambda(answer or {"ok": True, "instance": "i-0123456789abcdef0"})
    config = _config(
        STRANDLY_MEETING_JOIN_FUNCTION="arn:aws:lambda:us-east-1:1:function:join",
        STRANDLY_DISPLAY_NAME="Assistant",
    )
    return make_zoom_meeting(config, _dm(user), lambda_client=fake), fake


def test_join_sends_only_a_valid_zoom_invitation() -> None:
    tool, fake = _meeting()
    assert tool(action="join", invitation="https://evil.example/j/123456789")["status"] == "error"
    assert (
        tool(action="join", invitation="https://example.zoom.us/j/123456789?pwd=x")["status"]
        == "success"
    )
    assert fake.payloads == [
        {"action": "join", "url": "https://example.zoom.us/j/123456789?pwd=x", "name": "Assistant"}
    ]


def test_leave_needs_an_instance_id_and_only_the_owner_may_act() -> None:
    tool, fake = _meeting()
    assert tool(action="leave", instance="; rm -rf /")["status"] == "error" and fake.payloads == []
    other, fake2 = _meeting(user="U0SOMEONE")
    assert other(action="list")["status"] == "error" and fake2.payloads == []


def test_a_refused_join_is_reported_as_an_error() -> None:
    tool, _ = _meeting(answer={"ok": False, "error": "3 meetings already running"})
    assert tool(action="list")["status"] == "error"


def test_explain_reports_a_run_from_the_factory_and_needs_a_run() -> None:
    tool = make_factory_pipeline(_config(), _dm(), client=FakeApi())
    result = tool(action="explain", run_id="r-1")
    assert result["status"] == "success"
    assert json.loads(result["content"][0]["text"])["summary"] == "Run r-1: running, plan critique."
    assert tool(action="explain")["status"] == "error"
