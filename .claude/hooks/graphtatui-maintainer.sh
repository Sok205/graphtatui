#!/usr/bin/env bash
# Claude Code PreToolUse(Bash) hook: before a command that opens/pushes a PR
# (`git push` or `gh pr create`), run the graphtatui maintainer checklist and
# DENY the command if the repo isn't clean — so a PR is never opened over
# unformatted, lint-dirty, or failing code.
#
# Receives the tool call as JSON on stdin; emits a PreToolUse permission decision
# as JSON on stdout (see https://code.claude.com/docs/en/hooks.md).

set -uo pipefail

input=$(cat)

# Only gate PR-opening / push commands; everything else passes straight through.
if ! printf '%s' "$input" | grep -qE 'gh[[:space:]]+pr[[:space:]]+create|git[[:space:]]+push'; then
  exit 0
fi

root="${CLAUDE_PROJECT_DIR:-$(pwd)}"
script="$root/scripts/graphtatui-maintainer.sh"
[ -x "$script" ] || { exit 0; }  # no maintainer in this repo → don't interfere

if report=$("$script" 2>&1); then
  # Clean — allow the push/PR.
  exit 0
fi

# Not clean — deny with the report as the reason. Escape for JSON embedding.
reason=$(printf 'graphtatui-maintainer blocked this PR/push — fix these first:\n\n%s' "$report" \
  | python3 -c 'import json,sys; print(json.dumps(sys.stdin.read()))' 2>/dev/null) \
  || reason='"graphtatui-maintainer blocked this PR/push; run ./scripts/graphtatui-maintainer.sh to see why."'

printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":%s}}\n' "$reason"
exit 0
