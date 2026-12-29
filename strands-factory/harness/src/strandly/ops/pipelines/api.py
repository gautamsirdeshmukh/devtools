"""The Pipelines API: start runs, read runs and packets, and record the owner's decisions.

Two front doors serve the same routes and JSON (``docs/pipelines-api.md``):

- :func:`iam_handler`, a Function URL with ``AWS_IAM`` auth. Lambda verifies the SigV4 signature;
  this handler then admits only the principals configured for each role and denies everything
  else, including principals whose own IAM policy would let them call the URL:

  ========  ==========================================================================
  role      may
  ========  ==========================================================================
  agent     start runs and read (the Slack head's agent runtime). Never decides.
  relay     read, with each packet's decision token; record a packet's Slack delivery;
            decide for the Slack user who clicked, who must be the owner (the Slack
            head's relay, which verified Slack's request signature)
  owner     start runs, read and decide (the owner's own principals, such as Desktop)
  ========  ==========================================================================

- :func:`portal_handler`, the dashboard HTTP API behind its Cognito authorizer, under
  ``/api/pipelines``. Only the people-directory row bound to the caller's Cognito user whose GitHub
  login is the owner's is admitted, as the owner.

A Slack decision proves itself with the button's decision token (:mod:`.tokens`); any other
decision names the digest of the packet the owner saw. Either way the decision applies only to that
exact packet.
"""

from __future__ import annotations

import base64
import functools
import json
import logging
import os
import re
import time
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from typing import Any
from urllib.parse import quote

from strandly.ops.people import PEOPLE_TABLE_ENV, PeopleDirectory
from strandly.ops.pipelines import model
from strandly.ops.pipelines.decisions import Decisions, NotFound
from strandly.ops.pipelines.explain import Explainer
from strandly.ops.pipelines.runs import Runs, RunStartFailed
from strandly.ops.pipelines.store import Store
from strandly.ops.pipelines.tokens import InvalidToken, Tokens

logger = logging.getLogger(__name__)

PORTAL_PREFIX = ("api", "pipelines")
LIST_DEFAULT = 20
LIST_MAX = 50
ARTIFACT_URL_SECONDS = 300
#: The artifact bucket's top-level areas: the desktop worker's and the checks runtime's outputs.
ARTIFACT_AREAS = ("runs", "gates")
_SEQ_RE = re.compile(r"^[0-9]{1,10}$")
_CHANNEL_RE = re.compile(r"^[CDG][A-Z0-9]{2,}$")
_TS_RE = re.compile(r"^[0-9]{6,12}\.[0-9]{6}$")
_COGNITO_SUB_RE = re.compile(r"^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$")
_ASSUMED_ROLE_RE = re.compile(r"^arn:(aws[a-z-]*):sts::([0-9]{12}):assumed-role/([^/]+)/[^/]+$")
_IAM_ARN_RE = re.compile(r"^arn:(aws[a-z-]*):iam::([0-9]{12}):(role|user)/(?:[^/]+/)*([^/]+)$")


class HttpError(Exception):
    def __init__(self, status: int, message: str) -> None:
        super().__init__(message)
        self.status = status
        self.message = message


@dataclass(frozen=True)
class Caller:
    """An authenticated, authorized caller: its role, who it is, and what started runs it starts."""

    role: str  # agent | relay | owner
    actor: str  # iam:<name> | portal:<login>
    trigger: str  # the StartRun trigger for runs it starts


@dataclass(frozen=True)
class Settings:
    #: Repositories runs may start on.
    repos: frozenset[str]
    owner_slack_user: str
    portal_url: str | None
    artifacts_bucket: str | None
    #: The desktop worker's job queue and id, which explain reads the worker's state from.
    desktop_queue_url: str | None = None
    worker_id: str = "desktop"

    @classmethod
    def from_env(cls) -> Settings:
        return cls(
            repos=frozenset(
                r.strip().lower()
                for r in os.environ.get("PIPELINES_REPOS", "").split(",")
                if r.strip()
            ),
            owner_slack_user=os.environ.get("PIPELINES_OWNER_SLACK_USER", ""),
            portal_url=os.environ.get("PIPELINES_PORTAL_URL") or None,
            artifacts_bucket=os.environ.get("PIPELINES_ARTIFACTS_BUCKET") or None,
            desktop_queue_url=os.environ.get("PIPELINES_DESKTOP_QUEUE_URL") or None,
            worker_id=os.environ.get("PIPELINES_WORKER_ID") or "desktop",
        )


class Api:
    def __init__(
        self,
        store: Store,
        runs: Runs,
        decisions: Decisions,
        settings: Settings,
        *,
        tokens: Tokens | None = None,
        s3: Any = None,
        sqs: Any = None,
        clock: Callable[[], float] = time.time,
    ) -> None:
        self._store = store
        self._runs = runs
        self._decisions = decisions
        self._settings = settings
        self._tokens = tokens
        self._s3 = s3
        self._clock = clock
        self._explainer = Explainer(
            store,
            runs,
            s3=s3,
            sqs=sqs,
            bucket=settings.artifacts_bucket,
            queue_url=settings.desktop_queue_url,
            worker=settings.worker_id,
            clock=clock,
        )

    def handle(
        self, method: str, segments: list[str], query: dict[str, str], body: Any, caller: Caller
    ) -> tuple[int, dict[str, Any]]:
        try:
            return self._route(method, segments, query, body, caller)
        except HttpError as e:
            return e.status, {"error": e.message}
        except model.InvalidRequest as e:
            return 400, {"error": str(e)}
        except NotFound as e:
            return 404, {"error": str(e)}

    # ---- routing ---------------------------------------------------------------------------

    def _route(
        self, method: str, segments: list[str], query: dict[str, str], body: Any, caller: Caller
    ) -> tuple[int, dict[str, Any]]:
        if not segments or segments[0] != "runs":
            raise HttpError(404, "not found")
        if segments == ["runs"]:
            if method == "POST":
                return self._start(_object(body), caller)
            if method == "GET":
                return 200, self._list(query)
            raise HttpError(405, "method not allowed")
        run_id = segments[1]
        if not model.RUN_ID_RE.match(run_id):
            raise HttpError(404, "no such run")
        rest = segments[2:]
        if rest == [] and method == "GET":
            return 200, self._run(run_id)
        if rest == ["artifacts"] and method == "GET":
            return 200, self._artifact(run_id, query.get("uri"))
        if rest == ["digest"] and method == "GET":
            return 200, self._digest(run_id)
        if rest == ["explain"] and method == "GET":
            return 200, self._explain(run_id)
        if rest == ["retry"] and method == "POST":
            return self._retry(run_id, caller)
        if len(rest) >= 2 and rest[0] == "notices" and _SEQ_RE.match(rest[1]):
            seq = int(rest[1])
            if rest[2:] == [] and method == "GET":
                return 200, self._notice(run_id, seq, caller)
            if rest[2:] == ["wake"] and method == "PUT":
                return 200, self._notice_wake(run_id, seq, _object(body), caller)
            if rest[2:] == ["woken"] and method == "PUT":
                return 200, self._notice_woken(run_id, seq, caller)
        if rest == ["digest", "delivery"] and method == "PUT":
            return 200, self._digest_delivery(run_id, _object(body), caller)
        if len(rest) >= 2 and rest[0] == "packets" and _SEQ_RE.match(rest[1]):
            seq = int(rest[1])
            action = rest[2:]
            if action == [] and method == "GET":
                return 200, self._packet(run_id, seq, caller)
            if action == ["decision"] and method == "POST":
                return self._decide(run_id, seq, _object(body), caller)
            if action == ["delivery"] and method == "PUT":
                return 200, self._delivery(run_id, seq, _object(body), caller)
        raise HttpError(404, "not found")

    # ---- handlers --------------------------------------------------------------------------

    def _start(self, body: dict[str, Any], caller: Caller) -> tuple[int, dict[str, Any]]:
        if caller.role not in ("agent", "owner"):
            raise HttpError(403, "this caller may not start runs")
        request_id = body.get("request_id")
        if not isinstance(request_id, str) or not model.REQUEST_ID_RE.match(request_id):
            raise model.InvalidRequest("request_id must be 1-128 of [A-Za-z0-9._:-]")
        subject = body.get("subject")
        repo = subject.get("repo") if isinstance(subject, dict) else None
        if not isinstance(repo, str) or repo.lower() not in self._settings.repos:
            raise model.InvalidRequest("subject.repo is not a repository in scope")
        try:
            run_id, created = self._runs.start(
                pipeline=body.get("pipeline"),
                subject=body.get("subject"),
                notes=body.get("notes"),
                trigger=caller.trigger,
                dedup_key=f"{caller.trigger}:{request_id}",
                now=model.now_iso(),
                port_target=body.get("port_target"),
                # The agent names the conversation it was asked in; the owner's own calls
                # (Strands Desktop, scripts) are Desktop unless they say otherwise.
                origin=body.get("origin")
                or ({"kind": "desktop"} if caller.role == "owner" else None),
            )
        except RunStartFailed as e:
            raise HttpError(502, str(e)) from e
        return (202 if created else 200), {"run_id": run_id, "created": created}

    def _retry(self, run_id: str, caller: Caller) -> tuple[int, dict[str, Any]]:
        if caller.role not in ("agent", "owner"):
            raise HttpError(403, "this caller may not retry runs")
        try:
            result = self._runs.retry(run_id, model.now_iso())
        except RunStartFailed as e:
            raise HttpError(502, str(e)) from e
        return (200 if result["action"] == "none" else 202), result

    def _notice(self, run_id: str, seq: int, caller: Caller) -> dict[str, Any]:
        """A milestone and where it goes: the Slack head reads it to wake the agent, and the agent
        runtime reads it to check a ``pipeline:`` turn really is this notice's."""
        if caller.role not in ("relay", "agent"):
            raise HttpError(403, "this caller may not read notices")
        notice = self._store.get_notice(run_id, seq)
        run = self._store.get_run(run_id)
        if notice is None or run is None:
            raise HttpError(404, "no such notice")
        facts = notice.get("facts")
        return {
            "run_id": run_id,
            "seq": seq,
            "notice": notice.get("notice"),
            "facts": json.loads(facts) if isinstance(facts, str) else facts,
            "pipeline": run.get("pipeline"),
            "subject": run.get("subject"),
            # Where the run was asked for: from the run item, never from a caller.
            "origin": run.get("origin"),
            "wake": notice.get("wake"),
            "woken": notice.get("woken"),
        }

    def _notice_wake(
        self, run_id: str, seq: int, body: dict[str, Any], caller: Caller
    ) -> dict[str, Any]:
        """The Slack head records where it wakes the agent, once: an origin Slack thread, an origin
        portal session, or a thread it opened in the owner's DM."""
        if caller.role != "relay":
            raise HttpError(403, "only the Slack head records a wake")
        notice = self._store.get_notice(run_id, seq)
        run = self._store.get_run(run_id)
        if notice is None or run is None:
            raise HttpError(404, "no such notice")
        wake = model.wake_target(body.get("wake"), run.get("origin"))
        claimed = self._store.claim_wake(run_id, seq, wake)
        current = wake if claimed else (self._store.get_notice(run_id, seq) or {}).get("wake")
        return {"claimed": claimed, "wake": current}

    def _notice_woken(self, run_id: str, seq: int, caller: Caller) -> dict[str, Any]:
        if caller.role != "relay":
            raise HttpError(403, "only the Slack head records a wake")
        if self._store.get_notice(run_id, seq) is None:
            raise HttpError(404, "no such notice")
        self._store.mark_woken(run_id, seq, model.now_iso())
        return {"woken": True}

    def _list(self, query: dict[str, str]) -> dict[str, Any]:
        raw_limit = query.get("limit") or str(LIST_DEFAULT)
        if not raw_limit.isdigit() or not 1 <= int(raw_limit) <= LIST_MAX:
            raise model.InvalidRequest(f"limit must be 1-{LIST_MAX}")
        items, cursor = self._store.list_runs(int(raw_limit), query.get("cursor") or None)
        with ThreadPoolExecutor(max_workers=8) as pool:
            runs = list(pool.map(self._summary, items))
        return {"runs": runs, "next_cursor": cursor}

    def _run(self, run_id: str) -> dict[str, Any]:
        run = self._store.get_run(run_id)
        if run is None:
            raise HttpError(404, "no such run")
        packets = self._store.packets(run_id)
        digest = self._store.get_digest(run_id)
        return {
            "run": self._summary(run, packets),
            "events": self._store.run_events(run_id),
            "packets": [_packet_summary(p) for p in packets],
            "digest": json.loads(digest["digest"]) if digest else None,
        }

    def _explain(self, run_id: str) -> dict[str, Any]:
        """Where the run is, what it waits on and what went wrong: deterministic, from the records."""
        run = self._store.get_run(run_id)
        if run is None:
            raise HttpError(404, "no such run")
        return self._explainer.explain(run)

    def _digest(self, run_id: str) -> dict[str, Any]:
        item = self._store.get_digest(run_id)
        if item is None:
            raise HttpError(404, "this run has no digest")
        return {
            "run_id": run_id,
            "digest": json.loads(item["digest"]),
            "version": item.get("version"),
            "delivery": item.get("delivery"),
        }

    def _digest_delivery(self, run_id: str, body: dict[str, Any], caller: Caller) -> dict[str, Any]:
        if caller.role != "relay":
            raise HttpError(403, "only the Slack relay records deliveries")
        channel, ts = body.get("channel"), body.get("ts")
        if not isinstance(channel, str) or not _CHANNEL_RE.match(channel):
            raise model.InvalidRequest("channel must be a Slack channel id")
        if not isinstance(ts, str) or not _TS_RE.match(ts):
            raise model.InvalidRequest("ts must be a Slack message timestamp")
        if self._store.record_digest_delivery(run_id, channel, ts):
            return {"recorded": True}
        item = self._store.get_digest(run_id)
        if item is None:
            raise HttpError(404, "this run has no digest")
        return {"recorded": False, "delivery": item.get("delivery")}

    def _packet(self, run_id: str, seq: int, caller: Caller) -> dict[str, Any]:
        item = self._store.get_packet(run_id, seq)
        if item is None:
            raise HttpError(404, "no such packet")
        packet_digest = model.digest(item["packet"])
        view: dict[str, Any] = {
            "run_id": run_id,
            "seq": seq,
            "created_at": item.get("created_at"),
            "packet": json.loads(item["packet"]),
            "digest": packet_digest,
            "state": item.get("state"),
            "decision": _json_or_none(item.get("decision")),
            "decided_at": item.get("decided_at"),
            "portal_url": self._portal_url(run_id, seq),
            "delivery": item.get("delivery"),
            # Bumped each time a redriven run replaced the packet before the owner decided it.
            "revision": int(item.get("revision") or 0),
        }
        if caller.role == "relay":
            view["token"] = self._require_tokens().mint(
                run_id=run_id, seq=seq, digest=packet_digest, now=int(self._clock())
            )
        return view

    def _decide(
        self, run_id: str, seq: int, body: dict[str, Any], caller: Caller
    ) -> tuple[int, dict[str, Any]]:
        if caller.role == "relay":
            slack_user = body.get("slack_user")
            owner = self._settings.owner_slack_user
            if not owner or slack_user != owner:
                raise HttpError(403, "only the owner can decide")
            tokens = self._require_tokens()
            decided_by = f"slack:{slack_user}"

            def prove(packet_digest: str) -> None:
                try:
                    tokens.verify(
                        body.get("token"),
                        run_id=run_id,
                        seq=seq,
                        digest=packet_digest,
                        now=int(self._clock()),
                    )
                except InvalidToken as e:
                    raise HttpError(403, f"invalid decision token: {e}") from e

        elif caller.role == "owner":
            decided_by = caller.actor

            def prove(packet_digest: str) -> None:
                claimed = body.get("digest")
                if not isinstance(claimed, str) or not model.DIGEST_RE.match(claimed):
                    raise model.InvalidRequest("digest must be the packet's sha256 hex digest")
                if claimed != packet_digest:
                    raise model.InvalidRequest("digest does not match this packet")

        else:
            raise HttpError(403, "this caller may not decide")
        return self._decisions.decide(
            run_id, seq, body, decided_by=decided_by, prove=prove, now=model.now_iso()
        )

    def _delivery(
        self, run_id: str, seq: int, body: dict[str, Any], caller: Caller
    ) -> dict[str, Any]:
        if caller.role != "relay":
            raise HttpError(403, "only the Slack relay records deliveries")
        channel, ts = body.get("channel"), body.get("ts")
        if not isinstance(channel, str) or not _CHANNEL_RE.match(channel):
            raise model.InvalidRequest("channel must be a Slack channel id")
        if not isinstance(ts, str) or not _TS_RE.match(ts):
            raise model.InvalidRequest("ts must be a Slack message timestamp")
        if self._store.record_delivery(run_id, seq, channel, ts):
            return {"recorded": True}
        item = self._store.get_packet(run_id, seq)
        if item is None:
            raise HttpError(404, "no such packet")
        return {"recorded": False, "delivery": item.get("delivery")}

    def _artifact(self, run_id: str, uri: str | None) -> dict[str, Any]:
        bucket = self._settings.artifacts_bucket
        if not bucket or self._s3 is None:
            raise HttpError(503, "artifacts are not configured")
        # The desktop worker writes under runs/<run_id>/, the checks runtime under gates/<run_id>/.
        prefixes = tuple(f"s3://{bucket}/{area}/{run_id}/" for area in ARTIFACT_AREAS)
        if not isinstance(uri, str) or not uri.startswith(prefixes) or len(uri) > 1024:
            raise model.InvalidRequest(
                f"uri must be an artifact of this run ({' or '.join(p + '…' for p in prefixes)})"
            )
        key = uri[len("s3://") + len(bucket) + 1 :]
        if any(part in ("", ".", "..") for part in key.split("/")):
            raise model.InvalidRequest("invalid artifact key")
        url = self._s3.generate_presigned_url(
            "get_object", Params={"Bucket": bucket, "Key": key}, ExpiresIn=ARTIFACT_URL_SECONDS
        )
        return {"url": url, "expires_in": ARTIFACT_URL_SECONDS}

    # ---- views -----------------------------------------------------------------------------

    def _summary(
        self, run: dict[str, Any], packets: list[dict[str, Any]] | None = None
    ) -> dict[str, Any]:
        if packets is None:
            packets = self._store.packets(run["run_id"])
        awaiting = [p["seq"] for p in packets if p.get("state") == "awaiting"]
        return {
            "run_id": run["run_id"],
            "pipeline": run.get("pipeline"),
            "subject": run.get("subject"),
            "trigger": run.get("trigger"),
            "notes": run.get("notes"),
            "created_at": run.get("created_at"),
            "status": self._runs.status(run),
            "awaiting": awaiting[-1] if awaiting else None,
            # A unit run of an epic names its epic.
            "parent": run.get("parent"),
        }

    def _portal_url(self, run_id: str, seq: int) -> str | None:
        base = self._settings.portal_url
        # The portal routes in the URL fragment.
        return f"{base.rstrip('/')}/#/pipelines/{quote(run_id)}?packet={seq}" if base else None

    def _require_tokens(self) -> Tokens:
        if self._tokens is None:
            raise HttpError(503, "decision tokens are not configured")
        return self._tokens


def _packet_summary(item: dict[str, Any]) -> dict[str, Any]:
    packet = json.loads(item["packet"])
    return {
        "seq": item["seq"],
        "created_at": item.get("created_at"),
        "verdict": packet.get("verdict"),
        "headline": packet.get("headline"),
        "state": item.get("state"),
        "decision": _json_or_none(item.get("decision")),
    }


def _json_or_none(value: Any) -> Any:
    return json.loads(value) if isinstance(value, str) else None


def _object(body: Any) -> dict[str, Any]:
    if not isinstance(body, dict):
        raise model.InvalidRequest("the body must be a JSON object")
    return body


# ---- front doors ---------------------------------------------------------------------------


def principal_key(arn: str) -> tuple[str, str, str, str] | None:
    """``(partition, account, kind, name)`` of an IAM role or user ARN, or of the role behind an
    assumed-role session; ``None`` for anything else. Role paths are dropped, as assumed-role ARNs
    drop them."""
    match = _ASSUMED_ROLE_RE.match(arn)
    if match:
        return match.group(1), match.group(2), "role", match.group(3)
    match = _IAM_ARN_RE.match(arn)
    if match:
        return match.group(1), match.group(2), match.group(3), match.group(4)
    return None


def principal_roles(env: dict[str, str]) -> dict[tuple[str, str, str, str], str]:
    """The configured principals, by key, to their role. A principal listed twice is refused."""
    roles: dict[tuple[str, str, str, str], str] = {}
    for role, var in (
        ("agent", "PIPELINES_AGENT_PRINCIPALS"),
        ("relay", "PIPELINES_RELAY_PRINCIPALS"),
        ("owner", "PIPELINES_OWNER_PRINCIPALS"),
    ):
        for arn in filter(None, (a.strip() for a in env.get(var, "").split(","))):
            key = principal_key(arn)
            if key is None:
                raise ValueError(f"{var}: {arn!r} is not an IAM role or user ARN")
            if key in roles:
                raise ValueError(f"{arn!r} is configured for both {roles[key]} and {role}")
            roles[key] = role
    return roles


#: What starts a run, by the role that started it. The relay never starts runs.
_TRIGGERS = {"agent": "slack:head", "owner": "desktop"}


def iam_caller(event: dict[str, Any], roles: dict[tuple[str, str, str, str], str]) -> Caller:
    iam = ((event.get("requestContext") or {}).get("authorizer") or {}).get("iam") or {}
    arn = iam.get("userArn")
    key = principal_key(arn) if isinstance(arn, str) else None
    role = roles.get(key) if key else None
    if key is None or role is None:
        logger.warning("pipelines: denied principal %s", arn)
        raise HttpError(403, "this principal may not use the Pipelines API")
    return Caller(role=role, actor=f"iam:{key[3]}", trigger=_TRIGGERS.get(role, ""))


def portal_caller(
    event: dict[str, Any], people: PeopleDirectory, *, issuer: str, owner_github: str
) -> Caller:
    claims = (((event.get("requestContext") or {}).get("authorizer") or {}).get("jwt") or {}).get(
        "claims"
    ) or {}
    subject = claims.get("sub")
    if (
        not issuer
        or claims.get("iss") != issuer
        or claims.get("token_use") != "access"
        or not isinstance(subject, str)
        or not _COGNITO_SUB_RE.match(subject)
    ):
        raise HttpError(401, "no authenticated caller")
    person = people.introduces(people.find_by_cognito(subject))
    if not owner_github or person is None or person.github_login != owner_github.lower():
        raise HttpError(403, "only the owner can see pipelines")
    return Caller(role="owner", actor=f"portal:{person.github_login}", trigger="portal")


def _segments(event: dict[str, Any]) -> list[str]:
    path = (
        event.get("rawPath")
        or ((event.get("requestContext") or {}).get("http") or {}).get("path")
        or "/"
    )
    return [s for s in path.split("/") if s]


def _method(event: dict[str, Any]) -> str:
    return str(
        ((event.get("requestContext") or {}).get("http") or {}).get("method") or "GET"
    ).upper()


def _body(event: dict[str, Any]) -> Any:
    raw = event.get("body")
    if not raw:
        return None
    if event.get("isBase64Encoded"):
        raw = base64.b64decode(raw).decode()
    try:
        return json.loads(raw)
    except ValueError as e:
        raise model.InvalidRequest("the body must be JSON") from e


def _response(status: int, body: dict[str, Any]) -> dict[str, Any]:
    return {
        "statusCode": status,
        "headers": {"content-type": "application/json", "cache-control": "no-store"},
        "body": json.dumps(body, ensure_ascii=False),
    }


def serve(
    event: dict[str, Any], api: Api, caller: Callable[[], Caller], segments: list[str]
) -> dict[str, Any]:
    """Authorize with ``caller()``, then route; every failure is a JSON error response."""
    try:
        who = caller()
        status, body = api.handle(
            _method(event),
            segments,
            dict(event.get("queryStringParameters") or {}),
            _body(event),
            who,
        )
    except HttpError as e:
        status, body = e.status, {"error": e.message}
    except model.InvalidRequest as e:
        status, body = 400, {"error": str(e)}
    return _response(status, body)


def _boto(service: str) -> Any:
    import boto3

    return boto3.client(service)


@functools.cache
def _api(*, with_tokens: bool) -> Api:
    dynamodb = _boto("dynamodb")
    lambda_client = _boto("lambda")
    store = Store(
        dynamodb, os.environ["PIPELINES_CONTROL_TABLE"], os.environ["PIPELINES_RUN_TABLE"]
    )
    settings = Settings.from_env()
    return Api(
        store,
        Runs(store, lambda_client, os.environ["PIPELINES_ORCHESTRATOR"]),
        Decisions(store, lambda_client),
        settings,
        tokens=Tokens(_boto("kms"), os.environ["PIPELINES_TOKEN_KEY"]) if with_tokens else None,
        s3=_boto("s3") if settings.artifacts_bucket else None,
        sqs=_boto("sqs") if settings.desktop_queue_url else None,
    )


_ROLES = principal_roles(dict(os.environ))


def iam_handler(event: dict[str, Any], context: Any = None) -> dict[str, Any]:
    """The Function URL front door (``AWS_IAM``)."""
    return serve(event, _api(with_tokens=True), lambda: iam_caller(event, _ROLES), _segments(event))


def portal_handler(event: dict[str, Any], context: Any = None) -> dict[str, Any]:
    """The portal front door: ``/api/pipelines/...`` behind the Cognito authorizer."""
    segments = _segments(event)
    if segments[:2] != list(PORTAL_PREFIX):
        return _response(404, {"error": "not found"})
    people = PeopleDirectory(_boto("dynamodb"), os.environ.get(PEOPLE_TABLE_ENV))
    return serve(
        event,
        _api(with_tokens=False),
        lambda: portal_caller(
            event,
            people,
            issuer=os.environ.get("COGNITO_ISSUER", ""),
            owner_github=os.environ.get("PIPELINES_OWNER_GITHUB", ""),
        ),
        segments[2:],
    )
