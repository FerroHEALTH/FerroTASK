#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Which workspace packages a change reaches, and so whether the Rust tier of
# CI runs. The CI `detect` job reads it. No specification governs this: our
# own design, FerroBRIDGE's selection (FerroHEALTH/FerroBRIDGE, the same
# script) adapted to FerroTASK's paths.
#
# Usage:
#   scripts/checks/affected.sh --base <rev> [--head <rev>]
#   scripts/checks/affected.sh --all
#   scripts/checks/affected.sh --self-test
#
#   --base <rev>   the revision the change is measured from
#   --head <rev>   the revision the change ends at (default HEAD)
#   --all          every package (a push to main, a merge group, a dispatch)
#   --self-test    checks the classification on synthetic paths against the
#                  real workspace graph
#
# Output: key=value lines on stdout, the form $GITHUB_OUTPUT reads:
#   all            true when a changed path reaches everything
#   packages       the affected packages, space-separated, in workspace order
#   rust           true when any package is affected
#   release        true when the change reaches ferrotask-server or
#                  ferrotask-console, the binaries the release ships, or
#                  touches an input of the release lane itself
#                  (release_input below), so the CI `release-dry-run`
#                  job rehearses the release
#   e2e            true when a package whose suite starts containers behind
#                  FERROTASK_E2E is affected
#   e2e_packages   those packages, space-separated
#
# A path under a member's directory reaches that member. A member reached so
# reaches its normal and build dependants, transitively, and their
# dev-dependants. A path outside every member reaches everything unless it
# is listed as inert below; an unknown path therefore runs the Rust tier, so
# a new input is never silently unguarded.
#
# Exit 0 on success, 1 on a failed self-test or a graph it cannot read, 2 on a
# usage error.
set -euo pipefail
cd "$(dirname "$0")/../.."

die() {
  echo "affected: $*" >&2
  exit 1
}

usage() {
  sed -n '/^# Usage:/,/^# Output:/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//' >&2
  exit 2
}

# The members whose suites start containers behind FERROTASK_E2E, which the
# CI `e2e` job runs.
readonly E2E_PACKAGES="ferrotask-testkit ferrotask-store ferrotask-server"

# The jq program that lists the workspace members of a `cargo metadata` graph.
readonly MEMBER_NAMES='[.members[].name] | join(" ")'

# How one changed path is classified: `inert` (no cargo result reads it),
# `global` (it reaches everything), `packages <names>` (it reaches the named
# members as their own files would), `manifest` and `lock` (the root
# manifest and the lockfile, read line by line), or `member` (it lies under
# crates/, app/ or tools/ and maps to the member owning it). A path no rule names is
# global, so a build or test input is never marked inert by omission.
classify() {
  local path="$1"
  case "$path" in
    Cargo.toml) echo manifest ;;
    Cargo.lock) echo lock ;;
    # The Rust tier's own definition, and this script.
    .github/workflows/ci.yml | .github/actions/setup-rust/* | scripts/checks/affected.sh) echo global ;;
    .github/*) echo inert ;;
    # Read by the testkit's pins test, which holds every image to its row.
    docs/VERSIONS.md) echo "packages ferrotask-testkit" ;;
    .claude/* | .idea/* | assets/* | scripts/gh/* | scripts/release/* | scripts/lib/*) echo inert ;;
    # The prose under docs/; a vendored corpus under docs/specs/ is read by
    # tests and stays global.
    docs/*.md) echo inert ;;
    # The console's screenshots and the script that copies them in.
    docs/screenshots/* | scripts/site/*) echo inert ;;
    # The site, which docs.yml builds.
    website/*) echo inert ;;
    CHANGELOG.md | CLAUDE.md | CODE_OF_CONDUCT.md | CONTRIBUTING.md | GOVERNANCE.md) echo inert ;;
    MAINTAINERS.md | README.md | SECURITY.md | SUPPORT.md | LICENSE | NOTICE) echo inert ;;
    .gitattributes | .gitignore | sonar-project.properties | changelog.d/*) echo inert ;;
    # The guards, each run by its own tier-1 step on every change.
    scripts/checks/badge-logos/*) echo inert ;;
    scripts/checks/bash-compat.sh | scripts/checks/comment-style.sh) echo inert ;;
    scripts/checks/changelog-guard.sh | scripts/checks/changelog-released.sh | scripts/checks/spec-pr.sh) echo inert ;;
    scripts/checks/changelog-security.sh | scripts/checks/changelog-structure.sh) echo inert ;;
    scripts/checks/release-window.sh) echo inert ;;
    scripts/checks/conflict-markers.sh | scripts/checks/readme-badges.sh) echo inert ;;
    scripts/checks/todo-issues.sh | scripts/checks/versions.sh) echo inert ;;
    scripts/checks/corpus-isolation.sh | scripts/checks/writing-style.sh) echo inert ;;
    scripts/checks/errata.sh | scripts/checks/vex-coverage.sh) echo inert ;;
    scripts/checks/vex-advisories.sh | scripts/checks/vex-reachability.sh | scripts/checks/vex-shipped.sh) echo inert ;;
    scripts/checks/advisory-exceptions.sh) echo inert ;;
    scripts/checks/test-timing.sh | scripts/checks/test-files.sh) echo inert ;;
    scripts/checks/one-form.sh | scripts/checks/renaming-import.sh) echo inert ;;
    scripts/checks/generated-files.sh | scripts/checks/generated.list) echo inert ;;
    scripts/checks/design-record.sh | scripts/checks/ci-gates.sh) echo inert ;;
    scripts/checks/doc-length.sh | scripts/checks/doc-length.txt) echo inert ;;
    scripts/checks/draft-bmm.sh | scripts/checks/image-registry.sh) echo inert ;;
    scripts/checks/duplication.sh | scripts/checks/duplication.count) echo inert ;;
    scripts/checks/duplication-baseline.txt | scripts/checks/file-length.sh) echo inert ;;
    scripts/checks/file-length-allow.txt | scripts/checks/forwarders.sh) echo inert ;;
    scripts/checks/forwarders.count | scripts/checks/forwarders-baseline.txt) echo inert ;;
    scripts/checks/crate-version-guard.sh | scripts/checks/semver.sh) echo inert ;;
    scripts/checks/family-scripts.sh | scripts/checks/pin-freshness.sh) echo inert ;;
    scripts/checks/usage-report-off.sh | scripts/vendor/ferropulse-schemas.sh) echo inert ;;
    # The badge gate and the badges and pass lists it holds; a corpus test
    # that reads a pass list names it here when it lands. The TP cases are
    # run by ferrotask-tp's `conformance` test and, for a store case,
    # ferrotask-store's `tp_cases`.
    conformance/tp-cases/*) echo "packages ferrotask-tp ferrotask-store" ;;
    scripts/checks/conformance.sh | conformance/*) echo inert ;;
    # The release lane's inputs, which no cargo result reads: the image, the
    # quickstart and the scanner's configuration (release-dry-run.yml
    # rehearses them), and the VEX documents (the `vex` job reads them on
    # every change).
    docker/* | .dockerignore | compose.yaml | compose.caddy.yaml | Caddyfile | scripts/checks/https-overlay.sh | trivy.yaml | .trivyignore.yaml) echo inert ;;
    scripts/security/* | security/*) echo inert ;;
    # The console's suite holds every call of the console to these documents.
    app/ferrotask-server/openapi.json | app/ferrotask-server/openapi-operator.json | app/ferrotask-server/openapi-discovery.json)
      echo "packages ferrotask-server ferrotask-console"
      ;;
    crates/* | app/* | tools/*) echo member ;;
    *) echo global ;;
  esac
}

# The workspace graph from cargo metadata, as JSON:
#   {members: [{name, dir}], lib: [[a, b]], dev: [[a, b]]}
# where [a, b] in `lib` means b depends on a as a normal or build dependency,
# and in `dev` as a dev-dependency.
graph() {
  local metadata
  metadata="$(cargo metadata --no-deps --format-version 1 --locked)" ||
    die "cargo metadata failed"
  jq -c '
    .workspace_root as $root
    | [.packages[] | {name, dir: (.manifest_path | ltrimstr($root + "/") | rtrimstr("/Cargo.toml"))}] as $members
    | [.packages[] as $p | $p.dependencies[] | select(.path != null)
        | (.path | ltrimstr($root + "/")) as $dir
        | ($members[] | select(.dir == $dir) | .name) as $from
        | {kind: (.kind // "normal"), edge: [$from, $p.name]}] as $deps
    | {members: $members,
       lib: ([$deps[] | select(.kind != "dev") | .edge] | unique),
       dev: ([$deps[] | select(.kind == "dev") | .edge] | unique)}
  ' <<<"$metadata"
}

# The members owning each path on stdin (one per line), or the word `orphan`
# for a path under crates/, app/ or tools/ that no member owns.
owners() {
  local graph="$1"
  jq -rR --argjson g "$graph" '
    . as $path
    | [$g.members[] | select(.dir as $d | $path | startswith($d + "/")) | .name] as $hit
    | if ($hit | length) == 0 then "orphan" else $hit[0] end
  '
}

# The members the seeds (members whose files changed) reach, in workspace
# order, space-separated: every normal or build dependant of a seed,
# transitively, because its own library changes; then the dev-dependants of
# those, which stop there, because a dev-dependency is in no library.
reach() {
  local graph="$1" seeds="$2"
  jq -rn --argjson g "$graph" --arg seeds "$seeds" '
    def hop($edges; $set): [$edges[] | select(.[0] as $f | $set | any(. == $f)) | .[1]];
    ($seeds | split(" ") | map(select(length > 0)) | unique) as $start
    | {set: $start, grew: true}
    | until(.grew | not;
        .set as $s
        | ($s + hop($g.lib; $s) | unique) as $next
        | {set: $next, grew: (($next | length) > ($s | length))})
    | (.set + hop($g.dev; .set) | unique) as $s
    | [$g.members[].name | select(. as $n | $s | any(. == $n))]
    | join(" ")
  '
}

has() {
  local list="$1" item="$2"
  case " $list " in *" $item "*) return 0 ;; *) return 1 ;; esac
}

# Prints the outputs for a set of affected members.
# The paths the release lane reads beside the code it builds: its
# workflows, the image, the quickstart, its scripts and the VEX record. They
# are inert to the Rust tier, so they decide the rehearsal on their own.
release_input() {
  case "$1" in
    .github/workflows/release*.yml | .github/workflows/scan-and-tag.yml) return 0 ;;
    .dockerignore | docker/* | compose.yaml | compose.caddy.yaml | Caddyfile | scripts/checks/https-overlay.sh | trivy.yaml | .trivyignore.yaml) return 0 ;;
    scripts/release/* | scripts/checks/vex-coverage.sh | security/vex/*) return 0 ;;
    *) return 1 ;;
  esac
}

# emit ALL PACKAGES [LANE]: the outputs, where LANE is true when a changed
# path is a release_input.
emit() {
  local all="$1" packages="$2" lane="${3:-false}" flag p e2e=""
  for p in $E2E_PACKAGES; do
    if has "$packages" "$p"; then e2e+="${e2e:+ }$p"; fi
  done
  echo "all=$all"
  echo "packages=$packages"
  if [[ -n "$packages" ]]; then flag=true; else flag=false; fi
  echo "rust=$flag"
  if [[ "$lane" = true ]] || has "$packages" ferrotask-server || has "$packages" ferrotask-console; then flag=true; else flag=false; fi
  echo "release=$flag"
  if [[ -n "$e2e" ]]; then flag=true; else flag=false; fi
  echo "e2e=$flag"
  echo "e2e_packages=$e2e"
}

# The zero-context diff of the root manifest, and the lockfile at the old or
# the new end of the change.
manifest_diff() {
  git diff -U0 "$base" "$head" -- Cargo.toml
}
lock_at() {
  local side="$1"
  if [[ "$side" = old ]]; then
    git show "$base:Cargo.lock"
  else
    git show "$head:Cargo.lock"
  fi
}

# The members a root-manifest change reaches, or ALL. A changed line that is
# a member's own `[workspace.dependencies]` entry reaches that member; any
# other line, a third-party requirement, a profile or a lint, reaches
# everything.
manifest_effect() {
  local graph="$1" names line name members
  members="$(jq -r "$MEMBER_NAMES" <<<"$graph")"
  names=""
  while IFS= read -r line; do
    case "$line" in
      '+++ '* | '--- '*) continue ;;
      '+'* | '-'*) line="${line#?}" ;;
      *) continue ;;
    esac
    name="${line%% = \{ path = \"*}"
    if [[ "$name" = "$line" ]] || ! has "$members" "$name"; then
      echo ALL
      return
    fi
    names+=" $name"
  done < <(manifest_diff)
  echo "$names"
}

# Every lockfile entry as `"name" "version" [source]`, sorted.
lock_entries() {
  awk '/^\[\[package\]\]/ { if (n != "") print n, v, s; n = v = s = "" }
       /^name = / { n = $3 } /^version = / { v = $3 } /^source = / { s = $3 }
       END { if (n != "") print n, v, s }' | sort
}

# The members a lockfile change reaches, or ALL. An entry that moved without
# a source is a member's version; a moved entry with a source is a
# third-party crate and reaches everything.
lock_effect() {
  local graph="$1" old new name version source names="" members
  members="$(jq -r "$MEMBER_NAMES" <<<"$graph")"
  old="$(lock_at old | lock_entries)" || {
    echo ALL
    return
  }
  new="$(lock_at new | lock_entries)" || {
    echo ALL
    return
  }
  while read -r name version source; do
    [[ -n "$name" ]] || continue
    name="${name//\"/}"
    if [[ -n "$source" ]] || [[ -z "$version" ]] || ! has "$members" "$name"; then
      echo ALL
      return
    fi
    names+=" $name"
  done < <(comm -3 <(printf '%s\n' "$old") <(printf '%s\n' "$new"))
  echo "$names"
}

# Answers ALL, naming on stderr the path that decided it.
everything() {
  echo "affected: $1 reaches every package" >&2
  echo ALL
}

# The affected members of a list of changed paths (stdin), or the word ALL.
affected_of() {
  local graph="$1" path class seeds="" members="" effect paths owner
  # The whole list is read first: an early answer of ALL would otherwise close
  # the pipe on a long list and fail its writer with SIGPIPE under pipefail.
  paths="$(cat)"
  while IFS= read -r path; do
    [[ -n "$path" ]] || continue
    class="$(classify "$path")"
    case "$class" in
      inert) ;;
      global)
        everything "$path"
        return
        ;;
      manifest | lock)
        if [[ "$class" = manifest ]]; then effect="$(manifest_effect "$graph")"; else effect="$(lock_effect "$graph")"; fi
        if [[ "$effect" = ALL ]]; then
          everything "$path"
          return
        fi
        seeds+=" $effect"
        ;;
      packages\ *) seeds+=" ${class#packages }" ;;
      member)
        members+="$path"$'\n'
        # The testkit's boundary test reads every member's manifest.
        case "$path" in */Cargo.toml) seeds+=" ferrotask-testkit" ;; *) ;; esac
        ;;
      *) ;;
    esac
  done <<<"$paths"
  if [[ -n "$members" ]]; then
    while IFS= read -r owner; do
      if [[ "$owner" = orphan ]]; then
        everything "an orphan path under crates/, app/ or tools/"
        return
      fi
      seeds+=" $owner"
    done < <(printf '%s' "$members" | owners "$graph")
  fi
  reach "$graph" "$seeds"
}

self_test() {
  command -v jq >/dev/null 2>&1 || die "jq is not installed"
  local graph failures=0 got want
  graph="$(graph)"
  # An expectation is ALL, the empty string (nothing), or `+member` tokens
  # that must be reached and `-member` tokens that must not.
  check() {
    local case_label="$1" case_changed="$2" case_want="$3"
    got="$(printf '%s\n' "$case_changed" | affected_of "$graph" 2>/dev/null)"
    case "$case_want" in
      ALL | "")
        if [[ "$got" != "$case_want" ]]; then
          echo "self-test: $case_label: expected '$case_want', got '$got'" >&2
          failures=$((failures + 1))
        fi
        return
        ;;
      *) ;;
    esac
    if [[ "$got" = ALL ]]; then
      echo "self-test: $case_label: expected '$case_want', got ALL" >&2
      failures=$((failures + 1))
      return
    fi
    for want in $case_want; do
      case "$want" in
        +*) has "$got" "${want#+}" && continue ;;
        -*) has "$got" "${want#-}" || continue ;;
        *) ;;
      esac
      echo "self-test: $case_label: expected $want, got '$got'" >&2
      failures=$((failures + 1))
    done
  }
  # The manifest and lockfile readers answer from these instead of git.
  local diff_text="" lock_old="" lock_new=""
  manifest_diff() { printf '%s\n' "$diff_text"; }
  lock_at() {
    local side="$1"
    if [[ "$side" = old ]]; then printf '%s\n' "$lock_old"; else printf '%s\n' "$lock_new"; fi
  }
  local q='"'
  # The versions below are synthetic (9.9.x for a member, 8.8.x for a
  # third-party crate), never a live pin.
  diff_text="--- a/Cargo.toml
+++ b/Cargo.toml
@@ -1 +1 @@
-ferrotask-engine = { path = ${q}crates/ferrotask-engine${q}, version = ${q}9.9.8${q} }
+ferrotask-engine = { path = ${q}crates/ferrotask-engine${q}, version = ${q}9.9.9${q} }"
  check "a member's version move in the manifest reaches that member" "Cargo.toml" "+ferrotask-engine"
  diff_text="+serde = { version = ${q}8.8.9${q} }"
  check "a third-party requirement reaches everything" "Cargo.toml" ALL
  diff_text="+opt-level = 0"
  check "a profile line reaches everything" "Cargo.toml" ALL
  diff_text=""
  lock_old="[[package]]
name = ${q}ferrotask-engine${q}
version = ${q}9.9.8${q}
[[package]]
name = ${q}serde${q}
version = ${q}8.8.8${q}
source = ${q}registry+https://github.com/rust-lang/crates.io-index${q}"
  lock_new="${lock_old/9.9.8/9.9.9}"
  check "a member's version move in the lock reaches that member" "Cargo.lock" "+ferrotask-engine"
  lock_new="${lock_old/8.8.8/8.8.9}"
  check "a third-party move in the lock reaches everything" "Cargo.lock" ALL
  check "a long list that opens with a global path reaches everything" \
    "$(printf 'rust-toolchain.toml\n'; seq -f 'crates/ferrotask-engine/src/m%g.rs' 1 20000)" ALL
  check "the design record is inert" "docs/architecture.md" ""
  check "the pin matrix reaches the testkit's pins test and the suites that take the testkit" "docs/VERSIONS.md" \
    "+ferrotask-testkit +ferrotask-engine"
  check "a member's manifest reaches the testkit's boundary test" \
    "crates/ferrotask-engine/Cargo.toml" "+ferrotask-engine +ferrotask-testkit"
  check "the store reaches the server built on it" "crates/ferrotask-store/src/store.rs" \
    "+ferrotask-store +ferrotask-server -ferrotask-engine"
  check "the served OpenAPI document reaches the console held to it" "app/ferrotask-server/openapi.json" \
    "+ferrotask-server +ferrotask-console"
  check "another file of the server does not reach the console" "app/ferrotask-server/src/lib.rs" \
    "+ferrotask-server -ferrotask-console"
  check "the changelog is inert" "CHANGELOG.md" ""
  check "a changelog fragment is inert" "changelog.d/38-rust-tier.added.md" ""
  check "another workflow is inert" ".github/workflows/codeql.yml" ""
  check "a rule is inert" ".claude/rules/testing.md" ""
  check "the brand is inert" "assets/brand/icon.svg" ""
  check "the toolchain reaches everything" "rust-toolchain.toml" ALL
  check "the lint configuration reaches everything" "clippy.toml" ALL
  check "the deny configuration reaches everything" "deny.toml" ALL
  check "a vendored corpus reaches everything" "docs/specs/lang/x.adoc" ALL
  check "a vendor script reaches everything" "scripts/vendor/lang.sh" ALL
  check "an unknown root file reaches everything" "something-new.toml" ALL
  check "an orphan crate directory reaches everything" "crates/not-a-member/src/lib.rs" ALL
  check "ci.yml reaches everything" ".github/workflows/ci.yml" ALL
  check "the setup action reaches everything" ".github/actions/setup-rust/action.yml" ALL
  check "this script reaches everything" "scripts/checks/affected.sh" ALL
  check "the engine reaches itself" "crates/ferrotask-engine/src/lib.rs" "+ferrotask-engine"
  # The e2e lane runs exactly the reached members whose suites start
  # containers.
  local lane
  lane="$(emit false "ferrotask-engine ferrotask-store" | grep '^e2e')"
  if [[ "$lane" != $'e2e=true\ne2e_packages=ferrotask-store' ]]; then
    echo "self-test: the e2e outputs of engine and store read '$lane'" >&2
    failures=$((failures + 1))
  fi
  lane="$(emit false "ferrotask-engine" | grep '^e2e')"
  if [[ "$lane" != $'e2e=false\ne2e_packages=' ]]; then
    echo "self-test: the e2e outputs of the engine alone read '$lane'" >&2
    failures=$((failures + 1))
  fi
  # The rehearsal runs for the shipped binaries and for the lane's own inputs,
  # and for nothing else.
  local release
  release="$(emit false "ferrotask-engine ferrotask-server" | grep '^release=')"
  [[ "$release" = release=true ]] || {
    echo "self-test: a change reaching the server reads '$release'" >&2
    failures=$((failures + 1))
  }
  release="$(emit false "ferrotask-operator-api ferrotask-console" | grep '^release=')"
  [[ "$release" = release=true ]] || {
    echo "self-test: a change reaching the console reads '$release'" >&2
    failures=$((failures + 1))
  }
  release="$(emit false "ferrotask-engine" | grep '^release=')"
  [[ "$release" = release=false ]] || {
    echo "self-test: a change reaching the engine alone reads '$release'" >&2
    failures=$((failures + 1))
  }
  release="$(emit false "" true | grep '^release=')"
  [[ "$release" = release=true ]] || {
    echo "self-test: a release-lane input reads '$release'" >&2
    failures=$((failures + 1))
  }
  local input
  for input in compose.yaml compose.caddy.yaml Caddyfile docker/Dockerfile docker/console/Dockerfile .github/workflows/release-dry-run.yml \
    .github/workflows/scan-and-tag.yml scripts/release/build.sh security/vex/rust-advisories.toml; do
    release_input "$input" || {
      echo "self-test: $input is not a release-lane input" >&2
      failures=$((failures + 1))
    }
  done
  for input in README.md .github/workflows/codeql.yml crates/ferrotask-engine/src/lib.rs; do
    if release_input "$input"; then
      echo "self-test: $input is taken for a release-lane input" >&2
      failures=$((failures + 1))
    fi
  done
  # Every guard under scripts/checks/ has a rule of its own: one whose CI step
  # runs on every change is inert, so no guard falls through to `global`.
  local guard
  while IFS= read -r guard; do
    [[ "$guard" = scripts/checks/affected.sh ]] && continue
    if [[ "$(classify "$guard")" = global ]]; then
      echo "self-test: $guard has no rule, so a change to it alone runs the Rust tier" >&2
      failures=$((failures + 1))
    fi
  done < <(git ls-files scripts/checks)
  if [[ "$failures" -ne 0 ]]; then
    die "self-test: $failures check(s) failed"
  fi
  echo "affected: self-test passed"
}

base=""
head=HEAD
all=false
while [[ $# -gt 0 ]]; do
  case "$1" in
    --base)
      [[ $# -ge 2 ]] || usage
      base="$2"
      shift 2
      ;;
    --head)
      [[ $# -ge 2 ]] || usage
      head="$2"
      shift 2
      ;;
    --all)
      all=true
      shift
      ;;
    --self-test)
      self_test
      exit 0
      ;;
    *) usage ;;
  esac
done

command -v jq >/dev/null 2>&1 || die "jq is not installed"
graph="$(graph)"
if [[ "$all" = true ]]; then
  emit true "$(jq -r "$MEMBER_NAMES" <<<"$graph")"
  exit 0
fi
[[ -n "$base" ]] || usage

changed="$(git diff --name-only "$base" "$head" --)"
packages="$(printf '%s\n' "$changed" | affected_of "$graph")"
lane=false
while IFS= read -r path; do
  if [[ -n "$path" ]] && release_input "$path"; then lane=true; fi
done <<<"$changed"
if [[ "$packages" = ALL ]]; then
  emit true "$(jq -r "$MEMBER_NAMES" <<<"$graph")" "$lane"
else
  emit false "$packages" "$lane"
fi
