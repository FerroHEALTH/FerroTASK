#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
#
# Compares a stable release's committed benchmark results with its previous
# release's (#428): every measure of conformance/bench/measures.tsv, read with
# its jq expression from conformance/bench/<bench>.json at the working tree
# and at the previous release's tag. A measure that is worse than at the
# previous release, in its own direction, is a regression; the comparison
# refuses the release unless conformance/bench/accepted.tsv accepts that
# regression for this tag with a reason. No tolerance is applied: no
# measurement fixes one, so every worsening is named and decided. A measure
# the previous release did not hold is new and passes. No specification
# governs this: our own design, the family rule that a product measures
# itself against its previous release before a stable release.
#
#   bench-compare.sh compare <tag> <previous-tag>
#       Prints the comparison as a Markdown table and exits 1 on an
#       unaccepted regression.
#   bench-compare.sh --self-test
#       Proves the comparison on a scratch repository.
#
# Needs jq and git. Exit 2 on a usage error.
set -euo pipefail

readonly MEASURES=conformance/bench/measures.tsv
readonly ACCEPTED=conformance/bench/accepted.tsv

usage() {
  echo "usage: bench-compare.sh compare <tag> <previous-tag> | --self-test" >&2
  exit 2
}

# The value of the jq expression $1 over the results JSON on stdin, or empty
# when the results hold no such measure.
value_of() {
  jq -r "($1) // empty" 2>/dev/null || true
}

# Whether the regression of $2 is accepted for the tag $1.
accepted() {
  [[ -f "$ACCEPTED" ]] || return 1
  awk -F'\t' -v tag="$1" -v measure="$2" \
    '/^#/ || NR == 1 { next } $1 == tag && $2 == measure && $3 != "" { found = 1 } END { exit !found }' \
    "$ACCEPTED"
}

# Compares the working tree's results with those at the tag $2, for the
# release $1.
compare() {
  local tag="$1" prev="$2" bench measure expression better now before verdict refused=0
  echo "| measure | $prev | $tag | verdict |"
  echo "|---|---|---|---|"
  while IFS=$'\t' read -r bench measure expression better; do
    [[ "$bench" == \#* || "$bench" == "bench" || -z "$bench" ]] && continue
    now=""
    [[ -f "conformance/bench/$bench.json" ]] && now="$(value_of <"conformance/bench/$bench.json" "$expression")"
    # NOTE: no specification governs this: our own design; a results file
    # the previous release did not commit makes every measure of it new.
    before="$( { git show "$prev:conformance/bench/$bench.json" 2>/dev/null || true; } | value_of "$expression")"
    if [[ -z "$now" ]]; then
      verdict="missing at $tag"
      refused=1
    elif [[ -z "$before" ]]; then
      verdict="new"
    elif awk -v a="$now" -v b="$before" -v better="$better" \
      'BEGIN { exit !((better == "lower" && a > b) || (better == "higher" && a < b)) }'; then
      if accepted "$tag" "$bench.$measure"; then
        verdict="worse, accepted"
      else
        verdict="worse"
        refused=1
      fi
    else
      verdict="ok"
    fi
    echo "| $bench.$measure | ${before:-none} | $now | $verdict |"
  done <"$MEASURES"
  if [[ "$refused" -ne 0 ]]; then
    echo "::error::bench-compare: $tag regresses on a measure of $prev, or lacks one, with no acceptance in $ACCEPTED" >&2
    return 1
  fi
  echo "bench-compare: $tag holds every measure of $prev"
}

self_test() {
  local tmp fails=0 here
  here="$(cd "$(dirname "$0")" && pwd)"
  tmp="$(mktemp -d)"
  expect() {
    if [[ "$2" != "$3" ]]; then
      echo "self-test: $1: got '$2', want '$3'" >&2
      fails=$((fails + 1))
    fi
  }
  (
    cd "$tmp"
    git init -q
    git config user.email self-test@example.invalid
    git config user.name self-test
    git config commit.gpgsign false
    mkdir -p conformance/bench
    printf '%s\n' "bench	measure	expression	better" \
      "core	claims	.claims	higher" "core	lag	.lag	lower" >"$MEASURES"
    printf '%s\n' "tag	measure	reason" >"$ACCEPTED"
    printf '%s\n' '{"claims":500,"lag":9800}' >conformance/bench/core.json
    git add -A && git commit -qm one && git -c tag.gpgsign=false tag v0.0.1
  ) >/dev/null
  run() { (cd "$tmp" && bash "$here/bench-compare.sh" compare v0.0.2 v0.0.1) >/dev/null 2>&1 && echo pass || echo refused; }
  printf '%s\n' '{"claims":4700,"lag":990}' >"$tmp/conformance/bench/core.json"
  expect "every measure better" "$(run)" "pass"
  printf '%s\n' '{"claims":400,"lag":990}' >"$tmp/conformance/bench/core.json"
  expect "a higher-is-better measure falls" "$(run)" "refused"
  printf '%s\n' '{"claims":500,"lag":9801}' >"$tmp/conformance/bench/core.json"
  expect "a lower-is-better measure rises" "$(run)" "refused"
  printf '%s\n' "tag	measure	reason" "v0.0.2	core.lag	the round trips moved to the effect" >"$tmp/$ACCEPTED"
  expect "an accepted regression" "$(run)" "pass"
  printf '%s\n' "tag	measure	reason" "v0.0.3	core.lag	another release" >"$tmp/$ACCEPTED"
  expect "an acceptance for another tag" "$(run)" "refused"
  printf '%s\n' "tag	measure	reason" "v0.0.2	core.lag	" >"$tmp/$ACCEPTED"
  expect "an acceptance with no reason" "$(run)" "refused"
  printf '%s\n' '{"claims":500}' >"$tmp/conformance/bench/core.json"
  expect "a measure the release lacks" "$(run)" "refused"
  printf '%s\n' "bench	measure	expression	better" "core	claims	.claims	higher" "core	lag	.lag	lower" \
    "core	new	.new	lower" >"$tmp/$MEASURES"
  printf '%s\n' '{"claims":500,"lag":9800,"new":3}' >"$tmp/conformance/bench/core.json"
  expect "a measure the previous release lacks is new" "$(run)" "pass"
  expect "equal values pass" "$(run)" "pass"
  rm -rf "$tmp"
  if [[ "$fails" -gt 0 ]]; then
    echo "bench-compare.sh self-test FAILED ($fails case(s))" >&2
    exit 1
  fi
  echo "bench-compare.sh self-test OK"
}

main() {
  case "${1:-}" in
  compare)
    [[ "$#" -eq 3 ]] || usage
    cd "$(git rev-parse --show-toplevel)"
    compare "$2" "$3"
    ;;
  --self-test)
    [[ "$#" -eq 1 ]] || usage
    self_test
    ;;
  *) usage ;;
  esac
}

main "$@"
