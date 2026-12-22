"""Who a ``slack_dm`` job's runs reach: people-directory rows, checked on a write and on every run.

A job's ``notify`` names up to :data:`MAX_RECIPIENTS` person ids. A write that sets them needs each
to be an enabled row with a Slack id (:func:`refusal`). Each run resolves them again
(:func:`resolve`): anyone the directory no longer admits is dropped, and an unreadable directory
sends nobody anything. The run's payload carries the resolved Slack user ids
(``core.context.SCHEDULED_DELIVERY_KEY``), and the agent runtime posts the run's final reply to each.
"""

from __future__ import annotations

import logging
from collections.abc import Iterable, Sequence
from dataclasses import dataclass
from typing import Any

from strandly.ops.people import DirectoryError, PeopleDirectory, Person
from strandly.ops.schedules.model import Actor, Job, Revision

logger = logging.getLogger(__name__)

KIND = "slack_dm"
MAX_RECIPIENTS = 10

# What a footer says for an actor the directory does not name, by actor namespace.
_ACTOR_LABELS = {
    "portal": "a portal user",
    "slack": "a Slack user",
    "github-actions": "a GitHub Actions workflow",
    "system": "a scheduled run",
    "iam": "an operator",
}

DM_INSTRUCTION = (
    "\n\nWhen you are done, your final reply is sent as a Slack DM to {names}. Write it as that "
    "message, in Slack mrkdwn, and do not send it yourself."
)


@dataclass(frozen=True)
class Delivery:
    """The recipients a run's final reply goes to, and the names its footer credits."""

    job_id: str
    job_name: str
    recipients: tuple[Person, ...]
    scheduled_by: str
    edited_by: str | None = None

    def instruction(self) -> str:
        """The run-prompt line naming the recipients."""
        names = [p.name or p.person_id for p in self.recipients]
        listed = names[0] if len(names) == 1 else f"{', '.join(names[:-1])} and {names[-1]}"
        return DM_INSTRUCTION.format(names=listed)

    def payload(self) -> dict[str, Any]:
        """The run payload's ``scheduledDelivery`` value: Slack user ids, never person fields."""
        value: dict[str, Any] = {
            "slackUsers": [p.slack_user_id for p in self.recipients],
            "jobId": self.job_id,
            "jobName": self.job_name,
            "scheduledBy": self.scheduled_by,
        }
        if self.edited_by:
            value["editedBy"] = self.edited_by
        return value


def refusal(directory: PeopleDirectory | None, people: Sequence[str]) -> str | None:
    """Why a job may not send Slack DMs to ``people``, or ``None`` when each is an enabled row
    with a Slack id. A directory that is off or cannot be read refuses."""
    if directory is None or not directory.enabled:
        return "the people directory is not available, so Slack DM recipients cannot be checked"
    for person_id in people:
        try:
            person = directory.get(person_id)
        except DirectoryError:
            logger.warning("schedules: checking recipient %s failed", person_id, exc_info=True)
            return "the people directory could not be read to check the Slack DM recipients; try again"
        problem = _unreachable(person)
        if problem:
            return f"Slack DM recipient {person_id!r} {problem}"
    return None


def _unreachable(person: Person | None) -> str | None:
    if person is None:
        return "is not in the people directory"
    if not person.enabled:
        return "is disabled in the people directory"
    if not person.slack_user_id:
        return "has no Slack id in the people directory"
    return None


def last_editor(revisions: Iterable[Revision]) -> Actor | None:
    """Who last changed the job's definition since it was created (``revisions`` newest first): the
    actor of its latest update or revert. Pauses, resumes and unsubscribes are not edits."""
    for rev in revisions:
        if rev.action in ("update", "revert"):
            return rev.actor
        if rev.action == "create":
            return None
    return None


def actor_name(directory: PeopleDirectory | None, actor: Actor) -> str:
    """The name a footer credits ``actor`` with: its directory row's name when one is bound to a
    portal user or names the person, else a label for its kind. Never raises."""
    namespace, _, rest = actor.actor.partition(":")
    person = None
    if directory is not None and directory.enabled:
        try:
            if namespace == "portal":
                person = directory.find_by_cognito(rest)
            elif namespace == "person":
                person = directory.get(rest)
        except DirectoryError:
            logger.warning("scheduled: naming %s failed; using a label", actor.actor, exc_info=True)
    if person is not None:
        return person.name or person.person_id
    if namespace == "github" and rest:
        return f"@{rest}"
    if namespace == "person" and rest:
        return rest
    return _ACTOR_LABELS.get(namespace, "a teammate")


def resolve(directory: PeopleDirectory | None, job: Job, editor: Actor | None) -> Delivery | None:
    """The recipients the directory still admits for ``job``'s run, or ``None`` when it sends no DM.

    Drops a missing, disabled or Slack-less person, and gives up on everyone when the directory is
    off or a read fails, logging a WARNING either way. ``editor`` is :func:`last_editor`'s answer.
    """
    target = job.notify
    if target is None or target.kind != KIND:
        return None
    if directory is None or not directory.enabled:
        logger.warning("scheduled: job %r has Slack DM recipients but no people directory; it sends no DM", job.id)
        return None
    kept: list[Person] = []
    for person_id in target.people:
        try:
            person = directory.get(person_id)
        except DirectoryError as e:
            logger.warning("scheduled: job %r could not read the people directory (%s); it sends no DM", job.id, e)
            return None
        problem = _unreachable(person)
        if person is None or problem is not None:
            logger.warning("scheduled: job %r drops recipient %s: %s", job.id, person_id, problem)
            continue
        if all(p.slack_user_id != person.slack_user_id for p in kept):
            kept.append(person)
    if not kept:
        logger.warning("scheduled: job %r has no recipient left; it sends no DM", job.id)
        return None
    scheduled_by = actor_name(directory, job.created_by)
    edited_by = None
    if editor is not None and editor.actor != job.created_by.actor:
        edited_by = actor_name(directory, editor)
    return Delivery(
        job.id, job.name, tuple(kept), scheduled_by, edited_by if edited_by != scheduled_by else None
    )
