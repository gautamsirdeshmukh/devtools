"""``zoom_meeting``: send the meeting participant into a Zoom call, list calls, or end one.

A separate meetings service (its own stack) runs the participant: this tool only invokes its join
function with ``{"action": "join"|"list"|"leave", ...}``. The invitation link never reaches a log
or a reply. Owner only.
"""

from __future__ import annotations

import json
import re
import urllib.parse
from typing import Any

from strandly.core.config import Config
from strandly.core.context import RuntimeContext

MEETING_FUNCTION = "STRANDLY_MEETING_JOIN_FUNCTION"
MEETING_TOOL = "zoom_meeting"
_INSTANCE = re.compile(r"^i-[0-9a-f]{8,17}$")


def valid_invitation(link: str) -> bool:
    """An HTTPS Zoom meeting invitation (``https://<org>.zoom.us/j/<id>``), nothing else."""
    if not isinstance(link, str) or len(link) > 2048:
        return False
    url = urllib.parse.urlsplit(link)
    host = (url.hostname or "").lower()
    return (
        url.scheme == "https"
        and (host == "zoom.us" or host.endswith(".zoom.us"))
        and not (url.username or url.password or url.port)
        and re.fullmatch(r"/j/\d{9,11}/?", url.path) is not None
    )


def make_zoom_meeting(config: Config, ctx: RuntimeContext, lambda_client: Any | None = None) -> Any:
    from strands import tool

    from strandly.tools.pipelines import pipelines_owner

    function = config.get(MEETING_FUNCTION) or ""
    # The participant joins under the deployment's display name.
    name = config.get("STRANDLY_DISPLAY_NAME") or "Strandly"
    if lambda_client is None:
        session = config.boto_session()
        region = function.split(":")[3] if function.startswith("arn:") else None
        if session is not None:
            lambda_client = session.client("lambda", region_name=region)
        else:
            import boto3

            lambda_client = boto3.client("lambda", region_name=region)

    @tool(name=MEETING_TOOL)
    def zoom_meeting(action: str, invitation: str = "", instance: str = "") -> dict[str, Any]:
        """Join a Zoom call as the meeting participant, list running calls, or end one.

        Join when the owner sends a Zoom invitation link and asks you to join. It takes about three
        minutes and the host may have to admit it from the waiting room, so never claim it joined
        or spoke until the owner confirms. In the call it answers when someone says your name, takes
        notes, and looks up public GitHub repositories; it can't change anything. At most three run
        at once. Never repeat the invitation link or its passcode.

        Args:
            action: "join", "list" or "leave".
            invitation: join: the Zoom invitation link.
            instance: leave: the meeting id from list.
        """
        if not pipelines_owner(config, ctx):
            return _result("error", "Only the owner can send the meeting participant into a call.")
        if action == "join":
            if not valid_invitation(invitation):
                return _result("error", "Use an HTTPS Zoom invitation link ending in /j/<meeting ID>.")
            payload: dict[str, Any] = {"action": "join", "url": invitation, "name": name}
        elif action == "list":
            payload = {"action": "list"}
        elif action == "leave":
            if not _INSTANCE.match(instance):
                return _result("error", "instance must be a meeting id from list.")
            payload = {"action": "leave", "instance": instance}
        else:
            return _result("error", 'action must be "join", "list" or "leave".')
        try:
            response = lambda_client.invoke(FunctionName=function, Payload=json.dumps(payload).encode())
            result = json.loads(response["Payload"].read() or b"{}")
        except Exception as e:  # noqa: BLE001 — a tool returns an error result, never raises
            return _result("error", f"zoom_meeting failed: {type(e).__name__}")
        return _result("success" if result.get("ok") else "error", result)

    return zoom_meeting


def _result(status: str, value: Any) -> dict[str, Any]:
    text = value if isinstance(value, str) else json.dumps(value, default=str)
    return {"status": status, "content": [{"text": text}]}


__all__ = ["MEETING_FUNCTION", "MEETING_TOOL", "make_zoom_meeting", "valid_invitation"]
