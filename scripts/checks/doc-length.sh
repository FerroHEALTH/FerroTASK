#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Document-length guard (no specification governs this: our own design): the
# root README, CLAUDE.md and the design record each stay within the line cap
# scripts/checks/doc-length.txt records for them, so detail goes to the page
# it belongs on and the documents do not regrow.
#
# The caps are a ratchet that only tightens. A document over its cap fails; a
# document under it passes with a note, and --update lowers each cap to its
# document's length, never raising one. Raising a cap is a deliberate edit of
# doc-length.txt in its own pull request.
#
# Usage:
#   scripts/checks/doc-length.sh              check every capped document
#   scripts/checks/doc-length.sh --update     lower each cap to its length
#   scripts/checks/doc-length.sh --self-test  a growth, a shrink and --update
# Exit 1 when a document is over its cap or missing, 2 on a usage error.
set -euo pipefail
cd "$(dirname "$0")/../.."

CAPS=scripts/checks/doc-length.txt

# Prints "<cap> <path>" for every entry of the caps file.
entries() {
  awk '$1 !~ /^#/ && NF == 2 { print $1, $2 }' "$CAPS"
}

check() {
  local cap path len fail=0
  while read -r cap path; do
    if [[ ! -f "$path" ]]; then
      echo "doc-length: $path is capped in $CAPS but does not exist" >&2
      fail=1
      continue
    fi
    len="$(wc -l < "$path" | tr -d ' ')"
    if ((len > cap)); then
      echo "doc-length: $path has $len lines, over its cap of $cap; move the detail to the page it belongs on (docs/, the OpenAPI document)" >&2
      fail=1
    elif ((len < cap)); then
      echo "doc-length: note: $path has $len lines, under its cap of $cap; --update lowers the cap"
    fi
  done < <(entries)
  if ((fail)); then
    return 1
  fi
  echo "doc-length: OK"
}

update() {
  local cap path len tmp
  tmp="$(mktemp)"
  check > /dev/null || {
    echo "doc-length: --update refuses while a document is over its cap" >&2
    rm -f "$tmp"
    return 1
  }
  while IFS= read -r line; do
    read -r cap path <<< "$line"
    if [[ "$line" =~ ^# || -z "${path:-}" ]]; then
      printf '%s\n' "$line" >> "$tmp"
      continue
    fi
    len="$(wc -l < "$path" | tr -d ' ')"
    printf '%s %s\n' "$((len < cap ? len : cap))" "$path" >> "$tmp"
  done < "$CAPS"
  mv "$tmp" "$CAPS"
  echo "doc-length: caps updated"
}

self_test() {
  local tmp failures=0 guard
  guard="$PWD/scripts/checks/doc-length.sh"
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' RETURN
  mkdir -p "$tmp/scripts/checks"
  cp "$guard" "$tmp/scripts/checks/doc-length.sh"
  printf '# header\n10 README.md\n' > "$tmp/$CAPS"
  expect() {
    local want="$1" label="$2" got=0
    shift 2
    bash "$tmp/scripts/checks/doc-length.sh" "$@" > "$tmp/out" 2>&1 || got=$?
    if [[ "$got" -ne "$want" ]]; then
      echo "doc-length: self-test: $label: exit $got, wanted $want" >&2
      sed 's/^/    /' "$tmp/out" >&2
      failures=$((failures + 1))
    fi
  }
  seq 10 > "$tmp/README.md"
  expect 0 "a document at its cap passes"
  seq 11 > "$tmp/README.md"
  expect 1 "a document over its cap fails"
  expect 1 "--update refuses while a document is over its cap" --update
  grep -qx '10 README.md' "$tmp/$CAPS" || { echo "doc-length: self-test: --update raised a cap" >&2; failures=$((failures + 1)); }
  seq 8 > "$tmp/README.md"
  expect 0 "a document under its cap passes"
  grep -q 'note:' "$tmp/out" || { echo "doc-length: self-test: a shrink passed with no note" >&2; failures=$((failures + 1)); }
  expect 0 "--update lowers the cap" --update
  grep -qx '8 README.md' "$tmp/$CAPS" || { echo "doc-length: self-test: --update did not lower the cap" >&2; failures=$((failures + 1)); }
  grep -qx '# header' "$tmp/$CAPS" || { echo "doc-length: self-test: --update dropped a comment" >&2; failures=$((failures + 1)); }
  rm "$tmp/README.md"
  expect 1 "a capped document that is gone fails"
  if ((failures)); then
    echo "doc-length: self-test FAILED ($failures)" >&2
    return 1
  fi
  echo "doc-length: self-test OK"
}

case "${1:-}" in
  "") check ;;
  --update) update ;;
  --self-test) self_test ;;
  *)
    echo "usage: doc-length.sh [--update | --self-test]" >&2
    exit 2
    ;;
esac
