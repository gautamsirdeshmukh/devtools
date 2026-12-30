"""Block Kit for the pipelines' Slack head: every packet as one short message, its detail one
thing per screen.

Every packet message is the same shape: one bold line saying what it is, with a count; the
subject link and at most one context line; the buttons, the primary one styled ``primary``. A
design question is one modal screen: a ``3 of 15 · topic`` header, the question in bold, two to
four options with the recommendation marked ★, Skip, one "Why ★" line, then the parts it affects
and a link to the full text in the portal. Answers ride along in the modal between screens, and
the last screen sends them all. Details, findings, a drafted review and an epic's parts are paged
the same way, never dumped.

Every field is cut to the face limits here as well, whatever the packet carries: the orchestrator
already sent overlong faces back to their agent once, and a packet from before faces existed is
cut from its own text.
"""

from __future__ import annotations

import json
import re
from collections.abc import Callable, Mapping, Sequence
from typing import Any

# The face limits (pipelines protocol `face`).
HEADLINE = 80
QUESTION = 140
OPTION = 30
WHY = 140
TOPIC = 30
#: A detail line: a check, a change, a finding's title.
LINE = 100

BUTTON_VALUE_LIMIT = 2000
METADATA_LIMIT = 3000
TEXT_LIMIT = 3000
TITLE_LIMIT = 24
NOTES_LIMIT = 3000
URL_LIMIT = 3000

APPROVE = "strands_factory_approve"
SEND_BACK = "strands_factory_send_back"
DISCARD = "strands_factory_discard"
DETAILS = "strands_factory_details"
PORTAL = "strands_factory_portal"
#: "Review one by one": opens the step-through; also its modal's callback.
STEP = "strands_factory_step"
#: An option on a step-through screen: the suffix is the option's index.
STEP_CHOOSE = "strands_factory_step_choose_"
STEP_SKIP = "strands_factory_step_skip"
STEP_NEXT = "strands_factory_step_next"
STEP_BACK = "strands_factory_step_back"
#: Paging a details or parts modal.
PAGE_NEXT = "strands_factory_page_next"
PAGE_BACK = "strands_factory_page_back"
#: An epic digest's "Parts" button, and its modal's callback.
PARTS = "strands_factory_parts"
NOTES_BLOCK = "strands_factory_notes"

#: A step-through answer: skipped, or not seen yet (`None`).
SKIPPED = -1
CHECKS_PER_PAGE = 8
FINDINGS_PER_PAGE = 4
PARTS_PER_PAGE = 8

VERDICTS = {
    "ready": "Ready",
    "needs_decision": "Needs your decision",
    "stopped": "Stopped",
    "review_ready": "Review ready",
}
NEEDS = {
    "dispute": "Dispute",
    "open_question": "Design question",
    "unverified_risk": "Unverified risk",
    "stuck": "Stuck",
    "parity_gap": "Parity gap",
}
TIERS = {"red": ":red_circle:", "yellow": ":large_yellow_circle:", "white": ":white_circle:"}
OUTCOMES = {"approve": "Approved", "send_back": "Sent back", "discard": "Discarded"}
UNIT_STATES = {
    "published": ":white_check_mark:",
    "running": ":gear:",
    "waiting": ":hourglass_flowing_sand:",
    "blocked": ":no_entry:",
    "failed": ":x:",
    "discarded": ":wastebasket:",
    "expired": ":alarm_clock:",
}
_HTTPS_URL = re.compile(r"^https://[^\s<>|]+$")
_SLACK_USER = re.compile(r"^[UW][A-Z0-9]{1,20}$")
_EXTENSIONS = frozenset(
    "py rs ts tsx js jsx mjs json toml yaml yml md sh go java lock".split()  # noqa: SIM905
)

Card = dict[str, Any]
Block = dict[str, Any]


# ---------------------------------------------------------------------------------------------
# Text. Packet text is agent-written: neutralize mentions and link syntax before mrkdwn.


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


def _is_path(word: str) -> bool:
    word = word.strip("()[]{}<>,;\"'").rstrip(".?!:")
    if word.startswith(("http://", "https://")):
        return False
    stem, dot, ext = word.split(":", 1)[0].rpartition(".")
    # "Node.js" and its kin are names, not files.
    product = ext == "js" and stem[:1].isupper() and stem.isalnum()
    named = bool(dot and stem and not product and ext.lower() in _EXTENSIONS)
    segments = word.split("/")
    return named or (len(segments) >= 3 and all(segments)) or (len(segments) == 2 and named)


def fit(text: str, limit: int) -> str:
    """``text`` on one line of at most ``limit`` characters, without file paths or backticks, cut
    at a word boundary with an ellipsis (the protocol's ``face::fit``)."""
    joined = " ".join(w for w in str(text or "").split() if not _is_path(w)).replace("`", "")
    if len(joined) <= limit:
        return joined
    room = limit - 1
    cut = joined[:room]
    at = cut.rfind(" ")
    if at != -1 and at * 2 >= room:
        cut = cut[:at]
    return cut.rstrip(" ,;:-–—(") + "…"


def first_sentence(text: str) -> str:
    text = str(text or "").strip()
    match = re.search(r"[.?!](?=\s+[A-Z])", text)
    return text[: match.end()] if match else text


def plain(text: str, limit: int = 75) -> dict[str, Any]:
    return {"type": "plain_text", "text": truncate(sanitize(one_line(text)), limit), "emoji": True}


def section(text: str) -> Block:
    return {
        "type": "section",
        "text": {"type": "mrkdwn", "text": truncate(text, TEXT_LIMIT), "verbatim": True},
    }


def context(text: str) -> Block:
    return {
        "type": "context",
        "elements": [{"type": "mrkdwn", "text": truncate(text, TEXT_LIMIT), "verbatim": True}],
    }


def _bounded(value: str, limit: int, name: str) -> str:
    if len(value) > limit:
        raise ValueError(f"The {name} exceeds Slack's {limit}-character limit.")
    return value


def _plural(n: int, word: str) -> str:
    return f"{n} {word}" if n == 1 else f"{n} {word}s"


def _subject_link(subject: Mapping[str, Any]) -> str:
    reference = f"{str(subject['repo']).split('/')[-1]}#{subject['number']}"
    url = str(subject.get("url") or "")
    return f"<{url}|{md(reference)}>" if _HTTPS_URL.match(url) else md(reference)


def _portal_link(url: Any, text: str) -> str:
    if isinstance(url, str) and len(url) <= URL_LIMIT and _HTTPS_URL.match(url):
        return f"<{url}|{text}>"
    return ""


def _list(title: str, lines: Sequence[str]) -> Block | None:
    if not lines:
        return None
    return section("\n".join([f"*{title}*", *(f"• {line}" for line in lines)]))


# ---------------------------------------------------------------------------------------------
# Faces


def face_of(item: Mapping[str, Any]) -> dict[str, Any]:
    """The item's face within the limits: the packet's, cut again, or one cut from its own text.

    The options are always the item's ``choices``, in order, so a chosen option's index is the
    choice the API records. ``why_label`` says how to read ``why``: why the recommendation, or
    for a packet from before faces, the recommendation itself.
    """
    choices = [str(c) for c in item.get("choices") or []]
    face = item.get("face") if isinstance(item.get("face"), dict) else None
    labels = [str(o.get("label", "")) for o in (face or {}).get("options") or []]
    if face and labels == choices:
        recommended = [bool(o.get("recommended")) for o in face["options"]]
        topic, question, why, why_label = (
            face.get("topic") or NEEDS.get(item.get("kind", ""), "Decision"),
            face.get("question") or item.get("summary", ""),
            face.get("why") or "",
            "Why ★",
        )
    else:
        legacy = (
            item.get("kind") == "open_question"
            and str(item.get("id", "")).startswith("question-")
            and len(choices) == 1
        )
        recommended = [legacy and k == 0 for k in range(len(choices))]
        topic = NEEDS.get(item.get("kind", ""), "Decision")
        question = str(item.get("summary", ""))
        why, why_label = (choices[0], "★") if legacy else ("", "Why ★")
    if recommended.count(True) > 1:
        first = recommended.index(True)
        recommended = [k == first for k in range(len(recommended))]
    return {
        "topic": fit(topic, TOPIC),
        "question": fit(first_sentence(question), QUESTION),
        "options": [
            {"label": fit(label, OPTION) or f"Option {k + 1}", "recommended": rec}
            for k, (label, rec) in enumerate(zip(choices, recommended, strict=True))
        ],
        "why": fit(why, WHY),
        "why_label": why_label,
    }


def recommended_index(item: Mapping[str, Any]) -> int:
    """The index of the item's recommended option, or -1."""
    for k, option in enumerate(face_of(item)["options"]):
        if option["recommended"]:
            return k
    return -1


def parts_of(packet: Mapping[str, Any]) -> list[str]:
    """Every part the packet's items affect, in order, once."""
    seen: dict[str, None] = {}
    for item in packet.get("needs_you") or []:
        for part in item.get("parts") or []:
            seen.setdefault(str(part), None)
    return list(seen)


def packet_kind(packet: Mapping[str, Any]) -> str:
    """``questions`` (an epic's design questions: Approve accepts every recommendation),
    ``result``, ``review``, ``stuck`` or ``needs_you``."""
    items = packet.get("needs_you") or []
    verdict = packet.get("verdict")
    if (
        verdict == "needs_decision"
        and items
        and not packet.get("on_approve")
        and all(
            i.get("kind") == "open_question" and str(i.get("id", "")).startswith("question-")
            for i in items
        )
    ):
        return "questions"
    return {"ready": "result", "review_ready": "review", "stopped": "stuck"}.get(
        str(verdict), "needs_you"
    )


def _headline_rest(packet: Mapping[str, Any]) -> str:
    """The headline without its verdict lead and subject number."""
    text = one_line(str(packet.get("headline") or ""))
    text = re.sub(r"^[^:]{1,30}:\s*", "", text)
    return re.sub(r"\s*\(#\d+\)$", "", text)


def _review_comments(packet: Mapping[str, Any]) -> int:
    review = (packet.get("details") or {}).get("review") or {}
    for effect in packet.get("on_approve") or []:
        if effect.get("kind") == "post_review":
            review = effect.get("review") or review
    return len(review.get("comments") or [])


def face_line(packet: Mapping[str, Any]) -> tuple[str, str]:
    """The packet's bold line, as its bold part and the rest, together within ``HEADLINE``."""
    number = f"#{packet['subject']['number']}"
    items = packet.get("needs_you") or []
    kind = packet_kind(packet)
    if kind == "questions":
        parts = parts_of(packet)
        lead = f"{number} needs {_plural(len(items), 'decision')}"
        rest = f"{_plural(len(parts), 'part')} waiting" if parts else ""
    elif kind == "result":
        checks = len((packet.get("details") or {}).get("checks") or [])
        lead = f"{number} is ready to merge"
        rest = f"{_plural(checks, 'check')} passed" if checks else ""
    elif kind == "review":
        lead = f"Review of {number} drafted"
        rest = _plural(_review_comments(packet), "comment")
    elif kind == "stuck":
        lead = f"{number} stopped"
        rest = _headline_rest(packet)
    else:
        lead = f"{number} needs {_plural(len(items), 'decision')}"
        kinds: dict[str, int] = {}
        for item in items:
            kinds[item.get("kind", "")] = kinds.get(item.get("kind", ""), 0) + 1
        rest = ", ".join(
            _plural(n, NEEDS.get(k, "item").lower()) for k, n in kinds.items() if len(kinds) > 1
        )
    room = HEADLINE - len(lead) - 3
    return lead, fit(rest, room) if rest and room > 8 else ""


def _bold_line(packet: Mapping[str, Any]) -> str:
    lead, rest = face_line(packet)
    return f"*{md(lead)}*" + (f" · {md(rest)}" if rest else "")


def _fallback(packet: Mapping[str, Any]) -> str:
    lead, rest = face_line(packet)
    return sanitize(f"{lead} · {rest}" if rest else lead)


def _subject_context(packet: Mapping[str, Any], extra: str = "") -> Block:
    subject = packet["subject"]
    title = fit(str(subject.get("title") or ""), 60)
    return context(
        " · ".join(x for x in (f"{_subject_link(subject)} {md(title)}".strip(), extra) if x)
    )


# ---------------------------------------------------------------------------------------------
# Messages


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


def _confirm(title: str, text: str, yes: str) -> dict[str, Any]:
    return {
        "title": plain(title, TITLE_LIMIT),
        "text": plain(text, 300),
        "confirm": plain(yes, TITLE_LIMIT),
        "deny": plain("Go back", TITLE_LIMIT),
    }


def _buttons(packet: Mapping[str, Any], value: str) -> list[dict[str, Any]]:
    def button(action_id: str, text: str, **extra: Any) -> dict[str, Any]:
        return {
            "type": "button",
            "action_id": action_id,
            "text": plain(text),
            "value": value,
            **extra,
        }

    kind = packet_kind(packet)
    approves = approve_summary(packet)
    discard = button(
        DISCARD,
        "Discard",
        style="danger",
        confirm=_confirm("Discard this packet?", "Discard publishes nothing.", "Discard"),
    )
    if kind == "questions":
        n = len(packet.get("needs_you") or [])
        return [
            button(
                APPROVE,
                "✅ Accept all recommendations",
                style="primary",
                confirm=_confirm(
                    f"Accept all {n}?" if n > 1 else "Accept it?",
                    "Each part re-plans with the planner's recommendation.",
                    "Accept all",
                ),
            ),
            button(STEP, "Review one by one"),
            button(SEND_BACK, "Send back"),
        ]
    approve = button(
        APPROVE,
        "Approve",
        style="primary",
        confirm=_confirm("Approve this packet?", approves, "Approve"),
    )
    if kind == "needs_you":
        return [approve, button(STEP, "Review one by one"), button(SEND_BACK, "Send back"), discard]
    if kind == "stuck" and not packet.get("on_approve"):
        return [
            button(SEND_BACK, "Send back", style="primary"),
            button(DETAILS, "Details"),
            discard,
        ]
    return [approve, button(DETAILS, "Details"), button(SEND_BACK, "Send back"), discard]


def packet_message(record: Mapping[str, Any], token: str) -> Card:
    """The packet's message: one bold line, the subject, the buttons. Every button carries the
    API's token."""
    packet = record["packet"]
    value = _bounded(token, BUTTON_VALUE_LIMIT, "factory token")
    portal = _portal_link(record.get("portal_url"), "Portal ▸")
    return {
        "text": _fallback(packet),
        "blocks": [
            section(_bold_line(packet)),
            _subject_context(packet, portal),
            {"type": "actions", "elements": _buttons(packet, value)},
        ],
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
    kind = decision["decision"]["kind"]
    return f"{OUTCOMES[kind]} by {_decider(str(decision.get('decided_by', '')))}"


def decided_message(packet: Mapping[str, Any], outcome: Mapping[str, Any]) -> Card:
    """The message without buttons, its context line saying who decided, or why the packet no
    longer takes a decision."""
    if outcome["status"] == "not_waiting":
        line = "No longer waiting on this."
    elif outcome["status"] == "accepted":
        line = _decision_text(outcome["decision"])
    else:
        text = _decision_text(outcome["decision"])
        line = f"Already decided: {text[:1].lower()}{text[1:]}"
    return {
        "text": f"{_fallback(packet)}: {line}",
        "blocks": [section(_bold_line(packet)), _subject_context(packet, line)],
    }


def digest_counts(digest: Mapping[str, Any]) -> list[tuple[str, int]]:
    counts: dict[str, int] = {}
    for unit in digest.get("units") or []:
        state = (unit.get("status") or {}).get("state", "")
        counts[state] = counts.get(state, 0) + 1
    return [(state, counts[state]) for state in UNIT_STATES if counts.get(state)]


def digest_message(digest: Mapping[str, Any]) -> Card:
    """The one message an epic keeps up to date: what it is, where its parts stand, and a button
    to page through them. Each part's packet goes in its thread."""
    units = digest.get("units") or []
    lead = f"#{digest['subject']['number']}: {_plural(len(units), 'part')}"
    rest = fit(
        ", ".join(f"{n} {state}" for state, n in digest_counts(digest)), HEADLINE - len(lead) - 3
    )
    value = _bounded(str(digest["run_id"]), BUTTON_VALUE_LIMIT, "run id")
    return {
        "text": sanitize(f"{lead} · {rest}" if rest else lead),
        "blocks": [
            section(f"*{md(lead)}*" + (f" · {md(rest)}" if rest else "")),
            _subject_context(digest, "Each part's packet comes in this thread"),
            {
                "type": "actions",
                "elements": [
                    {"type": "button", "action_id": PARTS, "text": plain("Parts ▸"), "value": value}
                ],
            },
        ],
    }


# ---------------------------------------------------------------------------------------------
# Modals


def _metadata(meta: Mapping[str, Any]) -> str:
    return _bounded(json.dumps(meta, separators=(",", ":")), METADATA_LIMIT, "modal metadata")


def _nav(at: int, last: int, back: str, next_: str, final: str = "Next ▸") -> Block | None:
    elements = []
    if at > 0:
        elements.append(
            {"type": "button", "action_id": back, "text": plain("◂ Back"), "value": str(at)}
        )
    if at < last:
        elements.append(
            {
                "type": "button",
                "action_id": next_,
                "text": plain(final if at == last - 1 else "Next ▸"),
                "value": str(at),
            }
        )
    return (
        {"type": "actions", "block_id": "strands_factory_nav", "elements": elements}
        if elements
        else None
    )


def _modal(
    callback: str, title: str, meta: Mapping[str, Any], blocks: list[Block | None], **extra: Any
) -> dict[str, Any]:
    return {
        "type": "modal",
        "callback_id": callback,
        "private_metadata": _metadata(meta),
        "title": plain(title, TITLE_LIMIT),
        "close": plain("Close", TITLE_LIMIT),
        "blocks": [b for b in blocks if b is not None],
        **extra,
    }


def loading_modal() -> dict[str, Any]:
    """What a modal shows for the moment it takes to read the packet."""
    return {
        "type": "modal",
        "title": plain("Loading", TITLE_LIMIT),
        "close": plain("Close", TITLE_LIMIT),
        "blocks": [context("Loading…")],
    }


def notes_input(optional: bool, label: str, hint: str | None = None) -> Block:
    block: Block = {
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
        block["hint"] = plain(hint, 150)
    return block


def send_back_modal(token: str, channel: str, ts: str) -> dict[str, Any]:
    return _modal(
        SEND_BACK,
        "Send back",
        {"token": token, "channel": channel, "ts": ts},
        [notes_input(False, "What should change?")],
        submit=plain("Send back", TITLE_LIMIT),
    )


def step_doc(record: Mapping[str, Any]) -> dict[str, Any]:
    """What the step-through shows of a packet, cut to the face limits: every screen renders
    from this alone, so the Slack head can keep it and open a screen without reading the packet."""
    packet = record["packet"]
    items = []
    for item in packet.get("needs_you") or []:
        face = face_of(item)
        parts = [str(p) for p in item.get("parts") or []]
        items.append(
            {
                "topic": face["topic"],
                "question": face["question"],
                "options": face["options"],
                "why": face["why"],
                "why_label": face["why_label"],
                "parts": parts[:3],
                "more": max(len(parts) - 3, 0),
            }
        )
    return {
        "accept": packet_kind(packet) == "questions",
        "portal": record.get("portal_url"),
        "items": items,
    }


def step_start(doc: Mapping[str, Any], token: str, channel: str, ts: str) -> dict[str, Any]:
    """A fresh step-through of ``doc``: at the first screen, nothing answered."""
    items = doc["items"]
    rec = [
        next((k for k, o in enumerate(item["options"]) if o["recommended"]), -1) for item in items
    ]
    return {
        "token": token,
        "channel": channel,
        "ts": ts,
        "at": 0,
        "answers": [None] * len(items),
        "accept": bool(doc["accept"]),
        "rec": rec,
    }


def step_meta(record: Mapping[str, Any], token: str, channel: str, ts: str) -> dict[str, Any]:
    """A fresh step-through of the packet: at the first screen, nothing answered."""
    return step_start(step_doc(record), token, channel, ts)


def _answer_counts(meta: Mapping[str, Any]) -> tuple[int, int, int]:
    """(recommended, other, skipped or unanswered)."""
    rec = other = 0
    for answer, recommended in zip(meta["answers"], meta["rec"], strict=True):
        if answer is None or answer == SKIPPED:
            continue
        if answer == recommended:
            rec += 1
        else:
            other += 1
    return rec, other, len(meta["answers"]) - rec - other


def step_modal(record: Mapping[str, Any], meta: Mapping[str, Any]) -> dict[str, Any]:
    """Screen ``meta["at"]`` of the packet's step-through."""
    return step_view(step_doc(record), meta)


def step_view(doc: Mapping[str, Any], meta: Mapping[str, Any]) -> dict[str, Any]:
    """Screen ``meta["at"]`` of the step-through of ``doc``: one question, or the closing screen
    that sends every answer."""
    items = doc["items"]
    n, at, answers = len(items), meta["at"], meta["answers"]
    title = "Decisions" if meta.get("accept") else "Needs you"
    if at >= n:
        rec, other, open_ = _answer_counts(meta)
        accepts_all = bool(meta.get("accept")) and rec == n
        lines = [
            f"★ {_plural(rec, 'recommendation')}",
            f"{other} other {'choice' if other == 1 else 'choices'}",
            f"{open_} skipped, asked again later" if open_ else "",
        ]
        return _modal(
            STEP,
            title,
            meta,
            [
                context(f"Done · {n - open_} of {n} answered"),
                section(
                    "*Accept every recommendation?*" if accepts_all else "*Send these answers?*"
                ),
                section("\n".join(f"• {line}" for line in lines if line)),
                notes_input(
                    True,
                    "Notes",
                    "Optional. Notes answer every question you skipped.",
                ),
                _nav(at, at, STEP_BACK, STEP_NEXT),
            ],
            submit=plain("Accept all" if accepts_all else "Send answers", TITLE_LIMIT),
        )
    face = items[at]
    options = []
    for k, option in enumerate(face["options"]):
        label = ("★ " if option["recommended"] else "") + option["label"]
        button: dict[str, Any] = {
            "type": "button",
            "action_id": f"{STEP_CHOOSE}{k}",
            "text": plain(("✓ " if answers[at] == k else "") + label),
            "value": str(k),
        }
        if option["recommended"]:
            button["style"] = "primary"
        options.append(button)
    options.append(
        {
            "type": "button",
            "action_id": STEP_SKIP,
            "text": plain("✓ Skip" if answers[at] == SKIPPED else "Skip"),
            "value": "skip",
        }
    )
    parts = face["parts"]
    where = ", ".join(md(p) for p in parts) + (f" +{face['more']} more" if face["more"] else "")
    more = _portal_link(doc.get("portal"), "More details ▸")
    footer = " · ".join(x for x in (f"Parts: {where}" if parts else "", more) if x)
    return _modal(
        STEP,
        title,
        meta,
        [
            context(f"{at + 1} of {n} · {md(face['topic'])}"),
            section(f"*{md(face['question'])}*"),
            {"type": "actions", "block_id": "strands_factory_options", "elements": options},
            context(f"_{face['why_label']}: {md(face['why'])}_") if face["why"] else None,
            {"type": "divider"},
            context(footer) if footer else None,
            _nav(at, n, STEP_BACK, STEP_NEXT, final="Review ▸"),
        ],
    )


def _chunks(lines: list[str], size: int) -> list[list[str]]:
    return [lines[i : i + size] for i in range(0, len(lines), size)] or []


def detail_pages(packet: Mapping[str, Any]) -> list[list[Block | None]]:
    """A packet's detail, one thing per page: the summary, then checks, findings, the drafted
    review and its comments, drafted issues."""
    details = packet.get("details") or {}
    summary: list[Block | None] = [
        section(_bold_line(packet)),
        context(approve_summary(packet)),
        _list("Changes", [md(fit(c, LINE)) for c in (details.get("changes") or [])[:3]]),
    ]
    items = packet.get("needs_you") or []
    if items:
        summary.append(
            _list(
                "Needs you",
                [md(face_of(i)["question"]) for i in items[:3]]
                + ([f"+{len(items) - 3} more: use Review one by one"] if len(items) > 3 else []),
            )
        )
    pages = [summary]
    checks = [md(fit(c, LINE)) for c in details.get("checks") or []]
    for k, chunk in enumerate(_chunks(checks, CHECKS_PER_PAGE)):
        pages.append([_list("Checks" if k == 0 else "Checks, continued", chunk)])
    findings = [
        f"{TIERS.get(f.get('tier', ''), '')} {md(fit(f.get('title', ''), LINE))} _({md(str(f.get('status', '')))})_"
        for f in details.get("findings") or []
    ]
    for k, chunk in enumerate(_chunks(findings, FINDINGS_PER_PAGE)):
        pages.append([_list("Findings" if k == 0 else "Findings, continued", chunk)])
    review = details.get("review") or {}
    if review.get("body"):
        pages.append(
            [
                section(f"*Drafted review* ({md(str(review.get('event', 'comment')))})"),
                section(md(truncate(str(review["body"]), 900))),
            ]
        )
    for comment in review.get("comments") or []:
        pages.append(
            [
                section(
                    f"*Comment on {md(str(comment.get('path', '')))}:{comment.get('line', '')}*"
                ),
                section(md(truncate(str(comment.get("body", "")), 900))),
            ]
        )
    issues = [md(fit(str(i.get("title", "")), LINE)) for i in details.get("issue_drafts") or []]
    for k, chunk in enumerate(_chunks(issues, FINDINGS_PER_PAGE)):
        pages.append([_list("Drafted issues" if k == 0 else "Drafted issues, continued", chunk)])
    return pages


def details_doc(record: Mapping[str, Any]) -> dict[str, Any]:
    """The packet's detail pages, rendered, and its portal link: what a details screen shows."""
    pages = [[b for b in page if b is not None] for page in detail_pages(record["packet"])]
    return {"pages": pages, "portal": record.get("portal_url")}


def details_modal(record: Mapping[str, Any], meta: Mapping[str, Any]) -> dict[str, Any]:
    return details_view(details_doc(record), meta)


def details_view(doc: Mapping[str, Any], meta: Mapping[str, Any]) -> dict[str, Any]:
    pages = doc["pages"]
    page = max(0, min(int(meta.get("page", 0)), len(pages) - 1))
    portal = _portal_link(doc.get("portal"), "Full diff and evidence in the portal ▸")
    return _modal(
        DETAILS,
        "Details",
        {**meta, "page": page},
        [
            context(f"{page + 1} of {len(pages)}"),
            *pages[page],
            {"type": "divider"},
            context(portal) if portal else None,
            _nav(page, len(pages) - 1, PAGE_BACK, PAGE_NEXT),
        ],
    )


def parts_pages(digest: Mapping[str, Any]) -> list[list[Block | None]]:
    lines = []
    for unit in digest.get("units") or []:
        status = unit.get("status") or {}
        state = str(status.get("state", ""))
        why = f" _({md(fit(str(status['reason']), 60))})_" if status.get("reason") else ""
        waits = (
            f" _after {md(', '.join(unit['depends_on'][:3]))}_"
            if state == "waiting" and unit.get("depends_on")
            else ""
        )
        lines.append(
            f"{UNIT_STATES.get(state, '')} *{md(fit(str(unit.get('id', '')), 40))}* {md(fit(str(unit.get('title', '')), 60))}{waits}{why}"
        )
    pages: list[list[Block | None]] = [
        [_list("Parts" if k == 0 else "Parts, continued", chunk)]
        for k, chunk in enumerate(_chunks(lines, PARTS_PER_PAGE))
    ]
    if pages and digest.get("summary"):
        pages[0].insert(0, context(md(fit(str(digest["summary"]), 200))))
    scope = [md(fit(str(s), LINE)) for s in digest.get("out_of_scope") or []]
    for k, chunk in enumerate(_chunks(scope, PARTS_PER_PAGE)):
        pages.append([_list("Out of scope" if k == 0 else "Out of scope, continued", chunk)])
    return pages or [[section("No parts yet.")]]


def parts_doc(digest: Mapping[str, Any]) -> dict[str, Any]:
    """The epic's parts pages, rendered: what a parts screen shows."""
    return {
        "run": digest["run_id"],
        "number": digest["subject"]["number"],
        "pages": [[b for b in page if b is not None] for page in parts_pages(digest)],
    }


def parts_modal(digest: Mapping[str, Any], page: int) -> dict[str, Any]:
    return parts_view(parts_doc(digest), page)


def parts_view(doc: Mapping[str, Any], page: int) -> dict[str, Any]:
    pages = doc["pages"]
    page = max(0, min(page, len(pages) - 1))
    return _modal(
        PARTS,
        f"#{doc['number']} parts",
        {"run": doc["run"], "page": page},
        [
            context(f"{page + 1} of {len(pages)}"),
            *pages[page],
            _nav(page, len(pages) - 1, PAGE_BACK, PAGE_NEXT),
        ],
    )


#: The most a packet's or digest's kept screens may take: well inside a control-table item.
VIEWS_LIMIT = 200_000


def packet_views(record: Mapping[str, Any]) -> dict[str, Any] | None:
    """Everything a packet's modals show, rendered when the packet is delivered so a click opens
    its modal from this alone, inside Slack's three seconds. ``None`` when it is too big to keep
    (the modal then reads the packet)."""
    doc: dict[str, Any] = {
        "digest": record.get("digest"),
        "revision": int(record.get("revision") or 0),
        "step": step_doc(record) if record["packet"].get("needs_you") else None,
        "details": details_doc(record),
    }
    if len(json.dumps(doc, separators=(",", ":"))) > VIEWS_LIMIT:
        doc["details"] = None
        if len(json.dumps(doc, separators=(",", ":"))) > VIEWS_LIMIT:
            return None
    return doc


#: What each kind of packet's buttons are, for an agent to point the owner to.
BUTTONS = {
    "questions": "✅ Accept all recommendations, Review one by one, or Send back",
    "needs_you": "Approve, Review one by one, Send back or Discard",
    "stuck": "Send back, Details or Discard",
}


def packet_face(record: Mapping[str, Any]) -> dict[str, Any]:
    """A packet as an agent shows it: its face fields only, within the face limits (what it is,
    each question with its options and recommendation, why), and where the owner decides."""
    packet = record["packet"]
    lead, rest = face_line(packet)
    kind = packet_kind(packet)
    questions = []
    for n, item in enumerate(packet.get("needs_you") or [], start=1):
        face = face_of(item)
        recommended = [o["label"] for o in face["options"] if o["recommended"]]
        questions.append(
            {
                "n": n,
                "topic": face["topic"],
                "question": face["question"],
                "options": [o["label"] for o in face["options"]],
                "recommendation": recommended[0] if recommended else None,
                "why": face["why"] or None,
            }
        )
    return {
        "run_id": record.get("run_id"),
        "seq": record.get("seq"),
        "state": record.get("state"),
        "what": f"{lead} · {rest}" if rest else lead,
        "approve": approve_summary(packet),
        "questions": questions,
        "decide": (
            f"On the packet's Slack message: {BUTTONS.get(kind, 'Approve, Details, Send back or Discard')}."
            if record.get("state") == "awaiting"
            else "Already decided."
        ),
        "portal_url": record.get("portal_url"),
    }
