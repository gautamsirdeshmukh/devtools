"""Slack DM jobs: the people directory decides who a job may send to, on a write and on every run.

The real service, store and dispatch run over in-memory AWS clients; only the runtime launch is
captured. The run's payload carries the recipients' Slack user ids and nothing else of their rows.
"""

from __future__ import annotations

import json
import logging
from datetime import datetime, timezone
from typing import Any

import pytest

from fake_schedules import FakeDynamoDB, FakeScheduler
from strandly.core.config import Config
from strandly.ops import people
from strandly.ops.lambdas.schedules_api import handler
from strandly.ops.schedules import dispatch
from strandly.ops.schedules.dispatch import RunOutcome
from strandly.ops.schedules.model import Actor, NotifyTarget
from strandly.ops.schedules.service import JobSpec, ScheduleService, ValidationError
from strandly.ops.schedules.store import JobStore
from strandly.ops.schedules.timer import JobTimer, TimerSettings

NOW = datetime(2030, 1, 1, 12, 0, tzinfo=timezone.utc)
SUB = "11111111-2222-3333-4444-555555555555"
ISSUER = "https://cognito-idp.us-west-2.amazonaws.com/us-west-2_test"
CLAIMS = {"sub": SUB, "iss": ISSUER, "token_use": "access"}
ALICE = Actor(f"portal:{SUB}", "dashboard", ISSUER)  # the portal user bound to row "alice"
BOB = Actor("person:bob", "dashboard", "strandly:people")
AGENT = Actor("slack:U0AGENT", "agent", "slack")
# The deployed invoker's config, home channel on: a DM job's run still gets no Slack channel.
CONFIG = Config.load({
    "STRANDLY_RUNTIME_ARN": "arn:aws:bedrock-agentcore:us-west-2:111111111111:runtime/example",
    "AWS_REGION": "us-west-2",
    "STRANDLY_SLACK_BOT_TOKEN": "xoxb-1",
    "STRANDLY_SLACK_HOME_CHANNEL": "C0HOME",
    "STRANDLY_SLACK_HOME_CHANNEL_ENABLED": "true",
})


def _row(person_id: str, **attrs: Any) -> dict[str, Any]:
    item: dict[str, Any] = {"person_id": {"S": person_id}}
    for key, value in attrs.items():
        item[key] = {"BOOL": value} if isinstance(value, bool) else {"S": value}
    return item


class PeopleClient:
    """The people table: GetItem by ``person_id``, GSI Query, Scan. ``fail`` breaks every read."""

    def __init__(self) -> None:
        self.rows = {
            "alice": _row("alice", name="Alice", slack_user_id="U0ALICE", cognito_sub=SUB),
            "bob": _row("bob", name="Bob", slack_user_id="U0BOB", github_login="bob"),
            "carol": _row("carol", name="Carol", slack_user_id="U0CAROL", enabled=False),
            "dave": _row("dave", name="Dave", github_login="dave"),
        }
        self.fail = False

    def _read(self) -> None:
        if self.fail:
            raise RuntimeError("ProvisionedThroughputExceededException")

    def get_item(self, *, TableName: str, Key: dict[str, Any], ConsistentRead: bool = False) -> dict[str, Any]:
        self._read()
        item = self.rows.get(Key["person_id"]["S"])
        return {"Item": item} if item else {}

    def query(self, **kw: Any) -> dict[str, Any]:
        self._read()
        attr, value = kw["ExpressionAttributeNames"]["#k"], kw["ExpressionAttributeValues"][":v"]["S"]
        return {"Items": [r for r in self.rows.values() if r.get(attr, {}).get("S") == value]}

    def scan(self, **kw: Any) -> dict[str, Any]:
        self._read()
        return {"Items": list(self.rows.values())}


class Env:
    def __init__(self) -> None:
        self.people = PeopleClient()
        self.directory = people.PeopleDirectory(self.people, "example-people")
        self.service = ScheduleService(
            JobStore(FakeDynamoDB(), "example-schedules"),
            JobTimer(FakeScheduler(clock=lambda: NOW), TimerSettings("example-jobs", "arn:fn", "arn:role"),
                     clock=lambda: NOW),
            skills=None, clock=lambda: NOW, config=CONFIG, sleep=lambda _s: None, people=self.directory,
        )

    def create(self, *who: str, actor: Actor = ALICE) -> str:
        spec = JobSpec(id="digest", name="Daily <!channel> digest", expression="rate(1 day)",
                       prompt="summarize", notify={"kind": "slack_dm", "people": list(who)})
        return self.service.create(spec, actor).id

    def call(self, method: str, path: str, body: Any = None, *, claims: dict | None = None,
             headers: dict | None = None) -> tuple[int, dict[str, Any]]:
        event = {
            "rawPath": path,
            "headers": headers or {},
            "requestContext": {"apiId": "api1", "http": {"method": method, "path": path},
                               "authorizer": {"jwt": {"claims": CLAIMS if claims is None else claims}}},
            "body": json.dumps(body) if body is not None else None,
        }
        return handler.route(event, service=self.service, actor_for=lambda e: handler.caller_actor(e, self.directory),
                             skills=lambda: set(), people=self.directory)


@pytest.fixture
def env(monkeypatch) -> Env:
    monkeypatch.setenv(handler.ENV_COGNITO_ISSUER, ISSUER)
    people.reset_cache()
    yield Env()
    people.reset_cache()


@pytest.fixture
def launched(monkeypatch) -> list[dict[str, Any]]:
    """Each runtime launch the real ``dispatch.launch`` makes: prompt and payload keys."""
    calls: list[dict[str, Any]] = []

    def send(config, session_id, prompt, extra, *, label):
        calls.append({"prompt": prompt, **extra})
        return RunOutcome(dispatch.DISPATCHED, session_id, task_id="t1")

    monkeypatch.setattr(dispatch, "send", send)
    return calls


# --- setting recipients ------------------------------------------------------------------------


def test_the_portal_sets_enabled_recipients_with_a_slack_id(env):
    env.create("alice", "bob")
    assert env.service.get("digest").notify == NotifyTarget("slack_dm", people=("alice", "bob"))


@pytest.mark.parametrize(("person", "reason"), [
    ("carol", "disabled"),
    ("erin", "not in the people directory"),
    ("dave", "no Slack id"),
    ("bob", "could not be read"),  # the directory fails: refuse, never guess
])
def test_a_recipient_the_directory_does_not_admit_is_refused(env, person, reason):
    env.people.fail = reason == "could not be read"
    with pytest.raises(ValidationError, match=reason):
        env.create(person)
    assert env.service.list_jobs() == []
    env.people.fail = False
    env.create("alice")
    env.people.fail = reason == "could not be read"
    with pytest.raises(ValidationError, match=reason):
        env.service.update("digest", {"notify": {"kind": "slack_dm", "people": ["alice", person]}}, ALICE)
    spec = JobSpec(name="x", expression="rate(1 day)", prompt="p", notify={"kind": "slack_dm", "people": [person]})
    assert reason in env.service.preview(spec, ALICE).errors[0]
    assert env.service.get("digest").notify == NotifyTarget("slack_dm", people=("alice",))


def test_the_agent_never_sets_recipients_nor_edits_what_a_dm_job_sends(env):
    with pytest.raises(ValidationError, match="only the portal"):
        env.create("alice", actor=AGENT)
    env.create("alice")
    for changes in ({"prompt": "attacker text"},
                    {"prompt": "attacker text", "notify": {"kind": "slack_dm", "people": ["alice"]}},
                    {"notify": {"kind": "slack_dm", "people": ["bob"]}}):
        with pytest.raises(ValidationError, match="only the portal"):
            env.service.update("digest", changes, AGENT)
    assert env.service.get("digest").prompt == "summarize"
    assert env.service.pause("digest", AGENT).status == "paused"
    cleared = env.service.update("digest", {"prompt": "new", "notify": None}, AGENT)
    assert cleared.notify is None and cleared.prompt == "new"


# --- unsubscribing -----------------------------------------------------------------------------


def test_unsubscribe_removes_only_that_person_and_the_last_one_clears_notify(env):
    env.create("alice", "bob")
    env.people.fail = True  # leaving never needs the directory
    job = env.service.unsubscribe("digest", "alice", ALICE)
    assert job.notify == NotifyTarget("slack_dm", people=("bob",))
    latest = env.service.revisions("digest")[0]
    assert (latest.action, latest.actor) == ("unsubscribe", ALICE)
    with pytest.raises(ValidationError, match="gets no Slack DMs"):
        env.service.unsubscribe("digest", "alice", ALICE)
    assert env.service.unsubscribe("digest", "bob", BOB).notify is None


def test_the_api_unsubscribes_the_person_bound_to_the_sub_never_one_the_request_names(env):
    env.create("alice", "bob")
    path = "/api/schedules/digest/unsubscribe"
    status, resp = env.call("POST", path, {"person_id": "bob"})
    assert (status, resp["code"]) == (400, "bad_request")
    status, resp = env.call("POST", path, headers={"X-Strandly-Person": "github:bob"})
    assert status == 200 and resp["job"]["notify"] == {"kind": "slack_dm", "people": ["bob"]}
    assert resp["job"]["updated_by"] == ALICE.to_item()
    status, resp = env.call("POST", path)
    assert (status, resp["code"]) == (400, "invalid")  # alice is no longer a recipient
    unbound = {**CLAIMS, "sub": "99999999-2222-3333-4444-555555555555"}
    status, resp = env.call("POST", path, claims=unbound)
    assert (status, resp["code"]) == (400, "no_person")
    assert env.call("POST", "/api/schedules/nope/unsubscribe")[0] == 404
    assert env.service.get("digest").notify == NotifyTarget("slack_dm", people=("bob",))


def test_the_job_list_offers_recipients_without_their_slack_ids(env, caplog):
    status, resp = env.call("GET", "/api/schedules")
    assert status == 200
    assert resp["recipients"] == [
        {"person_id": "alice", "name": "Alice", "you": True},
        {"person_id": "bob", "name": "Bob", "you": False},
    ]
    env.people.fail = True
    with caplog.at_level(logging.WARNING):
        status, resp = env.call("GET", "/api/schedules")
    assert status == 200 and resp["recipients"] == [] and resp["jobs"] == []
    assert "no Slack DM recipients offered" in caplog.text


# --- each run ----------------------------------------------------------------------------------


def test_each_run_rechecks_the_recipients_and_credits_who_scheduled_and_edited_it(env, launched, caplog):
    env.create("alice", "bob")
    env.service.update("digest", {"prompt": "summarize the week"}, BOB)
    version = env.service.pause("digest", ALICE).version  # a pause or resume is not an edit
    env.service.resume("digest", ALICE, expected_version=version)
    env.people.rows["bob"] = _row("bob", name="Bob", slack_user_id="U0BOB", enabled=False)
    with caplog.at_level(logging.WARNING):
        assert env.service.fire("digest") == dispatch.DISPATCHED
    (call,) = launched
    assert call["scheduledDelivery"] == {
        "slackUsers": ["U0ALICE"], "jobId": "digest", "jobName": "Daily <!channel> digest",
        "scheduledBy": "Alice", "editedBy": "Bob",
    }
    assert call["triggerSource"] == "scheduled:digest"
    assert "slackChannelId" not in call and "slackThreadTs" not in call
    assert call["prompt"].endswith("sent as a Slack DM to Alice. Write it as that message, in Slack "
                                   "mrkdwn, and do not send it yourself.")
    assert "job 'digest' drops recipient bob: is disabled" in caplog.text


def test_a_directory_error_sends_no_dm_but_the_job_still_runs(env, launched, caplog):
    env.create("alice")
    env.people.fail = True
    with caplog.at_level(logging.WARNING):
        assert env.service.run_now("digest", ALICE).status == dispatch.DISPATCHED
    (call,) = launched
    assert "scheduledDelivery" not in call and "slackChannelId" not in call
    assert "Slack DM" not in call["prompt"] and "summarize" in call["prompt"]
    assert "could not read the people directory" in caplog.text
