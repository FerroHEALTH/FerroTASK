#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Draft schema guard (#489): the P_BMM schemas of the two specification
# drafts, docs/drafts/proc/openehr_proc_2.0.0-draft.bmm.json and
# docs/drafts/cds/openehr_cds_3.0.0-draft.bmm.json, are what
# tools/ferrotask-draft-bmm generates from the class tables of their text,
# byte for byte. A schema edited by hand, or a text changed without
# regenerating its schema, fails. No specification governs this: our own
# design, the drift check every generated layer has.
#
#   scripts/checks/draft-bmm.sh               the checkout
#   scripts/checks/draft-bmm.sh --root DIR    another tree holding docs/drafts
#   scripts/checks/draft-bmm.sh --self-test
#
# Regenerate with `cargo run -p ferrotask-draft-bmm` and commit the result.
# Exit 0 when clean, 1 naming each schema that differs, 2 on a usage error.

set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readonly repo

# Runs the generator over the tree $2 in mode $1 (--check or --write).
generator() {
  local mode="$1" tree="$2"
  if [[ "$mode" == "--check" ]]; then
    cargo run --quiet --locked --manifest-path "$repo/Cargo.toml" -p ferrotask-draft-bmm -- --check --root "$tree"
  else
    cargo run --quiet --locked --manifest-path "$repo/Cargo.toml" -p ferrotask-draft-bmm -- --root "$tree"
  fi
}

check() {
  local tree="$1"
  if generator --check "$tree"; then
    echo "draft-bmm: OK, both draft schemas are generated from their class tables."
    return 0
  fi
  echo "draft-bmm: FAILED; regenerate with \`cargo run -p ferrotask-draft-bmm\` and commit the result" >&2
  return 1
}

self_test() {
  local work tree proc cds
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' RETURN
  tree="$work/repo"
  mkdir -p "$tree/docs"
  cp -R "$repo/docs/drafts" "$tree/docs/drafts"
  proc="$tree/docs/drafts/proc/openehr_proc.adoc"
  cds="$tree/docs/drafts/cds/openehr_cds_3.0.0-draft.bmm.json"
  fail() {
    echo "draft-bmm: self-test FAILED: $*" >&2
    exit 1
  }
  generator --write "$tree" 2> /dev/null || fail "the generator did not write the schemas"
  check "$tree" > /dev/null 2>&1 || fail "freshly generated schemas were refused"
  # shellcheck disable=SC2016 # the backticks are AsciiDoc in the draft
  sed -i.bak 's/1[.][.]1 |The `WORK_PLAN` definition version/0..1 |The `WORK_PLAN` definition version/' "$proc"
  cmp -s "$proc" "$proc.bak" && fail "the fixture edit of the PROC text did not apply"
  check "$tree" > /dev/null 2>&1 && fail "a PROC text changed without regenerating its schema passed"
  generator --write "$tree" 2> /dev/null || fail "the generator did not rewrite the PROC schema"
  check "$tree" > /dev/null 2>&1 || fail "a regenerated PROC schema was refused"
  printf ' ' >> "$cds"
  check "$tree" > /dev/null 2> "$work/err" && fail "a hand-edited CDS schema passed"
  grep -q "openehr_cds_3.0.0-draft.bmm.json" "$work/err" || fail "the refusal did not name the CDS schema"
  local code=0
  cargo run --quiet --locked --manifest-path "$repo/Cargo.toml" -p ferrotask-draft-bmm -- --bogus > /dev/null 2>&1 || code=$?
  [[ "$code" -eq 2 ]] || fail "an unknown argument exited $code, not 2"
  echo "draft-bmm: self-test OK"
}

case "${1:-}" in
  "") check "$repo" ;;
  --root) check "${2:?--root needs a directory}" ;;
  --self-test) self_test ;;
  *)
    echo "usage: $0 [--root DIR | --self-test]" >&2
    exit 2
    ;;
esac
