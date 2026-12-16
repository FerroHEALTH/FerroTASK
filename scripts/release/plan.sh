#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
#
# The release facts the `plan` job of .github/workflows/release.yml verifies
# at the tagged commit, as ONE ordered list (no specification governs the list
# or its order: our own design, FerroBRIDGE's). The plan job runs it in CI and
# scripts/release/preflight.sh runs it on a release branch before the tag is
# pushed, so the two cannot check different things.
#
#   plan.sh checks <tag> [--notes <file>]
#       Runs every check below at the working tree, in order, and writes the
#       release notes to <file> (default release-notes.md). A failing check is
#       named and the list goes on, so one run reports every finding.
#       Exit 1 when any check failed.
#   plan.sh prev-tag <tag>
#       Prints the release tag before <tag> by version order, read from
#       `git ls-remote` of origin: a pushed tag counts whether or not its
#       release published, and ancestry plays no part.
#   plan.sh notes <tag> <file>
#       Writes the release notes for <tag>: its changelog section and the
#       support period with the month it ends.
#   plan.sh fragments <tag>
#       Runs the fragment check alone at the working tree: CI's
#       release-fragments step runs it on a change that moves the workspace
#       version, so a release cut merged over a later fragment fails before
#       anyone tags (#513).
#   plan.sh support-end <YYYY-MM-DD>
#       Prints the month the support period of a release of that date ends.
#   plan.sh --self-test
#       Proves prev-tag's ordering, support-end's arithmetic, the notes
#       composition, the version check and the fragment check offline.
#
# The milestone check reads the tracker through gh (GH_TOKEN in CI, the
# logged-in gh locally). Exit 2 on a usage error.
set -euo pipefail

# shellcheck source=scripts/lib/tag-fetch.sh
. "$(dirname "${BASH_SOURCE[0]}")/../lib/tag-fetch.sh"

readonly TAG_RE='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'

usage() {
  echo "usage: plan.sh checks <tag> [--notes <file>] | fragments <tag> | prev-tag <tag> | notes <tag> <file> | support-end <YYYY-MM-DD> | --self-test" >&2
  exit 2
}

valid_tag() {
  local tag="$1"
  [[ "$tag" =~ $TAG_RE ]] || {
    echo "::error::plan: '$tag' is not a vX.Y.Z tag" >&2
    exit 2
  }
}

# ── The previous release ─────────────────────────────────────────────────────

# order_prev TAG: reads tag names on stdin and prints the release tag directly
# below TAG's release (its pre-release suffix dropped) by version order.
order_prev() {
  local base="${1%%-*}"
  # NOTE: no specification governs this: our own design; no earlier tag is
  # the first release's answer, so an empty match is not a failure.
  { grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' || true; } | { grep -vxF "$base" || true; } |
    { cat; echo "$base"; } | sort -V | awk -v t="$base" '$0==t{print p; exit} {p=$0}'
}

prev_tag() {
  local tag="$1"
  git ls-remote --tags --refs origin 'v*' | sed 's#.*refs/tags/##' | order_prev "$tag"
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

# ── The checks, one function each, run in the order of `list` ───────────────

# A release is cut only when its milestone is empty
# (.claude/rules/issue-workflow.md).
check_milestone() { bash scripts/release/milestone.sh check "$TAG"; }

# The [workspace.package] version of the root Cargo.toml.
workspace_version() {
  awk '
    /^[[:space:]]*\[/ { h = $0; gsub(/[[:space:]]/, "", h); f = (h == "[workspace.package]"); next }
    f && $0 ~ /^[[:space:]]*version[[:space:]]*=/ {
      if (match($0, /"[^"]*"/)) { print substr($0, RSTART + 1, RLENGTH - 2); exit }
    }
  ' Cargo.toml
}

# The first token of the Pin cell of the docs/VERSIONS.md row "Product version".
matrix_version() {
  awk -F'|' '
    NF >= 3 {
      k = $2; v = $3
      gsub(/`/, "", k); gsub(/`/, "", v)
      gsub(/^[[:space:]]+|[[:space:]]+$/, "", k)
      gsub(/^[[:space:]]+|[[:space:]]+$/, "", v)
      if (k == "Product version") { split(v, w, /[[:space:]]/); print w[1]; exit }
    }
  ' docs/VERSIONS.md
}

# Every tag compose.yaml names for the ghcr.io/ferrohealth/ferrotask and
# ghcr.io/ferrohealth/ferrotask-console images, the services' tag default and each command of its header alike, so a
# header that names another release is refused with the services.
compose_version() {
  grep -oE 'ghcr\.io/ferrohealth/ferrotask(-console)?:(\$\{[A-Za-z_][A-Za-z0-9_]*:-[^}]+\}|[^[:space:]@"]+)' compose.yaml |
    sed -E 's|^ghcr\.io/ferrohealth/ferrotask(-console)?:||; s|^\$\{[A-Za-z_][A-Za-z0-9_]*:-([^}]+)\}$|\1|' | sort -u
}

# Every file that declares the product version agrees with the tag: the root
# Cargo.toml, which the server crate inherits, the product row of
# docs/VERSIONS.md and the image tag compose.yaml pulls.
check_version() {
  local required fail=0
  local crate
  for required in Cargo.toml app/ferrotask-server/Cargo.toml app/ferrotask-console/Cargo.toml docs/VERSIONS.md compose.yaml; do
    if [[ ! -f "$required" ]]; then
      echo "::error::${required} is missing at ${TAG}, so this release cannot be cut." >&2
      return 1
    fi
  done
  declared() {
    local source="$1" declared_version="$2"
    if [[ -z "$declared_version" ]]; then
      echo "::error::$source declares no product version." >&2
      fail=1
    elif [[ "$declared_version" != "$VERSION" ]]; then
      echo "::error::tag $TAG declares version $VERSION, but $source says $declared_version." >&2
      fail=1
    else
      echo "OK: $source declares $VERSION"
    fi
  }
  declared "the root Cargo.toml [workspace.package] version" "$(workspace_version)"
  declared "the docs/VERSIONS.md product-version row" "$(matrix_version)"
  declared "the compose.yaml ghcr.io/ferrohealth/ferrotask and ferrotask-console tag defaults" "$(compose_version)"
  for crate in app/ferrotask-server app/ferrotask-console; do
    if ! grep -qE '^version\.workspace[[:space:]]*=[[:space:]]*true' "$crate/Cargo.toml"; then
      echo "::error::$crate/Cargo.toml does not take the workspace version, so the binary's --version would differ from the tag." >&2
      fail=1
    fi
  done
  [[ "$fail" -eq 0 ]]
}

check_changelog_structure() { bash scripts/checks/changelog-structure.sh; }

# CRA Annex I Part II(2), (4) and (8): the section being cut says why a
# security fix ships with functional changes and names every advisory.
check_changelog_security() { bash scripts/checks/changelog-security.sh --section "$VERSION"; }

# The cut assembles every fragment under changelog.d/ into the section it
# writes and deletes them, so a fragment left at the tagged commit is an entry
# the release notes would miss.
check_changelog_fragments() {
  local left
  bash scripts/release/changelog.sh --check
  left="$(find changelog.d -maxdepth 1 -type f ! -name README.md | sort)"
  if [[ -n "$left" ]]; then
    echo "::error::changelog.d/ still holds fragments the cut did not assemble; run scripts/release/changelog.sh --assemble $VERSION <date> on the release branch:" >&2
    echo "$left" >&2
    return 1
  fi
  echo "no fragment is left under changelog.d/"
}

# The previous release, by version order from `git ls-remote`, named in the
# log so the cut reads what it is measured against; the first release has
# none.
check_prev_tag() {
  local prev
  prev="$(prev_tag "$TAG")"
  echo "the previous release of $TAG is ${prev:-none (the first release)}"
}

# A stable release's committed benchmark results against its previous
# release's (scripts/release/bench-compare.sh): a release candidate and the
# first release are not compared, as the family rule that benchmarks never
# block a candidate has it. The previous release's tag is fetched when the
# checkout lacks it (scripts/lib/tag-fetch.sh).
check_bench() {
  local prev
  if [[ "$TAG" == *-* ]]; then
    echo "$TAG is a pre-release: its benchmarks are not compared"
    return 0
  fi
  prev="$(prev_tag "$TAG")"
  if [[ -z "$prev" ]]; then
    echo "$TAG is the first release: no previous benchmark to compare"
    return 0
  fi
  if ! git cat-file -e "$prev^{commit}" 2>/dev/null; then
    fetch_tag "$prev"
  fi
  bash scripts/release/bench-compare.sh compare "$TAG" "$prev"
}

check_notes() {
  notes "$TAG" "$NOTES"
  echo "Release notes for $VERSION:"
  cat "$NOTES"
}

# The list: "<function> <title>", in the order the plan job runs them.
list() {
  cat <<'LIST'
check_milestone The milestone titled as the tag holds no open item
check_version The tag matches the declared product version
check_changelog_structure Changelog structure (no duplicate subsections, canonical types)
check_changelog_security The Security section of the cut names its advisories and its reason
check_changelog_fragments No changelog fragment is left unassembled
check_prev_tag The previous release resolves from the pushed tags
check_bench A stable release holds every benchmark measure of its previous release
check_notes The changelog section for this tag becomes the release notes, with the support period
LIST
}

checks() {
  TAG="$1"
  VERSION="${TAG#v}"
  NOTES="$2"
  local fn title rc
  local -a failed=()
  while read -r fn title; do
    if [[ "${GITHUB_ACTIONS:-}" == "true" ]]; then echo "::group::$title"; else echo "── $title"; fi
    set +e
    (
      set -e
      "$fn"
    )
    rc=$?
    set -e
    [[ "${GITHUB_ACTIONS:-}" == "true" ]] && echo "::endgroup::"
    if [[ "$rc" -ne 0 ]]; then
      echo "::error::plan: refused: $title" >&2
      failed+=("$title")
    fi
  done < <(list)
  if [[ "${#failed[@]}" -gt 0 ]]; then
    echo "plan: ${#failed[@]} check(s) refused $TAG:" >&2
    printf '  %s\n' ${failed[@]+"${failed[@]}"} >&2
    return 1
  fi
  echo "plan: every release fact for $TAG verified at this tree"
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

# The version check in a scratch tree: every declaring file at the tag's
# version passes, and each one that differs is refused.
# shellcheck disable=SC2016 # the backticks and the ${} are fixture file content
self_test_version() {
  local tmp
  tmp="$(mktemp -d)"
  mkdir -p "$tmp/app/ferrotask-server" "$tmp/app/ferrotask-console" "$tmp/docs"
  printf '%s\n' '[workspace.package]' 'version = "1.2.3"' >"$tmp/Cargo.toml"
  printf '%s\n' '[package]' 'name = "ferrotask-server"' 'version.workspace = true' >"$tmp/app/ferrotask-server/Cargo.toml"
  printf '%s\n' '[package]' 'name = "ferrotask-console"' 'version.workspace = true' >"$tmp/app/ferrotask-console/Cargo.toml"
  printf '%s\n' '| Item | Pin |' '|---|---|' '| Product version | `1.2.3` |' >"$tmp/docs/VERSIONS.md"
  printf '%s\n' 'services:' '  ferrotask:' '    image: ghcr.io/ferrohealth/ferrotask:${FERROTASK_VERSION:-1.2.3}' >"$tmp/compose.yaml"
  expect "every file at the tag's version passes" \
    "$( (cd "$tmp" && TAG=v1.2.3 VERSION=1.2.3 check_version) >/dev/null 2>&1 && echo passed || echo "$refused")" passed
  expect "another tag is refused" \
    "$( (cd "$tmp" && TAG=v1.2.4 VERSION=1.2.4 check_version) >/dev/null 2>&1 && echo passed || echo "$refused")" "$refused"
  printf '%s\n' 'services:' '  ferrotask:' '    image: ghcr.io/ferrohealth/ferrotask:${FERROTASK_VERSION:-1.2.2}' >"$tmp/compose.yaml"
  expect "a compose tag behind the version is refused" \
    "$( (cd "$tmp" && TAG=v1.2.3 VERSION=1.2.3 check_version) >/dev/null 2>&1 && echo passed || echo "$refused")" "$refused"
  printf '%s\n' '#   docker run --rm ghcr.io/ferrohealth/ferrotask:0.0.0 keys journal-key' 'services:' '  ferrotask:' '    image: ghcr.io/ferrohealth/ferrotask:${FERROTASK_VERSION:-1.2.3}' >"$tmp/compose.yaml"
  expect "a header command naming another release is refused" \
    "$( (cd "$tmp" && TAG=v1.2.3 VERSION=1.2.3 check_version) >/dev/null 2>&1 && echo passed || echo "$refused")" "$refused"
  printf '%s\n' '#   docker run --rm "ghcr.io/ferrohealth/ferrotask:${FERROTASK_VERSION:-1.2.3}" keys journal-key' 'services:' '  ferrotask:' '    image: ghcr.io/ferrohealth/ferrotask:${FERROTASK_VERSION:-1.2.3}' >"$tmp/compose.yaml"
  expect "a header command at the version passes" \
    "$( (cd "$tmp" && TAG=v1.2.3 VERSION=1.2.3 check_version) >/dev/null 2>&1 && echo passed || echo "$refused")" passed
  printf '%s\n' 'services:' '  ferrotask:' '    image: ghcr.io/ferrohealth/ferrotask:${FERROTASK_VERSION:-1.2.3}' '  console:' '    image: ghcr.io/ferrohealth/ferrotask-console:${FERROTASK_VERSION:-1.2.3}' >"$tmp/compose.yaml"
  expect "a console tag at the version passes" \
    "$( (cd "$tmp" && TAG=v1.2.3 VERSION=1.2.3 check_version) >/dev/null 2>&1 && echo passed || echo "$refused")" passed
  printf '%s\n' 'services:' '  ferrotask:' '    image: ghcr.io/ferrohealth/ferrotask:${FERROTASK_VERSION:-1.2.3}' '  console:' '    image: ghcr.io/ferrohealth/ferrotask-console:${FERROTASK_VERSION:-1.2.2}' >"$tmp/compose.yaml"
  expect "a console tag behind the version is refused" \
    "$( (cd "$tmp" && TAG=v1.2.3 VERSION=1.2.3 check_version) >/dev/null 2>&1 && echo passed || echo "$refused")" "$refused"
  printf '%s\n' 'services:' '  ferrotask:' '    image: ghcr.io/ferrohealth/ferrotask:${FERROTASK_VERSION:-1.2.3}' >"$tmp/compose.yaml"
  printf '%s\n' '[package]' 'name = "ferrotask-server"' 'version = "0.0.0"' >"$tmp/app/ferrotask-server/Cargo.toml"
  expect "a server crate with its own version is refused" \
    "$( (cd "$tmp" && TAG=v1.2.3 VERSION=1.2.3 check_version) >/dev/null 2>&1 && echo passed || echo "$refused")" "$refused"
  printf '%s\n' '[package]' 'name = "ferrotask-server"' 'version.workspace = true' >"$tmp/app/ferrotask-server/Cargo.toml"
  printf '%s\n' '[package]' 'name = "ferrotask-console"' 'version = "0.0.0"' >"$tmp/app/ferrotask-console/Cargo.toml"
  expect "a console crate with its own version is refused" \
    "$( (cd "$tmp" && TAG=v1.2.3 VERSION=1.2.3 check_version) >/dev/null 2>&1 && echo passed || echo "$refused")" "$refused"
  rm "$tmp/app/ferrotask-console/Cargo.toml"
  expect "a missing console crate is refused" \
    "$( (cd "$tmp" && TAG=v1.2.3 VERSION=1.2.3 check_version) >/dev/null 2>&1 && echo passed || echo "$refused")" "$refused"
  rm -rf "$tmp"
}

# The fragment check in a scratch tree: a changelog.d/ holding only its README
# passes, and a fragment the cut did not assemble is refused.
self_test_fragments() {
  local tmp script
  tmp="$(mktemp -d)"
  script="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/changelog.sh"
  mkdir -p "$tmp/scripts/release" "$tmp/changelog.d"
  cp "$script" "$tmp/scripts/release/changelog.sh"
  printf 'The fragment format.\n' >"$tmp/changelog.d/README.md"
  expect "a changelog.d/ holding only its README passes" \
    "$( (cd "$tmp" && VERSION=1.2.3 check_changelog_fragments) >/dev/null 2>&1 && echo passed || echo "$refused")" passed
  printf -- '- An entry.\n' >"$tmp/changelog.d/7-left.added.md"
  expect "a fragment left unassembled is refused" \
    "$( (cd "$tmp" && VERSION=1.2.3 check_changelog_fragments) >/dev/null 2>&1 && echo passed || echo "$refused")" "$refused"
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
  expect "version order, not lexical" "$(printf '%s\n' v5.3.2 v5.10.0 v5.3.10 v4.9.9 v5.3.3-rc1 v5.4.0 | order_prev v5.4.0)" "v5.3.10"
  expect "the tag itself is skipped" "$(printf '%s\n' v5.3.2 v5.3.3 v5.3.4 | order_prev v5.3.3)" "v5.3.2"
  expect "a pre-release compares as its release" "$(printf '%s\n' v5.3.2 v5.3.3 | order_prev v5.3.3-rc1)" "v5.3.2"
  expect "an unpushed tag" "$(printf '%s\n' v5.3.2 v5.3.3 | order_prev v5.4.0)" "v5.3.3"
  expect "no tag below" "$(printf '%s\n' v5.3.3 | order_prev v1.0.0)" ""
  expect "a plain date" "$(support_end 2026-10-23)" "October 2031"
  expect "a leap day into a common year" "$(support_end 2028-02-29)" "March 2033"
  expect "a leap day into a leap year" "$(support_end 2031-02-29 || echo "$refused")" "$refused"
  expect "the last day of a month" "$(support_end 2026-12-31)" "December 2031"
  expect "an empty date" "$(support_end "" || echo "$refused")" "$refused"
  expect "a month out of range" "$(support_end 2026-13-01 || echo "$refused")" "$refused"
  expect "a day out of range" "$(support_end 2026-04-31 || echo "$refused")" "$refused"
  self_test_notes
  self_test_version
  self_test_fragments
  if [[ "$fails" -gt 0 ]]; then
    echo "plan.sh self-test FAILED ($fails case(s))" >&2
    exit 1
  fi
  echo "plan.sh self-test OK"
}

main() {
  case "${1:-}" in
  checks)
    local tag="${2:-}" flag="${3:-}" notes_file="${4:-}"
    [[ "$#" -eq 2 || ("$#" -eq 4 && "$flag" == "--notes" && -n "$notes_file") ]] || usage
    valid_tag "$tag"
    notes_file="${notes_file:-release-notes.md}"
    [[ "$notes_file" == /* ]] || notes_file="$PWD/$notes_file"
    cd "$(dirname "$0")/../.."
    checks "$tag" "$notes_file"
    ;;
  fragments)
    local tag="${2:-}"
    [[ "$#" -eq 2 ]] || usage
    valid_tag "$tag"
    cd "$(dirname "$0")/../.."
    VERSION="${tag#v}" check_changelog_fragments
    ;;
  prev-tag)
    local tag="${2:-}"
    [[ "$#" -eq 2 ]] || usage
    valid_tag "$tag"
    prev_tag "$tag"
    ;;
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
