"""PipelinesStack: a durable orchestrator, the checks runtime, a desktop job queue with a DLQ, kept run
and control tables, an artifacts bucket and the edges."""

from __future__ import annotations

import sys
from pathlib import Path
from typing import Any

import aws_cdk as cdk
import pytest
from aws_cdk import aws_iam as iam
from aws_cdk.assertions import Match, Template

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "infra"))
from stacks.common import Naming  # noqa: E402
from stacks.pipelines_edges import PipelinesEdges  # noqa: E402
from stacks.pipelines_stack import CALLBACK_ACTIONS, PipelinesStack  # noqa: E402

_ENV = cdk.Environment(account="111111111111", region="us-east-1")
_NAMING = Naming(name="example-agent", env="dev")
EDGES = PipelinesEdges(
    repos=("acme/widgets",),
    publish_repos=("acme/widgets",),
    owner_github="Owner1",
    owner_slack_user="U0OWNER1",
    relay_function_arn="arn:aws:lambda:us-west-2:111111111111:function:relay",
    agent_principals=("arn:aws:iam::111111111111:role/agent",),
    relay_principals=("arn:aws:iam::111111111111:role/relay",),
    owner_principals=("arn:aws:iam::111111111111:role/owner",),
)


def _stack(tmp_path: Path, **kwargs: Any) -> PipelinesStack:
    (tmp_path / "bootstrap").write_text("")
    pipelines = tmp_path / "pipelines"
    (pipelines / "gates").mkdir(parents=True, exist_ok=True)
    (pipelines / "gates" / "Dockerfile").write_text("FROM scratch\n")
    args: dict[str, Any] = {
        "naming": _NAMING,
        "code_asset_dir": str(tmp_path),
        "edges": EDGES,
        "pipelines_dir": str(pipelines),
        "checks_vpc_id": "vpc-0123456789abcdef0",
        "checks_subnet_ids": ["subnet-0123456789abcdef0"],
        "agent_account": "example-agent-account",
        "owner_account": "example-owner",
        "github_secret_arn": "arn:aws:secretsmanager:us-east-1:111111111111:secret:example-AbCdEf",
        "worker_trusted_principals": [DESKTOP],
        "env": _ENV,
        **kwargs,
    }
    return PipelinesStack(cdk.App(), "Pipelines", **args)


DESKTOP = "arn:aws:iam::111111111111:role/Desktop"


@pytest.fixture
def template(tmp_path: Path) -> Template:
    return Template.from_stack(_stack(tmp_path))


def _render(value: Any) -> Any:
    """``Fn::Join`` with the partition pseudo-parameter rendered as ``aws``."""
    if isinstance(value, list):
        return [_render(v) for v in value]
    if isinstance(value, dict) and "Fn::Join" in value:
        sep, parts = value["Fn::Join"]
        return sep.join("aws" if p == {"Ref": "AWS::Partition"} else p for p in parts)
    return value


def _checks_runtime_id(t: Template) -> str:
    (runtime_id,) = t.find_resources("AWS::BedrockAgentCore::Runtime")
    return runtime_id


def _orchestrator_statements(t: Template) -> dict[str, dict[str, Any]]:
    """The statements of the orchestrator's own role, not the edge functions'."""
    out: dict[str, dict[str, Any]] = {}
    for res in t.find_resources("AWS::IAM::Policy").values():
        roles = [r.get("Ref", "") for r in res["Properties"].get("Roles", [])]
        if not any(r.startswith("OrchestratorServiceRole") for r in roles):
            continue
        for st in res["Properties"]["PolicyDocument"]["Statement"]:
            actions = st["Action"] if isinstance(st["Action"], list) else [st["Action"]]
            out[st.get("Sid") or ",".join(sorted(actions))] = st
    return out


def test_orchestrator_is_a_durable_arm_function_with_its_executor_environment(
    template: Template,
) -> None:
    template.has_resource_properties(
        "AWS::Lambda::Function",
        {
            "FunctionName": "example-agent-dev-pipelines-orchestrator",
            "Runtime": "provided.al2023",
            "Architectures": ["arm64"],
            "Handler": "bootstrap",
            "DurableConfig": {"ExecutionTimeout": 30 * 24 * 3600, "RetentionPeriodInDays": 30},
            "Environment": {
                "Variables": {
                    "PIPELINES_DESKTOP_QUEUE_URL": Match.any_value(),
                    "PIPELINES_RUN_TABLE": Match.any_value(),
                    "PIPELINES_CONTROL_TABLE": Match.any_value(),
                    # Sandbox jobs go through the dispatcher, never straight to the runtime.
                    "PIPELINES_CHECKS_DISPATCH_FUNCTION": "example-agent-dev-pipelines-checks-dispatch",
                    "PIPELINES_PUBLISH_FUNCTION": Match.any_value(),
                }
            },
        },
    )


def test_orchestrator_may_checkpoint_itself_and_reach_the_checks_runtime_only_via_dispatch(
    template: Template,
) -> None:
    statements = _orchestrator_statements(template)
    assert statements["DurableExecution"]["Action"] == [
        "lambda:CheckpointDurableExecution",
        "lambda:GetDurableExecutionState",
    ]
    dispatch = statements["InvokeChecksDispatch"]
    assert dispatch["Action"] == "lambda:InvokeFunction"
    assert _render(dispatch["Resource"]) == (
        "arn:aws:lambda:us-east-1:111111111111:function:example-agent-dev-pipelines-checks-dispatch"
    )
    actions = {
        a
        for st in statements.values()
        for a in (st["Action"] if isinstance(st["Action"], list) else [st["Action"]])
    }
    assert not any(a.startswith("bedrock-agentcore:") for a in actions)


def test_orchestrator_reads_only_job_artifacts(template: Template) -> None:
    read = _orchestrator_statements(template)["ReadArtifacts"]
    assert read["Action"] == "s3:GetObject"
    paths = sorted(r["Fn::Join"][1][-1] for r in read["Resource"])
    assert paths == ["/gates/*", "/runs/*"]
    s3_actions = {
        action
        for st in _orchestrator_statements(template).values()
        for action in (st["Action"] if isinstance(st["Action"], list) else [st["Action"]])
        if action.startswith("s3:")
    }
    assert s3_actions == {"s3:GetObject"}


def _dynamo_actions_by_table(t: Template) -> dict[str, set[str]]:
    tables = {
        logical: res["Properties"]["TableName"]
        for logical, res in t.find_resources("AWS::DynamoDB::Table").items()
    }
    out: dict[str, set[str]] = {}
    for st in _orchestrator_statements(t).values():
        actions = st["Action"] if isinstance(st["Action"], list) else [st["Action"]]
        resources = st["Resource"] if isinstance(st["Resource"], list) else [st["Resource"]]
        for resource in resources:
            logical = resource.get("Fn::GetAtt", [None])[0] if isinstance(resource, dict) else None
            if logical in tables:
                out.setdefault(tables[logical], set()).update(
                    a for a in actions if a.startswith("dynamodb:")
                )
    return out


def test_orchestrator_writes_run_events_and_finds_its_last_one_and_packets(
    template: Template,
) -> None:
    assert _dynamo_actions_by_table(template) == {
        # Events, and the query for a redriven run's last event (its new attempt appends).
        "example-agent-dev-pipeline-runs": {"dynamodb:PutItem", "dynamodb:Query"},
        # A packet's conditional put, the read that tells its own retried write apart, the
        # update a redriven attempt takes the packet over with, and an epic's query of its unit
        # reports.
        "example-agent-dev-pipelines-control": {
            "dynamodb:PutItem",
            "dynamodb:GetItem",
            "dynamodb:UpdateItem",
            "dynamodb:Query",
        },
    }


def test_an_epic_may_start_and_be_woken_only_through_its_own_function(template: Template) -> None:
    statements = _orchestrator_statements(template)
    own = "arn:<partition>:lambda:us-east-1:111111111111:function:example-agent-dev-pipelines-orchestrator"
    for sid, action in (
        ("StartUnitRuns", "lambda:InvokeFunction"),
        ("WakeEpics", "lambda:SendDurableExecutionCallbackSuccess"),
    ):
        statement = statements[sid]
        assert statement["Action"] == action
        rendered = [
            "".join(p if isinstance(p, str) else "<partition>" for p in r["Fn::Join"][1])
            for r in statement["Resource"]
        ]
        assert rendered == [own, f"{own}:*"]


def test_orchestrator_checkpoints_itself_by_its_real_function_arn(template: Template) -> None:
    resources = _orchestrator_statements(template)["DurableExecution"]["Resource"]
    rendered = [
        "".join(p if isinstance(p, str) else "<partition>" for p in r["Fn::Join"][1])
        for r in resources
    ]
    assert rendered == [
        "arn:<partition>:lambda:us-east-1:111111111111:function:example-agent-dev-pipelines-orchestrator",
        "arn:<partition>:lambda:us-east-1:111111111111:function:example-agent-dev-pipelines-orchestrator:*",
    ]


def test_desktop_jobs_go_to_a_dlq_after_three_receives(template: Template) -> None:
    template.has_resource_properties(
        "AWS::SQS::Queue",
        {
            "QueueName": "example-agent-dev-pipelines-desktop",
            "VisibilityTimeout": 300,
            "RedrivePolicy": {"deadLetterTargetArn": Match.any_value(), "maxReceiveCount": 3},
        },
    )
    template.has_resource_properties(
        "AWS::SQS::Queue", {"QueueName": "example-agent-dev-pipelines-desktop-dlq"}
    )


def test_run_table_is_kept_with_point_in_time_recovery(template: Template) -> None:
    template.has_resource(
        "AWS::DynamoDB::Table",
        {
            "DeletionPolicy": "Retain",
            "Properties": {
                "TableName": "example-agent-dev-pipeline-runs",
                "KeySchema": [
                    {"AttributeName": "run_id", "KeyType": "HASH"},
                    {"AttributeName": "seq", "KeyType": "RANGE"},
                ],
                "PointInTimeRecoverySpecification": {"PointInTimeRecoveryEnabled": True},
            },
        },
    )


def test_grant_callbacks_scopes_executors_to_the_orchestrator(tmp_path: Path) -> None:
    stack = _stack(tmp_path)
    worker = iam.Role(stack, "Worker", assumed_by=iam.AccountRootPrincipal())
    stack.grant_callbacks(worker)
    statement = next(
        st
        for res in Template.from_stack(stack).find_resources("AWS::IAM::Policy").values()
        if any(r.get("Ref", "").startswith("Worker") for r in res["Properties"].get("Roles", []))
        for st in res["Properties"]["PolicyDocument"]["Statement"]
        if st["Action"] == list(CALLBACK_ACTIONS)
    )
    function = (
        "arn:aws:lambda:us-east-1:111111111111:function:example-agent-dev-pipelines-orchestrator"
    )
    assert _render(statement["Resource"]) == [function, f"{function}:*"]


def test_artifact_bucket_is_private_encrypted_ssl_only_kept_and_aged_out(
    template: Template,
) -> None:
    template.has_resource(
        "AWS::S3::Bucket",
        {
            "DeletionPolicy": "Retain",
            "Properties": {
                "BucketName": "example-agent-dev-pipeline-artifacts-111111111111",
                "BucketEncryption": {
                    "ServerSideEncryptionConfiguration": [
                        {"ServerSideEncryptionByDefault": {"SSEAlgorithm": "AES256"}}
                    ]
                },
                "PublicAccessBlockConfiguration": {
                    "BlockPublicAcls": True,
                    "BlockPublicPolicy": True,
                    "IgnorePublicAcls": True,
                    "RestrictPublicBuckets": True,
                },
                "VersioningConfiguration": {"Status": "Enabled"},
                "LifecycleConfiguration": {
                    "Rules": [
                        {
                            "Id": "age-out-run-artifacts",
                            "Status": "Enabled",
                            "Transitions": [
                                {"StorageClass": "STANDARD_IA", "TransitionInDays": 30}
                            ],
                            "ExpirationInDays": 365,
                            "AbortIncompleteMultipartUpload": {"DaysAfterInitiation": 7},
                            "NoncurrentVersionTransitions": [
                                {"StorageClass": "STANDARD_IA", "TransitionInDays": 30}
                            ],
                            "NoncurrentVersionExpiration": {"NoncurrentDays": 365},
                        }
                    ]
                },
            },
        },
    )
    template.has_resource_properties(
        "AWS::S3::BucketPolicy",
        {
            "PolicyDocument": {
                "Statement": Match.array_with(
                    [
                        Match.object_like(
                            {
                                "Effect": "Deny",
                                "Condition": {"Bool": {"aws:SecureTransport": "false"}},
                            }
                        )
                    ]
                )
            }
        },
    )


def test_agent_token_secret_is_kept(template: Template) -> None:
    template.has_resource(
        "AWS::SecretsManager::Secret",
        {
            "DeletionPolicy": "Retain",
            "Properties": {"Name": "example-agent-dev-pipelines-agent-github-token"},
        },
    )


def _worker_statements(t: Template) -> dict[str, dict[str, Any]]:
    (policy,) = t.find_resources(
        "AWS::IAM::ManagedPolicy",
        {"Properties": {"ManagedPolicyName": "example-agent-dev-pipelines-worker"}},
    ).values()
    return {st["Sid"]: st for st in policy["Properties"]["PolicyDocument"]["Statement"]}


def _ref(t: Template, resource_type: str, props: dict[str, Any] | None = None) -> str:
    (logical_id,) = t.find_resources(resource_type, {"Properties": props or {}}).keys()
    return logical_id


def test_worker_policy_grants_exactly_what_the_worker_uses(template: Template) -> None:
    statements = _worker_statements(template)
    assert set(statements) == {
        "Callbacks",
        "DesktopJobs",
        "Artifacts",
        "GateReports",
        "Heartbeat",
        "RunRecord",
        "AgentToken",
    }
    assert statements["Callbacks"]["Action"] == list(CALLBACK_ACTIONS)
    function = (
        "arn:aws:lambda:us-east-1:111111111111:function:example-agent-dev-pipelines-orchestrator"
    )
    assert _render(statements["Callbacks"]["Resource"]) == [function, f"{function}:*"]
    queue = _ref(template, "AWS::SQS::Queue", {"QueueName": "example-agent-dev-pipelines-desktop"})
    assert statements["DesktopJobs"]["Action"] == [
        "sqs:ReceiveMessage",
        "sqs:DeleteMessage",
        "sqs:ChangeMessageVisibility",
    ]
    assert statements["DesktopJobs"]["Resource"] == {"Fn::GetAtt": [queue, "Arn"]}
    bucket = _ref(template, "AWS::S3::Bucket")
    assert statements["Artifacts"]["Action"] == ["s3:GetObject", "s3:PutObject"]
    assert statements["Artifacts"]["Resource"] == {
        "Fn::Join": ["", [{"Fn::GetAtt": [bucket, "Arn"]}, "/runs/*"]]
    }
    assert statements["Heartbeat"]["Action"] == "s3:PutObject"
    assert statements["Heartbeat"]["Resource"] == {
        "Fn::Join": ["", [{"Fn::GetAtt": [bucket, "Arn"]}, "/workers/*"]]
    }
    table = _ref(template, "AWS::DynamoDB::Table", {"TableName": "example-agent-dev-pipeline-runs"})
    assert statements["RunRecord"]["Action"] == "dynamodb:PutItem"
    assert statements["RunRecord"]["Resource"] == {"Fn::GetAtt": [table, "Arn"]}
    secret = _ref(
        template,
        "AWS::SecretsManager::Secret",
        {"Name": "example-agent-dev-pipelines-agent-github-token"},
    )
    assert statements["AgentToken"]["Action"] == "secretsmanager:GetSecretValue"
    assert statements["AgentToken"]["Resource"] == {"Ref": secret}


def test_worker_reads_runs_and_gates_and_writes_only_runs_and_its_heartbeat(
    template: Template,
) -> None:
    by_action: dict[str, set[str]] = {}
    for st in _worker_statements(template).values():
        actions = st["Action"] if isinstance(st["Action"], list) else [st["Action"]]
        resources = st["Resource"] if isinstance(st["Resource"], list) else [st["Resource"]]
        for action in actions:
            if action.startswith("s3:"):
                by_action.setdefault(action, set()).update(
                    r["Fn::Join"][1][-1] for r in resources
                )
    assert by_action == {
        "s3:GetObject": {"/runs/*", "/gates/*"},
        "s3:PutObject": {"/runs/*", "/workers/*"},
    }


def test_worker_policy_and_its_resources_are_outputs(template: Template) -> None:
    outputs = template.find_outputs("*")
    for name in ("WorkerPolicyArn", "ArtifactsBucketName", "AgentTokenSecretArn"):
        assert name in outputs


def _statements_of_role(t: Template, prefix: str) -> dict[str, dict[str, Any]]:
    out: dict[str, dict[str, Any]] = {}
    for res in t.find_resources("AWS::IAM::Policy").values():
        roles = [r.get("Ref", "") for r in res["Properties"].get("Roles", [])]
        if any(r.startswith(prefix) for r in roles):
            for st in res["Properties"]["PolicyDocument"]["Statement"]:
                actions = st["Action"] if isinstance(st["Action"], list) else [st["Action"]]
                out[st.get("Sid") or ",".join(sorted(actions))] = st
    return out


def _all_actions(statements: dict[str, dict[str, Any]]) -> set[str]:
    return {
        a
        for st in statements.values()
        for a in (st["Action"] if isinstance(st["Action"], list) else [st["Action"]])
    }


def test_callbacks_are_held_by_the_intake_function_and_relay_never_the_checks_runtime(
    template: Template,
) -> None:
    holders = [
        role.get("Ref", "")
        for res in template.find_resources("AWS::IAM::Policy").values()
        for st in res["Properties"]["PolicyDocument"]["Statement"]
        if st["Action"] == list(CALLBACK_ACTIONS)
        for role in res["Properties"].get("Roles", [])
    ]
    assert any(h.startswith("IntakeServiceRole") for h in holders), holders
    assert any(h.startswith("EdgesChecksRelay") for h in holders), holders
    assert not any(h.startswith("Checks") for h in holders), holders
    assert "ChecksRuntimeArn" in template.find_outputs("*")


def test_the_intake_function_holds_the_github_tokens_and_report_writes(template: Template) -> None:
    template.has_resource_properties(
        "AWS::Lambda::Function",
        {
            "FunctionName": "example-agent-dev-pipelines-intake",
            "PackageType": "Image",
            "Architectures": ["arm64"],
            "Timeout": 900,
        },
    )
    statements = _statements_of_role(template, "IntakeServiceRole")
    assert statements["ReadGitHubTokens"]["Action"] == "secretsmanager:GetSecretValue"
    assert statements["WriteReports"]["Action"] == "s3:PutObject"
    assert statements["WriteReports"]["Resource"]["Fn::Join"][1][-1] == "/gates/*"


def test_the_dispatcher_and_relay_hold_what_the_runtime_must_not(template: Template) -> None:
    dispatch = _statements_of_role(template, "EdgesChecksDispatch")
    assert dispatch["InvokeChecksRuntime"]["Action"] == "bedrock-agentcore:InvokeAgentRuntime"
    assert dispatch["FailUnreadableJobs"]["Action"] == "lambda:SendDurableExecutionCallbackFailure"
    assert {"scheduler:CreateSchedule", "iam:PassRole", "kms:GenerateMac"} <= _all_actions(dispatch)
    assert not any(a.startswith(("s3:", "secretsmanager:")) for a in _all_actions(dispatch))
    relay = _statements_of_role(template, "EdgesChecksRelay")
    assert _all_actions(relay) >= {*CALLBACK_ACTIONS, "kms:GenerateMac", "s3:PutObject"}
    assert relay["PresignReports"]["Resource"]["Fn::Join"][1][-1] == "/gates/*"
    assert not any(
        a.startswith(("secretsmanager:", "scheduler:", "bedrock")) for a in _all_actions(relay)
    )


@pytest.mark.parametrize(
    ("missing", "empty"),
    [
        ("checks_vpc_id", ""),
        ("checks_subnet_ids", []),
        ("agent_account", ""),
        ("owner_account", ""),
        ("github_secret_arn", ""),
        ("worker_trusted_principals", []),
    ],
)
def test_required_inputs(tmp_path: Path, missing: str, empty: object) -> None:
    with pytest.raises(ValueError, match=missing):
        _stack(tmp_path, **{missing: empty})


def _role(t: Template, name: str) -> dict[str, Any]:
    (role,) = t.find_resources("AWS::IAM::Role", {"Properties": {"RoleName": name}}).values()
    return role["Properties"]


def test_the_worker_role_is_assumed_from_the_desktop_and_holds_the_worker_policy(
    template: Template,
) -> None:
    role = _role(template, "example-agent-dev-pipelines-worker")
    (statement,) = role["AssumeRolePolicyDocument"]["Statement"]
    assert statement["Action"] == "sts:AssumeRole"
    assert statement["Principal"] == {"AWS": DESKTOP}
    assert role["MaxSessionDuration"] == 12 * 3600
    (policy,) = role["ManagedPolicyArns"]
    assert policy == {"Ref": _ref(template, "AWS::IAM::ManagedPolicy")}
    assert "Policies" not in role


def test_the_agent_bedrock_role_can_only_call_bedrock(template: Template) -> None:
    role = _role(template, "example-agent-dev-pipelines-agent-bedrock")
    (statement,) = role["AssumeRolePolicyDocument"]["Statement"]
    assert statement["Principal"] == {"AWS": DESKTOP}
    assert "ManagedPolicyArns" not in role
    actions = {
        action
        for policy in role["Policies"]
        for st in policy["PolicyDocument"]["Statement"]
        for action in (st["Action"] if isinstance(st["Action"], list) else [st["Action"]])
    }
    assert actions == {
        "bedrock:InvokeModel",
        "bedrock:InvokeModelWithResponseStream",
        "bedrock:GetInferenceProfile",
        "bedrock:ListInferenceProfiles",
    }


def test_the_role_arns_are_outputs(template: Template) -> None:
    outputs = template.to_json()["Outputs"]
    assert {"WorkerRoleArn", "AgentBedrockRoleArn"} <= set(outputs)


ORCHESTRATOR_ARN = (
    "arn:aws:lambda:us-east-1:111111111111:function:example-agent-dev-pipelines-orchestrator"
)


def _env_of(t: Template, function_name: str) -> dict[str, Any]:
    (fn,) = t.find_resources(
        "AWS::Lambda::Function", {"Properties": {"FunctionName": function_name}}
    ).values()
    return {k: _render(v) for k, v in fn["Properties"]["Environment"]["Variables"].items()}


def test_every_deploy_moves_the_live_alias_to_a_new_orchestrator_version(
    template: Template,
) -> None:
    (alias,) = template.find_resources("AWS::Lambda::Alias").values()
    assert alias["Properties"]["Name"] == "live"
    version_ref = alias["Properties"]["FunctionVersion"]["Fn::GetAtt"]
    assert version_ref[1] == "Version"
    (version,) = template.find_resources("AWS::Lambda::Version").values()
    assert version_ref[0] in template.to_json()["Resources"]
    assert version["Properties"]["FunctionName"]["Ref"].startswith("Orchestrator")
    # Executions in flight keep replaying on their version after the next deploy.
    assert version["DeletionPolicy"] == "Retain"
    assert version["UpdateReplacePolicy"] == "Retain"


def test_every_invoker_starts_runs_through_the_alias(template: Template) -> None:
    live = f"{ORCHESTRATOR_ARN}:live"
    # The orchestrator starts epic units through it, and the API and the trigger poller start
    # every other run through it: a durable function can't be invoked unqualified.
    assert (
        _env_of(template, "example-agent-dev-pipelines-orchestrator")[
            "PIPELINES_ORCHESTRATOR_ALIAS_ARN"
        ]
        == live
    )
    for fn in ("example-agent-dev-pipelines-api", "example-agent-dev-pipelines-triggers"):
        assert _env_of(template, fn)["PIPELINES_ORCHESTRATOR"] == live, fn
    starts = [
        st
        for res in template.find_resources("AWS::IAM::Policy").values()
        for st in res["Properties"]["PolicyDocument"]["Statement"]
        if st.get("Sid") == "StartAndReadRuns"
    ]
    assert len(starts) == 2
    for st in starts:
        assert live in [_render(r) for r in st["Resource"]]
