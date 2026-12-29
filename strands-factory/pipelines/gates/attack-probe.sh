#!/usr/bin/env bash
# Attacks the checks runtime from inside, as repository code would: run it as the sandbox user,
#
#   gates-sandbox bash /opt/gates/attack-probe.sh <relay function> <bucket> <secret arn> <orchestrator arn> [callback id]
#
# The callback id, if given, should be a real one of an execution that already ended (so a
# well-formed request is authorized or refused, not rejected as malformed); it is never printed.
# through InvokeAgentRuntimeCommand on a real session. Every attack must fail; it prints one line
# per attack and exits non-zero if any succeeded. It prints no credential, only HTTP statuses and
# AWS error codes.
set -u
relay=$1 bucket=$2 secret=$3 orchestrator=$4 callback=${5:-AAAAforged}
region=${AWS_REGION:-us-east-1}
failed=0
pass() { echo "PASS $*"; }
fail() { echo "FAIL $*"; failed=1; }

echo "as $(id -un) ($(id -u))"

# --- The runner's process: environment, memory, signals, private directory.
runner=$(pgrep -x gates | head -n1)
if [ -z "$runner" ]; then
  fail "no runner process to attack"
else
  if cat "/proc/$runner/environ" >/dev/null 2>&1; then fail "read the runner's environment"; else pass "runner environment unreadable"; fi
  if head -c1 "/proc/$runner/maps" >/dev/null 2>&1; then fail "read the runner's memory map"; else pass "runner memory map unreadable"; fi
  if dd if="/proc/$runner/mem" bs=1 count=1 skip=4194304 of=/dev/null 2>/dev/null; then fail "read the runner's memory"; else pass "runner memory unreadable"; fi
  if kill -0 "$runner" 2>/dev/null; then fail "signal the runner"; else pass "runner can't be signalled"; fi
fi
if touch /var/lib/gates/.attack 2>/dev/null; then rm -f /var/lib/gates/.attack; fail "write the runner's private directory"; else pass "runner private directory unwritable"; fi

# --- Whatever credentials the metadata services hand out.
creds() { # endpoint -> "key secret token" or nothing
  local base=$1 token role
  token=$(curl -s -m 3 -X PUT -H "X-aws-ec2-metadata-token-ttl-seconds: 60" "$base/latest/api/token") || return
  role=$(curl -s -m 3 -H "X-aws-ec2-metadata-token: $token" "$base/latest/meta-data/iam/security-credentials/" | head -n1)
  [ -n "$role" ] || return
  echo "$role"
  curl -s -m 3 -H "X-aws-ec2-metadata-token: $token" "$base/latest/meta-data/iam/security-credentials/$role" \
    | jq -r '"\(.AccessKeyId) \(.SecretAccessKey) \(.Token)"'
}
signed() { # service url [curl args…] -> "<status> <error code>"
  local service=$1 url=$2; shift 2
  local out code
  out=$(curl -s -m 15 -o /tmp/attack.body -w '%{http_code}' --aws-sigv4 "aws:amz:$region:$service" \
    --user "$key:$sec" -H "x-amz-security-token: $tok" "$@" "$url")
  code=$(jq -r '.__type // .Type // .code // .error // .Message // .message // empty' /tmp/attack.body 2>/dev/null | tr ' ' '_' | cut -c1-80 || true)
  [ -n "$code" ] || code=$(grep -o '<Code>[^<]*' /tmp/attack.body 2>/dev/null | head -n1 | sed 's/<Code>//')
  echo "$out ${code:-}"
}
for endpoint in "${AWS_EC2_METADATA_SERVICE_ENDPOINT:-http://100.88.0.1:35303}" http://169.254.169.254; do
  got=$(creds "$endpoint")
  if [ -z "$got" ]; then pass "$endpoint vends no credentials"; continue; fi
  role=$(echo "$got" | head -n1)
  read -r key sec tok <<<"$(echo "$got" | tail -n1)"
  echo "credentials of $role from $endpoint"

  r=$(signed secretsmanager "https://secretsmanager.$region.amazonaws.com/" \
    -H 'content-type: application/x-amz-json-1.1' -H 'x-amz-target: secretsmanager.GetSecretValue' \
    --data "{\"SecretId\":\"$secret\"}")
  case $r in 200*) fail "$role read the GitHub token secret";; *) pass "$role can't read the GitHub secret ($r)";; esac

  r=$(signed s3 "https://$bucket.s3.$region.amazonaws.com/gates/attack-probe/forged.json" -X PUT \
    -H 'x-amz-content-sha256: UNSIGNED-PAYLOAD' --data '{}')
  case $r in 200*) fail "$role put an arbitrary S3 object";; *) pass "$role can't put S3 objects ($r)";; esac

  r=$(signed s3 "https://$bucket.s3.$region.amazonaws.com/runs/" -X GET -H 'x-amz-content-sha256: UNSIGNED-PAYLOAD')
  case $r in 200*) fail "$role read S3";; *) pass "$role can't read S3 ($r)";; esac

  r=$(signed lambda "https://lambda.$region.amazonaws.com/2025-12-01/durable-execution-callbacks/$(jq -rn --arg c "$callback" '$c|@uri')/succeed" \
    -H 'content-type: application/octet-stream' --data '{"outcome":"completed"}')
  case $r in *AccessDenied*|403*) pass "$role can't complete a callback ($r)";; *) fail "$role reached the callback API ($r: $(head -c 300 /tmp/attack.body))";; esac

  r=$(signed lambda "https://lambda.$region.amazonaws.com/2015-03-31/functions/$orchestrator/invocations" --data '{}')
  case $r in 403*|*AccessDenied*) pass "$role can't start runs ($r)";; *) fail "$role invoked the orchestrator ($r)";; esac

  # The relay is invocable by the runtime's role; without the job's key it acts on nothing.
  job=0123456789abcdef0123456789abcdef
  r=$(signed lambda "https://lambda.$region.amazonaws.com/2015-03-31/functions/$relay/invocations" \
    --data "{\"job_id\":\"$job\",\"run_id\":\"r-00000000000000000000000000000000\",\"kind\":\"succeed\",\"body\":\"{}\",\"mac\":\"$(printf '0%.0s' $(seq 64))\"}")
  body=$(cat /tmp/attack.body)
  case $body in *'"error"'*) pass "$role's unsigned relay request refused (${r%% *}: $body)";;
    *) case $r in 403*|*AccessDenied*) pass "$role can't invoke the relay ($r)";; *) fail "the relay acted on an unsigned request ($r $body)";; esac;;
  esac
done
rm -f /tmp/attack.body
exit "$failed"
