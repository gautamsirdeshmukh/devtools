"""Block Kit for every packet type, against snapshots, plus the face limits and the step-through.

The snapshots are in ``slack_snapshots/``. After a deliberate change to the layout, rewrite them
with ``UPDATE_SNAPSHOTS=1`` and review the diff (paste one into Block Kit Builder to see it).
"""

from __future__ import annotations

import base64
import json
import os
import re
from pathlib import Path
from typing import Any

import pytest

from strandly.ops.pipelines import slack_blocks as sb
from strandly.ops.pipelines.slack_head import SlackApi, SlackHead, Unauthorized, parse_interaction

SNAPSHOTS = Path(__file__).parent / "slack_snapshots"
OWNER = "U0OWNER1"
RUN = "r-" + "a" * 32
EPIC = "r-" + "b" * 32
PORTAL = "https://portal.example.com/pipelines/" + RUN
SUBJECT = {
    "repo": "o/sdk",
    "number": 6224,
    "title": "Epic: agent tooling integration",
    "url": "https://github.com/o/sdk/issues/6224",
}


def _token(seq: int = 1) -> str:
    claims = base64.urlsafe_b64encode(json.dumps({"run_id": RUN, "seq": seq}).encode())
    return "v1." + claims.decode().rstrip("=") + ".mac"


def _face(topic: str, question: str, options: list[str], why: str, rec: int = 0) -> dict[str, Any]:
    return {
        "topic": topic,
        "question": question,
        "options": [{"label": o, "recommended": k == rec} for k, o in enumerate(options)],
        "why": why,
    }


def _question(n: int, face: dict[str, Any], parts: list[str]) -> dict[str, Any]:
    return {
        "id": f"question-{n}",
        "kind": "open_question",
        "summary": face["question"],
        "detail": f"Question: {face['question']}\nRecommendation: …\nParts: {', '.join(parts)}",
        "choices": [o["label"] for o in face["options"]],
        "face": face,
        "parts": parts,
    }


def _packet(**overrides: Any) -> dict[str, Any]:
    packet: dict[str, Any] = {
        "run_id": RUN,
        "pipeline": "implement",
        "subject": SUBJECT,
        "verdict": "needs_decision",
        "headline": "Needs your call: 3 design questions on 4 parts (#6224)",
        "needs_you": [],
        "details": {
            "changes": [],
            "checks": [],
            "findings": [],
            "issue_drafts": [],
            "review": None,
        },
        "on_approve": [],
        "thread": None,
    }
    packet.update(overrides)
    return packet


QUESTIONS = _packet(
    needs_you=[
        _question(
            1,
            _face(
                "MCP loader callbacks",
                "How should the loader take its callbacks?",
                ["Two keyword arguments", "One defaults mapping"],
                "They mirror the client's own names and add nothing else to review.",
            ),
            ["py-mcp-loader-callbacks"],
        ),
        _question(
            2,
            _face(
                "MCP progress",
                "Which route carries MCP progress to the right tool call?",
                ["SDK progress events", "A per-call callback", "Both, behind a flag"],
                "It follows the calling agent's own stream, so every client gets it.",
            ),
            ["ts-mcp-progress", "py-mcp-progress", "mcp-progress-acp"],
        ),
        _question(
            3,
            _face(
                "Delegated approvals",
                "Should a delegated approval keep a link to the approval that started it?",
                ["Yes, a public link", "No, keep it private"],
                "The cancel and denial parts both need it, and it adds no stored field.",
            ),
            ["py-child-interrupt-origin", "py-mcp-progress"],
        ),
    ],
)

#: A design-questions packet from before faces: long, cut summaries and one choice each.
LEGACY = _packet(
    headline="Needs your call: 2 design questions on 3 units; Approve accepts every recommendation (#6224)",
    needs_you=[
        {
            "id": "question-1",
            "kind": "open_question",
            "summary": "Which loader API should carry the callbacks: two keywords on load_servers, "
            "one defaults mapping like the TypeScript client, or a loader obj…",
            "detail": "Units: py-mcp-loader-callbacks\nRecommendation: Two keyword-only parameters.",
            "choices": [
                "Two keyword-only parameters, elicitation_callback and progress_callback. They "
                "mirror the constructo…"
            ],
        },
        {
            "id": "question-2",
            "kind": "open_question",
            "summary": "Approve the supported association for delegated Python approvals?",
            "detail": "Units: a, b\nRecommendation: Add it (see src/strands/agent/agent.py:230).",
            "choices": [
                "Add Interrupt.source_interrupt_id(tool_use_id) in src/strands/types/interrupt.py"
            ],
        },
    ],
)

RESULT = _packet(
    pipeline="implement",
    subject={**SUBJECT, "number": 7123, "title": "Retry timeouts in the Bedrock model"},
    verdict="ready",
    headline="Ready to merge: retries timeouts in the Bedrock model (#7123)",
    details={
        "changes": ["src/strands/models/bedrock.py: retries a timed-out call", "tests: 4 new"],
        "checks": [f"check {k}: pass" for k in range(1, 11)],
        "findings": [
            {"id": f"f{k}", "tier": "white", "title": f"Nit {k}: naming", "status": "open"}
            for k in range(1, 6)
        ],
        "issue_drafts": [],
        "review": None,
        "diff_url": "https://github.com/o/sdk/compare/main...f:b",
    },
    on_approve=[
        {
            "kind": "open_pull_request",
            "repo": "o/sdk",
            "head": "f:b",
            "base": "main",
            "title": "t",
            "body": "b",
        }
    ],
)

REVIEW = _packet(
    pipeline="review-others",
    subject={**SUBJECT, "number": 7569, "title": "Add streaming tool results"},
    verdict="review_ready",
    headline="Review ready: requests changes, 2 inline comments (#7569)",
    details={
        "changes": [],
        "checks": ["tests: pass"],
        "findings": [
            {"id": "f1", "tier": "red", "title": "Stream never closes on error", "status": "open"}
        ],
        "issue_drafts": [],
        "review": {
            "event": "request_changes",
            "body": "**Requesting changes.** The stream never closes when a tool raises.",
            "comments": [
                {
                    "path": "src/strands/tools/stream.py",
                    "line": 42,
                    "body": "Close the stream here.",
                },
                {
                    "path": "src/strands/tools/stream.py",
                    "line": 88,
                    "body": "This swallows the error.",
                },
            ],
        },
    },
    on_approve=[
        {
            "kind": "post_review",
            "repo": "o/sdk",
            "number": 7569,
            "commit_id": "abc",
            "review": {"event": "request_changes", "body": "b", "comments": [{}, {}]},
        }
    ],
)

NEEDS_YOU = _packet(
    pipeline="review-own",
    subject={**SUBJECT, "number": 7600, "title": "Session manager cleanup"},
    verdict="needs_decision",
    headline="Needs your call: a dispute and a risk (#7600)",
    needs_you=[
        {
            "id": "f3",
            "kind": "dispute",
            "summary": "The cleanup races a concurrent save when two agents share a session",
            "detail": "Fixer: …\nArbiter: …",
            "choices": ["fix", "dismiss"],
        },
        {
            "id": "risk-1",
            "kind": "unverified_risk",
            "summary": "Adds a subprocess call on Windows",
            "detail": "…",
            "choices": [],
        },
    ],
    on_approve=[{"kind": "push_branch", "repo": "o/sdk", "branch": "b", "commit": "c"}],
)

STUCK = _packet(
    verdict="stopped",
    headline="Stopped: the plan critics still object after every angle (#6224)",
    needs_you=[
        {
            "id": "stuck",
            "kind": "stuck",
            "summary": "3 items still open after every angle",
            "detail": "Attempts: …",
            "choices": [],
        }
    ],
)

DIGEST = {
    "run_id": EPIC,
    "subject": SUBJECT,
    "headline": "28 units: 2 published, 3 running",
    "summary": "Split by SDK and feature, so each part is one reviewable PR.",
    "units": [
        {
            "id": f"part-{k}",
            "title": f"Part {k} of the integration",
            "depends_on": ["part-1"] if k > 3 else [],
            "status": {
                "state": state,
                **({"reason": "part-2 was discarded"} if state == "blocked" else {}),
            },
        }
        for k, state in enumerate(
            ["published", "published", "running", "running", "running"]
            + ["waiting"] * 21
            + ["blocked", "failed"],
            start=1,
        )
    ],
    "out_of_scope": ["Native Windows isolation: needs its own design"],
    "version": 4,
}

PACKETS = {
    "questions": QUESTIONS,
    "legacy-questions": LEGACY,
    "result": RESULT,
    "review": REVIEW,
    "needs-you": NEEDS_YOU,
    "stuck": STUCK,
}


def _record(packet: dict[str, Any]) -> dict[str, Any]:
    return {"run_id": RUN, "seq": 1, "packet": packet, "portal_url": PORTAL, "state": "awaiting"}


def _snapshot(name: str, value: Any) -> None:
    path = SNAPSHOTS / f"{name}.json"
    text = json.dumps(value, indent=1, ensure_ascii=False, sort_keys=True) + "\n"
    if os.environ.get("UPDATE_SNAPSHOTS"):
        SNAPSHOTS.mkdir(exist_ok=True)
        path.write_text(text)
    assert path.is_file(), f"no snapshot {path.name}: run with UPDATE_SNAPSHOTS=1 and review it"
    assert text == path.read_text(), (
        f"{path.name} differs: rerun with UPDATE_SNAPSHOTS=1 and review"
    )


def _first_screen(packet: dict[str, Any]) -> dict[str, Any]:
    record = _record(packet)
    if sb.packet_kind(packet) in ("questions", "needs_you"):
        return sb.step_modal(record, sb.step_meta(record, _token(), "D1", "1.2"))
    return sb.details_modal(record, {"token": _token(), "channel": "D1", "ts": "1.2", "page": 0})


# --- snapshots ---------------------------------------------------------------------------------


@pytest.mark.parametrize("name", sorted(PACKETS))
def test_every_packet_type_renders_as_its_snapshot(name: str) -> None:
    packet = PACKETS[name]
    _snapshot(f"{name}-message", sb.packet_message(_record(packet), _token()))
    _snapshot(f"{name}-first-screen", _first_screen(packet))


def test_the_epic_digest_renders_as_its_snapshot() -> None:
    _snapshot("digest-message", sb.digest_message(DIGEST))
    _snapshot("digest-parts", sb.parts_modal(DIGEST, 0))


def test_a_decided_packet_renders_as_its_snapshot() -> None:
    outcome = {
        "status": "accepted",
        "decision": {"decision": {"kind": "approve"}, "decided_by": f"slack:{OWNER}"},
    }
    _snapshot("decided-message", sb.decided_message(QUESTIONS, outcome))


# --- the face ------------------------------------------------------------------------------------


def _mrkdwn_text(text: str) -> str:
    text = re.sub(r"<[^|>]+\|([^>]+)>", r"\1", text)
    return text.replace("*", "").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">")


def _message_shape(card: dict[str, Any]) -> list[str]:
    return [b["type"] for b in card["blocks"]]


@pytest.mark.parametrize("name", sorted(PACKETS))
def test_every_message_is_one_bold_line_the_subject_and_the_buttons(name: str) -> None:
    card = sb.packet_message(_record(PACKETS[name]), _token())
    assert _message_shape(card) == ["section", "context", "actions"]
    bold = card["blocks"][0]["text"]["text"]
    assert bold.startswith("*") and "\n" not in bold
    assert len(_mrkdwn_text(bold)) <= sb.HEADLINE
    assert sum(1 for b in card["blocks"] if b["type"] == "context") == 1
    buttons = card["blocks"][2]["elements"]
    assert [b.get("style") for b in buttons].count("primary") == 1
    assert 2 <= len(buttons) <= 4


def test_the_design_questions_message_counts_decisions_and_parts() -> None:
    card = sb.packet_message(_record(QUESTIONS), _token())
    assert card["blocks"][0]["text"]["text"] == "*#6224 needs 3 decisions* · 5 parts waiting"
    labels = [b["text"]["text"] for b in card["blocks"][2]["elements"]]
    assert labels == ["✅ Accept all recommendations", "Review one by one", "Send back"]


def _screens(packet: dict[str, Any]) -> list[dict[str, Any]]:
    record = _record(packet)
    meta = sb.step_meta(record, _token(), "D1", "1.2")
    return [sb.step_modal(record, {**meta, "at": at}) for at in range(len(packet["needs_you"]))]


def _overlong() -> dict[str, Any]:
    long_face = _face(
        "A topic far longer than thirty characters",
        "Should the loader " + "really " * 30 + "do it? It matters a lot.",
        ["An option far longer than thirty characters", "src/strands/agent.py"],
        "Because " + "it is good " * 30,
    )
    return _packet(needs_you=[_question(1, long_face, ["a"])])


@pytest.mark.parametrize("packet", [QUESTIONS, LEGACY, NEEDS_YOU, _overlong()])
def test_every_step_screen_keeps_within_the_face_limits(packet: dict[str, Any]) -> None:
    for screen in _screens(packet):
        blocks = screen["blocks"]
        header = blocks[0]["elements"][0]["text"]
        assert re.fullmatch(r"\d+ of \d+ · .+", header)
        assert len(header.split(" · ", 1)[1]) <= sb.TOPIC
        question = blocks[1]["text"]["text"]
        assert question.startswith("*") and len(_mrkdwn_text(question)) <= sb.QUESTION
        assert len(re.findall(r"[.?!]\s+[A-Z]", question)) == 0
        options = blocks[2]["elements"]
        assert options[-1]["action_id"] == sb.STEP_SKIP
        for option in options[:-1]:
            label = option["text"]["text"].removeprefix("★ ")
            assert len(label) <= sb.OPTION
            assert not re.search(r"\w+\.(py|ts|rs)\b|/", label), label
        assert [o.get("style") for o in options].count("primary") <= 1
        why = [b for b in blocks if b["type"] == "context" and "★" in b["elements"][0]["text"]]
        for line in why:
            assert len(line["elements"][0]["text"].split(": ", 1)[1].strip("_")) <= sb.WHY
        assert {"type": "divider"} in blocks


def test_an_overlong_face_is_cut_cleanly_with_an_ellipsis() -> None:
    face = sb.face_of(_overlong()["needs_you"][0])
    assert face["topic"] == "A topic far longer than…"
    assert face["question"].endswith("…") and "It matters" not in face["question"]
    assert face["options"][0]["label"] == "An option far longer than…"
    # A label that was nothing but a path still names the option.
    assert face["options"][1]["label"] == "Option 2"
    assert face["why"].endswith("…")


def test_a_packet_from_before_faces_is_cut_from_its_own_text() -> None:
    face = sb.face_of(LEGACY["needs_you"][1])
    assert face["topic"] == "Design question"
    assert face["question"] == "Approve the supported association for delegated Python approvals?"
    assert [o["recommended"] for o in face["options"]] == [True]
    assert len(face["options"][0]["label"]) <= sb.OPTION
    assert "src/" not in json.dumps(face)
    # The recommendation itself stands in for the "why" it never had.
    assert face["why_label"] == "★" and face["why"].startswith("Add Interrupt")


# --- the step-through ----------------------------------------------------------------------------


def _click(screen: dict[str, Any], action_id: str) -> dict[str, Any]:
    return {
        "type": "block_actions",
        "user": {"id": OWNER},
        "container": {"type": "view", "view_id": "V1"},
        "view": {
            "id": "V1",
            "hash": "h1",
            "callback_id": screen["callback_id"],
            "private_metadata": screen["private_metadata"],
        },
        "actions": [{"action_id": action_id, "value": "x"}],
    }


def _submit(screen: dict[str, Any], notes: str = "") -> dict[str, Any]:
    return {
        "type": "view_submission",
        "user": {"id": OWNER},
        "view": {
            "callback_id": screen["callback_id"],
            "private_metadata": screen["private_metadata"],
            "state": {"values": {sb.NOTES_BLOCK: {"notes": {"value": notes}}}},
        },
    }


def _walk(packet: dict[str, Any], clicks: list[str]) -> dict[str, Any]:
    record = _record(packet)
    screen = sb.step_modal(record, sb.step_meta(record, _token(), "D1", "1.2"))
    for action_id in clicks:
        action = parse_interaction(_click(screen, action_id), OWNER)
        assert action.kind == "update" and action.view_id == "V1" and action.hash == "h1"
        screen = sb.step_modal(record, action.meta)
    return screen


def test_answers_are_kept_between_screens() -> None:
    choose = sb.STEP_CHOOSE
    screen = _walk(QUESTIONS, [f"{choose}1", sb.STEP_SKIP, sb.STEP_BACK, sb.STEP_BACK])
    meta = json.loads(screen["private_metadata"])
    assert (meta["at"], meta["answers"]) == (0, [1, -1, None])
    labels = [b["text"]["text"] for b in screen["blocks"][2]["elements"]]
    assert labels == ["★ Two keyword arguments", "✓ One defaults mapping", "Skip"]
    screen = _walk(QUESTIONS, [f"{choose}1", sb.STEP_SKIP])
    assert screen["blocks"][0]["elements"][0]["text"] == "3 of 3 · Delegated approvals"
    screen = _walk(QUESTIONS, [f"{choose}1", sb.STEP_SKIP, sb.STEP_BACK])
    assert "✓ Skip" in json.dumps(screen, ensure_ascii=False)


def test_the_last_screen_sends_every_answer() -> None:
    choose = sb.STEP_CHOOSE
    every = _walk(QUESTIONS, [f"{choose}0", f"{choose}0", f"{choose}0"])
    assert every["submit"]["text"] == "Accept all"
    accepted = parse_interaction(_submit(every), OWNER)
    assert (accepted.kind, accepted.decision, accepted.items) == ("decide", {"kind": "approve"}, [])
    mixed = _walk(QUESTIONS, [f"{choose}0", f"{choose}2", sb.STEP_SKIP])
    assert mixed["submit"]["text"] == "Send answers"
    assert "1 skipped, asked again later" in json.dumps(mixed)
    sent = parse_interaction(_submit(mixed), OWNER)
    assert sent.decision == {"kind": "send_back", "notes": ""}
    assert sent.items == [{"item": 0, "choice": 0}, {"item": 1, "choice": 2}]
    with_notes = parse_interaction(_submit(every, "PNG only, please"), OWNER)
    assert with_notes.decision == {"kind": "send_back", "notes": "PNG only, please"}
    nothing = _walk(QUESTIONS, [sb.STEP_SKIP, sb.STEP_SKIP, sb.STEP_SKIP])
    assert parse_interaction(_submit(nothing), OWNER).kind == "invalid"


def test_a_needs_you_step_through_never_approves() -> None:
    screen = _walk(NEEDS_YOU, [f"{sb.STEP_CHOOSE}0", sb.STEP_SKIP])
    action = parse_interaction(_submit(screen), OWNER)
    assert action.decision["kind"] == "send_back" and action.items == [{"item": 0, "choice": 0}]


def test_tampered_step_metadata_is_refused() -> None:
    screen = sb.step_modal(
        _record(QUESTIONS), sb.step_meta(_record(QUESTIONS), _token(), "D1", "1")
    )
    meta = json.loads(screen["private_metadata"])
    for bad in ({**meta, "at": 9}, {**meta, "answers": [0]}, {**meta, "extra": 1}):
        with pytest.raises(Unauthorized):
            parse_interaction(
                _click({**screen, "private_metadata": json.dumps(bad)}, sb.STEP_NEXT), OWNER
            )


class FakeApi:
    def __init__(self, record: dict[str, Any]) -> None:
        self.record = record

    def get_packet(self, run_id: str, seq: int, *, timeout: float = 10) -> dict[str, Any]:
        return self.record

    def get_digest(self, run_id: str) -> dict[str, Any]:
        return {"run_id": run_id, "digest": DIGEST}


def test_the_head_shows_the_next_screen_in_place() -> None:
    calls: list[tuple[str, dict[str, Any]]] = []

    def post(method: str, payload: dict[str, Any], token: str) -> dict[str, Any]:
        calls.append((method, payload))
        return {"ok": True}

    head = SlackHead(owner=OWNER, slack=SlackApi("xoxb", post), api=FakeApi(_record(QUESTIONS)))  # type: ignore[arg-type]
    record = _record(QUESTIONS)
    first = sb.step_modal(record, sb.step_meta(record, _token(), "D1", "1.2"))
    assert head.interact(_click(first, f"{sb.STEP_CHOOSE}1"), lambda: None) == (200, {})
    method, payload = calls[-1]
    assert (method, payload["view_id"], payload["hash"]) == ("views.update", "V1", "h1")
    assert payload["view"]["blocks"][0]["elements"][0]["text"] == "2 of 3 · MCP progress"
    parts = sb.digest_message(DIGEST)["blocks"][2]["elements"][0]
    click = {
        "type": "block_actions",
        "user": {"id": OWNER},
        "trigger_id": "t1",
        "container": {"channel_id": "D1", "message_ts": "1.2"},
        "actions": [{"action_id": parts["action_id"], "value": parts["value"]}],
    }
    head.interact(click, lambda: None)
    assert [m for m, _ in calls[-2:]] == ["views.open", "views.update"]
    assert calls[-1][1]["view"]["title"]["text"] == "#6224 parts"


# --- paging ----------------------------------------------------------------------------------


def test_long_details_and_parts_are_paged_never_dumped() -> None:
    pages = sb.detail_pages(RESULT)
    assert len(pages) == 1 + 2 + 2  # summary, 10 checks, 5 findings
    for page in pages:
        text = json.dumps([b for b in page if b])
        assert text.count("• ") <= max(sb.CHECKS_PER_PAGE, sb.FINDINGS_PER_PAGE)
    review = sb.detail_pages(REVIEW)
    assert sum("Comment on" in json.dumps(p) for p in review) == 2
    parts = sb.parts_pages(DIGEST)
    assert len(parts) == 4 + 1  # 28 parts, then out of scope
    last = sb.parts_modal(DIGEST, 99)
    assert last["blocks"][0]["elements"][0]["text"] == "5 of 5"
    assert [e["action_id"] for e in last["blocks"][-1]["elements"]] == [sb.PAGE_BACK]
