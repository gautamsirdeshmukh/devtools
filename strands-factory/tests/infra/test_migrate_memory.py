"""The memory migration copies a person's records once, deduplicating by text."""

from __future__ import annotations

import argparse
import importlib.util
from pathlib import Path
from typing import Any

_SCRIPT = Path(__file__).resolve().parents[2] / "infra" / "scripts" / "migrate_memory.py"
spec = importlib.util.spec_from_file_location("migrate_memory", _SCRIPT)
migrate = importlib.util.module_from_spec(spec)  # type: ignore[arg-type]
spec.loader.exec_module(migrate)  # type: ignore[union-attr]


class FakeMemory:
    def __init__(self, namespaces: dict[str, list[str]]) -> None:
        self.namespaces = {
            ns: [
                {"memoryRecordId": f"{ns}{i}", "content": {"text": t}, "createdAt": "2026-01-01"}
                for i, t in enumerate(texts)
            ]
            for ns, texts in namespaces.items()
        }
        self.batches: list[dict[str, Any]] = []

    def list_memory_records(
        self, *, memoryId: str, namespace: str, maxResults: int, nextToken: str | None = None
    ) -> dict[str, Any]:
        return {"memoryRecordSummaries": self.namespaces.get(namespace, [])}

    def batch_create_memory_records(self, **kw: Any) -> dict[str, Any]:
        self.batches.append(kw)
        for record in kw["records"]:
            self.namespaces.setdefault(record["namespaces"][0], []).append(
                {"content": record["content"]}
            )
        return {"failedRecords": []}


def _args() -> argparse.Namespace:
    return argparse.Namespace(
        source_memory="old",
        target_memory="new",
        slack_user="U0OWNER1",
        source_namespace=["/facts/old-actor/", "/preferences/old-actor/", "/facts/global/"],
    )


def test_records_land_in_the_persons_namespaces_once() -> None:
    source = FakeMemory(
        {
            "/facts/old-actor/": ["Likes Rust", "Uses tldraw"],
            "/preferences/old-actor/": ["Short replies"],
            "/facts/global/": ["likes  rust"],
        }
    )
    target = FakeMemory({"/facts/slack-user-U0OWNER1/": ["Uses tldraw"]})
    planned = migrate.plan(source, target, _args())
    assert [(p["namespace"], p["text"]) for p in planned] == [
        ("/facts/slack-user-U0OWNER1/", "Likes Rust"),
        ("/preferences/slack-user-U0OWNER1/", "Short replies"),
    ]
    assert (
        migrate.write(target, "new", planned, {"SEMANTIC": "facts-1", "USER_PREFERENCE": "prefs-1"})
        == 2
    )
    assert target.batches[0]["records"][0]["memoryStrategyId"] == "facts-1"
    # A second run finds everything already there.
    assert migrate.plan(source, target, _args()) == []
