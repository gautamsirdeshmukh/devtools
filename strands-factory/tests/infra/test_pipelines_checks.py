"""The pipelines checks runtime: an Instances runtime with a workspace volume and a role scoped to
what code under test may hold (model invocation, artifact reads, report writes, its session TTL)."""

from __future__ import annotations

import json
import sys
from pathlib import Path
from typing import Any

import aws_cdk as cdk
import pytest
from aws_cdk.assertions import Template

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "infra"))
from stacks.common import Naming  # noqa: E402
from stacks.pipelines_checks import CHECKS_DOCKERFILE  # noqa: E402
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
SUBNETS = ["subnet-0123456789abcdef0", "subnet-0123456789abcdef1"]
GITHUB_SECRET = "arn:aws:secretsmanager:us-east-1:111111111111:secret:example-github-AbCdEf"


def _pipelines_dir(root: Path) -> Path:
    """A pipelines/ tree: the runner's crates, the orchestrator, and a build directory."""
    for rel in (
        "Cargo.toml",
        "Cargo.lock",
        "protocol/Cargo.toml",
        "protocol/src/lib.rs",
        "gates/Cargo.toml",
        "gates/src/main.rs",
        CHECKS_DOCKERFILE,
        "gates/configs/owner__repo.yaml",
        "orchestrator/src/main.rs",
        "target/release/gates",
        "notes.md",
    ):
        path = root / "pipelines" / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(rel)
    return root / "pipelines"


def _render(value: Any) -> Any:
    """``Fn::Join`` with the partition pseudo-parameter rendered as ``aws``."""
    if isinstance(value, list):
        return [_render(v) for v in value]
    if isinstance(value, dict) and "Fn::Join" in value:
        sep, parts = value["Fn::Join"]
        return sep.join("aws" if p == {"Ref": "AWS::Partition"} else p for p in parts)
    return value


def _stack(tmp_path: Path, app: cdk.App | None = None) -> PipelinesStack:
    (tmp_path / "code").mkdir(exist_ok=True)
    (tmp_path / "code" / "bootstrap").write_text("")
    return PipelinesStack(
        app or cdk.App(),
        "Pipelines",
        naming=_NAMING,
        code_asset_dir=str(tmp_path / "code"),
        pipelines_dir=str(_pipelines_dir(tmp_path)),
        checks_vpc_id="vpc-0123456789abcdef0",
        checks_subnet_ids=SUBNETS,
        edges=EDGES,
        agent_account="example-agent-account",
        owner_account="example-owner",
        github_secret_arn=GITHUB_SECRET,
        worker_trusted_principals=["arn:aws:iam::111111111111:role/Desktop"],
        env=_ENV,
    )


@pytest.fixture
def template(tmp_path: Path) -> Template:
    return Template.from_stack(_stack(tmp_path))


def _runtime(t: Template) -> dict[str, Any]:
    (runtime,) = t.find_resources("AWS::BedrockAgentCore::Runtime").values()
    return runtime["Properties"]


def _role_statements(t: Template, role_name: str) -> dict[str, dict[str, Any]]:
    (role_id,) = [
        rid
        for rid, r in t.find_resources("AWS::IAM::Role").items()
        if r["Properties"].get("RoleName") == role_name
    ]
    out: dict[str, dict[str, Any]] = {}
    for policy in t.find_resources("AWS::IAM::Policy").values():
        if {"Ref": role_id} in policy["Properties"]["Roles"]:
            for st in policy["Properties"]["PolicyDocument"]["Statement"]:
                actions = st["Action"] if isinstance(st["Action"], list) else [st["Action"]]
                out[st.get("Sid") or ",".join(sorted(actions))] = st
    return out


def _exec_statements(t: Template) -> dict[str, dict[str, Any]]:
    return _role_statements(t, "example-agent-dev-pipelines-checks-exec")


def test_capacity_provider_is_32_vcpu_graviton_with_a_persistent_workspace(
    template: Template,
) -> None:
    (provider,) = template.find_resources("AWS::BedrockAgentCore::CapacityProvider").values()
    ec2_config = provider["Properties"]["ComputeConfiguration"]["Ec2Configuration"]
    launch = ec2_config["LaunchTemplateSource"]["LaunchParameters"]
    assert provider["Properties"]["Name"] == "example_agent_dev_pipeline_checks"
    assert launch["OperatingSystem"] == "LINUX_ARM64"
    assert launch["InstanceRequirements"]["AllowedInstanceTypes"] == [
        "c7g.8xlarge",
        "c8g.8xlarge",
        "m7g.8xlarge",
    ]
    assert ec2_config["Volumes"] == [
        {
            "EbsConfiguration": {
                "Name": "workspace",
                "SizeGiB": 150,
                "VolumeType": "gp3",
                "Encrypted": True,
            }
        }
    ]
    assert ec2_config["RootVolume"] == {"FreeSpaceGiB": 50, "VolumeType": "gp3", "Encrypted": True}
    assert ec2_config["LifecycleConfiguration"] == {
        "IdleInstanceTimeout": 3600,
        "MaxLifetime": 1_209_600,
    }
    assert ec2_config["VpcConfiguration"]["Subnets"] == SUBNETS


def test_checks_instances_get_an_egress_only_security_group(template: Template) -> None:
    (group,) = template.find_resources("AWS::EC2::SecurityGroup").values()
    assert group["Properties"]["VpcId"] == "vpc-0123456789abcdef0"
    assert "SecurityGroupIngress" not in group["Properties"]
    assert group["Properties"]["SecurityGroupEgress"] == [
        {"IpProtocol": "-1", "CidrIp": "0.0.0.0/0"}
    ]


def test_runtime_runs_on_the_provider_with_the_workspace_mounted(template: Template) -> None:
    runtime = _runtime(template)
    assert runtime["AgentRuntimeName"] == "example_agent_dev_pipeline_checks"
    assert "NetworkConfiguration" not in runtime
    assert runtime["CapacityProviderConfiguration"]["CapacityProviderArn"]["Fn::GetAtt"][1] == "Arn"
    assert runtime["FilesystemConfigurations"] == [
        {"CapacityProviderVolume": {"VolumeName": "workspace", "MountPath": "/mnt/workspace"}}
    ]
    assert runtime["LifecycleConfiguration"] == {
        "IdleRuntimeSessionTimeout": 3600,
        "MaxLifetime": 1_209_600,
    }
    assert runtime["ProtocolConfiguration"] == "HTTP"


def test_runtime_environment_names_the_bucket_prefix_and_session_ttl(template: Template) -> None:
    env = _runtime(template)["EnvironmentVariables"]
    assert set(env) == {
        "AWS_REGION",
        "GATES_ARTIFACTS_BUCKET",
        "GATES_ARTIFACTS_PREFIX",
        "GATES_CAPACITY_PROVIDER_ID",
        "GATES_TTL_SCHEDULE_GROUP",
        "GATES_TTL_ROLE_ARN",
        "GATES_SESSION_TTL_SECONDS",
        "GATES_AGENT_ACCOUNT",
        "GATES_OWNER_ACCOUNT",
        "GATES_GITHUB_SECRET_ARN",
    }
    assert env["AWS_REGION"] == "us-east-1"
    assert env["GATES_AGENT_ACCOUNT"] == "example-agent-account"
    assert env["GATES_OWNER_ACCOUNT"] == "example-owner"
    assert env["GATES_GITHUB_SECRET_ARN"] == GITHUB_SECRET
    assert env["GATES_ARTIFACTS_PREFIX"] == "gates/"
    assert env["GATES_SESSION_TTL_SECONDS"] == "86400"
    assert env["GATES_ARTIFACTS_BUCKET"] == {
        "Ref": next(iter(template.find_resources("AWS::S3::Bucket")))
    }


def test_exec_role_holds_only_what_code_under_test_may_hold(template: Template) -> None:
    statements = _exec_statements(template)
    callbacks = ",".join(sorted(CALLBACK_ACTIONS))
    assert set(statements) - {callbacks} >= {
        "ReadArtifacts",
        "WriteReports",
        "BedrockInvoke",
        "ReadInferenceProfiles",
        "StsWhoami",
        "SessionTtlSchedules",
        "PassSessionTtlRole",
        "ReadGitHubTokens",
    }
    actions = {
        a
        for st in statements.values()
        for a in (st["Action"] if isinstance(st["Action"], list) else [st["Action"]])
    }
    # The L2 adds the image pull, log/metric/trace writes and workload identity tokens; nothing else.
    unexpected = {
        a
        for a in actions
        if not a.startswith(
            ("ecr:", "logs:", "xray:", "cloudwatch:", "bedrock-agentcore:GetWorkloadAccessToken")
        )
        and a
        not in {
            "s3:GetObject",
            "s3:PutObject",
            "bedrock:InvokeModel",
            "bedrock:InvokeModelWithResponseStream",
            "bedrock:Converse",
            "bedrock:ConverseStream",
            "bedrock:CountTokens",
            "bedrock:ListInferenceProfiles",
            "bedrock:GetInferenceProfile",
            "sts:GetCallerIdentity",
            "scheduler:CreateSchedule",
            "scheduler:UpdateSchedule",
            "scheduler:GetSchedule",
            "iam:PassRole",
            "secretsmanager:GetSecretValue",
            *CALLBACK_ACTIONS,
        }
    }
    assert unexpected == set()
    assert not any("*" in a for a in actions)
    assert statements["WriteReports"]["Action"] == "s3:PutObject"
    assert statements["WriteReports"]["Resource"]["Fn::Join"][1][-1] == "/gates/*"
    assert statements["ReadArtifacts"]["Action"] == "s3:GetObject"
    assert statements["ReadGitHubTokens"]["Action"] == "secretsmanager:GetSecretValue"
    assert statements["ReadGitHubTokens"]["Resource"] == GITHUB_SECRET
    assert statements["BedrockInvoke"]["Resource"][0] == "arn:aws:bedrock:*::foundation-model/*"
    assert statements["BedrockInvoke"]["Resource"][1] == (
        "arn:aws:bedrock:*:111111111111:inference-profile/*"
    )


def test_exec_role_may_schedule_only_its_session_ttl_and_pass_only_the_ttl_role(
    template: Template,
) -> None:
    statements = _exec_statements(template)
    schedules = statements["SessionTtlSchedules"]
    assert schedules["Action"] == [
        "scheduler:CreateSchedule",
        "scheduler:UpdateSchedule",
        "scheduler:GetSchedule",
    ]
    (group_id,) = template.find_resources("AWS::Scheduler::ScheduleGroup")
    joined = json.dumps(schedules["Resource"])
    assert "schedule/" in joined and group_id in joined
    passing = statements["PassSessionTtlRole"]
    assert passing["Action"] == "iam:PassRole"
    assert passing["Condition"] == {
        "StringEquals": {"iam:PassedToService": "scheduler.amazonaws.com"}
    }
    ttl_role_id = passing["Resource"]["Fn::GetAtt"][0]
    ttl_role = template.find_resources("AWS::IAM::Role")[ttl_role_id]
    assert ttl_role["Properties"]["RoleName"] == "example-agent-dev-pipeline-checks-ttl"


def test_ttl_role_may_only_delete_this_providers_sessions(template: Template) -> None:
    statements = _role_statements(template, "example-agent-dev-pipeline-checks-ttl")
    assert list(statements) == ["DeleteChecksSessions"]
    st = statements["DeleteChecksSessions"]
    assert st["Action"] == "bedrock-agentcore:DeleteCapacityProviderSession"
    (provider_id,) = template.find_resources("AWS::BedrockAgentCore::CapacityProvider")
    assert st["Resource"][0] == {"Fn::GetAtt": [provider_id, "Arn"]}
    template.has_resource_properties(
        "AWS::IAM::Role",
        {
            "RoleName": "example-agent-dev-pipeline-checks-ttl",
            "AssumeRolePolicyDocument": {
                "Statement": [
                    {
                        "Action": "sts:AssumeRole",
                        "Effect": "Allow",
                        "Principal": {"Service": "scheduler.amazonaws.com"},
                        "Condition": {"StringEquals": {"aws:SourceAccount": "111111111111"}},
                    }
                ]
            },
        },
    )


def test_exec_role_trusts_only_this_runtime_in_this_account(template: Template) -> None:
    template.has_resource_properties(
        "AWS::IAM::Role",
        {
            "RoleName": "example-agent-dev-pipelines-checks-exec",
            "AssumeRolePolicyDocument": {
                "Statement": [
                    {
                        "Action": "sts:AssumeRole",
                        "Effect": "Allow",
                        "Principal": {"Service": "bedrock-agentcore.amazonaws.com"},
                        "Condition": {
                            "StringEquals": {"aws:SourceAccount": "111111111111"},
                            "ArnLike": {
                                "aws:SourceArn": "arn:aws:bedrock-agentcore:us-east-1:111111111111:"
                                "runtime/example_agent_dev_pipeline_checks*"
                            },
                        },
                    }
                ]
            },
        },
    )


def test_checks_role_may_complete_only_the_orchestrators_callbacks(template: Template) -> None:
    st = _exec_statements(template)[",".join(sorted(CALLBACK_ACTIONS))]
    function = (
        "arn:aws:lambda:us-east-1:111111111111:function:example-agent-dev-pipelines-orchestrator"
    )
    assert _render(st["Resource"]) == [function, f"{function}:*"]


def test_image_asset_stages_only_the_runners_crates(tmp_path: Path) -> None:
    app = cdk.App(outdir=str(tmp_path / "out"))
    _stack(tmp_path, app)
    assembly = app.synth()
    manifest = json.loads(Path(assembly.directory, "Pipelines.assets.json").read_text())
    (image,) = manifest["dockerImages"].values()
    assert image["source"]["dockerFile"] == CHECKS_DOCKERFILE
    assert image["source"]["platform"] == "linux/arm64"
    staged = Path(assembly.directory, image["source"]["directory"])
    files = sorted(str(p.relative_to(staged)) for p in staged.rglob("*") if p.is_file())
    assert files == sorted(
        [
            "Cargo.lock",
            "Cargo.toml",
            CHECKS_DOCKERFILE,
            "gates/Cargo.toml",
            "gates/configs/owner__repo.yaml",
            "gates/src/main.rs",
            "protocol/Cargo.toml",
            "protocol/src/lib.rs",
        ]
    )
