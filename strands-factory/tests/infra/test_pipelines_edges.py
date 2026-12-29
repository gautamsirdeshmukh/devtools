"""The pipelines edges: an IAM-only API, owner-only publishing, delivery, triggers and the portal."""

from __future__ import annotations

import sys
from dataclasses import replace
from pathlib import Path
from typing import Any

import aws_cdk as cdk
import pytest
from aws_cdk.assertions import Match, Template

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "infra"))
from stacks.common import Naming  # noqa: E402
from stacks.dashboard_stack import DashboardStack  # noqa: E402
from stacks.pipelines_edges import PipelinesEdges  # noqa: E402
from stacks.pipelines_stack import PipelinesStack  # noqa: E402

_ENV = cdk.Environment(account="111111111111", region="us-east-1")
_NAMING = Naming(name="example-agent", env="dev")
AGENT = "arn:aws:iam::111111111111:role/HeadRuntimeRole"
RELAY = "arn:aws:iam::111111111111:role/HeadRelayRole"
OWNER = "arn:aws:iam::111111111111:role/OwnerDesktop"
RELAY_FN = "arn:aws:lambda:us-west-2:111111111111:function:head-slack"
EDGES = PipelinesEdges(
    repos=("acme/widgets",),
    publish_repos=("acme/widgets", "owner1/widgets"),
    owner_github="Owner1",
    owner_slack_user="U0OWNER1",
    relay_function_arn=RELAY_FN,
    agent_principals=(AGENT,),
    relay_principals=(RELAY,),
    owner_principals=(OWNER,),
    portal_url="https://portal.example.com",
)


def _pipelines_dir(tmp_path: Path) -> Path:
    pipelines = tmp_path / "pipelines"
    (pipelines / "gates").mkdir(parents=True, exist_ok=True)
    (pipelines / "gates" / "Dockerfile").write_text("FROM scratch\n")
    return pipelines


def _stack(tmp_path: Path, edges: PipelinesEdges = EDGES) -> PipelinesStack:
    (tmp_path / "bootstrap").write_text("")
    return PipelinesStack(
        cdk.App(),
        "Pipelines",
        naming=_NAMING,
        code_asset_dir=str(tmp_path),
        edges=edges,
        pipelines_dir=str(_pipelines_dir(tmp_path)),
        checks_vpc_id="vpc-0123456789abcdef0",
        checks_subnet_ids=["subnet-0123456789abcdef0"],
        agent_account="example-agent-account",
        owner_account="example-owner",
        github_secret_arn="arn:aws:secretsmanager:us-east-1:111111111111:secret:example-AbCdEf",
        worker_trusted_principals=["arn:aws:iam::111111111111:role/Desktop"],
        env=_ENV,
    )


@pytest.fixture(scope="module")
def template(tmp_path_factory: pytest.TempPathFactory) -> Template:
    return Template.from_stack(_stack(tmp_path_factory.mktemp("edges")))


def _function(t: Template, name: str) -> tuple[str, dict[str, Any]]:
    for logical, res in t.find_resources("AWS::Lambda::Function").items():
        if res["Properties"].get("FunctionName") == name:
            return logical, res["Properties"]
    raise AssertionError(f"no function {name}")


def _statements_of_role(t: Template, role: str) -> list[dict[str, Any]]:
    return [
        st
        for res in t.find_resources("AWS::IAM::Policy").values()
        if {"Ref": role} in res["Properties"]["Roles"]
        for st in res["Properties"]["PolicyDocument"]["Statement"]
    ]


def _role_statements(t: Template, function: str) -> list[dict[str, Any]]:
    return _statements_of_role(t, _function(t, function)[1]["Role"]["Fn::GetAtt"][0])


def _actions(statements: list[dict[str, Any]]) -> set[str]:
    return {
        a
        for st in statements
        for a in (st["Action"] if isinstance(st["Action"], list) else [st["Action"]])
    }


def _secret(t: Template, name: str) -> str:
    return next(
        iter(t.find_resources("AWS::SecretsManager::Secret", {"Properties": {"Name": name}}))
    )


def test_the_api_is_an_iam_only_function_url_open_to_the_configured_principals_alone(
    template: Template,
) -> None:
    api, _ = _function(template, "example-agent-dev-pipelines-api")
    template.has_resource_properties(
        "AWS::Lambda::Url",
        {"AuthType": "AWS_IAM", "TargetFunctionArn": {"Fn::GetAtt": [api, "Arn"]}},
    )
    grants = [
        res["Properties"]
        for res in template.find_resources("AWS::Lambda::Permission").values()
        if res["Properties"]["FunctionName"] == {"Fn::GetAtt": [api, "Arn"]}
    ]
    assert sorted((g["Principal"], g["Action"]) for g in grants) == sorted(
        (p, a)
        for p in (AGENT, RELAY, OWNER)
        for a in ("lambda:InvokeFunctionUrl", "lambda:InvokeFunction")
    )
    for grant in grants:
        if grant["Action"] == "lambda:InvokeFunction":
            assert grant["InvokedViaFunctionUrl"] is True
        else:
            assert grant["FunctionUrlAuthType"] == "AWS_IAM"


def test_the_api_knows_each_principal_by_role_and_the_owner(template: Template) -> None:
    _, props = _function(template, "example-agent-dev-pipelines-api")
    env = props["Environment"]["Variables"]
    assert props["Handler"] == "strandly.ops.pipelines.api.iam_handler"
    assert env["PIPELINES_AGENT_PRINCIPALS"] == AGENT
    assert env["PIPELINES_RELAY_PRINCIPALS"] == RELAY
    assert env["PIPELINES_OWNER_PRINCIPALS"] == OWNER
    assert env["PIPELINES_OWNER_SLACK_USER"] == "U0OWNER1"
    # The alias, never the bare function: a durable function can't be invoked unqualified.
    assert env["PIPELINES_ORCHESTRATOR"] == {
        "Fn::Join": [
            "",
            [
                "arn:",
                {"Ref": "AWS::Partition"},
                ":lambda:us-east-1:111111111111:function:example-agent-dev-pipelines-orchestrator:live",
            ],
        ]
    }
    assert env["PIPELINES_PORTAL_URL"] == "https://portal.example.com"


def test_only_the_api_can_mint_or_verify_decision_tokens(template: Template) -> None:
    template.has_resource_properties(
        "AWS::KMS::Key", {"KeySpec": "HMAC_256", "KeyUsage": "GENERATE_VERIFY_MAC"}
    )
    mac = {"kms:GenerateMac", "kms:VerifyMac"}
    assert mac <= _actions(_role_statements(template, "example-agent-dev-pipelines-api"))
    for name in ("delivery", "publish", "triggers", "orchestrator"):
        actions = _actions(_role_statements(template, f"example-agent-dev-pipelines-{name}"))
        assert not actions & mac, name


def test_the_publish_token_is_readable_by_the_publish_executor_only(template: Template) -> None:
    secret = _secret(template, "example-agent-dev/pipelines/publish-token")
    _, props = _function(template, "example-agent-dev-pipelines-publish")
    role = props["Role"]["Fn::GetAtt"][0]
    template.has_resource_properties(
        "AWS::SecretsManager::ResourcePolicy",
        {
            "SecretId": {"Ref": secret},
            "ResourcePolicy": {
                "Statement": [
                    {
                        "Sid": "OnlyThePublishExecutor",
                        "Effect": "Deny",
                        "Principal": {"AWS": "*"},
                        "Action": "secretsmanager:GetSecretValue",
                        "Resource": "*",
                        "Condition": {
                            "StringNotEquals": {"aws:PrincipalArn": {"Fn::GetAtt": [role, "Arn"]}}
                        },
                    }
                ]
            },
        },
    )
    readers = [
        name
        for name in ("api", "delivery", "publish", "triggers", "orchestrator")
        for st in _role_statements(template, f"example-agent-dev-pipelines-{name}")
        if "secretsmanager:GetSecretValue" in _actions([st]) and st["Resource"] == {"Ref": secret}
    ]
    assert readers == ["publish"]


def test_the_orchestrator_alone_invokes_the_publish_executor_which_only_answers_callbacks(
    template: Template,
) -> None:
    publish, _ = _function(template, "example-agent-dev-pipelines-publish")
    orchestrator = _role_statements(template, "example-agent-dev-pipelines-orchestrator")
    assert any(
        "lambda:InvokeFunction" in _actions([st])
        and {"Fn::GetAtt": [publish, "Arn"]}
        in (st["Resource"] if isinstance(st["Resource"], list) else [st["Resource"]])
        for st in orchestrator
    )
    lambda_actions = {
        a
        for a in _actions(_role_statements(template, "example-agent-dev-pipelines-publish"))
        if a.startswith("lambda:")
    }
    assert lambda_actions == {
        "lambda:SendDurableExecutionCallbackSuccess",
        "lambda:SendDurableExecutionCallbackHeartbeat",
    }
    assert not [
        res
        for res in template.find_resources("AWS::Lambda::Permission").values()
        if res["Properties"]["FunctionName"] == {"Fn::GetAtt": [publish, "Arn"]}
    ]


def test_delivery_follows_new_and_replaced_packets_notices_and_digests_and_may_invoke_only_the_slack_head(
    template: Template,
) -> None:
    delivery, _ = _function(template, "example-agent-dev-pipelines-delivery")
    template.has_resource_properties(
        "AWS::Lambda::EventSourceMapping",
        {
            "FunctionName": {"Ref": delivery},
            "FunctionResponseTypes": ["ReportBatchItemFailures"],
            "FilterCriteria": {
                "Filters": [
                    {
                        "Pattern": '{"eventName":["INSERT"],"dynamodb":{"NewImage":{"sk":{"S":[{"prefix":"packet#"}]}}}}'
                    },
                    {
                        "Pattern": '{"eventName":["MODIFY"],"dynamodb":{"NewImage":{"sk":{"S":[{"prefix":"packet#"}]},"state":{"S":["awaiting"]},"revision":{"N":[{"exists":true}]}}}}'
                    },
                    {
                        "Pattern": '{"eventName":["INSERT"],"dynamodb":{"NewImage":{"sk":{"S":[{"prefix":"notice#"}]}}}}'
                    },
                    {
                        "Pattern": '{"eventName":["INSERT","MODIFY"],"dynamodb":{"NewImage":{"sk":{"S":["digest"]}}}}'
                    },
                ]
            },
            "DestinationConfig": {"OnFailure": {"Destination": Match.any_value()}},
        },
    )
    statements = _role_statements(template, "example-agent-dev-pipelines-delivery")
    invokes = [st for st in statements if "lambda:InvokeFunction" in _actions([st])]
    assert [st["Resource"] for st in invokes] == [RELAY_FN]


def test_triggers_poll_every_two_minutes_with_the_read_token(template: Template) -> None:
    poller, props = _function(template, "example-agent-dev-pipelines-triggers")
    template.has_resource_properties(
        "AWS::Scheduler::Schedule",
        {
            "ScheduleExpression": "rate(2 minutes)",
            "Target": Match.object_like({"Arn": {"Fn::GetAtt": [poller, "Arn"]}}),
        },
    )
    read = _secret(template, "example-agent-dev/pipelines/read-token")
    env = props["Environment"]["Variables"]
    assert env["PIPELINES_READ_TOKEN_SECRET"] == {"Ref": read}
    assert env["PIPELINES_REPOS"] == "acme/widgets"
    assert env["PIPELINES_OWNER_GITHUB"] == "owner1"


def test_the_worker_check_runs_every_five_minutes_and_may_only_read_and_notify(
    template: Template,
) -> None:
    check, props = _function(template, "example-agent-dev-pipelines-worker-check")
    template.has_resource_properties(
        "AWS::Scheduler::Schedule",
        {
            "ScheduleExpression": "rate(5 minutes)",
            "Target": Match.object_like({"Arn": {"Fn::GetAtt": [check, "Arn"]}}),
        },
    )
    env = props["Environment"]["Variables"]
    assert env["PIPELINES_WORKER_ID"] == "desktop"
    assert env["PIPELINES_RELAY_FUNCTION"] == RELAY_FN
    assert set(env) == {
        "PIPELINES_CONTROL_TABLE",
        "PIPELINES_ARTIFACTS_BUCKET",
        "PIPELINES_DESKTOP_QUEUE_NAME",
        "PIPELINES_WORKER_ID",
        "PIPELINES_RELAY_FUNCTION",
        "STRANDLY_METRICS_NAMESPACE",
        # The stall check explains every run still going.
        "PIPELINES_RUN_TABLE",
        "PIPELINES_ORCHESTRATOR",
        "PIPELINES_DESKTOP_QUEUE_URL",
    }
    assert env["STRANDLY_METRICS_NAMESPACE"].endswith("/Pipelines")
    statements = _role_statements(template, "example-agent-dev-pipelines-worker-check")
    assert _actions(statements) == {
        "dynamodb:GetItem",
        "dynamodb:PutItem",
        # A stall alert is recorded on the run (`stall_alerted_at`), and runs are listed by kind.
        "dynamodb:UpdateItem",
        "dynamodb:Query",
        "sqs:GetQueueAttributes",
        "lambda:ListDurableExecutionsByFunction",
        "s3:GetObject",
        "s3:ListBucket",
        "cloudwatch:GetMetricData",
        "lambda:InvokeFunction",
    }
    (read,) = [st for st in statements if st["Action"] == "s3:GetObject"]
    assert read["Resource"]["Fn::Join"][1][1] == "/workers/*"
    # Listing only the heartbeat prefix, so a missing heartbeat is a 404 rather than a 403.
    (listing,) = [st for st in statements if st["Action"] == "s3:ListBucket"]
    assert listing["Condition"] == {"StringLike": {"s3:prefix": ["workers/*"]}}
    (invoke,) = [st for st in statements if st["Action"] == "lambda:InvokeFunction"]
    assert invoke["Resource"] == RELAY_FN


def test_the_control_table_is_kept_streams_new_images_and_lists_by_kind(
    template: Template,
) -> None:
    template.has_resource(
        "AWS::DynamoDB::Table",
        {
            "DeletionPolicy": "Retain",
            "Properties": Match.object_like(
                {
                    "TableName": "example-agent-dev-pipelines-control",
                    "KeySchema": [
                        {"AttributeName": "pk", "KeyType": "HASH"},
                        {"AttributeName": "sk", "KeyType": "RANGE"},
                    ],
                    "StreamSpecification": {"StreamViewType": "NEW_IMAGE"},
                    "GlobalSecondaryIndexes": [
                        Match.object_like(
                            {
                                "IndexName": "by_kind",
                                "KeySchema": [
                                    {"AttributeName": "kind", "KeyType": "HASH"},
                                    {"AttributeName": "created_at", "KeyType": "RANGE"},
                                ],
                            }
                        )
                    ],
                    "PointInTimeRecoverySpecification": {"PointInTimeRecoveryEnabled": True},
                }
            ),
        },
    )


def test_the_artifacts_bucket_is_private_and_kept(template: Template) -> None:
    template.has_resource(
        "AWS::S3::Bucket",
        {
            "DeletionPolicy": "Retain",
            "Properties": Match.object_like(
                {
                    "BucketName": "example-agent-dev-pipeline-artifacts-111111111111",
                    "PublicAccessBlockConfiguration": {
                        "BlockPublicAcls": True,
                        "BlockPublicPolicy": True,
                        "IgnorePublicAcls": True,
                        "RestrictPublicBuckets": True,
                    },
                }
            ),
        },
    )


@pytest.mark.parametrize(
    ("change", "message"),
    [
        ({"repos": ("not a repo",)}, "pipelines_repos"),
        ({"owner_slack_user": "owner"}, "pipelines_owner_slack_user"),
        ({"relay_function_arn": "head-slack"}, "pipelines_relay_function_arn"),
        ({"owner_principals": (RELAY,)}, "only one role"),
        ({"relay_principals": ()}, "required"),
        ({"agent_principals": ("arn:aws:sts::111111111111:assumed-role/X/y",)}, "role or user"),
        ({"portal_url": "http://portal.example.com"}, "https"),
    ],
)
def test_edges_refuse_an_unsafe_or_incomplete_configuration(
    change: dict[str, Any], message: str
) -> None:
    with pytest.raises(ValueError, match=message):
        replace(EDGES, **change)


def _portal_function(t: Template) -> dict[str, Any]:
    return next(
        res["Properties"]
        for res in t.find_resources("AWS::Lambda::Function").values()
        if res["Properties"].get("Handler") == "strandly.ops.pipelines.api.portal_handler"
    )


def _pipeline_routes(t: Template) -> dict[str, dict[str, Any]]:
    return {
        res["Properties"]["RouteKey"]: res["Properties"]
        for res in t.find_resources("AWS::ApiGatewayV2::Route").values()
        if "/api/pipelines" in res["Properties"]["RouteKey"]
    }


def test_the_portal_serves_pipelines_behind_cognito_and_cannot_start_runs() -> None:
    t = Template.from_stack(
        DashboardStack(
            cdk.App(), "Dashboard", naming=_NAMING, pipelines_owner_github="Owner1", env=_ENV
        )
    )
    props = _portal_function(t)
    assert props["Environment"]["Variables"]["PIPELINES_OWNER_GITHUB"] == "owner1"
    routes = _pipeline_routes(t)
    assert set(routes) == {
        "GET /api/pipelines/runs",
        "GET /api/pipelines/runs/{run_id}",
        "GET /api/pipelines/runs/{run_id}/artifacts",
        "GET /api/pipelines/runs/{run_id}/packets/{seq}",
        "POST /api/pipelines/runs/{run_id}/packets/{seq}/decision",
    }
    assert {route["AuthorizationType"] for route in routes.values()} == {"JWT"}
    actions = _actions(_statements_of_role(t, props["Role"]["Fn::GetAtt"][0]))
    assert "lambda:SendDurableExecutionCallbackSuccess" in actions
    assert "lambda:InvokeFunction" not in actions
    assert not {a for a in actions if a.startswith("kms:")}


def test_the_portal_has_no_pipelines_routes_without_an_owner() -> None:
    t = Template.from_stack(DashboardStack(cdk.App(), "Dashboard", naming=_NAMING, env=_ENV))
    assert not _pipeline_routes(t)
