#!/usr/bin/env bash
# A stand-in for `claude -p --output-format stream-json`. Each run takes the next line of
# $FAKE_DIR/plan as its behavior and prints the event shapes the real CLI prints.
set -u
dir="$FAKE_DIR"
model="" session="" mode="" fork=0 mcp="" tools=""
while [ $# -gt 0 ]; do
  case "$1" in
    --model) model="$2"; shift 2 ;;
    --session-id) session="$2"; mode=new; shift 2 ;;
    --resume) session="$2"; mode=resume; shift 2 ;;
    --fork-session) fork=1; shift ;;
    --mcp-config) mcp="$2"; shift 2 ;;
    --allowedTools) tools="$2"; shift 2 ;;
    *) shift ;;
  esac
done
prompt="$(cat)"
source "$(dirname "$0")/common.sh"
next_behavior
remember_output "$prompt"
[ "$fork" = 1 ] && mode=fork
record_call "$model" "$mode" "$session" "$prompt"
projects="$dir/home/projects/p"
mkdir -p "$projects"
case "$mode" in
  new)
    if [ -e "$projects/$session.jsonl" ]; then
      echo "Error: Session ID $session is already in use." >&2; exit 1
    fi
    : > "$projects/$session.jsonl" ;;
  resume|fork)
    if [ ! -e "$projects/$session.jsonl" ]; then
      echo "No conversation found with session ID: $session" >&2; exit 1
    fi
    if [ "$mode" = fork ]; then session="fork-$count"; : > "$projects/$session.jsonl"; fi ;;
esac
init_model="$model"
[ "$behavior" = restricted ] && init_model="claude-opus-5-6"
echo "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"$session\",\"model\":\"$init_model\",\"permissionMode\":\"dontAsk\"}"
result() { echo "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":$1,\"api_error_status\":$2,\"result\":\"$3\",\"session_id\":\"$session\"}"; }
case "$behavior" in
  restricted)
    echo "{\"type\":\"system\",\"subtype\":\"informational\",\"content\":\"Model \\\"$model\\\" is restricted by your organization's settings. Using claude-opus-5-6 instead.\",\"model_restriction\":{\"requested_model\":\"$model\",\"effective_model\":\"claude-opus-5-6\"}}"
    sleep 300 ;;
  403) result true 403 "API Error: 403 User is not authorized to perform: bedrock:InvokeModelWithResponseStream with an explicit deny"; exit 1 ;;
  404) result true 404 "The model $model is not available on your bedrock deployment."; exit 1 ;;
  429)
    echo '{"type":"system","subtype":"api_retry","attempt":1,"max_retries":10,"retry_delay_ms":536,"error_status":429,"error":"rate_limit"}'
    sleep 300 ;;
  expired) result true 403 "API Error: 403 The security token included in the request is expired"; exit 1 ;;
  signin) result true null "Error: please sign in again"; exit 1 ;;
  fail) result true null "boom"; exit 1 ;;
  hang) sleep 300 & echo $! > "$dir/child.pid"; wait ;;
  *)
    act
    result false null "$summary"; exit 0 ;;
esac
