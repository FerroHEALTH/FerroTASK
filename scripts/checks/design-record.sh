#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Design-record guard: the record says what the design is, never how it got
# there (#276). Review rounds, their findings and their fixes live on the
# issues and pull requests that carried them; a record that narrates them
# grows with every round and goes stale. And the issues are the one record
# of the specification errata (#228): a markdown errata or profile file
# beside them is a second copy that drifts. No specification governs this:
# our own design.
#
#   history   docs/*.md and the crate and app READMEs carry no review
#             history: no "the fifth review", "review 3", "review finding",
#             "review fix", "review round", "after review", "per the
#             review" or "(review".
#   records   no tracked markdown file under docs/ is named for errata or a
#             profile (docs/**/errata*.md, docs/**/profile*.md).
#
# A tree vendored verbatim (a directory holding a tracked PROVENANCE.md) is
# not read.
#
#   scripts/checks/design-record.sh               the checkout
#   scripts/checks/design-record.sh --root DIR    another checkout
#   scripts/checks/design-record.sh --self-test
#
# Exit 0 when clean, 1 naming each finding, 2 on a usage error.

set -euo pipefail

readonly ORDINALS='first|second|third|fourth|fifth|sixth|seventh|eighth|ninth|tenth|eleventh|twelfth|thirteenth|fourteenth|fifteenth|[0-9]+(st|nd|rd|th)'
readonly HISTORY="(^|[^a-z])((${ORDINALS}) (independent |architecture )?review|review #?[0-9]+|reviews? (finding|findings|fix|fixes|round|rounds)|after (the )?review|per the review|\\(review)"

# Lists every finding over the checkout at $1.
scan() {
  local tree="$1" dir
  local -a skipped=()
  while IFS= read -r dir; do
    [[ "$dir" == . ]] || skipped+=(":(exclude)$dir/")
  done < <(git -C "$tree" ls-files -- '*PROVENANCE.md' | xargs -n1 dirname 2> /dev/null | sort -u)
  git -C "$tree" grep -nIiE "$HISTORY" -- 'docs/*.md' 'crates/*/README.md' 'app/*/README.md' 'tools/*/README.md' ${skipped[@]+"${skipped[@]}"} |
    awk -F: '{ print $1 ":" $2 ": review history in a design record" }' || true
  git -C "$tree" ls-files -- 'docs/*.md' ${skipped[@]+"${skipped[@]}"} | grep -iE '(^|/)(errata|profile)[^/]*\.md$' |
    sed 's/$/: a markdown errata or profile record; the errata issues are the one record/' || true
}

check() {
  local tree="$1" found
  found="$(scan "$tree")"
  if [[ -n "$found" ]]; then
    echo "design-record: the design record carries history or a second record:" >&2
    printf '%s\n' "$found" | sed 's/^/  /' >&2
    echo "state the design as it is; the history lives on the issues and pull requests." >&2
    return 1
  fi
  echo "design-record: OK, the design record states the design and nothing else records the errata."
}

self_test() {
  local work tree line
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' RETURN
  tree="$work/repo"
  git init -q "$tree"
  fail() {
    echo "design-record: self-test FAILED: $*" >&2
    exit 1
  }
  mkdir -p "$tree/docs/specs/x"
  printf '# Design\n\nThe reviewer upholds or rejects the contest.\nA human reviews the rows.\nThe Chair and the CEO review the replies.\n' > "$tree/docs/architecture.md"
  printf 'Fetched verbatim.\n' > "$tree/docs/specs/x/PROVENANCE.md"
  printf 'the fifth review\n' > "$tree/docs/specs/x/errata.md"
  git -C "$tree" add -A
  check "$tree" > /dev/null 2>&1 || fail "a clean record was refused"
  for line in 'The fifth review moved the outbox here.' 'Fixed in the 13th review.' 'A review finding asked for this.' \
    'This is the review fix for the store.' 'Review 3 settled it.' 'After review, the journal moved.' \
    'The second architecture review dropped it.' 'The cache went (review round two).'; do
    printf '# Design\n\n%s\n' "$line" > "$tree/docs/architecture.md"
    git -C "$tree" add -A
    check "$tree" > /dev/null 2> "$work/err" && fail "'$line' passed"
    grep -q 'docs/architecture.md:3' "$work/err" || fail "the refusal did not name the file and line for '$line'"
  done
  printf '# Design\n' > "$tree/docs/architecture.md"
  printf 'ERR-1\n' > "$tree/docs/errata.md"
  printf 'profile\n' > "$tree/docs/implementation-profile.md"
  git -C "$tree" add -A
  check "$tree" > /dev/null 2> "$work/err" && fail "an errata markdown file passed"
  grep -q 'docs/errata.md' "$work/err" || fail "the errata file was not named"
  grep -q 'docs/implementation-profile.md' "$work/err" && fail "a file merely ending in profile was named"
  printf 'profile\n' > "$tree/docs/profile.md"
  git -C "$tree" add -A
  check "$tree" > /dev/null 2> "$work/err" && fail "a profile markdown file passed"
  echo "design-record: self-test OK (eight review-history lines and the errata and profile files refused; reviewer, reviews, other docs and vendored trees passed)."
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
