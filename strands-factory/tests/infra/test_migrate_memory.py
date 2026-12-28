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


class LaggingMemory(FakeMemory):
    """A target whose listing lags its writes (as AgentCore Memory's does), and which treats a
    repeated client token as the same request, as the service does."""

    def __init__(self, namespaces: dict[str, list[str]], *, lag: int) -> None:
        super().__init__(namespaces)
        self.lag = lag
        self.pending: list[tuple[int, str, dict[str, Any]]] = []
        self.lists = 0
        self.tokens: set[str] = set()
        self.created = 0

    def list_memory_records(self, **kw: Any) -> dict[str, Any]:
        self.lists += 1
        due = [p for p in self.pending if p[0] <= self.lists]
        self.pending = [p for p in self.pending if p[0] > self.lists]
        for _, namespace, record in due:
            self.namespaces.setdefault(namespace, []).append(record)
        return super().list_memory_records(**kw)

    def batch_create_memory_records(self, **kw: Any) -> dict[str, Any]:
        self.batches.append(kw)
        if kw["clientToken"] in self.tokens:
            return {"failedRecords": []}
        self.tokens.add(kw["clientToken"])
        for record in kw["records"]:
            self.created += 1
            self.pending.append(
                (
                    self.lists + self.lag,
                    record["namespaces"][0],
                    {"content": record["content"], "metadata": record["metadata"]},
                )
            )
        return {"failedRecords": []}


def _source() -> FakeMemory:
    return FakeMemory(
        {
            "/facts/old-actor/": ["Likes Rust", "Uses tldraw"],
            "/preferences/old-actor/": ["Short replies"],
            "/facts/global/": [],
        }
    )


def test_a_rerun_while_the_listing_still_lags_creates_no_duplicates() -> None:
    source, target = _source(), LaggingMemory({}, lag=1000)
    strategies = {"SEMANTIC": "facts-1", "USER_PREFERENCE": "prefs-1"}

    first = migrate.plan(source, target, _args())
    migrate.write(target, "new", first, strategies)
    # Nothing is listed yet, so the rerun plans the same records again...
    again = migrate.plan(source, target, _args())
    assert [p["request_id"] for p in again] == [p["request_id"] for p in first]
    migrate.write(target, "new", again, strategies)

    # ...and each repeated write carries its record's own token, so nothing is created twice.
    assert target.created == 3
    assert all(len(batch["records"]) == 1 for batch in target.batches)


def test_records_carry_their_content_hash_and_a_rerun_skips_them_once_listed() -> None:
    source, target = _source(), LaggingMemory({}, lag=0)
    planned = migrate.plan(source, target, _args())
    migrate.write(target, "new", planned, {})
    listed = migrate.records(target, "new", "/facts/slack-user-U0OWNER1/")
    hashes = {r["metadata"][migrate.HASH_KEY]["stringValue"] for r in listed}
    assert hashes == {migrate._key("Likes Rust"), migrate._key("Uses tldraw")}
    assert all(
        r["metadata"][migrate.SOURCE_KEY]["stringValue"].startswith("old:")
        for r in migrate.records(target, "new", "/facts/slack-user-U0OWNER1/")
    )
    assert migrate.plan(source, target, _args()) == []


def test_a_stored_hash_matches_even_when_the_listed_text_was_rewritten() -> None:
    source = _source()
    target = FakeMemory({})
    target.namespaces["/facts/slack-user-U0OWNER1/"] = [
        {
            "content": {"text": "Prefers Rust (consolidated)"},
            "metadata": {migrate.HASH_KEY: {"stringValue": migrate._key("Likes Rust")}},
        }
    ]
    texts = {p["text"] for p in migrate.plan(source, target, _args())}
    assert texts == {"Uses tldraw", "Short replies"}


def test_waiting_returns_once_every_written_record_is_listed() -> None:
    source, target = _source(), LaggingMemory({}, lag=3)
    planned = migrate.plan(source, target, _args())
    migrate.write(target, "new", planned, {})
    sleeps: list[float] = []
    assert migrate.wait_visible(target, "new", planned, sleep=sleeps.append, clock=lambda: 0.0)
    assert sleeps, "it waited for the lagging listing"
    assert migrate.plan(source, target, _args()) == []


def test_waiting_gives_up_at_the_deadline() -> None:
    source, target = _source(), LaggingMemory({}, lag=10**6)
    planned = migrate.plan(source, target, _args())
    migrate.write(target, "new", planned, {})
    now = iter(range(0, 10**6, 100))
    assert not migrate.wait_visible(
        target, "new", planned, timeout=250, sleep=lambda _: None, clock=lambda: float(next(now))
    )
