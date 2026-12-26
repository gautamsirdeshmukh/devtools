"""A GitHub REST client that can only make the requests an allowlist names.

Every request is checked before it is sent: the method and path must match one rule, the path's
repository must be one the client was built for, the query may use only known parameters, and a
rule with a body check must accept the body. Anything else raises :class:`Refused` and nothing is
sent. :data:`PUBLISH_RULES` is everything the publish executor may do with the owner's write token;
:data:`TRIGGER_RULES` is the read-only set the poller uses.
"""

from __future__ import annotations

import json
import logging
import re
import time
import urllib.error
import urllib.request
from collections.abc import Callable
from dataclasses import dataclass
from typing import Any
from urllib.parse import urlencode

from strandly.ops.github import GITHUB_API, open_github

logger = logging.getLogger(__name__)

_REPO = r"/repos/(?P<repo>[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})/[A-Za-z0-9._-]{1,100})"
_NUM = r"[1-9][0-9]{0,9}"
_SHA = r"[0-9a-f]{40}"
BRANCH_RE = re.compile(r"^[A-Za-z0-9_-][A-Za-z0-9._-]*(?:/[A-Za-z0-9_-][A-Za-z0-9._-]*)*$")
_BRANCH = r"(?P<branch>[A-Za-z0-9_-][A-Za-z0-9._-]*(?:/[A-Za-z0-9_-][A-Za-z0-9._-]*)*)"
_QUERY_KEYS = frozenset({"per_page", "page", "state", "head", "base", "labels", "creator", "since"})
_REVIEW_EVENTS = frozenset({"APPROVE", "REQUEST_CHANGES", "COMMENT"})
_ATTEMPTS = 3
_USER_AGENT = "strands-factory-pipelines/1.0"


class Refused(Exception):
    """A request outside the allowlist. Nothing was sent."""


class GitHubError(Exception):
    def __init__(self, status: int, message: str) -> None:
        super().__init__(f"GitHub {status}: {message}")
        self.status = status


def _keys(body: Any, required: set[str], optional: frozenset[str] = frozenset()) -> dict[str, Any]:
    if not isinstance(body, dict) or not required <= set(body) <= required | optional:
        raise Refused(f"the body must have exactly {sorted(required)} (+ {sorted(optional)})")
    for key in required | optional:
        if key in body and key not in ("comments", "force") and not isinstance(body[key], str):
            raise Refused(f"{key} must be text")
    return body


def _text(body: Any) -> None:
    _keys(body, {"body"})


def _create_ref(body: Any) -> None:
    _keys(body, {"ref", "sha"})
    ref = body["ref"]
    if not ref.startswith("refs/heads/") or not BRANCH_RE.match(ref[len("refs/heads/") :]):
        raise Refused("only branch refs may be created")
    if not re.fullmatch(_SHA, body["sha"]):
        raise Refused("sha must be a full commit sha")


def _move_ref(body: Any) -> None:
    _keys(body, {"sha", "force"})
    if body["force"] is not False:
        raise Refused("branches only move forward: force must be false")
    if not re.fullmatch(_SHA, body["sha"]):
        raise Refused("sha must be a full commit sha")


def _pull_request(body: Any) -> None:
    _keys(body, {"title", "head", "base", "body"})


def _review(body: Any) -> None:
    _keys(body, {"commit_id", "body", "event", "comments"})
    if not re.fullmatch(_SHA, body["commit_id"]):
        raise Refused("a review is pinned to a full commit sha")
    if body["event"] not in _REVIEW_EVENTS:
        raise Refused("unknown review event")
    comments = body["comments"]
    if not isinstance(comments, list):
        raise Refused("comments must be a list")
    for comment in comments:
        if not isinstance(comment, dict) or set(comment) != {"path", "line", "side", "body"}:
            raise Refused("each review comment is exactly {path, line, side, body}")
        if (
            comment["side"] != "RIGHT"
            or isinstance(comment["line"], bool)
            or not isinstance(comment["line"], int)
        ):
            raise Refused("review comments go on a head-side line")


def _issue(body: Any) -> None:
    _keys(body, {"title", "body"})


@dataclass(frozen=True)
class Rule:
    method: str
    pattern: re.Pattern[str]
    check_body: Callable[[Any], None] | None = None


def _rule(method: str, path: str, check_body: Callable[[Any], None] | None = None) -> Rule:
    return Rule(method, re.compile(f"^{_REPO}{path}$"), check_body)


#: The owner's write token may do exactly this.
PUBLISH_RULES = (
    _rule("GET", ""),
    _rule("GET", f"/git/ref/heads/{_BRANCH}"),
    _rule("GET", f"/git/commits/{_SHA}"),
    _rule("POST", "/git/refs", _create_ref),
    _rule("PATCH", f"/git/refs/heads/{_BRANCH}", _move_ref),
    _rule("GET", "/pulls"),
    _rule("POST", "/pulls", _pull_request),
    _rule("GET", f"/pulls/{_NUM}/reviews"),
    _rule("POST", f"/pulls/{_NUM}/reviews", _review),
    _rule("GET", f"/pulls/{_NUM}/comments"),
    _rule("POST", f"/pulls/{_NUM}/comments/{_NUM}/replies", _text),
    _rule("GET", f"/issues/{_NUM}/comments"),
    _rule("POST", f"/issues/{_NUM}/comments", _text),
    _rule("GET", "/issues"),
    _rule("POST", "/issues", _issue),
)

#: The poller reads exactly this.
TRIGGER_RULES = (
    _rule("GET", "/pulls"),
    _rule("GET", f"/pulls/{_NUM}"),
    _rule("GET", "/issues"),
    _rule("GET", f"/issues/{_NUM}/events"),
    _rule("GET", f"/issues/{_NUM}/comments"),
    _rule("GET", f"/pulls/{_NUM}/comments"),
    _rule("GET", f"/pulls/{_NUM}/reviews"),
    _rule("GET", f"/commits/{_SHA}/check-runs"),
    _rule("GET", f"/commits/{_SHA}/status"),
)

#: ``send(request) -> (status, body bytes)``; raises ``OSError`` on a network failure.
Send = Callable[[urllib.request.Request], tuple[int, bytes]]


def _urllib_send(token: str) -> Send:
    def send(request: urllib.request.Request) -> tuple[int, bytes]:
        try:
            with open_github(request, token, timeout=20) as response:
                return response.status, response.read()
        except urllib.error.HTTPError as e:
            return e.code, e.read()

    return send


class GitHub:
    def __init__(
        self,
        token: str,
        rules: tuple[Rule, ...],
        repos: frozenset[str],
        *,
        send: Send | None = None,
        sleep: Callable[[float], None] = time.sleep,
    ) -> None:
        if not token:
            raise ValueError("a GitHub token is required")
        self._rules = rules
        self._repos = frozenset(r.lower() for r in repos)
        self._send = send or _urllib_send(token)
        self._sleep = sleep

    def check(self, method: str, path: str, query: dict[str, Any] | None, body: Any) -> None:
        """Raise :class:`Refused` unless the allowlist admits this exact request."""
        if ".." in path or "%" in path or "//" in path:
            raise Refused(f"{method} {path}: not a plain API path")
        for rule in self._rules:
            if rule.method != method:
                continue
            match = rule.pattern.match(path)
            if match is None:
                continue
            if match.group("repo").lower() not in self._repos:
                raise Refused(
                    f"{method} {path}: {match.group('repo')} is not an allowed repository"
                )
            if set(query or {}) - _QUERY_KEYS:
                raise Refused(
                    f"{method} {path}: query parameters {sorted(set(query or {}) - _QUERY_KEYS)}"
                )
            if rule.check_body is not None:
                rule.check_body(body)
            elif body is not None:
                raise Refused(f"{method} {path}: takes no body")
            return
        raise Refused(f"{method} {path}: not an allowed GitHub operation")

    def request(
        self, method: str, path: str, *, query: dict[str, Any] | None = None, body: Any = None
    ) -> Any:
        """Send one allowlisted request; returns the decoded JSON, or ``None`` for a 404 on a GET.

        Retries throttling, server errors and network failures, then raises :class:`GitHubError`.
        """
        self.check(method, path, query, body)
        url = f"{GITHUB_API}{path}" + (f"?{urlencode(query)}" if query else "")
        data = json.dumps(body).encode() if body is not None else None
        for attempt in range(1, _ATTEMPTS + 1):
            request = urllib.request.Request(url, data=data, method=method)
            request.add_header("Accept", "application/vnd.github+json")
            request.add_header("X-GitHub-Api-Version", "2022-11-28")
            request.add_header("User-Agent", _USER_AGENT)
            if data is not None:
                request.add_header("Content-Type", "application/json")
            try:
                status, raw = self._send(request)
            except OSError as e:
                status, raw = 0, str(e).encode()
            if 200 <= status < 300:
                return json.loads(raw) if raw else None
            if status == 404 and method == "GET":
                return None
            if status not in (0, 429, 500, 502, 503, 504) or attempt == _ATTEMPTS:
                raise GitHubError(status, _message(raw))
            logger.warning("github %s %s: %s, retrying", method, path, status)
            self._sleep(2**attempt)
        raise AssertionError("unreachable")

    def pages(
        self, path: str, query: dict[str, Any] | None = None, *, limit: int = 10
    ) -> list[Any]:
        """Every item of a paginated list, 100 per page, at most ``limit`` pages."""
        items: list[Any] = []
        for page in range(1, limit + 1):
            batch = self.request(
                "GET", path, query={**(query or {}), "per_page": 100, "page": page}
            )
            if not isinstance(batch, list):
                break
            items.extend(batch)
            if len(batch) < 100:
                break
        return items


def _message(raw: bytes) -> str:
    try:
        value = json.loads(raw)
    except ValueError:
        return raw.decode(errors="replace")[:300]
    return str(value.get("message", value))[:300] if isinstance(value, dict) else str(value)[:300]
