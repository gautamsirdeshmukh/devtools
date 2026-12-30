"""PipelinesStack: the pipelines orchestrator and everything only it uses.

The orchestrator is a Rust Lambda durable function (``pipelines/orchestrator``, built with
cargo-lambda to a ``bootstrap`` binary). One durable execution is one pipeline run. It dispatches
every job the same way: it creates a callback, hands the job to its executor, and suspends until
the executor completes the callback.

- Desktop jobs go on an SQS queue that the cloud desktop worker long-polls, because the desktop
  takes no inbound traffic. A message the worker can't take after three receives lands in the DLQ.
- Sandbox jobs (intake and the deterministic gates) invoke the checks dispatcher, which sends
  intake to the intake function (the only holder of intake's GitHub tokens; it runs no repository
  code) and gates jobs to the checks runtime this stack owns (``pipelines_checks.ChecksRuntime``)
  with a handle and per-job key in place of the callback id. The runtime reports only through the
  checks relay, which verifies each request's signature (``strandly.ops.pipelines.checks``).
  Publish jobs invoke the publish executor in the edges.
- The run table keeps one item per run event (``run_id``, ``seq``), kept past the stack.
- The control table keeps runs, packets (each written by the orchestrator with the callback it
  waits on), watched pull requests and the trigger poller's state (``strandly.ops.pipelines.store``).
  Its stream feeds delivery.
- The artifacts bucket holds every job's outputs: the desktop worker's under ``runs/<run_id>/``,
  the checks runtime's under ``gates/<run_id>/``. The orchestrator reads both to branch on results;
  the worker reads both to hand them to agents (a gate failure to the fixer).
- The edges: the Pipelines API, delivery, the publish executor and the GitHub triggers
  (``pipelines_edges.py``).

Executors complete callbacks with ``lambda:SendDurableExecutionCallback*`` on the orchestrator.
The checks runtime's grants are made here; the desktop worker runs as an identity outside this
stack, on the cloud desktop; it assumes ``WorkerRole`` (holding the ``WorkerPolicy`` managed policy)
from the desktop's own credentials, and the agents' own-account model hops assume
``AgentBedrockRole``, which can only call Bedrock. The agent token secret holds the agents' fine-grained GitHub token; its
value is set by hand.
"""

from __future__ import annotations

from aws_cdk import ArnFormat, CfnOutput, Duration, RemovalPolicy, Size, Stack
from aws_cdk import aws_dynamodb as dynamodb
from aws_cdk import aws_ecr_assets as ecr_assets
from aws_cdk import aws_iam as iam
from aws_cdk import aws_kms as kms
from aws_cdk import aws_lambda as lambda_
from aws_cdk import aws_logs as logs
from aws_cdk import aws_s3 as s3
from aws_cdk import aws_secretsmanager as secretsmanager
from aws_cdk import aws_sqs as sqs
from constructs import Construct

from .common import Naming
from .pipelines_checks import (
    CHECKS_ASSET_EXCLUDE,
    CHECKS_DOCKERFILE,
    REPORT_PREFIX,
    SESSION_TTL_SECONDS,
    ChecksRuntime,
)
from .pipelines_edges import Edges, PipelinesEdges

#: The alias every invoker starts runs through.
ORCHESTRATOR_ALIAS = "live"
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
#: The longest session the worker and agent Bedrock roles grant.
ROLE_SESSION = Duration.hours(12)

#: The control table's index of runs and watches by kind, newest first.
CONTROL_KIND_INDEX = "by_kind"


def run_table_name(naming: Naming) -> str:
    return f"{naming.hyphen}-pipeline-runs"


def control_table_name(naming: Naming) -> str:
    return f"{naming.hyphen}-pipelines-control"


def orchestrator_name(naming: Naming) -> str:
    return f"{naming.hyphen}-pipelines-orchestrator"


def checks_dispatch_name(naming: Naming) -> str:
    return f"{naming.hyphen}-pipelines-checks-dispatch"


def checks_relay_name(naming: Naming) -> str:
    return f"{naming.hyphen}-pipelines-checks-relay"


def artifacts_bucket_name(naming: Naming, account: str) -> str:
    return f"{naming.hyphen}-pipeline-artifacts-{account}"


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
        edges: PipelinesEdges,
        pipelines_dir: str,
        checks_vpc_id: str,
        checks_subnet_ids: list[str],
        agent_account: str,
        owner_account: str,
        github_secret_arn: str,
        worker_trusted_principals: list[str],
        **kwargs: object,
    ) -> None:
        """Create the orchestrator, the checks runtime, the desktop job queue, the run and control
        tables, the artifacts bucket and the edges.

        Args:
            naming: Deployment naming.
            code_asset_dir: The directory holding the orchestrator's ``bootstrap`` binary.
            edges: The Pipelines API, delivery, publish and trigger settings.
            pipelines_dir: The ``pipelines/`` directory, the checks image's Docker context.
            checks_vpc_id: The VPC the checks instances run in.
            checks_subnet_ids: Its private subnets with egress (the Sandbox stack's).
            agent_account: The GitHub account owning the agent forks.
            owner_account: The owner's GitHub account.
            github_secret_arn: The secret holding intake's GitHub read and agent tokens.
            worker_trusted_principals: The IAM principals (on the cloud desktop) that assume the
                worker role and the agents' Bedrock role.

        Raises:
            ValueError: If a required input is empty.
        """
        super().__init__(scope, construct_id, **kwargs)
        for label, value in (
            ("checks_vpc_id", checks_vpc_id),
            ("checks_subnet_ids", ",".join(checks_subnet_ids)),
            ("agent_account", agent_account),
            ("owner_account", owner_account),
            ("github_secret_arn", github_secret_arn),
            ("worker_trusted_principals", ",".join(worker_trusted_principals)),
        ):
            if not value:
                raise ValueError(f"PipelinesStack needs {label} (pass -c pipelines_{label}=…)")

        self.runs = dynamodb.Table(
            self,
            "RunTable",
            table_name=run_table_name(naming),
            partition_key=dynamodb.Attribute(name="run_id", type=dynamodb.AttributeType.STRING),
            sort_key=dynamodb.Attribute(name="seq", type=dynamodb.AttributeType.NUMBER),
            billing_mode=dynamodb.BillingMode.PAY_PER_REQUEST,
            removal_policy=RemovalPolicy.RETAIN,
            point_in_time_recovery_specification=dynamodb.PointInTimeRecoverySpecification(
                point_in_time_recovery_enabled=True
            ),
        )

        self.control = dynamodb.Table(
            self,
            "ControlTable",
            table_name=control_table_name(naming),
            partition_key=dynamodb.Attribute(name="pk", type=dynamodb.AttributeType.STRING),
            sort_key=dynamodb.Attribute(name="sk", type=dynamodb.AttributeType.STRING),
            billing_mode=dynamodb.BillingMode.PAY_PER_REQUEST,
            stream=dynamodb.StreamViewType.NEW_IMAGE,
            removal_policy=RemovalPolicy.RETAIN,
            point_in_time_recovery_specification=dynamodb.PointInTimeRecoverySpecification(
                point_in_time_recovery_enabled=True
            ),
        )
        self.control.add_global_secondary_index(
            index_name=CONTROL_KIND_INDEX,
            partition_key=dynamodb.Attribute(name="kind", type=dynamodb.AttributeType.STRING),
            sort_key=dynamodb.Attribute(name="created_at", type=dynamodb.AttributeType.STRING),
        )
        self.artifacts = s3.Bucket(
            self,
            "Artifacts",
            bucket_name=artifacts_bucket_name(naming, self.account),
            block_public_access=s3.BlockPublicAccess.BLOCK_ALL,
            object_ownership=s3.ObjectOwnership.BUCKET_OWNER_ENFORCED,
            encryption=s3.BucketEncryption.S3_MANAGED,
            enforce_ssl=True,
            removal_policy=RemovalPolicy.RETAIN,
            # Versioned: an artifact overwritten under the same key (as a stopped attempt once
            # replaced an earlier attempt's transcripts) keeps its earlier version as evidence.
            versioned=True,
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
                    # Earlier versions age out like current ones.
                    noncurrent_version_transitions=[
                        s3.NoncurrentVersionTransition(
                            storage_class=s3.StorageClass.INFREQUENT_ACCESS,
                            transition_after=ARTIFACT_INFREQUENT_ACCESS,
                        )
                    ],
                    noncurrent_version_expiration=ARTIFACT_RETENTION,
                )
            ],
        )
        self.checks = ChecksRuntime(
            self,
            "Checks",
            naming=naming,
            pipelines_dir=pipelines_dir,
            vpc_id=checks_vpc_id,
            subnet_ids=checks_subnet_ids,
            relay_function_name=checks_relay_name(naming),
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

        function_name = orchestrator_name(naming)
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
                "PIPELINES_CONTROL_TABLE": self.control.table_name,
                "PIPELINES_CHECKS_DISPATCH_FUNCTION": checks_dispatch_name(naming),
            },
            log_retention=logs.RetentionDays.ONE_YEAR,
            # A run waits on its owner for days, pinned to the version it started on: a deploy
            # that deleted the previous version would strand every run in flight.
            current_version_options=lambda_.VersionOptions(removal_policy=RemovalPolicy.RETAIN),
        )
        own_arn = self.format_arn(
            service="lambda",
            resource="function",
            resource_name=function_name,
            arn_format=ArnFormat.COLON_RESOURCE_NAME,
        )
        self._orchestrator_arn = own_arn
        # Durable functions are invoked only through a version or alias. Every deploy publishes
        # a version and moves the `live` alias to it; every invoker starts runs through the
        # alias. An execution stays pinned to the version it started on, so a redeploy never
        # changes the code a running execution replays, and old versions are kept.
        self.orchestrator_alias = lambda_.Alias(
            self,
            "OrchestratorLive",
            alias_name=ORCHESTRATOR_ALIAS,
            version=self.orchestrator.current_version,
        )
        live_arn = f"{own_arn}:{ORCHESTRATOR_ALIAS}"
        self.orchestrator_live_arn = live_arn
        # By name, not by reference: the alias depends on this function's configuration.
        self.orchestrator.add_environment("PIPELINES_ORCHESTRATOR_ALIAS_ARN", live_arn)
        self.orchestrator.add_to_role_policy(
            iam.PolicyStatement(
                sid="DurableExecution",
                actions=["lambda:CheckpointDurableExecution", "lambda:GetDurableExecutionState"],
                resources=[own_arn, f"{own_arn}:*"],
            )
        )
        self.orchestrator.add_to_role_policy(
            iam.PolicyStatement(
                sid="InvokeChecksDispatch",
                actions=["lambda:InvokeFunction"],
                resources=[
                    self.format_arn(
                        service="lambda",
                        resource="function",
                        resource_name=checks_dispatch_name(naming),
                        arn_format=ArnFormat.COLON_RESOURCE_NAME,
                    )
                ],
            )
        )
        self.desktop_jobs.grant_send_messages(self.orchestrator)
        # Writes run events; queries only its own last event, so a redriven run's new attempt
        # appends to the run's log (``runlog::RunLog::next_seq``).
        self.runs.grant(self.orchestrator, "dynamodb:PutItem", "dynamodb:Query")
        # Packets: a conditional put, a read to tell its own retried write from another wait, and
        # an update that rebinds a redriven attempt's packet to its callback. Epics also query
        # their unit reports.
        self.control.grant(
            self.orchestrator,
            "dynamodb:PutItem",
            "dynamodb:GetItem",
            "dynamodb:UpdateItem",
            "dynamodb:Query",
        )
        # An epic starts each unit as a durable execution of this same function, and a unit's
        # run wakes its epic by completing the epic's callback.
        self.orchestrator.add_to_role_policy(
            iam.PolicyStatement(
                sid="StartUnitRuns",
                actions=["lambda:InvokeFunction"],
                resources=[own_arn, f"{own_arn}:*"],
            )
        )
        self.orchestrator.add_to_role_policy(
            iam.PolicyStatement(
                sid="WakeEpics",
                actions=["lambda:SendDurableExecutionCallbackSuccess"],
                resources=[own_arn, f"{own_arn}:*"],
            )
        )

        # The orchestrator reads the outputs jobs store, and nothing else in the bucket.
        self.orchestrator.add_to_role_policy(
            iam.PolicyStatement(
                sid="ReadArtifacts",
                actions=["s3:GetObject"],
                resources=[
                    self.artifacts.arn_for_objects("runs/*"),
                    self.artifacts.arn_for_objects("gates/*"),
                ],
            )
        )
        self.edges = Edges(
            self,
            "Edges",
            naming=naming,
            edges=edges,
            orchestrator=self.orchestrator,
            orchestrator_name=function_name,
            orchestrator_live_arn=live_arn,
            control=self.control,
            runs=self.runs,
            artifacts=self.artifacts,
            desktop_jobs=self.desktop_jobs,
        )
        self._checks_edges(
            naming,
            pipelines_dir=pipelines_dir,
            agent_account=agent_account,
            owner_account=owner_account,
            github_secret_arn=github_secret_arn,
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
                # The checks relay stores gate reports and logs under the gates prefix; the
                # fixer reads them to fix what failed. Read only: the worker never writes there.
                iam.PolicyStatement(
                    sid="GateReports",
                    actions=["s3:GetObject"],
                    resources=[self.artifacts.arn_for_objects(f"{REPORT_PREFIX}*")],
                ),
                iam.PolicyStatement(
                    sid="Heartbeat",
                    actions=["s3:PutObject"],
                    resources=[self.artifacts.arn_for_objects("workers/*")],
                ),
                iam.PolicyStatement(
                    sid="RunRecord",
                    actions=["dynamodb:PutItem"],
                    resources=[self.runs.table_arn],
                ),
                iam.PolicyStatement(
                    sid="AgentToken",
                    actions=["secretsmanager:GetSecretValue"],
                    resources=[self.agent_token.secret_arn],
                ),
            ],
        )

        trusted = iam.CompositePrincipal(
            *(iam.ArnPrincipal(arn) for arn in worker_trusted_principals)
        )
        self.worker_role = iam.Role(
            self,
            "WorkerRole",
            role_name=f"{naming.hyphen}-pipelines-worker",
            description="The pipelines desktop worker's own identity.",
            assumed_by=trusted,
            max_session_duration=ROLE_SESSION,
            managed_policies=[self.worker_policy],
        )
        # The agents' `byoa` hops call Bedrock in this account with this role, so neither the
        # worker's role nor the desktop's own credentials ever reach an agent.
        self.agent_bedrock_role = iam.Role(
            self,
            "AgentBedrockRole",
            role_name=f"{naming.hyphen}-pipelines-agent-bedrock",
            description="Bedrock model access for the agents' own-account model hops, and nothing else.",
            assumed_by=trusted,
            max_session_duration=ROLE_SESSION,
            inline_policies={
                "Bedrock": iam.PolicyDocument(
                    statements=[
                        iam.PolicyStatement(
                            sid="InvokeModels",
                            actions=[
                                "bedrock:InvokeModel",
                                "bedrock:InvokeModelWithResponseStream",
                            ],
                            resources=[
                                f"arn:{self.partition}:bedrock:*::foundation-model/*",
                                f"arn:{self.partition}:bedrock:*:{self.account}:inference-profile/*",
                                # Bedrock's OpenAI-compatible Responses API, which codex calls,
                                # authorizes against the account's project.
                                f"arn:{self.partition}:bedrock:*:{self.account}:project/*",
                            ],
                        ),
                        iam.PolicyStatement(
                            sid="ReadInferenceProfiles",
                            actions=[
                                "bedrock:GetInferenceProfile",
                                "bedrock:ListInferenceProfiles",
                            ],
                            resources=["*"],
                        ),
                    ]
                )
            },
        )

        CfnOutput(self, "OrchestratorArn", value=self.orchestrator.function_arn)
        CfnOutput(self, "OrchestratorLiveArn", value=live_arn)
        CfnOutput(self, "DesktopJobsQueueUrl", value=self.desktop_jobs.queue_url)
        CfnOutput(self, "RunTableName", value=self.runs.table_name)
        CfnOutput(self, "ControlTableName", value=self.control.table_name)
        CfnOutput(self, "ArtifactsBucketName", value=self.artifacts.bucket_name)
        CfnOutput(self, "ChecksRuntimeArn", value=checks_arn)
        CfnOutput(self, "AgentTokenSecretArn", value=self.agent_token.secret_arn)
        CfnOutput(self, "WorkerPolicyArn", value=self.worker_policy.managed_policy_arn)
        CfnOutput(self, "WorkerRoleArn", value=self.worker_role.role_arn)
        CfnOutput(self, "AgentBedrockRoleArn", value=self.agent_bedrock_role.role_arn)

    def _checks_edges(
        self,
        naming: Naming,
        *,
        pipelines_dir: str,
        agent_account: str,
        owner_account: str,
        github_secret_arn: str,
    ) -> None:
        """The intake function, the checks dispatcher and the checks relay: everything the checks
        runtime's jobs need that its role must not hold."""
        self.intake = lambda_.DockerImageFunction(
            self,
            "Intake",
            function_name=f"{naming.hyphen}-pipelines-intake",
            description="Pipelines intake: resolves the subject and pushes the run's head to the "
            "agent fork. Holds intake's GitHub tokens; runs no repository code.",
            code=lambda_.DockerImageCode.from_image_asset(
                pipelines_dir,
                file=CHECKS_DOCKERFILE,
                target="intake",
                platform=ecr_assets.Platform.LINUX_ARM64,
                exclude=CHECKS_ASSET_EXCLUDE,
            ),
            architecture=lambda_.Architecture.ARM_64,
            memory_size=3008,
            ephemeral_storage_size=Size.gibibytes(10),
            timeout=Duration.minutes(15),
            retry_attempts=0,
            environment={
                "GATES_ARTIFACTS_BUCKET": self.artifacts.bucket_name,
                "GATES_ARTIFACTS_PREFIX": REPORT_PREFIX,
                "GATES_AGENT_ACCOUNT": agent_account,
                "GATES_OWNER_ACCOUNT": owner_account,
                "GATES_GITHUB_SECRET_ARN": github_secret_arn,
            },
            log_retention=logs.RetentionDays.ONE_YEAR,
        )
        self.intake.add_to_role_policy(
            iam.PolicyStatement(
                sid="ReadGitHubTokens",
                actions=["secretsmanager:GetSecretValue"],
                resources=[github_secret_arn],
            )
        )
        self.intake.add_to_role_policy(
            iam.PolicyStatement(
                sid="WriteReports",
                actions=["s3:PutObject"],
                resources=[self.artifacts.arn_for_objects(f"{REPORT_PREFIX}*")],
            )
        )
        self.grant_callbacks(self.intake)

        self.checks_job_key = kms.Key(
            self,
            "ChecksJobKey",
            description="Derives each checks job's key, which signs the runtime's relay requests.",
            key_spec=kms.KeySpec.HMAC_256,
            key_usage=kms.KeyUsage.GENERATE_VERIFY_MAC,
        )
        checks = self.checks
        common = {
            "PIPELINES_CONTROL_TABLE": self.control.table_name,
            "PIPELINES_ARTIFACTS_BUCKET": self.artifacts.bucket_name,
            "PIPELINES_CHECKS_REPORT_PREFIX": REPORT_PREFIX,
            "PIPELINES_CHECKS_JOB_KEY": self.checks_job_key.key_arn,
        }
        self.checks_dispatch = self.edges.python_function(
            "ChecksDispatch",
            checks_dispatch_name(naming),
            "strandly.ops.pipelines.checks.dispatch_handler",
            "Sends sandbox jobs on: intake to the intake function, gates to the checks runtime.",
            timeout=Duration.seconds(60),
            environment={
                **common,
                "PIPELINES_CHECKS_RUNTIME_ARN": checks.runtime.agent_runtime_arn,
                "PIPELINES_INTAKE_FUNCTION": self.intake.function_name,
                "PIPELINES_CHECKS_CAPACITY_PROVIDER_ID": (
                    checks.capacity_provider.attr_capacity_provider_id
                ),
                "PIPELINES_CHECKS_TTL_GROUP": checks.ttl_group.ref,
                "PIPELINES_CHECKS_TTL_ROLE_ARN": checks.ttl_role.role_arn,
                "PIPELINES_CHECKS_SESSION_TTL_SECONDS": str(SESSION_TTL_SECONDS),
            },
        )
        dispatch = self.checks_dispatch
        self.control.grant(dispatch, "dynamodb:PutItem")
        self.checks_job_key.grant(dispatch, "kms:GenerateMac")
        self.intake.grant_invoke(dispatch)
        runtime_arn = checks.runtime.agent_runtime_arn
        dispatch.add_to_role_policy(
            iam.PolicyStatement(
                sid="InvokeChecksRuntime",
                actions=["bedrock-agentcore:InvokeAgentRuntime"],
                resources=[runtime_arn, f"{runtime_arn}/*"],
            )
        )
        dispatch.add_to_role_policy(
            iam.PolicyStatement(
                sid="SessionTtlSchedules",
                actions=[
                    "scheduler:CreateSchedule",
                    "scheduler:UpdateSchedule",
                    "scheduler:GetSchedule",
                ],
                resources=[
                    f"arn:{self.partition}:scheduler:{self.region}:{self.account}:schedule/"
                    f"{checks.ttl_group.ref}/*"
                ],
            )
        )
        dispatch.add_to_role_policy(
            iam.PolicyStatement(
                sid="PassSessionTtlRole",
                actions=["iam:PassRole"],
                resources=[checks.ttl_role.role_arn],
                conditions={"StringEquals": {"iam:PassedToService": "scheduler.amazonaws.com"}},
            )
        )
        dispatch.add_to_role_policy(
            iam.PolicyStatement(
                sid="FailUnreadableJobs",
                actions=["lambda:SendDurableExecutionCallbackFailure"],
                resources=[self._orchestrator_arn, f"{self._orchestrator_arn}:*"],
            )
        )

        self.checks_relay = self.edges.python_function(
            "ChecksRelay",
            checks_relay_name(naming),
            "strandly.ops.pipelines.checks.relay_handler",
            "The checks runtime's only way to report: verifies each signed request, then acts.",
            timeout=Duration.seconds(30),
            environment=common,
        )
        relay = self.checks_relay
        self.control.grant(relay, "dynamodb:GetItem", "dynamodb:UpdateItem")
        self.checks_job_key.grant(relay, "kms:GenerateMac")
        self.grant_callbacks(relay)
        # What the relay's presigned URLs may do: put a job's reports, read the plans it names.
        relay.add_to_role_policy(
            iam.PolicyStatement(
                sid="PresignReports",
                actions=["s3:PutObject"],
                resources=[self.artifacts.arn_for_objects(f"{REPORT_PREFIX}*")],
            )
        )
        relay.add_to_role_policy(
            iam.PolicyStatement(
                sid="PresignPlans",
                actions=["s3:GetObject"],
                resources=[
                    self.artifacts.arn_for_objects("runs/*"),
                    self.artifacts.arn_for_objects(f"{REPORT_PREFIX}*"),
                ],
            )
        )

    def _callback_statement(self, sid: str | None = None) -> iam.PolicyStatement:
        """The callback grant, on an ARN built from the function's name rather than referenced:
        the checks runtime holds this grant while the orchestrator's environment names the
        runtime, and a reference would make that a dependency cycle."""
        return iam.PolicyStatement(
            sid=sid,
            actions=list(CALLBACK_ACTIONS),
            resources=[self._orchestrator_arn, f"{self._orchestrator_arn}:*"],
        )

    def grant_callbacks(self, grantee: iam.IGrantable) -> iam.Grant:
        """Let ``grantee`` heartbeat, complete and fail the orchestrator's callbacks."""
        statement = self._callback_statement()
        return iam.Grant.add_to_principal(
            grantee=grantee, actions=statement.actions, resource_arns=statement.resources
        )
