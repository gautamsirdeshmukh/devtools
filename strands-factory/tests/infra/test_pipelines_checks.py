"""The pipelines checks runtime: an Instances runtime with a workspace volume and a role whose
credentials code under test may hold: model invocation and the signed relay, nothing else."""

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


RUNNER = "example_agent_dev_pipeline_checks"
EXEC = "example_agent_dev_pipeline_checks_exec"


def _runtime(t: Template, name: str = RUNNER) -> dict[str, Any]:
    (runtime,) = [
        r["Properties"]
        for r in t.find_resources("AWS::BedrockAgentCore::Runtime").values()
        if r["Properties"]["AgentRuntimeName"] == name
    ]
    return runtime


def _runtime_id(t: Template, name: str) -> str:
    (rid,) = [
        rid
        for rid, r in t.find_resources("AWS::BedrockAgentCore::Runtime").items()
        if r["Properties"]["AgentRuntimeName"] == name
    ]
    return rid


def _actions(statements: dict[str, dict[str, Any]]) -> set[str]:
    return {
        a
        for st in statements.values()
        for a in (st["Action"] if isinstance(st["Action"], list) else [st["Action"]])
    }


#: What the L2 adds to every runtime role: the image pull, log/metric/trace writes and workload
#: identity tokens.
_L2 = ("ecr:", "logs:", "xray:", "cloudwatch:", "bedrock-agentcore:GetWorkloadAccessToken")
_BEDROCK = {
    "bedrock:InvokeModel",
    "bedrock:InvokeModelWithResponseStream",
    "bedrock:Converse",
    "bedrock:ConverseStream",
    "bedrock:CountTokens",
    "bedrock:ListInferenceProfiles",
    "bedrock:GetInferenceProfile",
}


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


@pytest.mark.parametrize("name", [RUNNER, EXEC])
def test_both_runtimes_run_on_the_provider_with_a_workspace_mounted(
    template: Template, name: str
) -> None:
    runtime = _runtime(template, name)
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
    # The same image: one asset.
    assert runtime["AgentRuntimeArtifact"] == _runtime(template)["AgentRuntimeArtifact"]


def test_the_runner_names_only_the_relay_and_checks_exec(template: Template) -> None:
    env = _runtime(template)["EnvironmentVariables"]
    # No bucket, secret or schedule: the runner reaches none of them.
    assert env == {
        "AWS_REGION": "us-east-1",
        "GATES_RELAY_FUNCTION": "example-agent-dev-pipelines-checks-relay",
        "GATES_EXEC_RUNTIME_ARN": {"Fn::GetAtt": [_runtime_id(template, EXEC), "AgentRuntimeArn"]},
    }
    assert _runtime(template, EXEC)["EnvironmentVariables"] == {
        "AWS_REGION": "us-east-1",
        "GATES_EXEC_MODE": "1",
    }


def test_the_runner_role_holds_the_relay_and_checks_exec_commands_only(template: Template) -> None:
    statements = _exec_statements(template)
    actions = _actions(statements)
    unexpected = {a for a in actions if not a.startswith(_L2)} - {
        "lambda:InvokeFunction",
        "bedrock-agentcore:InvokeAgentRuntimeCommand",
        "sts:GetCallerIdentity",
    }
    assert unexpected == set()
    assert not any("*" in a for a in actions)
    # It runs no repository code, so not even model invocation; no callbacks, S3 or secrets.
    assert not actions & {*_BEDROCK, *CALLBACK_ACTIONS, "iam:PassRole"}
    assert _render(statements["InvokeChecksRelay"]["Resource"]) == (
        "arn:aws:lambda:us-east-1:111111111111:function:example-agent-dev-pipelines-checks-relay"
    )
    exec_arn = {"Fn::GetAtt": [_runtime_id(template, EXEC), "AgentRuntimeArn"]}
    assert statements["RunCommandsInChecksExec"]["Resource"] == [
        exec_arn,
        {"Fn::Join": ["", [exec_arn, "/*"]]},
    ]


def test_the_checks_exec_role_holds_model_invocation_only(template: Template) -> None:
    statements = _role_statements(template, "example-agent-dev-pipelines-checks-run")
    actions = _actions(statements)
    assert {a for a in actions if not a.startswith(_L2)} == {*_BEDROCK, "sts:GetCallerIdentity"}
    assert statements["BedrockInvoke"]["Resource"][0] == "arn:aws:bedrock:*::foundation-model/*"


def test_the_dispatcher_schedules_session_ttls_and_passes_only_the_ttl_role(
    template: Template,
) -> None:
    statements = {}
    for policy in template.find_resources("AWS::IAM::Policy").values():
        if any(
            r.get("Ref", "").startswith("EdgesChecksDispatch")
            for r in policy["Properties"]["Roles"]
        ):
            for st in policy["Properties"]["PolicyDocument"]["Statement"]:
                if st.get("Sid"):
                    statements[st["Sid"]] = st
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


@pytest.mark.parametrize(
    ("role", "runtime"),
    [
        ("example-agent-dev-pipelines-checks-exec", RUNNER),
        ("example-agent-dev-pipelines-checks-run", EXEC),
    ],
)
def test_each_role_trusts_only_its_runtime_in_this_account(
    template: Template, role: str, runtime: str
) -> None:
    template.has_resource_properties(
        "AWS::IAM::Role",
        {
            "RoleName": role,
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
                                f"runtime/{runtime}-*"
                            },
                        },
                    }
                ]
            },
        },
    )


def test_checks_role_may_complete_no_callback(template: Template) -> None:
    assert ",".join(sorted(CALLBACK_ACTIONS)) not in _exec_statements(template)


def test_image_asset_stages_only_the_runners_crates(tmp_path: Path) -> None:
    app = cdk.App(outdir=str(tmp_path / "out"))
    _stack(tmp_path, app)
    assembly = app.synth()
    manifest = json.loads(Path(assembly.directory, "Pipelines.assets.json").read_text())
    images = list(manifest["dockerImages"].values())
    # The checks runtime's image, and the intake function's (the same Dockerfile's intake stage).
    assert sorted(i["source"].get("dockerBuildTarget", "") for i in images) == ["", "intake"]
    image = next(i for i in images if "dockerBuildTarget" not in i["source"])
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
