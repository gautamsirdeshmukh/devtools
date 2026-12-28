#!/usr/bin/env python3
"""Run the agent's queued self-redeploys on the deploy host.

The agent's ``redeploy`` tool writes ``redeploys/requests/<id>.json``; this runner (a systemd timer
on the deploy host, every minute) claims each new request by writing its result object first
(``IfNoneMatch``, so a request runs once), checks every named stack against ITS OWN allowlist,
then runs the configured deploy command once per stack and records the outcome.

Configuration (environment):

``REDEPLOY_BUCKET``
    The bucket the agent writes requests to.
``REDEPLOY_ALLOWED_STACKS``
    Comma-separated stack keys this host will deploy (e.g. ``AgentRuntime,Slack``). The authority:
    a request naming anything else is refused whole.
``REDEPLOY_COMMAND``
    An executable that takes one argument, the stack key, and deploys it from the deploy branch's
    latest commit (fetch, build, ``cdk deploy <stack> --exclusively``). Its exit code is the result.

The request never supplies a branch, commit, command or path: only stack keys, validated here.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from datetime import datetime, timezone
from typing import Any

REQUEST_PREFIX = "redeploys/requests/"
RESULT_PREFIX = "redeploys/results/"
_ID = re.compile(r"^[0-9a-f]{32}$")
_STACK = re.compile(r"^[A-Za-z]{1,32}$")
OUTPUT_TAIL = 4000
TIMEOUT_SECONDS = 3600


def _now() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def pending(s3: Any, bucket: str) -> list[str]:
    """Request ids with no result yet."""

    def ids(prefix: str) -> set[str]:
        found: set[str] = set()
        for page in s3.get_paginator("list_objects_v2").paginate(Bucket=bucket, Prefix=prefix):
            for item in page.get("Contents") or []:
                name = item["Key"][len(prefix) :].removesuffix(".json")
                if _ID.match(name):
                    found.add(name)
        return found

    return sorted(ids(REQUEST_PREFIX) - ids(RESULT_PREFIX))


def _put_result(
    s3: Any, bucket: str, request_id: str, result: dict[str, Any], *, create: bool = False
) -> bool:
    extra = {"IfNoneMatch": "*"} if create else {}
    try:
        s3.put_object(
            Bucket=bucket,
            Key=f"{RESULT_PREFIX}{request_id}.json",
            Body=json.dumps(result).encode(),
            ContentType="application/json",
            **extra,
        )
    except Exception as e:  # noqa: BLE001
        if create and ("PreconditionFailed" in str(e) or "412" in str(e)):
            return False
        raise
    return True


def run_one(
    s3: Any,
    bucket: str,
    request_id: str,
    allowed: frozenset[str],
    command: str,
    *,
    runner: Any = subprocess.run,
) -> dict[str, Any]:
    request = json.loads(
        s3.get_object(Bucket=bucket, Key=f"{REQUEST_PREFIX}{request_id}.json")["Body"].read()
    )
    stacks = request.get("stacks") if isinstance(request, dict) else None
    result: dict[str, Any] = {
        "request_id": request_id,
        "status": "running",
        "started_at": _now(),
        "stacks": [],
    }
    if not _put_result(s3, bucket, request_id, result, create=True):
        return {"request_id": request_id, "status": "claimed-elsewhere"}
    if (
        not isinstance(stacks, list)
        or not stacks
        or not all(isinstance(s, str) and _STACK.match(s) for s in stacks)
        or any(s not in allowed for s in stacks)
    ):
        result.update(
            status="refused",
            reason=f"stacks must be a non-empty list from {sorted(allowed)}",
            finished_at=_now(),
        )
        _put_result(s3, bucket, request_id, result)
        return result
    for stack in stacks:
        try:
            done = runner(
                [command, stack],
                capture_output=True,
                text=True,
                timeout=TIMEOUT_SECONDS,
                check=False,
            )
            entry = {
                "stack": stack,
                "exit_code": done.returncode,
                "output_tail": (done.stdout + done.stderr)[-OUTPUT_TAIL:],
            }
        except subprocess.TimeoutExpired:
            entry = {"stack": stack, "exit_code": None, "output_tail": "timed out"}
        result["stacks"].append(entry)
        if entry["exit_code"] != 0:
            break
    ok = all(e["exit_code"] == 0 for e in result["stacks"]) and len(result["stacks"]) == len(stacks)
    result.update(status="succeeded" if ok else "failed", finished_at=_now())
    _put_result(s3, bucket, request_id, result)
    return result


def main() -> int:
    import boto3

    bucket = os.environ["REDEPLOY_BUCKET"]
    allowed = frozenset(
        s.strip() for s in os.environ.get("REDEPLOY_ALLOWED_STACKS", "").split(",") if s.strip()
    )
    command = os.environ["REDEPLOY_COMMAND"]
    if not allowed or not os.access(command, os.X_OK):
        print(
            "REDEPLOY_ALLOWED_STACKS must be set and REDEPLOY_COMMAND executable", file=sys.stderr
        )
        return 2
    s3 = boto3.client("s3")
    for request_id in pending(s3, bucket):
        print(json.dumps(run_one(s3, bucket, request_id, allowed, command)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
