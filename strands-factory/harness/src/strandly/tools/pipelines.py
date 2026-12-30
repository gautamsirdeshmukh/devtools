"""``factory_pipeline``: start and inspect the pipelines' runs, for the deployment's owner only.

The pipelines take a GitHub issue or pull request to a finished, reviewed result that the owner
approves in Slack. This tool calls the Pipelines API with the agent runtime's role (the API's
``agent`` role: start and read, never decide).
"""

from __future__ import annotations

import hashlib
import json
import re
from typing import Any

from strandly.core.config import (
    PIPELINES_API_URL,
    PIPELINES_OWNER_GITHUB,
    PIPELINES_OWNER_SLACK_USER,
    Config,
)
from strandly.core.context import TRIGGER_SOURCE_KEY, RuntimeContext, is_team_run

FACTORY_PIPELINE_TOOL = "factory_pipeline"
PIPELINES = ("implement", "port", "review-own", "review-others")
PORT_TARGETS = ("python", "typescript", "rust")


def pipelines_owner(config: Config, ctx: RuntimeContext) -> bool:
    """Whether this run is the owner's: their Slack DM, their bound portal/CLI person, or their
    GitHub mention. A scheduled or message-started run is the team's, never the owner's."""
    if is_team_run(ctx):
        return False
    slack_owner = config.get(PIPELINES_OWNER_SLACK_USER) or ""
    github_owner = (config.get(PIPELINES_OWNER_GITHUB) or "").lstrip("@").lower()
    if slack_owner and ctx.is_slack_dm and ctx.slack_user_id == slack_owner:
        return True
    person = ctx.person
    if github_owner and person is not None and person.github.lower() == github_owner:
        return True
    source = str((ctx.event or {}).get(TRIGGER_SOURCE_KEY) or "")
    return bool(github_owner) and source.lower() == f"github:@{github_owner}"


_COMMENT_RE = re.compile(r"/comments/(\d+)(?:/|$)")


def origin_of(ctx: RuntimeContext, repo: str, number: int) -> dict[str, Any] | None:
    """Where this run was asked for, from the run's own context (never from the model's
    arguments): its Slack thread, its portal session, or the GitHub item it was mentioned on.
    ``None`` lets the API decide."""
    event = ctx.event if isinstance(ctx.event, dict) else {}
    source = str(event.get(TRIGGER_SOURCE_KEY) or "")
    channel = ctx.slack_channel_id
    team = event.get("slackTeamId")
    if channel and isinstance(team, str) and team and ctx.session_id:
        return {
            "kind": "slack",
            "team": team,
            "channel": channel,
            "thread_ts": ctx.slack_thread_ts,
            "session_id": ctx.session_id,
        }
    if source.startswith("portal:") and ctx.session_id:
        return {"kind": "portal", "session_id": ctx.session_id}
    if source.startswith("github:"):
        match = _COMMENT_RE.search(str(event.get("triggerId") or ""))
        return {
            "kind": "github",
            "repo": repo,
            "number": number,
            "comment_id": int(match.group(1)) if match else None,
        }
    return None


def make_factory_pipeline(config: Config, ctx: RuntimeContext, client: Any | None = None) -> Any:
    """The ``factory_pipeline`` tool, bound to the Pipelines API URL in ``config``."""
    from strands import tool

    from strandly.ops.pipelines.api_client import PipelinesApiError, PipelinesClient

    api = client or PipelinesClient(
        config.get(PIPELINES_API_URL) or "", session=config.boto_session()
    )

    @tool(name=FACTORY_PIPELINE_TOOL)
    def factory_pipeline(
        action: str,
        pipeline: str = "",
        repo: str = "",
        number: int = 0,
        pull_request: bool = False,
        notes: str = "",
        port_target: str = "",
        run_id: str = "",
        seq: int = 0,
    ) -> dict[str, Any]:
        """Start a factory pipeline run, retry one that ended without a result, or report on runs.

        Args:
            action: "start", "retry", "status", "explain" or "packet".
            pipeline: start: implement, port, review-own or review-others.
            repo: start: the repository, owner/name.
            number: start: the issue or pull request number.
            pull_request: start: whether ``number`` is a pull request.
            notes: start: the owner's notes for the run, optional.
            port_target: start, port only: python, typescript or rust.
            run_id: status: one run (with its packets, and an epic's digest); empty lists recent runs.
                explain: the run to explain: its phase and step, what it waits on (jobs, the
                owner, dependencies), attempts and reuse, the worker's health, the last errors,
                and a plain-language summary.
                retry: the run to try again (failed, expired or discarded).
                packet: the run whose packet to show: what it asks, each question with its
                options, the recommendation and why, and which buttons decide it. Show it in at
                most 5 lines and point the owner to those buttons; you cannot decide it.
            seq: packet: which packet; 0 is the one waiting on the owner (else the latest).
        """
        if not pipelines_owner(config, ctx):
            return _result("error", "Only the owner can use factory pipelines.")
        try:
            if action == "status":
                return _result(
                    "success", api.get_run(run_id) if run_id else {"runs": api.list_runs(20)}
                )
            if action == "explain":
                if not run_id:
                    return _result("error", "explain needs the run_id of the run to explain.")
                return _result("success", api.explain_run(run_id))
            if action == "packet":
                if not run_id:
                    return _result("error", "packet needs the run_id of the run to show.")
                return _result("success", _packet(api, run_id, seq))
            if action == "retry":
                if not run_id:
                    return _result("error", "retry needs the run_id of the run to try again.")
                return _result("success", api.retry_run(run_id))
            if action != "start":
                return _result(
                    "error", 'action must be "start", "retry", "status", "explain" or "packet".'
                )
            if pipeline not in PIPELINES:
                return _result("error", f"pipeline must be one of {', '.join(PIPELINES)}.")
            if not repo or repo.count("/") != 1 or number <= 0:
                return _result("error", "start needs repo (owner/name) and a positive number.")
            if (pipeline == "port") != bool(port_target):
                return _result("error", "port_target is required for a port, and only for a port.")
            if port_target and port_target not in PORT_TARGETS:
                return _result("error", f"port_target must be one of {', '.join(PORT_TARGETS)}.")
            # A retried call in the same run reuses the request id, so the factory never starts it twice.
            request_id = (
                "agent-"
                + hashlib.sha256(
                    json.dumps(
                        [ctx.session_id, pipeline, repo.lower(), number, pull_request, port_target]
                    ).encode()
                ).hexdigest()
            )
            started = api.start_run(
                {
                    "pipeline": pipeline,
                    "subject": {"repo": repo, "number": number, "pull_request": pull_request},
                    "notes": notes or None,
                    "port_target": port_target or None,
                    "request_id": request_id,
                    "origin": origin_of(ctx, repo, number),
                }
            )
            return _result("success", started)
        except PipelinesApiError as e:
            return _result("error", str(e))
        except Exception as e:  # noqa: BLE001 — a tool returns an error result, never raises
            return _result("error", f"factory_pipeline failed: {e}")

    return factory_pipeline


def _packet(api: Any, run_id: str, seq: int) -> dict[str, Any]:
    """Packet ``seq`` of the run (0: the one waiting on the owner, else the latest), as its face."""
    from strandly.ops.pipelines.slack_blocks import packet_face

    if seq <= 0:
        run = api.get_run(run_id)
        waiting = (run.get("run") or {}).get("awaiting")
        packets = run.get("packets") or []
        seq = waiting if isinstance(waiting, int) else (packets[-1]["seq"] if packets else 0)
        if not seq:
            return {"run_id": run_id, "packet": None, "note": "This run has no packet yet."}
    return packet_face(api.get_packet(run_id, seq))


def _result(status: str, value: Any) -> dict[str, Any]:
    text = value if isinstance(value, str) else json.dumps(value, default=str)
    return {"status": status, "content": [{"text": text}]}


__all__ = ["FACTORY_PIPELINE_TOOL", "make_factory_pipeline", "origin_of", "pipelines_owner"]
