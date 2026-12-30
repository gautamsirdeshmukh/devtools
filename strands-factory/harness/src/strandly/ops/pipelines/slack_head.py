"""The Slack head of the pipelines: packet, digest and notice delivery, and the owner's decisions.

The Pipelines stack invokes the Slack head with only an address (``__strands_factory_packet``,
``__strands_factory_digest`` or ``__strands_factory_notice``); the packet and its decision token
come from the Pipelines API, which this Lambda reads with its relay role. Every button carries the
API's signed token, only the configured owner can act, and the API lets the first decision win.

Slack must hear back within three seconds of a click, and a ``trigger_id`` opens a modal only
within those three seconds. A modal opens inline from the screens kept when its packet or digest
was delivered (:mod:`.slack_views`): one control-table read, no API call. Without kept screens it
opens a placeholder at once and fills it in from the API. Recording a decision is queued as an
asynchronous re-invocation that carries Slack's original signed request, which is verified again
before anything is decided.

Delivery is idempotent: a packet or digest has one message, recorded by the API the first time; a
delivery that loses a race deletes its own post and uses the recorded one.
"""

from __future__ import annotations

import json
import logging
import re
import time
from collections.abc import Callable, Mapping
from dataclasses import dataclass, field
from typing import Any

from strandly.ops.pipelines.api_client import PipelinesClient, token_claims, token_route
from strandly.ops.pipelines.slack_blocks import (
    APPROVE,
    BUTTON_VALUE_LIMIT,
    DETAILS,
    DISCARD,
    METADATA_LIMIT,
    NOTES_BLOCK,
    PAGE_BACK,
    PAGE_NEXT,
    PARTS,
    PORTAL,
    SEND_BACK,
    SKIPPED,
    STEP,
    STEP_BACK,
    STEP_CHOOSE,
    STEP_NEXT,
    STEP_SKIP,
    approve_summary,
    decided_message,
    details_modal,
    details_view,
    digest_message,
    fit,
    loading_modal,
    md,
    one_line,
    packet_message,
    packet_views,
    parts_doc,
    parts_modal,
    parts_view,
    sanitize,
    send_back_modal,
    step_meta,
    step_modal,
    step_start,
    step_view,
)
from strandly.ops.pipelines.slack_views import DIGEST_KEY, ViewStore, packet_key

logger = logging.getLogger(__name__)

PACKET_JOB = "__strands_factory_packet"
DIGEST_JOB = "__strands_factory_digest"
NOTICE_JOB = "__strands_factory_notice"
WAKE_JOB = "__strands_factory_wake"
DECISION_JOB = "__strands_factory_decision"

NOTES_MAX = 4000
_WORKER = re.compile(r"^[A-Za-z0-9_-]{1,64}$")
_RUN = re.compile(r"^r-[A-Za-z0-9-]{1,80}$")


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
    """What a click or submission asks for.

    ``kind``: ``portal`` (a link, nothing to do), ``invalid`` (a submission to refuse with
    ``errors``), ``open`` (open the ``view`` modal), ``update`` (show another screen of the open
    modal), or ``decide``.
    """

    kind: str
    target: Target | None = None
    view: str = ""
    trigger_id: str = ""
    view_id: str = ""
    hash: str = ""
    meta: dict[str, Any] = field(default_factory=dict)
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


def _int(value: Any, low: int, high: int) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or not low <= value <= high:
        raise Unauthorized("malformed modal metadata")
    return value


def _meta(view: Mapping[str, Any]) -> dict[str, Any]:
    try:
        meta = json.loads(_text(view.get("private_metadata"), METADATA_LIMIT))
    except json.JSONDecodeError as e:
        raise Unauthorized("malformed metadata") from e
    if not isinstance(meta, dict):
        raise Unauthorized("malformed metadata")
    return meta


def _step(meta: dict[str, Any]) -> dict[str, Any]:
    """A step-through's metadata, checked: where it is, and the answers so far."""
    if set(meta) != {"token", "channel", "ts", "at", "answers", "accept", "rec"}:
        raise Unauthorized("malformed step metadata")
    answers, rec = meta["answers"], meta["rec"]
    if not isinstance(answers, list) or not isinstance(rec, list) or len(answers) != len(rec):
        raise Unauthorized("malformed step metadata")
    for answer in answers:
        if answer is not None:
            _int(answer, SKIPPED, 99)
    for k in rec:
        _int(k, -1, 99)
    _int(meta["at"], 0, len(answers))
    if not isinstance(meta["accept"], bool):
        raise Unauthorized("malformed step metadata")
    return meta


def _step_decision(meta: Mapping[str, Any], notes: str) -> tuple[str | None, list[dict[str, int]]]:
    """What a finished step-through decides: every recommendation accepted is Approve, for a
    packet whose Approve means that; any other answers, or notes, are a send-back."""
    chosen = [
        {"item": i, "choice": answer}
        for i, answer in enumerate(meta["answers"])
        if answer is not None and answer != SKIPPED
    ]
    every = len(chosen) == len(meta["answers"]) and all(
        c["choice"] == meta["rec"][c["item"]] for c in chosen
    )
    if meta["accept"] and every and not notes:
        return "approve", []
    if chosen or notes:
        return "send_back", chosen
    return None, []


def _block_action(payload: Mapping[str, Any], user: str) -> Interaction:
    actions = payload.get("actions") or []
    if len(actions) != 1 or not isinstance(actions[0], dict):
        raise Unauthorized("malformed interaction")
    action = actions[0]
    action_id = str(action.get("action_id") or "")
    if action_id == PORTAL:
        return Interaction("portal")
    view = payload.get("view") if isinstance(payload.get("view"), dict) else None
    if view is not None:
        return _modal_action(payload, view, action_id)
    if action_id == PARTS:
        run = _text(action.get("value"), 100)
        if not _RUN.match(run):
            raise Unauthorized("malformed run")
        return Interaction(
            "open",
            view="parts",
            trigger_id=_text(payload.get("trigger_id"), 256),
            meta={"run": run, "page": 0},
        )
    if action_id not in (APPROVE, SEND_BACK, DISCARD, DETAILS, STEP):
        raise Unauthorized("unknown factory action")
    container = payload.get("container") or {}
    target = _target(
        user, action.get("value"), container.get("channel_id"), container.get("message_ts")
    )
    if action_id in (DETAILS, SEND_BACK, STEP):
        return Interaction(
            "open",
            target,
            view={DETAILS: "details", SEND_BACK: "send_back", STEP: "step"}[action_id],
            trigger_id=_text(payload.get("trigger_id"), 256),
        )
    return Interaction(
        "decide", target, decision={"kind": "approve" if action_id == APPROVE else "discard"}
    )


def _modal_action(
    payload: Mapping[str, Any], view: Mapping[str, Any], action_id: str
) -> Interaction:
    """A click inside an open modal: another screen of it."""
    meta = _meta(view)
    view_id, view_hash = _text(view.get("id"), 128), str(view.get("hash") or "")
    callback = view.get("callback_id")
    if callback == PARTS:
        if set(meta) != {"run", "page"} or not _RUN.match(str(meta["run"])):
            raise Unauthorized("malformed parts metadata")
        page = _int(meta["page"], 0, 999)
        if action_id not in (PAGE_NEXT, PAGE_BACK):
            raise Unauthorized("unknown factory action")
        page += 1 if action_id == PAGE_NEXT else -1
        return Interaction(
            "update",
            view="parts",
            meta={"run": meta["run"], "page": max(page, 0)},
            view_id=view_id,
            hash=view_hash,
        )
    user = str((payload.get("user") or {}).get("id"))
    if callback == DETAILS:
        if set(meta) != {"token", "channel", "ts", "page"}:
            raise Unauthorized("malformed details metadata")
        target = _target(user, meta["token"], meta["channel"], meta["ts"])
        page = _int(meta["page"], 0, 999)
        if action_id not in (PAGE_NEXT, PAGE_BACK):
            raise Unauthorized("unknown factory action")
        page += 1 if action_id == PAGE_NEXT else -1
        return Interaction(
            "update",
            target,
            view="details",
            meta={**meta, "page": max(page, 0)},
            view_id=view_id,
            hash=view_hash,
        )
    if callback != STEP:
        raise Unauthorized("unknown factory view")
    meta = _step(meta)
    target = _target(user, meta["token"], meta["channel"], meta["ts"])
    at, answers = meta["at"], list(meta["answers"])
    last = len(answers)
    if action_id.startswith(STEP_CHOOSE) and at < last:
        choice = action_id[len(STEP_CHOOSE) :]
        if not re.fullmatch(r"\d{1,2}", choice):
            raise Unauthorized("Invalid factory item choice.")
        answers[at] = int(choice)
        at += 1
    elif action_id == STEP_SKIP and at < last:
        answers[at] = SKIPPED
        at += 1
    elif action_id == STEP_NEXT:
        at = min(at + 1, last)
    elif action_id == STEP_BACK:
        at = max(at - 1, 0)
    else:
        raise Unauthorized("unknown factory action")
    return Interaction(
        "update",
        target,
        view="step",
        meta={**meta, "at": at, "answers": answers},
        view_id=view_id,
        hash=view_hash,
    )


def parse_interaction(payload: Mapping[str, Any], owner: str) -> Interaction:
    """Call only after Slack signature verification. Only ``owner`` can act on a packet."""
    user = (
        ((payload.get("user") or {}).get("id")) if isinstance(payload.get("user"), dict) else None
    )
    if not owner or user != owner:
        raise Unauthorized("Only the configured owner can decide factory packets.")
    if payload.get("type") == "block_actions":
        return _block_action(payload, user)
    if payload.get("type") != "view_submission":
        raise Unauthorized("malformed interaction")
    view = payload.get("view") or {}
    callback = view.get("callback_id")
    if callback not in (SEND_BACK, STEP):
        raise Unauthorized("unknown factory view")
    meta = _meta(view)
    values = ((view.get("state") or {}).get("values")) or {}
    notes = str(((values.get(NOTES_BLOCK) or {}).get("notes") or {}).get("value") or "").strip()
    if len(notes) > NOTES_MAX:
        return Interaction(
            "invalid", errors={NOTES_BLOCK: f"Keep notes to at most {NOTES_MAX} characters."}
        )
    if callback == SEND_BACK:
        if set(meta) != {"token", "channel", "ts"}:
            raise Unauthorized("malformed metadata")
        target = _target(user, meta["token"], meta["channel"], meta["ts"])
        if not notes:
            return Interaction(
                "invalid", errors={NOTES_BLOCK: "Add notes so the factory knows what to change."}
            )
        return Interaction(
            "decide", target, modal=True, decision={"kind": "send_back", "notes": notes}
        )
    meta = _step(meta)
    target = _target(user, meta["token"], meta["channel"], meta["ts"])
    kind, items = _step_decision(meta, notes)
    if kind is None:
        return Interaction(
            "invalid", errors={NOTES_BLOCK: "Answer at least one question, or add notes."}
        )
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
        "Tell the owner in this conversation, in your own voice, in ONE short line: what happened "
        "and what, if anything, they need to do. Never a summary or a list. "
        "Approvals happen on the packet's buttons, not here. "
        "Use factory_pipeline explain for details before claiming anything beyond these facts."
    )


#: How long a needs-you notice waits for its packet's message, to link to it.
PACKET_WAIT_SECONDS = 30.0
PACKET_POLL_SECONDS = 3.0


def _headline_rest(headline: str) -> str:
    """A packet headline without its verdict lead and subject number."""
    text = re.sub(r"^[^:]{1,30}:\s*", "", one_line(headline))
    return re.sub(r"\s*\(#\d+\)$", "", text)


def needs_you_line(notice: Mapping[str, Any], link: str | None) -> str:
    """A needs-you notice: one line and the packet's link, written here, never by an agent."""
    subject = notice.get("subject") or {}
    item = f"{str(subject.get('repo') or '').split('/')[-1]}#{subject.get('number')}"
    what = fit(_headline_rest(str((notice.get("facts") or {}).get("headline") or "")), 80)
    line = f"*{md(item)}* needs you" + (f": {md(what)}" if what else "")
    return line + (f" · <{link}|Open the packet ▸>" if link else "")


class SlackHead:
    """Delivery and decisions, given the owner's Slack user, Slack and the Pipelines API."""

    def __init__(
        self,
        *,
        owner: str,
        slack: SlackApi,
        api: PipelinesClient,
        wake_agent: Callable[[str, str, dict[str, Any]], Any] | None = None,
        views: ViewStore | None = None,
        sleep: Callable[[float], None] = time.sleep,
    ) -> None:
        if not owner:
            raise ValueError("the Slack head needs the owner's Slack user id")
        self._owner, self._slack, self._api = owner, slack, api
        # Dispatches one agent turn: (session_id, prompt, context keys).
        self._wake_agent = wake_agent
        # Each packet's and digest's screens, kept at delivery for clicks to open at once.
        self._views = views
        self._sleep = sleep

    # ---- delivery -------------------------------------------------------------------------------

    def deliver_packet(self, job: Mapping[str, Any]) -> str:
        run_id, seq = job.get("run_id"), job.get("seq")
        if set(job) != {"run_id", "seq"} or not isinstance(run_id, str) or not isinstance(seq, int):
            raise ValueError("malformed packet job")
        record = self._api.get_packet(run_id, seq)
        if record.get("run_id") != run_id or record.get("seq") != seq:
            raise RuntimeError("The factory returned a different packet.")
        if record.get("state") == "decided":
            return "already_delivered"
        token = record.get("token")
        if not token:
            raise RuntimeError("The factory returned this packet without a decision token.")
        # Kept first, and on every delivery of an undecided packet (a re-delivery fills in a
        # packet delivered before screens were kept).
        views = packet_views(record)
        if views is not None:
            self._keep(run_id, packet_key(seq), views)
        card = packet_message(record, token)
        where = record.get("delivery")
        if where:
            if not record.get("revision"):
                return "already_delivered"
            # A redriven run replaced the packet the owner hasn't decided: show the new one in
            # the same message, with buttons for it.
            self._slack.call(
                "chat.update", {"channel": where["channel"], "ts": where["ts"], **card}
            )
            return "updated"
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
            channel = where["channel"]
        else:
            posted = self._slack.call("chat.postMessage", {"channel": self._owner, **card})
            channel = posted["channel"]
        recorded = self._api.record_delivery(run_id, seq, channel, posted["ts"]) or {}
        if recorded.get("recorded") is False:
            # Another delivery posted it first: that message is the packet's.
            self._delete(channel, posted["ts"])
            return "already_delivered"
        return "delivered"

    def _keep(self, run_id: str, key: str, doc: dict[str, Any]) -> None:
        if self._views is None:
            return
        try:
            self._views.put(run_id, key, doc)
        except Exception:  # noqa: BLE001 — without kept screens a click reads the packet instead
            logger.warning("pipelines: keeping the screens of %s/%s failed", run_id, key, exc_info=True)

    def _delete(self, channel: str, ts: str) -> None:
        try:
            self._slack.call("chat.delete", {"channel": channel, "ts": ts})
        except Exception:  # noqa: BLE001 — best effort; the recorded message is the one kept
            logger.warning("pipelines: deleting duplicate message %s/%s failed", channel, ts, exc_info=True)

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
        kept = (self._views.get(run_id, DIGEST_KEY) if self._views is not None else None) or {}
        if not where and kept.get("delivery"):
            # An orchestrator that replaced the digest item dropped its recorded message: the
            # head kept it too, and records it again.
            where = kept["delivery"]
            self._api.record_digest_delivery(run_id, where["channel"], where["ts"])
        outcome = "updated"
        if not where:
            # The epic's one message, ever: posted once, then only updated, whichever attempt
            # or redrive writes the digest.
            posted = self._slack.call("chat.postMessage", {"channel": self._owner, **card})
            recorded = (
                self._api.record_digest_delivery(run_id, posted["channel"], posted["ts"]) or {}
            )
            if recorded.get("recorded") is not False:
                where, outcome = {"channel": posted["channel"], "ts": posted["ts"]}, "delivered"
            else:
                self._delete(posted["channel"], posted["ts"])
                where = recorded.get("delivery")
                if not where:
                    raise RuntimeError(f"The digest of epic {run_id} has no recorded message.")
        where = {"channel": where["channel"], "ts": where["ts"]}
        self._keep(run_id, DIGEST_KEY, {"parts": parts_doc(digest), "delivery": where})
        if outcome == "updated":
            self._slack.call("chat.update", {**where, **card})
        return outcome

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
        """Tell the run's origin conversation about one milestone, once.

        A needs-you notice is one line and the packet's link, posted by the head itself (in the
        origin's Slack thread, or the owner's DM); the portal, and every other milestone, wakes
        the agent instead.

        The notice, its run's origin and any wake target already recorded come from the Pipelines
        API, never from the invocation. A Slack or portal origin is woken in that exact thread or
        session; any other origin in a new thread this posts in the owner's DM. The target is
        recorded before the agent is woken, so a retry wakes the same place and posts no second
        thread; the API refuses a target that doesn't match the run's origin.
        """
        run_id, seq = job.get("run_id"), job.get("seq")
        if set(job) != {"run_id", "seq"} or not isinstance(run_id, str) or not isinstance(seq, int):
            raise ValueError("malformed wake job")
        notice = self._api.get_notice(run_id, seq)
        if notice.get("run_id") != run_id or notice.get("seq") != seq:
            raise RuntimeError("The factory returned a different notice.")
        if notice.get("woken"):
            return "already_woken"
        origin = (notice.get("origin") or {}).get("kind")
        if notice.get("notice") == "needs_you" and origin != "portal":
            return self._needs_you(notice)
        if self._wake_agent is None:
            raise RuntimeError("this Slack head can't wake the agent")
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

    def _needs_you(self, notice: Mapping[str, Any]) -> str:
        """One line and the packet's link, in the run's origin thread or the owner's DM. No agent
        turn: the packet itself says the rest."""
        run_id, seq = notice["run_id"], notice["seq"]
        text = needs_you_line(notice, self._packet_link(notice))
        wake = notice.get("wake")
        if wake is None:
            wake = self._claim(notice, text)
            if wake.get("kind") == "slack":
                self._slack.call(
                    "chat.postMessage",
                    {"channel": wake["channel"], "thread_ts": wake["thread_ts"], "text": text},
                )
        self._api.record_woken(run_id, seq)
        return "notified"

    def _packet_link(self, notice: Mapping[str, Any]) -> str | None:
        """The packet's Slack message, once delivered (waiting a little for it), else the portal."""
        run_id = notice["run_id"]
        seq = (notice.get("facts") or {}).get("packet")
        if not isinstance(seq, int) or isinstance(seq, bool):
            seq = (self._api.get_run(run_id).get("run") or {}).get("awaiting")
        if not isinstance(seq, int) or isinstance(seq, bool):
            return None
        waited = 0.0
        while True:
            record = self._api.get_packet(run_id, seq)
            where = record.get("delivery")
            if where:
                try:
                    link = self._slack.call(
                        "chat.getPermalink", {"channel": where["channel"], "message_ts": where["ts"]}
                    ).get("permalink")
                except Exception:  # noqa: BLE001 — the portal link instead
                    link = None
                if isinstance(link, str) and link.startswith("https://"):
                    return link
                break
            if waited >= PACKET_WAIT_SECONDS:
                break
            self._sleep(PACKET_POLL_SECONDS)
            waited += PACKET_POLL_SECONDS
        portal = record.get("portal_url")
        return portal if isinstance(portal, str) and portal.startswith("https://") else None

    def _claim(self, notice: Mapping[str, Any], text: str | None = None) -> dict[str, Any]:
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
                {
                    "channel": self._owner,
                    "text": text or f"Pipeline update ({event}): {sanitize(item)}",
                },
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
        if wake["kind"] == "dm" and claimed["wake"].get("thread_ts") != wake["thread_ts"]:
            # Another delivery of this notice posted first: its message is the notice's.
            self._delete(str(wake["channel"]), str(wake["thread_ts"]))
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
        started = time.monotonic()
        kept: dict[str, Any] | None = None
        try:
            kept = self._kept_view(action) if action.view != "send_back" else None
            if action.kind == "open" and kept is not None:
                self._slack.call("views.open", {"trigger_id": action.trigger_id, "view": kept})
                logger.info(
                    "pipelines: opened %s from kept screens in %d ms",
                    action.view,
                    (time.monotonic() - started) * 1000,
                )
            elif action.kind == "open" and action.view == "send_back":
                view = self._view(action)
                self._slack.call("views.open", {"trigger_id": action.trigger_id, "view": view})
            elif action.kind == "open":
                # The click's trigger expires in three seconds, and reading the packet may take
                # longer: open a placeholder at once, then fill it in, which has no deadline.
                opened = self._slack.call(
                    "views.open", {"trigger_id": action.trigger_id, "view": loading_modal()}
                )
                view_id = str((opened.get("view") or {}).get("id") or "")
                self._slack.call("views.update", {"view_id": view_id, "view": self._view(action)})
            else:
                view = kept if kept is not None else self._view(action)
                update: dict[str, Any] = {"view_id": action.view_id, "view": view}
                if action.hash:
                    update["hash"] = action.hash
                self._slack.call("views.update", update)
        except Exception as e:  # noqa: BLE001 — tell the owner in the thread instead of failing the click
            logger.warning(
                "pipelines: %s %s failed after %d ms (kept screens: %s): %s",
                action.kind,
                action.view,
                (time.monotonic() - started) * 1000,
                kept is not None,
                str(e)[:300],
            )
            if action.target is not None:
                what = {"send_back": "Send back", "step": "the questions"}.get(
                    action.view, "the details"
                )
                self._reply(action.target, f"Could not open {what}: {str(e)[:500]}. Try again.")
        return 200, {}

    def _kept_view(self, action: Interaction) -> dict[str, Any] | None:
        """The screen ``action`` asks for, from the screens kept at delivery; ``None`` when none
        are kept for it, or they are of another version of the packet than the click's token."""
        if self._views is None:
            return None
        if action.view == "parts":
            kept = self._views.get(str(action.meta["run"]), DIGEST_KEY)
            parts = (kept or {}).get("parts")
            return parts_view(parts, int(action.meta["page"])) if parts else None
        target = action.target
        if target is None:
            return None
        kept = self._views.get(target.run_id, packet_key(target.seq))
        try:
            digest = token_claims(target.token).get("digest")
        except (ValueError, json.JSONDecodeError):
            return None
        if kept is None or not digest or kept.get("digest") != digest:
            return None
        if action.view == "step":
            step = kept.get("step")
            if not step:
                return None
            meta = action.meta or step_start(step, target.token, target.channel, target.ts)
            if len(meta["answers"]) != len(step["items"]):
                return None
            return step_view(step, meta)
        details = kept.get("details")
        if not details:
            return None
        meta = action.meta or {
            "token": target.token,
            "channel": target.channel,
            "ts": target.ts,
            "page": 0,
        }
        return details_view(details, meta)

    def _view(self, action: Interaction) -> dict[str, Any]:
        """The modal screen ``action`` asks for, from the packet or digest the API holds now."""
        if action.view == "parts":
            record = self._api.get_digest(str(action.meta["run"]))
            return parts_modal(record.get("digest") or {}, int(action.meta["page"]))
        target = action.target
        assert target is not None
        if action.view == "send_back":
            return send_back_modal(target.token, target.channel, target.ts)
        record = self._api.get_packet(target.run_id, target.seq)
        if action.view == "step":
            meta = action.meta or step_meta(record, target.token, target.channel, target.ts)
            if len(meta["answers"]) != len(record["packet"].get("needs_you") or []):
                raise RuntimeError("the packet changed; open it again from its message")
            return step_modal(record, meta)
        meta = action.meta or {
            "token": target.token,
            "channel": target.channel,
            "ts": target.ts,
            "page": 0,
        }
        return details_modal(record, meta)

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
    "APPROVE",
    "DETAILS",
    "DISCARD",
    "SEND_BACK",
    "STEP",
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
    "parts_modal",
    "send_back_modal",
    "step_modal",
]
