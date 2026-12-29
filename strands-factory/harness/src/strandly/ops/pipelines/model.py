"""The shapes the edges accept, validated at the boundary, and how runs and packets are keyed.

They mirror ``pipelines/protocol`` (``inputs::StartRun``, ``inputs::OwnerDecision``,
``packet::Packet``): what is written here, the orchestrator deserializes.
"""

from __future__ import annotations

import hashlib
import json
import re
from datetime import datetime, timezone
from typing import Any

#: ``inputs::Pipeline``, serialized kebab-case.
PIPELINES = ("implement", "port", "review-own", "review-others")
#: Pipelines whose subject must be a pull request, and the one whose subject must be an issue.
PR_PIPELINES = frozenset({"review-own", "review-others"})
ISSUE_PIPELINES = frozenset({"implement"})
#: The languages a port run may target.
PORT_TARGETS = ("python", "typescript", "rust")
#: Pipelines that publish to a pull request and then watch it.
WATCHING_PIPELINES = frozenset({"implement", "port", "review-own"})

REPO_RE = re.compile(r"^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})/[A-Za-z0-9._-]{1,100}$")
REQUEST_ID_RE = re.compile(r"^[A-Za-z0-9._:-]{1,128}$")
#: A run started by a trigger (``r-``), or a unit run an epic started (``u-``).
RUN_ID_RE = re.compile(r"^[ru]-[0-9a-f]{32}$")
DIGEST_RE = re.compile(r"^[0-9a-f]{64}$")
NOTES_MAX = 4000


#: ``inputs::Origin`` kinds.
ORIGIN_KINDS = ("slack", "github", "portal", "desktop", "schedule")
SLACK_ID_RE = re.compile(r"^[A-Z0-9]{2,32}$")
SLACK_TS_RE = re.compile(r"^\d{6,12}\.\d{1,9}$")
SESSION_ID_RE = re.compile(r"^[A-Za-z0-9._:-]{1,256}$")
JOB_ID_RE = re.compile(r"^[A-Za-z0-9._:-]{1,128}$")


class InvalidRequest(ValueError):
    """A request the edges refuse: the message is safe to return to the caller."""


def now_iso(now: datetime | None = None) -> str:
    """UTC, second precision, ``Z``: sorts lexically in time order."""
    return (
        (now or datetime.now(timezone.utc)).astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    )


def run_id_for(dedup_key: str) -> str:
    """The run id of a trigger, derived from its dedup key so the same trigger is the same run.

    It is also the durable execution name (at most 64 of ``[a-zA-Z0-9-_]``).
    """
    return "r-" + hashlib.sha256(dedup_key.encode()).hexdigest()[:32]


def run_pk(run_id: str) -> str:
    return f"run#{run_id}"


def packet_sk(seq: int) -> str:
    return f"packet#{seq:010d}"


def notice_sk(seq: int) -> str:
    return f"notice#{seq:010d}"


#: The run milestones that wake the agent in the run's origin conversation (``inputs::Notice``).
NOTICES = ("plan_ready", "needs_you", "finished")


def canonical_json(value: Any) -> str:
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def digest(packet_json: str) -> str:
    """The packet's identity for decisions: the SHA-256 of the stored packet text."""
    return hashlib.sha256(packet_json.encode()).hexdigest()


def repo_name(value: Any) -> str:
    if not isinstance(value, str) or not REPO_RE.match(value):
        raise InvalidRequest("repo must be owner/repo")
    return value.lower()


def positive_int(value: Any, name: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < 1:
        raise InvalidRequest(f"{name} must be a positive integer")
    return value


def index(value: Any, name: str, size: int) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or not 0 <= value < size:
        raise InvalidRequest(f"{name} is out of range")
    return value


def notes_text(value: Any, *, required: bool) -> str | None:
    if value is None and not required:
        return None
    if not isinstance(value, str) or not value.strip():
        if required:
            raise InvalidRequest("notes are required")
        raise InvalidRequest("notes must be text")
    if len(value) > NOTES_MAX:
        raise InvalidRequest(f"notes must be at most {NOTES_MAX} characters")
    return value.strip()


def parse_origin(value: Any) -> dict[str, Any] | None:
    """A validated ``inputs::Origin``, or ``None``. Raises :class:`InvalidRequest`.

    Only the fields of its kind are kept, so nothing unvalidated reaches the run record.
    """
    if value is None:
        return None
    if not isinstance(value, dict) or value.get("kind") not in ORIGIN_KINDS:
        raise InvalidRequest(f"origin.kind must be one of {', '.join(ORIGIN_KINDS)}")
    kind = value["kind"]

    def text(name: str, pattern: re.Pattern[str], *, optional: bool = False) -> str | None:
        raw = value.get(name)
        if raw is None and optional:
            return None
        if not isinstance(raw, str) or not pattern.match(raw):
            raise InvalidRequest(f"origin.{name} is not valid")
        return raw

    if kind == "slack":
        return {
            "kind": kind,
            "team": text("team", SLACK_ID_RE),
            "channel": text("channel", SLACK_ID_RE),
            "thread_ts": text("thread_ts", SLACK_TS_RE, optional=True),
            "session_id": text("session_id", SESSION_ID_RE),
        }
    if kind == "github":
        comment = value.get("comment_id")
        return {
            "kind": kind,
            "repo": repo_name(value.get("repo")),
            "number": positive_int(value.get("number"), "origin.number"),
            "comment_id": None if comment is None else positive_int(comment, "origin.comment_id"),
        }
    if kind == "portal":
        return {"kind": kind, "session_id": text("session_id", SESSION_ID_RE)}
    if kind == "schedule":
        return {"kind": kind, "job_id": text("job_id", JOB_ID_RE)}
    return {"kind": kind}


def start_run(
    *,
    pipeline: Any,
    subject: Any,
    notes: Any,
    trigger: str,
    dedup_key: str,
    port_target: Any = None,
    origin: Any = None,
) -> dict[str, Any]:
    """A validated ``inputs::StartRun``. Raises :class:`InvalidRequest`."""
    if pipeline not in PIPELINES:
        raise InvalidRequest(f"pipeline must be one of {', '.join(PIPELINES)}")
    if not isinstance(subject, dict):
        raise InvalidRequest("subject must be {repo, number, pull_request}")
    pull_request = subject.get("pull_request")
    if not isinstance(pull_request, bool):
        raise InvalidRequest("subject.pull_request must be true or false")
    if pipeline in PR_PIPELINES and not pull_request:
        raise InvalidRequest(f"{pipeline} runs on a pull request")
    if pipeline in ISSUE_PIPELINES and pull_request:
        raise InvalidRequest(f"{pipeline} runs on an issue")
    if pipeline == "port" and port_target not in PORT_TARGETS:
        raise InvalidRequest(f"a port run needs port_target, one of {', '.join(PORT_TARGETS)}")
    if pipeline != "port" and port_target is not None:
        raise InvalidRequest("only a port run takes port_target")
    return {
        "run_id": run_id_for(dedup_key),
        "pipeline": pipeline,
        "subject": {
            "repo": repo_name(subject.get("repo")),
            "number": positive_int(subject.get("number"), "subject.number"),
            "pull_request": pull_request,
        },
        "notes": notes_text(notes, required=False),
        "trigger": trigger,
        "dedup_key": dedup_key,
        "port_target": port_target,
        "origin": parse_origin(origin),
    }


def owner_decision(body: dict[str, Any], packet: dict[str, Any], decided_by: str) -> dict[str, Any]:
    """An ``inputs::OwnerDecision`` from a decision request against ``packet``.

    ``items`` name needs-you entries and their choices by index into the packet the owner saw
    (bound by its digest), so the decision carries the exact ids and choice strings. A send-back
    with item choices may come without notes.
    """
    raw = body.get("decision")
    kind = raw.get("kind") if isinstance(raw, dict) else None
    raw_items = body.get("items", [])
    if kind in ("approve", "discard"):
        decision: dict[str, Any] = {"kind": kind}
    elif kind == "send_back" and isinstance(raw, dict):
        # Answers chosen one by one are a send-back of their own; notes are then optional.
        if raw_items and isinstance(raw_items, list) and not str(raw.get("notes") or "").strip():
            decision = {"kind": kind, "notes": ""}
        else:
            decision = {"kind": kind, "notes": notes_text(raw.get("notes"), required=True)}
    else:
        raise InvalidRequest("decision.kind must be approve, send_back or discard")
    needs_you = packet.get("needs_you") or []
    if not isinstance(raw_items, list) or len(raw_items) > len(needs_you):
        raise InvalidRequest("items must be a list of {item, choice}, one per needs-you item")
    items: list[dict[str, str]] = []
    seen: set[int] = set()
    for raw_item in raw_items:
        if not isinstance(raw_item, dict):
            raise InvalidRequest("items must be a list of {item, choice}")
        i = index(raw_item.get("item"), "item", len(needs_you))
        if i in seen:
            raise InvalidRequest("each needs-you item takes one choice")
        seen.add(i)
        entry = needs_you[i]
        choice = index(raw_item.get("choice"), "choice", len(entry.get("choices") or []))
        items.append({"id": entry["id"], "choice": entry["choices"][choice]})
    return {"decision": decision, "items": items, "decided_by": decided_by}


def wake_target(value: Any, origin: Any) -> dict[str, Any]:
    """A validated wake target for a run whose origin is ``origin``. Raises :class:`InvalidRequest`.

    A Slack origin is woken in exactly its own thread and session, and a portal origin in exactly its
    session: the target must match the run's recorded origin. Every other origin (GitHub, Desktop,
    a schedule, none) is woken in a thread the Slack head opened in the owner's DM: a DM channel
    (``D…``), the thread it posted, and a session of its own.
    """
    if not isinstance(value, dict):
        raise InvalidRequest("wake must be an object")
    kind = value.get("kind")
    origin = origin if isinstance(origin, dict) else {}
    if origin.get("kind") == "slack":
        expected = {k: origin.get(k) for k in ("team", "channel", "thread_ts", "session_id")}
        got = {k: value.get(k) for k in ("team", "channel", "thread_ts", "session_id")}
        if kind != "slack" or got != expected:
            raise InvalidRequest("a Slack origin is woken only in its own thread")
        return {"kind": "slack", **expected}
    if origin.get("kind") == "portal":
        if kind != "portal" or value.get("session_id") != origin.get("session_id"):
            raise InvalidRequest("a portal origin is woken only in its own session")
        return {"kind": "portal", "session_id": origin["session_id"]}
    if kind != "dm":
        raise InvalidRequest("this origin is woken in the owner's DM")
    channel, thread, team = value.get("channel"), value.get("thread_ts"), value.get("team")
    session = value.get("session_id")
    if not (isinstance(channel, str) and channel.startswith("D") and SLACK_ID_RE.match(channel)):
        raise InvalidRequest("wake.channel must be a DM channel")
    if not (isinstance(thread, str) and SLACK_TS_RE.match(thread)):
        raise InvalidRequest("wake.thread_ts is not valid")
    if not (isinstance(team, str) and SLACK_ID_RE.match(team)):
        raise InvalidRequest("wake.team is not valid")
    if not (isinstance(session, str) and SESSION_ID_RE.match(session)):
        raise InvalidRequest("wake.session_id is not valid")
    return {
        "kind": "dm",
        "team": team,
        "channel": channel,
        "thread_ts": thread,
        "session_id": session,
    }
