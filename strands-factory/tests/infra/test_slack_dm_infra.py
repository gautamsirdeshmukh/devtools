"""Slack DM jobs' infrastructure: the schedules API and the scheduled invoker read the people
directory, read-only and only as far as they need; the agent runtime gets nothing of it; the
unsubscribe route sits behind the portal's authorizer like the other schedule routes."""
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
from stacks import scheduler_stack  # noqa: E402
from stacks.agent_runtime_stack import AgentRuntimeStack  # noqa: E402
from stacks.common import Naming  # noqa: E402
from stacks.dashboard_stack import DashboardStack  # noqa: E402
from stacks.runtime_iam_stack import RuntimeIamStack  # noqa: E402

_ENV = cdk.Environment(account="111111111111", region="us-west-2")
_NAMING = Naming(name="example-agent", env="preview")
_RUNTIME = "arn:aws:bedrock-agentcore:us-west-2:111111111111:runtime/agent-1"
_SECRET = "arn:aws:secretsmanager:us-west-2:111111111111:secret:example/config-AbCdEf"
_PEOPLE = "arn:aws:dynamodb:us-west-2:111111111111:table/example-agent-preview-people"


def _people_grants(t: Template, handler: str) -> set[tuple[tuple[str, ...], tuple[str, ...]]]:
    """Every (actions, resources) the function with ``handler`` holds on the people table."""
    ((_, fn),) = t.find_resources("AWS::Lambda::Function", {"Properties": {"Handler": handler}}).items()
    role = {"Ref": fn["Properties"]["Role"]["Fn::GetAtt"][0]}
    grants = set()
    for policy in t.find_resources("AWS::IAM::Policy").values():
        if role not in policy["Properties"]["Roles"]:
            continue
        for st in policy["Properties"]["PolicyDocument"]["Statement"]:
            resources = st["Resource"] if isinstance(st["Resource"], list) else [st["Resource"]]
            if any(isinstance(r, str) and r.startswith(_PEOPLE) for r in resources):
                actions = st["Action"] if isinstance(st["Action"], list) else [st["Action"]]
                grants.add((tuple(sorted(actions)), tuple(resources)))
    return grants


@pytest.fixture(scope="module")
def dashboard() -> Template:
    return Template.from_stack(DashboardStack(cdk.App(), "Dashboard", naming=_NAMING, runtime_arn=_RUNTIME, env=_ENV))


def test_the_schedules_api_reads_recipients_and_the_callers_row(dashboard: Template):
    assert _people_grants(dashboard, "strandly.ops.lambdas.schedules_api.handler.lambda_handler") == {
        (("dynamodb:Query",), (f"{_PEOPLE}/index/by_github",)),
        (("dynamodb:Query",), (f"{_PEOPLE}/index/by_cognito",)),
        (("dynamodb:GetItem", "dynamodb:Scan"), (_PEOPLE,)),
    }


def test_unsubscribe_is_routed_like_the_other_schedule_actions(dashboard: Template):
    routes = {r["Properties"]["RouteKey"]: r["Properties"]
              for r in dashboard.find_resources("AWS::ApiGatewayV2::Route").values()}
    unsubscribe, pause = routes["POST /api/schedules/{id}/unsubscribe"], routes["POST /api/schedules/{id}/pause"]
    keys = ("AuthorizationType", "AuthorizerId", "AuthorizationScopes", "Target")
    assert {k: unsubscribe[k] for k in keys} == {k: pause[k] for k in keys}
    assert unsubscribe["AuthorizationType"] == "JWT" and unsubscribe["AuthorizationScopes"] == ["openid"]


def test_the_invoker_reads_each_recipient_and_no_more(tmp_path_factory: pytest.TempPathFactory):
    layer = tmp_path_factory.mktemp("monty-layer")
    with pytest.MonkeyPatch.context() as mp:  # no wheel download at test time
        mp.setattr(scheduler_stack, "monty_layer_dir", lambda: (layer, "0" * 64))
        stack = scheduler_stack.SchedulerStack(
            cdk.App(), "Scheduler", naming=_NAMING, runtime_arn=_RUNTIME, secret_arn=_SECRET,
            poller_asset=str(tmp_path_factory.mktemp("poller")), env=_ENV,
        )
    t = Template.from_stack(stack)
    handler = "strandly.ops.lambdas.scheduled.invoker.lambda_handler"
    assert _people_grants(t, handler) == {
        (("dynamodb:GetItem",), (_PEOPLE,)),
        (("dynamodb:Query",), (f"{_PEOPLE}/index/by_cognito",)),
    }
    ((_, fn),) = t.find_resources("AWS::Lambda::Function", {"Properties": {"Handler": handler}}).items()
    assert fn["Properties"]["Environment"]["Variables"]["STRANDLY_PEOPLE_TABLE"] == "example-agent-preview-people"


def test_the_agent_runtime_never_gets_the_people_table(tmp_path: Path):
    iam: dict[str, Any] = Template.from_stack(
        RuntimeIamStack(cdk.App(), "RuntimeIam", naming=_NAMING, exec_role_names=["agent-role"], env=_ENV)
    ).to_json()
    assert "people" not in str(iam)
    (tmp_path / "main.py").write_text("app = None\n")
    agent = AgentRuntimeStack(
        cdk.App(), "Agent", naming=_NAMING, code_asset_dir=str(tmp_path), secret_arn=_SECRET,
        memory_id="mem-1", sandbox_runtime_arn=_RUNTIME, sandbox_capacity_provider_id="cp-1",
        sandbox_ttl_schedule_group="ttl", sandbox_ttl_role_arn="arn:aws:iam::111111111111:role/ttl",
        env=_ENV,
    )
    assert "example-agent-preview-people" not in str(Template.from_stack(agent).to_json())
