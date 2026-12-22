"""Post a ``slack_dm`` job's final reply to each of its recipients as a Slack DM.

The scheduled invoker resolves the recipients from the people directory for every run and sends
their Slack user ids as the payload's ``scheduledDelivery`` (``ops/schedules/recipients.py``). The
platform, never the model, posts here, once the run's turn completes: ``chat.postMessage`` with the
user id as the channel, which the bot token's ``chat:write`` covers.
"""

from __future__ import annotations

import logging
import re
from dataclasses import dataclass
from typing import Any

from strandly.core.config import SlackSettings
from strandly.core.context import (
    SCHEDULED_DELIVERY_KEY,
    SCHEDULED_TRIGGER_PREFIX,
    TRIGGER_SOURCE_KEY,
    WATCH_ID_KEY,
)
from strandly.ops.schedules.recipients import MAX_RECIPIENTS
from strandly.tools.slack import post_message

logger = logging.getLogger(__name__)

# A person's Slack user id (``U``/``W``): never a bot, a channel or a DM channel id.
_SLACK_USER_RE = re.compile(r"^[UW][A-Z0-9]{1,31}$")
# Mirrors the schedules service's job id rule.
_JOB_ID_RE = re.compile(r"^[a-z0-9][a-z0-9-]{0,47}$")
_LINE_BREAKING = re.compile(r"[\s\x00-\x1f\x7f\u2028\u2029\u0085]+")
# Slack caps a section block's text at 3000 characters.
_SECTION_CHARS = 3000
REPLY_MAX_CHARS = 12000
_CUT_NOTE = "\n\n_The reply is cut short here; the whole reply is in the run's session._"


@dataclass(frozen=True)
class ScheduledDelivery:
    """Who a scheduled run's final reply goes to, and the names its footer credits."""

    job_id: str
    job_name: str
    scheduled_by: str
    edited_by: str
    slack_users: tuple[str, ...]


def _one_line(value: Any, limit: int = 80) -> str:
    text = _LINE_BREAKING.sub(" ", value).strip() if isinstance(value, str) else ""
    return text if len(text) <= limit else text[: limit - 1] + "…"


def delivery_of(payload: Any) -> ScheduledDelivery | None:
    """The DM delivery ``payload`` asks for, or ``None``.

    Honored only on a scheduled run of the job it names (``triggerSource`` ``scheduled:<jobId>``,
    or with ``:manual`` / ``:late``) and never on a check job's wake-up (``watchId``), which replays
    the trigger source of the run that armed it. A malformed value is refused whole.
    """
    if not isinstance(payload, dict) or SCHEDULED_DELIVERY_KEY not in payload:
        return None
    value = payload.get(SCHEDULED_DELIVERY_KEY)
    value = value if isinstance(value, dict) else {}
    job_id = value.get("jobId")
    source = payload.get(TRIGGER_SOURCE_KEY)
    if (
        not isinstance(job_id, str)
        or not _JOB_ID_RE.match(job_id)
        or WATCH_ID_KEY in payload
        or source not in {f"{SCHEDULED_TRIGGER_PREFIX}{job_id}{end}" for end in ("", ":manual", ":late")}
    ):
        logger.warning("scheduled delivery: ignored on trigger %r, not a scheduled run of its job",
                       _one_line(source))
        return None
    users = value.get("slackUsers")
    if (
        not isinstance(users, list)
        or not 1 <= len(users) <= MAX_RECIPIENTS
        or len(set(map(str, users))) != len(users)
        or not all(isinstance(u, str) and _SLACK_USER_RE.match(u) for u in users)
    ):
        logger.warning("scheduled delivery: job %r has malformed recipients; nothing is sent", job_id)
        return None
    return ScheduledDelivery(
        job_id=job_id,
        job_name=_one_line(value.get("jobName"), 200) or job_id,
        scheduled_by=_one_line(value.get("scheduledBy")) or "a teammate",
        edited_by=_one_line(value.get("editedBy")),
        slack_users=tuple(users),
    )


def _escape(text: str) -> str:
    """Slack mrkdwn control characters as entities, so a name cannot mention or link anyone."""
    return text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def _sections(text: str) -> list[str]:
    """``text`` in section-sized pieces, cut at a line break where one is close."""
    pieces: list[str] = []
    while len(text) > _SECTION_CHARS:
        cut = text.rfind("\n", _SECTION_CHARS // 2, _SECTION_CHARS)
        cut = cut if cut > 0 else _SECTION_CHARS
        pieces.append(text[:cut])
        text = text[cut:].lstrip("\n")
    return [*pieces, text] if text else pieces


def message(delivery: ScheduledDelivery, reply: str) -> dict[str, Any]:
    """The ``chat.postMessage`` body without its ``channel``: the job name in bold, the reply as
    the model wrote it (Slack mrkdwn), and a footer crediting who scheduled and last edited it."""
    name = _escape(delivery.job_name)
    body = reply.strip()
    if len(body) > REPLY_MAX_CHARS:
        body = body[:REPLY_MAX_CHARS].rstrip() + _CUT_NOTE
    footer = f"Scheduled by {_escape(delivery.scheduled_by)}"
    if delivery.edited_by:
        footer += f" · edited by {_escape(delivery.edited_by)}"
    blocks: list[dict[str, Any]] = [{"type": "section", "text": {"type": "mrkdwn", "text": f"*{name}*"}}]
    blocks += [{"type": "section", "text": {"type": "mrkdwn", "text": piece}} for piece in _sections(body)]
    blocks.append({"type": "context", "elements": [{"type": "mrkdwn", "text": footer}]})
    return {
        "text": _one_line(f"{name}: {body}", 300),
        "blocks": blocks,
        "unfurl_links": False,
        "unfurl_media": False,
    }


def deliver(
    settings: SlackSettings, delivery: ScheduledDelivery, reply: str, *, task_id: str, session_id: str,
) -> int:
    """Post ``reply`` to each recipient and return how many posts landed. A failed post is logged
    and the rest still go out (``post_message`` never raises)."""
    if not settings.bot_token:
        logger.warning("scheduled delivery: job %r has no Slack bot token; nothing is sent (task_id=%s)",
                       delivery.job_id, task_id)
        return 0
    if not reply.strip():
        logger.warning("scheduled delivery: job %r ended with no reply; nothing is sent (task_id=%s)",
                       delivery.job_id, task_id)
        return 0
    body = message(delivery, reply)
    logger.info("scheduled delivery: job %r to %d recipient(s) (task_id=%s session=%s)",
                delivery.job_id, len(delivery.slack_users), task_id, session_id)
    sent = 0
    for user in delivery.slack_users:
        ts, error = post_message(settings, {**body, "channel": user})
        if ts is None:
            logger.warning("scheduled delivery: job %r to %s failed: %s (task_id=%s)",
                           delivery.job_id, user, error, task_id)
        else:
            sent += 1
    logger.info("scheduled delivery: job %r sent %d of %d (task_id=%s session=%s)",
                delivery.job_id, sent, len(delivery.slack_users), task_id, session_id)
    return sent
