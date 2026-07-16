from __future__ import annotations

import json
from datetime import datetime, timezone

import pytest

from strandly_harness.learning.evidence import (
    GitHubApiError,
    _collect_prior_proposals,
    _freeze_threads,
    collect_evidence,
    parse_source_pr,
    verify_github_identity,
)


class FakeClient:
    def __init__(self, login: str = "strandly-the-agent") -> None:
        self.login = login
        self.byte_paths: list[str] = []

    def json(self, path: str, *, accept: str = ""):
        if path == "/user":
            return {"login": self.login}
        if path.endswith("/pulls/7"):
            return {
                "number": 7,
                "title": "Improve retries",
                "body": "No linked items.",
                "state": "closed",
                "created_at": "2026-01-01T00:00:00Z",
                "merged_at": "2026-01-03T00:00:00Z",
                "html_url": "https://github.com/acme/widgets/pull/7",
                "user": {"login": "author"},
                "base": {"sha": "base"},
                "head": {"sha": "head"},
            }
        if path.endswith("/commits/head/status"):
            return {"statuses": []}
        if path.startswith("/search/issues?"):
            return {"items": []}
        raise AssertionError(f"unexpected json path: {path}")

    def paginated(self, path: str, *, accept: str = "", list_key: str | None = None):
        if path.endswith("/pulls/7/commits"):
            return [
                {
                    "sha": "head",
                    "html_url": "https://github.com/acme/widgets/commit/head",
                    "author": {"login": "author"},
                    "commit": {
                        "message": "Fix retry handling",
                        "author": {"date": "2026-01-02T00:00:00Z"},
                        "committer": {"date": "2026-01-02T00:00:00Z"},
                    },
                }
            ]
        return []

    def graphql(self, query: str, variables: dict):
        return {
            "repository": {
                "pullRequest": {
                    "reviewThreads": {
                        "nodes": [],
                        "pageInfo": {"hasNextPage": False, "endCursor": None},
                    },
                    "closingIssuesReferences": {"nodes": []},
                }
            }
        }

    def bytes(self, path: str, *, accept: str):
        self.byte_paths.append(path)
        return b"diff --git a/a b/a\n"


@pytest.mark.parametrize(
    ("value", "expected"),
    [
        ("https://github.com/acme/widgets/pull/7", ("acme", "widgets", 7)),
        ("acme/widgets#7", ("acme", "widgets", 7)),
    ],
)
def test_parse_source_pr(value, expected):
    assert parse_source_pr(value) == expected


def test_verify_github_identity_fails_closed():
    with pytest.raises(GitHubApiError, match="expected strandly-the-agent"):
        verify_github_identity(FakeClient("someone-else"))


def test_collect_evidence_writes_manifest_and_timeline(tmp_path):
    client = FakeClient()
    manifest_path = collect_evidence(
        "https://github.com/acme/widgets/pull/7",
        tmp_path / "run",
        token="test-token",
        requested_by="maintainer",
        authenticated_as="strandly-the-agent",
        client=client,
        now=datetime(2026, 1, 4, tzinfo=timezone.utc),
    )
    manifest = json.loads(manifest_path.read_text())
    assert manifest["source_pr"]["url"].endswith("/pull/7")
    assert manifest["requested_by"] == "maintainer"
    assert manifest["authenticated_as"] == "strandly-the-agent"
    assert manifest["collection"]["primary_complete"] is True
    timeline = [
        json.loads(line)
        for line in (manifest_path.parent / "timeline.jsonl").read_text().splitlines()
    ]
    assert {item["kind"] for item in timeline} >= {"pull_request_snapshot", "commit"}
    assert (manifest_path.parent / "raw/diffs/final.patch").is_file()
    assert "/repos/acme/widgets/compare/base...head" in client.byte_paths


def test_freeze_threads_drops_post_cutoff_comments_and_empty_threads():
    cutoff = datetime(2026, 1, 2, tzinfo=timezone.utc)
    threads = [
        {
            "id": "thread-1",
            "comments": {
                "totalCount": 2,
                "nodes": [
                    {"id": "before", "createdAt": "2026-01-01T00:00:00Z"},
                    {"id": "after", "createdAt": "2026-01-03T00:00:00Z"},
                ],
            },
        },
        {
            "id": "thread-2",
            "comments": {
                "totalCount": 1,
                "nodes": [{"id": "future", "createdAt": "2026-01-03T00:00:00Z"}],
            },
        },
    ]
    frozen = _freeze_threads(threads, cutoff)
    assert [thread["id"] for thread in frozen] == ["thread-1"]
    assert frozen[0]["comments"]["totalCount"] == 1
    assert [item["id"] for item in frozen[0]["comments"]["nodes"]] == ["before"]


def test_prior_proposal_search_paginates_beyond_first_page():
    class SearchClient:
        def __init__(self):
            self.pages: list[int] = []

        def json(self, path: str):
            from urllib.parse import parse_qs, urlparse

            page = int(parse_qs(urlparse(path).query)["page"][0])
            self.pages.append(page)
            start = (page - 1) * 100
            count = 100 if page == 1 else 1
            return {
                "total_count": 101,
                "items": [
                    {
                        "id": index,
                        "number": index,
                        "title": f"Learn {index}",
                        "body": "Proposal",
                        "state": "open",
                        "html_url": f"https://github.com/acme/reviewer/pull/{index}",
                        "created_at": "2026-01-01T00:00:00Z",
                        "updated_at": "2026-01-01T00:00:00Z",
                        "labels": [{"name": "agent-learning"}],
                    }
                    for index in range(start + 1, start + count + 1)
                ],
            }

    client = SearchClient()
    proposals = _collect_prior_proposals(
        client,
        "acme/reviewer",
        datetime(2026, 1, 2, tzinfo=timezone.utc),
        "https://github.com/acme/source/pull/1",
    )
    assert len(proposals) == 101
    assert client.pages == [1, 2, 1, 2]
