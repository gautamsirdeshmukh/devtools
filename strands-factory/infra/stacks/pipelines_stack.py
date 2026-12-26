"""PipelinesStack: the pipelines orchestrator and everything only it uses.

The orchestrator is a Rust Lambda durable function (``pipelines/orchestrator``, built with
cargo-lambda to a ``bootstrap`` binary). One durable execution is one pipeline run. It dispatches
every job the same way: it creates a callback, hands the job to its executor, and suspends until
the executor completes the callback.

- Desktop jobs go on an SQS queue that the cloud desktop worker long-polls, because the desktop
  takes no inbound traffic. A message the worker can't take after three receives lands in the DLQ.
- Sandbox jobs (the deterministic gates) invoke the checks runtime this stack owns
  (``pipelines_checks.ChecksRuntime``); harness jobs invoke the harness runtime directly.
- The run table keeps one item per run event (``run_id``, ``seq``), kept past the stack.
- The artifacts bucket holds what jobs produce and read by reference: plans, gates reports, logs.
  The orchestrator reads it to branch on results.

Executors complete callbacks with ``lambda:SendDurableExecutionCallback*`` on the orchestrator.
The executor-side grants live with each executor; the checks runtime's are granted here.
"""

from __future__ import annotations

from aws_cdk import ArnFormat, CfnOutput, Duration, RemovalPolicy, Stack
from aws_cdk import aws_dynamodb as dynamodb
from aws_cdk import aws_iam as iam
from aws_cdk import aws_lambda as lambda_
from aws_cdk import aws_logs as logs
from aws_cdk import aws_s3 as s3
from aws_cdk import aws_sqs as sqs
from constructs import Construct

from .common import Naming
from .pipelines_checks import ChecksRuntime

#: A pipeline run can wait days for its owner; durable executions may last up to a year.
EXECUTION_TIMEOUT = Duration.days(30)
#: How long finished executions stay inspectable.
EXECUTION_RETENTION = Duration.days(30)
#: A desktop job the worker received but didn't delete reappears after this long.
DESKTOP_VISIBILITY_TIMEOUT = Duration.minutes(5)
#: Receives before a desktop job goes to the DLQ.
DESKTOP_MAX_RECEIVES = 3

CALLBACK_ACTIONS = (
    "lambda:SendDurableExecutionCallbackSuccess",
    "lambda:SendDurableExecutionCallbackFailure",
    "lambda:SendDurableExecutionCallbackHeartbeat",
)


class PipelinesStack(Stack):
    def __init__(
        self,
        scope: Construct,
        construct_id: str,
        *,
        naming: Naming,
        code_asset_dir: str,
        pipelines_dir: str,
        checks_vpc_id: str,
        checks_subnet_ids: list[str],
        harness_runtime_arn: str,
        agent_account: str,
        owner_account: str,
        github_secret_arn: str,
        **kwargs: object,
    ) -> None:
        """Create the orchestrator, the checks runtime, the desktop job queue, the run table and
        the artifacts bucket.

        Args:
            naming: Deployment naming.
            code_asset_dir: The directory holding the orchestrator's ``bootstrap`` binary.
            pipelines_dir: The ``pipelines/`` directory, the checks image's Docker context.
            checks_vpc_id: The VPC the checks instances run in.
            checks_subnet_ids: Its private subnets with egress (the Sandbox stack's).
            harness_runtime_arn: The agent AgentCore runtime that runs harness glue roles.
            agent_account: The GitHub account owning the agent forks.
            owner_account: The owner's GitHub account.
            github_secret_arn: The secret holding intake's GitHub read and agent tokens.

        Raises:
            ValueError: If a required input is empty.
        """
        super().__init__(scope, construct_id, **kwargs)
        for label, value in (
            ("checks_vpc_id", checks_vpc_id),
            ("checks_subnet_ids", ",".join(checks_subnet_ids)),
            ("harness_runtime_arn", harness_runtime_arn),
            ("agent_account", agent_account),
            ("owner_account", owner_account),
            ("github_secret_arn", github_secret_arn),
        ):
            if not value:
                raise ValueError(f"PipelinesStack needs {label} (pass -c pipelines_{label}=…)")

        self.runs = dynamodb.Table(
            self,
            "RunTable",
            table_name=f"{naming.hyphen}-pipeline-runs",
            partition_key=dynamodb.Attribute(name="run_id", type=dynamodb.AttributeType.STRING),
            sort_key=dynamodb.Attribute(name="seq", type=dynamodb.AttributeType.NUMBER),
            billing_mode=dynamodb.BillingMode.PAY_PER_REQUEST,
            removal_policy=RemovalPolicy.RETAIN,
            point_in_time_recovery_specification=dynamodb.PointInTimeRecoverySpecification(
                point_in_time_recovery_enabled=True
            ),
        )

        self.artifacts = s3.Bucket(
            self,
            "Artifacts",
            block_public_access=s3.BlockPublicAccess.BLOCK_ALL,
            object_ownership=s3.ObjectOwnership.BUCKET_OWNER_ENFORCED,
            encryption=s3.BucketEncryption.S3_MANAGED,
            enforce_ssl=True,
            removal_policy=RemovalPolicy.RETAIN,
        )
        self.checks = ChecksRuntime(
            self,
            "Checks",
            naming=naming,
            pipelines_dir=pipelines_dir,
            vpc_id=checks_vpc_id,
            subnet_ids=checks_subnet_ids,
            artifacts=self.artifacts,
            agent_account=agent_account,
            owner_account=owner_account,
            github_secret_arn=github_secret_arn,
        )
        checks_arn = self.checks.runtime.agent_runtime_arn

        dlq = sqs.Queue(
            self,
            "DesktopJobsDlq",
            queue_name=f"{naming.hyphen}-pipelines-desktop-dlq",
            retention_period=Duration.days(14),
            encryption=sqs.QueueEncryption.SQS_MANAGED,
            enforce_ssl=True,
        )
        self.desktop_jobs = sqs.Queue(
            self,
            "DesktopJobs",
            queue_name=f"{naming.hyphen}-pipelines-desktop",
            visibility_timeout=DESKTOP_VISIBILITY_TIMEOUT,
            retention_period=Duration.days(4),
            encryption=sqs.QueueEncryption.SQS_MANAGED,
            enforce_ssl=True,
            dead_letter_queue=sqs.DeadLetterQueue(
                max_receive_count=DESKTOP_MAX_RECEIVES, queue=dlq
            ),
        )

        function_name = f"{naming.hyphen}-pipelines-orchestrator"
        self.orchestrator = lambda_.Function(
            self,
            "Orchestrator",
            function_name=function_name,
            description="Pipelines orchestrator: one durable execution per pipeline run.",
            runtime=lambda_.Runtime.PROVIDED_AL2023,
            architecture=lambda_.Architecture.ARM_64,
            handler="bootstrap",
            code=lambda_.Code.from_asset(code_asset_dir),
            memory_size=256,
            timeout=Duration.minutes(15),
            durable_config=lambda_.DurableConfig(
                execution_timeout=EXECUTION_TIMEOUT, retention_period=EXECUTION_RETENTION
            ),
            environment={
                "PIPELINES_DESKTOP_QUEUE_URL": self.desktop_jobs.queue_url,
                "PIPELINES_RUN_TABLE": self.runs.table_name,
                "PIPELINES_SANDBOX_RUNTIME_ARN": checks_arn,
                "PIPELINES_HARNESS_RUNTIME_ARN": harness_runtime_arn,
                "PIPELINES_ARTIFACTS_BUCKET": self.artifacts.bucket_name,
            },
            log_retention=logs.RetentionDays.ONE_YEAR,
        )
        own_arn = self.format_arn(
            service="lambda",
            resource="function",
            resource_name=function_name,
            arn_format=ArnFormat.COLON_RESOURCE_NAME,
        )
        self._orchestrator_arn = own_arn
        self.orchestrator.add_to_role_policy(
            iam.PolicyStatement(
                sid="DurableExecution",
                actions=["lambda:CheckpointDurableExecution", "lambda:GetDurableExecutionState"],
                resources=[own_arn, f"{own_arn}:*"],
            )
        )
        self.orchestrator.add_to_role_policy(
            iam.PolicyStatement(
                sid="InvokeExecutors",
                actions=["bedrock-agentcore:InvokeAgentRuntime"],
                resources=[
                    checks_arn,
                    f"{checks_arn}/*",
                    harness_runtime_arn,
                    f"{harness_runtime_arn}/*",
                ],
            )
        )
        self.desktop_jobs.grant_send_messages(self.orchestrator)
        self.runs.grant(self.orchestrator, "dynamodb:PutItem")
        self.orchestrator.add_to_role_policy(
            iam.PolicyStatement(
                sid="ReadArtifacts",
                actions=["s3:GetObject"],
                resources=[self.artifacts.arn_for_objects("*")],
            )
        )
        self.grant_callbacks(self.checks.role)

        CfnOutput(self, "OrchestratorArn", value=self.orchestrator.function_arn)
        CfnOutput(self, "DesktopJobsQueueUrl", value=self.desktop_jobs.queue_url)
        CfnOutput(self, "RunTableName", value=self.runs.table_name)
        CfnOutput(self, "ChecksRuntimeArn", value=checks_arn)
        CfnOutput(self, "ArtifactsBucketName", value=self.artifacts.bucket_name)

    def grant_callbacks(self, grantee: iam.IGrantable) -> iam.Grant:
        """Let ``grantee`` heartbeat, complete and fail the orchestrator's callbacks.

        The ARN is built from the function's name, not referenced: the checks runtime holds this
        grant while the orchestrator's environment names the runtime, and a reference would make
        that a dependency cycle.
        """
        return iam.Grant.add_to_principal(
            grantee=grantee,
            actions=list(CALLBACK_ACTIONS),
            resource_arns=[self._orchestrator_arn, f"{self._orchestrator_arn}:*"],
        )
