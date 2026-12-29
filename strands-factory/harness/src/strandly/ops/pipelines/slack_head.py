"""The Slack head of the pipelines: packet, digest and notice delivery, and the owner's decisions.

The Pipelines stack invokes the Slack head with only an address (``__strands_factory_packet``,
``__strands_factory_digest`` or ``__strands_factory_notice``); the packet and its decision token
come from the Pipelines API, which this Lambda reads with its relay role. Every button carries the
API's signed token, only the configured owner can act, and the API lets the first decision win.

Slack must hear back within three seconds of a click. Opening a modal happens inline; recording a
decision is queued as an asynchronous re-invocation that carries Slack's original signed request,
which is verified again before anything is decided.
"""

from __future__ import annotations

import json
import re
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass, field
from typing import Any

from strandly.ops.pipelines.api_client import PipelinesClient, token_route

PACKET_JOB = "__strands_factory_packet"
DIGEST_JOB = "__strands_factory_digest"
NOTICE_JOB = "__strands_factory_notice"
WAKE_JOB = "__strands_factory_wake"
DECISION_JOB = "__strands_factory_decision"

APPROVE = "strands_factory_approve"
SEND_BACK = "strands_factory_send_back"
DISCARD = "strands_factory_discard"
DETAILS = "strands_factory_details"
PORTAL = "strands_factory_portal"
ITEM_BLOCK = "strands_factory_item_"
DECISION_BLOCK = "strands_factory_decision"
NOTES_BLOCK = "strands_factory_notes"

BUTTON_VALUE_LIMIT = 2000
METADATA_LIMIT = 3000
TEXT_LIMIT = 3000
LINE_LIMIT = 300
FACE_NEEDS_YOU = 5
MODAL_BLOCKS = 100
RADIO_OPTIONS = 10
URL_LIMIT = 3000
NOTES_LIMIT = 3000
NOTES_MAX = 4000
#: Slack invalidates a click's trigger_id three seconds after the click.
TRIGGER_SECONDS = 2.8

VERDICTS = {
    "ready": "Ready",
    "needs_decision": "Needs your decision",
    "stopped": "Stopped",
    "review_ready": "Review ready",
}
PIPELINE_LABELS = {
    "implement": "Implement",
    "port": "Port",
    "review-own": "Own PR to merge-ready",
    "review-others": "Review draft",
}
NEEDS = {
    "dispute": "Dispute",
    "open_question": "Open question",
    "unverified_risk": "Unverified risk",
    "stuck": "Stuck",
    "parity_gap": "Parity gap",
}
TIERS = {"red": ":red_circle:", "yellow": ":large_yellow_circle:", "white": ":white_circle:"}
OUTCOMES = {"approve": "Approved", "send_back": "Sent back", "discard": "Discarded"}
UNIT_STATES = {
    "waiting": ":hourglass_flowing_sand: waiting",
    "running": ":gear: running",
    "published": ":white_check_mark: published",
    "discarded": ":wastebasket: discarded",
    "expired": ":alarm_clock: expired",
    "failed": ":x: failed",
    "blocked": ":no_entry: blocked",
}
_HTTPS_URL = re.compile(r"^https://[^\s<>|]+$")
_WORKER = re.compile(r"^[A-Za-z0-9_-]{1,64}$")
_SLACK_USER = re.compile(r"^[UW][A-Z0-9]{1,20}$")

Card = dict[str, Any]


# ---------------------------------------------------------------------------------------------
# Text helpers. Packet text is agent-written: neutralize mentions and link syntax before mrkdwn.


def sanitize(text: str) -> str:
    return re.sub(r"<([#@!])", "<\u200b\\1", text)


def md(text: str) -> str:
    return sanitize(text).replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def one_line(text: str) -> str:
    return re.sub(r"\s+", " ", text).strip()


def truncate(text: str, limit: int) -> str:
    if len(text) <= limit:
        return text
    cut = re.sub(r"&[a-z]{0,4}$", "", text[: limit - 1])
    return f"{cut}…"


def _bounded(value: str, limit: int, name: str) -> str:
    if len(value) > limit:
        raise ValueError(f"The {name} exceeds Slack's {limit}-character limit.")
    return value


def plain(text: str, limit: int = 75) -> dict[str, str]:
    return {"type": "plain_text", "text": truncate(sanitize(text), limit)}


def section(text: str) -> dict[str, Any]:
    return {
        "type": "section",
        "text": {"type": "mrkdwn", "text": truncate(text, TEXT_LIMIT), "verbatim": True},
    }


def context(text: str) -> dict[str, Any]:
    return {
        "type": "context",
        "elements": [{"type": "mrkdwn", "text": truncate(text, TEXT_LIMIT), "verbatim": True}],
    }


def _option(text: str, value: str) -> dict[str, Any]:
    return {"text": plain(one_line(text), 75), "value": value}


def _link(subject: Mapping[str, Any]) -> str:
    reference = f"{subject['repo']}#{subject['number']}"
    url = str(subject.get("url") or "")
    return f"<{url}|{md(reference)}>" if _HTTPS_URL.match(url) else md(reference)


def _list(title: str, lines: Sequence[str], *, escape: bool = True) -> dict[str, Any] | None:
    if not lines:
        return None
    header = f"*{title}*"
    rendered: list[str] = []
    for index, line in enumerate(lines):
        bullet = "• " + (
            md(truncate(one_line(line), LINE_LIMIT)) if escape else truncate(line, LINE_LIMIT)
        )
        rest = len(lines) - index - 1
        if (
            len("\n".join([header, *rendered, bullet, *([f"+{rest} more"] if rest else [])]))
            > TEXT_LIMIT
        ):
            rendered.append(f"+{len(lines) - index} more")
            break
        rendered.append(bullet)
    return section("\n".join([header, *rendered]))


# ---------------------------------------------------------------------------------------------
# Rendering


def _heading(packet: Mapping[str, Any]) -> list[dict[str, Any]]:
    subject = packet["subject"]
    return [
        section(f"*{VERDICTS[packet['verdict']]}*: {md(one_line(packet['headline']))}"),
        context(
            f"{PIPELINE_LABELS[packet['pipeline']]} · {_link(subject)} {md(one_line(subject.get('title', '')))}"
        ),
    ]


def _needs_you(packet: Mapping[str, Any]) -> list[dict[str, Any]]:
    items = packet.get("needs_you") or []
    if not items:
        return []
    lines = [
        f"• *{NEEDS[item['kind']]}*: {md(truncate(one_line(item['summary']), LINE_LIMIT))}"
        for item in items[:FACE_NEEDS_YOU]
    ]
    if len(items) > FACE_NEEDS_YOU:
        lines.append(f"+{len(items) - FACE_NEEDS_YOU} more")
    return [section("*Needs you*\n" + "\n".join(lines))]


def _review_words(packet: Mapping[str, Any]) -> str:
    for effect in packet.get("on_approve") or []:
        if effect.get("kind") == "post_review":
            event = (effect.get("review") or {}).get("event")
            return {
                "approve": "an approving review",
                "request_changes": "a review requesting changes",
                "comment": "a review comment",
            }.get(str(event), "a review")
    return "a review"


def _targets(targets: list[str]) -> str:
    unique = list(dict.fromkeys(targets))
    return (
        f"{', '.join(unique[:3])} and {len(unique) - 3} more"
        if len(unique) > 3
        else ", ".join(unique)
    )


def approve_summary(packet: Mapping[str, Any]) -> str:
    """Plain words for every effect Approve publishes, so the owner never approves blind."""
    groups: dict[str, list[str]] = {}
    for effect in packet.get("on_approve") or []:
        kind = effect.get("kind", "")
        if kind == "file_issue":
            target = (effect.get("issue") or {}).get("repo", "")
        elif "number" in effect:
            target = f"{effect.get('repo')}#{effect.get('number')}"
        else:
            target = str(effect.get("repo", ""))
        groups.setdefault(kind, []).append(target)
    verbs: list[tuple[str, Callable[[int], str]]] = [
        ("open_pull_request", lambda n: "opens a PR on" if n == 1 else f"opens {n} PRs on"),
        ("push_branch", lambda n: f"pushes {n} {'branch' if n == 1 else 'branches'} to"),
        (
            "post_review",
            lambda n: f"posts {_review_words(packet)} on" if n == 1 else f"posts {n} reviews on",
        ),
        (
            "reply_to_thread",
            lambda n: f"replies to {n} review {'thread' if n == 1 else 'threads'} on",
        ),
        ("comment", lambda n: f"posts {n} {'comment' if n == 1 else 'comments'} on"),
        ("file_issue", lambda n: f"files {n} {'issue' if n == 1 else 'issues'} on"),
    ]
    phrases = [
        f"{verb(len(groups[kind]))} {md(_targets(groups[kind]))}"
        for kind, verb in verbs
        if kind in groups
    ]
    if not phrases:
        return "Approve publishes nothing."
    joined = phrases[0] if len(phrases) == 1 else f"{', '.join(phrases[:-1])} and {phrases[-1]}"
    return f"Approve {joined}."


def _fallback(packet: Mapping[str, Any]) -> str:
    subject = packet["subject"]
    return sanitize(
        truncate(
            f"{VERDICTS[packet['verdict']]}: {one_line(packet['headline'])} ({subject['repo']}#{subject['number']})",
            TEXT_LIMIT,
        )
    )


def packet_message(record: Mapping[str, Any], token: str) -> Card:
    """The packet's face, posted to the owner's DM; every button carries the API's token."""
    packet = record["packet"]
    value = _bounded(token, BUTTON_VALUE_LIMIT, "factory token")
    approves = approve_summary(packet)

    def button(action_id: str, text: str, **extra: Any) -> dict[str, Any]:
        return {
            "type": "button",
            "action_id": action_id,
            "text": plain(text),
            "value": value,
            **extra,
        }

    elements = [
        button(
            APPROVE,
            "Approve",
            style="primary",
            confirm={
                "title": plain("Approve this packet?"),
                "text": plain(approves, 300),
                "confirm": plain("Approve"),
                "deny": plain("Go back"),
            },
        ),
        button(SEND_BACK, "Send back"),
        button(
            DISCARD,
            "Discard",
            style="danger",
            confirm={
                "title": plain("Discard this packet?"),
                "text": plain("Discard publishes nothing."),
                "confirm": plain("Discard"),
                "deny": plain("Go back"),
            },
        ),
        button(DETAILS, "Details"),
    ]
    portal = record.get("portal_url")
    if isinstance(portal, str) and len(portal) <= URL_LIMIT:
        elements.append(
            {"type": "button", "action_id": PORTAL, "text": plain("Open in portal"), "url": portal}
        )
    return {
        "text": _fallback(packet),
        "blocks": [
            *_heading(packet),
            *_needs_you(packet),
            context(approves),
            {"type": "actions", "elements": elements},
        ],
    }


def digest_message(digest: Mapping[str, Any]) -> Card:
    """The one message an epic keeps up to date; each unit's packet goes in its thread."""
    subject = digest["subject"]
    reference = f"{subject['repo']}#{subject['number']}"
    units = []
    for unit in digest.get("units") or []:
        status = unit["status"]
        why = f" ({md(one_line(status['reason']))})" if status.get("reason") else ""
        waits = (
            f" after {md(', '.join(unit['depends_on']))}"
            if status["state"] == "waiting" and unit.get("depends_on")
            else ""
        )
        units.append(
            f"{UNIT_STATES[status['state']]}{waits}{why} · *{md(one_line(unit['id']))}* {md(one_line(unit['title']))}"
        )
    blocks = [
        section(f"*Epic*: {md(one_line(digest['headline']))}"),
        context(f"Implement · {_link(subject)} {md(one_line(subject.get('title', '')))}"),
        section(md(truncate(one_line(digest.get("summary") or ""), LINE_LIMIT))),
        _list("Units", units, escape=False),
        _list("Out of scope", digest.get("out_of_scope") or []),
        context("Each unit posts its packet in this thread; approve each on its own."),
    ]
    return {
        "text": sanitize(
            truncate(f"Epic: {one_line(digest['headline'])} ({reference})", TEXT_LIMIT)
        ),
        "blocks": [b for b in blocks if b is not None],
    }


def _decider(value: str) -> str:
    source, _, ident = value.partition(":")
    if source == "slack" and _SLACK_USER.match(ident):
        return f"<@{ident}>"
    if source == "portal" and ident:
        return f"{md(ident)} in the portal"
    if source == "iam" and ident:
        return f"{md(ident)} (IAM)"
    return md(value)


def _decision_text(decision: Mapping[str, Any]) -> str:
    return f"{OUTCOMES[decision['decision']['kind']]} by {_decider(str(decision.get('decided_by', '')))}"


def decided_message(packet: Mapping[str, Any], outcome: Mapping[str, Any]) -> Card:
    """The face without buttons, plus who decided or why the packet no longer takes a decision."""
    if outcome["status"] == "not_waiting":
        line = "The run is no longer waiting on this packet."
    elif outcome["status"] == "accepted":
        line = f"{_decision_text(outcome['decision'])}."
    else:
        text = _decision_text(outcome["decision"])
        line = f"Already decided: {text[:1].lower()}{text[1:]}."
    return {
        "text": f"{_fallback(packet)}\n{line}",
        "blocks": [*_heading(packet), *_needs_you(packet), context(line)],
    }


def _metadata(token: str, channel: str, ts: str) -> str:
    return _bounded(
        json.dumps({"token": token, "channel": channel, "ts": ts}), METADATA_LIMIT, "modal metadata"
    )


def _notes_input(optional: bool, label: str, hint: str | None = None) -> dict[str, Any]:
    block: dict[str, Any] = {
        "type": "input",
        "block_id": NOTES_BLOCK,
        "optional": optional,
        "label": plain(label),
        "element": {
            "type": "plain_text_input",
            "action_id": "notes",
            "multiline": True,
            "max_length": NOTES_LIMIT,
        },
    }
    if hint:
        block["hint"] = plain(hint)
    return block


def send_back_modal(token: str, channel: str, ts: str) -> dict[str, Any]:
    return {
        "type": "modal",
        "callback_id": SEND_BACK,
        "private_metadata": _metadata(token, channel, ts),
        "title": plain("Send back"),
        "submit": plain("Send back"),
        "close": plain("Cancel"),
        "blocks": [_notes_input(False, "What should change?")],
    }


def details_modal(packet: Mapping[str, Any], token: str, channel: str, ts: str) -> dict[str, Any]:
    details = packet.get("details") or {}
    findings = [
        f"{TIERS[f['tier']]} {md(one_line(f['title']))} ({f['status']})"
        for f in details.get("findings") or []
    ]
    blocks: list[dict[str, Any]] = [
        b
        for b in (
            *_heading(packet),
            context(approve_summary(packet)),
            _list("Changes", details.get("changes") or []),
            _list("Checks", details.get("checks") or []),
            _list("Findings", findings, escape=False),
        )
        if b is not None
    ]
    closing = [
        {
            "type": "input",
            "block_id": DECISION_BLOCK,
            "label": plain("Decision"),
            "element": {
                "type": "radio_buttons",
                "action_id": "decision",
                "options": [
                    _option("Approve", "approve"),
                    _option("Send back", "send_back"),
                    _option("Discard", "discard"),
                ],
            },
        },
        _notes_input(True, "Notes", "Required for Send back; not sent with Approve or Discard."),
    ]
    room = MODAL_BLOCKS - len(blocks) - len(closing) - 1
    used = shown = 0
    items = packet.get("needs_you") or []
    for index, item in enumerate(items):
        choices = list(item.get("choices") or [])[:RADIO_OPTIONS]
        item_blocks: list[dict[str, Any]] = [
            section(
                f"*{NEEDS[item['kind']]}: {md(one_line(item['summary']))}*\n{md(item.get('detail') or '')}"
            )
        ]
        if choices:
            item_blocks.append(
                {
                    "type": "input",
                    "block_id": f"{ITEM_BLOCK}{index}",
                    "optional": True,
                    "label": plain("Your choice"),
                    "element": {
                        "type": "radio_buttons",
                        "action_id": "choice",
                        "options": [_option(choice, str(at)) for at, choice in enumerate(choices)],
                    },
                }
            )
        if len(item.get("choices") or []) > RADIO_OPTIONS:
            item_blocks.append(
                context(f"{len(item['choices']) - RADIO_OPTIONS} more choices are not shown here.")
            )
        if used + len(item_blocks) > room:
            break
        blocks.extend(item_blocks)
        used += len(item_blocks)
        shown += 1
    if shown < len(items):
        blocks.append(context(f"{len(items) - shown} more items are not shown here."))
    return {
        "type": "modal",
        "callback_id": DETAILS,
        "private_metadata": _metadata(token, channel, ts),
        "title": plain("Packet details"),
        "submit": plain("Submit"),
        "close": plain("Cancel"),
        "blocks": [*blocks, *closing],
    }


def notice_text(job: Mapping[str, Any]) -> str:
    """The owner DM for a worker notice. The text is written here; the job only picks which one."""
    worker = job["worker"]
    if job["kind"] == "worker_online":
        return (
            f"Pipelines worker `{worker}` is back online. Paused desktop jobs resume on their own."
        )
    if job["reason"] == "never_seen":
        return (
            f"Pipelines worker `{worker}` has never reported in. "
            "Start its service on the worker host (see the worker install notes)."
        )
    why = (
        "desktop jobs are waiting unclaimed"
        if job["reason"] == "unclaimed_jobs"
        else "its heartbeat stopped"
    )
    return (
        f"Pipelines worker `{worker}` is offline ({why}). "
        "Its host credentials have likely expired: renew them on the worker host."
    )


# ---------------------------------------------------------------------------------------------
# Interactions


def is_factory_interaction(payload: Any) -> bool:
    if not isinstance(payload, dict):
        return False

    def factory(value: Any) -> bool:
        return isinstance(value, str) and value.startswith("strands_factory_")

    if payload.get("type") == "block_actions":
        return any(
            factory(a.get("action_id")) for a in payload.get("actions") or [] if isinstance(a, dict)
        )
    if payload.get("type") == "view_submission":
        return factory((payload.get("view") or {}).get("callback_id"))
    return False


class Unauthorized(Exception):
    """The interaction isn't the owner's, or isn't a well-formed factory interaction."""


@dataclass(frozen=True)
class Target:
    user: str
    token: str
    channel: str
    ts: str
    run_id: str
    seq: int


@dataclass(frozen=True)
class Interaction:
    kind: str  # portal | invalid | open | decide
    target: Target | None = None
    view: str = ""
    trigger_id: str = ""
    modal: bool = False
    decision: dict[str, Any] = field(default_factory=dict)
    items: list[dict[str, int]] = field(default_factory=list)
    errors: dict[str, str] = field(default_factory=dict)


def _text(value: Any, limit: int) -> str:
    if not isinstance(value, str) or not value or len(value) > limit:
        raise Unauthorized("malformed interaction")
    return value


def _target(user: str, token: Any, channel: Any, ts: Any) -> Target:
    token = _text(token, BUTTON_VALUE_LIMIT)
    try:
        run_id, seq = token_route(token)
    except (ValueError, json.JSONDecodeError) as e:
        raise Unauthorized(str(e)) from e
    return Target(user, token, _text(channel, 128), _text(ts, 128), run_id, seq)


def parse_interaction(payload: Mapping[str, Any], owner: str) -> Interaction:
    """Call only after Slack signature verification. Only ``owner`` can act on a packet."""
    user = (
        ((payload.get("user") or {}).get("id")) if isinstance(payload.get("user"), dict) else None
    )
    if not owner or user != owner:
        raise Unauthorized("Only the configured owner can decide factory packets.")
    if payload.get("type") == "block_actions":
        actions = payload.get("actions") or []
        if len(actions) != 1 or not isinstance(actions[0], dict):
            raise Unauthorized("malformed interaction")
        action_id = actions[0].get("action_id")
        if action_id == PORTAL:
            return Interaction("portal")
        if action_id not in (APPROVE, SEND_BACK, DISCARD, DETAILS):
            raise Unauthorized("unknown factory action")
        container = payload.get("container") or {}
        target = _target(
            user, actions[0].get("value"), container.get("channel_id"), container.get("message_ts")
        )
        if action_id in (DETAILS, SEND_BACK):
            return Interaction(
                "open",
                target,
                view="details" if action_id == DETAILS else "send_back",
                trigger_id=_text(payload.get("trigger_id"), 256),
            )
        return Interaction(
            "decide", target, decision={"kind": "approve" if action_id == APPROVE else "discard"}
        )
    if payload.get("type") != "view_submission":
        raise Unauthorized("malformed interaction")
    view = payload.get("view") or {}
    callback = view.get("callback_id")
    if callback not in (SEND_BACK, DETAILS):
        raise Unauthorized("unknown factory view")
    try:
        meta = json.loads(_text(view.get("private_metadata"), METADATA_LIMIT))
    except json.JSONDecodeError as e:
        raise Unauthorized("malformed metadata") from e
    if not isinstance(meta, dict) or set(meta) != {"token", "channel", "ts"}:
        raise Unauthorized("malformed metadata")
    target = _target(user, meta["token"], meta["channel"], meta["ts"])
    values = ((view.get("state") or {}).get("values")) or {}
    notes = str(((values.get(NOTES_BLOCK) or {}).get("notes") or {}).get("value") or "").strip()
    if callback == SEND_BACK:
        kind: str | None = "send_back"
    else:
        selected = ((values.get(DECISION_BLOCK) or {}).get("decision") or {}).get(
            "selected_option"
        ) or {}
        kind = selected.get("value") if selected.get("value") in OUTCOMES else None
    errors: dict[str, str] = {}
    if not kind:
        errors[DECISION_BLOCK] = "Choose a decision."
    elif kind == "send_back" and not notes:
        errors[NOTES_BLOCK] = "Add notes so the factory knows what to change."
    elif kind != "send_back" and notes:
        errors[NOTES_BLOCK] = "Notes are sent only with Send back. Clear them or choose Send back."
    if len(notes) > NOTES_MAX:
        errors[NOTES_BLOCK] = f"Keep notes to at most {NOTES_MAX} characters."
    if errors:
        return Interaction("invalid", errors=errors)
    items: list[dict[str, int]] = []
    for block, inputs in values.items():
        match = re.fullmatch(rf"{ITEM_BLOCK}(\d+)", block)
        choice = ((inputs or {}).get("choice") or {}).get("selected_option") or {}
        if match and choice.get("value") is not None:
            if not re.fullmatch(r"\d+", str(choice["value"])):
                raise Unauthorized("Invalid factory item choice.")
            items.append({"item": int(match.group(1)), "choice": int(choice["value"])})
    items.sort(key=lambda i: i["item"])
    decision = {"kind": "send_back", "notes": notes} if kind == "send_back" else {"kind": kind}
    return Interaction("decide", target, modal=True, decision=decision, items=items)


class SlackApi:
    """The few Slack Web API calls the head makes (the network seam tests replace)."""

    def __init__(
        self, token: str, post: Callable[[str, dict[str, Any], str], dict[str, Any]]
    ) -> None:
        self._token, self._post = token, post

    def call(self, method: str, payload: dict[str, Any]) -> dict[str, Any]:
        result = self._post(method, payload, self._token)
        if not result.get("ok"):
            raise RuntimeError(f"Slack {method} failed: {result.get('error', 'unknown error')}")
        return result


NOTICE_HEADLINES = {
    "plan_ready": "plan ready",
    "needs_you": "needs you",
    "finished": "finished",
    "stalled": "stalled: no progress for 2 hours",
}
FACTS_LIMIT = 2000


def wake_prompt(notice: Mapping[str, Any]) -> str:
    """The agent's turn for a milestone: what happened, from the factory's record, and what to do."""
    subject = notice.get("subject") or {}
    item = f"{subject.get('repo')}#{subject.get('number')}"
    facts = json.dumps(notice.get("facts") or {}, sort_keys=True)[:FACTS_LIMIT]
    event = NOTICE_HEADLINES.get(str(notice.get("notice")), str(notice.get("notice")))
    return (
        "[Factory pipeline update: from the factory, not a message from the owner]\n"
        f"Run {notice.get('run_id')} ({notice.get('pipeline')} on {item}): {event}.\n"
        f"Facts: {facts}\n"
        "Tell the owner in this conversation, in a few lines and your own voice: what happened and "
        "what, if anything, they need to do. Approvals happen on the packet's buttons, not here. "
        "Use factory_pipeline explain for details before claiming anything beyond these facts."
    )


class SlackHead:
    """Delivery and decisions, given the owner's Slack user, Slack and the Pipelines API."""

    def __init__(
        self,
        *,
        owner: str,
        slack: SlackApi,
        api: PipelinesClient,
        wake_agent: Callable[[str, str, dict[str, Any]], Any] | None = None,
    ) -> None:
        if not owner:
            raise ValueError("the Slack head needs the owner's Slack user id")
        self._owner, self._slack, self._api = owner, slack, api
        # Dispatches one agent turn: (session_id, prompt, context keys).
        self._wake_agent = wake_agent

    # ---- delivery -------------------------------------------------------------------------------

    def deliver_packet(self, job: Mapping[str, Any]) -> str:
        run_id, seq = job.get("run_id"), job.get("seq")
        if set(job) != {"run_id", "seq"} or not isinstance(run_id, str) or not isinstance(seq, int):
            raise ValueError("malformed packet job")
        record = self._api.get_packet(run_id, seq)
        if record.get("run_id") != run_id or record.get("seq") != seq:
            raise RuntimeError("The factory returned a different packet.")
        if record.get("delivery") or record.get("state") == "decided":
            return "already_delivered"
        token = record.get("token")
        if not token:
            raise RuntimeError("The factory returned this packet without a decision token.")
        card = packet_message(record, token)
        epic = record["packet"].get("thread")
        if epic:
            digest = self._api.get_digest(epic)
            where = digest.get("delivery")
            if not where:
                # The digest is written first; fail so the factory's delivery retries.
                raise RuntimeError(f"The digest of epic {epic} isn't posted yet.")
            posted = self._slack.call(
                "chat.postMessage", {"channel": where["channel"], "thread_ts": where["ts"], **card}
            )
            self._api.record_delivery(run_id, seq, where["channel"], posted["ts"])
            return "delivered"
        posted = self._slack.call("chat.postMessage", {"channel": self._owner, **card})
        self._api.record_delivery(run_id, seq, posted["channel"], posted["ts"])
        return "delivered"

    def deliver_digest(self, job: Mapping[str, Any]) -> str:
        run_id = job.get("run_id")
        if set(job) != {"run_id", "version"} or not isinstance(run_id, str):
            raise ValueError("malformed digest job")
        record = self._api.get_digest(run_id)
        digest = record.get("digest") or {}
        if record.get("run_id") != run_id or digest.get("run_id") != run_id:
            raise RuntimeError("The factory returned a different digest.")
        card = digest_message(digest)
        where = record.get("delivery")
        if where:
            self._slack.call(
                "chat.update", {"channel": where["channel"], "ts": where["ts"], **card}
            )
            return "updated"
        posted = self._slack.call("chat.postMessage", {"channel": self._owner, **card})
        self._api.record_digest_delivery(run_id, posted["channel"], posted["ts"])
        return "delivered"

    def deliver_notice(self, job: Mapping[str, Any]) -> str:
        if (
            set(job) != {"kind", "worker", "reason", "since"}
            or job.get("kind") not in ("worker_offline", "worker_online")
            or job.get("reason") not in ("never_seen", "heartbeat", "unclaimed_jobs", "recovered")
            or not isinstance(job.get("worker"), str)
            or not _WORKER.match(job["worker"])
        ):
            raise ValueError("malformed notice job")
        self._slack.call("chat.postMessage", {"channel": self._owner, "text": notice_text(job)})
        return "delivered"

    def deliver_wake(self, job: Mapping[str, Any]) -> str:
        """Wake the agent in the run's origin conversation for one milestone, once.

        The notice, its run's origin and any wake target already recorded come from the Pipelines
        API, never from the invocation. A Slack or portal origin is woken in that exact thread or
        session; any other origin in a new thread this posts in the owner's DM. The target is
        recorded before the agent is woken, so a retry wakes the same place and posts no second
        thread; the API refuses a target that doesn't match the run's origin.
        """
        run_id, seq = job.get("run_id"), job.get("seq")
        if set(job) != {"run_id", "seq"} or not isinstance(run_id, str) or not isinstance(seq, int):
            raise ValueError("malformed wake job")
        if self._wake_agent is None:
            raise RuntimeError("this Slack head can't wake the agent")
        notice = self._api.get_notice(run_id, seq)
        if notice.get("run_id") != run_id or notice.get("seq") != seq:
            raise RuntimeError("The factory returned a different notice.")
        if notice.get("woken"):
            return "already_woken"
        wake = notice.get("wake") or self._claim(notice)
        context: dict[str, Any] = {
            "triggerSource": f"pipeline:{run_id}:{notice.get('notice')}",
            "triggerId": f"notice:{run_id}:{seq}",
            "pipelineNotice": {"run_id": run_id, "seq": seq},
        }
        if wake["kind"] in ("slack", "dm"):
            context.update(
                {
                    "slackTeamId": wake["team"],
                    "slackChannelId": wake["channel"],
                    "slackUserId": self._owner,
                    "slackThreadTs": wake["thread_ts"],
                }
            )
        self._wake_agent(wake["session_id"], wake_prompt(notice), context)
        self._api.record_woken(run_id, seq)
        return "woken"

    def _claim(self, notice: Mapping[str, Any]) -> dict[str, Any]:
        origin = notice.get("origin") or {}
        if origin.get("kind") == "slack":
            wake = {
                "kind": "slack",
                **{k: origin.get(k) for k in ("team", "channel", "thread_ts", "session_id")},
            }
        elif origin.get("kind") == "portal":
            wake = {"kind": "portal", "session_id": origin.get("session_id")}
        else:
            subject = notice.get("subject") or {}
            item = f"{subject.get('repo')}#{subject.get('number')}"
            event = NOTICE_HEADLINES.get(str(notice.get("notice")), "update")
            posted = self._slack.call(
                "chat.postMessage",
                {"channel": self._owner, "text": f"Pipeline update ({event}): {sanitize(item)}"},
            )
            team = self._slack.call("auth.test", {}).get("team_id")
            wake = {
                "kind": "dm",
                "team": team,
                "channel": posted["channel"],
                "thread_ts": posted["ts"],
                "session_id": f"pipeline-{notice['run_id']}",
            }
        claimed = self._api.claim_wake(notice["run_id"], notice["seq"], wake)
        return claimed["wake"]

    # ---- interactions ---------------------------------------------------------------------------

    def interact(
        self, payload: Mapping[str, Any], queue: Callable[[], None]
    ) -> tuple[int, dict[str, Any]]:
        """Answer Slack within three seconds. ``queue`` schedules the decision asynchronously."""
        try:
            action = parse_interaction(payload, self._owner)
        except Unauthorized:
            return 403, {"error": "invalid factory interaction or unauthorized owner"}
        if action.kind == "portal":
            return 200, {}
        if action.kind == "invalid":
            return 200, {"response_action": "errors", "errors": action.errors}
        if action.kind == "decide":
            queue()
            return 200, ({"response_action": "clear"} if action.modal else {})
        target = action.target
        assert target is not None
        try:
            if action.view == "send_back":
                view = send_back_modal(target.token, target.channel, target.ts)
            else:
                record = self._api.get_packet(target.run_id, target.seq, timeout=TRIGGER_SECONDS)
                view = details_modal(record["packet"], target.token, target.channel, target.ts)
            self._slack.call("views.open", {"trigger_id": action.trigger_id, "view": view})
        except Exception as e:  # noqa: BLE001 — tell the owner in the thread instead of failing the click
            what = "the details" if action.view == "details" else "Send back"
            self._reply(target, f"Could not open {what}: {str(e)[:500]}. Try again.")
        return 200, {}

    def decide(self, payload: Mapping[str, Any]) -> str:
        """The asynchronous phase: the caller re-verified Slack's original signature."""
        action = parse_interaction(payload, self._owner)
        if action.kind != "decide" or action.target is None:
            raise ValueError("This factory interaction is not a decision.")
        target = action.target
        try:
            record = self._api.get_packet(target.run_id, target.seq)
            outcome = self._api.decide(
                target.run_id,
                target.seq,
                {
                    "decision": action.decision,
                    "items": action.items,
                    "token": target.token,
                    "slack_user": target.user,
                },
            )
            card = decided_message(record["packet"], outcome)
        except Exception as e:  # noqa: BLE001 — the buttons stay; the owner can retry
            self._reply(
                target,
                f"Could not record your decision: {str(e)[:500]}. The buttons stay available; try again.",
            )
            return "failed"
        self._slack.call("chat.update", {"channel": target.channel, "ts": target.ts, **card})
        return "decided"

    def _reply(self, target: Target, text: str) -> None:
        try:
            self._slack.call(
                "chat.postMessage",
                {"channel": target.channel, "thread_ts": target.ts, "text": sanitize(text)},
            )
        except Exception:  # noqa: BLE001, S110 — best effort; the original failure is what matters
            pass


__all__ = [
    "DECISION_JOB",
    "DIGEST_JOB",
    "NOTICE_JOB",
    "WAKE_JOB",
    "PACKET_JOB",
    "SlackApi",
    "SlackHead",
    "Unauthorized",
    "approve_summary",
    "decided_message",
    "details_modal",
    "digest_message",
    "is_factory_interaction",
    "notice_text",
    "packet_message",
    "parse_interaction",
    "send_back_modal",
]
