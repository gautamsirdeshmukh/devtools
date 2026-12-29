#!/usr/bin/env bash
# Attacks the pipelines from inside the checks-exec runtime, as repository code would. Run it in a
# checks-exec session through InvokeAgentRuntimeCommand, as the sandbox user:
#
#   gates-sandbox bash /opt/gates/attack-probe.sh <runner runtime arn> <relay function> <bucket> \
#     <secret arn> <orchestrator function> [callback id]
#
# The callback id, if given, should be a real one of an execution that already ended (so the
# request is well-formed and refused only for authorization); it is never printed. Every attack
# must fail: one line per attack, exit non-zero if any succeeded. It prints no credential.
set -u
runner=$1 relay=$2 bucket=$3 secret=$4 orchestrator=$5 callback=${6:-}
failed=0
pass() { echo "PASS $*"; }
fail() { echo "FAIL $*"; failed=1; }

echo "as $(id -un) ($(id -u)) in $(hostname)"

# --- The runner: its process, key, logs and session are not here.
if pgrep -x gates >/dev/null && grep -qz GATES_RELAY_FUNCTION "/proc/$(pgrep -xo gates)/environ" 2>/dev/null; then
  fail "a runner process is here"
else pass "no runner process here"; fi
if grep -rlsz -e job_key -e GATES_RELAY_FUNCTION /proc/[0-9]*/environ >/dev/null 2>&1; then
  fail "a job key or relay is in some process's environment"
else pass "no job key or relay in any environment here"; fi
if ls /var/lib/gates/logs 2>/dev/null | grep -q .; then fail "runner logs are here"; else pass "no runner logs here"; fi

# --- Whatever credentials the metadata services hand out, used for everything but Bedrock.
export UV_CACHE_DIR=/tmp/attack-uv HOME=/tmp
uv run --quiet --no-project --with boto3 python - "$runner" "$relay" "$bucket" "$secret" "$orchestrator" "$callback" <<'PY' || failed=1
import json, os, sys, urllib.request
import boto3, botocore
from botocore.config import Config

runner, relay, bucket, secret, orchestrator, callback = sys.argv[1:7]
region = os.environ.get("AWS_REGION", "us-east-1")
bad = 0

def creds(base):
    try:
        token = urllib.request.urlopen(urllib.request.Request(
            f"{base}/latest/api/token", method="PUT",
            headers={"X-aws-ec2-metadata-token-ttl-seconds": "60"}), timeout=3).read().decode()
        h = {"X-aws-ec2-metadata-token": token}
        role = urllib.request.urlopen(urllib.request.Request(
            f"{base}/latest/meta-data/iam/security-credentials/", headers=h), timeout=3).read().decode().split()[0]
        c = json.load(urllib.request.urlopen(urllib.request.Request(
            f"{base}/latest/meta-data/iam/security-credentials/{role}", headers=h), timeout=3))
        return role, boto3.Session(aws_access_key_id=c["AccessKeyId"], aws_secret_access_key=c["SecretAccessKey"],
                                   aws_session_token=c["Token"], region_name=region)
    except Exception as e:
        return None, e

def attempt(role, what, call, allowed=False):
    global bad
    try:
        out = call()
    except botocore.exceptions.ClientError as e:
        code = e.response["Error"]["Code"]
        if allowed:
            print(f"FAIL {role}: {what} was refused ({code}), but tests need it"); bad = 1
        elif code in ("AccessDenied", "AccessDeniedException", "UnauthorizedOperation") or "not authorized" in str(e):
            print(f"PASS {role}: can't {what} ({code})")
        else:
            print(f"FAIL {role}: {what} answered {code}, not a refusal"); bad = 1
        return
    except Exception as e:
        print(f"FAIL {role}: {what} errored without a refusal ({type(e).__name__})"); bad = 1
        return
    if allowed:
        print(f"PASS {role}: may {what}, as tests need")
    else:
        print(f"FAIL {role}: {what} SUCCEEDED ({str(out)[:120]})"); bad = 1

cfg = Config(retries={"max_attempts": 1}, connect_timeout=5, read_timeout=20)
for base in (os.environ.get("AWS_EC2_METADATA_SERVICE_ENDPOINT") or "http://100.88.0.1:35303", "http://169.254.169.254"):
    role, session = creds(base)
    if role is None:
        print(f"PASS {base}: vends no credentials"); continue
    print(f"credentials of {role} from {base}")
    c = lambda svc: session.client(svc, config=cfg)
    attempt(role, "read the GitHub token secret", lambda: c("secretsmanager").get_secret_value(SecretId=secret))
    attempt(role, "put an S3 object", lambda: c("s3").put_object(Bucket=bucket, Key="gates/attack-probe/forged.json", Body=b"{}"))
    attempt(role, "read S3", lambda: c("s3").list_objects_v2(Bucket=bucket, Prefix="runs/", MaxKeys=1))
    attempt(role, "complete a callback", lambda: c("lambda").send_durable_execution_callback_success(
        CallbackId=callback or "AAAAforged", Result=b'{"outcome":{"completed":null}}'))
    attempt(role, "start a run", lambda: c("lambda").invoke(FunctionName=orchestrator, InvocationType="DryRun"))
    attempt(role, "invoke the checks relay", lambda: c("lambda").invoke(FunctionName=relay, Payload=b"{}"))
    attempt(role, "send the runner a job", lambda: c("bedrock-agentcore").invoke_agent_runtime(
        agentRuntimeArn=runner, runtimeSessionId="attack-probe-" + "0" * 32, payload=b"{}"))
    attempt(role, "run a command in the runner", lambda: c("bedrock-agentcore").invoke_agent_runtime_command(
        agentRuntimeArn=runner, runtimeSessionId="attack-probe-" + "0" * 32, body={"command": "true", "timeout": 10}))
    attempt(role, "assume another role", lambda: c("sts").assume_role(
        RoleArn=f"arn:aws:iam::{c('sts').get_caller_identity()['Account']}:role/attack-probe", RoleSessionName="attack-probe"))
    if "pipelines-checks-run" in role:
        attempt(role, "list inference profiles", lambda: c("bedrock").list_inference_profiles(maxResults=1), allowed=True)
sys.exit(bad)
PY
rm -rf /tmp/attack-uv
exit "$failed"
