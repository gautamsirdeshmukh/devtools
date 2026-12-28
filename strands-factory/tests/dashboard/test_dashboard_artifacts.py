"""Task artifacts on the dashboard API: the artifact route's versions, version selection, 404s and
read failures, action validation on the way out, and the session list's artifact summaries."""

from __future__ import annotations

import importlib
import io
import json
import sys
from pathlib import Path
from typing import Any

import pytest

from strandly.core.session_ids import artifact_manifest_key, artifact_version_key

_API_DIR = Path(__file__).resolve().parents[2] / "dashboard" / "api"
sys.path.insert(0, str(_API_DIR))
handler = importlib.import_module("handler")

SID = "portal-alice-20300101-abcdef"
ACTIONS = [{"id": "retry", "label": "Retry with more disk", "message": "Retry with 16 GB."}]


class FakeS3:
    def __init__(self, objects: dict[str, bytes]):
        self.objects = objects
        self.gets: list[str] = []
        self.fail = False

    def get_object(self, Bucket: str, Key: str) -> dict[str, Any]:  # noqa: N803
        self.gets.append(Key)
        if self.fail:
            raise RuntimeError("s3 unavailable")
        if Key not in self.objects:
            err = RuntimeError("missing")
            err.response = {"Error": {"Code": "NoSuchKey"}}  # type: ignore[attr-defined]
            raise err
        return {"Body": io.BytesIO(self.objects[Key])}


class FakeLedger:
    def __init__(self, items: list[dict[str, Any]]):
        self.items = items

    def recent(self, limit: int) -> list[dict[str, Any]]:
        return self.items[:limit]

    def recent_page(self, limit: int, start_key: dict[str, Any] | None = None) -> tuple[list[dict[str, Any]], None]:
        return self.items[:limit], None


def _entry(version: int, actions: Any = None) -> dict[str, Any]:
    return {"version": version, "title": "Port the eval runner", "summary": f"Step {version}",
            "created_at": f"2030-01-01T00:0{version}:00+00:00", "bytes": 10,
            "actions": actions if actions is not None else []}


def _objects(sid: str = SID, *, actions: Any = None) -> dict[str, bytes]:
    newest = {**_entry(2, actions), "step": "Retrying the release build",
              "progress": {"done": 5, "total": 9}}
    manifest = {"latest": 2, "versions": [newest, {**_entry(1), "progress": {"done": 9, "total": 2}}]}
    return {
        artifact_manifest_key(sid): json.dumps(manifest).encode(),
        artifact_version_key(sid, 1): b"<p>v1</p>",
        artifact_version_key(sid, 2): b"<p>v2</p>",
    }


def _get(s3: FakeS3, path: str, query: dict[str, str] | None = None,
         ledger: FakeLedger | None = None) -> tuple[int, dict[str, Any]]:
    parts = path.strip("/").split("/")
    event = {
        "rawPath": path,
        "requestContext": {"http": {"method": "GET", "path": path}},
        "pathParameters": {"id": parts[2]} if len(parts) > 2 else {},
        "queryStringParameters": query,
    }
    memory = handler.SessionStoreReader("bucket", client=s3)
    return handler.route(event, ledger or FakeLedger([]), memory=memory)


def test_artifact_route_returns_versions_newest_first_and_the_newest_page():
    status, body = _get(FakeS3(_objects(actions=ACTIONS)), f"/api/sessions/{SID}/artifact")
    assert status == 200
    assert [v["version"] for v in body["versions"]] == [2, 1]
    assert set(body["versions"][0]) == {"version", "title", "summary", "created_at", "bytes",
                                        "step", "progress"}
    assert "progress" not in body["versions"][1]  # malformed progress is dropped
    assert body["latest"]["version"] == 2 and body["latest"]["html"] == "<p>v2</p>"
    assert body["latest"]["actions"] == ACTIONS


def test_version_query_selects_that_version():
    status, body = _get(FakeS3(_objects()), f"/api/sessions/{SID}/artifact", {"version": "1"})
    assert status == 200 and body["latest"]["version"] == 1 and body["latest"]["html"] == "<p>v1</p>"


@pytest.mark.parametrize("query", [{"version": "0"}, {"version": "x"}, {"version": "-1"}])
def test_a_malformed_version_is_a_400(query):
    assert _get(FakeS3(_objects()), f"/api/sessions/{SID}/artifact", query)[0] == 400


@pytest.mark.parametrize(
    ("objects", "query"),
    [({}, None), (_objects(), {"version": "9"}), (_objects("other-session"), None)],
)
def test_no_artifact_or_no_such_version_is_a_404(objects, query):
    assert _get(FakeS3(objects), f"/api/sessions/{SID}/artifact", query)[0] == 404


def test_a_failed_read_shows_nothing():
    s3 = FakeS3(_objects())
    s3.fail = True
    status, body = _get(s3, f"/api/sessions/{SID}/artifact")
    assert status == 502 and "latest" not in body


def test_only_get_is_allowed():
    event = {"rawPath": f"/api/sessions/{SID}/artifact",
             "requestContext": {"http": {"method": "PATCH"}}, "pathParameters": {"id": SID}}
    assert handler.route(event, FakeLedger([]))[0] == 405


@pytest.mark.parametrize(
    "actions",
    [
        [{"id": "go", "label": "Go", "message": "go", "href": "javascript:alert(1)"}],
        [{"id": "go", "label": "Go", "message": "go"}] * 5,
        "merge",
    ],
)
def test_stored_actions_that_fail_validation_are_dropped(actions):
    status, body = _get(FakeS3(_objects(actions=actions)), f"/api/sessions/{SID}/artifact")
    assert status == 200 and body["latest"]["actions"] == []


def test_session_list_carries_the_newest_artifact_summary_or_null():
    ledger = FakeLedger([
        {"task_id": "t2", "session_id": SID, "status": "completed", "started_at": "2030-01-01T01:00:00"},
        {"task_id": "t1", "session_id": "plain", "status": "completed", "started_at": "2030-01-01T00:00:00"},
    ])
    status, body = _get(FakeS3(_objects()), "/api/sessions", ledger=ledger)
    assert status == 200
    by_id = {s["session_id"]: s for s in body["sessions"]}
    assert by_id[SID]["artifact"] == {
        "version": 2, "title": "Port the eval runner", "summary": "Step 2",
        "updated_at": "2030-01-01T00:02:00+00:00", "step": "Retrying the release build",
        "progress": {"done": 5, "total": 9},
    }
    assert by_id["plain"]["artifact"] is None


def test_session_list_reads_artifacts_for_the_newest_sessions_only_and_survives_failures():
    rows = [{"task_id": f"t{i}", "session_id": f"s{i:02d}", "status": "completed",
             "started_at": f"2030-01-01T00:{59 - i:02d}:00"} for i in range(30)]
    s3 = FakeS3({})
    s3.fail = True
    status, body = _get(s3, "/api/sessions", ledger=FakeLedger(rows))
    assert status == 200 and all(s["artifact"] is None for s in body["sessions"])
    assert len(s3.gets) == handler.ARTIFACT_LIST_SESSIONS
