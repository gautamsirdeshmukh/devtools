"""The checks runtime's dispatcher and relay: the runtime never holds a callback id, and nothing it
sends is acted on without the job's key."""

from __future__ import annotations

import hashlib
import hmac
import io
import json
from typing import Any

import pytest

from fake_pipelines import FakeKms, FakeLambda, MemoryStore, client_error
from strandly.ops.pipelines.checks import (
    Checks,
    Settings,
    Ttl,
    artifact_dir,
    job_id_for,
    schedule_name,
    session_id,
    sign,
)

RUN = "r-" + "a" * 32
CALLBACK = "cb-secret-callback-id"
BUCKET = "artifacts"


class FakeAgentCore:
    def __init__(self, answer: dict[str, Any] | None = None) -> None:
        self.invokes: list[dict[str, Any]] = []
        self.answer = answer or {"status": "accepted"}

    def invoke_agent_runtime(self, **kwargs: Any) -> dict[str, Any]:
        self.invokes.append({**kwargs, "payload": json.loads(kwargs["payload"])})
        return {"response": io.BytesIO(json.dumps(self.answer).encode())}


class Presigner:
    def generate_presigned_url(self, op: str, *, Params: dict[str, str], ExpiresIn: int) -> str:  # noqa: N803
        return f"https://s3.example.com/{Params['Bucket']}/{Params['Key']}?op={op}&ttl={ExpiresIn}"


class FakeScheduler:
    def __init__(self) -> None:
        self.schedules: dict[str, dict[str, Any]] = {}

    def update_schedule(self, **kwargs: Any) -> None:
        if kwargs["Name"] not in self.schedules:
            raise client_error("ResourceNotFoundException", "UpdateSchedule")
        self.schedules[kwargs["Name"]] = kwargs

    def create_schedule(self, **kwargs: Any) -> None:
        self.schedules[kwargs["Name"]] = kwargs


class Env:
    def __init__(self, answer: dict[str, Any] | None = None) -> None:
        self.store = MemoryStore()
        self.kms = FakeKms()
        self.lambda_ = FakeLambda()
        self.agentcore = FakeAgentCore(answer)
        self.scheduler = FakeScheduler()
        self.checks = Checks(
            self.store,
            self.kms,
            self.lambda_,
            Settings(
                bucket=BUCKET,
                prefix="gates/",
                runtime_arn="arn:aws:bedrock-agentcore:us-east-1:111122223333:runtime/checks",
                intake_function="intake-fn",
                key_id="job-key",
                ttl=Ttl("cp-1", "ttl-group", "arn:aws:iam::111122223333:role/ttl", 86_400),
            ),
            agentcore=self.agentcore,
            s3=Presigner(),
            scheduler=self.scheduler,
            clock=lambda: 1_800_000_000,
        )

    def dispatch(self, role: str = "gates", **input_: Any) -> dict[str, Any]:
        return self.checks.dispatch(
            {
                "run_id": RUN,
                "step": "gates-1",
                "role": role,
                "executor": "sandbox",
                "input": {"role": role, **input_},
                "limits": {"timeout_secs": 3600, "heartbeat_secs": 300},
                "callback_id": CALLBACK,
            }
        )

    def sealed(self) -> dict[str, Any]:
        return self.agentcore.invokes[-1]["payload"]

    def request(self, kind: str, body: dict[str, Any], key: bytes | None = None) -> dict[str, Any]:
        sealed = self.sealed()
        job_id = sealed["callback_id"]
        text = json.dumps(body)
        key = key if key is not None else bytes.fromhex(sealed["job_key"])
        return self.checks.relay(
            {
                "job_id": job_id,
                "run_id": RUN,
                "kind": kind,
                "body": text,
                "mac": sign(key, job_id, kind, text),
            }
        )


@pytest.fixture
def env() -> Env:
    return Env()


def test_the_runtime_gets_a_handle_and_a_key_never_the_callback_id(env: Env) -> None:
    out = env.dispatch(plan="s3://artifacts/runs/r/plan.json")
    (invoke,) = env.agentcore.invokes
    sealed = invoke["payload"]
    assert CALLBACK not in json.dumps(invoke, default=str)
    assert sealed["callback_id"] == job_id_for(CALLBACK) == out["job_id"]
    assert len(bytes.fromhex(sealed["job_key"])) == 32
    assert invoke["runtimeSessionId"] == session_id(RUN, "gates")
    assert len(invoke["runtimeSessionId"]) >= 33
    job = env.store.get_checks_job(RUN, sealed["callback_id"])
    assert job["callback_id"] == CALLBACK and job["state"] == "sent"
    assert job["downloads"] == ["s3://artifacts/runs/r/plan.json"]
    # The runner's and the checks-exec session's deletions move with every job; the runtimes
    # schedule nothing themselves.
    names = {
        schedule_name("cp-1", invoke["runtimeSessionId"]),
        schedule_name("cp-1", session_id(RUN, "exec")),
    }
    assert set(env.scheduler.schedules) == names
    for schedule in env.scheduler.schedules.values():
        assert schedule["ScheduleExpression"] == "at(2027-01-16T08:00:00)"


def test_a_resent_job_keeps_its_handle_key_and_record(env: Env) -> None:
    env.dispatch()
    first = env.sealed()
    env.store.finish_checks_job(RUN, first["callback_id"], "succeeded")
    env.dispatch()
    assert env.sealed() == first
    assert env.store.get_checks_job(RUN, first["callback_id"])["state"] == "succeeded"


def test_intake_goes_to_the_intake_function_and_never_to_the_runtime(env: Env) -> None:
    assert env.dispatch("intake") == {"sent": "intake"}
    assert env.agentcore.invokes == []
    (invoke,) = env.lambda_.invokes
    assert invoke["FunctionName"] == "intake-fn" and invoke["InvocationType"] == "Event"
    assert json.loads(invoke["Payload"])["callback_id"] == CALLBACK


def test_signed_requests_heartbeat_upload_and_complete_the_callback_once(env: Env) -> None:
    env.dispatch(plan="s3://artifacts/runs/r/plan.json")
    job_id = env.sealed()["callback_id"]
    assert env.request("heartbeat", {}) == {"ok": True}
    assert env.lambda_.heartbeats == [CALLBACK]
    grant = env.request("upload", {"name": "logs/ci.log", "sha256": "0" * 64, "bytes": 3})
    prefix = f"gates/{RUN}/gates-1/{artifact_dir(job_id)}/"
    assert grant["uri"] == f"s3://{BUCKET}/{prefix}logs/ci.log"
    assert "op=put_object" in grant["url"] and "ttl=900" in grant["url"]
    assert (
        "op=get_object"
        in env.request("download", {"uri": "s3://artifacts/runs/r/plan.json"})["url"]
    )
    result = {"outcome": {"completed": None}, "artifacts": [{"uri": grant["uri"]}]}
    assert env.request("succeed", {"result": result}) == {"ok": True}
    (callback,) = env.lambda_.callbacks
    assert callback == {"CallbackId": CALLBACK, "Result": result}
    # A replay, or anything after the end, is refused.
    assert env.request("succeed", {"result": result}) == {"error": "the job has ended"}
    assert env.request("heartbeat", {}) == {"error": "the job has ended"}
    assert len(env.lambda_.callbacks) == 1


def test_a_failure_fails_the_callback(env: Env) -> None:
    env.dispatch()
    assert env.request("fail", {"error": "the input doesn't parse"}) == {"ok": True}
    (failure,) = env.lambda_.failures
    assert failure["CallbackId"] == CALLBACK
    assert failure["Error"]["ErrorMessage"] == "the input doesn't parse"


@pytest.mark.parametrize("kind", ["heartbeat", "succeed", "fail", "upload", "download"])
def test_without_the_job_key_nothing_is_acted_on(env: Env, kind: str) -> None:
    env.dispatch(plan="s3://artifacts/runs/r/plan.json")
    body = {
        "heartbeat": {},
        "succeed": {"result": {"artifacts": []}},
        "fail": {"error": "x"},
        "upload": {"name": "gates.json", "sha256": "0" * 64, "bytes": 1},
        "download": {"uri": "s3://artifacts/runs/r/plan.json"},
    }[kind]
    # Code under test holds the role's credentials, the handle and the run, but not the key.
    assert env.request(kind, body, key=b"\0" * 32) == {"error": "bad signature"}
    assert env.lambda_.callbacks == env.lambda_.failures == env.lambda_.heartbeats == []


def test_a_signature_covers_the_handle_kind_and_exact_body(env: Env) -> None:
    env.dispatch()
    sealed = env.sealed()
    key = bytes.fromhex(sealed["job_key"])
    job_id = sealed["callback_id"]
    signed = sign(key, job_id, "heartbeat", "{}")
    for event in (
        {"kind": "fail", "body": "{}"},
        {"kind": "heartbeat", "body": '{"x":1}'},
    ):
        out = env.checks.relay({"job_id": job_id, "run_id": RUN, "mac": signed, **event})
        assert out == {"error": "bad signature"}
    other = "r-" + "b" * 32
    assert env.checks.relay(
        {"job_id": job_id, "run_id": other, "kind": "heartbeat", "body": "{}", "mac": signed}
    ) == {"error": "no such job"}
    # The Rust runner's vector (pipelines_gates::service tests).
    assert sign(bytes([7] * 32), "job-1", "succeed", '{"result":1}') == (
        "36078f14735f00022de42a7b9a787cc696993c71d17ca55887ea41e1771a8030"
    )
    assert (
        sign(key, job_id, "x", "y")
        == hmac.new(key, f"{job_id}\nx\ny".encode(), hashlib.sha256).hexdigest()
    )


def test_uploads_and_downloads_stay_inside_the_job(env: Env) -> None:
    env.dispatch(plan="s3://artifacts/runs/r/plan.json")
    for name in ("../other/gates.json", "/abs", "a/../b", ".hidden/../x", ""):
        assert env.request("upload", {"name": name, "sha256": "0" * 64, "bytes": 1}) == {
            "error": "artifact name"
        }, name
    assert env.request("download", {"uri": "s3://artifacts/runs/other/secret.json"}) == {
        "error": "the job's input names no such artifact"
    }
    stray = {"result": {"artifacts": [{"uri": "s3://artifacts/gates/other/report.json"}]}}
    assert env.request("succeed", stray) == {"error": "an artifact outside the job's prefix"}
    assert env.lambda_.callbacks == []


def test_a_runtime_that_cannot_read_the_envelope_fails_the_job() -> None:
    env = Env({"status": "invalid", "error": "not a job envelope"})
    env.dispatch()
    (failure,) = env.lambda_.failures
    assert failure["CallbackId"] == CALLBACK


@pytest.mark.parametrize(
    "change",
    [{"executor": "desktop"}, {"run_id": "not-a-run"}, {"callback_id": ""}, {"step": "a b"}],
)
def test_dispatch_takes_sandbox_jobs_only(env: Env, change: dict[str, Any]) -> None:
    envelope = {
        "run_id": RUN,
        "step": "gates-1",
        "role": "gates",
        "executor": "sandbox",
        "input": {},
        "limits": {},
        "callback_id": CALLBACK,
        **change,
    }
    with pytest.raises(ValueError):
        env.checks.dispatch(envelope)
    assert env.agentcore.invokes == []
