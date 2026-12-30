"""A SigV4 client for the Pipelines API's IAM-authorized Lambda Function URL.

The agent's ``factory_pipeline`` tool and the Slack head (the Slack ingress Lambda when it delivers
packets) both call the API through this client. The caller's IAM principal decides its role on
the API (agent, relay or owner); this client only signs.
"""

from __future__ import annotations

import base64
import json
import re
import urllib.error
import urllib.parse
import urllib.request
from typing import Any

from strandly.ops.pipelines.model import RUN_ID_RE

FUNCTION_URL_HOST_RE = re.compile(r"^[a-z0-9]+\.lambda-url\.([a-z0-9-]+)\.on\.aws$")
TIMEOUT_SECONDS = 10.0
#: The pipelines a run can start.
PIPELINES = ("implement", "port", "review-own", "review-others")
PORT_TARGETS = ("python", "typescript", "rust")


class PipelinesApiError(RuntimeError):
    """The API answered with a status the call doesn't accept."""

    def __init__(self, status: int, message: str) -> None:
        super().__init__(message)
        self.status = status


def token_claims(token: str) -> dict[str, Any]:
    """A decision token's claims, unverified: only the API verifies the token itself."""
    parts = token.split(".")
    if len(parts) != 3 or parts[0] != "v1" or not parts[1] or not parts[2]:
        raise ValueError("invalid factory decision token")
    padded = parts[1] + "=" * (-len(parts[1]) % 4)
    claims = json.loads(base64.urlsafe_b64decode(padded))
    if not isinstance(claims, dict):
        raise ValueError("invalid factory decision token")
    return claims


def token_route(token: str) -> tuple[str, int]:
    """The run and packet a decision token names. Only the API verifies the token itself."""
    claims = token_claims(token)
    run_id, seq = claims.get("run_id"), claims.get("seq")
    if not isinstance(run_id, str) or not RUN_ID_RE.match(run_id):
        raise ValueError("invalid factory decision token")
    if not isinstance(seq, int) or isinstance(seq, bool) or seq < 0:
        raise ValueError("invalid factory decision token")
    return run_id, seq


def _run(run_id: str) -> str:
    if not isinstance(run_id, str) or not RUN_ID_RE.match(run_id):
        raise ValueError(f"not a run id: {run_id!r}")
    return run_id


def _seq(seq: int) -> int:
    if not isinstance(seq, int) or isinstance(seq, bool) or seq < 0:
        raise ValueError(f"not a packet sequence number: {seq!r}")
    return seq


class PipelinesClient:
    """Signs every request with the ambient AWS credentials (service ``lambda``)."""

    def __init__(self, url: str, *, session: Any | None = None, opener: Any | None = None) -> None:
        parsed = urllib.parse.urlsplit(url)
        match = FUNCTION_URL_HOST_RE.match(parsed.hostname or "")
        if (
            parsed.scheme != "https"
            or not match
            or parsed.port
            or parsed.username
            or parsed.password
            or parsed.path not in ("", "/")
            or parsed.query
            or parsed.fragment
        ):
            raise ValueError(
                "the Pipelines API URL must be an https Lambda Function URL "
                "(https://<id>.lambda-url.<region>.on.aws)"
            )
        self._host = parsed.hostname or ""
        self._region = match.group(1)
        self._session = session
        self._opener = opener or urllib.request.urlopen

    # ---- runs ---------------------------------------------------------------------------------

    def start_run(self, body: dict[str, Any]) -> dict[str, Any]:
        return self._request("POST", "/runs", body=body, accept=(200, 202))[1]

    def list_runs(self, limit: int = 20) -> list[dict[str, Any]]:
        runs = self._request("GET", "/runs", query={"limit": str(limit)})[1].get("runs")
        return runs if isinstance(runs, list) else []

    def get_run(self, run_id: str) -> dict[str, Any]:
        return self._request("GET", f"/runs/{_run(run_id)}")[1]

    def explain_run(self, run_id: str) -> dict[str, Any]:
        return self._request("GET", f"/runs/{_run(run_id)}/explain")[1]

    def retry_run(self, run_id: str) -> dict[str, Any]:
        return self._request("POST", f"/runs/{_run(run_id)}/retry", accept=(200, 202))[1]

    # ---- notices ------------------------------------------------------------------------------

    def get_notice(self, run_id: str, seq: int) -> dict[str, Any]:
        return self._request("GET", f"/runs/{_run(run_id)}/notices/{_seq(seq)}")[1]

    def claim_wake(self, run_id: str, seq: int, wake: dict[str, Any]) -> dict[str, Any]:
        """``{"claimed": bool, "wake": the notice's wake target}``."""
        return self._request(
            "PUT", f"/runs/{_run(run_id)}/notices/{_seq(seq)}/wake", body={"wake": wake}
        )[1]

    def record_woken(self, run_id: str, seq: int) -> None:
        self._request("PUT", f"/runs/{_run(run_id)}/notices/{_seq(seq)}/woken")

    # ---- packets and digests --------------------------------------------------------------------

    def get_packet(
        self, run_id: str, seq: int, *, timeout: float = TIMEOUT_SECONDS
    ) -> dict[str, Any]:
        return self._request("GET", self._packet_path(run_id, seq), timeout=timeout)[1]

    def decide(self, run_id: str, seq: int, body: dict[str, Any]) -> dict[str, Any]:
        """``{"status": "accepted"|"already_decided", "decision": …}`` or ``{"status": "not_waiting"}``."""
        status, result = self._request(
            "POST", f"{self._packet_path(run_id, seq)}/decision", body=body, accept=(200, 409, 410)
        )
        if status == 410:
            return {"status": "not_waiting"}
        return {
            "status": "accepted" if status == 200 else "already_decided",
            "decision": result.get("decision"),
        }

    def record_delivery(self, run_id: str, seq: int, channel: str, ts: str) -> dict[str, Any]:
        """``{"recorded": True}``, or ``{"recorded": False, "delivery": the one recorded first}``."""
        return self._request(
            "PUT", f"{self._packet_path(run_id, seq)}/delivery", body={"channel": channel, "ts": ts}
        )[1]

    def get_digest(self, run_id: str) -> dict[str, Any]:
        return self._request("GET", f"/runs/{_run(run_id)}/digest")[1]

    def record_digest_delivery(self, run_id: str, channel: str, ts: str) -> dict[str, Any]:
        """``{"recorded": True}``, or ``{"recorded": False, "delivery": the one recorded first}``."""
        return self._request(
            "PUT", f"/runs/{_run(run_id)}/digest/delivery", body={"channel": channel, "ts": ts}
        )[1]

    # ---- transport ------------------------------------------------------------------------------

    @staticmethod
    def _packet_path(run_id: str, seq: int) -> str:
        return f"/runs/{_run(run_id)}/packets/{_seq(seq)}"

    def _credentials(self) -> Any:
        if self._session is None:
            import boto3

            self._session = boto3.Session()
        credentials = self._session.get_credentials()
        if credentials is None:
            raise RuntimeError("no AWS credentials to sign Pipelines API requests")
        return credentials.get_frozen_credentials()

    def _request(
        self,
        method: str,
        path: str,
        *,
        body: dict[str, Any] | None = None,
        query: dict[str, str] | None = None,
        accept: tuple[int, ...] = (200,),
        timeout: float = TIMEOUT_SECONDS,
    ) -> tuple[int, dict[str, Any]]:
        from botocore.auth import SigV4Auth
        from botocore.awsrequest import AWSRequest

        url = f"https://{self._host}{path}"
        if query:
            url += "?" + urllib.parse.urlencode(query)
        data = json.dumps(body).encode() if body is not None else None
        headers = {"content-type": "application/json"} if data is not None else {}
        signed = AWSRequest(method=method, url=url, data=data, headers=headers)
        SigV4Auth(self._credentials(), "lambda", self._region).add_auth(signed)
        request = urllib.request.Request(
            url, data=data, method=method, headers=dict(signed.headers)
        )
        try:
            with self._opener(request, timeout=timeout) as response:
                status, text = response.status, response.read().decode()
        except urllib.error.HTTPError as e:
            status, text = e.code, e.read().decode(errors="replace")
        try:
            parsed = json.loads(text) if text else {}
        except json.JSONDecodeError:
            parsed = {}
        if not isinstance(parsed, dict):
            parsed = {}
        if status not in accept:
            error = parsed.get("error")
            detail = f": {error[:500]}" if isinstance(error, str) else ""
            raise PipelinesApiError(
                status, f"Pipelines API {method} {path} failed (HTTP {status}){detail}"
            )
        return status, parsed


__all__ = ["PIPELINES", "PORT_TARGETS", "PipelinesApiError", "PipelinesClient", "token_route"]
