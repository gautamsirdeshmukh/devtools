"""The edges of the pipelines orchestrator, built inside ``PipelinesStack``.

- **Pipelines API** (``strandly.ops.pipelines.api.iam_handler``): a Function URL with ``AWS_IAM``
  auth. Its resource policy admits only the configured agent, relay and owner principals, and the
  handler authorizes each route by which of them is calling; any other principal is denied even
  when its own IAM policy allows the call. It mints and verifies decision tokens with a KMS HMAC
  key no other role may use, and it alone completes packet callbacks from outside the portal.
- **Delivery** (``delivery.lambda_handler``): the control table's stream, filtered to new packet
  items, asynchronously invokes the Slack head's relay with each packet's address. It may invoke
  only that relay. Records that fail every retry land in a DLQ.
- **Publish executor** (``publish.lambda_handler``): invoked by the orchestrator only. It alone can
  read the owner's write token: the secret's resource policy denies ``GetSecretValue`` to every
  other principal in the account.
- **Triggers** (``triggers.lambda_handler``): an EventBridge schedule polls GitHub every two minutes
  with the owner's read token and starts runs.

Both token secrets are created here with a placeholder value; the owner puts the real tokens with
``aws secretsmanager put-secret-value`` (outputs ``PublishTokenSecretArn``/``ReadTokenSecretArn``).
"""

from __future__ import annotations

import re
from dataclasses import dataclass
from pathlib import Path

from aws_cdk import ArnFormat, AssetHashType, CfnOutput, Duration, Stack
from aws_cdk import aws_dynamodb as dynamodb
from aws_cdk import aws_iam as iam
from aws_cdk import aws_kms as kms
from aws_cdk import aws_lambda as lambda_
from aws_cdk import aws_lambda_event_sources as sources
from aws_cdk import aws_s3 as s3
from aws_cdk import aws_scheduler as scheduler
from aws_cdk import aws_secretsmanager as secretsmanager
from aws_cdk import aws_sqs as sqs
from constructs import Construct

from .common import Naming
from .lambda_sdk import sdk_layer_dir
from .runtime_common import bounded_log_group

_SRC_DIR = Path(__file__).resolve().parents[2] / "harness" / "src"
_REPO_RE = re.compile(r"^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})/[A-Za-z0-9._-]{1,100}$")
_PRINCIPAL_RE = re.compile(r"^arn:aws[a-z-]*:iam::[0-9]{12}:(role|user)/[\w+=,.@/-]+$")
_RELAY_RE = re.compile(r"^arn:aws[a-z-]*:lambda:[a-z0-9-]+:[0-9]{12}:function:[A-Za-z0-9_-]+$")
_SLACK_USER_RE = re.compile(r"^[UW][A-Z0-9]{2,}$")
_GITHUB_LOGIN_RE = re.compile(r"^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})$")

POLL_SCHEDULE = "rate(2 minutes)"
#: How often the worker check runs, and its id for the desktop worker.
WORKER_CHECK_SCHEDULE = "rate(5 minutes)"
WORKER_ID = "desktop"
#: The poll's Lambda timeout: well inside the schedule's interval.
POLL_TIMEOUT = Duration.seconds(100)


@dataclass(frozen=True)
class PipelinesEdges:
    """Who and what the edges serve (the ``pipelines_*`` context keys)."""

    #: Repositories in scope: triggers poll them and runs may start on them.
    repos: tuple[str, ...]
    #: Repositories publishing may write to: those in scope plus the owner's forks for branches.
    publish_repos: tuple[str, ...]
    owner_github: str
    owner_slack_user: str
    #: The Slack head's relay Lambda, which posts packets and forwards the owner's clicks.
    relay_function_arn: str
    #: IAM principals by role on the Pipelines API (see ``strandly.ops.pipelines.api``).
    agent_principals: tuple[str, ...]
    relay_principals: tuple[str, ...]
    owner_principals: tuple[str, ...]
    #: The portal's base URL, for "Open in portal" links.
    portal_url: str | None = None

    def __post_init__(self) -> None:
        problems = []
        if not self.repos or not all(_REPO_RE.match(r) for r in self.repos):
            problems.append("pipelines_repos must list owner/repo names")
        if not self.publish_repos or not all(_REPO_RE.match(r) for r in self.publish_repos):
            problems.append("pipelines_publish_repos must list owner/repo names")
        if not _GITHUB_LOGIN_RE.match(self.owner_github):
            problems.append("pipelines_owner_github must be a GitHub login")
        if not _SLACK_USER_RE.match(self.owner_slack_user):
            problems.append("pipelines_owner_slack_user must be a Slack user id")
        if not _RELAY_RE.match(self.relay_function_arn):
            problems.append("pipelines_relay_function_arn must be a Lambda function ARN")
        principals = (*self.agent_principals, *self.relay_principals, *self.owner_principals)
        if not all(_PRINCIPAL_RE.match(p) for p in principals):
            problems.append("pipelines_*_principals must list IAM role or user ARNs")
        if len(set(principals)) != len(principals):
            problems.append("a principal may have only one role on the Pipelines API")
        if not self.relay_principals or not self.owner_principals:
            problems.append(
                "pipelines_relay_principals and pipelines_owner_principals are required"
            )
        if self.portal_url is not None and not self.portal_url.startswith("https://"):
            problems.append("pipelines_portal_url must be an https URL")
        if problems:
            raise ValueError("; ".join(problems))


def _csv(values: tuple[str, ...]) -> str:
    return ",".join(values)


class Edges(Construct):
    def __init__(
        self,
        scope: Construct,
        construct_id: str,
        *,
        naming: Naming,
        edges: PipelinesEdges,
        orchestrator: lambda_.Function,
        orchestrator_name: str,
        orchestrator_live_arn: str,
        control: dynamodb.Table,
        runs: dynamodb.Table,
        artifacts: s3.Bucket,
        desktop_jobs: sqs.Queue,
    ) -> None:
        super().__init__(scope, construct_id)
        stack = Stack.of(self)
        layer_dir, layer_key = sdk_layer_dir()
        self._layer = lambda_.LayerVersion(
            self,
            "AwsSdkLayer",
            code=lambda_.Code.from_asset(
                str(layer_dir),
                asset_hash=layer_key,
                asset_hash_type=AssetHashType.CUSTOM,
                exclude=["**/__pycache__", "**/*.pyc"],
            ),
            compatible_runtimes=[lambda_.Runtime.PYTHON_3_12],
            description="boto3/botocore pinned from uv.lock (durable execution and KMS MAC APIs)",
        )
        self._code = lambda_.Code.from_asset(str(_SRC_DIR), exclude=["**/__pycache__", "**/*.pyc"])
        # By name, not by reference: the orchestrator invokes the publish executor, which completes
        # the orchestrator's callbacks, and references both ways would be a dependency cycle.
        orchestrator_arn = stack.format_arn(
            service="lambda",
            resource="function",
            resource_name=orchestrator_name,
            arn_format=ArnFormat.COLON_RESOURCE_NAME,
        )
        common = {
            "PIPELINES_CONTROL_TABLE": control.table_name,
            # The alias: a durable function can't be invoked unqualified.
            "PIPELINES_ORCHESTRATOR": orchestrator_live_arn,
            "PIPELINES_OWNER_GITHUB": edges.owner_github.lower(),
        }

        # ---- Pipelines API ---------------------------------------------------------------
        self.token_key = kms.Key(
            self,
            "DecisionTokenKey",
            description="Signs and verifies pipeline decision tokens (Slack buttons).",
            key_spec=kms.KeySpec.HMAC_256,
            key_usage=kms.KeyUsage.GENERATE_VERIFY_MAC,
        )
        self.api = self._function(
            "Api",
            f"{naming.hyphen}-pipelines-api",
            "strandly.ops.pipelines.api.iam_handler",
            "Pipelines API (IAM): start runs, read runs and packets, record owner decisions.",
            timeout=Duration.seconds(30),
            environment={
                **common,
                "PIPELINES_RUN_TABLE": runs.table_name,
                "PIPELINES_TOKEN_KEY": self.token_key.key_arn,
                "PIPELINES_ARTIFACTS_BUCKET": artifacts.bucket_name,
                "PIPELINES_OWNER_SLACK_USER": edges.owner_slack_user,
                "PIPELINES_REPOS": _csv(tuple(r.lower() for r in edges.repos)),
                "PIPELINES_AGENT_PRINCIPALS": _csv(edges.agent_principals),
                "PIPELINES_RELAY_PRINCIPALS": _csv(edges.relay_principals),
                "PIPELINES_OWNER_PRINCIPALS": _csv(edges.owner_principals),
                **({"PIPELINES_PORTAL_URL": edges.portal_url} if edges.portal_url else {}),
                # Explain reads the worker's heartbeat and the desktop queue's depth.
                "PIPELINES_DESKTOP_QUEUE_URL": desktop_jobs.queue_url,
                "PIPELINES_WORKER_ID": WORKER_ID,
            },
        )
        control.grant(
            self.api,
            "dynamodb:GetItem",
            "dynamodb:PutItem",
            "dynamodb:UpdateItem",
            "dynamodb:Query",
        )
        runs.grant(self.api, "dynamodb:Query")
        artifacts.grant_read(self.api)
        desktop_jobs.grant(self.api, "sqs:GetQueueAttributes")
        self.token_key.grant(self.api, "kms:GenerateMac", "kms:VerifyMac")
        self.api.add_to_role_policy(
            iam.PolicyStatement(
                sid="StartAndReadRuns",
                actions=["lambda:InvokeFunction", "lambda:ListDurableExecutionsByFunction"],
                resources=[orchestrator_arn, orchestrator_live_arn],
            )
        )
        self.api.add_to_role_policy(
            iam.PolicyStatement(
                sid="CompletePacketCallbacks",
                actions=["lambda:SendDurableExecutionCallbackSuccess"],
                resources=[orchestrator_arn, f"{orchestrator_arn}:*"],
            )
        )
        url = self.api.add_function_url(auth_type=lambda_.FunctionUrlAuthType.AWS_IAM)
        for arn in (*edges.agent_principals, *edges.relay_principals, *edges.owner_principals):
            self.api.grant_invoke_url(iam.ArnPrincipal(arn))

        # ---- Delivery --------------------------------------------------------------------
        self.delivery = self._function(
            "Delivery",
            f"{naming.hyphen}-pipelines-delivery",
            "strandly.ops.pipelines.delivery.lambda_handler",
            "Hands each new packet to the Slack head's relay.",
            timeout=Duration.seconds(30),
            environment={"PIPELINES_RELAY_FUNCTION": edges.relay_function_arn},
        )
        self.delivery.add_to_role_policy(
            iam.PolicyStatement(
                sid="InvokeSlackHead",
                actions=["lambda:InvokeFunction"],
                resources=[edges.relay_function_arn],
            )
        )
        delivery_dlq = sqs.Queue(
            self,
            "DeliveryDlq",
            queue_name=f"{naming.hyphen}-pipelines-delivery-dlq",
            retention_period=Duration.days(14),
            encryption=sqs.QueueEncryption.SQS_MANAGED,
            enforce_ssl=True,
        )
        self.delivery.add_event_source(
            sources.DynamoEventSource(
                control,
                starting_position=lambda_.StartingPosition.LATEST,
                batch_size=10,
                retry_attempts=5,
                report_batch_item_failures=True,
                on_failure=sources.SqsDlq(delivery_dlq),
                filters=[
                    lambda_.FilterCriteria.filter(
                        {
                            "eventName": lambda_.FilterRule.is_equal("INSERT"),
                            "dynamodb": {
                                "NewImage": {"sk": {"S": lambda_.FilterRule.begins_with("packet#")}}
                            },
                        }
                    ),
                    # A packet a redriven run replaced before the owner decided it: the relay
                    # re-renders the owner's message in place.
                    lambda_.FilterCriteria.filter(
                        {
                            "eventName": lambda_.FilterRule.is_equal("MODIFY"),
                            "dynamodb": {
                                "NewImage": {
                                    "sk": {"S": lambda_.FilterRule.begins_with("packet#")},
                                    "state": {"S": lambda_.FilterRule.is_equal("awaiting")},
                                    "revision": {"N": lambda_.FilterRule.exists()},
                                }
                            },
                        }
                    ),
                    # A run milestone, which wakes the agent in the run's origin conversation.
                    lambda_.FilterCriteria.filter(
                        {
                            "eventName": lambda_.FilterRule.is_equal("INSERT"),
                            "dynamodb": {
                                "NewImage": {"sk": {"S": lambda_.FilterRule.begins_with("notice#")}}
                            },
                        }
                    ),
                    # An epic's digest, on every update, so the owner's message follows it.
                    lambda_.FilterCriteria.filter(
                        {
                            "eventName": lambda_.FilterRule.or_("INSERT", "MODIFY"),
                            "dynamodb": {
                                "NewImage": {"sk": {"S": lambda_.FilterRule.is_equal("digest")}}
                            },
                        }
                    ),
                ],
            )
        )

        # ---- Publish executor ------------------------------------------------------------
        self.publish_token = secretsmanager.Secret(
            self,
            "PublishToken",
            secret_name=f"{naming.hyphen}/pipelines/publish-token",
            description="The owner's GitHub write token. Readable only by the publish executor.",
        )
        self.publisher = self._function(
            "Publish",
            f"{naming.hyphen}-pipelines-publish",
            "strandly.ops.pipelines.publish.lambda_handler",
            "Publishes an approved packet's actions as the owner, through an allowlist.",
            timeout=Duration.minutes(5),
            environment={
                **common,
                "PIPELINES_PUBLISH_TOKEN_SECRET": self.publish_token.secret_arn,
                "PIPELINES_PUBLISH_REPOS": _csv(tuple(r.lower() for r in edges.publish_repos)),
            },
        )
        self.publish_token.grant_read(self.publisher)
        self.publish_token.add_to_resource_policy(
            iam.PolicyStatement(
                sid="OnlyThePublishExecutor",
                effect=iam.Effect.DENY,
                principals=[iam.AnyPrincipal()],
                actions=["secretsmanager:GetSecretValue"],
                resources=["*"],
                conditions={
                    "StringNotEquals": {"aws:PrincipalArn": self.publisher.role.role_arn}  # type: ignore[union-attr]
                },
            )
        )
        control.grant(self.publisher, "dynamodb:GetItem", "dynamodb:PutItem", "dynamodb:UpdateItem")
        self.publisher.add_to_role_policy(
            iam.PolicyStatement(
                sid="CompletePublishCallbacks",
                actions=[
                    "lambda:SendDurableExecutionCallbackSuccess",
                    "lambda:SendDurableExecutionCallbackHeartbeat",
                ],
                resources=[orchestrator_arn, f"{orchestrator_arn}:*"],
            )
        )
        self.publisher.grant_invoke(orchestrator)
        orchestrator.add_environment("PIPELINES_PUBLISH_FUNCTION", self.publisher.function_arn)

        # ---- Triggers --------------------------------------------------------------------
        self.read_token = secretsmanager.Secret(
            self,
            "ReadToken",
            secret_name=f"{naming.hyphen}/pipelines/read-token",
            description="The owner's read-only GitHub token, for the trigger poller.",
        )
        self.poller = self._function(
            "Triggers",
            f"{naming.hyphen}-pipelines-triggers",
            "strandly.ops.pipelines.triggers.lambda_handler",
            "Polls GitHub with the owner's read token and starts pipeline runs.",
            timeout=POLL_TIMEOUT,
            environment={
                **common,
                "PIPELINES_READ_TOKEN_SECRET": self.read_token.secret_arn,
                "PIPELINES_REPOS": _csv(tuple(r.lower() for r in edges.repos)),
            },
        )
        self.read_token.grant_read(self.poller)
        control.grant(
            self.poller,
            "dynamodb:GetItem",
            "dynamodb:PutItem",
            "dynamodb:UpdateItem",
            "dynamodb:DeleteItem",
            "dynamodb:Query",
        )
        self.poller.add_to_role_policy(
            iam.PolicyStatement(
                sid="StartAndReadRuns",
                actions=["lambda:InvokeFunction", "lambda:ListDurableExecutionsByFunction"],
                resources=[orchestrator_arn, orchestrator_live_arn],
            )
        )
        scheduler_role = iam.Role(
            self,
            "TriggersSchedulerRole",
            assumed_by=iam.ServicePrincipal(
                "scheduler.amazonaws.com",
                conditions={"StringEquals": {"aws:SourceAccount": stack.account}},
            ),
        )
        self.poller.grant_invoke(scheduler_role)
        scheduler.CfnSchedule(
            self,
            "TriggersSchedule",
            name=f"{naming.hyphen}-pipelines-triggers",
            schedule_expression=POLL_SCHEDULE,
            flexible_time_window=scheduler.CfnSchedule.FlexibleTimeWindowProperty(mode="OFF"),
            target=scheduler.CfnSchedule.TargetProperty(
                arn=self.poller.function_arn,
                role_arn=scheduler_role.role_arn,
                retry_policy=scheduler.CfnSchedule.RetryPolicyProperty(maximum_retry_attempts=0),
            ),
        )

        # ---- Worker check ----------------------------------------------------------------
        # The desktop can't report its own outage (its credentials are what failed), so this
        # notices the worker's heartbeat going stale and, once confirmed, tells the owner through
        # the Slack head.
        self.worker_check = self._function(
            "WorkerCheck",
            f"{naming.hyphen}-pipelines-worker-check",
            "strandly.ops.pipelines.monitor.lambda_handler",
            "Tells the owner when the desktop worker goes offline, and when it is back.",
            timeout=Duration.seconds(30),
            environment={
                "PIPELINES_CONTROL_TABLE": control.table_name,
                "PIPELINES_ARTIFACTS_BUCKET": artifacts.bucket_name,
                "PIPELINES_DESKTOP_QUEUE_NAME": desktop_jobs.queue_name,
                "PIPELINES_WORKER_ID": WORKER_ID,
                "PIPELINES_RELAY_FUNCTION": edges.relay_function_arn,
                # The stall check explains every run still going.
                "PIPELINES_RUN_TABLE": runs.table_name,
                "PIPELINES_ORCHESTRATOR": orchestrator_live_arn,
                "PIPELINES_DESKTOP_QUEUE_URL": desktop_jobs.queue_url,
                # A backlog on a live worker is a metric, not a notice.
                "STRANDLY_METRICS_NAMESPACE": f"{naming.metrics_namespace}/Pipelines",
            },
        )
        control.grant(
            self.worker_check,
            "dynamodb:GetItem",
            "dynamodb:PutItem",
            "dynamodb:UpdateItem",
            "dynamodb:Query",
        )
        runs.grant(self.worker_check, "dynamodb:Query")
        desktop_jobs.grant(self.worker_check, "sqs:GetQueueAttributes")
        self.worker_check.add_to_role_policy(
            iam.PolicyStatement(
                sid="ReadRunStatus",
                actions=["lambda:ListDurableExecutionsByFunction"],
                resources=[orchestrator_arn, orchestrator_live_arn],
            )
        )
        self.worker_check.add_to_role_policy(
            iam.PolicyStatement(
                sid="ReadHeartbeat",
                actions=["s3:GetObject"],
                resources=[artifacts.arn_for_objects("workers/*")],
            )
        )
        # Without list permission S3 answers a missing heartbeat with 403, which the check must
        # not read as "missing"; listing the heartbeat prefix makes a missing one a 404.
        self.worker_check.add_to_role_policy(
            iam.PolicyStatement(
                sid="ListHeartbeats",
                actions=["s3:ListBucket"],
                resources=[artifacts.bucket_arn],
                conditions={"StringLike": {"s3:prefix": ["workers/*"]}},
            )
        )
        self.worker_check.add_to_role_policy(
            iam.PolicyStatement(
                sid="ReadQueueAge",
                actions=["cloudwatch:GetMetricData"],
                resources=["*"],
            )
        )
        self.worker_check.add_to_role_policy(
            iam.PolicyStatement(
                sid="InvokeSlackHead",
                actions=["lambda:InvokeFunction"],
                resources=[edges.relay_function_arn],
            )
        )
        self.worker_check.grant_invoke(scheduler_role)
        scheduler.CfnSchedule(
            self,
            "WorkerCheckSchedule",
            name=f"{naming.hyphen}-pipelines-worker-check",
            schedule_expression=WORKER_CHECK_SCHEDULE,
            flexible_time_window=scheduler.CfnSchedule.FlexibleTimeWindowProperty(mode="OFF"),
            target=scheduler.CfnSchedule.TargetProperty(
                arn=self.worker_check.function_arn,
                role_arn=scheduler_role.role_arn,
                retry_policy=scheduler.CfnSchedule.RetryPolicyProperty(maximum_retry_attempts=0),
            ),
        )

        CfnOutput(stack, "PipelinesApiUrl", value=url.url)
        CfnOutput(stack, "PublishTokenSecretArn", value=self.publish_token.secret_arn)
        CfnOutput(stack, "ReadTokenSecretArn", value=self.read_token.secret_arn)

    def python_function(
        self,
        construct_id: str,
        name: str,
        handler: str,
        description: str,
        *,
        timeout: Duration,
        environment: dict[str, str],
    ) -> lambda_.Function:
        """A function of the harness package, as the edges' own are built."""
        return self._function(
            construct_id, name, handler, description, timeout=timeout, environment=environment
        )

    def _function(
        self,
        construct_id: str,
        name: str,
        handler: str,
        description: str,
        *,
        timeout: Duration,
        environment: dict[str, str],
    ) -> lambda_.Function:
        return lambda_.Function(
            self,
            construct_id,
            function_name=name,
            description=description,
            runtime=lambda_.Runtime.PYTHON_3_12,
            architecture=lambda_.Architecture.ARM_64,
            handler=handler,
            code=self._code,
            layers=[self._layer],
            timeout=timeout,
            memory_size=256,
            environment=environment,
            log_group=bounded_log_group(self, f"{construct_id}LogGroup"),
        )
