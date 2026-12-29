"""GitHub triggers: which events start which pipeline, keyed so a repeat starts nothing."""

from __future__ import annotations

import json
from typing import Any

import pytest

from fake_pipelines import ORCHESTRATOR, FakeGitHub, FakeLambda, MemoryStore
from strandly.ops.pipelines import model
from strandly.ops.pipelines.github import TRIGGER_RULES, GitHub
from strandly.ops.pipelines.publish import marker
from strandly.ops.pipelines.runs import Runs
from strandly.ops.pipelines.triggers import Poller

REPO = "acme/widgets"
SHA = "d" * 40
FIRST_POLL = "2026-12-26T10:00:00Z"
NOW = "2026-12-26T12:00:00Z"
AFTER = "2026-12-26T11:00:00Z"
BEFORE = "2026-12-26T09:00:00Z"
LATER = "2026-12-26T13:00:00Z"


class World:
    def __init__(self) -> None:
        self.gh = FakeGitHub()
        self.store = MemoryStore()
        self.store.started_at = FIRST_POLL
        self.lambda_ = FakeLambda()
        self.pulls: list[dict[str, Any]] = []
        self.issues: list[dict[str, Any]] = []
        self.gh.on("GET", f"/repos/{REPO}/pulls", lambda q, b: self.pulls)
        self.gh.on("GET", f"/repos/{REPO}/issues", lambda q, b: self.issues)

    def poll(self) -> list[str]:
        poller = Poller(
            GitHub("token", TRIGGER_RULES, frozenset({REPO}), send=self.gh, sleep=lambda _s: None),
            self.store,  # type: ignore[arg-type]
            Runs(self.store, self.lambda_, ORCHESTRATOR),  # type: ignore[arg-type]
            repos=frozenset({REPO}),
            owner="Owner1",
            label="factory",
        )
        return poller.poll(NOW)

    def events(self, number: int, events: list[dict[str, Any]]) -> None:
        self.gh.on("GET", f"/repos/{REPO}/issues/{number}/events", events)

    def started(self) -> list[dict[str, Any]]:
        return [json.loads(i["Payload"]) for i in self.lambda_.invokes]


@pytest.fixture
def w() -> World:
    return World()


def _pull(number: int, author: str, **extra: Any) -> dict[str, Any]:
    return {
        "number": number,
        "user": {"login": author},
        "draft": False,
        "requested_reviewers": [],
        "created_at": BEFORE,
        "body": "",
        **extra,
    }


def test_a_review_requested_from_the_owner_starts_review_others_once(w: World) -> None:
    w.pulls = [_pull(5, "contributor", requested_reviewers=[{"login": "owner1"}])]
    w.events(
        5,
        [
            {
                "id": 11,
                "event": "review_requested",
                "created_at": AFTER,
                "requested_reviewer": {"login": "Owner1"},
            },
            {
                "id": 10,
                "event": "review_requested",
                "created_at": AFTER,
                "requested_reviewer": {"login": "someone"},
            },
        ],
    )
    assert w.poll() == [f"github:review_requested:{REPO}#5:11"]
    assert w.poll() == []
    (start,) = w.started()
    assert start["pipeline"] == "review-others" and start["trigger"] == "github:review_requested"
    assert start["subject"] == {"repo": REPO, "number": 5, "pull_request": True}


def test_a_re_request_is_a_new_event(w: World) -> None:
    w.pulls = [_pull(5, "contributor", requested_reviewers=[{"login": "owner1"}])]
    w.events(
        5,
        [
            {
                "id": 11,
                "event": "review_requested",
                "created_at": AFTER,
                "requested_reviewer": {"login": "owner1"},
            }
        ],
    )
    w.poll()
    w.events(
        5,
        [
            {
                "id": 11,
                "event": "review_requested",
                "created_at": AFTER,
                "requested_reviewer": {"login": "owner1"},
            },
            {
                "id": 12,
                "event": "review_requested",
                "created_at": NOW,
                "requested_reviewer": {"login": "owner1"},
            },
        ],
    )
    assert w.poll() == [f"github:review_requested:{REPO}#5:12"]


def test_the_owner_opening_a_pr_starts_review_own_and_marking_one_ready_starts_another(
    w: World,
) -> None:
    w.pulls = [_pull(6, "owner1", created_at=AFTER)]
    w.events(6, [])
    assert w.poll() == [f"github:pr_opened:{REPO}#6:opened"]
    w.events(6, [{"id": 21, "event": "ready_for_review", "created_at": NOW}])
    assert w.poll() == [f"github:pr_ready:{REPO}#6:ready:21"]
    assert [s["pipeline"] for s in w.started()] == ["review-own", "review-own"]


def test_drafts_factory_prs_and_others_prs_do_not_start_review_own(w: World) -> None:
    w.pulls = [
        _pull(7, "owner1", draft=True, created_at=AFTER),
        _pull(8, "owner1", created_at=AFTER, body=f"Fixes #3\n\n{marker('r-' + 'a' * 32, 1, 1)}"),
        _pull(9, "contributor", created_at=AFTER),
    ]
    assert w.poll() == []


def test_the_factory_label_starts_implement_and_issues_only(w: World) -> None:
    w.issues = [
        {"number": 3, "labels": [{"name": "factory"}]},
        {"number": 4, "labels": [{"name": "factory"}], "pull_request": {}},
    ]
    w.events(
        3,
        [
            {"id": 31, "event": "labeled", "created_at": AFTER, "label": {"name": "bug"}},
            {"id": 32, "event": "labeled", "created_at": AFTER, "label": {"name": "factory"}},
        ],
    )
    assert w.poll() == [f"github:labeled:{REPO}#3:32"]
    (start,) = w.started()
    assert start["pipeline"] == "implement" and start["subject"]["pull_request"] is False
    query = next(q for m, p, q, _ in w.gh.sent("GET") if p == f"/repos/{REPO}/issues")
    assert query["labels"] == "factory"


def test_events_from_before_the_first_poll_never_start_a_backlog(w: World) -> None:
    w.pulls = [
        _pull(5, "contributor", requested_reviewers=[{"login": "owner1"}]),
        _pull(6, "owner1"),
    ]
    w.issues = [{"number": 3}]
    w.events(
        5,
        [
            {
                "id": 11,
                "event": "review_requested",
                "created_at": BEFORE,
                "requested_reviewer": {"login": "owner1"},
            }
        ],
    )
    w.events(6, [])
    w.events(
        3, [{"id": 32, "event": "labeled", "created_at": BEFORE, "label": {"name": "factory"}}]
    )
    assert w.poll() == []
    assert w.lambda_.invokes == []


def test_a_failed_start_is_retried_on_the_next_poll(w: World) -> None:
    from fake_pipelines import client_error

    w.issues = [{"number": 3}]
    w.events(3, [{"id": 32, "event": "labeled", "created_at": AFTER, "label": {"name": "factory"}}])
    w.lambda_.invoke_error = client_error("ServiceException", "Invoke")
    assert w.poll() == []
    w.lambda_.invoke_error = None
    assert w.poll() == []  # the run item exists, so this poll resends it without creating it
    assert (
        len(w.lambda_.invokes) == 1
        and w.store.runs[model.run_id_for(f"github:labeled:{REPO}#3:32")]["invoked"]
    )


# ---- PO2: watched pull requests --------------------------------------------------------------


def _watched(w: World, **pull: Any) -> None:
    w.store.watch(REPO, 31, run_id="r-" + "a" * 32, pipeline="implement", since=FIRST_POLL)
    w.gh.on(
        "GET",
        f"/repos/{REPO}/pulls/31",
        {"number": 31, "state": "open", "head": {"sha": SHA}, **pull},
    )
    w.gh.on(
        "GET",
        f"/repos/{REPO}/commits/{SHA}/check-runs",
        {"check_runs": [{"conclusion": "success"}]},
    )
    w.gh.on("GET", f"/repos/{REPO}/commits/{SHA}/status", {"statuses": []})
    for path in ("issues/31/comments", "pulls/31/comments", "pulls/31/reviews"):
        w.gh.on("GET", f"/repos/{REPO}/{path}", [])


def test_a_new_ci_failure_on_a_watched_pr_starts_one_review_own_round(w: World) -> None:
    _watched(w)
    assert w.poll() == []
    w.gh.on(
        "GET",
        f"/repos/{REPO}/commits/{SHA}/check-runs",
        {"check_runs": [{"conclusion": "failure"}]},
    )
    (key,) = w.poll()
    assert key == f"github:watch:{REPO}#31:{SHA}:-"
    assert (
        w.started()[0]["pipeline"] == "review-own"
        and w.started()[0]["trigger"] == "github:ci_failed"
    )
    w.lambda_.statuses[model.run_id_for(key)] = "SUCCEEDED"
    assert w.poll() == []  # the same failing commit does not start another round


def test_a_failing_commit_status_counts_as_ci(w: World) -> None:
    _watched(w)
    w.gh.on("GET", f"/repos/{REPO}/commits/{SHA}/status", {"statuses": [{"state": "error"}]})
    assert len(w.poll()) == 1


def test_new_review_comments_by_others_start_a_round_and_the_owners_and_bots_do_not(
    w: World,
) -> None:
    _watched(w)
    w.gh.on(
        "GET",
        f"/repos/{REPO}/pulls/31/comments",
        [
            {"id": 1, "created_at": AFTER, "user": {"login": "owner1"}},
            {"id": 2, "created_at": AFTER, "user": {"login": "ci-bot", "type": "Bot"}},
            {"id": 3, "created_at": BEFORE, "user": {"login": "maintainer"}},
        ],
    )
    w.gh.on(
        "GET",
        f"/repos/{REPO}/pulls/31/reviews",
        [
            {
                "id": 4,
                "submitted_at": AFTER,
                "user": {"login": "maintainer"},
                "state": "APPROVED",
                "body": "",
            }
        ],
    )
    assert w.poll() == []
    w.gh.on(
        "GET",
        f"/repos/{REPO}/issues/31/comments",
        [{"id": 5, "created_at": AFTER, "user": {"login": "maintainer"}}],
    )
    (key,) = w.poll()
    assert w.started()[0]["trigger"] == "github:review_comments"
    assert w.store.get_watch(REPO, 31)["since"] == AFTER
    w.lambda_.statuses[model.run_id_for(key)] = "SUCCEEDED"
    assert w.poll() == []  # nothing newer than the round's comments


def test_no_round_starts_while_the_last_one_still_runs(w: World) -> None:
    _watched(w)
    w.gh.on(
        "GET",
        f"/repos/{REPO}/commits/{SHA}/check-runs",
        {"check_runs": [{"conclusion": "timed_out"}]},
    )
    (key,) = w.poll()
    w.lambda_.statuses[model.run_id_for(key)] = "RUNNING"
    w.gh.on(
        "GET",
        f"/repos/{REPO}/issues/31/comments",
        [{"id": 5, "created_at": LATER, "user": {"login": "maintainer"}}],
    )
    assert w.poll() == []
    w.lambda_.statuses[model.run_id_for(key)] = "SUCCEEDED"
    assert len(w.poll()) == 1  # the comment waited for the round to finish


def test_a_closed_pr_is_no_longer_watched(w: World) -> None:
    _watched(w, state="closed")
    assert w.poll() == []
    assert w.store.get_watch(REPO, 31) is None
