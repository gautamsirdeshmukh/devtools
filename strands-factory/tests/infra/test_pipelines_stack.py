"""PipelinesStack: a durable orchestrator, the checks runtime, a desktop job queue with a DLQ, a kept
run table and an artifacts bucket."""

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
from stacks.pipelines_stack import CALLBACK_ACTIONS, PipelinesStack  # noqa: E402

_ENV = cdk.Environment(account="111111111111", region="us-east-1")
_NAMING = Naming(name="example-agent", env="dev")
HARNESS = "arn:aws:bedrock-agentcore:us-east-1:111111111111:runtime/example_agent_dev_agent-EfGh"


def _render(value: Any) -> Any:
    """``Fn::Join`` with the partition pseudo-parameter rendered as ``aws``."""
    if isinstance(value, list):
        return [_render(v) for v in value]
    if isinstance(value, dict) and "Fn::Join" in value:
        sep, parts = value["Fn::Join"]
        return sep.join("aws" if p == {"Ref": "AWS::Partition"} else p for p in parts)
    return value


def _stack(tmp_path: Path, **kwargs: Any) -> PipelinesStack:
    (tmp_path / "bootstrap").write_text("")
    pipelines = tmp_path / "pipelines"
    (pipelines / "gates").mkdir(parents=True, exist_ok=True)
    (pipelines / "gates" / "Dockerfile").write_text("FROM scratch\n")
    args: dict[str, Any] = {
        "naming": _NAMING,
        "code_asset_dir": str(tmp_path),
        "pipelines_dir": str(pipelines),
        "checks_vpc_id": "vpc-0123456789abcdef0",
        "checks_subnet_ids": ["subnet-0123456789abcdef0"],
        "harness_runtime_arn": HARNESS,
        "agent_account": "example-agent-account",
        "owner_account": "example-owner",
        "github_secret_arn": "arn:aws:secretsmanager:us-east-1:111111111111:secret:example-AbCdEf",
        "env": _ENV,
        **kwargs,
    }
    return PipelinesStack(cdk.App(), "Pipelines", **args)


@pytest.fixture
def template(tmp_path: Path) -> Template:
    return Template.from_stack(_stack(tmp_path))


def _checks_runtime_id(t: Template) -> str:
    (runtime_id,) = t.find_resources("AWS::BedrockAgentCore::Runtime")
    return runtime_id


def _bucket_id(t: Template) -> str:
    (bucket_id,) = t.find_resources("AWS::S3::Bucket")
    return bucket_id


def _orchestrator_statements(t: Template) -> dict[str, dict[str, Any]]:
    (function,) = [
        fn
        for fn in t.find_resources("AWS::Lambda::Function").values()
        if fn["Properties"].get("FunctionName") == "example-agent-dev-pipelines-orchestrator"
    ]
    role_ref = {"Ref": function["Properties"]["Role"]["Fn::GetAtt"][0]}
    out: dict[str, dict[str, Any]] = {}
    for res in t.find_resources("AWS::IAM::Policy").values():
        if role_ref not in res["Properties"]["Roles"]:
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
                    "PIPELINES_SANDBOX_RUNTIME_ARN": {
                        "Fn::GetAtt": [_checks_runtime_id(template), "AgentRuntimeArn"]
                    },
                    "PIPELINES_HARNESS_RUNTIME_ARN": HARNESS,
                    "PIPELINES_ARTIFACTS_BUCKET": {"Ref": _bucket_id(template)},
                }
            },
        },
    )


def test_orchestrator_may_checkpoint_itself_and_invoke_only_its_two_runtimes(
    template: Template,
) -> None:
    statements = _orchestrator_statements(template)
    assert statements["DurableExecution"]["Action"] == [
        "lambda:CheckpointDurableExecution",
        "lambda:GetDurableExecutionState",
    ]
    function = (
        "arn:aws:lambda:us-east-1:111111111111:function:example-agent-dev-pipelines-orchestrator"
    )
    assert _render(statements["DurableExecution"]["Resource"]) == [function, f"{function}:*"]
    assert statements["InvokeExecutors"]["Action"] == "bedrock-agentcore:InvokeAgentRuntime"
    checks = {"Fn::GetAtt": [_checks_runtime_id(template), "AgentRuntimeArn"]}
    assert statements["InvokeExecutors"]["Resource"] == [
        checks,
        {"Fn::Join": ["", [checks, "/*"]]},
        HARNESS,
        f"{HARNESS}/*",
    ]


def test_orchestrator_reads_artifacts_but_cannot_write_them(template: Template) -> None:
    statements = _orchestrator_statements(template)
    assert statements["ReadArtifacts"]["Action"] == "s3:GetObject"
    assert statements["ReadArtifacts"]["Resource"]["Fn::Join"][1][0] == {
        "Fn::GetAtt": [_bucket_id(template), "Arn"]
    }
    s3_actions = {
        action
        for st in statements.values()
        for action in (st["Action"] if isinstance(st["Action"], list) else [st["Action"]])
        if action.startswith("s3:")
    }
    assert s3_actions == {"s3:GetObject"}


def test_artifacts_bucket_is_private_encrypted_tls_only_and_kept(template: Template) -> None:
    template.has_resource(
        "AWS::S3::Bucket",
        {
            "DeletionPolicy": "Retain",
            "Properties": {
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
                "OwnershipControls": {"Rules": [{"ObjectOwnership": "BucketOwnerEnforced"}]},
            },
        },
    )
    (policy,) = template.find_resources("AWS::S3::BucketPolicy").values()
    (deny,) = policy["Properties"]["PolicyDocument"]["Statement"]
    assert deny["Effect"] == "Deny"
    assert deny["Condition"] == {"Bool": {"aws:SecureTransport": "false"}}


def test_orchestrator_writes_run_events_but_cannot_read_or_delete_them(template: Template) -> None:
    dynamo_actions = {
        action
        for st in _orchestrator_statements(template).values()
        for action in (st["Action"] if isinstance(st["Action"], list) else [st["Action"]])
        if action.startswith("dynamodb:")
    }
    assert dynamo_actions == {"dynamodb:PutItem"}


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
        for st in res["Properties"]["PolicyDocument"]["Statement"]
        if st["Action"] == list(CALLBACK_ACTIONS)
    )
    function = (
        "arn:aws:lambda:us-east-1:111111111111:function:example-agent-dev-pipelines-orchestrator"
    )
    assert _render(statement["Resource"]) == [function, f"{function}:*"]


@pytest.mark.parametrize(
    ("missing", "empty"),
    [
        ("checks_vpc_id", ""),
        ("checks_subnet_ids", []),
        ("harness_runtime_arn", ""),
        ("agent_account", ""),
        ("owner_account", ""),
        ("github_secret_arn", ""),
    ],
)
def test_required_inputs(tmp_path: Path, missing: str, empty: object) -> None:
    with pytest.raises(ValueError, match=missing):
        _stack(tmp_path, **{missing: empty})
