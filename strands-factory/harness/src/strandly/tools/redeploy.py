"""``redeploy``: the owner asks the agent to redeploy this deployment, and hears back.

The agent only queues a request (``redeploys/requests/<id>.json``) and reads its result
(``redeploys/results/<id>.json``). A runner on the deploy host does the work
(``infra/scripts/redeploy_runner.py``): it deploys only the stacks on its own allowlist, from the
deploy branch it is configured with, at that branch's latest commit. A request can name stacks from
that list and nothing else: no branch, commit, command or path.
"""

from __future__ import annotations

import json
import re
import uuid
from datetime import datetime, timezone
from typing import Any

from strandly.core.config import Config
from strandly.core.context import RuntimeContext

REDEPLOY_BUCKET = "STRANDLY_REDEPLOY_BUCKET"
REDEPLOY_TOOL = "redeploy"
REQUEST_PREFIX = "redeploys/requests/"
RESULT_PREFIX = "redeploys/results/"
#: The stacks a request may name. The runner's allowlist is the authority; this is the menu.
STACKS = ("AgentRuntime", "Slack", "Ingress", "Pipelines")
_ID = re.compile(r"^[0-9a-f]{32}$")


def make_redeploy(config: Config, ctx: RuntimeContext, s3: Any | None = None) -> Any:
    from strands import tool

    from strandly.tools.pipelines import pipelines_owner

    bucket = config.get(REDEPLOY_BUCKET) or ""
    if s3 is None:
        session = config.boto_session()
        if session is not None:
            s3 = session.client("s3")
        else:
            import boto3

            s3 = boto3.client("s3")

    @tool(name=REDEPLOY_TOOL)
    def redeploy(
        action: str, stacks: list[str] | None = None, confirmed: bool = False, request_id: str = ""
    ) -> dict[str, Any]:
        """Redeploy this assistant's own stacks from its deploy branch, or check on a redeploy.

        Only for the owner, and only after they confirm: state which stacks you will redeploy and
        ask first, then call ``start`` with ``confirmed=True``. The deploy host takes the deploy
        branch's latest commit; it takes several minutes. Check with ``status``.

        Args:
            action: "start" or "status".
            stacks: start: which of AgentRuntime, Slack, Ingress and Pipelines to redeploy.
            confirmed: start: True only after the owner confirmed this exact redeploy.
            request_id: status: the id ``start`` returned.
        """
        if not pipelines_owner(config, ctx):
            return _result("error", "Only the owner can redeploy.")
        try:
            if action == "status":
                if not _ID.match(request_id):
                    return _result("error", "request_id must be the id start returned.")
                try:
                    body = s3.get_object(Bucket=bucket, Key=f"{RESULT_PREFIX}{request_id}.json")[
                        "Body"
                    ].read()
                except Exception as e:  # noqa: BLE001 — missing result: not picked up yet
                    if "NoSuchKey" in type(e).__name__ or "NoSuchKey" in str(e):
                        return _result("success", {"request_id": request_id, "status": "queued"})
                    raise
                return _result("success", json.loads(body))
            if action != "start":
                return _result("error", 'action must be "start" or "status".')
            if not confirmed:
                return _result(
                    "error",
                    "Ask the owner to confirm this redeploy first, then call start with confirmed=True.",
                )
            chosen = sorted(set(stacks or ()))
            if not chosen or any(s not in STACKS for s in chosen):
                return _result(
                    "error", f"stacks must be a non-empty list from {', '.join(STACKS)}."
                )
            request_id = uuid.uuid4().hex
            request = {
                "id": request_id,
                "stacks": chosen,
                "requested_by": ctx.slack_user_id
                or (ctx.person.github if ctx.person else "")
                or "owner",
                "requested_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
                "session": ctx.session_id or "",
            }
            s3.put_object(
                Bucket=bucket,
                Key=f"{REQUEST_PREFIX}{request_id}.json",
                Body=json.dumps(request).encode(),
                ContentType="application/json",
                IfNoneMatch="*",
            )
            return _result(
                "success", {"request_id": request_id, "status": "queued", "stacks": chosen}
            )
        except Exception as e:  # noqa: BLE001 — a tool returns an error result, never raises
            return _result("error", f"redeploy failed: {e}")

    return redeploy


def _result(status: str, value: Any) -> dict[str, Any]:
    text = value if isinstance(value, str) else json.dumps(value)
    return {"status": status, "content": [{"text": text}]}


__all__ = [
    "REDEPLOY_BUCKET",
    "REDEPLOY_TOOL",
    "REQUEST_PREFIX",
    "RESULT_PREFIX",
    "STACKS",
    "make_redeploy",
]
