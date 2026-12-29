"""The Pipelines API: caller authorization, starting runs once, reads, and owner-only decisions."""

from __future__ import annotations

import base64
import json
from typing import Any

import pytest

from fake_pipelines import (
    ORCHESTRATOR,
    FakeKms,
    FakeLambda,
    MemoryStore,
    client_error,
    sample_packet,
)
from strandly.ops.people import Person
from strandly.ops.pipelines import model
from strandly.ops.pipelines.api import (
    Api,
    Caller,
    HttpError,
    Settings,
    iam_caller,
    portal_caller,
    principal_key,
    principal_roles,
    serve,
)
from strandly.ops.pipelines.decisions import Decisions
from strandly.ops.pipelines.runs import Runs, RunStartFailed
from strandly.ops.pipelines.tokens import TTL_SECONDS, InvalidToken, Tokens

NOW = 1_800_000_000
OWNER_SLACK = "U0OWNER1"
RUN = "r-" + "a" * 32
AGENT = Caller("agent", "iam:HeadRuntimeRole", "slack:head")
RELAY = Caller("relay", "iam:HeadRelayRole", "")
OWNER = Caller("owner", "iam:OwnerDesktop", "desktop")


class Harness:
    def __init__(self) -> None:
        self.store = MemoryStore()
        self.lambda_ = FakeLambda()
        self.kms = FakeKms()
        self.tokens = Tokens(self.kms, "key-1")
        self.runs = Runs(self.store, self.lambda_, ORCHESTRATOR)  # type: ignore[arg-type]
        self.api = Api(
            self.store,  # type: ignore[arg-type]
            self.runs,
            Decisions(self.store, self.lambda_),  # type: ignore[arg-type]
            Settings(
                repos=frozenset({"acme/widgets"}),
                owner_slack_user=OWNER_SLACK,
                portal_url="https://portal.example.com",
                artifacts_bucket="artifacts",
            ),
            tokens=self.tokens,
            s3=Presigner(),
            clock=lambda: NOW,
        )

    def call(
        self,
        method: str,
        path: str,
        caller: Caller,
        body: Any = None,
        query: dict[str, str] | None = None,
    ) -> tuple[int, dict[str, Any]]:
        return self.api.handle(method, [s for s in path.split("/") if s], query or {}, body, caller)

    def run_with_packet(self, **packet: Any) -> str:
        self.store.create_run(
            {
                "run_id": RUN,
                "created_at": "2026-12-26T09:00:00Z",
                "pipeline": "review-own",
                "subject": {"repo": "acme/widgets", "number": 12, "pull_request": True},
                "trigger": "github:pr_opened",
                "notes": None,
                "invoked": True,
            }
        )
        return self.store.add_packet(RUN, 3, sample_packet(**packet))

    def token(self, digest: str, **claims: Any) -> str:
        return self.tokens.mint(
            run_id=claims.get("run_id", RUN),
            seq=claims.get("seq", 3),
            digest=digest,
            now=claims.get("now", NOW),
        )


class Presigner:
    def generate_presigned_url(self, op: str, *, Params: dict[str, str], ExpiresIn: int) -> str:  # noqa: N803
        return f"https://s3.example.com/{Params['Bucket']}/{Params['Key']}?op={op}&ttl={ExpiresIn}"


@pytest.fixture
def h() -> Harness:
    return Harness()


START = {
    "pipeline": "port",
    "subject": {"repo": "Acme/Widgets", "number": 456, "pull_request": True},
    "notes": "to Rust",
    "port_target": "rust",
    "request_id": "turn-1",
}


# ---- callers ---------------------------------------------------------------------------------


def test_assumed_role_sessions_map_to_their_role_and_paths_are_ignored() -> None:
    roles = principal_roles(
        {"PIPELINES_OWNER_PRINCIPALS": "arn:aws:iam::111111111111:role/team/OwnerDesktop"}
    )
    event = {
        "requestContext": {
            "authorizer": {
                "iam": {"userArn": "arn:aws:sts::111111111111:assumed-role/OwnerDesktop/me"}
            }
        }
    }
    assert iam_caller(event, roles) == Caller("owner", "iam:OwnerDesktop", "desktop")
    assert principal_key("arn:aws:iam::111111111111:user/ci") == (
        "aws",
        "111111111111",
        "user",
        "ci",
    )


@pytest.mark.parametrize(
    "arn",
    [
        "arn:aws:sts::111111111111:assumed-role/SomeAdmin/me",  # allowed by its own IAM policy, not configured
        "arn:aws:sts::222222222222:assumed-role/OwnerDesktop/me",  # same name, another account
        "arn:aws:iam::111111111111:user/OwnerDesktop",  # a user named like the role
        None,
    ],
)
def test_any_principal_not_configured_is_denied(arn: str | None) -> None:
    roles = principal_roles(
        {"PIPELINES_OWNER_PRINCIPALS": "arn:aws:iam::111111111111:role/OwnerDesktop"}
    )
    with pytest.raises(HttpError) as raised:
        iam_caller({"requestContext": {"authorizer": {"iam": {"userArn": arn}}}}, roles)
    assert raised.value.status == 403


def test_a_principal_configured_for_two_roles_is_refused_at_cold_start() -> None:
    arn = "arn:aws:iam::111111111111:role/Head"
    with pytest.raises(ValueError, match="both"):
        principal_roles({"PIPELINES_AGENT_PRINCIPALS": arn, "PIPELINES_RELAY_PRINCIPALS": arn})


def test_authorization_happens_before_the_body_is_read(h: Harness) -> None:
    def deny() -> Caller:
        raise HttpError(403, "this principal may not use the Pipelines API")

    response = serve(
        {"body": "not json", "requestContext": {"http": {"method": "POST"}}}, h.api, deny, ["runs"]
    )
    assert response["statusCode"] == 403
    assert h.lambda_.invokes == []


class People:
    def __init__(self, person: Person | None) -> None:
        self.person = person

    def find_by_cognito(self, sub: str) -> Person | None:
        return self.person

    def introduces(self, person: Person | None) -> Person | None:
        return person if person is not None and person.enabled else None


ISSUER = "https://cognito-idp.us-east-1.amazonaws.com/pool"
SUB = "0193b1c2-7d4e-4a00-9f00-123456789abc"


def _jwt_event(**claims: Any) -> dict[str, Any]:
    return {
        "requestContext": {
            "authorizer": {
                "jwt": {"claims": {"iss": ISSUER, "token_use": "access", "sub": SUB, **claims}}
            }
        }
    }


def test_the_portal_admits_only_the_owners_person() -> None:
    owner = Person(person_id="p1", github_login="owner1")
    assert portal_caller(
        _jwt_event(), People(owner), issuer=ISSUER, owner_github="Owner1"
    ) == Caller("owner", "portal:owner1", "portal")  # type: ignore[arg-type]
    for people, event in (
        (People(Person(person_id="p2", github_login="someone")), _jwt_event()),
        (People(None), _jwt_event()),
        (People(Person(person_id="p1", github_login="owner1", enabled=False)), _jwt_event()),
    ):
        with pytest.raises(HttpError) as raised:
            portal_caller(event, people, issuer=ISSUER, owner_github="owner1")  # type: ignore[arg-type]
        assert raised.value.status == 403
    for event in (
        _jwt_event(iss="https://evil.example.com"),
        _jwt_event(token_use="id"),
        {"requestContext": {}},
    ):
        with pytest.raises(HttpError) as raised:
            portal_caller(event, People(owner), issuer=ISSUER, owner_github="owner1")  # type: ignore[arg-type]
        assert raised.value.status == 401


# ---- starting --------------------------------------------------------------------------------


def test_a_start_invokes_the_orchestrator_once_per_dedup_key(h: Harness) -> None:
    status, body = h.call("POST", "runs", AGENT, START)
    assert status == 202 and body["created"] is True
    run_id = body["run_id"]
    assert run_id == model.run_id_for("slack:head:turn-1")
    (invoke,) = h.lambda_.invokes
    assert invoke["InvocationType"] == "Event"
    assert invoke["DurableExecutionName"] == run_id
    assert json.loads(invoke["Payload"]) == {
        "run_id": run_id,
        "pipeline": "port",
        "subject": {"repo": "acme/widgets", "number": 456, "pull_request": True},
        "notes": "to Rust",
        "trigger": "slack:head",
        "dedup_key": "slack:head:turn-1",
        "port_target": "rust",
        # The agent named no conversation; the owner's own calls default to Desktop.
        "origin": None,
    }
    again = h.call("POST", "runs", AGENT, {**START, "notes": "different notes"})
    assert again == (200, {"run_id": run_id, "created": False})
    assert len(h.lambda_.invokes) == 1


def test_a_start_that_never_reached_lambda_fails_clearly_then_resends_the_stored_request(
    h: Harness,
) -> None:
    h.lambda_.invoke_error = client_error("TooManyRequestsException", "Invoke")
    status, body = h.call("POST", "runs", OWNER, START)
    assert status == 502 and "TooManyRequests" in body["error"], body
    run = h.store.runs[model.run_id_for("desktop:turn-1")]
    # Never pending forever: the run says it failed, and why.
    assert run["status"] == "FAILED" and "TooManyRequests" in run["error"]
    h.lambda_.invoke_error = None
    status, body = h.call("POST", "runs", OWNER, {**START, "notes": "changed"})
    assert (status, body["created"]) == (200, False)
    assert json.loads(h.lambda_.invokes[0]["Payload"])["notes"] == "to Rust"
    assert json.loads(h.lambda_.invokes[0]["Payload"])["trigger"] == "desktop"
    run = h.store.runs[model.run_id_for("desktop:turn-1")]
    assert run["status"] == "INVOKED" and run["error"] is None


def test_runs_start_through_the_orchestrator_alias(h: Harness) -> None:
    h.call("POST", "runs", AGENT, START)
    (invoke,) = h.lambda_.invokes
    # A durable function is never invoked unqualified (Lambda refuses it).
    assert invoke["FunctionName"] == ORCHESTRATOR
    assert invoke["FunctionName"].endswith(":live")


def test_an_unqualified_orchestrator_is_refused_at_cold_start() -> None:
    with pytest.raises(ValueError, match="version or alias"):
        Runs(MemoryStore(), FakeLambda(), "example-pipelines-orchestrator")  # type: ignore[arg-type]
    unqualified = ORCHESTRATOR.rsplit(":", 1)[0]
    with pytest.raises(ValueError, match="version or alias"):
        Runs(MemoryStore(), FakeLambda(), unqualified)  # type: ignore[arg-type]


LATER = "2026-12-28T00:00:00Z"


def _failed_run(h: Harness) -> str:
    h.call("POST", "runs", OWNER, START)
    run_id = model.run_id_for("desktop:turn-1")
    h.lambda_.statuses[run_id] = "FAILED"
    return run_id


def test_a_failed_run_is_redriven_as_a_new_attempt_with_the_stored_request(h: Harness) -> None:
    run_id = _failed_run(h)
    runs = h.runs
    assert runs.status(h.store.runs[run_id]) == "FAILED"
    assert runs.redrive(run_id, LATER) == 1
    first, second = h.lambda_.invokes
    # Lambda answers a name it has seen with that execution, so the attempt gets its own name;
    # the payload (run id, dedup key) is the stored one, so nothing is duplicated.
    assert second["DurableExecutionName"] == f"{run_id}-r1"
    assert second["Payload"] == first["Payload"]
    assert second["FunctionName"] == ORCHESTRATOR
    run = h.store.runs[run_id]
    assert (run["attempt"], run["status"], run["error"]) == (1, "INVOKED", None)
    assert run["attempts"] == [{"attempt": 0, "status": "FAILED", "error": None, "until": LATER}]
    # Status now follows the new attempt's execution.
    assert runs.status(h.store.runs[run_id]) == "PENDING"
    h.lambda_.statuses[f"{run_id}-r1"] = "RUNNING"
    assert runs.status(h.store.runs[run_id]) == "RUNNING"
    # The same dedup key still names the same run, with no new execution.
    assert h.call("POST", "runs", OWNER, START) == (200, {"run_id": run_id, "created": False})
    assert len(h.lambda_.invokes) == 2


def test_only_a_run_that_ended_badly_is_redriven(h: Harness) -> None:
    h.call("POST", "runs", OWNER, START)
    run_id = model.run_id_for("desktop:turn-1")
    runs = h.runs
    for status in ("RUNNING", "SUCCEEDED"):
        h.lambda_.statuses[run_id] = status
        with pytest.raises(model.InvalidRequest, match=status):
            runs.redrive(run_id, LATER)
    h.store.runs[run_id]["status"] = "FAILED"
    with pytest.raises(model.InvalidRequest, match="no such run"):
        runs.redrive("r-missing", LATER)
    assert len(h.lambda_.invokes) == 1


def test_a_run_that_reached_the_owner_is_redriven_to_replay_to_its_packets(h: Harness) -> None:
    # The new attempt reuses the earlier one's jobs, so it reaches the same packet, which the
    # orchestrator rebinds to its own callback rather than numbering a new one.
    run_id = _failed_run(h)
    h.store.add_packet(run_id, 1, {"headline": "Needs your call: 15 design questions"})
    assert h.runs.redrive(run_id, LATER) == 1
    assert h.runs.retry(run_id, LATER)["action"] == "none"


def test_an_epic_whose_units_started_during_planning_is_still_redriven(h: Harness) -> None:
    # Units start, and the digest is posted, before the epic's plan is accepted; a failed
    # attempt then resumes as a redrive, never as a new run that would start them again.
    run_id = _failed_run(h)
    h.store.add_digest(run_id, {"headline": "28 units: 0 published, 3 running, 25 waiting"})
    assert h.runs.redrive(run_id, LATER) == 1
    assert h.lambda_.invokes[-1]["DurableExecutionName"] == f"{run_id}-r1"


def test_a_concurrent_redrive_loses_and_starts_nothing(h: Harness) -> None:
    run_id = _failed_run(h)
    runs = h.runs
    stale = h.store.get_run(run_id)
    runs.redrive(run_id, LATER)
    # A second redrive that read the run before the first advanced it is refused.
    assert not h.store.advance_attempt(run_id, int(stale.get("attempt") or 0), {})
    assert len(h.lambda_.invokes) == 2


def test_a_redrive_that_never_reached_lambda_leaves_the_run_failed(h: Harness) -> None:
    run_id = _failed_run(h)
    h.lambda_.invoke_error = client_error("TooManyRequestsException", "Invoke")
    with pytest.raises(RunStartFailed, match="TooManyRequests"):
        h.runs.redrive(run_id, LATER)
    run = h.store.runs[run_id]
    assert run["status"] == "FAILED" and "TooManyRequests" in run["error"]
    h.lambda_.invoke_error = None
    assert h.runs.redrive(run_id, LATER) == 2
    assert h.lambda_.invokes[-1]["DurableExecutionName"] == f"{run_id}-r2"


def test_lambda_already_running_the_execution_counts_as_started(h: Harness) -> None:
    h.lambda_.invoke_error = client_error("DurableExecutionAlreadyStartedException", "Invoke")
    status, _ = h.call("POST", "runs", OWNER, START)
    assert status == 202
    assert h.store.runs[model.run_id_for("desktop:turn-1")]["invoked"] is True


@pytest.mark.parametrize(
    ("body", "error"),
    [
        ({**START, "request_id": "has space"}, "request_id"),
        ({**START, "pipeline": "deploy"}, "pipeline"),
        (
            {
                **START,
                "pipeline": "review-own",
                "subject": {"repo": "acme/widgets", "number": 1, "pull_request": False},
            },
            "pull request",
        ),
        ({**START, "pipeline": "implement"}, "issue"),
        ({**START, "subject": {"repo": "acme", "number": 1, "pull_request": True}}, "in scope"),
        (
            {**START, "subject": {"repo": "other/widgets", "number": 1, "pull_request": True}},
            "in scope",
        ),
        (
            {**START, "subject": {"repo": "acme/widgets", "number": True, "pull_request": True}},
            "positive",
        ),
        ({**START, "notes": "x" * 4001}, "at most"),
        ({**START, "port_target": None}, "needs port_target"),
        ({**START, "port_target": "cobol"}, "needs port_target"),
        (
            {
                **START,
                "pipeline": "review-own",
                "port_target": "rust",
            },
            "only a port run",
        ),
    ],
)
def test_invalid_starts_are_refused_before_anything_is_written(
    h: Harness, body: dict[str, Any], error: str
) -> None:
    status, response = h.call("POST", "runs", AGENT, body)
    assert status == 400 and error in response["error"]
    assert h.store.runs == {} and h.lambda_.invokes == []


def test_the_relay_cannot_start_runs(h: Harness) -> None:
    assert h.call("POST", "runs", RELAY, START)[0] == 403
    assert h.lambda_.invokes == []


# ---- reads -----------------------------------------------------------------------------------


def test_runs_list_with_their_status_and_awaiting_packet(h: Harness) -> None:
    h.run_with_packet()
    h.lambda_.statuses[RUN] = "RUNNING"
    status, body = h.call("GET", "runs", AGENT)
    assert status == 200
    assert body["runs"] == [
        {
            "run_id": RUN,
            "pipeline": "review-own",
            "subject": {"repo": "acme/widgets", "number": 12, "pull_request": True},
            "trigger": "github:pr_opened",
            "notes": None,
            "created_at": "2026-12-26T09:00:00Z",
            "status": "RUNNING",
            "awaiting": 3,
            "parent": None,
        }
    ]
    assert h.call("GET", "runs", AGENT, query={"limit": "51"})[0] == 400


def test_a_terminal_status_is_remembered(h: Harness) -> None:
    h.run_with_packet()
    h.lambda_.statuses[RUN] = "SUCCEEDED"
    h.call("GET", f"runs/{RUN}", AGENT)
    del h.lambda_.statuses[RUN]
    assert h.call("GET", f"runs/{RUN}", AGENT)[1]["run"]["status"] == "SUCCEEDED"


def test_only_the_relay_gets_a_decision_token_with_the_packet(h: Harness) -> None:
    digest = h.run_with_packet()
    _, relay = h.call("GET", f"runs/{RUN}/packets/3", RELAY)
    h.tokens.verify(relay["token"], run_id=RUN, seq=3, digest=digest, now=NOW)
    assert relay["portal_url"] == f"https://portal.example.com/#/pipelines/{RUN}?packet=3"
    assert relay["digest"] == digest and relay["packet"] == sample_packet()
    for caller in (AGENT, OWNER):
        assert "token" not in h.call("GET", f"runs/{RUN}/packets/3", caller)[1]


def test_artifacts_are_presigned_only_under_this_runs_worker_and_checks_prefixes(
    h: Harness,
) -> None:
    for key in (f"runs/{RUN}/plan/planner/plan.json", f"gates/{RUN}/round-1/gates/gates.json"):
        status, body = h.call(
            "GET", f"runs/{RUN}/artifacts", AGENT, query={"uri": f"s3://artifacts/{key}"}
        )
        assert status == 200 and body["url"].startswith(f"https://s3.example.com/artifacts/{key}")
    other = "r-" + "b" * 32
    for uri in (
        f"s3://artifacts/{RUN}/plan.md",
        f"s3://artifacts/runs/{other}/plan/planner/plan.json",
        f"s3://artifacts/gates/{other}/round-1/gates/gates.json",
        "s3://artifacts/workers/desktop/heartbeat.json",
        f"s3://other/runs/{RUN}/plan.md",
        f"s3://artifacts/runs/{RUN}/../x",
        f"s3://artifacts/gates/{RUN}//x",
        None,
    ):
        assert (
            h.call("GET", f"runs/{RUN}/artifacts", AGENT, query={"uri": uri} if uri else {})[0]
            == 400
        ), uri


def test_unknown_routes_and_run_ids_are_not_found(h: Harness) -> None:
    assert h.call("GET", "runs/not-a-run", AGENT)[0] == 404
    assert h.call("GET", f"runs/{RUN}", AGENT)[0] == 404
    assert h.call("DELETE", f"runs/{RUN}/packets/3", OWNER)[0] == 404
    assert h.call("GET", "secrets", OWNER)[0] == 404


# ---- decisions -------------------------------------------------------------------------------


def _slack_decision(token: str, **extra: Any) -> dict[str, Any]:
    return {
        "decision": {"kind": "approve"},
        "items": [{"item": 0, "choice": 1}],
        "token": token,
        "slack_user": OWNER_SLACK,
        **extra,
    }


def test_the_owners_slack_click_resumes_the_run_with_the_decision(h: Harness) -> None:
    digest = h.run_with_packet()
    status, body = h.call(
        "POST", f"runs/{RUN}/packets/3/decision", RELAY, _slack_decision(h.token(digest))
    )
    expected = {
        "decision": {"kind": "approve"},
        "items": [{"id": "dispute-1", "choice": "side with fixer"}],
        "decided_by": f"slack:{OWNER_SLACK}",
    }
    assert (status, body) == (200, {"accepted": True, "decision": expected})
    assert h.lambda_.callbacks == [{"CallbackId": "cb-1", "Result": expected}]
    assert h.store.packet_items[(RUN, 3)]["decision_sent"] is True


@pytest.mark.parametrize("slack_user", ["U0SOMEONE", None, "", "u0owner1"])
def test_anyone_but_the_owner_is_refused_and_nothing_is_recorded(
    h: Harness, slack_user: str | None
) -> None:
    digest = h.run_with_packet()
    status, _ = h.call(
        "POST",
        f"runs/{RUN}/packets/3/decision",
        RELAY,
        _slack_decision(h.token(digest), slack_user=slack_user),
    )
    assert status == 403
    assert h.store.packet_items[(RUN, 3)]["state"] == "awaiting" and h.lambda_.callbacks == []


def test_the_agent_can_never_decide(h: Harness) -> None:
    digest = h.run_with_packet()
    assert (
        h.call("POST", f"runs/{RUN}/packets/3/decision", AGENT, _slack_decision(h.token(digest)))[0]
        == 403
    )
    assert (
        h.call(
            "POST",
            f"runs/{RUN}/packets/3/decision",
            AGENT,
            {"decision": {"kind": "approve"}, "digest": digest},
        )[0]
        == 403
    )
    assert h.lambda_.callbacks == []


def _tampered(token: str) -> str:
    version, payload, mac = token.split(".")
    claims = json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))
    claims["seq"] = 4
    forged = base64.urlsafe_b64encode(json.dumps(claims).encode()).rstrip(b"=").decode()
    return f"{version}.{forged}.{mac}"


@pytest.mark.parametrize(
    "make",
    [
        lambda h, d: h.token("0" * 64),  # minted for another digest
        lambda h, d: h.token(d, seq=4),  # minted for another packet
        lambda h, d: h.token(d, now=NOW - TTL_SECONDS - 1),  # expired
        lambda h, d: _tampered(h.token(d)),  # payload edited after signing
        lambda h, d: Tokens(FakeKms(b"x" * 32), "key-1").mint(
            run_id=RUN, seq=3, digest=d, now=NOW
        ),  # another key
        lambda h, d: "v1.e30.",  # malformed
        lambda h, d: None,
    ],
)
def test_a_click_without_a_valid_token_for_this_packet_is_refused(h: Harness, make: Any) -> None:
    digest = h.run_with_packet()
    status, body = h.call(
        "POST", f"runs/{RUN}/packets/3/decision", RELAY, _slack_decision(make(h, digest))
    )
    assert status == 403 and "token" in body["error"]
    assert h.store.packet_items[(RUN, 3)]["state"] == "awaiting"


def test_tokens_reject_versions_and_shapes_they_did_not_mint(h: Harness) -> None:
    digest = h.run_with_packet()
    token = h.token(digest)
    for bad in ("v2" + token[2:], token + ".x", token.replace(".", "", 1), "v1.!!!.???"):
        with pytest.raises(InvalidToken):
            h.tokens.verify(bad, run_id=RUN, seq=3, digest=digest, now=NOW)


def test_the_first_decision_wins(h: Harness) -> None:
    digest = h.run_with_packet()
    first = h.call(
        "POST",
        f"runs/{RUN}/packets/3/decision",
        RELAY,
        _slack_decision(h.token(digest), decision={"kind": "discard"}, items=[]),
    )
    second = h.call(
        "POST",
        f"runs/{RUN}/packets/3/decision",
        OWNER,
        {"decision": {"kind": "approve"}, "digest": digest},
    )
    assert first[0] == 200
    assert second == (
        409,
        {"accepted": False, "reason": "already_decided", "decision": first[1]["decision"]},
    )
    assert len(h.lambda_.callbacks) == 1 and h.lambda_.callbacks[0]["Result"]["decision"] == {
        "kind": "discard"
    }


def test_a_decision_whose_callback_was_not_confirmed_is_sent_again_on_the_next_request(
    h: Harness,
) -> None:
    digest = h.run_with_packet()
    h.lambda_.callback_errors = [client_error("TooManyRequestsException")]
    with pytest.raises(Exception, match="TooManyRequests"):
        h.call(
            "POST",
            f"runs/{RUN}/packets/3/decision",
            OWNER,
            {"decision": {"kind": "send_back", "notes": "tighten"}, "digest": digest},
        )
    status, body = h.call(
        "POST",
        f"runs/{RUN}/packets/3/decision",
        OWNER,
        {"decision": {"kind": "approve"}, "digest": digest},
    )
    assert (status, body["decision"]["decision"]) == (
        409,
        {"kind": "send_back", "notes": "tighten"},
    )
    assert [c["Result"]["decision"] for c in h.lambda_.callbacks] == [
        {"kind": "send_back", "notes": "tighten"}
    ]
    assert (
        h.call(
            "POST",
            f"runs/{RUN}/packets/3/decision",
            OWNER,
            {"decision": {"kind": "approve"}, "digest": digest},
        )[0]
        == 409
    )
    assert len(h.lambda_.callbacks) == 1


@pytest.mark.parametrize(
    "code",
    ["ResourceNotFoundException", "CallbackTimeoutException", "InvalidParameterValueException"],
)
def test_a_run_that_stopped_waiting_answers_not_waiting(h: Harness, code: str) -> None:
    digest = h.run_with_packet()
    h.lambda_.callback_errors = [client_error(code)]
    assert h.call(
        "POST",
        f"runs/{RUN}/packets/3/decision",
        OWNER,
        {"decision": {"kind": "approve"}, "digest": digest},
    ) == (410, {"accepted": False, "reason": "not_waiting"})
    assert (
        h.call(
            "POST",
            f"runs/{RUN}/packets/3/decision",
            OWNER,
            {"decision": {"kind": "approve"}, "digest": digest},
        )[0]
        == 409
    )


@pytest.mark.parametrize(
    ("body", "status"),
    [
        (
            {"decision": {"kind": "approve"}, "digest": "0" * 64},
            400,
        ),  # not the packet the owner saw
        ({"decision": {"kind": "approve"}}, 400),
        ({"decision": {"kind": "send_back"}, "digest": None}, 400),
        ({"decision": {"kind": "merge"}, "digest": None}, 400),
        (
            {"decision": {"kind": "approve"}, "items": [{"item": 2, "choice": 0}], "digest": None},
            400,
        ),
        (
            {"decision": {"kind": "approve"}, "items": [{"item": 0, "choice": 2}], "digest": None},
            400,
        ),
        (
            {
                "decision": {"kind": "approve"},
                "items": [{"item": 0, "choice": 0}, {"item": 0, "choice": 1}],
                "digest": None,
            },
            400,
        ),
    ],
)
def test_invalid_decisions_record_nothing(h: Harness, body: dict[str, Any], status: int) -> None:
    digest = h.run_with_packet()
    if "digest" in body and body["digest"] is None:
        body = {**body, "digest": digest}
    assert h.call("POST", f"runs/{RUN}/packets/3/decision", OWNER, body)[0] == status
    assert h.store.packet_items[(RUN, 3)]["state"] == "awaiting" and h.lambda_.callbacks == []


def test_a_send_back_carries_the_owners_notes_and_item_choices(h: Harness) -> None:
    digest = h.run_with_packet()
    _, body = h.call(
        "POST",
        f"runs/{RUN}/packets/3/decision",
        OWNER,
        {
            "decision": {"kind": "send_back", "notes": "  use 5  "},
            "items": [{"item": 1, "choice": 1}],
            "digest": digest,
        },
    )
    assert body["decision"] == {
        "decision": {"kind": "send_back", "notes": "use 5"},
        "items": [{"id": "question-1", "choice": "5"}],
        "decided_by": "iam:OwnerDesktop",
    }


def test_answers_chosen_one_by_one_send_back_without_notes(h: Harness) -> None:
    digest = h.run_with_packet()
    _, body = h.call(
        "POST",
        f"runs/{RUN}/packets/3/decision",
        OWNER,
        {
            "decision": {"kind": "send_back"},
            "items": [{"item": 1, "choice": 0}],
            "digest": digest,
        },
    )
    assert body["decision"]["decision"] == {"kind": "send_back", "notes": ""}
    assert body["decision"]["items"] == [{"id": "question-1", "choice": "3"}]


# ---- epic digests ----------------------------------------------------------------------------


def test_an_epic_digest_is_readable_and_its_delivery_recorded_once_by_the_relay(h: Harness) -> None:
    h.run_with_packet()
    digest = {"run_id": RUN, "headline": "3 units: 1 published, 2 running", "units": []}
    assert h.call("GET", f"runs/{RUN}/digest", OWNER, None)[0] == 404
    h.store.add_digest(RUN, digest, version=4)
    status, body = h.call("GET", f"runs/{RUN}/digest", RELAY, None)
    assert status == 200
    assert body == {"run_id": RUN, "digest": digest, "version": 4, "delivery": None}
    assert h.call("GET", f"runs/{RUN}", OWNER, None)[1]["digest"] == digest
    where = {"channel": "D0123ABC", "ts": "1766740000.000100"}
    assert h.call("PUT", f"runs/{RUN}/digest/delivery", OWNER, where)[0] == 403
    assert h.call("PUT", f"runs/{RUN}/digest/delivery", RELAY, where) == (200, {"recorded": True})
    assert h.call(
        "PUT", f"runs/{RUN}/digest/delivery", RELAY, {**where, "ts": "1766740009.000100"}
    ) == (200, {"recorded": False, "delivery": where})


def test_a_unit_run_is_readable_and_names_its_epic(h: Harness) -> None:
    unit = "u-" + "c" * 32
    h.store.create_run(
        {
            "run_id": unit,
            "created_at": "2026-12-26T09:00:00Z",
            "pipeline": "implement",
            "subject": {"repo": "acme/widgets", "number": 12, "pull_request": False},
            "trigger": f"epic:{RUN}",
            "notes": None,
            "invoked": True,
            "parent": RUN,
        }
    )
    status, body = h.call("GET", f"runs/{unit}", OWNER, None)
    assert status == 200
    assert body["run"]["parent"] == RUN
    assert body["digest"] is None


# ---- delivery records ------------------------------------------------------------------------


def test_only_the_relay_records_a_delivery_and_the_first_wins(h: Harness) -> None:
    h.run_with_packet()
    where = {"channel": "D0123ABC", "ts": "1766740000.000100"}
    assert h.call("PUT", f"runs/{RUN}/packets/3/delivery", OWNER, where)[0] == 403
    assert h.call("PUT", f"runs/{RUN}/packets/3/delivery", RELAY, where) == (
        200,
        {"recorded": True},
    )
    assert h.call(
        "PUT", f"runs/{RUN}/packets/3/delivery", RELAY, {**where, "ts": "1766740001.000100"}
    ) == (200, {"recorded": False, "delivery": where})
    assert (
        h.call("PUT", f"runs/{RUN}/packets/3/delivery", RELAY, {"channel": "#general", "ts": "1"})[
            0
        ]
        == 400
    )
