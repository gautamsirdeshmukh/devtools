"""Deterministically freeze a pull request into a reviewer-learning evidence package."""

from __future__ import annotations

import hashlib
import json
import os
import re
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

_API_VERSION = "2022-11-28"
_JSON_ACCEPT = "application/vnd.github+json"
_TIMELINE_ACCEPT = "application/vnd.github.mockingbird-preview+json"
_CHECKS_ACCEPT = "application/vnd.github.ant-man-preview+json"
_FAILURE_CONCLUSIONS = {
    "action_required",
    "cancelled",
    "failure",
    "startup_failure",
    "timed_out",
}
_PR_URL = re.compile(
    r"^https?://(?:www\.)?github\.com/(?P<owner>[^/]+)/(?P<repo>[^/]+)/pull/(?P<number>\d+)/?$"
)
_PR_REF = re.compile(r"^(?P<owner>[^/\s]+)/(?P<repo>[^#\s]+)#(?P<number>\d+)$")
_ITEM_URL = re.compile(
    r"https?://(?:www\.)?github\.com/(?P<owner>[A-Za-z0-9_.-]+)/"
    r"(?P<repo>[A-Za-z0-9_.-]+)/(?:issues|pull)/(?P<number>\d+)"
)
_ITEM_REF = re.compile(
    r"(?<![A-Za-z0-9_.-])(?:(?P<owner>[A-Za-z0-9_.-]+)/"
    r"(?P<repo>[A-Za-z0-9_.-]+))?#(?P<number>\d+)"
)
_JOB_URL = re.compile(r"/actions/runs/\d+/job/(?P<job_id>\d+)")


class GitHubApiError(RuntimeError):
    """A GitHub response could not be fetched or decoded."""


class GitHubClient:
    """Small authenticated REST/GraphQL client with exhaustive pagination."""

    def __init__(self, token: str, api_url: str = "https://api.github.com") -> None:
        if not token:
            raise ValueError("a GitHub token is required")
        self.token = token
        self.api_url = api_url.rstrip("/")

    def _request(self, path: str, *, accept: str = _JSON_ACCEPT, body: bytes | None = None) -> bytes:
        url = path if path.startswith("http") else f"{self.api_url}/{path.lstrip('/')}"
        request = urllib.request.Request(url, data=body)
        # Authenticate the API request, but do not forward the PAT to signed redirect targets
        # (notably the Actions job-log download URL).
        request.add_unredirected_header("Authorization", f"Bearer {self.token}")
        request.add_header("Accept", accept)
        request.add_header("X-GitHub-Api-Version", _API_VERSION)
        request.add_header("User-Agent", "strandly-reviewer-learning/1.0")
        if body is not None:
            request.add_header("Content-Type", "application/json")
        try:
            with urllib.request.urlopen(request, timeout=120) as response:  # noqa: S310
                return response.read()
        except urllib.error.HTTPError as exc:
            detail = exc.read().decode("utf-8", errors="replace")[:1000]
            raise GitHubApiError(f"GitHub API {exc.code} for {url}: {detail}") from exc
        except urllib.error.URLError as exc:
            raise GitHubApiError(f"GitHub API request failed for {url}: {exc}") from exc

    def json(self, path: str, *, accept: str = _JSON_ACCEPT) -> Any:
        raw = self._request(path, accept=accept)
        try:
            return json.loads(raw)
        except json.JSONDecodeError as exc:
            raise GitHubApiError(f"GitHub returned invalid JSON for {path}") from exc

    def bytes(self, path: str, *, accept: str) -> bytes:
        return self._request(path, accept=accept)

    def paginated(
        self,
        path: str,
        *,
        accept: str = _JSON_ACCEPT,
        list_key: str | None = None,
    ) -> list[dict[str, Any]]:
        items: list[dict[str, Any]] = []
        page = 1
        while True:
            separator = "&" if "?" in path else "?"
            payload = self.json(f"{path}{separator}per_page=100&page={page}", accept=accept)
            batch = payload.get(list_key, []) if list_key else payload
            if not isinstance(batch, list):
                raise GitHubApiError(f"expected a list from {path}, got {type(batch).__name__}")
            items.extend(item for item in batch if isinstance(item, dict))
            if len(batch) < 100:
                return items
            page += 1

    def graphql(self, query: str, variables: dict[str, Any]) -> dict[str, Any]:
        body = json.dumps({"query": query, "variables": variables}).encode()
        payload = self.json_graphql(body)
        errors = payload.get("errors")
        if errors:
            raise GitHubApiError(f"GitHub GraphQL errors: {json.dumps(errors)[:2000]}")
        data = payload.get("data")
        if not isinstance(data, dict):
            raise GitHubApiError("GitHub GraphQL response has no data object")
        return data

    def json_graphql(self, body: bytes) -> dict[str, Any]:
        raw = self._request("/graphql", body=body)
        try:
            payload = json.loads(raw)
        except json.JSONDecodeError as exc:
            raise GitHubApiError("GitHub GraphQL returned invalid JSON") from exc
        if not isinstance(payload, dict):
            raise GitHubApiError("GitHub GraphQL returned a non-object response")
        return payload


def parse_source_pr(value: str) -> tuple[str, str, int]:
    """Parse a canonical PR URL or ``owner/repo#number`` shorthand."""
    candidate = value.strip()
    match = _PR_URL.match(candidate) or _PR_REF.match(candidate)
    if not match:
        raise ValueError(
            "source_pr must be a GitHub pull-request URL or owner/repo#number, "
            f"got {value!r}"
        )
    return match.group("owner"), match.group("repo"), int(match.group("number"))


def verify_github_identity(
    client: GitHubClient, expected_login: str = "strandly-the-agent"
) -> str:
    """Fail closed unless the configured PAT authenticates as Strandly."""
    payload = client.json("/user")
    login = str(payload.get("login") or "")
    if login.lower() != expected_login.lower():
        raise GitHubApiError(
            f"configured GitHub token authenticates as {login or 'unknown'}, "
            f"expected {expected_login}"
        )
    return login


def _parse_time(value: Any) -> datetime | None:
    if not isinstance(value, str) or not value:
        return None
    try:
        return datetime.fromisoformat(value.replace("Z", "+00:00")).astimezone(timezone.utc)
    except ValueError:
        return None


def _before_cutoff(item: dict[str, Any], cutoff: datetime, *keys: str) -> bool:
    for key in keys:
        value: Any = item
        for part in key.split("."):
            value = value.get(part) if isinstance(value, dict) else None
        timestamp = _parse_time(value)
        if timestamp is not None:
            return timestamp <= cutoff
    return True


def _write_json(path: Path, value: Any) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def _write_text(path: Path, value: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(value)


def _slug(value: str) -> str:
    return re.sub(r"[^A-Za-z0-9_.-]+", "-", value).strip("-").lower()


def _actor(item: dict[str, Any]) -> str:
    user = item.get("user") or item.get("author") or {}
    return str(
        user.get("login")
        or item.get("login")
        or item.get("slug")
        or item.get("name")
        or "unknown"
    )


def _body(item: dict[str, Any]) -> str:
    return str(item.get("body") or "")


def _event_id(prefix: str, item: dict[str, Any]) -> str:
    native = item.get("id") or item.get("node_id") or item.get("databaseId")
    if native is not None:
        return f"github:{prefix}:{native}"
    digest = hashlib.sha256(
        json.dumps(item, sort_keys=True, default=str).encode()
    ).hexdigest()[:16]
    return f"github:{prefix}:{digest}"


def _record(
    evidence_id: str,
    kind: str,
    occurred_at: Any,
    actor: str,
    source_path: str,
    **fields: Any,
) -> dict[str, Any]:
    value = {
        "evidence_id": evidence_id,
        "kind": kind,
        "occurred_at": occurred_at or "",
        "actor": actor,
        "source_path": source_path,
    }
    value.update({key: field for key, field in fields.items() if field not in (None, "", [], {})})
    return value


_THREADS_QUERY = """
query($owner: String!, $repo: String!, $number: Int!, $cursor: String) {
  repository(owner: $owner, name: $repo) {
    pullRequest(number: $number) {
      reviewThreads(first: 100, after: $cursor) {
        pageInfo { hasNextPage endCursor }
        nodes {
          id isResolved isOutdated resolvedBy { login }
          comments(first: 100) {
            totalCount
            pageInfo { hasNextPage endCursor }
            nodes {
              id databaseId url body createdAt lastEditedAt
              author { login }
              replyTo { id databaseId }
              diffHunk path line startLine originalLine originalStartLine outdated
              commit { oid } originalCommit { oid }
            }
          }
        }
      }
      closingIssuesReferences(first: 100) {
        nodes { number url repository { nameWithOwner } }
      }
    }
  }
}
"""

_THREAD_COMMENTS_QUERY = """
query($id: ID!, $cursor: String) {
  node(id: $id) {
    ... on PullRequestReviewThread {
      comments(first: 100, after: $cursor) {
        pageInfo { hasNextPage endCursor }
        nodes {
          id databaseId url body createdAt lastEditedAt
          author { login }
          replyTo { id databaseId }
          diffHunk path line startLine originalLine originalStartLine outdated
          commit { oid } originalCommit { oid }
        }
      }
    }
  }
}
"""


def _review_threads(
    client: GitHubClient, owner: str, repo: str, number: int
) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    threads: list[dict[str, Any]] = []
    closing: list[dict[str, Any]] = []
    cursor: str | None = None
    while True:
        data = client.graphql(
            _THREADS_QUERY,
            {"owner": owner, "repo": repo, "number": number, "cursor": cursor},
        )
        pull = ((data.get("repository") or {}).get("pullRequest") or {})
        connection = pull.get("reviewThreads") or {}
        if cursor is None:
            closing = (pull.get("closingIssuesReferences") or {}).get("nodes") or []
        for thread in connection.get("nodes") or []:
            comments = thread.get("comments") or {}
            nodes = list(comments.get("nodes") or [])
            page_info = comments.get("pageInfo") or {}
            comment_cursor = page_info.get("endCursor")
            while page_info.get("hasNextPage"):
                extra = client.graphql(
                    _THREAD_COMMENTS_QUERY,
                    {"id": thread.get("id"), "cursor": comment_cursor},
                )
                extra_connection = ((extra.get("node") or {}).get("comments") or {})
                nodes.extend(extra_connection.get("nodes") or [])
                page_info = extra_connection.get("pageInfo") or {}
                comment_cursor = page_info.get("endCursor")
            thread["comments"] = {
                "totalCount": comments.get("totalCount", len(nodes)),
                "nodes": nodes,
            }
            threads.append(thread)
        page_info = connection.get("pageInfo") or {}
        if not page_info.get("hasNextPage"):
            return threads, closing
        cursor = page_info.get("endCursor")


def _freeze_threads(
    threads: list[dict[str, Any]], cutoff: datetime
) -> list[dict[str, Any]]:
    """Remove comments and threads that did not exist at the evidence cutoff."""
    frozen: list[dict[str, Any]] = []
    for thread in threads:
        comments = thread.get("comments") or {}
        nodes = [
            comment
            for comment in comments.get("nodes") or []
            if _before_cutoff(comment, cutoff, "createdAt")
        ]
        if not nodes:
            continue
        frozen.append(
            {
                **thread,
                "comments": {
                    **comments,
                    "totalCount": len(nodes),
                    "nodes": nodes,
                },
            }
        )
    return frozen


def _freeze_commits(
    commits: list[dict[str, Any]], head_sha: str, cutoff: datetime
) -> list[dict[str, Any]]:
    frozen: list[dict[str, Any]] = []
    found_head = False
    for commit in commits:
        if not _before_cutoff(
            commit.get("commit") or {},
            cutoff,
            "committer.date",
            "author.date",
        ):
            continue
        frozen.append(commit)
        if commit.get("sha") == head_sha:
            found_head = True
            break
    if not found_head:
        raise GitHubApiError(
            f"frozen PR head {head_sha} was not present in the paginated commit list"
        )
    return frozen


def _commit_timestamp(commit: dict[str, Any]) -> str:
    details = commit.get("commit") or {}
    committer = details.get("committer") or {}
    author = details.get("author") or {}
    return str(committer.get("date") or author.get("date") or "")


def _collect_checks(
    client: GitHubClient,
    owner: str,
    repo: str,
    sha: str,
    root: Path,
    relative_root: str,
    cutoff: datetime,
    records: dict[str, dict[str, Any]],
    *,
    include_failure_details: bool,
    scope: str,
) -> None:
    checks = client.paginated(
        f"/repos/{owner}/{repo}/commits/{sha}/check-runs",
        accept=_CHECKS_ACCEPT,
        list_key="check_runs",
    )
    checks = [
        check
        for check in checks
        if _before_cutoff(check, cutoff, "started_at", "created_at")
    ]
    # A check may finish while collection is running. Preserve only the state knowable at the
    # frozen cutoff instead of letting its later conclusion leak into the learning evidence.
    for check in checks:
        completed_at = _parse_time(check.get("completed_at"))
        if completed_at is not None and completed_at > cutoff:
            check["status"] = "in_progress"
            check["conclusion"] = None
            check["completed_at"] = None
            check["output"] = {}
    statuses_payload = client.json(f"/repos/{owner}/{repo}/commits/{sha}/status")
    statuses = [
        status
        for status in statuses_payload.get("statuses", [])
        if _before_cutoff(status, cutoff, "created_at", "updated_at")
    ]
    _write_json(root / "checks.json", checks)
    _write_json(root / "statuses.json", statuses_payload | {"statuses": statuses})

    for check in checks:
        check_id = str(check.get("id"))
        artifact_paths: list[str] = []
        if check.get("conclusion") in _FAILURE_CONCLUSIONS and include_failure_details:
            detail_root = root / check_id
            annotations = client.paginated(
                f"/repos/{owner}/{repo}/check-runs/{check_id}/annotations",
                accept=_CHECKS_ACCEPT,
            )
            annotations_path = detail_root / "annotations.json"
            _write_json(annotations_path, annotations)
            artifact_paths.append(
                f"{relative_root}/{check_id}/annotations.json"
            )
            match = _JOB_URL.search(str(check.get("details_url") or ""))
            if match:
                try:
                    log = client.bytes(
                        f"/repos/{owner}/{repo}/actions/jobs/{match.group('job_id')}/logs",
                        accept="text/plain",
                    )
                    log_path = detail_root / "log.txt"
                    log_path.parent.mkdir(parents=True, exist_ok=True)
                    log_path.write_bytes(log)
                    artifact_paths.append(f"{relative_root}/{check_id}/log.txt")
                except GitHubApiError as exc:
                    unavailable = detail_root / "log-unavailable.json"
                    _write_json(unavailable, {"error": str(exc)})
                    artifact_paths.append(
                        f"{relative_root}/{check_id}/log-unavailable.json"
                    )
        evidence_id = _event_id("check-run", check)
        records[evidence_id] = _record(
            evidence_id,
            "check_run",
            check.get("completed_at") or check.get("started_at"),
            _actor(check.get("app") or {}),
            f"{relative_root}/checks.json",
            scope=scope,
            commit_sha=sha,
            name=check.get("name"),
            status=check.get("status"),
            conclusion=check.get("conclusion"),
            details_url=check.get("details_url"),
            output=check.get("output"),
            artifact_paths=artifact_paths,
        )

    for status in statuses:
        evidence_id = _event_id("commit-status", status)
        records[evidence_id] = _record(
            evidence_id,
            "commit_status",
            status.get("updated_at") or status.get("created_at"),
            _actor(status.get("creator") or {}),
            f"{relative_root}/statuses.json",
            scope=scope,
            commit_sha=sha,
            name=status.get("context"),
            status=status.get("state"),
            body=status.get("description"),
            url=status.get("target_url"),
        )


def _add_reactions(
    client: GitHubClient,
    endpoint: str,
    parent_id: str,
    source_path: str,
    cutoff: datetime,
    records: dict[str, dict[str, Any]],
    destination: dict[str, Any],
    *,
    scope: str,
) -> None:
    reactions = client.paginated(endpoint)
    reactions = [
        reaction for reaction in reactions if _before_cutoff(reaction, cutoff, "created_at")
    ]
    destination[parent_id] = reactions
    for reaction in reactions:
        evidence_id = _event_id("reaction", reaction)
        records[evidence_id] = _record(
            evidence_id,
            "reaction",
            reaction.get("created_at"),
            _actor(reaction),
            source_path,
            scope=scope,
            parent_id=parent_id,
            content=reaction.get("content"),
        )


def _add_conversation_records(
    *,
    owner: str,
    repo: str,
    number: int,
    prefix: str,
    scope: str,
    pull: dict[str, Any] | None,
    issue: dict[str, Any],
    comments: list[dict[str, Any]],
    reviews: list[dict[str, Any]],
    review_comments: list[dict[str, Any]],
    threads: list[dict[str, Any]],
    timeline_events: list[dict[str, Any]],
    commits: list[dict[str, Any]],
    records: dict[str, dict[str, Any]],
) -> None:
    root_item = pull or issue
    root_id = f"github:{owner}/{repo}:{'pr' if pull else 'issue'}:{number}"
    records[root_id] = _record(
        root_id,
        "pull_request_snapshot" if pull else "issue_snapshot",
        root_item.get("created_at"),
        _actor(root_item),
        f"{prefix}/{'pull.json' if pull else 'issue.json'}",
        scope=scope,
        repository=f"{owner}/{repo}",
        number=number,
        title=root_item.get("title"),
        body=root_item.get("body"),
        state=root_item.get("state"),
        url=root_item.get("html_url"),
        base_sha=((pull or {}).get("base") or {}).get("sha"),
        head_sha=((pull or {}).get("head") or {}).get("sha"),
        merged_at=(pull or {}).get("merged_at"),
    )
    for comment in comments:
        evidence_id = _event_id("issue-comment", comment)
        records[evidence_id] = _record(
            evidence_id,
            "issue_comment",
            comment.get("created_at"),
            _actor(comment),
            f"{prefix}/issue-comments.json",
            scope=scope,
            body=_body(comment),
            url=comment.get("html_url"),
        )
    for review in reviews:
        evidence_id = _event_id("review", review)
        records[evidence_id] = _record(
            evidence_id,
            "review",
            review.get("submitted_at") or review.get("created_at"),
            _actor(review),
            f"{prefix}/reviews.json",
            scope=scope,
            body=_body(review),
            state=review.get("state"),
            commit_sha=review.get("commit_id"),
            url=review.get("html_url"),
        )
    for comment in review_comments:
        evidence_id = _event_id("review-comment", comment)
        records[evidence_id] = _record(
            evidence_id,
            "review_comment",
            comment.get("created_at"),
            _actor(comment),
            f"{prefix}/review-comments.json",
            scope=scope,
            body=_body(comment),
            parent_id=(
                f"github:review-comment:{comment.get('in_reply_to_id')}"
                if comment.get("in_reply_to_id")
                else None
            ),
            review_id=comment.get("pull_request_review_id"),
            commit_sha=comment.get("commit_id"),
            original_commit_sha=comment.get("original_commit_id"),
            path=comment.get("path"),
            line=comment.get("line"),
            original_line=comment.get("original_line"),
            side=comment.get("side"),
            diff_hunk=comment.get("diff_hunk"),
            url=comment.get("html_url"),
        )
    for thread in threads:
        comments_connection = thread.get("comments") or {}
        thread_comments = comments_connection.get("nodes") or []
        thread_id = _event_id("review-thread", thread)
        first_time = thread_comments[0].get("createdAt") if thread_comments else ""
        records[thread_id] = _record(
            thread_id,
            "review_thread",
            first_time,
            "unknown",
            f"{prefix}/review-threads.json",
            scope=scope,
            resolved=thread.get("isResolved"),
            outdated=thread.get("isOutdated"),
            resolved_by=((thread.get("resolvedBy") or {}).get("login")),
        )
        for comment in thread_comments:
            evidence_id = (
                f"github:review-comment:{comment.get('databaseId')}"
                if comment.get("databaseId")
                else _event_id("review-comment", comment)
            )
            existing = records.get(evidence_id, {})
            records[evidence_id] = {
                **_record(
                    evidence_id,
                    "review_comment",
                    comment.get("createdAt"),
                    _actor(comment),
                    f"{prefix}/review-threads.json",
                    scope=scope,
                    body=_body(comment),
                    thread_id=thread_id,
                    parent_id=(
                        _event_id("review-comment", comment.get("replyTo") or {})
                        if comment.get("replyTo")
                        else None
                    ),
                    commit_sha=((comment.get("commit") or {}).get("oid")),
                    original_commit_sha=((comment.get("originalCommit") or {}).get("oid")),
                    path=comment.get("path"),
                    line=comment.get("line"),
                    original_line=comment.get("originalLine"),
                    diff_hunk=comment.get("diffHunk"),
                    outdated=comment.get("outdated"),
                    url=comment.get("url"),
                ),
                **existing,
                "thread_id": thread_id,
            }
    for event in timeline_events:
        evidence_id = _event_id("timeline", event)
        records[evidence_id] = _record(
            evidence_id,
            f"timeline_{event.get('event') or 'event'}",
            event.get("created_at"),
            _actor(event.get("actor") or {}),
            f"{prefix}/timeline-events.json",
            scope=scope,
            commit_sha=event.get("sha") or event.get("commit_id"),
            body=event.get("body"),
            url=event.get("html_url"),
        )
    for index, commit in enumerate(commits, 1):
        sha = str(commit.get("sha") or "")
        evidence_id = f"github:commit:{owner}/{repo}:{sha}"
        records[evidence_id] = _record(
            evidence_id,
            "commit",
            _commit_timestamp(commit),
            _actor(commit.get("author") or {}),
            f"{prefix}/commits.json",
            scope=scope,
            commit_sha=sha,
            body=((commit.get("commit") or {}).get("message")),
            url=commit.get("html_url"),
            artifact_paths=[f"{prefix}/diffs/{index:04d}-{sha}.patch"],
        )


def _discover_links(
    owner: str,
    repo: str,
    records: dict[str, dict[str, Any]],
    closing: list[dict[str, Any]],
    timeline_events: list[dict[str, Any]],
) -> dict[tuple[str, str, int], set[str]]:
    found: dict[tuple[str, str, int], set[str]] = {}

    def add(item_owner: str, item_repo: str, number: int, evidence_id: str) -> None:
        found.setdefault((item_owner, item_repo, number), set()).add(evidence_id)

    for evidence_id, record in records.items():
        if record.get("scope") != "primary":
            continue
        text = str(record.get("body") or "")
        for match in _ITEM_URL.finditer(text):
            add(match.group("owner"), match.group("repo"), int(match.group("number")), evidence_id)
        for match in _ITEM_REF.finditer(text):
            add(
                match.group("owner") or owner,
                match.group("repo") or repo,
                int(match.group("number")),
                evidence_id,
            )
        url = str(record.get("url") or "")
        for match in _ITEM_URL.finditer(url):
            add(match.group("owner"), match.group("repo"), int(match.group("number")), evidence_id)
    for item in closing:
        name_with_owner = ((item.get("repository") or {}).get("nameWithOwner") or "")
        if "/" not in name_with_owner:
            continue
        item_owner, item_repo = name_with_owner.split("/", 1)
        add(item_owner, item_repo, int(item.get("number")), "github:closing-issue-reference")

    def walk(value: Any, evidence_id: str) -> None:
        if isinstance(value, str):
            for match in _ITEM_URL.finditer(value):
                add(
                    match.group("owner"),
                    match.group("repo"),
                    int(match.group("number")),
                    evidence_id,
                )
        elif isinstance(value, dict):
            for child in value.values():
                walk(child, evidence_id)
        elif isinstance(value, list):
            for child in value:
                walk(child, evidence_id)

    for event in timeline_events:
        walk(event, _event_id("timeline", event))
    return found


def _collect_prior_proposals(
    client: GitHubClient,
    reviewer_repo: str,
    cutoff: datetime,
    source_url: str,
) -> list[dict[str, Any]]:
    queries = [
        f"repo:{reviewer_repo} is:pr label:agent-learning",
        f'repo:{reviewer_repo} is:pr "learn:" in:title',
    ]
    proposals: dict[str, dict[str, Any]] = {}
    for query in queries:
        for page in range(1, 11):
            encoded = urllib.parse.urlencode(
                {"q": query, "per_page": 100, "page": page}
            )
            payload = client.json(f"/search/issues?{encoded}")
            items = payload.get("items") or []
            if not isinstance(items, list):
                raise GitHubApiError("GitHub issue search returned a non-list items field")
            for item in items:
                if not isinstance(item, dict):
                    continue
                if not _before_cutoff(item, cutoff, "created_at"):
                    continue
                if item.get("html_url") == source_url:
                    continue
                proposals[str(item.get("id"))] = {
                    "number": item.get("number"),
                    "title": item.get("title"),
                    "body": item.get("body"),
                    "state": item.get("state"),
                    "url": item.get("html_url"),
                    "created_at": item.get("created_at"),
                    "updated_at": item.get("updated_at"),
                    "labels": [label.get("name") for label in item.get("labels") or []],
                }
            searchable = min(int(payload.get("total_count") or len(items)), 1000)
            if len(items) < 100 or page * 100 >= searchable:
                break
    return sorted(proposals.values(), key=lambda item: (item.get("number") or 0))


def _inventory(root: Path) -> list[dict[str, Any]]:
    files: list[dict[str, Any]] = []
    for path in sorted(root.rglob("*")):
        if not path.is_file() or path.name == "manifest.json":
            continue
        content = path.read_bytes()
        files.append(
            {
                "path": str(path.relative_to(root)),
                "bytes": len(content),
                "sha256": hashlib.sha256(content).hexdigest(),
            }
        )
    return files


def collect_evidence(
    source_pr: str,
    out_dir: str | Path,
    *,
    token: str,
    requested_by: str,
    authenticated_as: str,
    reviewer_repo: str = "strands-agents/devtools",
    client: GitHubClient | None = None,
    now: datetime | None = None,
) -> Path:
    """Collect a complete, cutoff-bound evidence package and return its manifest path."""
    owner, repo, number = parse_source_pr(source_pr)
    cutoff = (now or datetime.now(timezone.utc)).astimezone(timezone.utc)
    cutoff_text = cutoff.isoformat().replace("+00:00", "Z")
    root = Path(out_dir).resolve()
    root.mkdir(parents=True, exist_ok=True)
    api = client or GitHubClient(token)
    raw = root / "raw"
    primary_prefix = "raw"
    records: dict[str, dict[str, Any]] = {}

    pull = api.json(f"/repos/{owner}/{repo}/pulls/{number}")
    frozen_base = str((pull.get("base") or {}).get("sha") or "")
    frozen_head = str((pull.get("head") or {}).get("sha") or "")
    if not frozen_base or not frozen_head:
        raise GitHubApiError("pull request response did not contain base.sha and head.sha")
    _write_json(raw / "pull.json", pull)

    issue_comments = api.paginated(f"/repos/{owner}/{repo}/issues/{number}/comments")
    issue_comments = [
        item for item in issue_comments if _before_cutoff(item, cutoff, "created_at")
    ]
    reviews = api.paginated(f"/repos/{owner}/{repo}/pulls/{number}/reviews")
    reviews = [item for item in reviews if _before_cutoff(item, cutoff, "submitted_at", "created_at")]
    review_comments = api.paginated(f"/repos/{owner}/{repo}/pulls/{number}/comments")
    review_comments = [
        item for item in review_comments if _before_cutoff(item, cutoff, "created_at")
    ]
    timeline_events = api.paginated(
        f"/repos/{owner}/{repo}/issues/{number}/timeline",
        accept=_TIMELINE_ACCEPT,
    )
    timeline_events = [
        item for item in timeline_events if _before_cutoff(item, cutoff, "created_at")
    ]
    threads, closing = _review_threads(api, owner, repo, number)
    threads = _freeze_threads(threads, cutoff)
    commits = api.paginated(f"/repos/{owner}/{repo}/pulls/{number}/commits")
    commits = _freeze_commits(commits, frozen_head, cutoff)

    _write_json(raw / "issue-comments.json", issue_comments)
    _write_json(raw / "reviews.json", reviews)
    _write_json(raw / "review-comments.json", review_comments)
    _write_json(raw / "review-threads.json", threads)
    _write_json(raw / "timeline-events.json", timeline_events)
    _write_json(raw / "commits.json", commits)

    _add_conversation_records(
        owner=owner,
        repo=repo,
        number=number,
        prefix=primary_prefix,
        scope="primary",
        pull=pull,
        issue=pull,
        comments=issue_comments,
        reviews=reviews,
        review_comments=review_comments,
        threads=threads,
        timeline_events=timeline_events,
        commits=commits,
        records=records,
    )

    final_diff = api.bytes(
        f"/repos/{owner}/{repo}/compare/{frozen_base}...{frozen_head}",
        accept="application/vnd.github.v3.diff",
    )
    (raw / "diffs").mkdir(parents=True, exist_ok=True)
    (raw / "diffs" / "final.patch").write_bytes(final_diff)
    for index, commit in enumerate(commits, 1):
        sha = str(commit.get("sha"))
        patch = api.bytes(
            f"/repos/{owner}/{repo}/commits/{sha}",
            accept="application/vnd.github.v3.diff",
        )
        (raw / "diffs" / f"{index:04d}-{sha}.patch").write_bytes(patch)
        _collect_checks(
            api,
            owner,
            repo,
            sha,
            raw / "checks" / sha,
            f"raw/checks/{sha}",
            cutoff,
            records,
            include_failure_details=True,
            scope="primary",
        )

    reactions: dict[str, Any] = {}
    root_evidence_id = f"github:{owner}/{repo}:pr:{number}"
    _add_reactions(
        api,
        f"/repos/{owner}/{repo}/issues/{number}/reactions",
        root_evidence_id,
        "raw/reactions.json",
        cutoff,
        records,
        reactions,
        scope="primary",
    )
    for comment in issue_comments:
        parent_id = _event_id("issue-comment", comment)
        _add_reactions(
            api,
            f"/repos/{owner}/{repo}/issues/comments/{comment.get('id')}/reactions",
            parent_id,
            "raw/reactions.json",
            cutoff,
            records,
            reactions,
            scope="primary",
        )
    for comment in review_comments:
        parent_id = _event_id("review-comment", comment)
        _add_reactions(
            api,
            f"/repos/{owner}/{repo}/pulls/comments/{comment.get('id')}/reactions",
            parent_id,
            "raw/reactions.json",
            cutoff,
            records,
            reactions,
            scope="primary",
        )
    _write_json(raw / "reactions.json", reactions)

    source_url = str(pull.get("html_url") or f"https://github.com/{owner}/{repo}/pull/{number}")
    links = _discover_links(owner, repo, records, closing, timeline_events)
    links.pop((owner, repo, number), None)
    linked_index: list[dict[str, Any]] = []
    for item_owner, item_repo, item_number in sorted(links):
        item_key = f"{item_owner}/{item_repo}#{item_number}"
        folder = raw / "linked" / _slug(item_key)
        prefix = f"raw/linked/{_slug(item_key)}"
        index_entry: dict[str, Any] = {
            "item": item_key,
            "referenced_by": sorted(links[(item_owner, item_repo, item_number)]),
        }
        try:
            issue = api.json(f"/repos/{item_owner}/{item_repo}/issues/{item_number}")
            is_pull = bool(issue.get("pull_request"))
            linked_pull = (
                api.json(f"/repos/{item_owner}/{item_repo}/pulls/{item_number}")
                if is_pull
                else None
            )
            linked_comments = api.paginated(
                f"/repos/{item_owner}/{item_repo}/issues/{item_number}/comments"
            )
            linked_comments = [
                item
                for item in linked_comments
                if _before_cutoff(item, cutoff, "created_at")
            ]
            linked_timeline = api.paginated(
                f"/repos/{item_owner}/{item_repo}/issues/{item_number}/timeline",
                accept=_TIMELINE_ACCEPT,
            )
            linked_timeline = [
                item
                for item in linked_timeline
                if _before_cutoff(item, cutoff, "created_at")
            ]
            linked_reviews: list[dict[str, Any]] = []
            linked_review_comments: list[dict[str, Any]] = []
            linked_threads: list[dict[str, Any]] = []
            linked_commits: list[dict[str, Any]] = []
            if linked_pull:
                linked_reviews = api.paginated(
                    f"/repos/{item_owner}/{item_repo}/pulls/{item_number}/reviews"
                )
                linked_reviews = [
                    item
                    for item in linked_reviews
                    if _before_cutoff(item, cutoff, "submitted_at", "created_at")
                ]
                linked_review_comments = api.paginated(
                    f"/repos/{item_owner}/{item_repo}/pulls/{item_number}/comments"
                )
                linked_review_comments = [
                    item
                    for item in linked_review_comments
                    if _before_cutoff(item, cutoff, "created_at")
                ]
                linked_threads, _ = _review_threads(
                    api, item_owner, item_repo, item_number
                )
                linked_threads = _freeze_threads(linked_threads, cutoff)
                linked_base = str((linked_pull.get("base") or {}).get("sha") or "")
                linked_head = str((linked_pull.get("head") or {}).get("sha") or "")
                if not linked_base or not linked_head:
                    raise GitHubApiError(
                        f"linked pull request {item_key} did not contain base.sha and head.sha"
                    )
                linked_commits = api.paginated(
                    f"/repos/{item_owner}/{item_repo}/pulls/{item_number}/commits"
                )
                linked_commits = _freeze_commits(linked_commits, linked_head, cutoff)
            _write_json(folder / "issue.json", issue)
            if linked_pull:
                _write_json(folder / "pull.json", linked_pull)
            _write_json(folder / "issue-comments.json", linked_comments)
            _write_json(folder / "timeline-events.json", linked_timeline)
            _write_json(folder / "reviews.json", linked_reviews)
            _write_json(folder / "review-comments.json", linked_review_comments)
            _write_json(folder / "review-threads.json", linked_threads)
            _write_json(folder / "commits.json", linked_commits)
            if linked_pull:
                diff = api.bytes(
                    f"/repos/{item_owner}/{item_repo}/compare/{linked_base}...{linked_head}",
                    accept="application/vnd.github.v3.diff",
                )
                _write_text(folder / "diffs" / "final.patch", diff.decode(errors="replace"))
                for index, commit in enumerate(linked_commits, 1):
                    sha = str(commit.get("sha"))
                    patch = api.bytes(
                        f"/repos/{item_owner}/{item_repo}/commits/{sha}",
                        accept="application/vnd.github.v3.diff",
                    )
                    _write_text(
                        folder / "diffs" / f"{index:04d}-{sha}.patch",
                        patch.decode(errors="replace"),
                    )
                    _collect_checks(
                        api,
                        item_owner,
                        item_repo,
                        sha,
                        folder / "checks" / sha,
                        f"{prefix}/checks/{sha}",
                        cutoff,
                        records,
                        include_failure_details=False,
                        scope=item_key,
                    )
            _add_conversation_records(
                owner=item_owner,
                repo=item_repo,
                number=item_number,
                prefix=prefix,
                scope=item_key,
                pull=linked_pull,
                issue=issue,
                comments=linked_comments,
                reviews=linked_reviews,
                review_comments=linked_review_comments,
                threads=linked_threads,
                timeline_events=linked_timeline,
                commits=linked_commits,
                records=records,
            )
            index_entry.update(
                {
                    "status": "collected",
                    "kind": "pull_request" if linked_pull else "issue",
                    "title": issue.get("title"),
                    "state": issue.get("state"),
                    "url": issue.get("html_url"),
                    "path": prefix,
                }
            )
        except (GitHubApiError, ValueError) as exc:
            index_entry.update({"status": "unavailable", "error": str(exc)})
        linked_index.append(index_entry)
    _write_json(raw / "linked" / "index.json", linked_index)

    proposals = _collect_prior_proposals(api, reviewer_repo, cutoff, source_url)
    _write_json(root / "prior-learning-proposals.json", proposals)

    timeline = sorted(
        records.values(),
        key=lambda item: (
            str(item.get("occurred_at") or "9999-12-31T23:59:59Z"),
            str(item.get("evidence_id")),
        ),
    )
    timeline_path = root / "timeline.jsonl"
    timeline_path.write_text(
        "".join(json.dumps(item, sort_keys=True) + "\n" for item in timeline)
    )

    run_suffix = os.environ.get("GITHUB_RUN_ID") or (
        cutoff.strftime("%Y%m%d%H%M%S") + "-" + frozen_head[:8]
    )
    manifest = {
        "schema_version": 1,
        "run_id": f"learning-run-{run_suffix}",
        "source_pr": {
            "owner": owner,
            "repo": repo,
            "number": number,
            "url": source_url,
        },
        "requested_by": requested_by,
        "authenticated_as": authenticated_as,
        "cutoff": cutoff_text,
        "collected_at": datetime.now(timezone.utc).isoformat().replace("+00:00", "Z"),
        "base_sha": frozen_base,
        "head_sha": frozen_head,
        "collector_version": 1,
        "collection": {
            "primary_complete": True,
            "comments": len(issue_comments),
            "reviews": len(reviews),
            "review_comments": len(review_comments),
            "review_threads": len(threads),
            "commits": len(commits),
            "linked_items": len(linked_index),
            "linked_unavailable": sum(
                item.get("status") == "unavailable" for item in linked_index
            ),
            "prior_proposals": len(proposals),
        },
        "files": _inventory(root),
    }
    manifest_path = root / "manifest.json"
    _write_json(manifest_path, manifest)
    return manifest_path
