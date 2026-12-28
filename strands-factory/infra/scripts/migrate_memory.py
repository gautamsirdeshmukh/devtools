#!/usr/bin/env python3
"""Copy one person's long-term memory records from another AgentCore Memory into this deployment's.

Reads facts and preferences from the source namespaces, then writes them into the deployment's
personal namespaces for that person (``/facts/<actor>/`` and ``/preferences/<actor>/``, where
``<actor>`` is ``slack-user-<Slack user id>``). It is idempotent: a record whose text already
exists in the target namespace is skipped, and each write's request identifier and client token
derive from the source record. ``--dry-run`` reads only and reports what it would copy.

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
from collections.abc import Iterator
from typing import Any

_SLACK_USER = re.compile(r"^[UW][A-Z0-9]{2,20}$")
BATCH = 25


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


def strategy_ids(control: Any, memory_id: str) -> dict[str, str]:
    """The target's strategy id by kind (``SEMANTIC`` for facts, ``USER_PREFERENCE``)."""
    strategies = control.get_memory(memoryId=memory_id)["memory"].get("strategies") or []
    return {s["type"]: s["strategyId"] for s in strategies if s.get("type") and s.get("strategyId")}


def plan(source: Any, target: Any, args: argparse.Namespace) -> list[dict[str, Any]]:
    actor = f"slack-user-{args.slack_user}"
    destinations = {"facts": f"/facts/{actor}/", "preferences": f"/preferences/{actor}/"}
    existing = {
        kind: {_key(_text(r)) for r in records(target, args.target_memory, namespace)}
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
    kinds = {"facts": "SEMANTIC", "preferences": "USER_PREFERENCE"}
    written = 0
    for start in range(0, len(planned), BATCH):
        batch = planned[start : start + BATCH]
        entries = []
        for item in batch:
            entry: dict[str, Any] = {
                "requestIdentifier": item["request_id"],
                "namespaces": [item["namespace"]],
                "content": {"text": item["text"]},
                "timestamp": item["timestamp"],
            }
            strategy = strategies.get(kinds[item["kind"]])
            if strategy:
                entry["memoryStrategyId"] = strategy
            entries.append(entry)
        token = hashlib.sha256("".join(i["request_id"] for i in batch).encode()).hexdigest()[:64]
        response = target.batch_create_memory_records(
            memoryId=memory_id, records=entries, clientToken=token
        )
        failed = response.get("failedRecords") or []
        if failed:
            raise RuntimeError(
                f"{len(failed)} records failed: {json.dumps(failed, default=str)[:1000]}"
            )
        written += len(batch)
    return written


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
    print(json.dumps(summary))
    return 0


if __name__ == "__main__":
    sys.exit(main())
