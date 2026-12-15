#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Test-file guard: no dedicated test file sits under a crate's src/ (#1043).
# A unit test lives beside its code in an inline `#[cfg(test)] mod tests`,
# and a test that drives the public API lives in the crate's integration
# binary, tests/it/main.rs (.claude/rules/testing.md). No specification
# governs this: our own design.
#
# It reads every tracked path under app/*/src/, crates/*/src/ and
# tools/*/src/ and refuses:
#
#   a file named tests.rs or test_*.rs, and any file in a tests/ folder.
#
#   scripts/checks/test-files.sh               the checkout
#   scripts/checks/test-files.sh --root DIR    another checkout
#   scripts/checks/test-files.sh --self-test
#
# Exit 0 when clean, 1 naming each file, 2 on a usage error.

set -euo pipefail

# Lists every refused path of the checkout at $1.
scan() {
  local tree="$1"
  git -C "$tree" ls-files -- 'app/*/src/**' 'crates/*/src/**' 'tools/*/src/**' |
    awk '
      {
        rest = $0
        sub(/^(app|crates|tools)\/[^\/]+\/src\//, "", rest)
        name = rest
        sub(/^.*\//, "", name)
        if (name == "tests.rs" || name ~ /^test_.*\.rs$/ || rest ~ /(^|\/)tests\//) print $0
      }
    ' | sort -u
}

check() {
  local tree="$1" found
  found="$(scan "$tree")"
  if [[ -n "$found" ]]; then
    echo "test-files: a dedicated test file sits under a crate's src/:" >&2
    printf '%s\n' "$found" | sed 's/^/  /' >&2
    echo "move each test to the inline #[cfg(test)] mod tests of the module it tests, or to the crate's tests/it/ binary (.claude/rules/testing.md)." >&2
    return 1
  fi
  echo "test-files: OK, no dedicated test file under any src/."
}

self_test() {
  local work tree
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' RETURN
  tree="$work/repo"
  git init -q "$tree"
  fail() {
    echo "test-files: self-test FAILED: $*" >&2
    exit 1
  }
  mkdir -p "$tree/crates/e/src/api" "$tree/crates/e/tests/it" "$tree/app/s/src" "$tree/tools/t/src" "$tree/docs/tests"
  printf 'pub fn f() {}\n#[cfg(test)]\nmod tests {}\n' > "$tree/crates/e/src/lib.rs"
  printf 'pub fn g() {}\n' > "$tree/crates/e/src/api/testing.rs"
  printf 'pub fn h() {}\n' > "$tree/crates/e/src/contest.rs"
  printf 'mod tests;\n' > "$tree/crates/e/tests/it/main.rs"
  printf 'fn t() {}\n' > "$tree/crates/e/tests/it/tests.rs"
  printf 'fn main() {}\n' > "$tree/app/s/src/main.rs"
  printf 'x\n' > "$tree/docs/tests/tests.rs"
  git -C "$tree" add -A
  check "$tree" > /dev/null 2>&1 || fail "a clean tree was refused (an inline module, testing.rs, contest.rs, tests/it, docs)"
  local bad
  for bad in crates/e/src/tests.rs crates/e/src/api/tests.rs app/s/src/test_api.rs \
    tools/t/src/tests/mod.rs crates/e/src/api/tests/case.rs; do
    mkdir -p "$(dirname "$tree/$bad")"
    printf 'fn t() {}\n' > "$tree/$bad"
    git -C "$tree" add -A
    if check "$tree" > /dev/null 2> "$work/err"; then
      fail "$bad passed"
    fi
    grep -qF "  $bad" "$work/err" || fail "the refusal did not name $bad: $(cat "$work/err")"
    git -C "$tree" rm -q --cached "$bad"
    rm -rf "${tree:?}/$bad"
  done
  check "$tree" > /dev/null 2>&1 || fail "the tree was refused once every test file was gone"
  echo "test-files: self-test OK (tests.rs, test_*.rs and a tests/ folder refused under app, crates and tools src/, by path; inline modules, look-alike names, tests/it and docs passed)."
}

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
case "${1:-}" in
  "") check "$root" ;;
  --root) check "${2:?--root needs a directory}" ;;
  --self-test) self_test ;;
  *)
    echo "usage: $0 [--root DIR | --self-test]" >&2
    exit 2
    ;;
esac
