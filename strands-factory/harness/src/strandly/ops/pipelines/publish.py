"""The publish executor: carry out an approved packet's ``on_approve``, as the owner.

The orchestrator dispatches a ``publish`` job whose input names the packet,
``{"packet": {"run_id", "seq"}}``. This function holds the only grant on the owner's write token.
It publishes nothing unless the owner's recorded decision on that packet is Approve, and then
exactly the packet's ``on_approve`` actions, in order, through :data:`~.github.PUBLISH_RULES`.

Every action is idempotent, so a retried job never publishes twice:

- a branch moves only forward, and is left alone when it already points at the commit; the
  repository's default branch is never pushed;
- a pull request is reused when one is already open for the same head and base;
- reviews, replies, comments and issues carry a hidden marker naming the run, packet and action,
  and are not posted again when one with the marker exists.

The job completes with a ``JobResult``: ``completed`` with the last pushed commit, or ``failed``
naming the action that failed. What was published is recorded on the packet, and every pull request
it published to is watched for new CI failures and review comments (:mod:`.triggers`).
"""

from __future__ import annotations

import json
import logging
import os
import re
from collections.abc import Callable
from typing import Any

from strandly.ops.pipelines import model
from strandly.ops.pipelines.github import BRANCH_RE, PUBLISH_RULES, GitHub, GitHubError, Refused
from strandly.ops.pipelines.store import Store

logger = logging.getLogger(__name__)

_SHA_RE = re.compile(r"^[0-9a-f]{40}$")
_HEAD_RE = re.compile(r"^(?P<owner>[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})):(?P<branch>.+)$")
_REVIEW_EVENTS = {"approve": "APPROVE", "request_changes": "REQUEST_CHANGES", "comment": "COMMENT"}


class ActionFailed(Exception):
    pass


#: Starts the hidden marker on everything publishing posts; the poller knows factory PRs by it.
MARKER_PREFIX = "<!-- strands-factory:"


def marker(run_id: str, seq: int, index: int) -> str:
    return f"{MARKER_PREFIX}{run_id}:{seq}:{index} -->"


def _marked(body: str, mark: str) -> str:
    return f"{body}\n\n{mark}"


def _has_mark(
    items: list[Any], mark: str, keep: Callable[[dict[str, Any]], bool] = lambda _: True
) -> dict[str, Any] | None:
    return next(
        (i for i in items if isinstance(i, dict) and mark in (i.get("body") or "") and keep(i)),
        None,
    )


def _str(action: dict[str, Any], key: str) -> str:
    value = action.get(key)
    if not isinstance(value, str) or not value:
        raise ActionFailed(f"{key} must be non-empty text")
    return value


def _repo(action: dict[str, Any], key: str = "repo") -> str:
    try:
        return model.repo_name(action.get(key))
    except model.InvalidRequest as e:
        raise ActionFailed(str(e)) from e


def _number(action: dict[str, Any], key: str) -> int:
    try:
        return model.positive_int(action.get(key), key)
    except model.InvalidRequest as e:
        raise ActionFailed(str(e)) from e


class Publisher:
    def __init__(self, gh: GitHub, *, owner_github: str) -> None:
        self._gh = gh
        self._owner = owner_github

    def run(
        self,
        packet_item: dict[str, Any],
        heartbeat: Callable[[], None],
    ) -> tuple[list[dict[str, Any]], str | None]:
        """Publish every action; returns what each did and the last pushed commit."""
        packet = json.loads(packet_item["packet"])
        run_id, seq = packet_item["run_id"], packet_item["seq"]
        results: list[dict[str, Any]] = []
        commit: str | None = None
        for index, action in enumerate(packet.get("on_approve") or []):
            heartbeat()
            kind = action.get("kind") if isinstance(action, dict) else None
            mark = marker(run_id, seq, index)
            try:
                result = self._one(kind, action, mark, packet_item)
            except (ActionFailed, Refused, GitHubError) as e:
                raise ActionFailed(f"action {index} ({kind}) failed: {e}") from e
            if kind == "push_branch":
                commit = action["commit"]
            results.append({"kind": kind, **result})
        return results, commit

    def _one(
        self, kind: Any, action: dict[str, Any], mark: str, item: dict[str, Any]
    ) -> dict[str, Any]:
        if kind == "push_branch":
            return self._push(_repo(action), _str(action, "branch"), _str(action, "commit"))
        if kind == "open_pull_request":
            return self._open_pr(action, mark)
        if kind == "post_review":
            commit_id = _str(action, "commit_id")
            if not _SHA_RE.match(commit_id):
                raise ActionFailed("commit_id must be a full commit SHA")
            return self._review(
                _repo(action), _number(action, "number"), commit_id, action.get("review"), mark
            )
        if kind == "reply_to_thread":
            return self._reply(action, mark)
        if kind == "comment":
            repo, number = _repo(action), _number(action, "number")
            path = f"/repos/{repo}/issues/{number}/comments"
            existing = _has_mark(self._gh.pages(path), mark)
            posted = existing or self._gh.request(
                "POST", path, body={"body": _marked(_str(action, "body"), mark)}
            )
            return {"repo": repo, "number": number, "url": posted.get("html_url")}
        if kind == "file_issue":
            return self._issue(action.get("issue"), mark, item.get("created_at"))
        raise ActionFailed(f"unknown publish action {kind!r}")

    def _push(self, repo: str, branch: str, commit: str) -> dict[str, Any]:
        if not BRANCH_RE.match(branch) or ".." in branch:
            raise ActionFailed(f"invalid branch {branch!r}")
        if not _SHA_RE.match(commit):
            raise ActionFailed("commit must be a full sha")
        info = self._gh.request("GET", f"/repos/{repo}")
        if info is None:
            raise ActionFailed(f"{repo} is not reachable")
        if branch == info.get("default_branch"):
            raise ActionFailed(f"refusing to push {repo}'s default branch")
        if self._gh.request("GET", f"/repos/{repo}/git/commits/{commit}") is None:
            raise ActionFailed(f"commit {commit} is not in {repo}'s network")
        ref = self._gh.request("GET", f"/repos/{repo}/git/ref/heads/{branch}")
        current = ((ref or {}).get("object") or {}).get("sha")
        if current == commit:
            pass
        elif ref is None:
            self._gh.request(
                "POST",
                f"/repos/{repo}/git/refs",
                body={"ref": f"refs/heads/{branch}", "sha": commit},
            )
        else:
            self._gh.request(
                "PATCH",
                f"/repos/{repo}/git/refs/heads/{branch}",
                body={"sha": commit, "force": False},
            )
        return {"repo": repo, "branch": branch, "commit": commit}

    def _open_pr(self, action: dict[str, Any], mark: str) -> dict[str, Any]:
        repo, head, base = _repo(action), _str(action, "head"), _str(action, "base")
        if not _HEAD_RE.match(head) or not BRANCH_RE.match(base):
            raise ActionFailed("head must be owner:branch and base a branch")
        path = f"/repos/{repo}/pulls"
        existing = (
            self._gh.request("GET", path, query={"head": head, "base": base, "state": "open"}) or []
        )
        pr = (
            existing[0]
            if existing
            else self._gh.request(
                "POST",
                path,
                body={
                    "title": _str(action, "title"),
                    "head": head,
                    "base": base,
                    "body": _marked(_str(action, "body"), mark),
                },
            )
        )
        return {"repo": repo, "number": pr["number"], "url": pr.get("html_url")}

    def _review(
        self, repo: str, number: int, commit_id: str, review: Any, mark: str
    ) -> dict[str, Any]:
        if not isinstance(review, dict) or review.get("event") not in _REVIEW_EVENTS:
            raise ActionFailed(
                "review must be a drafted review with event approve, request_changes or comment"
            )
        comments = review.get("comments") or []
        if not isinstance(comments, list):
            raise ActionFailed("review comments must be a list")
        path = f"/repos/{repo}/pulls/{number}/reviews"
        existing = _has_mark(self._gh.pages(path), mark)
        posted = existing or self._gh.request(
            "POST",
            path,
            body={
                "commit_id": commit_id,
                "body": _marked(_str(review, "body"), mark),
                "event": _REVIEW_EVENTS[review["event"]],
                "comments": [
                    {
                        "path": _str(c, "path"),
                        "line": _number(c, "line"),
                        "side": "RIGHT",
                        "body": _str(c, "body"),
                    }
                    for c in comments
                ],
            },
        )
        return {"repo": repo, "number": number, "url": posted.get("html_url")}

    def _reply(self, action: dict[str, Any], mark: str) -> dict[str, Any]:
        repo, number, comment_id = (
            _repo(action),
            _number(action, "number"),
            _number(action, "comment_id"),
        )
        existing = _has_mark(
            self._gh.pages(f"/repos/{repo}/pulls/{number}/comments"),
            mark,
            lambda c: c.get("in_reply_to_id") == comment_id,
        )
        posted = existing or self._gh.request(
            "POST",
            f"/repos/{repo}/pulls/{number}/comments/{comment_id}/replies",
            body={"body": _marked(_str(action, "body"), mark)},
        )
        return {"repo": repo, "number": number, "url": posted.get("html_url")}

    def _issue(self, issue: Any, mark: str, since: Any) -> dict[str, Any]:
        if not isinstance(issue, dict):
            raise ActionFailed("issue must be a drafted issue")
        repo = _repo(issue)
        path = f"/repos/{repo}/issues"
        query: dict[str, Any] = {"creator": self._owner, "state": "all"}
        if isinstance(since, str):
            query["since"] = since
        existing = _has_mark(self._gh.pages(path, query), mark)
        posted = existing or self._gh.request(
            "POST",
            path,
            body={"title": _str(issue, "title"), "body": _marked(_str(issue, "body"), mark)},
        )
        return {"repo": repo, "number": posted["number"], "url": posted.get("html_url")}


def watch_targets(packet: dict[str, Any], results: list[dict[str, Any]]) -> list[tuple[str, int]]:
    """The pull requests a published packet now owns: the ones it opened, and a review-own run's PR."""
    if packet.get("pipeline") not in model.WATCHING_PIPELINES:
        return []
    targets = [(r["repo"], r["number"]) for r in results if r["kind"] == "open_pull_request"]
    subject = packet.get("subject") or {}
    if packet.get("pipeline") == "review-own" and subject.get("repo") and subject.get("number"):
        targets.append((str(subject["repo"]).lower(), int(subject["number"])))
    return list(dict.fromkeys(targets))


def execute(
    envelope: Any,
    *,
    store: Store,
    publisher: Callable[[], Publisher],
    heartbeat: Callable[[], None],
    now: str,
) -> dict[str, Any]:
    """Run one publish job; returns its ``JobResult``. Refuses anything but an approved packet."""
    role = envelope.get("role") if isinstance(envelope, dict) else None
    ref = ((envelope.get("input") or {}).get("packet") or {}) if isinstance(envelope, dict) else {}
    run_id, seq = ref.get("run_id"), ref.get("seq")
    if (
        role != "publish"
        or run_id != envelope.get("run_id")
        or isinstance(seq, bool)
        or not isinstance(seq, int)
    ):
        return _failed("not a publish job for a packet of this run")
    item = store.get_packet(run_id, seq)
    if item is None:
        return _failed(f"run {run_id} has no packet {seq}")
    decision = json.loads(item["decision"]) if item.get("decision") else None
    if (
        item.get("state") != "decided"
        or (decision or {}).get("decision", {}).get("kind") != "approve"
    ):
        return _failed("the owner has not approved this packet")
    try:
        results, commit = publisher().run(item, heartbeat)
    except ActionFailed as e:
        logger.warning("pipelines: publish %s/%s: %s", run_id, seq, e)
        return _failed(str(e))
    store.record_published(run_id, seq, results)
    packet = json.loads(item["packet"])
    for repo, number in watch_targets(packet, results):
        store.watch(repo, number, run_id=run_id, pipeline=packet["pipeline"], since=now)
    return {
        "outcome": {"status": "completed"},
        "measured": {"commit": commit, "exit_code": None, "hop": None, "diff": None},
        "claim": None,
        "artifacts": [],
    }


def _failed(reason: str) -> dict[str, Any]:
    return {
        "outcome": {"status": "failed", "reason": reason},
        "measured": {"commit": None, "exit_code": None, "hop": None, "diff": None},
        "claim": None,
        "artifacts": [],
    }


def lambda_handler(event: dict[str, Any], context: Any = None) -> None:
    """Async invoke with a ``JobEnvelope``; always completes its callback with a ``JobResult``."""
    import boto3

    callback_id = event.get("callback_id") if isinstance(event, dict) else None
    if not isinstance(callback_id, str) or not callback_id:
        logger.error("pipelines: publish event without a callback id; dropped")
        return
    lambda_client = boto3.client("lambda")
    store = Store(boto3.client("dynamodb"), os.environ["PIPELINES_CONTROL_TABLE"])

    def heartbeat() -> None:
        try:
            lambda_client.send_durable_execution_callback_heartbeat(CallbackId=callback_id)
        except Exception:  # noqa: BLE001 — a missed heartbeat must not abort a publish in progress
            logger.warning("pipelines: publish heartbeat failed", exc_info=True)

    def publisher() -> Publisher:
        token = (
            boto3.client("secretsmanager")
            .get_secret_value(SecretId=os.environ["PIPELINES_PUBLISH_TOKEN_SECRET"])["SecretString"]
            .strip()
        )
        repos = frozenset(
            r.strip().lower() for r in os.environ["PIPELINES_PUBLISH_REPOS"].split(",") if r.strip()
        )
        return Publisher(
            GitHub(token, PUBLISH_RULES, repos), owner_github=os.environ["PIPELINES_OWNER_GITHUB"]
        )

    try:
        result = execute(
            event, store=store, publisher=publisher, heartbeat=heartbeat, now=model.now_iso()
        )
    except Exception as e:  # noqa: BLE001 — the orchestrator must always hear back; logged in full
        logger.exception("pipelines: publish job failed")
        result = _failed(f"publish failed: {type(e).__name__}: {e}")
    lambda_client.send_durable_execution_callback_success(
        CallbackId=callback_id, Result=json.dumps(result).encode()
    )
