"""PipelinesStack: the pipelines orchestrator and everything only it uses.

The orchestrator is a Rust Lambda durable function (``pipelines/orchestrator``, built with
cargo-lambda to a ``bootstrap`` binary). One durable execution is one pipeline run. It dispatches
every job the same way: it creates a callback, hands the job to its executor, and suspends until
the executor completes the callback.

- Desktop jobs go on an SQS queue that the cloud desktop worker long-polls, because the desktop
  takes no inbound traffic. A message the worker can't take after three receives lands in the DLQ.
- Sandbox and harness jobs invoke their AgentCore runtimes directly.
- The run table keeps one item per run event (``run_id``, ``seq``), kept past the stack.

Executors complete callbacks with ``lambda:SendDurableExecutionCallback*`` on the orchestrator.
The executor-side grants live with each executor.

- The artifact bucket holds every job's outputs, transcripts and asks under ``runs/<run_id>/``.
- The agent token secret holds the agents' fine-grained GitHub token; its value is set by hand.
- The desktop worker runs as an identity outside this stack (a role on the cloud desktop), so its
  grants are a managed policy, ``WorkerPolicy``, that the owner attaches to that role.
"""

from __future__ import annotations

from aws_cdk import CfnOutput, Duration, RemovalPolicy, Stack
from aws_cdk import aws_dynamodb as dynamodb
from aws_cdk import aws_iam as iam
from aws_cdk import aws_lambda as lambda_
from aws_cdk import aws_logs as logs
from aws_cdk import aws_s3 as s3
from aws_cdk import aws_secretsmanager as secretsmanager
from aws_cdk import aws_sqs as sqs
from constructs import Construct

from .common import Naming

#: A pipeline run can wait days for its owner; durable executions may last up to a year.
EXECUTION_TIMEOUT = Duration.days(30)
#: How long finished executions stay inspectable.
EXECUTION_RETENTION = Duration.days(30)
#: A desktop job the worker received but didn't delete reappears after this long.
DESKTOP_VISIBILITY_TIMEOUT = Duration.minutes(5)
#: Receives before a desktop job goes to the DLQ.
DESKTOP_MAX_RECEIVES = 3
#: Artifacts move to infrequent access after this long, and expire after the retention period.
ARTIFACT_INFREQUENT_ACCESS = Duration.days(30)
ARTIFACT_RETENTION = Duration.days(365)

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
        sandbox_runtime_arn: str,
        harness_runtime_arn: str,
        **kwargs: object,
    ) -> None:
        """Create the orchestrator, the desktop job queue and the run table.

        Args:
            naming: Deployment naming.
            code_asset_dir: The directory holding the orchestrator's ``bootstrap`` binary.
            sandbox_runtime_arn: The sandbox AgentCore runtime that runs checks.
            harness_runtime_arn: The agent AgentCore runtime that runs harness glue roles.

        Raises:
            ValueError: If a required input is empty.
        """
        super().__init__(scope, construct_id, **kwargs)
        for label, value in (
            ("sandbox_runtime_arn", sandbox_runtime_arn),
            ("harness_runtime_arn", harness_runtime_arn),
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
                "PIPELINES_SANDBOX_RUNTIME_ARN": sandbox_runtime_arn,
                "PIPELINES_HARNESS_RUNTIME_ARN": harness_runtime_arn,
            },
            log_retention=logs.RetentionDays.ONE_YEAR,
        )
        own_arn = self.format_arn(
            service="lambda", resource="function", resource_name=function_name
        )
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
                    sandbox_runtime_arn,
                    f"{sandbox_runtime_arn}/*",
                    harness_runtime_arn,
                    f"{harness_runtime_arn}/*",
                ],
            )
        )
        self.desktop_jobs.grant_send_messages(self.orchestrator)
        self.runs.grant(self.orchestrator, "dynamodb:PutItem")

        self.artifacts = s3.Bucket(
            self,
            "Artifacts",
            bucket_name=f"{naming.hyphen}-pipelines-artifacts-{self.account}",
            block_public_access=s3.BlockPublicAccess.BLOCK_ALL,
            object_ownership=s3.ObjectOwnership.BUCKET_OWNER_ENFORCED,
            encryption=s3.BucketEncryption.S3_MANAGED,
            enforce_ssl=True,
            removal_policy=RemovalPolicy.RETAIN,
            lifecycle_rules=[
                s3.LifecycleRule(
                    id="age-out-run-artifacts",
                    transitions=[
                        s3.Transition(
                            storage_class=s3.StorageClass.INFREQUENT_ACCESS,
                            transition_after=ARTIFACT_INFREQUENT_ACCESS,
                        )
                    ],
                    expiration=ARTIFACT_RETENTION,
                    abort_incomplete_multipart_upload_after=Duration.days(7),
                )
            ],
        )
        self.agent_token = secretsmanager.Secret(
            self,
            "AgentGitHubToken",
            secret_name=f"{naming.hyphen}-pipelines-agent-github-token",
            description="The agents' fine-grained GitHub token (Contents read/write, Metadata "
            "read). Set its value by hand.",
            removal_policy=RemovalPolicy.RETAIN,
        )

        self.worker_policy = iam.ManagedPolicy(
            self,
            "WorkerPolicy",
            managed_policy_name=f"{naming.hyphen}-pipelines-worker",
            description="What the pipelines desktop worker needs. Attach to its role.",
            statements=[
                self._callback_statement("Callbacks"),
                iam.PolicyStatement(
                    sid="DesktopJobs",
                    actions=[
                        "sqs:ReceiveMessage",
                        "sqs:DeleteMessage",
                        "sqs:ChangeMessageVisibility",
                    ],
                    resources=[self.desktop_jobs.queue_arn],
                ),
                iam.PolicyStatement(
                    sid="Artifacts",
                    actions=["s3:GetObject", "s3:PutObject"],
                    resources=[self.artifacts.arn_for_objects("runs/*")],
                ),
                iam.PolicyStatement(
                    sid="RunRecord",
                    actions=["dynamodb:PutItem"],
                    resources=[self.runs.table_arn],
                ),
                iam.PolicyStatement(
                    sid="AskHarnessRoles",
                    actions=["bedrock-agentcore:InvokeAgentRuntime"],
                    resources=[harness_runtime_arn, f"{harness_runtime_arn}/*"],
                ),
                iam.PolicyStatement(
                    sid="AgentToken",
                    actions=["secretsmanager:GetSecretValue"],
                    resources=[self.agent_token.secret_arn],
                ),
            ],
        )

        CfnOutput(self, "OrchestratorArn", value=self.orchestrator.function_arn)
        CfnOutput(self, "DesktopJobsQueueUrl", value=self.desktop_jobs.queue_url)
        CfnOutput(self, "RunTableName", value=self.runs.table_name)
        CfnOutput(self, "ArtifactBucketName", value=self.artifacts.bucket_name)
        CfnOutput(self, "AgentTokenSecretArn", value=self.agent_token.secret_arn)
        CfnOutput(self, "WorkerPolicyArn", value=self.worker_policy.managed_policy_arn)

    def _callback_statement(self, sid: str | None = None) -> iam.PolicyStatement:
        return iam.PolicyStatement(
            sid=sid,
            actions=list(CALLBACK_ACTIONS),
            resources=[self.orchestrator.function_arn, f"{self.orchestrator.function_arn}:*"],
        )

    def grant_callbacks(self, grantee: iam.IGrantable) -> iam.Grant:
        """Let ``grantee`` heartbeat, complete and fail the orchestrator's callbacks."""
        statement = self._callback_statement()
        return iam.Grant.add_to_principal(
            grantee=grantee, actions=statement.actions, resource_arns=statement.resources
        )
