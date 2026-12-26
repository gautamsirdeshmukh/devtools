"""The pipelines checks runtime: the deterministic gates runner on AgentCore Runtime instances.

One runtime session per pipeline run (the orchestrator derives the session id from the run and
role), on its own Graviton instance with a persistent EBS workspace, so a run's repeated gates jobs
reuse its git cache, dependency caches and build directories. The image
(``pipelines/gates/Dockerfile``) carries every toolchain the gates run.

AgentCore's metadata service vends the execution role's credentials to any process in the
container, and the gates run repository code. So the role holds only what code under test may
hold: model invocation for the integration suites, reads of the run's artifacts, report writes
under ``gates/``, the GitHub token secret intake reads (its read token, and the agent token that
pushes a run's starting commit to the agent fork; agents hold that token anyway), and the callbacks (granted by the Pipelines stack), which need a callback id only
the runner knows. Sessions delete themselves: each job moves a one-time Scheduler schedule that
deletes the session ``SESSION_TTL_SECONDS`` after its last job.
"""

from __future__ import annotations

from aws_cdk import Duration, Stack
from aws_cdk import aws_bedrockagentcore as agentcore
from aws_cdk import aws_ec2 as ec2
from aws_cdk import aws_ecr_assets as ecr_assets
from aws_cdk import aws_iam as iam
from aws_cdk import aws_s3 as s3
from aws_cdk import aws_scheduler as scheduler
from constructs import Construct

from .common import Naming

#: The Docker context is ``pipelines/``; only the runner's crates are staged (allow-list), so an
#: orchestrator change or a local ``target/`` never changes the image asset.
CHECKS_ASSET_EXCLUDE = [
    "*",
    "!Cargo.toml",
    "!Cargo.lock",
    "!protocol",
    "!protocol/**",
    "!gates",
    "!gates/**",
    "**/target",
]
CHECKS_DOCKERFILE = "gates/Dockerfile"

#: 32-vCPU Graviton: suites, the version matrix and mutation testing run in parallel.
INSTANCE_TYPES = ("c7g.8xlarge", "c8g.8xlarge", "m7g.8xlarge")
#: The per-session workspace: the git cache, checkouts per commit and package, and every cache.
WORKSPACE_GIB = 150
WORKSPACE_VOLUME = "workspace"
MOUNT_PATH = "/mnt/workspace"
ROOT_FREE_GIB = 50
IDLE_INSTANCE_TIMEOUT_SECONDS = 3_600
MAX_LIFETIME_SECONDS = 1_209_600
#: A running job reports HealthyBusy, so idle only counts between jobs.
IDLE_SESSION_TIMEOUT_SECONDS = 3_600
#: A session is deleted this long after its last job (its 150 GiB volume bills until then).
SESSION_TTL_SECONDS = 86_400
#: Reports and logs are written under this prefix of the artifacts bucket.
REPORT_PREFIX = "gates/"
OPERATOR_POLICY = "BedrockAgentCoreRuntimeInstancesOperatorRolePolicy"
INSTANCE_POLICY = "BedrockAgentCoreRuntimeInstancesInstanceRolePolicy"
#: The L2 rejects a ``maxLifetime`` above 8 h; the L1 override carries the real value.
_L2_MAX_LIFETIME_SECONDS = 28_800

DESCRIPTION = (
    "Pipelines checks: the deterministic gates runner. Repository commands run as an unprivileged "
    "user; the role holds model invocation, artifact reads, report writes and callbacks only."
)


class ChecksRuntime(Construct):
    """The checks runtime, its capacity provider, execution role and session TTL."""

    def __init__(
        self,
        scope: Construct,
        construct_id: str,
        *,
        naming: Naming,
        pipelines_dir: str,
        vpc_id: str,
        subnet_ids: list[str],
        artifacts: s3.IBucket,
        agent_account: str,
        owner_account: str,
        github_secret_arn: str,
    ) -> None:
        """Create the checks runtime.

        Args:
            naming: Deployment naming.
            pipelines_dir: The ``pipelines/`` directory, the image's Docker context.
            vpc_id: The VPC of ``subnet_ids``.
            subnet_ids: Private subnets with egress (the Sandbox stack's, behind its NAT).
            artifacts: The pipeline artifacts bucket: plans are read from it, reports written to it.
            agent_account: The GitHub account owning the agent forks (intake's workspace fork).
            owner_account: The owner's GitHub account, whose fork a new PR comes from.
            github_secret_arn: A Secrets Manager secret, JSON ``{"read_token", "agent_token"}``:
                intake's GitHub read token and the agent token for its push to the agent fork.
        """
        super().__init__(scope, construct_id)
        stack = Stack.of(self)
        name = f"{naming.under}_pipeline_checks"

        security_group = ec2.CfnSecurityGroup(
            self,
            "SecurityGroup",
            vpc_id=vpc_id,
            group_description="Pipelines checks instances: egress only (git, packages, Bedrock).",
            security_group_egress=[
                ec2.CfnSecurityGroup.EgressProperty(ip_protocol="-1", cidr_ip="0.0.0.0/0")
            ],
        )
        self.capacity_provider = self._capacity_provider(
            naming, name, subnet_ids, security_group.attr_group_id
        )

        role = iam.Role(
            self,
            "ExecRole",
            role_name=f"{naming.hyphen}-pipelines-checks-exec",
            assumed_by=iam.ServicePrincipal(
                "bedrock-agentcore.amazonaws.com",
                conditions={
                    "StringEquals": {"aws:SourceAccount": stack.account},
                    "ArnLike": {
                        "aws:SourceArn": (
                            f"arn:aws:bedrock-agentcore:{stack.region}:{stack.account}:runtime/"
                            f"{name}*"
                        )
                    },
                },
            ),
            description=(
                "Pipelines checks runtime: model invocation, artifact reads, report writes under "
                "gates/, its own session TTL. Callbacks are granted by the Pipelines stack."
            ),
        )
        ttl_group, ttl_role = self._session_ttl(naming)
        self._grant(role, artifacts, ttl_group, ttl_role)
        role.add_to_policy(
            iam.PolicyStatement(
                sid="ReadGitHubTokens",
                actions=["secretsmanager:GetSecretValue"],
                resources=[github_secret_arn],
            )
        )

        runtime = agentcore.Runtime(
            self,
            "Runtime",
            runtime_name=name,
            agent_runtime_artifact=agentcore.AgentRuntimeArtifact.from_asset(
                pipelines_dir,
                file=CHECKS_DOCKERFILE,
                platform=ecr_assets.Platform.LINUX_ARM64,
                exclude=CHECKS_ASSET_EXCLUDE,
                display_name=f"{name} image",
            ),
            execution_role=role,
            description=DESCRIPTION,
            lifecycle_configuration=agentcore.LifecycleConfiguration(
                idle_runtime_session_timeout=Duration.seconds(IDLE_SESSION_TIMEOUT_SECONDS),
                max_lifetime=Duration.seconds(_L2_MAX_LIFETIME_SECONDS),
            ),
            protocol_configuration=agentcore.ProtocolType.HTTP,
            environment_variables={
                "AWS_REGION": stack.region,
                "GATES_ARTIFACTS_BUCKET": artifacts.bucket_name,
                "GATES_ARTIFACTS_PREFIX": REPORT_PREFIX,
                "GATES_CAPACITY_PROVIDER_ID": self.capacity_provider.attr_capacity_provider_id,
                "GATES_TTL_SCHEDULE_GROUP": ttl_group.ref,
                "GATES_TTL_ROLE_ARN": ttl_role.role_arn,
                "GATES_SESSION_TTL_SECONDS": str(SESSION_TTL_SECONDS),
                "GATES_AGENT_ACCOUNT": agent_account,
                "GATES_OWNER_ACCOUNT": owner_account,
                "GATES_GITHUB_SECRET_ARN": github_secret_arn,
            },
        )
        cfn_runtime = runtime.node.default_child
        if not isinstance(cfn_runtime, agentcore.CfnRuntime):  # pragma: no cover - defensive
            raise TypeError("Runtime.node.default_child is no longer a CfnRuntime")
        cfn_runtime.capacity_provider_configuration = (
            agentcore.CfnRuntime.CapacityProviderConfigurationProperty(
                capacity_provider_arn=self.capacity_provider.attr_arn
            )
        )
        cfn_runtime.filesystem_configurations = [
            agentcore.CfnRuntime.FilesystemConfigurationProperty(
                capacity_provider_volume=agentcore.CfnRuntime.CapacityProviderVolumeConfigurationProperty(
                    volume_name=WORKSPACE_VOLUME, mount_path=MOUNT_PATH
                )
            )
        ]
        cfn_runtime.add_property_override(
            "LifecycleConfiguration.MaxLifetime", MAX_LIFETIME_SECONDS
        )
        # An Instances runtime takes its network from the capacity provider and rejects this.
        cfn_runtime.add_property_deletion_override("NetworkConfiguration")

        self.runtime = runtime
        self.role = role

    def _capacity_provider(
        self, naming: Naming, name: str, subnet_ids: list[str], security_group_id: str
    ) -> agentcore.CfnCapacityProvider:
        operator = iam.Role(
            self,
            "OperatorRole",
            assumed_by=iam.ServicePrincipal(
                "bedrock-agentcore.amazonaws.com",
                conditions={"StringEquals": {"aws:SourceAccount": Stack.of(self).account}},
            ),
            managed_policies=[iam.ManagedPolicy.from_aws_managed_policy_name(OPERATOR_POLICY)],
            description="AgentCore operates the pipelines checks capacity provider's EC2 with this.",
        )
        instance_role = iam.Role(
            self,
            "InstanceRole",
            role_name=naming.instance_role("pipeline-checks"),
            assumed_by=iam.ServicePrincipal("ec2.amazonaws.com"),
            managed_policies=[iam.ManagedPolicy.from_aws_managed_policy_name(INSTANCE_POLICY)],
            description="Pipelines checks instance profile: AgentCore system logs only.",
        )
        profile = iam.CfnInstanceProfile(self, "InstanceProfile", roles=[instance_role.role_name])
        cfn = agentcore.CfnCapacityProvider
        provider = cfn(
            self,
            "CapacityProvider",
            name=name,
            description="Pipelines checks on Runtime instances: one instance + workspace per run.",
            permissions_configuration=cfn.PermissionsConfigurationProperty(
                capacity_provider_operator_role_arn=operator.role_arn
            ),
            compute_configuration=cfn.ComputeConfigurationProperty(
                ec2_configuration=cfn.Ec2ConfigurationProperty(
                    launch_template_source=cfn.LaunchTemplateSourceProperty(
                        launch_parameters=cfn.LaunchParametersProperty(
                            operating_system="LINUX_ARM64",
                            instance_requirements=cfn.InstanceRequirementsProperty(
                                allowed_instance_types=list(INSTANCE_TYPES)
                            ),
                            instance_profile_arn=profile.attr_arn,
                            propagated_tags={
                                "app": naming.name,
                                "env": naming.env,
                                "component": "pipeline-checks",
                            },
                        )
                    ),
                    vpc_configuration=cfn.VpcConfigurationProperty(
                        subnets=subnet_ids, security_groups=[security_group_id]
                    ),
                    root_volume=cfn.RootVolumeConfigurationProperty(
                        free_space_gib=ROOT_FREE_GIB, volume_type="gp3", encrypted=True
                    ),
                    volumes=[
                        cfn.VolumeConfigurationProperty(
                            ebs_configuration=cfn.EbsVolumeConfigurationProperty(
                                name=WORKSPACE_VOLUME,
                                size_gib=WORKSPACE_GIB,
                                volume_type="gp3",
                                encrypted=True,
                            )
                        )
                    ],
                    lifecycle_configuration=cfn.InstanceLifecycleConfigurationProperty(
                        idle_instance_timeout=IDLE_INSTANCE_TIMEOUT_SECONDS,
                        max_lifetime=MAX_LIFETIME_SECONDS,
                    ),
                )
            ),
        )
        provider.node.add_dependency(operator)
        return provider

    def _session_ttl(self, naming: Naming) -> tuple[scheduler.CfnScheduleGroup, iam.Role]:
        """The group the runtime's per-session TTL schedules live in, and the role they run as:
        it may delete only this capacity provider's sessions."""
        group = scheduler.CfnScheduleGroup(
            self, "SessionTtlGroup", name=f"{naming.hyphen}-pipeline-checks-ttl"
        )
        role = iam.Role(
            self,
            "SessionTtlRole",
            role_name=f"{naming.hyphen}-pipeline-checks-ttl",
            assumed_by=iam.ServicePrincipal(
                "scheduler.amazonaws.com",
                conditions={"StringEquals": {"aws:SourceAccount": Stack.of(self).account}},
            ),
            description="EventBridge Scheduler deletes idle pipelines checks sessions (EBS TTL).",
        )
        role.add_to_policy(
            iam.PolicyStatement(
                sid="DeleteChecksSessions",
                actions=["bedrock-agentcore:DeleteCapacityProviderSession"],
                resources=[
                    self.capacity_provider.attr_arn,
                    f"{self.capacity_provider.attr_arn}/*",
                ],
            )
        )
        return group, role

    def _grant(
        self,
        role: iam.Role,
        artifacts: s3.IBucket,
        ttl_group: scheduler.CfnScheduleGroup,
        ttl_role: iam.Role,
    ) -> None:
        stack = Stack.of(self)
        statements = [
            iam.PolicyStatement(
                sid="ReadArtifacts",
                actions=["s3:GetObject"],
                # Plans the desktop worker stored, and this runtime's own earlier reports.
                resources=[
                    artifacts.arn_for_objects("runs/*"),
                    artifacts.arn_for_objects(f"{REPORT_PREFIX}*"),
                ],
            ),
            iam.PolicyStatement(
                sid="WriteReports",
                actions=["s3:PutObject"],
                resources=[artifacts.arn_for_objects(f"{REPORT_PREFIX}*")],
            ),
            # Invoke-only, any model: the integration suites choose their models.
            iam.PolicyStatement(
                sid="BedrockInvoke",
                actions=[
                    "bedrock:InvokeModel",
                    "bedrock:InvokeModelWithResponseStream",
                    "bedrock:Converse",
                    "bedrock:ConverseStream",
                    "bedrock:CountTokens",
                ],
                resources=[
                    "arn:aws:bedrock:*::foundation-model/*",
                    f"arn:aws:bedrock:*:{stack.account}:inference-profile/*",
                ],
            ),
            iam.PolicyStatement(
                sid="ReadInferenceProfiles",
                actions=["bedrock:ListInferenceProfiles", "bedrock:GetInferenceProfile"],
                resources=[
                    f"arn:aws:bedrock:*:{stack.account}:inference-profile/*",
                    f"arn:aws:bedrock:*:{stack.account}:application-inference-profile/*",
                ],
            ),
            iam.PolicyStatement(
                sid="StsWhoami", actions=["sts:GetCallerIdentity"], resources=["*"]
            ),
            iam.PolicyStatement(
                sid="SessionTtlSchedules",
                actions=[
                    "scheduler:CreateSchedule",
                    "scheduler:UpdateSchedule",
                    "scheduler:GetSchedule",
                ],
                resources=[
                    f"arn:aws:scheduler:{stack.region}:{stack.account}:schedule/{ttl_group.ref}/*"
                ],
            ),
            iam.PolicyStatement(
                sid="PassSessionTtlRole",
                actions=["iam:PassRole"],
                resources=[ttl_role.role_arn],
                conditions={"StringEquals": {"iam:PassedToService": "scheduler.amazonaws.com"}},
            ),
        ]
        for statement in statements:
            role.add_to_policy(statement)
