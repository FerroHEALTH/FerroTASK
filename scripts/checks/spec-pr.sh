#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# The spec pull request guard (no specification governs it: our own design,
# the owner's decision of 2026-12-13): a normative edit of the two drafts
# lands in a pull request of its own. A change that touches docs/drafts/
# touches nothing else but docs/architecture.md, the generated schemas the
# drafts' tables give (the drafts' own BMM files sit under docs/drafts/) and
# the conformance corpus under conformance/. A change that must reach
# further, such as a draft-bmm generator change or a test that reads a moved
# table, carries the `spec` label, which CI passes as --waived.
#
#   spec-pr.sh [--waived] <base-ref> [head-ref]
#   spec-pr.sh --self-test
#
# The change is read from the diff against the merge base of the two refs.
# This script reads no labels.
#
# Exit 0 when the change passes, 1 when it mixes a draft edit with other
# files, and 2 on a usage error or refs with no merge base.
set -euo pipefail

# The paths a draft change may touch beside docs/drafts/.
readonly ALLOWED='^(docs/drafts/|docs/architecture\.md$|conformance/(tp-cases|cds-cases)/)'

self_test() {
  local script status
  work="$(mktemp -d)"
  trap 'chmod -R u+w "$work" && rm -r -- "$work"' EXIT
  script="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"
  mkdir -p "$work/scripts/checks" "$work/docs/drafts/proc" "$work/conformance/tp-cases" "$work/app"
  cp "$script" "$work/scripts/checks/spec-pr.sh"
  stub_git() {
    git -C "$work" -c user.name=self-test -c user.email=self-test@example.org \
      -c commit.gpgsign=false -c core.hooksPath=/dev/null "$@"
  }
  commit() {
    stub_git add -A
    stub_git commit -q -m "$1"
  }
  branch() {
    stub_git checkout -q main
    stub_git checkout -q -b "$1"
  }
  expect() {
    local name=$1 want=$2 branch=$3 flag=${4:-}
    status=0
    (cd "$work" && bash scripts/checks/spec-pr.sh ${flag:+"$flag"} main "$branch") > "$work/out" 2>&1 || status=$?
    if [[ "$status" -ne "$want" ]]; then
      echo "spec-pr: self-test failed: $name exited $status, wanted $want." >&2
      cat "$work/out" >&2
      exit 1
    fi
  }

  stub_git init -q -b main
  echo text > "$work/docs/drafts/proc/draft.adoc"
  echo code > "$work/app/code.txt"
  echo arch > "$work/docs/architecture.md"
  echo case > "$work/conformance/tp-cases/a.case.json"
  commit "the fork point"

  branch draft-only
  echo more >> "$work/docs/drafts/proc/draft.adoc"
  echo more >> "$work/docs/architecture.md"
  echo more >> "$work/conformance/tp-cases/a.case.json"
  commit "a draft edit with the architecture and the corpus"
  branch mixed
  echo more >> "$work/docs/drafts/proc/draft.adoc"
  echo more >> "$work/app/code.txt"
  commit "a draft edit inside a code change"
  branch code-only
  echo more >> "$work/app/code.txt"
  commit "a code change"

  expect "a draft edit with the architecture and the corpus" 0 draft-only
  expect "a draft edit inside a code change" 1 mixed
  grep -q "app/code.txt" "$work/out" || {
    echo "spec-pr: self-test failed: the refusal did not name app/code.txt." >&2
    exit 1
  }
  expect "a waived draft edit inside a code change" 0 mixed --waived
  expect "a code change" 0 code-only
  echo "spec-pr: self-test passed."
}

if [[ "${1:-}" = "--self-test" && $# -eq 1 ]]; then
  self_test
  exit 0
fi

cd "$(dirname "$0")/../.."

waived=0
if [[ "${1:-}" = "--waived" ]]; then
  waived=1
  shift
fi
if [[ $# -lt 1 || $# -gt 2 || -z "${1:-}" || "${1:-}" = -* ]]; then
  echo "usage: spec-pr.sh [--waived] <base-ref> [head-ref] | --self-test" >&2
  exit 2
fi
base="$1"
head="${2:-HEAD}"

if ! fork="$(git merge-base "$base" "$head")"; then
  echo "spec-pr: $base and $head have no merge base; check out the full history (fetch-depth: 0)." >&2
  exit 2
fi

changed="$(git diff --name-only "$fork" "$head")"
if ! grep -q '^docs/drafts/' <<< "$changed"; then
  echo "spec-pr: OK, the change touches no draft."
  exit 0
fi
outside="$(grep -Ev "$ALLOWED" <<< "$changed" || true)"
if [[ -z "$outside" ]]; then
  echo "spec-pr: OK, a spec change touching the drafts, the architecture and the corpus only."
  exit 0
fi
if [[ "$waived" -eq 1 ]]; then
  echo "spec-pr: OK, the spec label admits these files beside the drafts:"
  echo "$outside"
  exit 0
fi
echo "spec-pr: FAILED; a change to docs/drafts/ lands in a spec pull request of its own. These files lie outside it:" >&2
echo "$outside" >&2
echo "Move them to another pull request, or set the spec label when the draft change needs them." >&2
exit 1
