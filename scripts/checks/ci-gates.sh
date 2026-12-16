#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# CI-gate guard: what CI checks gates the merge (#276). No specification
# governs this: our own design.
#
#   conclusion  every job of .github/workflows/ci.yml other than `conclusion`
#               is in conclusion's `needs`, so no job's failure can pass the
#               one required check. The release rehearsal ran beside the
#               merge without gating it until #211.
#   queue       the functional jobs (lint, guards, fmt, clippy, test,
#               cargo-deny) exist and no job-level `if:` of theirs names
#               merge_group, so the merge queue builds, lints and tests the
#               merged tree. Two pull requests that each passed alone broke
#               main when clippy and the test compile skipped the queue
#               (FerroBRIDGE #2734, FerroTERM #1835, FerroEHR #7350). A step
#               may name merge_group: the test job runs its smoke set there
#               (.claude/memory/merge-queue-light.md).
#
#   scripts/checks/ci-gates.sh               the checkout
#   scripts/checks/ci-gates.sh --root DIR    another checkout
#   scripts/checks/ci-gates.sh --self-test
#
# Exit 0 when clean, 1 naming each finding, 2 on a usage error.

set -euo pipefail

readonly FUNCTIONAL='lint guards fmt clippy test cargo-deny'

# Lists every finding over the workflow file $1.
scan() {
  local file="$1"
  awk -v functional=" $FUNCTIONAL " '
    /^jobs:/ { injobs = 1; next }
    injobs && /^[^[:space:]#]/ { injobs = 0 }
    !injobs { next }
    /^  [A-Za-z0-9_-]+:[[:space:]]*$/ {
      job = $1; sub(/:$/, "", job); jobs[++n] = job; seen[job] = 1; inneeds = 0; next
    }
    job == "conclusion" && /^    needs:[[:space:]]*\[/ {
      list = $0; sub(/^[^[]*\[/, "", list); sub(/\].*$/, "", list)
      k = split(list, parts, /[[:space:],]+/)
      for (i = 1; i <= k; i++) if (parts[i] != "") needed[parts[i]] = 1
      next
    }
    job == "conclusion" && /^    needs:[[:space:]]*[A-Za-z0-9_-]+[[:space:]]*$/ {
      v = $2; needed[v] = 1; next
    }
    job == "conclusion" && /^    needs:[[:space:]]*$/ { inneeds = 1; next }
    inneeds && /^      - / { v = $2; needed[v] = 1; next }
    inneeds && !/^      / { inneeds = 0 }
    /^    if:/ && /merge_group/ && index(functional, " " job " ") {
      print FILENAME ":" NR ": the functional job " job " skips the merge queue"
    }
    END {
      for (i = 1; i <= n; i++) {
        if (jobs[i] != "conclusion" && !(jobs[i] in needed))
          print FILENAME ": the job " jobs[i] " does not feed conclusion"
      }
      if (!("conclusion" in seen)) print FILENAME ": there is no conclusion job"
      k = split(functional, f, " ")
      for (i = 1; i <= k; i++) if (f[i] != "" && !(f[i] in seen))
        print FILENAME ": the functional job " f[i] " is missing"
    }
  ' "$file"
}

check() {
  local file="$1/.github/workflows/ci.yml" found
  [[ -f "$file" ]] || {
    echo "ci-gates: $file is missing" >&2
    return 1
  }
  found="$(scan "$file")"
  if [[ -n "$found" ]]; then
    echo "ci-gates: CI checks something that does not gate the merge:" >&2
    printf '%s\n' "$found" | sed 's/^/  /' >&2
    return 1
  fi
  echo "ci-gates: OK, every job feeds conclusion and the functional jobs run in the merge queue."
}

self_test() {
  local work tree wf
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' RETURN
  tree="$work/repo"
  mkdir -p "$tree/.github/workflows"
  wf="$tree/.github/workflows/ci.yml"
  fail() {
    echo "ci-gates: self-test FAILED: $*" >&2
    exit 1
  }
  write() {
    local extra_if="$1" needs="$2"
    cat > "$wf" << EOF
name: CI
on:
  merge_group:
jobs:
  lint:
    runs-on: ubuntu-latest
  guards:
    runs-on: ubuntu-latest
  fmt:
    runs-on: ubuntu-latest
  clippy:
    ${extra_if}
    runs-on: ubuntu-latest
    steps:
      - name: x
        run: true
  test:
    runs-on: ubuntu-latest
  cargo-deny:
    runs-on: ubuntu-latest
  e2e:
    if: github.event_name != 'merge_group'
    runs-on: ubuntu-latest
  release-dry-run:
    runs-on: ubuntu-latest
  conclusion:
${needs}
    if: always()
    runs-on: ubuntu-latest
EOF
  }
  local all='    needs:
      - lint
      - guards
      - fmt
      - clippy
      - test
      - cargo-deny
      - e2e
      - release-dry-run'
  write "timeout-minutes: 10" "$all"
  check "$tree" > /dev/null 2>&1 || fail "a gated workflow was refused (an e2e job that skips the queue is not functional)"
  write "timeout-minutes: 10" "    needs: [lint, guards, fmt, clippy, test, cargo-deny, e2e, release-dry-run]"
  check "$tree" > /dev/null 2>&1 || fail "the flow form of needs was refused"
  write "timeout-minutes: 10" "${all%$'\n'*}"
  check "$tree" > /dev/null 2> "$work/err" && fail "a job outside conclusion's needs passed"
  grep -q 'release-dry-run does not feed conclusion' "$work/err" || fail "the ungated job was not named"
  write "if: github.event_name != 'merge_group'" "$all"
  check "$tree" > /dev/null 2> "$work/err" && fail "clippy skipping the merge queue passed"
  grep -q 'functional job clippy skips the merge queue' "$work/err" || fail "the queue skip was not named"
  write "timeout-minutes: 10" "$all"
  sed "s/^      - name: x$/      - name: x\\
        if: github.event_name != 'merge_group'/" "$wf" > "$wf.new" && mv "$wf.new" "$wf"
  grep -q "^        if: github.event_name != 'merge_group'" "$wf" || fail "the step-level fixture was not written"
  check "$tree" > /dev/null 2>&1 || fail "a step of a functional job that skips the merge queue was refused"
  write "timeout-minutes: 10" "$all"
  sed 's/^  cargo-deny:/  deny:/; s/      - cargo-deny/      - deny/' "$wf" > "$wf.new" && mv "$wf.new" "$wf"
  check "$tree" > /dev/null 2> "$work/err" && fail "a renamed functional job passed"
  grep -q 'functional job cargo-deny is missing' "$work/err" || fail "the missing functional job was not named"
  echo "ci-gates: self-test OK (an ungated job, a functional job that skips the queue and a missing functional job refused; both needs forms, a non-functional queue skip and a step-level queue choice passed)."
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
