"""In-memory stand-ins for the pipelines edges' AWS and GitHub dependencies.

``MemoryStore`` keeps the same contract as ``strandly.ops.pipelines.store.Store`` (whose DynamoDB
requests are pinned separately with Stubber); the clients raise ``ClientError`` with the codes the
real services use.
"""

from __future__ import annotations

import copy
import hashlib
import hmac
import json
import urllib.request
from typing import Any
from urllib.parse import parse_qsl, urlsplit

from botocore.exceptions import ClientError

from strandly.ops.pipelines.runs import is_qualified


def client_error(code: str, operation: str = "Operation") -> ClientError:
    return ClientError({"Error": {"Code": code, "Message": code}}, operation)


class MemoryStore:
    def __init__(self) -> None:
        self.runs: dict[str, dict[str, Any]] = {}
        self.packet_items: dict[tuple[str, int], dict[str, Any]] = {}
        self.watch_items: dict[tuple[str, int], dict[str, Any]] = {}
        self.events: dict[str, list[dict[str, Any]]] = {}
        self.digest_items: dict[str, dict[str, Any]] = {}
        self.checks_jobs: dict[tuple[str, str], dict[str, Any]] = {}
        self.notice_items: dict[tuple[str, int], dict[str, Any]] = {}
        self.started_at: str | None = None

    # runs
    def create_run(self, item: dict[str, Any]) -> bool:
        if item["run_id"] in self.runs:
            return False
        self.runs[item["run_id"]] = copy.deepcopy(item)
        return True

    def get_run(self, run_id: str) -> dict[str, Any] | None:
        return copy.deepcopy(self.runs.get(run_id))

    def update_run(self, run_id: str, **values: Any) -> None:
        self.runs[run_id].update(values)

    def advance_attempt(self, run_id: str, attempt: int, previous: dict[str, Any]) -> bool:
        run = self.runs[run_id]
        if run.get("attempt", 0) != attempt:
            return False
        run["attempt"] = attempt + 1
        run.setdefault("attempts", []).append(copy.deepcopy(previous))
        return True

    def claim_retry(self, run_id: str, retries: int, retry_id: str) -> bool:
        run = self.runs[run_id]
        if run.get("retries", 0) != retries:
            return False
        run["retries"] = retries + 1
        run.setdefault("retried_as", []).append(retry_id)
        return True

    # notices
    def add_notice(self, run_id: str, seq: int, notice: str, facts: dict[str, Any]) -> None:
        self.notice_items[(run_id, seq)] = {
            "run_id": run_id,
            "seq": seq,
            "notice": notice,
            "facts": json.dumps(facts),
        }

    def get_notice(self, run_id: str, seq: int) -> dict[str, Any] | None:
        return copy.deepcopy(self.notice_items.get((run_id, seq)))

    def put_notice(self, run_id: str, seq: int, notice: str, facts: dict[str, Any]) -> None:
        if (run_id, seq) not in self.notice_items:
            self.add_notice(run_id, seq, notice, facts)

    def claim_stall_alert(self, run_id: str, now: str, before: str) -> bool:
        run = self.runs[run_id]
        if run.get("stall_alerted_at") and run["stall_alerted_at"] >= before:
            return False
        run["stall_alerted_at"] = now
        return True

    def claim_wake(self, run_id: str, seq: int, wake: dict[str, Any]) -> bool:
        item = self.notice_items[(run_id, seq)]
        if "wake" in item:
            return False
        item["wake"] = copy.deepcopy(wake)
        return True

    def mark_woken(self, run_id: str, seq: int, at: str) -> None:
        self.notice_items[(run_id, seq)]["woken"] = at

    def put_checks_job(self, item: dict[str, Any]) -> None:
        self.checks_jobs.setdefault((item["run_id"], item["job_id"]), copy.deepcopy(item))

    def get_checks_job(self, run_id: str, job_id: str) -> dict[str, Any] | None:
        return copy.deepcopy(self.checks_jobs.get((run_id, job_id)))

    def finish_checks_job(self, run_id: str, job_id: str, state: str) -> bool:
        job = self.checks_jobs.get((run_id, job_id))
        if job is None or job["state"] != "sent":
            return False
        job["state"] = state
        return True

    def list_runs(self, limit: int, cursor: str | None) -> tuple[list[dict[str, Any]], str | None]:
        ordered = sorted(self.runs.values(), key=lambda r: r["created_at"], reverse=True)
        start = int(cursor or 0)
        page = ordered[start : start + limit]
        more = start + limit < len(ordered)
        return copy.deepcopy(page), (str(start + limit) if more else None)

    def run_events(self, run_id: str, limit: int = 500) -> list[dict[str, Any]]:
        return copy.deepcopy(self.events.get(run_id, [])[-limit:])

    # packets
    def add_packet(
        self, run_id: str, seq: int, packet: dict[str, Any], *, callback_id: str = "cb-1"
    ) -> str:
        text = json.dumps(packet)
        self.packet_items[(run_id, seq)] = {
            "run_id": run_id,
            "seq": seq,
            "callback_id": callback_id,
            "packet": text,
            "created_at": "2026-12-26T10:00:00Z",
            "state": "awaiting",
        }
        return hashlib.sha256(text.encode()).hexdigest()

    def packets(self, run_id: str) -> list[dict[str, Any]]:
        return [copy.deepcopy(v) for (r, _), v in sorted(self.packet_items.items()) if r == run_id]

    def get_packet(self, run_id: str, seq: int) -> dict[str, Any] | None:
        return copy.deepcopy(self.packet_items.get((run_id, seq)))

    def record_decision(self, run_id: str, seq: int, decision: str, decided_at: str) -> bool:
        item = self.packet_items[(run_id, seq)]
        if item["state"] != "awaiting":
            return False
        item.update(state="decided", decision=decision, decided_at=decided_at, decision_sent=False)
        return True

    def mark_decision_sent(self, run_id: str, seq: int, error: str | None = None) -> None:
        item = self.packet_items[(run_id, seq)]
        item["decision_sent"] = error is None
        if error is not None:
            item["decision_error"] = error

    def record_delivery(self, run_id: str, seq: int, channel: str, ts: str) -> bool:
        item = self.packet_items.get((run_id, seq))
        if item is None or "delivery" in item:
            return False
        item["delivery"] = {"channel": channel, "ts": ts}
        return True

    def record_published(self, run_id: str, seq: int, published: list[dict[str, Any]]) -> None:
        self.packet_items[(run_id, seq)]["published"] = copy.deepcopy(published)

    # epic digests
    def add_digest(self, run_id: str, digest: dict[str, Any], version: int = 1) -> None:
        self.digest_items[run_id] = {
            "run_id": run_id,
            "version": version,
            "digest": json.dumps(digest),
        }

    def get_digest(self, run_id: str) -> dict[str, Any] | None:
        return copy.deepcopy(self.digest_items.get(run_id))

    def record_digest_delivery(self, run_id: str, channel: str, ts: str) -> bool:
        item = self.digest_items.get(run_id)
        if item is None or "delivery" in item:
            return False
        item["delivery"] = {"channel": channel, "ts": ts}
        return True

    # watches
    def watch(self, repo: str, number: int, *, run_id: str, pipeline: str, since: str) -> bool:
        if (repo, number) in self.watch_items:
            return False
        self.watch_items[(repo, number)] = {
            "repo": repo,
            "number": number,
            "run_id": run_id,
            "pipeline": pipeline,
            "since": since,
        }
        return True

    def get_watch(self, repo: str, number: int) -> dict[str, Any] | None:
        return copy.deepcopy(self.watch_items.get((repo, number)))

    def watches(self) -> list[dict[str, Any]]:
        return [copy.deepcopy(w) for w in self.watch_items.values()]

    def update_watch(self, repo: str, number: int, **values: Any) -> None:
        self.watch_items[(repo, number)].update(values)

    def end_watch(self, repo: str, number: int) -> None:
        self.watch_items.pop((repo, number), None)

    def poller_started_at(self, now: str) -> str:
        if self.started_at is None:
            self.started_at = now
        return self.started_at


#: The orchestrator's alias ARN, as the stack gives it to every invoker.
ORCHESTRATOR = "arn:aws:lambda:us-east-1:111111111111:function:example-pipelines-orchestrator:live"


class FakeLambda:
    """Records invokes and callbacks; ``statuses`` answers ListDurableExecutionsByFunction."""

    def __init__(self) -> None:
        self.invokes: list[dict[str, Any]] = []
        self.callbacks: list[dict[str, Any]] = []
        self.heartbeats: list[str] = []
        self.failures: list[dict[str, Any]] = []
        self.statuses: dict[str, str] = {}
        self.invoke_error: ClientError | None = None
        self.callback_errors: list[ClientError] = []

    def invoke(self, **kwargs: Any) -> dict[str, Any]:
        if self.invoke_error is not None:
            raise self.invoke_error
        # Like Lambda: a durable function is never invoked through an unqualified ARN.
        if "DurableExecutionName" in kwargs and not is_qualified(kwargs["FunctionName"]):
            raise client_error("InvalidParameterValueException", "Invoke")
        self.invokes.append(kwargs)
        return {"StatusCode": 202}

    def list_durable_executions_by_function(self, **kwargs: Any) -> dict[str, Any]:
        status = self.statuses.get(kwargs["DurableExecutionName"])
        return {"DurableExecutions": [{"Status": status}] if status else []}

    def send_durable_execution_callback_success(self, **kwargs: Any) -> dict[str, Any]:
        if self.callback_errors:
            raise self.callback_errors.pop(0)
        self.callbacks.append(
            {"CallbackId": kwargs["CallbackId"], "Result": json.loads(kwargs["Result"])}
        )
        return {}

    def send_durable_execution_callback_heartbeat(self, **kwargs: Any) -> dict[str, Any]:
        self.heartbeats.append(kwargs["CallbackId"])
        return {}

    def send_durable_execution_callback_failure(self, **kwargs: Any) -> dict[str, Any]:
        self.failures.append({"CallbackId": kwargs["CallbackId"], "Error": kwargs["Error"]})
        return {}


class FakeKms:
    """HMAC-SHA-256 under a key that never leaves this object, with KMS's error for a bad MAC."""

    def __init__(self, key: bytes = b"k" * 32) -> None:
        self._key = key

    def generate_mac(self, *, KeyId: str, Message: bytes, MacAlgorithm: str) -> dict[str, Any]:  # noqa: N803
        assert MacAlgorithm == "HMAC_SHA_256"
        return {"Mac": hmac.new(self._key, Message, hashlib.sha256).digest(), "KeyId": KeyId}

    def verify_mac(
        self, *, KeyId: str, Message: bytes, Mac: bytes, MacAlgorithm: str
    ) -> dict[str, Any]:  # noqa: N803
        expected = hmac.new(self._key, Message, hashlib.sha256).digest()
        if not hmac.compare_digest(expected, Mac):
            raise client_error("KMSInvalidMacException", "VerifyMac")
        return {"MacValid": True, "KeyId": KeyId}


class FakeGitHub:
    """A ``send`` for ``strandly.ops.pipelines.github.GitHub``: answers by ``(method, path)``."""

    def __init__(self) -> None:
        self.routes: dict[tuple[str, str], Any] = {}
        self.requests: list[tuple[str, str, dict[str, str], Any]] = []

    def on(self, method: str, path: str, body: Any, status: int = 200) -> None:
        self.routes[(method, path)] = (status, body)

    def sent(self, method: str | None = None) -> list[tuple[str, str, dict[str, str], Any]]:
        return [r for r in self.requests if method is None or r[0] == method]

    def __call__(self, request: urllib.request.Request) -> tuple[int, bytes]:
        url = urlsplit(request.full_url)
        query = dict(parse_qsl(url.query))
        body = json.loads(request.data) if request.data else None
        self.requests.append((request.get_method(), url.path, query, body))
        answer = self.routes.get((request.get_method(), url.path))
        if answer is None:
            return 404, b'{"message": "Not Found"}'
        status, value = answer
        if callable(value):
            value = value(query, body)
        if isinstance(value, list) and "page" in query:
            value = value if query["page"] == "1" else []
        return status, json.dumps(value).encode()


def sample_packet(**overrides: Any) -> dict[str, Any]:
    """A complete ``packet::Packet`` with two needs-you items and every publish action kind."""
    packet: dict[str, Any] = {
        "run_id": "r-" + "a" * 32,
        "pipeline": "review-own",
        "subject": {
            "repo": "acme/widgets",
            "number": 12,
            "title": "Retry timeouts",
            "url": "https://github.com/acme/widgets/pull/12",
        },
        "verdict": "needs_decision",
        "headline": "Ready except one dispute: retries timeouts (#12)",
        "needs_you": [
            {
                "id": "dispute-1",
                "kind": "dispute",
                "summary": "Retry budget",
                "detail": "both sides",
                "choices": ["side with reviewer", "side with fixer"],
            },
            {
                "id": "question-1",
                "kind": "open_question",
                "summary": "Default?",
                "detail": "?",
                "choices": ["3", "5"],
            },
        ],
        "details": {
            "changes": ["retries"],
            "checks": ["tests: pass"],
            "findings": [],
            "issue_drafts": [],
            "review": None,
            "diff_url": None,
            "portal_url": None,
        },
        "on_approve": [],
    }
    packet.update(overrides)
    return packet
