#!/usr/bin/env bash
# A stand-in for `codex exec --json`. Each run takes the next line of $FAKE_DIR/plan as its
# behavior and prints the event shapes the real CLI prints.
set -u
dir="$FAKE_DIR"
model="" session="" mode=new mcp=""
shift # exec
case "${1:-}" in
  resume) mode=resume; session="$2"; shift 2 ;;
  fork) mode=fork; session="$2"; shift 2 ;;
esac
while [ $# -gt 0 ]; do
  case "$1" in
    -m) model="$2"; shift 2 ;;
    -c) case "$2" in mcp_servers=*) mcp="$2" ;; esac; shift 2 ;;
    *) shift ;;
  esac
done
prompt="$(cat)"
source "$(dirname "$0")/common.sh"
next_behavior
remember_output "$prompt"
record_call "$model" "$mode" "$session" "$prompt"
threads="$dir/threads"
mkdir -p "$threads"
case "$mode" in
  new|fork) session="thread-$count"; : > "$threads/$session" ;;
  resume) [ -e "$threads/$session" ] || { echo "Error: thread $session not found" >&2; exit 1; } ;;
esac
echo "{\"type\":\"thread.started\",\"thread_id\":\"$session\"}"
echo '{"type":"turn.started"}'
failed() { echo "{\"type\":\"turn.failed\",\"error\":{\"message\":\"$1\"}}"; exit 1; }
case "$behavior" in
  403) failed "unexpected status 403 Forbidden: {\\\"message\\\": \\\"User is not authorized\\\"}" ;;
  404) failed "unexpected status 404 Not Found: {\\\"message\\\": \\\"Model not found\\\"}" ;;
  invalid) failed "The provided model identifier is invalid." ;;
  429) failed "exceeded retry limit, last status: 429 Too Many Requests. Try again later." ;;
  expired) failed "unexpected status 403 Forbidden: The security token included in the request is expired" ;;
  fail) failed "stream disconnected" ;;
  foreign) failed "encrypted summary was created for a different account or provider" ;;
  hang) sleep 300 & echo $! > "$dir/child.pid"; wait ;;
  *)
    act
    echo "{\"type\":\"item.completed\",\"item\":{\"id\":\"item_0\",\"type\":\"agent_message\",\"text\":\"$summary\"}}"
    echo '{"type":"turn.completed","usage":{}}'
    exit 0 ;;
esac
