#!/usr/bin/env python3
"""Copy one person's long-term memory records from another AgentCore Memory into this deployment's.

Reads facts and preferences from the source namespaces, then writes them into the deployment's
personal namespaces for that person (``/facts/<actor>/`` and ``/preferences/<actor>/``, where
``<actor>`` is ``slack-user-<Slack user id>``). It is idempotent, including a rerun right after a
run, while the target's listing still lags its writes:

- each record is written on its own, with a client token derived from its source record, so the
  service treats a repeated write of the same record as the same request;
- each record carries its content hash (``migrated_content_sha256``) and source
  (``migrated_from``) as metadata, and a record whose hash or text is already in the target
  namespace is skipped;
- after writing, the run waits until every written record is listed, so the next run sees them.

``--dry-run`` reads only and reports what it would copy.

Usage::

    migrate_memory.py --source-memory <id> --source-region us-west-2 \\
        --source-namespace /facts/<old actor>/ --source-namespace /preferences/<old actor>/ \\
        --target-memory <id> --target-region us-east-1 --slack-user U0123ABCD [--dry-run]

A source namespace under ``/preferences/`` lands in the target's preferences namespace; every other
one lands in its facts namespace.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
import time
from collections.abc import Callable, Iterator
from typing import Any

_SLACK_USER = re.compile(r"^[UW][A-Z0-9]{2,20}$")
HASH_KEY = "migrated_content_sha256"
SOURCE_KEY = "migrated_from"
VISIBLE_TIMEOUT_SECONDS = 300


def records(client: Any, memory_id: str, namespace: str) -> Iterator[dict[str, Any]]:
    token: str | None = None
    while True:
        kwargs: dict[str, Any] = {"memoryId": memory_id, "namespace": namespace, "maxResults": 100}
        if token:
            kwargs["nextToken"] = token
        page = client.list_memory_records(**kwargs)
        yield from page.get("memoryRecordSummaries") or []
        token = page.get("nextToken")
        if not token:
            return


def _text(record: dict[str, Any]) -> str:
    return str((record.get("content") or {}).get("text") or "").strip()


def _key(text: str) -> str:
    return hashlib.sha256(" ".join(text.split()).casefold().encode()).hexdigest()


def _keys(record: dict[str, Any]) -> set[str]:
    """The content keys a target record answers to: its stored hash and its text's hash."""
    keys = {_key(_text(record))}
    stored = ((record.get("metadata") or {}).get(HASH_KEY) or {}).get("stringValue")
    if stored:
        keys.add(stored)
    return keys


def _existing(target: Any, memory_id: str, namespace: str) -> set[str]:
    return {key for r in records(target, memory_id, namespace) for key in _keys(r)}


def strategy_ids(control: Any, memory_id: str) -> dict[str, str]:
    """The target's strategy id by kind (``SEMANTIC`` for facts, ``USER_PREFERENCE``)."""
    strategies = control.get_memory(memoryId=memory_id)["memory"].get("strategies") or []
    return {s["type"]: s["strategyId"] for s in strategies if s.get("type") and s.get("strategyId")}


def plan(source: Any, target: Any, args: argparse.Namespace) -> list[dict[str, Any]]:
    actor = f"slack-user-{args.slack_user}"
    destinations = {"facts": f"/facts/{actor}/", "preferences": f"/preferences/{actor}/"}
    existing = {
        kind: _existing(target, args.target_memory, namespace)
        for kind, namespace in destinations.items()
    }
    planned: list[dict[str, Any]] = []
    for namespace in args.source_namespace:
        kind = "preferences" if namespace.startswith("/preferences/") else "facts"
        for record in records(source, args.source_memory, namespace):
            text = _text(record)
            key = _key(text)
            if not text or key in existing[kind]:
                continue
            existing[kind].add(key)
            planned.append(
                {
                    "kind": kind,
                    "namespace": destinations[kind],
                    "text": text,
                    "key": key,
                    "source": f"{args.source_memory}:{record.get('memoryRecordId')}",
                    "timestamp": record.get("createdAt"),
                    "request_id": hashlib.sha256(
                        f"{args.source_memory}:{record.get('memoryRecordId')}".encode()
                    ).hexdigest()[:40],
                }
            )
    return planned


def write(
    target: Any, memory_id: str, planned: list[dict[str, Any]], strategies: dict[str, str]
) -> int:
    """Writes each planned record on its own, with a client token from its source record."""
    kinds = {"facts": "SEMANTIC", "preferences": "USER_PREFERENCE"}
    for item in planned:
        entry: dict[str, Any] = {
            "requestIdentifier": item["request_id"],
            "namespaces": [item["namespace"]],
            "content": {"text": item["text"]},
            "timestamp": item["timestamp"],
            "metadata": {
                HASH_KEY: {"stringValue": item["key"]},
                SOURCE_KEY: {"stringValue": item["source"][:1024]},
            },
        }
        strategy = strategies.get(kinds[item["kind"]])
        if strategy:
            entry["memoryStrategyId"] = strategy
        response = target.batch_create_memory_records(
            memoryId=memory_id,
            records=[entry],
            clientToken=hashlib.sha256(item["request_id"].encode()).hexdigest()[:64],
        )
        failed = response.get("failedRecords") or []
        if failed:
            raise RuntimeError(f"record failed: {json.dumps(failed, default=str)[:1000]}")
    return len(planned)


def wait_visible(
    target: Any,
    memory_id: str,
    planned: list[dict[str, Any]],
    *,
    timeout: float = VISIBLE_TIMEOUT_SECONDS,
    sleep: Callable[[float], None] = time.sleep,
    clock: Callable[[], float] = time.monotonic,
) -> bool:
    """Waits until every written record is listed in its namespace, or ``timeout`` passes."""
    wanted: dict[str, set[str]] = {}
    for item in planned:
        wanted.setdefault(item["namespace"], set()).add(item["key"])
    deadline = clock() + timeout
    while True:
        missing = {
            namespace: keys - _existing(target, memory_id, namespace)
            for namespace, keys in wanted.items()
        }
        if not any(missing.values()):
            return True
        if clock() >= deadline:
            return False
        sleep(5)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--source-memory", required=True)
    parser.add_argument("--source-region", required=True)
    parser.add_argument("--source-namespace", action="append", required=True)
    parser.add_argument("--target-memory", required=True)
    parser.add_argument("--target-region", required=True)
    parser.add_argument("--slack-user", required=True)
    parser.add_argument("--profile")
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args(argv)
    if not _SLACK_USER.match(args.slack_user):
        parser.error("--slack-user must be a Slack user id")
    import boto3

    session = boto3.Session(profile_name=args.profile)
    source = session.client("bedrock-agentcore", region_name=args.source_region)
    target = session.client("bedrock-agentcore", region_name=args.target_region)
    planned = plan(source, target, args)
    summary: dict[str, Any] = {
        "facts": sum(p["kind"] == "facts" for p in planned),
        "preferences": sum(p["kind"] == "preferences" for p in planned),
    }
    if args.dry_run:
        summary["dry_run"] = True
    else:
        control = session.client("bedrock-agentcore-control", region_name=args.target_region)
        summary["written"] = write(
            target, args.target_memory, planned, strategy_ids(control, args.target_memory)
        )
        summary["visible"] = wait_visible(target, args.target_memory, planned)
    print(json.dumps(summary))
    return 0


if __name__ == "__main__":
    sys.exit(main())
