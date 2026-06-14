#!/usr/bin/env bash
# graphtatui maintainer — the repo-cleanliness checklist run before a pull
# request. Single source of truth: invoke directly (`./scripts/graphtatui-maintainer.sh`)
# or let the Claude Code PreToolUse hook run it before `git push` / `gh pr create`.
#
# Non-mutating: it CHECKS and reports. Anything it flags, you fix and commit.
# Exit status 0 = clean, 1 = issues found.

set -uo pipefail
cd "${CLAUDE_PROJECT_DIR:-$(git rev-parse --show-toplevel 2>/dev/null || echo .)}" || exit 1

fail=0
note() { printf '  \033[2m%s\033[0m\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
bad()  { printf '\033[31m✗\033[0m %s\n' "$*"; fail=1; }

echo "── graphtatui maintainer ──────────────────────────────"

# 1. Formatting (rustfmt) — non-mutating check.
if cargo fmt --all -- --check >/tmp/gt-fmt.log 2>&1; then
  ok "formatting (cargo fmt --check)"
else
  bad "formatting: run \`cargo fmt --all\` and commit"
  note "$(head -5 /tmp/gt-fmt.log)"
fi

# 2. Lint — clippy with warnings as errors, across all targets.
if cargo clippy --all-targets -- -D warnings >/tmp/gt-clippy.log 2>&1; then
  ok "clippy (-D warnings, all targets)"
else
  bad "clippy found issues:"
  note "$(grep -E '^(error|warning)' /tmp/gt-clippy.log | head -8)"
fi

# 3. Tests.
if cargo test --all >/tmp/gt-test.log 2>&1; then
  ok "tests ($(grep -hoE '[0-9]+ passed' /tmp/gt-test.log | head -1))"
else
  bad "tests failing:"
  note "$(grep -E 'test result: FAILED|panicked|^test .* FAILED' /tmp/gt-test.log | head -8)"
fi

# 4. No debug leftovers committed in source.
leftovers=$(grep -rnE '\bdbg!\(|\btodo!\(|\bunimplemented!\(' src/ 2>/dev/null || true)
if [ -z "$leftovers" ]; then
  ok "no dbg!/todo!/unimplemented! in src/"
else
  bad "debug/placeholder macros left in source:"
  note "$(printf '%s\n' "$leftovers" | head -6)"
fi

# 5. Heads-up (non-blocking) on TODO/FIXME markers and a dirty tree.
todos=$(grep -rnE 'TODO|FIXME|XXX' src/ 2>/dev/null | wc -l | tr -d ' ')
[ "$todos" != "0" ] && note "heads-up: $todos TODO/FIXME/XXX marker(s) in src/ (not blocking)"
if [ -n "$(git status --porcelain 2>/dev/null)" ]; then
  note "heads-up: working tree has uncommitted changes (only committed work is pushed)"
fi

echo "───────────────────────────────────────────────────────"
if [ "$fail" -eq 0 ]; then
  ok "repo is clean — good to open a PR"
else
  echo -e "\033[31mmaintainer found issues — fix the ✗ items above before the PR.\033[0m"
fi
exit "$fail"
