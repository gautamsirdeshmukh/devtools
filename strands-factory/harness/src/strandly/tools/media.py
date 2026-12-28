"""``generate_image`` and ``send_file``: make an image, and deliver a sandbox file to Slack.

``generate_image`` calls a Bedrock image model and writes the PNG into the sandbox. ``send_file``
uploads a sandbox file into the Slack conversation this run serves (its own DM thread only), with
Slack's external upload flow. Both are opt-in: the image model is configured, and a file goes only
where ``use_slack`` may already post.
"""

from __future__ import annotations

import base64
import json
import posixpath
import urllib.parse
import urllib.request
import uuid
import zlib
from typing import Any

IMAGE_MODEL = "STRANDLY_IMAGE_MODEL"
IMAGE_REGION = "STRANDLY_IMAGE_REGION"
SEND_FILE_MAX_BYTES = 100 * 1024 * 1024
_PNG = b"\x89PNG\r\n\x1a\n"
SLACK_API = "https://slack.com/api"


def blank_sketch() -> str:
    """A 1024x1024 white PNG: with zero control strength the model draws from the prompt alone."""

    def chunk(kind: bytes, data: bytes) -> bytes:
        body = kind + data
        return (
            len(data).to_bytes(4, "big") + body + (zlib.crc32(body) & 0xFFFFFFFF).to_bytes(4, "big")
        )

    header = (1024).to_bytes(4, "big") * 2 + bytes([8, 2, 0, 0, 0])
    rows = b"".join(b"\x00" + b"\xff" * (1024 * 3) for _ in range(1024))
    png = _PNG + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")
    return base64.b64encode(png).decode()


def make_generate_image(sandbox: Any, model_id: str, bedrock: Any) -> Any:
    from strands import tool

    @tool(name="generate_image")
    async def generate_image(prompt: str) -> dict[str, Any]:
        """Generate an AI photo, illustration or artistic image and save it as a PNG in your workspace.

        For precise labelled diagrams or charts, draw them with Python and matplotlib instead. This
        only creates a file: call ``send_file`` afterwards to deliver it in Slack.

        Args:
            prompt: The subject, composition, lighting and style.
        """
        if not prompt.strip():
            return _result("error", "prompt is required.")
        try:
            response = bedrock.invoke_model(
                modelId=model_id,
                contentType="application/json",
                accept="application/json",
                body=json.dumps(
                    {
                        "prompt": prompt,
                        "image": blank_sketch(),
                        "control_strength": 0,
                        "output_format": "png",
                    }
                ),
            )
            result = json.loads(response["body"].read())
            images = result.get("images") or []
            if not images:
                return _result(
                    "error", f"Image generation returned no image: {result.get('finish_reasons')}"
                )
            data = base64.b64decode(images[0])
            if not data.startswith(_PNG):
                return _result("error", "Image generation returned an invalid PNG.")
            path = f"artifacts/image-{uuid.uuid4()}.png"
            await sandbox.write_file(path, data)
        except Exception as e:  # noqa: BLE001 — a tool returns an error result, never raises
            return _result("error", f"generate_image failed: {e}")
        return _result(
            "success",
            {
                "path": path,
                "contentType": "image/png",
                "size": len(data),
                "note": "Use send_file to deliver it.",
            },
        )

    return generate_image


def _slack_api(
    method: str, payload: dict[str, Any], token: str, *, form: bool = False
) -> dict[str, Any]:
    if form:
        data = urllib.parse.urlencode(payload).encode()
        content_type = "application/x-www-form-urlencoded"
    else:
        data = json.dumps(payload).encode()
        content_type = "application/json; charset=utf-8"
    request = urllib.request.Request(f"{SLACK_API}/{method}", data=data, method="POST")
    request.add_header("Authorization", f"Bearer {token}")
    request.add_header("Content-Type", content_type)
    with urllib.request.urlopen(request, timeout=30) as response:  # noqa: S310 — fixed slack.com host
        return json.loads(response.read().decode())


def _upload(url: str, data: bytes) -> None:
    if not url.startswith("https://files.slack.com/"):
        raise RuntimeError("Slack returned an unexpected upload URL")
    request = urllib.request.Request(url, data=data, method="POST")
    with urllib.request.urlopen(request, timeout=120) as response:  # noqa: S310 — Slack's own upload host
        if response.status != 200:
            raise RuntimeError(f"Slack upload failed (HTTP {response.status})")


def make_send_file(sandbox: Any, bot_token: str, channel: str, thread_ts: str | None) -> Any:
    """``send_file`` bound to the one conversation this run serves (its own Slack DM thread)."""
    from strands import tool

    @tool(name="send_file")
    async def send_file(path: str, title: str = "") -> dict[str, Any]:
        """Attach a finished workspace file (image, chart, PDF, video, document) to this Slack conversation.

        Create the file first (``generate_image``, or a script). Call once per file, then describe the
        files briefly in your reply.

        Args:
            path: The file's path in your workspace.
            title: The title Slack shows; defaults to the file name.
        """
        name = posixpath.basename(path.rstrip("/"))
        if not name or ".." in path.split("/"):
            return _result("error", "Choose a file inside your workspace.")
        try:
            data = await sandbox.read_file(path)
            if len(data) > SEND_FILE_MAX_BYTES:
                return _result(
                    "error", f"Files over {SEND_FILE_MAX_BYTES // (1024 * 1024)} MB can't be sent."
                )
            ticket = _slack_api(
                "files.getUploadURLExternal",
                {"filename": name, "length": len(data)},
                bot_token,
                form=True,
            )
            if not ticket.get("ok"):
                return _result("error", f"Slack refused the upload: {ticket.get('error')}")
            _upload(ticket["upload_url"], data)
            complete: dict[str, Any] = {
                "files": [{"id": ticket["file_id"], "title": title or name}],
                "channel_id": channel,
            }
            if thread_ts:
                complete["thread_ts"] = thread_ts
            done = _slack_api("files.completeUploadExternal", complete, bot_token)
            if not done.get("ok"):
                return _result("error", f"Slack didn't share the file: {done.get('error')}")
        except Exception as e:  # noqa: BLE001 — a tool returns an error result, never raises
            return _result("error", f"send_file failed: {e}")
        return _result("success", {"sent": name, "size": len(data)})

    return send_file


def _result(status: str, value: Any) -> dict[str, Any]:
    text = value if isinstance(value, str) else json.dumps(value)
    return {"status": status, "content": [{"text": text}]}


__all__ = ["IMAGE_MODEL", "IMAGE_REGION", "blank_sketch", "make_generate_image", "make_send_file"]
