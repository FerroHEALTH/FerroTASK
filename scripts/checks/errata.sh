#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# The patch guard (docs/architecture.md sections 14.1 and 16; no
# specification governs this: our own design). The issues labelled `errata`
# are the record of every specification defect, contradiction and silence
# and of FerroTASK's decision on it; this guard holds the patches under
# docs/specs/*/patches/ to them:
#
#   name      every patch is <issue>-<slug>.patch, and <issue> is a FerroTASK
#             issue labelled errata.
#   header    the header names the same issue in exactly one form, the line
#             Issue: #<issue>, carries the attribution, and names no errata
#             id.
#   hunks     every hunk is zero-context (-U0).
#   apply     each corpus's patches apply to a copy of its pinned verbatim
#             tree (scripts/vendor/apply-patches.sh); a patch that is already
#             present or no longer applies fails with "drop or rebase this
#             patch". Every hunk applies at the line its header
#             names, with no offset (rebase this patch to offset 0).
#   reports   every upstream-report issue carries the errata label.
#
# The issues come from `gh issue list`, or from a JSON file of the same shape
# with --issues FILE.
#
# Usage:
#   scripts/checks/errata.sh [--root DIR] [--issues FILE]
#   scripts/checks/errata.sh --self-test
#
# Exit 0 when everything holds, 1 naming each finding, 2 on a usage error.
# Requires: jq, git, and gh unless --issues is given.
set -euo pipefail
self="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
# shellcheck source=scripts/lib/guard-args.sh
. "$(dirname "$self")/../lib/guard-args.sh"
apply="$(dirname "$self")/../vendor/apply-patches.sh"
root="$(dirname "$self")/../.."
issues_file=""
readonly GRAMMAR="[--root DIR] [--issues FILE] | --self-test"

# Lists every finding over the checkout in the current directory, one per
# line, given the issues as JSON in $1.
scan() {
  local issues="$1" patch base n header corpora=() corpus patched
  while IFS= read -r patch; do
    [[ -n "$patch" ]] || continue
    base="$(basename "$patch")"
    if [[ ! "$base" =~ ^([1-9][0-9]*)-[a-z0-9]+(-[a-z0-9]+)*\.patch$ ]]; then
      echo "$patch: a file under patches/ that is not <issue>-<slug>.patch"
      continue
    fi
    n="${BASH_REMATCH[1]}"
    if [[ "$(jq --argjson n "$n" 'map(select(.number == $n)) | length' <<< "$issues")" -ne 1 ]]; then
      echo "$patch: #$n is not an issue of this repository"
    elif [[ "$(jq --argjson n "$n" 'map(select(.number == $n and any(.labels[]; .name == "errata"))) | length' <<< "$issues")" -ne 1 ]]; then
      echo "$patch: #$n is not labelled errata"
    fi
    header="$(awk '/^(--- |diff )/ { exit } { print }' "$patch")"
    grep -qxF "Issue: #$n" <<< "$header" || echo "$patch: the header does not name its issue as Issue: #$n"
    if [[ "$(grep -cE '^Issue: ' <<< "$header" || true)" -ne 1 ]]; then
      echo "$patch: the header has not exactly one Issue: line"
    fi
    if grep -qE '^Errata: |ERR-[A-Z0-9]+-[0-9]' <<< "$header"; then
      echo "$patch: the header names an errata id; the issue is the record"
    fi
    grep -q '^Attribution: ' <<< "$header" || echo "$patch: the header carries no Attribution: line"
    tr '\n' ' ' <<< "$header" | grep -qF 'not an openEHR publication' ||
      echo "$patch: the attribution does not say the patch is not an openEHR publication"
    awk -v p="$patch" '
      /^@@ / { hunk = 1; next }
      /^(--- |\+\+\+ |diff )/ { hunk = 0; next }
      hunk && /^ / { print p ": a context line; patches are zero-context (-U0)"; exit }
      hunk && !/^[-+\\]/ { print p ": a hunk line that is not a removal or an addition"; exit }
    ' "$patch"
  done < <(find docs/specs -path '*/patches/*' -type f 2> /dev/null | LC_ALL=C sort)

  while IFS= read -r corpus; do
    [[ -n "$corpus" ]] && corpora+=("$corpus")
  done < <(find docs/specs -mindepth 2 -maxdepth 2 -type d -name patches 2> /dev/null | awk -F/ '{ print $3 }' | LC_ALL=C sort -u)
  if [[ "${#corpora[@]}" -gt 0 ]]; then
    patched="$(mktemp -d)"
    SPECS_ROOT="$PWD/docs/specs" bash "$apply" --into "$patched" ${corpora[@]+"${corpora[@]}"} 2>&1 > /dev/null | sed 's/^apply-patches: //' || true
    rm -rf "$patched"
  fi

  jq -r '.[] | select(any(.labels[]; .name == "upstream-report") and (any(.labels[]; .name == "errata") | not)) | "issue #\(.number): an upstream-report issue without the errata label"' <<< "$issues"
}

check() {
  local issues found
  cd "$root"
  if [[ -n "$issues_file" ]]; then
    issues="$(cat "$issues_file")"
  else
    issues="$(gh issue list --state all --limit 2000 --json number,state,labels)" || {
      echo "errata: cannot read the issues with gh" >&2
      return 1
    }
  fi
  found="$(scan "$issues")"
  if [[ -n "$found" ]]; then
    echo "errata: the patches and the errata issues disagree:" >&2
    printf '%s\n' "$found" | sed 's/^/  /' >&2
    return 1
  fi
  echo "errata: OK ($(jq 'map(select(any(.labels[]; .name == "errata"))) | length' <<< "$issues") errata issues, $(find docs/specs -path '*/patches/*.patch' -type f 2> /dev/null | wc -l | tr -d '[:space:]') patches applied)."
}

self_test() {
  local work d failed=0 n=0
  work="$(mktemp -d)"
  # case_dir: a fresh, passing fixture repository in $d.
  case_dir() {
    n=$((n + 1))
    d="$work/$n"
    mkdir -p "$d/docs/specs/spec/patches"
    git -C "$d" init -q
    printf 'provenance\n' > "$d/docs/specs/spec/PROVENANCE.md"
    printf 'one\nthe attribute test\nthree\nthe class OLD\n' > "$d/docs/specs/spec/text.adoc"
    printf 'Issue: #10\nAttribution: the text is the publisher'"'"'s; this patch is not an openEHR publication.\n\n--- a/text.adoc\n+++ b/text.adoc\n@@ -2 +2 @@\n-the attribute test\n+the attribute value\n' \
      > "$d/docs/specs/spec/patches/10-value.patch"
    printf 'Issue: #9\nAttribution: this patch is not an openEHR publication.\n\n--- a/text.adoc\n+++ b/text.adoc\n@@ -4 +4 @@\n-the class OLD\n+the class NEW\n' \
      > "$d/docs/specs/spec/patches/9-class.patch"
    printf '[{"number":9,"state":"OPEN","labels":[{"name":"errata"}]},{"number":10,"state":"OPEN","labels":[{"name":"upstream-report"},{"name":"errata"}]},{"number":11,"state":"OPEN","labels":[]},{"number":12,"state":"CLOSED","labels":[{"name":"errata"}]}]\n' > "$d/issues.json"
    git -C "$d" add -A
  }
  # expect WANT NAME [TEXT]: the guard over $d exits WANT, and names TEXT.
  expect() {
    local want="$1" name="$2" text="${3:-}" status=0
    git -C "$d" add -A
    bash "$self" --root "$d" --issues "$d/issues.json" > "$work/out" 2>&1 || status=$?
    if [[ "$status" -ne "$want" ]]; then
      echo "errata: self-test failed: $name exited $status, wanted $want." >&2
      sed 's/^/    /' "$work/out" >&2
      failed=1
    elif [[ -n "$text" ]] && ! grep -qF -- "$text" "$work/out"; then
      echo "errata: self-test failed: $name did not say '$text'." >&2
      failed=1
    fi
  }
  edit() {
    sed -i.bak "$2" "$d/$1" && rm "$d/$1.bak"
  }
  case_dir
  expect 0 "patches that agree with their issues and the pinned text"
  case_dir
  git -C "$d" mv docs/specs/spec/patches/10-value.patch docs/specs/spec/patches/0001-value.patch
  expect 1 "a patch not named by its issue" "not <issue>-<slug>.patch"
  case_dir
  git -C "$d" mv docs/specs/spec/patches/10-value.patch docs/specs/spec/patches/99-value.patch
  edit docs/specs/spec/patches/99-value.patch 's/^Issue: #10$/Issue: #99/'
  expect 1 "a patch named by an issue that does not exist" "#99 is not an issue of this repository"
  case_dir
  git -C "$d" mv docs/specs/spec/patches/10-value.patch docs/specs/spec/patches/11-value.patch
  edit docs/specs/spec/patches/11-value.patch 's/^Issue: #10$/Issue: #11/'
  expect 1 "a patch named by an issue without the errata label" "#11 is not labelled errata"
  case_dir
  edit docs/specs/spec/patches/10-value.patch 's/^Issue: #10$/Issue: #9/'
  expect 1 "a patch whose header names another issue" "Issue: #10"
  case_dir
  edit docs/specs/spec/patches/10-value.patch 's/^Issue: #10$/Issue: FerroHEALTH\/FerroTASK#10/'
  expect 1 "a patch whose header names its issue in another form" "Issue: #10"
  case_dir
  edit docs/specs/spec/patches/10-value.patch '1i\
Errata: ERR-TP-001
'
  expect 1 "a patch whose header names an errata id" "names an errata id"
  case_dir
  edit docs/specs/spec/patches/10-value.patch '/^Attribution: /d'
  expect 1 "a patch without its attribution" "Attribution"
  case_dir
  printf 'Issue: #10\nAttribution: not an openEHR publication.\n\n--- a/text.adoc\n+++ b/text.adoc\n@@ -1,2 +1,2 @@\n one\n-the attribute test\n+the attribute value\n' \
    > "$d/docs/specs/spec/patches/10-value.patch"
  expect 1 "a patch with a context line" "zero-context"
  case_dir
  edit docs/specs/spec/text.adoc 's/attribute test/attribute value/'
  expect 1 "a patch already present in the text" "drop or rebase this patch"
  case_dir
  edit docs/specs/spec/text.adoc 's/attribute test/attribute other/'
  expect 1 "a patch that no longer applies" "drop or rebase this patch"
  case_dir
  edit docs/specs/spec/text.adoc '1i\
zero
'
  expect 1 "a hunk that applies only at an offset" "rebase this patch to offset 0"
  case_dir
  printf 'Issue: #10\nAttribution: not an openEHR publication.\n\n--- a/text.adoc\n+++ b/text.adoc\n@@ -9,0 +10 @@\n+the line after\n' \
    > "$d/docs/specs/spec/patches/10-value.patch"
  expect 1 "an insertion after a line the file does not have" "rebase this patch to offset 0"
  case_dir
  printf '[{"number":9,"state":"OPEN","labels":[{"name":"errata"}]},{"number":10,"state":"OPEN","labels":[{"name":"upstream-report"},{"name":"errata"}]},{"number":13,"state":"OPEN","labels":[{"name":"upstream-report"}]}]\n' > "$d/issues.json"
  expect 1 "an upstream report without the errata label" "issue #13"
  rm -rf "$work"
  [[ "$failed" -eq 0 ]] || exit 1
  echo "errata: self-test OK ($n fixtures)."
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --self-test)
      self_test
      exit 0
      ;;
    --root)
      [[ $# -ge 2 ]] || guard_usage "$GRAMMAR"
      root="$2"
      shift 2
      ;;
    --issues)
      [[ $# -ge 2 ]] || guard_usage "$GRAMMAR"
      issues_file="$2"
      shift 2
      ;;
    *) guard_usage "$GRAMMAR" ;;
  esac
done
check
