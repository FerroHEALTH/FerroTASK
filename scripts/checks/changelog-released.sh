#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Released-section guard: every `## [X.Y.Z]` section of CHANGELOG.md reads
# exactly as it does in CHANGELOG.md at tag vX.Y.Z.
#
# A release's notes are its changelog section at the tag, and the published
# release is immutable, so a section that changes after its cut makes the
# changelog disagree with what shipped. The usual cause is a merge that files
# a later entry under the version cut before it. A section whose tag does not
# exist yet (the release pull request, before the tag is pushed) is skipped
# with a note. No specification governs this: our own design.
#
# A tag missing from a shallow checkout is fetched from origin; a tag origin
# has and the fetch cannot read fails the guard.
#
# Usage:
#   scripts/checks/changelog-released.sh
#   scripts/checks/changelog-released.sh --self-test
#
# Exit 0 = every tagged section agrees. Exit 1 = a section drifted.
set -euo pipefail

# shellcheck source=scripts/lib/tag-fetch.sh
. "$(dirname "${BASH_SOURCE[0]}")/../lib/tag-fetch.sh"

# The self-test builds a stub repository, its own origin, with a copy of this
# script: a section that reads as it did at its tag passes, an untagged one is
# skipped, and one edited after its tag fails. A full clone whose HEAD is a
# tag pushed after the clone keeps HEAD^1 once the guard fetches that tag.
self_test() {
  local script lib work status full
  script="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"
  lib="$(cd "$(dirname "${BASH_SOURCE[0]}")/../lib" && pwd)/tag-fetch.sh"
  work="$(mktemp -d)"
  mkdir -p "$work/scripts/checks" "$work/scripts/lib"
  cp "$script" "$work/scripts/checks/changelog-released.sh"
  cp "$lib" "$work/scripts/lib/tag-fetch.sh"
  # stub_git [-C DIR] ARGS: git as the self-test, in the stub or in DIR.
  stub_git() {
    local dir="$work"
    if [[ "$1" == -C ]]; then
      dir="$2"
      shift 2
    fi
    git -C "$dir" -c user.name=self-test -c user.email=self-test@example.org \
      -c commit.gpgsign=false -c tag.gpgsign=false -c core.hooksPath=/dev/null "$@"
  }
  # expect NAME WANT [DIR]: the guard over the stub's tree, or DIR, exits WANT.
  expect() {
    local name="$1" want="$2" dir="${3:-$work}"
    status=0
    (cd "$dir" && bash scripts/checks/changelog-released.sh) > "$work/out" 2>&1 || status=$?
    if [[ "$status" -ne "$want" ]]; then
      echo "changelog-released: self-test failed: $name exited $status, wanted $want." >&2
      cat "$work/out" >&2
      exit 1
    fi
  }
  stub_git init -q -b main
  stub_git remote add origin "$work"
  printf '# Changelog\n\n## [Unreleased]\n\n## [0.0.1] - 2026-10-20\n\n### Added\n\n- The setup.\n' > "$work/CHANGELOG.md"
  stub_git add -A
  stub_git commit -q -m "release: v0.0.1"
  stub_git tag v0.0.1
  expect "a section that reads as at its tag" 0
  perl -0pi -e 's/## \[Unreleased\]\n/## [Unreleased]\n\n## [0.0.2] - 2026-10-21\n\n### Added\n\n- Next.\n/' "$work/CHANGELOG.md"
  expect "a section not tagged yet" 0
  perl -0pi -e 's/- The setup\./- The setup.\n- A late entry./' "$work/CHANGELOG.md"
  expect "a section edited after its tag" 1
  # A seed pushes two commits to a bare origin, the clone takes both with no
  # tag, then the seed tags the clone's HEAD and pushes the tag.
  full="$work/full"
  stub_git init -q --bare -b main "$full/origin.git"
  stub_git clone -q --no-tags "$work" "$full/seed"
  stub_git -C "$full/seed" remote set-url origin "$full/origin.git"
  perl -0pi -e 's/## \[0\.0\.1\]/## [0.0.2] - 2026-10-22\n\n### Added\n\n- Head.\n\n## [0.0.1]/' "$full/seed/CHANGELOG.md"
  stub_git -C "$full/seed" commit -q -am "release: v0.0.2"
  stub_git -C "$full/seed" push -q origin main
  stub_git clone -q --no-tags "$full/origin.git" "$full/clone"
  stub_git -C "$full/seed" tag v0.0.2
  stub_git -C "$full/seed" push -q origin v0.0.2
  mkdir -p "$full/clone/scripts"
  cp -R "$work/scripts/checks" "$work/scripts/lib" "$full/clone/scripts/"
  expect "a full clone whose HEAD is a tag it lacks" 0 "$full/clone"
  if ! stub_git -C "$full/clone" rev-parse -q --verify "HEAD^1" > /dev/null; then
    echo "changelog-released: self-test failed: the tag fetch cut HEAD^1 from a full clone." >&2
    exit 1
  fi
  rm -rf "$work"
  echo "changelog-released: self-test OK."
}

if [[ "${1:-}" == "--self-test" ]]; then
  self_test
  exit 0
fi

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"

readonly FIRST_CHECKED=0.0.1

# The section of version $2 in file $1: its heading through the line before
# the next version heading or the first link reference.
section() {
  local file="$1" version="$2"
  awk -v v="$version" 'BEGIN { h = "## [" v "]" }
    index($0, h) == 1 { p = 1; print; next }
    p && (/^## \[/ || /^\[[^]]+\]: /) { exit }
    p' "$file"
}

# 0 when version $1 is at or after FIRST_CHECKED.
checked() {
  local version="$1"
  [[ "$(printf '%s\n%s\n' "$FIRST_CHECKED" "$version" | sort -V | head -n1)" == "$FIRST_CHECKED" ]]
}

fail=0
tagged=0
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
while IFS= read -r v; do
  checked "$v" || continue
  tag="v$v"
  if ! git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
    rc=0
    git ls-remote --exit-code --tags origin "refs/tags/$tag" >/dev/null 2>&1 || rc=$?
    if [[ "$rc" == 2 ]]; then
      echo "  $tag: not tagged yet, skipped"
      continue
    elif [[ "$rc" != 0 ]]; then
      echo "  DRIFT: cannot ask origin for $tag (git ls-remote exit $rc)" >&2
      fail=1
      continue
    fi
    if ! fetch_tag "$tag"; then
      echo "  DRIFT: origin has $tag but the fetch failed" >&2
      fail=1
      continue
    fi
  fi
  git show "$tag:CHANGELOG.md" >"$work/tagged"
  if diff -u --label "$tag:CHANGELOG.md" --label CHANGELOG.md \
    <(section "$work/tagged" "$v") <(section CHANGELOG.md "$v") >"$work/diff"; then
    echo "  OK: [$v] reads as it does at $tag"
    tagged=$((tagged + 1))
  else
    echo "  DRIFT: [$v] differs from its text at $tag:" >&2
    cat "$work/diff" >&2
    fail=1
  fi
done < <(sed -nE 's/^## \[([0-9]+\.[0-9]+\.[0-9]+)\].*/\1/p' CHANGELOG.md)

if [[ "$fail" != 0 ]]; then
  echo "changelog-released: a released section changed after its tag; move the entry to [Unreleased]" >&2
  exit 1
fi
echo "changelog-released: OK ($tagged tagged section(s) agree)"
