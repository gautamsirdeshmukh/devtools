"""PipelinesStack: a durable orchestrator, a desktop job queue with a DLQ, and a kept run table."""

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
SANDBOX = "arn:aws:bedrock-agentcore:us-east-1:111111111111:runtime/example_agent_dev_sandbox-AbCd"
HARNESS = "arn:aws:bedrock-agentcore:us-east-1:111111111111:runtime/example_agent_dev_agent-EfGh"


def _stack(tmp_path: Path, **kwargs: Any) -> PipelinesStack:
    (tmp_path / "bootstrap").write_text("")
    args: dict[str, Any] = {
        "naming": _NAMING,
        "code_asset_dir": str(tmp_path),
        "sandbox_runtime_arn": SANDBOX,
        "harness_runtime_arn": HARNESS,
        "env": _ENV,
        **kwargs,
    }
    return PipelinesStack(cdk.App(), "Pipelines", **args)


@pytest.fixture
def template(tmp_path: Path) -> Template:
    return Template.from_stack(_stack(tmp_path))


def _orchestrator_statements(t: Template) -> dict[str, dict[str, Any]]:
    out: dict[str, dict[str, Any]] = {}
    for res in t.find_resources("AWS::IAM::Policy").values():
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
                    "PIPELINES_SANDBOX_RUNTIME_ARN": SANDBOX,
                    "PIPELINES_HARNESS_RUNTIME_ARN": HARNESS,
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
    assert statements["InvokeExecutors"]["Action"] == "bedrock-agentcore:InvokeAgentRuntime"
    assert statements["InvokeExecutors"]["Resource"] == [
        SANDBOX,
        f"{SANDBOX}/*",
        HARNESS,
        f"{HARNESS}/*",
    ]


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


def test_orchestrator_writes_run_events_and_packets_but_cannot_read_run_events(
    template: Template,
) -> None:
    assert _dynamo_actions_by_table(template) == {
        "example-agent-dev-pipeline-runs": {"dynamodb:PutItem"},
        # A packet's conditional put, and the read that tells its own retried write apart.
        "example-agent-dev-pipelines-control": {"dynamodb:PutItem", "dynamodb:GetItem"},
    }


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
        for st in res["Properties"]["PolicyDocument"]["Statement"]
        if st["Action"] == list(CALLBACK_ACTIONS)
    )
    assert len(statement["Resource"]) == 2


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
        "RunRecord",
        "AskHarnessRoles",
        "AgentToken",
    }
    orchestrator = _ref(
        template,
        "AWS::Lambda::Function",
        {"FunctionName": "example-agent-dev-pipelines-orchestrator"},
    )
    assert statements["Callbacks"]["Action"] == list(CALLBACK_ACTIONS)
    assert statements["Callbacks"]["Resource"] == [
        {"Fn::GetAtt": [orchestrator, "Arn"]},
        {"Fn::Join": ["", [{"Fn::GetAtt": [orchestrator, "Arn"]}, ":*"]]},
    ]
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
    table = _ref(template, "AWS::DynamoDB::Table", {"TableName": "example-agent-dev-pipeline-runs"})
    assert statements["RunRecord"]["Action"] == "dynamodb:PutItem"
    assert statements["RunRecord"]["Resource"] == {"Fn::GetAtt": [table, "Arn"]}
    assert statements["AskHarnessRoles"]["Action"] == "bedrock-agentcore:InvokeAgentRuntime"
    assert statements["AskHarnessRoles"]["Resource"] == [HARNESS, f"{HARNESS}/*"]
    secret = _ref(
        template,
        "AWS::SecretsManager::Secret",
        {"Name": "example-agent-dev-pipelines-agent-github-token"},
    )
    assert statements["AgentToken"]["Action"] == "secretsmanager:GetSecretValue"
    assert statements["AgentToken"]["Resource"] == {"Ref": secret}


def test_worker_policy_and_its_resources_are_outputs(template: Template) -> None:
    outputs = template.find_outputs("*")
    for name in ("WorkerPolicyArn", "ArtifactsBucketName", "AgentTokenSecretArn"):
        assert name in outputs


@pytest.mark.parametrize("missing", ["sandbox_runtime_arn", "harness_runtime_arn"])
def test_required_runtime_arns(tmp_path: Path, missing: str) -> None:
    with pytest.raises(ValueError, match=missing):
        _stack(tmp_path, **{missing: ""})
