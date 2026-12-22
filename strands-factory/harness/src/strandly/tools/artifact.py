"""The ``update_artifact`` tool: the agent keeps a live status page for the task it is working on.

Each call stores one new version of the session's artifact next to the session's snapshot
(``strandly.core.session_ids.artifact_version_key``) and lists it in the session's manifest, which
the dashboard reads. The tool writes only the session the agent was built for, and only while the
current turn runs in that same session. Built at depth 0, unscoped, for a named session.
"""

from __future__ import annotations

import json
import logging
from collections.abc import Callable
from datetime import datetime, timezone
from typing import Any

from strands import ToolContext, tool

from strandly.core.context import RUN_CONTEXT_STATE_KEY, RuntimeContext
from strandly.core.session_ids import (
    ARTIFACT_STEP_MAX_LEN,
    artifact_actions,
    artifact_manifest_key,
    artifact_progress,
    artifact_version_key,
    clean_session_title,
    store_session_id,
)

logger = logging.getLogger(__name__)

ARTIFACT_TOOL_NAME = "update_artifact"
ARTIFACT_HTML_MAX_BYTES = 256 * 1024
ARTIFACT_TITLE_MAX_LEN = 120
ARTIFACT_SUMMARY_MAX_LEN = 280
# The manifest lists the newest versions only; numbering keeps counting from ``latest``.
ARTIFACT_MANIFEST_MAX_VERSIONS = 100


def _result(status: str, text: str) -> dict[str, Any]:
    return {"status": status, "content": [{"text": text}]}


def _line(raw: Any, name: str, limit: int) -> str:
    try:
        text = clean_session_title(raw)
    except TypeError as exc:
        raise ValueError(f"{name} must be a string") from exc
    if not text or len(text) > limit:
        raise ValueError(f"{name} must be 1-{limit} characters")
    return text


def parse_manifest(raw: bytes | None) -> dict[str, Any]:
    """A stored manifest as ``{"latest": int, "versions": [...]}``; missing is an empty one.

    Raises ``ValueError`` for bytes that are not a manifest, so a writer never replaces it blindly.
    """
    if raw is None:
        return {"latest": 0, "versions": []}
    doc = json.loads(raw)
    latest = doc.get("latest") if isinstance(doc, dict) else None
    versions = doc.get("versions") if isinstance(doc, dict) else None
    if not isinstance(latest, int) or latest < 0 or not isinstance(versions, list):
        raise ValueError("not an artifact manifest")
    return {"latest": latest, "versions": [v for v in versions if isinstance(v, dict)]}


def make_artifact_tool(ctx: RuntimeContext, storage: Callable[[], Any]) -> Any:
    """Return the tool bound to ``ctx``'s session; ``storage`` yields the session store."""
    raw_id = ctx.session_id or ctx.session_key or ""
    bound = store_session_id(raw_id)

    @tool(name=ARTIFACT_TOOL_NAME, context=True)
    async def update_artifact(
        title: str,
        html: str,
        summary: str,
        tool_context: ToolContext,
        actions: list[dict[str, str]] | None = None,
        progress: dict[str, int] | None = None,
        step: str | None = None,
    ) -> dict[str, Any]:
        """Publish a new version of this task's artifact: a live status page the person watches.

        Use it for multi-step work or work that produces something (a port, a fix with a PR, an
        investigation, a report). Do not use it for quick questions or one-step answers; those
        stay in the chat. Create the artifact when you have a plan, then update it at meaningful
        milestones (a step finished or failed, a result, a decision needed), not after every tool
        call. Each call replaces the whole page with a new version, so always send the complete
        current state.

        Write it for the person, in the standard voice whatever your personality: lead with where
        things stand, then steps with their status, results and what needs them. The page is
        static HTML and CSS with inline SVG: no scripts, forms, external images, fonts or
        stylesheets (they are removed). Links do not open, so write a URL as text. Use the theme's
        CSS variables (``var(--bg)``, ``var(--surface)``, ``var(--text)``, ``var(--muted)``,
        ``var(--border)``, ``var(--accent)``, ``var(--mono)``, and ``var(--done)``,
        ``var(--failed)``, ``var(--running)``, ``var(--needs)`` with their ``-bg`` tints) so it
        follows light and dark mode.

        Args:
            title: The task's name, one line, at most 120 characters.
            html: The complete page body, at most 256 KB.
            summary: What changed in this version, one line, at most 280 characters, e.g.
                "Step 6 of 9 failed: out of disk".
            actions: Up to 4 buttons the portal shows next to the page, each
                ``{"id": "retry", "label": "Retry with more disk", "message": "..."}``; pressing
                one sends ``message`` to this conversation as the person. Offer the next choices
                the person can make; omit when there are none.
            progress: Steps done out of the plan's total, ``{"done": 5, "total": 9}``; omit
                when the work has no countable steps.
            step: What you are doing now, one line, at most 120 characters, e.g. "Retrying the
                release build"; omit when the task is finished or waiting on the person.
        """
        current = (tool_context.invocation_state or {}).get(RUN_CONTEXT_STATE_KEY)
        current_raw = None
        if isinstance(current, RuntimeContext):
            current_raw = current.session_id or current.session_key
        # Authority is the current turn's session; a cached agent must never write another one.
        if not raw_id or not current_raw or store_session_id(current_raw) != bound:
            return _result("error", "This run has no task session to keep an artifact for.")
        try:
            clean_title = _line(title, "title", ARTIFACT_TITLE_MAX_LEN)
            clean_summary = _line(summary, "summary", ARTIFACT_SUMMARY_MAX_LEN)
            clean_actions = artifact_actions(actions)
            clean_progress = artifact_progress(progress)
            clean_step = None if step is None else _line(step, "step", ARTIFACT_STEP_MAX_LEN)
            if not isinstance(html, str) or not html.strip():
                raise ValueError("html must be a non-empty string")
            body = html.encode("utf-8")
            if len(body) > ARTIFACT_HTML_MAX_BYTES:
                raise ValueError(
                    f"html is {len(body)} bytes; the limit is {ARTIFACT_HTML_MAX_BYTES}"
                )
        except ValueError as exc:
            return _result("error", f"Artifact not saved: {exc}.")

        logger.info("artifact update started (session_id=%s bytes=%d)", bound, len(body))
        try:
            store = storage()
            manifest = parse_manifest(await store.read(artifact_manifest_key(bound)))
            version = int(manifest["latest"]) + 1
            entry = {
                "version": version,
                "title": clean_title,
                "summary": clean_summary,
                "created_at": datetime.now(timezone.utc).isoformat(),
                "bytes": len(body),
                "actions": clean_actions,
            }
            if clean_progress is not None:
                entry["progress"] = clean_progress
            if clean_step is not None:
                entry["step"] = clean_step
            # The version's HTML lands before the manifest names it, so a reader never sees a gap.
            await store.write(artifact_version_key(bound, version), body)
            versions = [entry, *manifest["versions"]][:ARTIFACT_MANIFEST_MAX_VERSIONS]
            doc = {"latest": version, "versions": versions}
            await store.write(artifact_manifest_key(bound), json.dumps(doc).encode("utf-8"))
        except Exception:  # noqa: BLE001 - reported to the model; an artifact must not fail the run
            logger.warning("artifact update failed (session_id=%s)", bound, exc_info=True)
            return _result("error", "Could not save the artifact right now; carry on without it.")
        logger.info("artifact update completed (session_id=%s version=%d)", bound, version)
        return _result("success", f"Artifact updated to v{version}: {clean_summary}")

    return update_artifact
