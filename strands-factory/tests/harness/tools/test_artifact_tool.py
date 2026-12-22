"""The agent's ``update_artifact`` tool: validation, versioning, storage keys, the current-session
guard, write failures, and the build gate."""

from __future__ import annotations

import asyncio
import json
from types import SimpleNamespace
from typing import Any

import pytest
from strands.storage import InMemoryStorage

from strandly.core.config import Config
from strandly.core.context import RUN_CONTEXT_STATE_KEY, RuntimeContext
from strandly.core.session_ids import artifact_manifest_key, artifact_version_key
from strandly.memory.session_store import FailClosedStorage, SessionStorageError
from strandly.tools.artifact import (
    ARTIFACT_HTML_MAX_BYTES,
    ARTIFACT_TOOL_NAME,
    make_artifact_tool,
)
from strandly.tools.toolset import build_tools

SID = "portal-alice-20300101-abcdef"
ACTIONS = [{"id": "retry", "label": "Retry with more disk", "message": "Retry with 16 GB."}]


def _store() -> FailClosedStorage:
    return FailClosedStorage(InMemoryStorage(), backend="memory")


def _call(store: Any, turn_session: str | None = SID, **kw: Any) -> dict[str, Any]:
    tool = make_artifact_tool(RuntimeContext(session_id=SID), lambda: store)
    state = {RUN_CONTEXT_STATE_KEY: RuntimeContext(session_id=turn_session)} if turn_session else {}
    args = {"title": "Port the eval runner", "html": "<h1>Plan</h1>", "summary": "Plan: 9 steps"}
    args.update(kw)
    return asyncio.run(tool(tool_context=SimpleNamespace(invocation_state=state), **args))


def _read(store: FailClosedStorage, key: str) -> bytes | None:
    return asyncio.run(store.read(key))


def test_versions_count_up_under_the_sessions_store_prefix():
    store = _store()
    assert _call(store)["status"] == "success"
    out = _call(store, html="<p>step 1 done</p>", summary="Step 1 done", actions=ACTIONS)
    assert out["status"] == "success" and "v2" in out["content"][0]["text"]

    assert artifact_version_key(SID, 2) == f"session/{SID}/artifact/v2.html"
    assert artifact_manifest_key(SID) == f"session/{SID}/artifact/manifest.json"
    assert _read(store, artifact_version_key(SID, 1)) == b"<h1>Plan</h1>"
    assert _read(store, artifact_version_key(SID, 2)) == b"<p>step 1 done</p>"
    manifest = json.loads(_read(store, artifact_manifest_key(SID)) or b"")
    assert manifest["latest"] == 2
    assert [v["version"] for v in manifest["versions"]] == [2, 1]
    newest = manifest["versions"][0]
    assert newest["summary"] == "Step 1 done" and newest["bytes"] == len(b"<p>step 1 done</p>")
    assert newest["actions"] == ACTIONS and newest["created_at"]


@pytest.mark.parametrize(
    "kw",
    [
        {"title": ""},
        {"title": "x" * 121},
        {"summary": "y" * 281},
        {"html": "   "},
        {"html": "a" * (ARTIFACT_HTML_MAX_BYTES + 1)},
        {"actions": ACTIONS * 5},
        {"actions": [{"id": "Retry!", "label": "Go", "message": "go"}]},
        {"actions": [{"id": "go", "label": "x" * 41, "message": "go"}]},
        {"actions": [{"id": "go", "label": "Go", "message": "go", "url": "https://x"}]},
        {"actions": [{"id": "go", "label": "Go", "message": "go"}] * 2},
        {"progress": {"done": 6, "total": 5}},
        {"progress": {"done": 1, "total": 51}},
        {"progress": {"done": True, "total": 9}},
        {"step": "z" * 121},
    ],
)
def test_invalid_input_is_a_tool_error_and_writes_nothing(kw):
    store = _store()
    out = _call(store, **kw)
    assert out["status"] == "error" and out["content"][0]["text"].startswith("Artifact not saved")
    assert _read(store, artifact_manifest_key(SID)) is None


def test_progress_and_step_are_stored_on_the_version():
    store = _store()
    progress = {"done": 5, "total": 9}
    assert _call(store, progress=progress, step="Retrying the release build")["status"] == "success"
    newest = json.loads(_read(store, artifact_manifest_key(SID)) or b"")["versions"][0]
    assert newest["progress"] == progress and newest["step"] == "Retrying the release build"


@pytest.mark.parametrize("turn_session", [None, "portal-bob-20300101-other1"])
def test_refuses_when_the_turn_is_not_the_bound_session(turn_session):
    store = _store()
    assert _call(store, turn_session=turn_session)["status"] == "error"
    assert _read(store, artifact_manifest_key(SID)) is None


class _FailingWrites(InMemoryStorage):
    async def write(self, key: str, data: bytes) -> None:
        raise RuntimeError("AccessDenied")


def test_a_failed_write_is_a_clear_tool_error_not_a_failed_run():
    out = _call(FailClosedStorage(_FailingWrites(), backend="memory"))
    assert out["status"] == "error" and "Could not save the artifact" in out["content"][0]["text"]


def test_an_unreadable_manifest_is_never_overwritten():
    store = _store()
    asyncio.run(store.write(artifact_manifest_key(SID), b"not json"))
    assert _call(store)["status"] == "error"
    assert _read(store, artifact_manifest_key(SID)) == b"not json"


def test_storage_that_cannot_be_built_is_a_tool_error():
    def unavailable() -> Any:
        raise SessionStorageError("no bucket")

    tool = make_artifact_tool(RuntimeContext(session_id=SID), unavailable)
    state = {RUN_CONTEXT_STATE_KEY: RuntimeContext(session_id=SID)}
    out = asyncio.run(
        tool(tool_context=SimpleNamespace(invocation_state=state), title="t", html="<p>x</p>", summary="s")
    )
    assert out["status"] == "error"


def _names(ctx: RuntimeContext, **kw: Any) -> set[str]:
    tools = build_tools(Config({}), ctx, sandbox=None, mcp_clients=[], **kw)  # type: ignore[arg-type]
    return {getattr(t, "tool_name", "") for t in tools}


def test_only_the_top_agent_of_a_named_session_gets_the_tool():
    assert ARTIFACT_TOOL_NAME in _names(RuntimeContext(session_id=SID))
    assert ARTIFACT_TOOL_NAME not in _names(RuntimeContext())
    assert ARTIFACT_TOOL_NAME not in _names(RuntimeContext(session_id=SID), spawn_depth=1)
    scoped = frozenset({"use_github"})
    assert ARTIFACT_TOOL_NAME not in _names(RuntimeContext(session_id=SID), allowed_tools=scoped)
