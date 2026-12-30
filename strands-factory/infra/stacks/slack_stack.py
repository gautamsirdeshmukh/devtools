"""SlackStack: the Slack ingress, an HTTP API and Lambda that dispatch the agent runtime.

Slack posts signed events to ``POST /slack/events``; ``strandly.ops.lambdas.slack_ingress.handler``
verifies the signature, authorizes the author, deduplicates and invokes the runtime fire-and-forget.
A second Lambda forwards alarm notifications to Slack. See docs/deploy.md.

With ``pipelines`` set, the ingress is also the pipelines' Slack head: the Pipelines stack invokes
it to deliver packets, digests and worker notices, and Slack's interactivity (the packet buttons and
modals) arrives on the same URL. It then calls the Pipelines API as its relay principal.
"""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path

from aws_cdk import ArnFormat, CfnOutput, Duration, RemovalPolicy, Stack
from aws_cdk import aws_apigatewayv2 as apigw
from aws_cdk import aws_apigatewayv2_integrations as integrations
from aws_cdk import aws_dynamodb as dynamodb
from aws_cdk import aws_iam as iam
from aws_cdk import aws_lambda as lambda_
from aws_cdk import aws_logs as logs
from aws_cdk import aws_sns as sns
from aws_cdk import aws_sns_subscriptions as subs
from constructs import Construct

from .common import (
    SINGLE_INVOKE_LAMBDA_TIMEOUT_S,
    SLACK_THREAD_LINK_KEY_PREFIX,
    Naming,
    dynamodb_table_arn,
)

_DEFAULT_ASSET = Path(__file__).resolve().parents[1] / "build" / "poller"

EVENTS_PATH = "/slack/events"


@dataclass(frozen=True)
class SlackPipelines:
    """Makes the Slack ingress the pipelines' Slack head."""

    #: The Pipelines API Function URL (the Pipelines stack's ``PipelinesApiUrl`` output).
    api_url: str
    #: The Pipelines API function's ARN, which this Lambda may invoke through its URL.
    api_function_arn: str
    #: The owner's Slack user id: the only person who can decide packets.
    owner_slack_user: str

    def __post_init__(self) -> None:
        if not self.api_url.startswith("https://") or ".lambda-url." not in self.api_url:
            raise ValueError("slack_pipelines_api_url must be the Pipelines API Function URL")
        if not self.api_function_arn.startswith("arn:") or ":function:" not in self.api_function_arn:
            raise ValueError("slack_pipelines_api_function_arn must be a Lambda function ARN")
        if not self.owner_slack_user or self.owner_slack_user[:1] not in ("U", "W"):
            raise ValueError("slack_pipelines_owner_slack_user must be a Slack user id")


class SlackStack(Stack):
    def __init__(
        self,
        scope: Construct,
        construct_id: str,
        *,
        naming: Naming,
        runtime_arn: str,
        slack_secret_arn: str,
        poller_asset: str | None = None,
        alarm_topic: bool = False,
        home_channel: bool = False,
        pipelines: SlackPipelines | None = None,
        **kwargs: object,
    ) -> None:
        super().__init__(scope, construct_id, **kwargs)
        # Home-channel thread links live in the run ledger; nothing here touches it unless enabled.
        self._ledger_arn = (
            dynamodb_table_arn(naming.run_ledger_table, region=self.region, account=self.account)
            if home_channel
            else None
        )

        # The Data stack's dedup table, referenced by deterministic name (no cross-stack import →
        # no export → Data can be re-deployed freely) — same pattern as IngressStack/DashboardStack.
        dedup_table = dynamodb.Table.from_table_attributes(
            self,
            "DedupRef",
            table_arn=dynamodb_table_arn(
                naming.dedup_table, region=self.region, account=self.account
            ),
        )

        # The people directory (DataStack-owned, by name) — the DynamoDB-backed DM allow-list the
        # handler authorizes ``event.user`` against (a Query on the ``by_slack`` GSI, hence
        # ``grant_index_permissions``). Query-only; the runtime itself gets no grant on this table.
        people_table = dynamodb.Table.from_table_attributes(
            self,
            "PeopleRef",
            table_arn=dynamodb_table_arn(
                naming.people_table, region=self.region, account=self.account
            ),
            grant_index_permissions=True,
        )

        asset_path = Path(poller_asset) if poller_asset else _DEFAULT_ASSET
        if not asset_path.is_dir():
            raise FileNotFoundError(
                f"poller Lambda asset not found at {asset_path}. Build it first:\n"
                "  infra/scripts/build-poller-package.sh --local infra/build/poller\n"
                "or pass -c poller_asset=<dir>."
            )

        env_vars = {
            "STRANDLY_RUNTIME_ARN": runtime_arn,
            "STRANDLY_SLACK_SECRETS_ARN": slack_secret_arn,
            "STRANDLY_DEDUP_TABLE": dedup_table.table_name,
            "STRANDLY_METRICS_NAMESPACE": naming.metrics_namespace,
            "STRANDLY_PEOPLE_TABLE": people_table.table_name,
        }

        log_group = logs.LogGroup(
            self,
            "SlackIngressLogGroup",
            log_group_name=f"/aws/lambda/{naming.slack_function}",
            retention=logs.RetentionDays.ONE_MONTH,
            removal_policy=RemovalPolicy.DESTROY,
        )

        fn = lambda_.Function(
            self,
            "SlackIngressFunction",
            function_name=naming.slack_function,
            runtime=lambda_.Runtime.PYTHON_3_12,
            architecture=lambda_.Architecture.ARM_64,
            handler="strandly.ops.lambdas.slack_ingress.handler.lambda_handler",
            code=lambda_.Code.from_asset(str(asset_path)),
            # Slack expects the ack within 3 seconds; a warm launch acks well inside that. A COLD
            # session's launch (over a minute at worst) can't: the HTTP API answers Slack at
            # its 30 s integration cap while this Lambda keeps running to finish the dispatch +
            # the 👀 ack, and Slack's same-event_id redeliveries hit the dedup row. So the timeout
            # covers one worst-case InvokeAgentRuntime (never auto-retried) + margin — at 30 s the
            # Lambda was killed mid-dispatch on every cold start (no ack, no metrics).
            timeout=Duration.seconds(SINGLE_INVOKE_LAMBDA_TIMEOUT_S),
            # A packet button's modal must open within 3 s of the click, cold start included:
            # more memory is more CPU for the imports and TLS a cold container does first.
            memory_size=1024,
            environment={**env_vars, "STRANDLY_SLACK_HOME_CHANNEL_ENABLED": "false"},
            log_group=log_group,
        )

        # Least privilege: RW the dedup table (incl. DeleteItem for intent rollback), invoke the
        # one runtime (+ its sessions), read ONLY the Slack secret.
        dedup_table.grant(fn, "dynamodb:GetItem", "dynamodb:PutItem", "dynamodb:DeleteItem")
        people_table.grant(fn, "dynamodb:Query")
        fn.add_to_role_policy(
            iam.PolicyStatement(
                actions=["bedrock-agentcore:InvokeAgentRuntime"],
                resources=[runtime_arn, f"{runtime_arn}/*"],
            )
        )
        fn.add_to_role_policy(
            iam.PolicyStatement(
                actions=["secretsmanager:GetSecretValue"], resources=[slack_secret_arn]
            )
        )
        if self._ledger_arn:
            # Reads only the notification thread links, never a run row.
            self._grant_thread_links(fn, naming, "dynamodb:GetItem")
        if pipelines is not None:
            self._pipelines_head(fn, naming, pipelines)

        # HTTP API: one POST route, no authorizer — Slack signs the body; the handler verifies
        # (and 401s) inside. No CORS needed: Slack calls server-to-server, never from a browser.
        http_api = apigw.HttpApi(self, "SlackEventsApi")
        http_api.add_routes(
            path=EVENTS_PATH,
            methods=[apigw.HttpMethod.POST],
            integration=integrations.HttpLambdaIntegration("SlackIngressIntegration", fn),
        )

        # Paste this into the Slack app's Event Subscriptions → Request URL.
        CfnOutput(self, "EventsUrl", value=f"{http_api.api_endpoint}{EVENTS_PATH}")
        CfnOutput(self, "SlackIngressFunctionArn", value=fn.function_arn)
        # The relay principal the Pipelines stack must list (pipelines_relay_principals).
        CfnOutput(self, "SlackIngressRoleArn", value=fn.role.role_arn if fn.role else "")

        if alarm_topic:
            self._alarm_notifier(naming, slack_secret_arn, asset_path)

    def _pipelines_head(self, fn: lambda_.Function, naming: Naming, pipelines: SlackPipelines) -> None:
        """Deliver packets and take decisions: call the Pipelines API, and queue decisions on itself."""
        fn.add_environment("PIPELINES_API_URL", pipelines.api_url)
        fn.add_environment("PIPELINES_OWNER_SLACK_USER", pipelines.owner_slack_user)
        fn.add_to_role_policy(
            iam.PolicyStatement(
                sid="PipelinesApi",
                actions=["lambda:InvokeFunctionUrl"],
                resources=[pipelines.api_function_arn],
                conditions={"StringEquals": {"lambda:FunctionUrlAuthType": "AWS_IAM"}},
            )
        )
        # Each packet's and digest's screens, kept at delivery so a click opens its modal within
        # Slack's three seconds: only the head's own partition keys in the control table, which
        # lives with the API (its account and region).
        account = pipelines.api_function_arn.split(":")[4]
        region = pipelines.api_url.split(".lambda-url.")[1].split(".")[0]
        control = f"{naming.hyphen}-pipelines-control"
        fn.add_environment("PIPELINES_CONTROL_TABLE", control)
        fn.add_to_role_policy(
            iam.PolicyStatement(
                sid="PipelinesKeptScreens",
                actions=["dynamodb:GetItem", "dynamodb:PutItem"],
                resources=[dynamodb_table_arn(control, region=region, account=account)],
                conditions={"ForAllValues:StringLike": {"dynamodb:LeadingKeys": ["slack-view#*"]}},
            )
        )
        # A decision is recorded by an asynchronous re-invocation that re-verifies Slack's signature.
        own_arn = self.format_arn(service="lambda", resource="function", resource_name=naming.slack_function, arn_format=ArnFormat.COLON_RESOURCE_NAME)
        fn.add_to_role_policy(
            iam.PolicyStatement(sid="QueueDecisions", actions=["lambda:InvokeFunction"], resources=[own_arn])
        )

    def _grant_thread_links(self, fn: lambda_.Function, naming: Naming, action: str) -> None:
        """``action`` on the run ledger's thread-link rows only, and the table name in the env."""
        fn.add_environment("STRANDLY_RUN_LEDGER_TABLE", naming.run_ledger_table)
        fn.add_to_role_policy(
            iam.PolicyStatement(
                actions=[action],
                resources=[self._ledger_arn],
                conditions={
                    "ForAllValues:StringLike": {
                        "dynamodb:LeadingKeys": [f"{SLACK_THREAD_LINK_KEY_PREFIX}*"]
                    }
                },
            )
        )

    def _alarm_notifier(self, naming: Naming, slack_secret_arn: str, asset_path: Path) -> None:
        """The monitoring topic → Slack home channel Lambda."""
        log_group = logs.LogGroup(
            self,
            "SlackAlarmsLogGroup",
            log_group_name=f"/aws/lambda/{naming.slack_alarms_function}",
            retention=logs.RetentionDays.ONE_MONTH,
            removal_policy=RemovalPolicy.DESTROY,
        )
        fn = lambda_.Function(
            self,
            "SlackAlarmsFunction",
            function_name=naming.slack_alarms_function,
            runtime=lambda_.Runtime.PYTHON_3_12,
            architecture=lambda_.Architecture.ARM_64,
            handler="strandly.ops.lambdas.slack_alarms.lambda_handler",
            code=lambda_.Code.from_asset(str(asset_path)),
            timeout=Duration.seconds(60),
            memory_size=128,
            environment={
                "STRANDLY_SLACK_SECRETS_ARN": slack_secret_arn,
                "STRANDLY_SLACK_HOME_CHANNEL_ENABLED": "false",
            },
            retry_attempts=0,
            log_group=log_group,
        )
        fn.add_to_role_policy(
            iam.PolicyStatement(
                actions=["secretsmanager:GetSecretValue"], resources=[slack_secret_arn]
            )
        )
        if self._ledger_arn:
            # Writes only the notification thread links, never a run row.
            self._grant_thread_links(fn, naming, "dynamodb:PutItem")
        topic = sns.Topic.from_topic_arn(
            self,
            "MonitoringTopicRef",
            self.format_arn(service="sns", resource=naming.monitoring_topic),
        )
        topic.add_subscription(subs.LambdaSubscription(fn))
        CfnOutput(self, "SlackAlarmsFunctionArn", value=fn.function_arn)
