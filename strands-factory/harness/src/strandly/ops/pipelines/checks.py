"""The checks runtime's two edges: the dispatcher that sends it jobs, and the relay it reports through.

AgentCore vends the checks runtime's role credentials to every process in its container, and the
gates run repository code there. So that role holds nothing worth stealing: no callbacks, no S3,
no secrets. Everything that needs them happens here, outside the container.

- **Dispatch** (``dispatch_handler``), invoked by the orchestrator only, with a sandbox job's
  envelope. Intake (which holds GitHub tokens and runs no repository code) goes to the intake
  function as is. A gates job is recorded as a checks job under the run, and the runtime gets the
  envelope with the callback id replaced by a job handle (``job_id``, which doesn't reveal it) and a
  per-job key (``job_key``): an HMAC, under a KMS key only these edges use, of the run and handle.
  Dispatch also moves the deletion schedules (TTLs) of the run's runner and checks-exec sessions.
- **Relay** (``relay_handler``), invoked by the checks runtime: ``heartbeat``, ``upload`` (a
  presigned PUT under the job's own prefix), ``download`` (a presigned GET of an artifact the job's
  input names), ``succeed`` and ``fail``. Each request is signed with the job's key over
  ``<job_id>\\n<kind>\\n<body>``; the relay recomputes the key, verifies the signature, and only then
  touches the job's callback. A job ends once.
"""

from __future__ import annotations

import hashlib
import hmac
import json
import logging
import os
import re
import time
from dataclasses import dataclass
from datetime import datetime, timezone
from typing import Any

from strandly.ops.pipelines.model import RUN_ID_RE

logger = logging.getLogger(__name__)

JOB_ID_RE = re.compile(r"^[0-9a-f]{32}$")
MAC_RE = re.compile(r"^[0-9a-f]{64}$")
NAME_RE = re.compile(r"^[A-Za-z0-9_-][A-Za-z0-9._-]*(?:/[A-Za-z0-9_-][A-Za-z0-9._-]*)*$")
STEP_RE = re.compile(r"^[A-Za-z0-9._-]{1,100}$")
KINDS = frozenset({"heartbeat", "upload", "download", "succeed", "fail"})
#: How long a presigned upload or download URL lives.
URL_TTL_SECONDS = 900
MAX_ARTIFACT_BYTES = 1 << 30
MAX_BODY_BYTES = 1 << 20
DELETE_SESSION = "arn:aws:scheduler:::aws-sdk:bedrockagentcore:deleteCapacityProviderSession"


class Refused(Exception):
    """A relay request that is not acted on."""


def job_id_for(callback_id: str) -> str:
    """The handle the checks runtime knows a job by; it doesn't reveal the callback id."""
    return hashlib.sha256(b"checks-job\0" + callback_id.encode()).hexdigest()[:32]


def artifact_dir(job_id: str) -> str:
    """The job's artifact directory name, as the runner names it."""
    return hashlib.sha256(job_id.encode()).hexdigest()[:16]


def session_id(run_id: str, role: str) -> str:
    """The AgentCore session of a run's role (``pipelines_protocol::job::runtime_session_id``)."""
    return f"pipeline-{run_id}-{role}".ljust(33, "-")


def sign(key: bytes, job_id: str, kind: str, body: str) -> str:
    """The signature of a relay request (``pipelines_gates::service::relay_mac``)."""
    return hmac.new(key, f"{job_id}\n{kind}\n{body}".encode(), hashlib.sha256).hexdigest()


def schedule_name(capacity_provider_id: str, session: str) -> str:
    """A session's TTL schedule (``pipelines_gates::service::schedule_name``)."""
    digest = hashlib.sha256(f"{capacity_provider_id}\0{session}".encode()).hexdigest()
    return f"gates-{digest[:40]}"


def _downloads(job_input: Any) -> list[str]:
    plan = job_input.get("plan") if isinstance(job_input, dict) else None
    return [plan] if isinstance(plan, str) and plan.startswith("s3://") else []


def _code(error: Exception) -> str | None:
    return getattr(error, "response", {}).get("Error", {}).get("Code")


@dataclass(frozen=True)
class Ttl:
    """Where a session's deletion is scheduled."""

    capacity_provider_id: str
    group: str
    role_arn: str
    after_seconds: int


@dataclass(frozen=True)
class Settings:
    bucket: str
    prefix: str
    runtime_arn: str
    intake_function: str
    key_id: str
    ttl: Ttl | None = None

    @classmethod
    def from_env(cls) -> Settings:
        env = os.environ
        ttl = None
        if env.get("PIPELINES_CHECKS_TTL_GROUP"):
            ttl = Ttl(
                capacity_provider_id=env["PIPELINES_CHECKS_CAPACITY_PROVIDER_ID"],
                group=env["PIPELINES_CHECKS_TTL_GROUP"],
                role_arn=env["PIPELINES_CHECKS_TTL_ROLE_ARN"],
                after_seconds=int(env.get("PIPELINES_CHECKS_SESSION_TTL_SECONDS", "86400")),
            )
        return cls(
            bucket=env["PIPELINES_ARTIFACTS_BUCKET"],
            prefix=env.get("PIPELINES_CHECKS_REPORT_PREFIX", "gates/"),
            runtime_arn=env.get("PIPELINES_CHECKS_RUNTIME_ARN", ""),
            intake_function=env.get("PIPELINES_INTAKE_FUNCTION", ""),
            key_id=env["PIPELINES_CHECKS_JOB_KEY"],
            ttl=ttl,
        )


class Checks:
    def __init__(
        self,
        store: Any,
        kms: Any,
        lambda_client: Any,
        settings: Settings,
        *,
        agentcore: Any = None,
        s3: Any = None,
        scheduler: Any = None,
        clock: Any = time.time,
    ) -> None:
        self._store = store
        self._kms = kms
        self._lambda = lambda_client
        self._settings = settings
        self._agentcore = agentcore
        self._s3 = s3
        self._scheduler = scheduler
        self._clock = clock

    def _key(self, run_id: str, job_id: str) -> bytes:
        response = self._kms.generate_mac(
            KeyId=self._settings.key_id,
            Message=f"checks-job-key\0{run_id}\0{job_id}".encode(),
            MacAlgorithm="HMAC_SHA_256",
        )
        return bytes(response["Mac"])

    # ---- dispatch -------------------------------------------------------------------------

    def dispatch(self, envelope: dict[str, Any]) -> dict[str, Any]:
        """Send one sandbox job on: intake to the intake function, gates to the checks runtime."""
        run_id, role, step = envelope.get("run_id"), envelope.get("role"), envelope.get("step")
        callback_id = envelope.get("callback_id")
        if not (isinstance(run_id, str) and RUN_ID_RE.match(run_id)):
            raise ValueError("not a sandbox job: run_id")
        if not (isinstance(callback_id, str) and callback_id):
            raise ValueError("not a sandbox job: callback_id")
        if envelope.get("executor") != "sandbox" or not (
            isinstance(step, str) and STEP_RE.match(step)
        ):
            raise ValueError("not a sandbox job")
        if role == "intake":
            self._lambda.invoke(
                FunctionName=self._settings.intake_function,
                InvocationType="Event",
                Payload=json.dumps(envelope).encode(),
            )
            logger.info("checks: run %s intake sent to the intake function", run_id)
            return {"sent": "intake"}
        job_id = job_id_for(callback_id)
        self._store.put_checks_job(
            {
                "run_id": run_id,
                "job_id": job_id,
                "callback_id": callback_id,
                "step": step,
                "role": role,
                "downloads": _downloads(envelope.get("input")),
                "state": "sent",
                "created_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            }
        )
        sealed = {k: v for k, v in envelope.items() if k != "callback_id"}
        sealed["callback_id"] = job_id
        sealed["job_key"] = self._key(run_id, job_id).hex()
        session = session_id(run_id, str(role))
        # The runner's session, and the run's checks-exec session its commands run in.
        for each in (session, session_id(run_id, "exec")):
            try:
                self._bump_ttl(each)
            except Exception:
                logger.exception("checks: moving session %s's deletion", each)
        response = self._agentcore.invoke_agent_runtime(
            agentRuntimeArn=self._settings.runtime_arn,
            runtimeSessionId=session,
            contentType="application/json",
            payload=json.dumps(sealed).encode(),
        )
        answer = json.loads(response["response"].read() or b"{}")
        status = answer.get("status")
        if status == "invalid":
            # The runtime couldn't read the envelope, so it can't report on it.
            self._fail(callback_id, f"the checks runtime refused the job: {answer.get('error')}")
        logger.info("checks: run %s %s job %s: %s", run_id, step, job_id, status)
        return {"sent": "runtime", "job_id": job_id, "status": status}

    def _bump_ttl(self, session: str) -> None:
        ttl = self._settings.ttl
        if ttl is None or self._scheduler is None:
            return
        at = datetime.fromtimestamp(self._clock() + ttl.after_seconds, timezone.utc)
        request = {
            "Name": schedule_name(ttl.capacity_provider_id, session),
            "GroupName": ttl.group,
            "ScheduleExpression": f"at({at.strftime('%Y-%m-%dT%H:%M:%S')})",
            "ScheduleExpressionTimezone": "UTC",
            "FlexibleTimeWindow": {"Mode": "OFF"},
            "ActionAfterCompletion": "DELETE",
            "Target": {
                "Arn": DELETE_SESSION,
                "RoleArn": ttl.role_arn,
                "Input": json.dumps(
                    {"CapacityProviderId": ttl.capacity_provider_id, "SessionId": session}
                ),
            },
        }
        try:
            self._scheduler.update_schedule(**request)
        except Exception as e:
            if _code(e) != "ResourceNotFoundException":
                raise
            self._scheduler.create_schedule(
                **request, Description=f"Delete idle gates session {session}"
            )

    # ---- relay ----------------------------------------------------------------------------

    def relay(self, event: dict[str, Any]) -> dict[str, Any]:
        """Act on one signed request from the checks runtime; ``{"error": ...}`` when refused."""
        try:
            return self._relay(event)
        except Refused as e:
            logger.warning("checks relay: refused: %s", e)
            return {"error": str(e)}

    def _relay(self, event: dict[str, Any]) -> dict[str, Any]:
        if not isinstance(event, dict):
            raise Refused("not a relay request")
        job_id, run_id, kind = event.get("job_id"), event.get("run_id"), event.get("kind")
        body, mac = event.get("body"), event.get("mac")
        if not (isinstance(job_id, str) and JOB_ID_RE.match(job_id)):
            raise Refused("job_id")
        if not (isinstance(run_id, str) and RUN_ID_RE.match(run_id)):
            raise Refused("run_id")
        if kind not in KINDS:
            raise Refused("kind")
        if not (isinstance(body, str) and len(body) <= MAX_BODY_BYTES):
            raise Refused("body")
        if not (isinstance(mac, str) and MAC_RE.match(mac)):
            raise Refused("mac")
        job = self._store.get_checks_job(run_id, job_id)
        if job is None:
            raise Refused("no such job")
        if not hmac.compare_digest(sign(self._key(run_id, job_id), job_id, kind, body), mac):
            raise Refused("bad signature")
        if job["state"] != "sent":
            raise Refused("the job has ended")
        try:
            data = json.loads(body)
        except ValueError:
            raise Refused("body is not JSON") from None
        if not isinstance(data, dict):
            raise Refused("body is not an object")
        callback_id = job["callback_id"]
        if kind == "heartbeat":
            self._lambda.send_durable_execution_callback_heartbeat(CallbackId=callback_id)
            return {"ok": True}
        if kind == "upload":
            return self._upload(job, data)
        if kind == "download":
            uri = data.get("uri")
            if uri not in job.get("downloads", []):
                raise Refused("the job's input names no such artifact")
            bucket, _, key = str(uri).removeprefix("s3://").partition("/")
            url = self._s3.generate_presigned_url(
                "get_object", Params={"Bucket": bucket, "Key": key}, ExpiresIn=URL_TTL_SECONDS
            )
            return {"url": url}
        if kind == "succeed":
            result = data.get("result")
            if not isinstance(result, dict):
                raise Refused("result")
            prefix = f"s3://{self._settings.bucket}/{self._prefix(job)}"
            for artifact in result.get("artifacts") or []:
                if not (
                    isinstance(artifact, dict) and str(artifact.get("uri", "")).startswith(prefix)
                ):
                    raise Refused("an artifact outside the job's prefix")
            self._lambda.send_durable_execution_callback_success(
                CallbackId=callback_id, Result=json.dumps(result).encode()
            )
            self._store.finish_checks_job(run_id, job_id, "succeeded")
            return {"ok": True}
        error = data.get("error")
        self._fail(callback_id, str(error)[:1000] if error else "the checks job failed")
        self._store.finish_checks_job(run_id, job_id, "failed")
        return {"ok": True}

    def _prefix(self, job: dict[str, Any]) -> str:
        return (
            f"{self._settings.prefix}{job['run_id']}/{job['step']}/{artifact_dir(job['job_id'])}/"
        )

    def _upload(self, job: dict[str, Any], data: dict[str, Any]) -> dict[str, Any]:
        name, digest, size = data.get("name"), data.get("sha256"), data.get("bytes")
        if not (isinstance(name, str) and NAME_RE.match(name) and len(name) <= 200):
            raise Refused("artifact name")
        if not (isinstance(digest, str) and MAC_RE.match(digest)):
            raise Refused("sha256")
        if not (isinstance(size, int) and 0 <= size <= MAX_ARTIFACT_BYTES):
            raise Refused("bytes")
        key = self._prefix(job) + name
        url = self._s3.generate_presigned_url(
            "put_object",
            Params={"Bucket": self._settings.bucket, "Key": key},
            ExpiresIn=URL_TTL_SECONDS,
        )
        return {"url": url, "uri": f"s3://{self._settings.bucket}/{key}"}

    def _fail(self, callback_id: str, message: str) -> None:
        self._lambda.send_durable_execution_callback_failure(
            CallbackId=callback_id,
            Error={"ErrorType": "GatesJobRejected", "ErrorMessage": message},
        )


def _checks() -> Checks:
    import boto3

    from strandly.ops.pipelines.store import Store

    settings = Settings.from_env()
    return Checks(
        Store(boto3.client("dynamodb"), os.environ["PIPELINES_CONTROL_TABLE"]),
        boto3.client("kms"),
        boto3.client("lambda"),
        settings,
        agentcore=boto3.client("bedrock-agentcore"),
        s3=boto3.client("s3"),
        scheduler=boto3.client("scheduler"),
    )


def dispatch_handler(event: dict[str, Any], context: Any = None) -> dict[str, Any]:
    """The orchestrator's sandbox transport."""
    return _checks().dispatch(event)


def relay_handler(event: dict[str, Any], context: Any = None) -> dict[str, Any]:
    """The checks runtime's only way to report."""
    return _checks().relay(event)
