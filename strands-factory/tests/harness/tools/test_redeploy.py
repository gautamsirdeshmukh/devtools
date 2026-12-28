"""Self-redeploy: the agent only queues allowlisted stacks; the host runner decides and runs."""

from __future__ import annotations

import importlib.util
import io
import json
import subprocess
from pathlib import Path
from typing import Any

from strandly.core.config import Config
from strandly.core.context import RuntimeContext
from strandly.tools.redeploy import make_redeploy

_RUNNER = Path(__file__).resolve().parents[3] / "infra" / "scripts" / "redeploy_runner.py"
spec = importlib.util.spec_from_file_location("redeploy_runner", _RUNNER)
runner = importlib.util.module_from_spec(spec)  # type: ignore[arg-type]
spec.loader.exec_module(runner)  # type: ignore[union-attr]

OWNER = "U0OWNER1"


class FakeS3:
    def __init__(self) -> None:
        self.objects: dict[str, bytes] = {}

    def put_object(
        self, *, Bucket: str, Key: str, Body: bytes, IfNoneMatch: str | None = None, **_: Any
    ) -> None:
        if IfNoneMatch and Key in self.objects:
            raise RuntimeError("PreconditionFailed (412)")
        self.objects[Key] = Body

    def get_object(self, *, Bucket: str, Key: str) -> dict[str, Any]:
        if Key not in self.objects:
            raise RuntimeError("NoSuchKey")
        return {"Body": io.BytesIO(self.objects[Key])}

    def get_paginator(self, name: str) -> Any:
        s3 = self

        class Pages:
            def paginate(self, *, Bucket: str, Prefix: str) -> list[dict[str, Any]]:
                return [{"Contents": [{"Key": k} for k in s3.objects if k.startswith(Prefix)]}]

        return Pages()


def _tool(s3: FakeS3, user: str = OWNER) -> Any:
    config = Config(
        values={"STRANDLY_REDEPLOY_BUCKET": "b", "STRANDLY_PIPELINES_OWNER_SLACK_USER": OWNER}
    )
    ctx = RuntimeContext(session_id="s", event={"slackChannelId": "D1", "slackUserId": user})
    return make_redeploy(config, ctx, s3=s3)


def _text(result: dict[str, Any]) -> Any:
    return (
        json.loads(result["content"][0]["text"])
        if result["status"] == "success"
        else result["content"][0]["text"]
    )


def test_start_needs_confirmation_and_allowlisted_stacks() -> None:
    s3 = FakeS3()
    tool = _tool(s3)
    assert tool(action="start", stacks=["AgentRuntime"])["status"] == "error"
    assert tool(action="start", stacks=["Data"], confirmed=True)["status"] == "error"
    queued = _text(tool(action="start", stacks=["AgentRuntime"], confirmed=True))
    request = json.loads(s3.objects[f"redeploys/requests/{queued['request_id']}.json"])
    assert request["stacks"] == ["AgentRuntime"] and set(request) == {
        "id",
        "stacks",
        "requested_by",
        "requested_at",
        "session",
    }
    assert _text(tool(action="status", request_id=queued["request_id"]))["status"] == "queued"


def test_only_the_owner_can_redeploy() -> None:
    assert (
        _tool(FakeS3(), user="U0SOMEONE")(action="start", stacks=["AgentRuntime"], confirmed=True)[
            "status"
        ]
        == "error"
    )


def test_the_runner_runs_each_request_once_and_records_the_result() -> None:
    s3 = FakeS3()
    request_id = _text(_tool(s3)(action="start", stacks=["AgentRuntime"], confirmed=True))[
        "request_id"
    ]
    calls: list[list[str]] = []

    def run(argv: list[str], **_: Any) -> subprocess.CompletedProcess[str]:
        calls.append(argv)
        return subprocess.CompletedProcess(argv, 0, "deployed\n", "")

    assert runner.pending(s3, "b") == [request_id]
    result = runner.run_one(s3, "b", request_id, frozenset({"AgentRuntime"}), "/deploy", runner=run)
    assert result["status"] == "succeeded" and calls == [["/deploy", "AgentRuntime"]]
    assert runner.pending(s3, "b") == []
    assert (
        runner.run_one(s3, "b", request_id, frozenset({"AgentRuntime"}), "/deploy", runner=run)[
            "status"
        ]
        == "claimed-elsewhere"
    )


def test_the_runner_refuses_a_stack_outside_its_own_allowlist() -> None:
    s3 = FakeS3()
    s3.objects["redeploys/requests/" + "a" * 32 + ".json"] = json.dumps(
        {"stacks": ["Pipelines"]}
    ).encode()
    result = runner.run_one(s3, "b", "a" * 32, frozenset({"AgentRuntime"}), "/deploy", runner=None)
    assert result["status"] == "refused"
