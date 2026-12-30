"""The owner-assistant infrastructure: the Slack head's grants and the runtime's opt-in grants."""

from __future__ import annotations

import sys
from pathlib import Path
from typing import Any

import aws_cdk as cdk
import pytest
from aws_cdk.assertions import Template

if sys.version_info < (3, 11):
    pytest.skip("the CDK app reads uv.lock with tomllib", allow_module_level=True)

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "infra"))
from stacks.common import Naming  # noqa: E402
from stacks.runtime_iam_stack import RuntimeIamStack  # noqa: E402
from stacks.slack_stack import SlackPipelines, SlackStack  # noqa: E402

_ENV = cdk.Environment(account="111111111111", region="us-east-1")
_NAMING = Naming(name="example-agent", env="dev")
API_FN = "arn:aws:lambda:us-east-1:111111111111:function:example-agent-dev-pipelines-api"
API_URL = "https://abc123.lambda-url.us-east-1.on.aws/"


def _statements(t: Template) -> dict[str, dict[str, Any]]:
    return {
        st.get("Sid", ""): st
        for policy in t.find_resources("AWS::IAM::Policy").values()
        for st in policy["Properties"]["PolicyDocument"]["Statement"]
    }


def _slack(tmp_path: Path, pipelines: SlackPipelines | None) -> Template:
    stack = SlackStack(
        cdk.App(),
        "Slack",
        naming=_NAMING,
        runtime_arn="arn:aws:bedrock-agentcore:us-east-1:111111111111:runtime/x",
        slack_secret_arn="arn:aws:secretsmanager:us-east-1:111111111111:secret:s",
        poller_asset=str(tmp_path),
        pipelines=pipelines,
        env=_ENV,
    )
    return Template.from_stack(stack)


def test_the_slack_head_may_call_the_pipelines_api_and_queue_on_itself(tmp_path: Path) -> None:
    template = _slack(
        tmp_path,
        SlackPipelines(api_url=API_URL, api_function_arn=API_FN, owner_slack_user="U0OWNER1"),
    )
    statements = _statements(template)
    assert statements["PipelinesApi"]["Action"] == "lambda:InvokeFunctionUrl"
    assert statements["PipelinesApi"]["Resource"] == API_FN
    assert statements["PipelinesApi"]["Condition"] == {
        "StringEquals": {"lambda:FunctionUrlAuthType": "AWS_IAM"}
    }
    assert statements["QueueDecisions"]["Action"] == "lambda:InvokeFunction"
    fn = next(iter(template.find_resources("AWS::Lambda::Function").values()))
    env = fn["Properties"]["Environment"]["Variables"]
    assert env["PIPELINES_API_URL"] == API_URL and env["PIPELINES_OWNER_SLACK_USER"] == "U0OWNER1"
    # The kept screens: its own keys of the control table, nothing else there.
    assert env["PIPELINES_CONTROL_TABLE"] == "example-agent-dev-pipelines-control"
    kept = statements["PipelinesKeptScreens"]
    assert sorted(kept["Action"]) == ["dynamodb:GetItem", "dynamodb:PutItem"]
    assert kept["Resource"] == (
        "arn:aws:dynamodb:us-east-1:111111111111:table/example-agent-dev-pipelines-control"
    )
    assert kept["Condition"] == {
        "ForAllValues:StringLike": {"dynamodb:LeadingKeys": ["slack-view#*"]}
    }


def test_without_pipelines_the_slack_ingress_is_unchanged(tmp_path: Path) -> None:
    statements = _statements(_slack(tmp_path, None))
    assert "PipelinesApi" not in statements and "QueueDecisions" not in statements


@pytest.mark.parametrize(
    "kwargs",
    [
        {"api_url": "https://example.com", "api_function_arn": API_FN, "owner_slack_user": "U1"},
        {"api_url": API_URL, "api_function_arn": "nope", "owner_slack_user": "U1"},
        {"api_url": API_URL, "api_function_arn": API_FN, "owner_slack_user": "bob"},
    ],
)
def test_slack_pipelines_config_is_validated(kwargs: dict[str, str]) -> None:
    with pytest.raises(ValueError):
        SlackPipelines(**kwargs)


def test_the_runtimes_assistant_grants_are_opt_in_and_scoped() -> None:
    def build(**kw: Any) -> dict[str, dict[str, Any]]:
        stack = RuntimeIamStack(
            cdk.App(), "RuntimeIam", naming=_NAMING, exec_role_names=["agent-role"], env=_ENV, **kw
        )
        return _statements(Template.from_stack(stack))

    assert not {"PipelinesApi", "ImageModel", "RedeployRequest"} & set(build())
    granted = build(
        pipelines_api_function_arn=API_FN,
        image_model_arns=["arn:aws:bedrock:us-west-2::foundation-model/m"],
        redeploy_bucket="deploys-bucket",
    )
    assert granted["PipelinesApi"]["Resource"] == API_FN
    assert granted["ImageModel"]["Action"] == "bedrock:InvokeModel"
    assert (
        granted["RedeployRequest"]["Resource"] == "arn:aws:s3:::deploys-bucket/redeploys/requests/*"
    )
    assert granted["RedeployResult"]["Action"] == "s3:GetObject"
