# Shared by the fake CLIs.

# Sets $count and $behavior from the next line of $dir/plan; the last line repeats.
next_behavior() {
  count=$(( $(cat "$dir/count" 2>/dev/null || echo 0) + 1 ))
  echo "$count" > "$dir/count"
  behavior=$(sed -n "${count}p" "$dir/plan")
  [ -n "$behavior" ] || behavior=$(tail -n 1 "$dir/plan")
}

# Appends model, session mode, session id and the prompt's first line to $dir/calls.
record_call() {
  printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$(printf '%s' "$4" | head -n 1)" >> "$dir/calls"
}

# Sets $out from the prompt. A resumed session already knows its output path, as a real one
# would, so the path is remembered across runs.
remember_output() {
  out=$(printf '%s' "$1" | sed -n 's/.*Write your output as JSON to `\([^`]*\)`.*/\1/p; s/^Your output file \([^ ]*\) is invalid.*/\1/p' | head -n 1)
  if [ -n "$out" ]; then echo "$out" > "$dir/out-path"; else out=$(cat "$dir/out-path" 2>/dev/null); fi
}

# Does the work a successful behavior asks for and sets $summary.
# The output to write: $dir/outputs/<file name> when the kit set one, else $dir/output.json.
source_output() {
  src="$dir/outputs/$(basename "$out")"
  [ -f "$src" ] || src="$dir/output.json"
}

act() {
  summary="did $behavior"
  [ -n "$out" ] && source_output
  case "$behavior" in
    ok|repair) [ -n "$out" ] && cp "$src" "$out" ;;
    bad-output) [ -n "$out" ] && echo '{"not": "the schema"}' > "$out" ;;
    commit) [ -n "$out" ] && cp "$src" "$out"; echo "change $count" > "change-$count.txt"; git add -A && git commit -qm "agent commit $count" ;;
    dirty) [ -n "$out" ] && cp "$src" "$out"; echo "change $count" > "dirty-$count.txt" ;;
    ask:*) [ -n "$out" ] && cp "$src" "$out"; ask_role "${behavior#ask:}" ;;
    ask-first:*) ask_role "${behavior#ask-first:}"; [ -n "$out" ] && cp "$src" "$out" ;;
  esac
}

# Calls the ask tool through the MCP server the CLI was configured with, appending the reply
# to $dir/ask-replies.
ask_role() {
  local program socket
  program=$(printf '%s' "$mcp" | sed -n 's/.*"command":"\([^"]*\)".*/\1/p; s/.*command="\([^"]*\)".*/\1/p' | head -n 1)
  socket=$(printf '%s' "$mcp" | sed -n 's/.*"--socket",[ ]*"\([^"]*\)".*/\1/p' | head -n 1)
  printf '%s\n' "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"ask\",\"arguments\":{\"role\":\"$1\",\"message\":\"why?\"}}}" \
    | "$program" mcp --socket "$socket" >> "$dir/ask-replies"
}
