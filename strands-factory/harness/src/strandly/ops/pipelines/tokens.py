"""Decision tokens: what a Slack decision button carries, signed by a KMS HMAC key.

A token binds a button to one packet as the factory delivered it: the run, the packet's sequence
number and digest, and an expiry. Only the Pipelines API can mint or verify one (``GenerateMac`` /
``VerifyMac`` on the key); the key material never leaves KMS. The Slack head reads ``run_id`` and
``seq`` from the payload to route a click and treats the rest as opaque.

``v1.<payload>.<mac>``: base64url without padding; ``payload`` is JSON
``{"run_id", "seq", "digest", "exp"}`` and the MAC covers a domain prefix plus the encoded payload.
"""

from __future__ import annotations

import base64
import binascii
import json
from typing import Any

from strandly.ops.pipelines import model

ALGORITHM = "HMAC_SHA_256"
#: How long a delivered button stays valid; the orchestrator waits for the owner about as long.
TTL_SECONDS = 14 * 24 * 3600
_DOMAIN = b"strands-factory/packet-decision\n"
_VERSION = "v1"


class InvalidToken(Exception):
    """A token that is malformed, forged, expired, or for another packet."""


def _b64(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def _unb64(text: str) -> bytes:
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


class Tokens:
    def __init__(self, kms: Any, key_id: str) -> None:
        self._kms = kms
        self._key_id = key_id

    def mint(self, *, run_id: str, seq: int, digest: str, now: int) -> str:
        payload = _b64(
            model.canonical_json(
                {"run_id": run_id, "seq": seq, "digest": digest, "exp": now + TTL_SECONDS}
            ).encode()
        )
        mac = self._kms.generate_mac(
            KeyId=self._key_id, Message=_DOMAIN + payload.encode(), MacAlgorithm=ALGORITHM
        )["Mac"]
        return f"{_VERSION}.{payload}.{_b64(mac)}"

    def verify(self, token: Any, *, run_id: str, seq: int, digest: str, now: int) -> None:
        """Raise :class:`InvalidToken` unless ``token`` was minted for this packet and is current."""
        if not isinstance(token, str) or len(token) > 1000:
            raise InvalidToken("malformed token")
        parts = token.split(".")
        if len(parts) != 3 or parts[0] != _VERSION:
            raise InvalidToken("malformed token")
        _, payload, mac = parts
        try:
            mac_bytes = _unb64(mac)
            claims = json.loads(_unb64(payload))
        except (binascii.Error, ValueError, UnicodeError) as e:
            raise InvalidToken("malformed token") from e
        try:
            valid = self._kms.verify_mac(
                KeyId=self._key_id,
                Message=_DOMAIN + payload.encode(),
                Mac=mac_bytes,
                MacAlgorithm=ALGORITHM,
            )["MacValid"]
        except Exception as e:
            if getattr(e, "response", {}).get("Error", {}).get("Code") == "KMSInvalidMacException":
                raise InvalidToken("bad signature") from e
            raise
        if valid is not True:
            raise InvalidToken("bad signature")
        if not isinstance(claims, dict) or (
            claims.get("run_id"),
            claims.get("seq"),
            claims.get("digest"),
        ) != (run_id, seq, digest):
            raise InvalidToken("this token is for another packet")
        exp = claims.get("exp")
        if isinstance(exp, bool) or not isinstance(exp, int) or exp < now:
            raise InvalidToken("expired token")
