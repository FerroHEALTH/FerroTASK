#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
#
# The release notes of a FerroTASK release (no specification governs their
# layout: our own design, the FerroHEALTH family's, as FerroBRIDGE's
# scripts/release/plan.sh writes them). The release lane runs `notes` at the
# tagged commit and publishes the file as the GitHub release's body.
#
#   plan.sh notes <tag> <file>
#       Writes the release notes for <tag>: its changelog section and the
#       support period with the month it ends.
#   plan.sh support-end <YYYY-MM-DD>
#       Prints the month the support period of a release of that date ends.
#   plan.sh --self-test
#       Proves support-end's arithmetic and the notes composition offline.
#
# Exit 1 when the notes cannot be written, 2 on a usage error.
set -euo pipefail

readonly TAG_RE='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'

usage() {
  echo "usage: plan.sh notes <tag> <file> | support-end <YYYY-MM-DD> | --self-test" >&2
  exit 2
}

valid_tag() {
  local tag="$1"
  [[ "$tag" =~ $TAG_RE ]] || {
    echo "::error::plan: '$tag' is not a vX.Y.Z tag" >&2
    exit 2
  }
}

# ── The support period ───────────────────────────────────────────────────────

# support_end YYYY-MM-DD: the month and year five years after the date, as GNU
# `date -d "<date> +5 years" '+%B %Y'` gives it (a 29 February rolls into
# March), computed here so the script runs on BSD date too.
support_end() {
  local d="$1" y m day ey em
  local -a months=(January February March April May June July August September October November December)
  local -a mdays=(31 28 31 30 31 30 31 31 30 31 30 31)
  [[ "$d" =~ ^([0-9]{4})-([0-9]{2})-([0-9]{2})$ ]] || return 1
  y=$((10#${BASH_REMATCH[1]}))
  m=$((10#${BASH_REMATCH[2]}))
  day=$((10#${BASH_REMATCH[3]}))
  ((m >= 1 && m <= 12 && day >= 1)) || return 1
  if ((m == 2)) && is_leap "$y"; then ((day <= 29)) || return 1; else ((day <= mdays[m - 1])) || return 1; fi
  ey=$((y + 5))
  em=$m
  if ((m == 2 && day == 29)) && ! is_leap "$ey"; then em=3; fi
  printf '%s %s\n' "${months[em - 1]}" "$ey"
}

is_leap() {
  local year="$1"
  ((year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)))
}

# ── The release notes ────────────────────────────────────────────────────────

notes() {
  local tag="$1" out="$2" version released end
  version="${tag#v}"
  if ! grep -q "^## \[$version\]" CHANGELOG.md; then
    echo "::error::CHANGELOG.md has no '## [$version]' section. Cut the release before tagging: run scripts/release/changelog.sh --assemble $version <date>." >&2
    return 1
  fi
  # Everything under the version heading, stopping at the next version
  # heading or at the trailing link-reference block, whichever comes first.
  awk -v ver="$version" '
    $0 ~ "^## \\[" ver "\\]" {found=1; next}
    found && /^## \[/ {exit}
    found && /^\[[^]]+\]:/ {exit}
    found {print}
  ' CHANGELOG.md >"$out"
  if ! grep -q '[^[:space:]]' "$out"; then
    echo "::error::The [$version] changelog section is empty." >&2
    return 1
  fi
  # NOTE: Regulation (EU) 2024/2847 Art 13(19) and Annex II point 7: the end of the support period, at least month and year.
  released="$(sed -n "s/^## \[$version\] - \([0-9-]*\).*/\1/p" CHANGELOG.md | head -n1)"
  if ! end="$(support_end "$released")"; then
    echo "::error::The [$version] heading carries no release date to count the support period from." >&2
    return 1
  fi
  {
    echo
    echo "### Support period"
    echo
    echo "Only the newest release is supported. When a new release is published, every earlier release stops receiving fixes: there are no maintenance branches, no long-term-support line and no backports. If you are not on the newest release, upgrade; upgrading is free. Under the Cyber Resilience Act, Cadasto B.V. commits to keep publishing security fixes for at least five years after each release (Art 13(8)) and ships them only in the newest release (Art 13(10)). For this release that commitment runs until the end of $end (Regulation (EU) 2024/2847 Art 13(19)); see [SECURITY.md](https://github.com/FerroHEALTH/FerroTASK/blob/main/SECURITY.md#supported-versions)."
  } >>"$out"
}

# ── The self-test ────────────────────────────────────────────────────────────

# The notes composed in a scratch tree: the changelog section, then the
# support period naming its end month, and a refusal for a missing section,
# an empty one and a heading with no date.
self_test_notes() {
  local tmp want
  tmp="$(mktemp -d)"
  printf '%s\n' "# Changelog" "" "## [Unreleased]" "" "## [1.2.3] - 2026-10-23" "" "### Fixed" "" "- a fix" "" \
    "## [1.2.2] - 2026-10-01" "" "- older" "" "## [1.2.1]" "" "- undated" "" "## [1.2.0] - 2026-09-01" "" \
    "[1.2.3]: https://example.org" >"$tmp/CHANGELOG.md"
  want="$(printf '%s\n' "" "### Fixed" "" "- a fix" "" "" "### Support period" "")"
  if ! (cd "$tmp" && notes v1.2.3 "$tmp/notes.md") 2>/dev/null; then
    expect "the notes compose" "refused" "composed"
    rm -rf "$tmp"
    return
  fi
  expect "the changelog section comes first, then the support period" \
    "$(sed -n '1,/^### Support period$/p' "$tmp/notes.md"; echo)" "$want"
  expect "the support period names its end month" \
    "$(grep -c 'until the end of October 2031' "$tmp/notes.md")" "1"
  expect "the support period is the last section" \
    "$(grep '^### ' "$tmp/notes.md" | tail -n1)" "### Support period"
  expect "the support period links SECURITY.md" \
    "$(grep -c 'FerroTASK/blob/main/SECURITY.md#supported-versions' "$tmp/notes.md")" "1"
  expect "a version with no section is refused" \
    "$( (cd "$tmp" && notes v9.9.9 "$tmp/notes.md") 2>/dev/null && echo composed || echo "$refused")" "$refused"
  expect "an undated heading is refused" \
    "$( (cd "$tmp" && notes v1.2.1 "$tmp/notes.md") 2>/dev/null && echo composed || echo "$refused")" "$refused"
  expect "an empty section is refused" \
    "$( (cd "$tmp" && notes v1.2.0 "$tmp/notes.md") 2>/dev/null && echo composed || echo "$refused")" "$refused"
  rm -rf "$tmp"
}

self_test() {
  local fails=0 refused="refused"
  expect() {
    local name="$1" have="$2" want="$3"
    if [[ "$have" != "$want" ]]; then
      echo "self-test: $name: got '$have', want '$want'" >&2
      fails=$((fails + 1))
    fi
  }
  expect "a plain date" "$(support_end 2026-10-23)" "October 2031"
  expect "a leap day into a common year" "$(support_end 2028-02-29)" "March 2033"
  expect "a leap day into a leap year" "$(support_end 2031-02-29 || echo "$refused")" "$refused"
  expect "the last day of a month" "$(support_end 2026-12-31)" "December 2031"
  expect "an empty date" "$(support_end "" || echo "$refused")" "$refused"
  expect "a month out of range" "$(support_end 2026-13-01 || echo "$refused")" "$refused"
  expect "a day out of range" "$(support_end 2026-04-31 || echo "$refused")" "$refused"
  self_test_notes
  if [[ "$fails" -gt 0 ]]; then
    echo "plan.sh self-test FAILED ($fails case(s))" >&2
    exit 1
  fi
  echo "plan.sh self-test OK"
}

main() {
  case "${1:-}" in
  notes)
    local tag="${2:-}" out="${3:-}"
    [[ "$#" -eq 3 ]] || usage
    valid_tag "$tag"
    [[ "$out" == /* ]] || out="$PWD/$out"
    cd "$(dirname "$0")/../.."
    notes "$tag" "$out"
    ;;
  support-end)
    local date="${2:-}"
    [[ "$#" -eq 2 ]] || usage
    support_end "$date" || {
      echo "::error::plan: '$date' is not a YYYY-MM-DD date" >&2
      exit 1
    }
    ;;
  --self-test)
    [[ "$#" -eq 1 ]] || usage
    self_test
    ;;
  *) usage ;;
  esac
}

main "$@"
