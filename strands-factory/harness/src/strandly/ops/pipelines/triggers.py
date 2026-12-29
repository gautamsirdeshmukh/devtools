"""The GitHub poller: start pipeline runs from what happens on the repositories in scope.

It reads GitHub with the owner's read-only token on a schedule (the owner cannot add webhooks to
these repositories) and starts runs in-process through :class:`~.runs.Runs`:

=====================================================  ===============  ==========================
event                                                  pipeline         dedup key
=====================================================  ===============  ==========================
the owner's review is requested on someone's PR        review-others    the ``review_requested``
                                                                        issue event
the owner opens a PR, or marks one ready for review    review-own       ``opened``, or the
                                                                        ``ready_for_review`` event
the trigger label is added to an issue                 implement        the ``labeled`` event
a watched PR gets a new CI failure or new review       review-own       the failing head commit and
comments from someone other than the owner                              the new comments
=====================================================  ===============  ==========================

Every key names a GitHub event, so seeing it again on the next poll starts nothing. Events from
before the poller's first run are ignored, so turning it on never starts a backlog. A pull request
a pipeline opened is watched rather than started as the owner's own (it is already merge-ready),
and a watched pull request starts no new round while its last round still runs.
"""

from __future__ import annotations

import hashlib
import logging
import os
from typing import Any

from strandly.ops.pipelines import model
from strandly.ops.pipelines.github import TRIGGER_RULES, GitHub
from strandly.ops.pipelines.publish import MARKER_PREFIX
from strandly.ops.pipelines.runs import TERMINAL, Runs
from strandly.ops.pipelines.store import Store

logger = logging.getLogger(__name__)

#: Check conclusions and commit states that count as a CI failure.
FAILED_CONCLUSIONS = frozenset({"failure", "timed_out", "startup_failure"})
FAILED_STATES = frozenset({"failure", "error"})


def _login(entity: Any) -> str:
    return str((entity or {}).get("login") or "").lower() if isinstance(entity, dict) else ""


def _latest(
    events: list[dict[str, Any]], kind: str, match: Any = lambda _e: True
) -> dict[str, Any] | None:
    found = [e for e in events if e.get("event") == kind and match(e)]
    return max(found, key=lambda e: (e.get("created_at") or "", e.get("id") or 0), default=None)


class Poller:
    def __init__(
        self, gh: GitHub, store: Store, runs: Runs, *, repos: frozenset[str], owner: str, label: str
    ) -> None:
        self._gh = gh
        self._store = store
        self._runs = runs
        self._repos = sorted(repos)
        self._owner = owner.lower()
        self._label = label

    def poll(self, now: str) -> list[str]:
        """One pass over every repository and watch; returns the dedup keys of the runs started."""
        since = self._store.poller_started_at(now)
        started: list[str] = []
        watches = {(w["repo"], w["number"]): w for w in self._store.watches()}
        for repo in self._repos:
            for pull in self._gh.pages(f"/repos/{repo}/pulls", {"state": "open"}):
                started += self._pull(
                    repo, pull, since, watched=(repo, pull["number"]) in watches, now=now
                )
            for issue in self._gh.pages(
                f"/repos/{repo}/issues", {"state": "open", "labels": self._label}
            ):
                if "pull_request" not in issue:
                    started += self._labeled(repo, issue, since, now)
        for watch in watches.values():
            if watch["repo"] in self._repos:
                started += self._watched(watch, now)
        return started

    # ---- T1 --------------------------------------------------------------------------------

    def _pull(
        self, repo: str, pull: dict[str, Any], since: str, *, watched: bool, now: str
    ) -> list[str]:
        number = pull["number"]
        author = _login(pull.get("user"))
        requested = {_login(r) for r in pull.get("requested_reviewers") or []}
        if author != self._owner and self._owner in requested:
            events = self._events(repo, number)
            event = _latest(
                events,
                "review_requested",
                lambda e: _login(e.get("requested_reviewer")) == self._owner,
            )
            if event and (event.get("created_at") or "") >= since:
                key = f"github:review_requested:{repo}#{number}:{event['id']}"
                return _created(
                    key,
                    self._start(
                        "review-others", repo, number, True, "github:review_requested", key, now
                    ),
                )
        published = MARKER_PREFIX in (pull.get("body") or "")
        if author == self._owner and not pull.get("draft") and not watched and not published:
            ready = _latest(self._events(repo, number), "ready_for_review")
            if ready:
                key, at, trigger = (
                    f"ready:{ready['id']}",
                    ready.get("created_at") or "",
                    "github:pr_ready",
                )
            else:
                key, at, trigger = "opened", pull.get("created_at") or "", "github:pr_opened"
            if at >= since:
                key = f"{trigger}:{repo}#{number}:{key}"
                return _created(
                    key, self._start("review-own", repo, number, True, trigger, key, now)
                )
        return []

    def _labeled(self, repo: str, issue: dict[str, Any], since: str, now: str) -> list[str]:
        number = issue["number"]
        event = _latest(
            self._events(repo, number),
            "labeled",
            lambda e: (e.get("label") or {}).get("name") == self._label,
        )
        if not event or (event.get("created_at") or "") < since:
            return []
        key = f"github:labeled:{repo}#{number}:{event['id']}"
        return _created(
            key, self._start("implement", repo, number, False, "github:labeled", key, now)
        )

    def _events(self, repo: str, number: int) -> list[dict[str, Any]]:
        return [
            e
            for e in self._gh.pages(f"/repos/{repo}/issues/{number}/events")
            if isinstance(e, dict)
        ]

    # ---- PO2 -------------------------------------------------------------------------------

    def _watched(self, watch: dict[str, Any], now: str) -> list[str]:
        repo, number = watch["repo"], watch["number"]
        pull = self._gh.request("GET", f"/repos/{repo}/pulls/{number}")
        if pull is None or pull.get("state") != "open":
            self._store.end_watch(repo, number)
            logger.info("pipelines: stopped watching %s#%s", repo, number)
            return []
        active = watch.get("active_run")
        if active:
            run = self._store.get_run(active)
            if run is not None and self._runs.status(run) not in TERMINAL:
                return []
        sha = (pull.get("head") or {}).get("sha") or ""
        new_failure = bool(sha) and sha != watch.get("ci_sha") and self._ci_failed(repo, sha)
        comments = self._new_comments(repo, number, watch["since"])
        if not new_failure and not comments:
            return []
        digest = hashlib.sha256(",".join(sorted(ref for ref, _ in comments)).encode()).hexdigest()[
            :16
        ]
        trigger = "github:ci_failed" if new_failure else "github:review_comments"
        key = f"github:watch:{repo}#{number}:{sha if new_failure else '-'}:{digest if comments else '-'}"
        started = self._start("review-own", repo, number, True, trigger, key, now)
        if started is None:
            return []
        values: dict[str, Any] = {"active_run": model.run_id_for(key)}
        if new_failure:
            values["ci_sha"] = sha
        if comments:
            values["since"] = max(at for _, at in comments)
        self._store.update_watch(repo, number, **values)
        return _created(key, started)

    def _ci_failed(self, repo: str, sha: str) -> bool:
        checks = (
            self._gh.request(
                "GET", f"/repos/{repo}/commits/{sha}/check-runs", query={"per_page": 100}
            )
            or {}
        )
        if any(c.get("conclusion") in FAILED_CONCLUSIONS for c in checks.get("check_runs") or []):
            return True
        status = self._gh.request("GET", f"/repos/{repo}/commits/{sha}/status") or {}
        return any(s.get("state") in FAILED_STATES for s in status.get("statuses") or [])

    def _new_comments(self, repo: str, number: int, since: str) -> list[tuple[str, str]]:
        """``(ref, created_at)`` of every comment and review newer than ``since`` by someone else."""
        found: list[tuple[str, str]] = []
        sources = (
            (
                "issue-comment",
                f"/repos/{repo}/issues/{number}/comments",
                {"since": since},
                "created_at",
            ),
            (
                "review-comment",
                f"/repos/{repo}/pulls/{number}/comments",
                {"since": since},
                "created_at",
            ),
            ("review", f"/repos/{repo}/pulls/{number}/reviews", None, "submitted_at"),
        )
        for kind, path, query, stamp in sources:
            for item in self._gh.pages(path, query):
                user = item.get("user") or {}
                at = item.get(stamp) or ""
                if at <= since or _login(user) == self._owner or user.get("type") == "Bot":
                    continue
                if kind == "review" and (
                    item.get("state") == "PENDING"
                    or not (item.get("body") or item.get("state") == "CHANGES_REQUESTED")
                ):
                    continue
                found.append((f"{kind}:{item['id']}", at))
        return found

    # ---- starting --------------------------------------------------------------------------

    def _start(
        self,
        pipeline: str,
        repo: str,
        number: int,
        pull_request: bool,
        trigger: str,
        key: str,
        now: str,
    ) -> bool | None:
        """Start the run for ``key``: ``True`` if this poll created it, ``False`` if it existed,
        ``None`` if starting failed (the next poll tries again)."""
        try:
            _run_id, created = self._runs.start(
                pipeline=pipeline,
                subject={"repo": repo, "number": number, "pull_request": pull_request},
                notes=None,
                trigger=trigger,
                dedup_key=key,
                now=now,
                # A GitHub event started it: the owner hears in their Slack DM, never on GitHub.
                origin={"kind": "github", "repo": repo, "number": number, "comment_id": None},
            )
        except Exception:  # noqa: BLE001 — one failed start must not stop the poll; retried next poll
            logger.exception("pipelines: starting %s for %s failed", pipeline, key)
            return None
        return created


def _created(key: str, started: bool | None) -> list[str]:
    return [key] if started else []


def lambda_handler(event: Any = None, context: Any = None) -> dict[str, Any]:
    """The scheduled poll."""
    import boto3

    store = Store(boto3.client("dynamodb"), os.environ["PIPELINES_CONTROL_TABLE"])
    token = (
        boto3.client("secretsmanager")
        .get_secret_value(SecretId=os.environ["PIPELINES_READ_TOKEN_SECRET"])["SecretString"]
        .strip()
    )
    repos = frozenset(
        r.strip().lower() for r in os.environ["PIPELINES_REPOS"].split(",") if r.strip()
    )
    poller = Poller(
        GitHub(token, TRIGGER_RULES, repos),
        store,
        Runs(store, boto3.client("lambda"), os.environ["PIPELINES_ORCHESTRATOR"]),
        repos=repos,
        owner=os.environ["PIPELINES_OWNER_GITHUB"],
        label=os.environ.get("PIPELINES_TRIGGER_LABEL", "factory"),
    )
    started = poller.poll(model.now_iso())
    logger.info("pipelines: poll started %d run(s)", len(started))
    return {"started": started}
