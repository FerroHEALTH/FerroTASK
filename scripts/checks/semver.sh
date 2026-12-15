#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
#
# The SemVer judge of the published crates (.claude/rules/crates-publishing.md),
# after FerroBRIDGE's judge of the same name: cargo-semver-checks compares a
# crate's public API with a baseline and refuses a breaking change that the
# version does not answer with a minor bump while the crate is 0.x (0.1.7 to
# 0.2.0). The rule is The Cargo Book, "SemVer Compatibility"
# (https://doc.rust-lang.org/cargo/reference/semver.html), alone: a 0.y.z
# release "can treat changes in "y" as a major release, and "z" as a minor
# release". A public dependency (scripts/lib/public-deps.sh) moved to another
# compatibility line breaks the crate where the judge cannot see it, so it
# needs the minor. No specification governs where the judge runs: our own
# design. The `guards` job of ci.yml runs it on a pull request and in the
# merge queue against the target branch, over the crates crate-version-guard.sh
# names; the release lane's crates.io leg joins with the first published
# crate. A version steps once per publish, so a crate whose version at the
# target branch is above its newest release, unpublished, is judged against
# that release: the change is part of the step the next publish carries. The
# judge runs every lint (`--release-type patch`) and names the level the
# change needs; the step from the baseline must reach it.
#
# Each crate is judged on more than one feature set, because the
# cargo-semver-checks README (v0.52.0) says it does not catch "breaking
# changes that exist when only a subset of all crate features are activated":
# the judge's own default (every feature but the unstable-named ones), and,
# for a crate with features, --only-explicit-features, what a dependant built
# with default-features = false compiles against.
#
#   semver.sh [--baseline-rev <rev>] [<crate>...]
#       Judge the named crates, or every publishable crate past 0.0.0, against
#       <rev> or, without it, against each crate's newest release on
#       crates.io. With <rev>, a crate whose version there is unpublished is
#       judged against its newest release. A crate at its baseline's version,
#       or new since it, is left out.
#   semver.sh --pin
#       Print the cargo-semver-checks version docs/VERSIONS.md pins.
#   semver.sh --self-test
#       Run the public dependency verdict over fixtures, with no judge and no
#       network.
#
# The installed cargo-semver-checks must be the pinned version. Exit 0 when
# every crate's version answers its change, 1 when one does not, 2 on a usage
# or setup error.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
# shellcheck disable=SC1091 # shellcheck is not run with -x; the library is checked on its own
. scripts/lib/public-deps.sh

usage() {
  echo "usage: semver.sh [--baseline-rev <rev>] [<crate>...] | --pin | --self-test" >&2
  exit 2
}

# Whether $1 and $2 share their compatibility line: the major, and the minor
# too while the major is 0 (the Cargo caret rule).
same_line() {
  local a="$1" b="$2"
  if [[ "${a%%.*}" == "0" ]]; then
    [[ "$(cut -d. -f1-2 <<<"$a")" == "$(cut -d. -f1-2 <<<"$b")" ]]
  else
    [[ "${a%%.*}" == "${b%%.*}" ]]
  fi
}

# The level of the step from $1 to $2 as cargo-semver-checks names it under
# The Cargo Book's rule: major when the left-most non-zero component moves,
# minor when the next one does, patch otherwise, and none for no step.
step_level() {
  local from="$1" to="$2"
  local a1 a2 a3 b1 b2 b3
  IFS=. read -r a1 a2 a3 <<<"$from"
  IFS=. read -r b1 b2 b3 <<<"$to"
  if [[ "$a1" != "$b1" ]]; then
    echo major
  elif [[ "$a2" != "$b2" ]]; then
    if [[ "$b1" == 0 ]]; then echo major; else echo minor; fi
  elif [[ "$a3" != "$b3" ]]; then
    if [[ "$b1" == 0 ]] && [[ "$b2" == 0 ]]; then
      echo major
    elif [[ "$b1" == 0 ]]; then
      echo minor
    else
      echo patch
    fi
  else
    echo none
  fi
}

# The order of a level: a patch step answers what needs none.
rank() {
  local level="$1"
  case "$level" in
    none | patch) echo 0 ;;
    minor) echo 1 ;;
    major) echo 2 ;;
    *) return 1 ;;
  esac
}

# The level the judge's output on stdin says the change needs (none, minor or
# major); empty when it printed no summary. The judge runs with
# `--release-type patch`, so its summary names the highest level a failed lint
# requires: a run classified by the version step alone skips every lint the
# step answers, and a minor step on 0.x skips them all (FerroHEALTH/FerroBRIDGE#2675).
judged_level() {
  awk '
    { gsub(/\033\[[0-9;]*m/, "") }
    $1 == "Summary" {
      if ($0 ~ /requires new major version/) level = "major"
      else if ($0 ~ /requires new minor version/) level = "minor"
      else level = "none"
    }
    END { if (level != "") print level }
  '
}

# The verdict on crate $1 stepping from $2 to $3 when the judge found the
# change needs level $4: the step must reach that level.
step_verdict() {
  local crate="$1" previous="$2" current="$3" needed="$4" step
  step="$(step_level "$previous" "$current")"
  if [[ "$(rank "$needed")" -gt "$(rank "$step")" ]]; then
    echo "::error::semver: $crate $previous -> $current is a $step-level step and its change needs $needed; a breaking change bumps the minor while the crate is 0.x (.claude/rules/crates-publishing.md)." >&2
    return 1
  fi
  echo "semver: $crate $previous -> $current is a $step-level step; its change needs $needed"
}

# The baseline a crate is judged against when the target branch holds version
# $1 and its newest release is $2: `rev` while the branch is at that release
# or has none above it, `release` while the branch holds an unpublished step.
baseline_kind() {
  local at_rev="$1" released="$2"
  if [[ -n "$released" ]] && [[ "$at_rev" != "$released" ]] &&
    [[ "$(printf '%s\n%s\n' "$at_rev" "$released" | sort -V | tail -n 1)" == "$at_rev" ]]; then
    echo release
  else
    echo rev
  fi
}

# The third-party crates crate $1 declares public in the tree and, when $2
# names a revision, at that revision too, one per line (FerroHEALTH/FerroBRIDGE#1851).
declared_of() {
  local crate="$1" revision="${2:-}"
  {
    declared_public < "crates/$crate/Cargo.toml"
    [[ -z "$revision" ]] || git show "$revision:crates/$crate/Cargo.toml" 2>/dev/null | declared_public
  } | LC_ALL=C sort -u
}

# The public dependency lines (scripts/lib/public-deps.sh) of crate $1
# in the tree, given the declared third-party names $2.
tree_lines() {
  local crate="$1" declared="$2"
  manifest_requirements Cargo.toml "crates/$crate/Cargo.toml" | public_lines "$declared"
}

# The public dependency lines of the crates.io dependencies document on stdin,
# given the declared third-party names $1.
document_lines() {
  local declared="$1"
  jq -r '.dependencies[] | select(.kind == "normal") | "\(.crate_id) \(.req)"' | public_lines "$declared"
}

# The verdict on crate $1 moving from $2 to $3 while the public dependencies
# `moved` ($4) left their lines: the move breaks its consumers, so it needs
# another line of its own.
dependency_verdict() {
  local crate="$1" previous="$2" current="$3" moved="$4"
  [[ -n "$moved" ]] || return 0
  if same_line "$previous" "$current"; then
    echo "::error::semver: $crate moves from $previous to $current while a public dependency moves to another compatibility line ($moved); that breaks its consumers, so it bumps the minor (.claude/rules/crates-publishing.md)." >&2
    return 1
  fi
  echo "semver: $crate leaves its line for its public dependencies ($moved)"
}

# The verdict over a scratch tree and a crates.io document, with no judge and
# no network: a declared serde_json and jiff count as family crates do (FerroHEALTH/FerroBRIDGE#1851).
self_test() {
  local tmp failures=0
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' RETURN
  mkdir -p "$tmp/crates/demo"
  printf '{"dependencies": [
    {"crate_id": "openehr-rm", "req": "^0.0.135", "kind": "normal"},
    {"crate_id": "serde_json", "req": "^1.0.0", "kind": "normal"},
    {"crate_id": "jiff", "req": "^0.2.0", "kind": "normal"},
    {"crate_id": "regex", "req": "^1.0.0", "kind": "normal"},
    {"crate_id": "tokio", "req": "^1.0.0", "kind": "dev"}]}' > "$tmp/release.json"
  # The tree requiring openehr-rm $1, serde_json $2, jiff $3 and regex $4,
  # declaring $5 public.
  tree() {
    local openehr_rm="$1" serde_json="$2" jiff="$3" regex="$4" declaration="$5"
    printf '[workspace]\nmembers = ["crates/demo"]\n\n[workspace.dependencies]\nopenehr-rm = "%s"\nserde_json = "%s"\njiff = { version = "%s", default-features = false }\nregex = "%s"\n' \
      "$openehr_rm" "$serde_json" "$jiff" "$regex" > "$tmp/Cargo.toml"
    printf '[package]\nname = "demo"\nversion = "0.1.4"\n\n[package.metadata.ferrohealth]\npublic-dependencies = [%s]\n\n[dependencies]\nopenehr-rm.workspace = true\nserde_json.workspace = true\njiff.workspace = true\nregex.workspace = true\n' \
      "$declaration" > "$tmp/crates/demo/Cargo.toml"
  }
  expect() {
    local version="$3" baseline="$4"
    local want="$1" label="$2" got=0
    (
      cd "$tmp"
      declared="$(declared_of demo)"
      dependency_verdict demo "$baseline" "$version" \
        "$(moved_lines "$(document_lines "$declared" < release.json)" "$(tree_lines demo "$declared")")"
    ) > /dev/null 2>&1 || got=1
    if [[ "$got" -ne "$want" ]]; then
      echo "semver: self-test: $label: exit $got, wanted $want" >&2
      failures=$((failures + 1))
    fi
  }

  tree 0.0.135 1.0.9 0.2.5 1.11.0 '"serde_json", "jiff"'
  expect 0 "patch steps on every line" 0.1.4 0.1.3
  tree 0.0.135 1.0.0 0.2.0 2.0.0 '"serde_json", "jiff"'
  expect 0 "an undeclared regex on another line with a patch step" 0.1.4 0.1.3
  tree 0.0.136 1.0.0 0.2.0 1.0.0 '"serde_json", "jiff"'
  expect 1 "a family dependency on another line with a patch step" 0.1.4 0.1.3
  tree 0.0.135 2.0.0 0.2.0 1.0.0 '"serde_json", "jiff"'
  expect 1 "a declared serde_json on another line with a patch step" 0.1.4 0.1.3
  expect 0 "a declared serde_json on another line with the next minor" 0.2.0 0.1.3
  tree 0.0.135 1.0.0 0.3.0 1.0.0 '"serde_json", "jiff"'
  expect 1 "a declared jiff on another line with a patch step" 0.1.4 0.1.3
  expect 0 "a declared jiff on another line with a minor that skips one" 0.3.0 0.1.3
  tree 0.0.135 1.0.0 0.3.0 1.0.0 '"serde_json"'
  expect 0 "an undeclared jiff on another line with a patch step" 0.1.4 0.1.3

  kind() {
    local branch_version="$3" released="$4"
    local want="$1" label="$2" got
    got="$(baseline_kind "$branch_version" "$released")"
    if [[ "$got" != "$want" ]]; then
      echo "semver: self-test: $label: $got, wanted $want" >&2
      failures=$((failures + 1))
    fi
  }
  kind rev "a branch at its newest release" 0.1.3 0.1.3
  kind release "a branch holding an unpublished patch" 0.1.4 0.1.3
  kind release "a branch holding an unpublished minor" 0.2.0 0.1.3
  kind rev "a crate with no release" 0.1.0 ""
  kind rev "a branch below its newest release" 0.1.2 0.1.3

  # The level of a step, cargo-semver-checks' names under The Cargo Book.
  level() {
    local want="$1" from="$2" to="$3"
    local got
    got="$(step_level "$from" "$to")"
    if [[ "$got" != "$want" ]]; then
      echo "semver: self-test: step $from -> $to: $got, wanted $want" >&2
      failures=$((failures + 1))
    fi
  }
  level minor 0.1.3 0.1.4
  level major 0.1.3 0.2.0
  level major 0.0.3 0.0.4
  level patch 1.2.3 1.2.4
  level minor 1.2.3 1.3.0
  level major 1.2.3 2.0.0
  level none 0.1.3 0.1.3

  # The level read from the judge's summary, with its colour codes.
  judged() {
    local want="$1" label="$2" summary="$3"
    local got
    got="$(printf '%b\n' "$summary" | judged_level)"
    if [[ "$got" != "$want" ]]; then
      echo "semver: self-test: judged $label: '$got', wanted '$want'" >&2
      failures=$((failures + 1))
    fi
  }
  judged major "a major lint failed" '     Checked [   0.1s] 260 checks: 259 pass, 1 fail, 0 warn, 0 skip\n\n     Summary semver requires new major version: 1 major and 0 minor checks failed'
  judged minor "a minor lint failed" '     Summary semver requires new minor version: 0 major and 1 minor checks failed'
  judged none "every lint passed" '     \033[1;32mSummary\033[0m no semver update required'
  judged "" "no summary" 'error: failed to build rustdoc for crate demo'

  # The verdict on a step against the level the judge found.
  verdict() {
    local from="$3" to="$4" found="$5"
    local want="$1" label="$2" got=0
    step_verdict demo "$from" "$to" "$found" > /dev/null 2>&1 || got=1
    if [[ "$got" -ne "$want" ]]; then
      echo "semver: self-test: verdict $label: exit $got, wanted $want" >&2
      failures=$((failures + 1))
    fi
  }
  verdict 1 "a break on a patch step" 0.1.3 0.1.4 major
  verdict 0 "a break on a minor step" 0.1.3 0.2.0 major
  verdict 0 "a break on a 0.0.z step" 0.0.3 0.0.4 major
  verdict 0 "a minor-level change on a patch step" 0.1.3 0.1.4 minor
  verdict 0 "no change on a minor step" 0.1.3 0.2.0 none
  verdict 1 "a break on a patch step past 1.0" 1.2.3 1.2.4 major
  verdict 1 "a minor-level change on a patch step past 1.0" 1.2.3 1.2.4 minor

  if [[ "$failures" -ne 0 ]]; then
    echo "semver: self-test: $failures case(s) failed" >&2
    return 1
  fi
  echo "semver: self-test passed"
}

if [[ "${1:-}" == "--self-test" ]]; then
  [[ "$#" -eq 1 ]] || usage
  self_test
  exit
fi

# The Pin cell of the cargo-semver-checks row, its backticks stripped.
pin="$(awk -F'|' '{ k = $2; gsub(/[` ]/, "", k) } k == "cargo-semver-checks" { v = $3; gsub(/[^0-9.]/, "", v); print v; exit }' docs/VERSIONS.md)"
if [[ -z "$pin" ]]; then
  echo "semver: docs/VERSIONS.md pins no cargo-semver-checks version" >&2
  exit 2
fi
if [[ "${1:-}" == "--pin" ]]; then
  [[ "$#" -eq 1 ]] || usage
  echo "$pin"
  exit 0
fi

baseline_rev=""
if [[ "${1:-}" == "--baseline-rev" ]]; then
  [[ "$#" -ge 2 ]] || usage
  baseline_rev="$2"
  shift 2
fi

if ! installed="$(cargo semver-checks --version 2>/dev/null)"; then
  echo "semver: cargo-semver-checks is not installed; install $pin (cargo binstall cargo-semver-checks@$pin)" >&2
  exit 2
fi
if [[ "$installed" != "cargo-semver-checks $pin" ]]; then
  echo "semver: found '$installed', docs/VERSIONS.md pins $pin" >&2
  exit 2
fi

# The `[package]` table's own `version` in the manifest on stdin.
package_version() {
  awk -F'"' '/^\[package\]/{p=1; next} /^\[/{p=0} p && /^version[[:space:]]*=/{print $2; exit}'
}

# The crates.io API document at path $1 under /api/v1/crates/.
crates_io() {
  local path="$1"
  curl --proto '=https' --tlsv1.2 -sSL --fail \
    -H 'User-Agent: ferrotask-semver (scripts/checks/semver.sh)' \
    "https://crates.io/api/v1/crates/$path" 2>/dev/null
}

# The newest stable release of crate $1 on crates.io; empty when it has none.
newest_release() {
  local crate="$1"
  crates_io "$crate" | jq -r '.crate.max_stable_version // empty' || true
}

# The version crate $1 has at the baseline: its manifest at the revision the
# crate is judged against, or its newest stable release on crates.io; empty
# when it has none.
baseline_version() {
  local crate="$1"
  if [[ -n "$crate_rev" ]]; then
    git show "$crate_rev:crates/$crate/Cargo.toml" 2>/dev/null | package_version || true
  else
    newest_release "$crate"
  fi
}

revision_lines() {
  local crate="$1" revision="$2" declared="$3"
  manifest_requirements <(git show "$revision:Cargo.toml") <(git show "$revision:crates/$crate/Cargo.toml") |
    public_lines "$declared"
}
release_lines() {
  local crate="$1" version="$2" declared="$3"
  crates_io "$crate/$version/dependencies" | document_lines "$declared"
}

# The public dependencies of crate $1 that moved to another compatibility line
# since version $2 at the baseline (FerroHEALTH/FerroBRIDGE#1777). Against a revision, the newest
# release on crates.io counts too while it shares the line of $2: a move that
# landed under an unpublished patch still breaks the consumers of that release.
# A third-party crate the tree or the baseline declares counts on both (FerroHEALTH/FerroBRIDGE#1851).
moved_since() {
  local crate="$1" previous="$2" current published moved="" declared
  declared="$(declared_of "$crate" "$crate_rev")"
  current="$(tree_lines "$crate" "$declared")"
  if [[ -n "$crate_rev" ]]; then
    moved="$(moved_lines "$(revision_lines "$crate" "$crate_rev" "$declared")" "$current")"
    published="$(newest_release "$crate")"
    if [[ -n "$published" ]] && ! same_line "$published" "$previous"; then published=""; fi
  else
    published="$previous"
  fi
  if [[ -z "$moved" ]] && [[ -n "$published" ]]; then
    moved="$(moved_lines "$(release_lines "$crate" "$published" "$declared")" "$current")"
  fi
  echo "$moved"
}

# The feature selections crate $1 is judged on, one line of
# cargo-semver-checks flags each; an empty line is the judge's own default.
feature_sets() {
  local crate="$1"
  echo ""
  # A crate with no features has one feature set.
  if grep -q '^\[features\]' "crates/$crate/Cargo.toml"; then
    echo "--only-explicit-features"
  fi
}

crates=("$@")
if [[ "${#crates[@]}" -eq 0 ]]; then
  for manifest in crates/*/Cargo.toml; do
    # A member that says `publish = false` is never published.
    grep -qE '^publish[[:space:]]*=[[:space:]]*false' "$manifest" && continue
    crates+=("$(basename "$(dirname "$manifest")")")
  done
fi

log="$(mktemp)"
trap 'rm -f "$log"' EXIT
failed=""
for crate in "${crates[@]}"; do
  [[ -f "crates/$crate/Cargo.toml" ]] || { echo "semver: no crate crates/$crate" >&2; exit 2; }
  current="$(package_version < "crates/$crate/Cargo.toml")"
  if [[ "$current" == "0.0.0" ]]; then
    echo "semver: $crate is a 0.0.0 name reservation with no release, skipped"
    continue
  fi
  crate_rev="$baseline_rev"
  if [[ -n "$baseline_rev" ]]; then
    at_rev="$(git show "$baseline_rev:crates/$crate/Cargo.toml" 2>/dev/null | package_version || true)"
    if [[ "$(baseline_kind "$at_rev" "$(newest_release "$crate")")" == release ]]; then
      echo "semver: $crate is at the unpublished $at_rev at $baseline_rev, so it is judged against its newest release"
      crate_rev=""
    fi
  fi
  against="${crate_rev:-crates.io}"
  previous="$(baseline_version "$crate")"
  if [[ -z "$previous" ]] || [[ "$previous" == "0.0.0" ]]; then
    echo "semver: $crate has no release at $against to compare with"
    continue
  fi
  if [[ "$previous" == "$current" ]]; then
    echo "semver: $crate is at $current at $against too, nothing to judge"
    continue
  fi
  echo "semver: $crate $previous -> $current against $against"
  # The array is never empty, so bash 3.2 under `set -u` expands it.
  # `--release-type patch` makes the judge run every lint and name the level
  # the change needs; step_verdict then holds the step to that level.
  args=(check-release --package "$crate" --release-type patch --color never)
  [[ -z "$crate_rev" ]] || args+=(--baseline-rev "$crate_rev")
  judged=true
  needed=none
  while IFS= read -r selection; do
    run=("${args[@]}")
    # The selection is a list of flags that splits on whitespace by design.
    # shellcheck disable=SC2206
    [[ -z "$selection" ]] || run+=($selection)
    label="${selection:-the default feature set}"
    echo "semver: $crate on $label"
    status=0
    cargo semver-checks "${run[@]}" < /dev/null > "$log" 2>&1 || status=$?
    cat "$log"
    # Only a summary the judge printed counts as a judgement; a build that
    # fails is named apart from a break.
    level="$(judged_level < "$log")"
    if [[ -z "$level" ]] || { [[ "$status" -ne 0 ]] && [[ "$level" == none ]]; }; then
      echo "::error::semver: cargo-semver-checks could not judge $crate $current against $previous on $label (exit $status); see its output above." >&2
      judged=false
      break
    fi
    echo "semver: $crate on $label needs $level"
    [[ "$(rank "$level")" -le "$(rank "$needed")" ]] || needed="$level"
  done < <(feature_sets "$crate")
  if [[ "$judged" == true ]] && ! step_verdict "$crate" "$previous" "$current" "$needed"; then
    judged=false
  fi
  if [[ "$judged" != true ]]; then
    failed="$failed $crate"
    continue
  fi
  # A public dependency on another line breaks the crate where the judge
  # cannot see it (FerroHEALTH/FerroBRIDGE#1777), so it needs the minor.
  dependency_verdict "$crate" "$previous" "$current" "$(moved_since "$crate" "$previous")" ||
    failed="$failed $crate"
done

if [[ -n "$failed" ]]; then
  echo "semver: refused:$failed" >&2
  exit 1
fi
echo "semver: every judged version answers its change"
