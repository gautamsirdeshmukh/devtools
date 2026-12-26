"""Publishing: only approved packets, only allowlisted GitHub operations, never twice."""

from __future__ import annotations

import json
from typing import Any

import pytest

from fake_pipelines import FakeGitHub, FakeLambda, MemoryStore, sample_packet
from strandly.ops.pipelines import publish
from strandly.ops.pipelines.github import PUBLISH_RULES, TRIGGER_RULES, GitHub, GitHubError, Refused
from strandly.ops.pipelines.publish import Publisher, execute, marker

RUN = "r-" + "a" * 32
SHA = "b" * 40
REPOS = frozenset({"acme/widgets", "owner1/widgets"})


def _gh(fake: FakeGitHub, rules: Any = PUBLISH_RULES) -> GitHub:
    return GitHub("token", rules, REPOS, send=fake, sleep=lambda _s: None)


# ---- the allowlist ---------------------------------------------------------------------------


@pytest.mark.parametrize(
    ("method", "path", "query", "body"),
    [
        ("PUT", "/repos/acme/widgets/pulls/1/merge", None, None),  # merging
        ("DELETE", "/repos/acme/widgets/git/refs/heads/feature", None, None),  # deleting a branch
        (
            "PATCH",
            "/repos/acme/widgets/git/refs/heads/feature",
            None,
            {"sha": SHA, "force": True},
        ),  # force push
        ("PATCH", "/repos/acme/widgets/git/refs/heads/feature", None, {"sha": SHA}),
        ("POST", "/repos/acme/widgets/git/refs", None, {"ref": "refs/tags/v1", "sha": SHA}),  # tags
        (
            "POST",
            "/repos/other/repo/issues",
            None,
            {"title": "t", "body": "b"},
        ),  # another repository
        (
            "POST",
            "/repos/acme/widgets/issues",
            None,
            {"title": "t", "body": "b", "assignees": ["x"]},
        ),
        ("PATCH", "/repos/acme/widgets/issues/1", None, {"state": "closed"}),  # closing
        ("POST", "/repos/acme/widgets/issues/1/labels", None, {"labels": ["x"]}),
        ("PATCH", "/repos/acme/widgets", None, {"private": True}),  # repo settings
        ("PUT", "/repos/acme/widgets/collaborators/x", None, None),
        (
            "POST",
            "/repos/acme/widgets/pulls/1/reviews",
            None,
            {"body": "b", "event": "DISMISS", "comments": []},
        ),
        (
            "POST",
            "/repos/acme/widgets/pulls/1/reviews",
            None,
            {
                "body": "b",
                "event": "COMMENT",
                "comments": [{"path": "a", "line": 1, "side": "LEFT", "body": "x"}],
            },
        ),
        ("POST", "/graphql", None, {"query": "mutation"}),
        ("GET", "/user", None, None),
        ("GET", "/repos/acme/widgets/../../user", None, None),
        ("GET", "/repos/acme/widgets/git/ref/heads/a%2F..%2Fb", None, None),
        ("GET", "/repos/acme/widgets/pulls", {"q": "x"}, None),  # unknown query parameter
        ("GET", "/repos/acme/widgets", None, {"x": 1}),  # a body where none is taken
        ("POST", "/repos/acme/widgets/pulls/1/comments/2/replies", None, {"body": 1}),
    ],
)
def test_the_publish_allowlist_refuses_anything_else_and_sends_nothing(
    method: str, path: str, query: Any, body: Any
) -> None:
    fake = FakeGitHub()
    with pytest.raises(Refused):
        _gh(fake).request(method, path, query=query, body=body)
    assert fake.requests == []


@pytest.mark.parametrize(
    ("method", "path", "body"),
    [
        ("POST", "/repos/acme/widgets/issues/1/comments", {"body": "b"}),
        (
            "POST",
            "/repos/acme/widgets/pulls",
            {"title": "t", "head": "owner1:f", "base": "main", "body": "b"},
        ),
        ("PATCH", "/repos/acme/widgets/git/refs/heads/f", {"sha": SHA, "force": False}),
    ],
)
def test_the_trigger_rules_are_read_only(method: str, path: str, body: Any) -> None:
    with pytest.raises(Refused):
        _gh(FakeGitHub(), TRIGGER_RULES).request(method, path, body=body)


def test_allowed_requests_are_sent_and_transient_failures_retried() -> None:
    answers = iter([(502, b'{"message": "bad gateway"}'), (0, b""), (201, b'{"number": 9}')])
    sent: list[str] = []

    def send(request: Any) -> tuple[int, bytes]:
        sent.append(request.full_url)
        status, body = next(answers)
        if status == 0:
            raise OSError("connection reset")
        return status, body

    gh = GitHub("token", PUBLISH_RULES, REPOS, send=send, sleep=lambda _s: None)
    assert gh.request("POST", "/repos/Acme/Widgets/issues/1/comments", body={"body": "b"}) == {
        "number": 9
    }
    assert sent == ["https://api.github.com/repos/Acme/Widgets/issues/1/comments"] * 3


def test_definitive_errors_raise_and_a_missing_resource_reads_as_none() -> None:
    fake = FakeGitHub()
    fake.on("POST", "/repos/acme/widgets/issues", {"message": "Validation Failed"}, status=422)
    with pytest.raises(GitHubError, match="422"):
        _gh(fake).request("POST", "/repos/acme/widgets/issues", body={"title": "t", "body": "b"})
    assert len(fake.requests) == 1
    assert _gh(fake).request("GET", "/repos/acme/widgets/pulls/1/reviews") is None


# ---- the executor ----------------------------------------------------------------------------


def _approved_store(packet: dict[str, Any], decision: str = "approve") -> MemoryStore:
    store = MemoryStore()
    store.add_packet(RUN, 3, packet)
    store.record_decision(
        RUN,
        3,
        json.dumps({"decision": {"kind": decision}, "items": [], "decided_by": "slack:U1"}),
        "2026-12-26T11:00:00Z",
    )
    return store


def _envelope(**overrides: Any) -> dict[str, Any]:
    return {
        "run_id": RUN,
        "step": "publish-3",
        "role": "publish",
        "executor": "harness",
        "input": {"packet": {"run_id": RUN, "seq": 3}},
        "limits": {"timeout_secs": 600, "heartbeat_secs": 60},
        "callback_id": "cb-p",
        **overrides,
    }


def _run(
    store: MemoryStore, fake: FakeGitHub, envelope: dict[str, Any] | None = None
) -> dict[str, Any]:
    return execute(
        envelope or _envelope(),
        store=store,  # type: ignore[arg-type]
        publisher=lambda: Publisher(_gh(fake), owner_github="owner1"),
        heartbeat=lambda: None,
        now="2026-12-26T12:00:00Z",
    )


@pytest.mark.parametrize("decision", ["discard", "send_back"])
def test_nothing_is_published_unless_the_owner_approved(decision: str) -> None:
    fake = FakeGitHub()
    packet = sample_packet(
        on_approve=[{"kind": "comment", "repo": "acme/widgets", "number": 12, "body": "hi"}]
    )
    result = _run(_approved_store(packet, decision), fake)
    assert result["outcome"] == {
        "status": "failed",
        "reason": "the owner has not approved this packet",
    }
    assert fake.requests == []


def test_an_undecided_packet_or_a_mismatched_job_publishes_nothing() -> None:
    fake = FakeGitHub()
    store = MemoryStore()
    store.add_packet(
        RUN,
        3,
        sample_packet(
            on_approve=[{"kind": "comment", "repo": "acme/widgets", "number": 12, "body": "hi"}]
        ),
    )
    assert _run(store, fake)["outcome"]["status"] == "failed"
    approved = _approved_store(sample_packet())
    for envelope in (
        _envelope(role="planner"),
        _envelope(input={"packet": {"run_id": "r-" + "c" * 32, "seq": 3}}),
        _envelope(input={}),
    ):
        assert _run(approved, fake, envelope)["outcome"]["status"] == "failed"
    assert fake.requests == []


def _repo_routes(fake: FakeGitHub, *, ref: str | None) -> None:
    fake.on("GET", "/repos/owner1/widgets", {"default_branch": "main"})
    fake.on("GET", f"/repos/owner1/widgets/git/commits/{SHA}", {"sha": SHA})
    if ref is not None:
        fake.on("GET", "/repos/owner1/widgets/git/ref/heads/fix/retries", {"object": {"sha": ref}})
    fake.on("POST", "/repos/owner1/widgets/git/refs", {"ref": "refs/heads/fix/retries"}, status=201)
    fake.on("PATCH", "/repos/owner1/widgets/git/refs/heads/fix/retries", {"object": {"sha": SHA}})


PUSH = {"kind": "push_branch", "repo": "owner1/widgets", "branch": "fix/retries", "commit": SHA}
OPEN = {
    "kind": "open_pull_request",
    "repo": "acme/widgets",
    "head": "owner1:fix/retries",
    "base": "main",
    "title": "Retry timeouts",
    "body": "Fixes #7",
}


def test_implement_pushes_opens_a_pr_records_it_and_watches_it() -> None:
    fake = FakeGitHub()
    _repo_routes(fake, ref=None)
    fake.on("GET", "/repos/acme/widgets/pulls", [])
    fake.on(
        "POST",
        "/repos/acme/widgets/pulls",
        {"number": 31, "html_url": "https://github.com/acme/widgets/pull/31"},
        status=201,
    )
    store = _approved_store(sample_packet(pipeline="implement", on_approve=[PUSH, OPEN]))

    result = _run(store, fake)

    assert result == {
        "outcome": {"status": "completed"},
        "measured": {"commit": SHA, "exit_code": None, "hop": None, "diff": None},
        "claim": None,
        "artifacts": [],
    }
    writes = [(m, p, b) for m, p, _, b in fake.sent() if m != "GET"]
    assert writes == [
        ("POST", "/repos/owner1/widgets/git/refs", {"ref": "refs/heads/fix/retries", "sha": SHA}),
        (
            "POST",
            "/repos/acme/widgets/pulls",
            {
                "title": "Retry timeouts",
                "head": "owner1:fix/retries",
                "base": "main",
                "body": f"Fixes #7\n\n{marker(RUN, 3, 1)}",
            },
        ),
    ]
    assert store.packet_items[(RUN, 3)]["published"][1] == {
        "kind": "open_pull_request",
        "repo": "acme/widgets",
        "number": 31,
        "url": "https://github.com/acme/widgets/pull/31",
    }
    assert store.get_watch("acme/widgets", 31) == {
        "repo": "acme/widgets",
        "number": 31,
        "run_id": RUN,
        "pipeline": "implement",
        "since": "2026-12-26T12:00:00Z",
    }


def test_a_retried_publish_moves_nothing_and_reuses_the_open_pr() -> None:
    fake = FakeGitHub()
    _repo_routes(fake, ref=SHA)
    fake.on("GET", "/repos/acme/widgets/pulls", [{"number": 31, "html_url": "u"}])
    result = _run(
        _approved_store(sample_packet(pipeline="implement", on_approve=[PUSH, OPEN])), fake
    )
    assert result["outcome"] == {"status": "completed"}
    assert [r for r in fake.sent() if r[0] != "GET"] == []


def test_an_existing_branch_only_moves_forward() -> None:
    fake = FakeGitHub()
    _repo_routes(fake, ref="c" * 40)
    _run(_approved_store(sample_packet(on_approve=[PUSH])), fake)
    assert [(m, b) for m, _, _, b in fake.sent() if m != "GET"] == [
        ("PATCH", {"sha": SHA, "force": False})
    ]


@pytest.mark.parametrize(
    ("action", "reason"),
    [
        ({**PUSH, "branch": "main"}, "default branch"),
        ({**PUSH, "commit": "abc"}, "full sha"),
        ({**PUSH, "repo": "elsewhere/widgets"}, "not an allowed repository"),
        (
            {"kind": "merge_pull_request", "repo": "acme/widgets", "number": 1},
            "unknown publish action",
        ),
    ],
)
def test_a_refused_action_fails_the_job_naming_it(action: dict[str, Any], reason: str) -> None:
    fake = FakeGitHub()
    _repo_routes(fake, ref=None)
    fake.on("GET", "/repos/elsewhere/widgets", {"default_branch": "main"})
    result = _run(_approved_store(sample_packet(on_approve=[action])), fake)
    assert result["outcome"]["status"] == "failed"
    assert (
        result["outcome"]["reason"].startswith("action 0 (")
        and reason in result["outcome"]["reason"]
    )
    assert [r for r in fake.sent() if r[0] != "GET"] == []


def test_a_commit_outside_the_fork_network_is_not_pushed() -> None:
    fake = FakeGitHub()
    fake.on("GET", "/repos/owner1/widgets", {"default_branch": "main"})
    result = _run(_approved_store(sample_packet(on_approve=[PUSH])), fake)
    assert "not in owner1/widgets's network" in result["outcome"]["reason"]


def test_reviews_replies_comments_and_issues_post_once_with_their_marker() -> None:
    review = {
        "kind": "post_review",
        "repo": "acme/widgets",
        "number": 12,
        "commit_id": SHA,
        "review": {
            "event": "request_changes",
            "body": "TL;DR",
            "comments": [{"path": "a.py", "line": 3, "body": "off by one"}],
        },
    }
    reply = {
        "kind": "reply_to_thread",
        "repo": "acme/widgets",
        "number": 12,
        "comment_id": 99,
        "body": "Fixed",
    }
    comment = {"kind": "comment", "repo": "acme/widgets", "number": 12, "body": "Done"}
    issue = {
        "kind": "file_issue",
        "issue": {"repo": "acme/widgets", "title": "Pre-existing bug", "body": "repro"},
    }
    fake = FakeGitHub()
    for method, path, value in (
        ("GET", "/repos/acme/widgets/pulls/12/reviews", []),
        (
            "GET",
            "/repos/acme/widgets/pulls/12/comments",
            [{"in_reply_to_id": 98, "body": marker(RUN, 3, 1)}],
        ),
        (
            "GET",
            "/repos/acme/widgets/issues/12/comments",
            [{"body": f"Done\n\n{marker(RUN, 3, 2)}", "html_url": "c"}],
        ),
        ("GET", "/repos/acme/widgets/issues", []),
    ):
        fake.on(method, path, value)
    for path in (
        "/repos/acme/widgets/pulls/12/reviews",
        "/repos/acme/widgets/pulls/12/comments/99/replies",
        "/repos/acme/widgets/issues",
    ):
        fake.on("POST", path, {"number": 40, "html_url": "u"}, status=201)
    store = _approved_store(sample_packet(on_approve=[review, reply, comment, issue]))

    assert _run(store, fake)["outcome"] == {"status": "completed"}

    posts = [(p, q, b) for m, p, q, b in fake.sent() if m == "POST"]
    assert posts == [
        (
            "/repos/acme/widgets/pulls/12/reviews",
            {},
            {
                "commit_id": SHA,
                "body": f"TL;DR\n\n{marker(RUN, 3, 0)}",
                "event": "REQUEST_CHANGES",
                "comments": [{"path": "a.py", "line": 3, "side": "RIGHT", "body": "off by one"}],
            },
        ),
        # The existing marked reply answers another thread, so this one is still posted.
        (
            "/repos/acme/widgets/pulls/12/comments/99/replies",
            {},
            {"body": f"Fixed\n\n{marker(RUN, 3, 1)}"},
        ),
        (
            "/repos/acme/widgets/issues",
            {},
            {"title": "Pre-existing bug", "body": f"repro\n\n{marker(RUN, 3, 3)}"},
        ),
    ]
    issue_search = next(
        q for m, p, q, _ in fake.sent() if m == "GET" and p == "/repos/acme/widgets/issues"
    )
    assert issue_search["creator"] == "owner1" and issue_search["since"] == "2026-12-26T10:00:00Z"
    assert store.get_watch("acme/widgets", 12) is not None  # review-own watches its PR


def test_the_handler_always_completes_the_callback(monkeypatch: pytest.MonkeyPatch) -> None:
    fake_lambda = FakeLambda()

    class Boto:
        @staticmethod
        def client(service: str, **_: Any) -> Any:
            return fake_lambda if service == "lambda" else object()

    def boom(*_a: Any, **_k: Any) -> Any:
        raise RuntimeError("table unavailable")

    monkeypatch.setitem(__import__("sys").modules, "boto3", Boto)
    monkeypatch.setenv("PIPELINES_CONTROL_TABLE", "control")
    monkeypatch.setattr(publish, "execute", boom)
    publish.lambda_handler(_envelope())
    assert fake_lambda.callbacks == [
        {
            "CallbackId": "cb-p",
            "Result": {
                "outcome": {
                    "status": "failed",
                    "reason": "publish failed: RuntimeError: table unavailable",
                },
                "measured": {"commit": None, "exit_code": None, "hop": None, "diff": None},
                "claim": None,
                "artifacts": [],
            },
        }
    ]


def test_a_review_without_the_drafted_commit_is_refused() -> None:
    review = {
        "kind": "post_review",
        "repo": "acme/widgets",
        "number": 12,
        "commit_id": "head",
        "review": {"event": "comment", "body": "TL;DR", "comments": []},
    }
    fake = FakeGitHub()
    result = _run(_approved_store(sample_packet(on_approve=[review])), fake)
    assert "commit_id must be a full commit SHA" in result["outcome"]["reason"]
    assert not [m for m, *_ in fake.sent() if m == "POST"]
