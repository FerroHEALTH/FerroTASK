#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# The badge gate (no specification governs it: our own design, the model of
# FerroPIX's and FerroBRIDGE's gates). It writes one shields.io endpoint badge
# (https://shields.io/badges/endpoint-badge) per measured fact under
# conformance/badges/ and renders the README block between badges:begin and
# badges:end from them, so no README badge shows a number the repository does
# not hold:
#
#   standards   one badge per specification FerroTASK implements, its message
#               the version docs/VERSIONS.md pins, linking to the provenance.
#   errata      the live count of open issues labelled errata, a shields.io
#               GitHub badge read at view time and never a committed number,
#               so a pull request that adds a patch rewrites no badge.
#   corpora     the pass list conformance/<corpus>/pass-list.txt of each
#               measured corpus, once its runner commits one: a passing case
#               is its path, a failing one `fail <path>: <reason>`, a rule
#               whose case waits on an engine part `pending <rule>: <reason>`,
#               and the last line `total <n>`, which counts all three. A
#               corpus with no pass list has no badge.
#   lanes       a workflow status badge for each lane once its workflow
#               exists (the perf gate).
#   benchmarks  the results conformance/bench/<name>.json of each benchmark
#               a scheduled lane runs, once a run is committed: one badge
#               per measure, the append p99 at the longest length, the head
#               checkpoint time, the segment delete time, the change feed's
#               lag p99 and the empty change poll p99 at the largest seeded
#               CDR, the timer burst's lag p99 and claim rate on two
#               replicas, and the bytes per execution and activation p99 at
#               the reference load. A benchmark
#               with no committed results has no badge.
#   post-quantum
#               conformance/post-quantum.tsv, through the shared helper's
#               badge_post_quantum: the safe uses of those a post-quantum
#               standard covers. The gate also rewrites the table of
#               docs/post-quantum.md from it, and fails when a file a row's
#               location names is not in the tree.
#   releases    the release badges once CHANGELOG.md holds a released section
#               (changelog-released.sh holds each to its tag), and the
#               crates.io and docs.rs badges of each publishable crate once
#               its manifest leaves 0.0.0.
#
# The open errata count is shields.io's live count of the issues labelled
# errata, which no committed file can hold.
#
#   scripts/checks/conformance.sh               compare; warn on drift
#   scripts/checks/conformance.sh --update      rewrite the badges and the
#                                               README block
#   scripts/checks/conformance.sh --check       fail on any drift (CI)
#   scripts/checks/conformance.sh --self-test   prove the gate on a fixture
#
# Every badge carries a logo and a label from scripts/checks/badge-logos/, and
# a label never claims a certification. Needs jq. Exit 0 when clean, 1 on
# drift under --check or a malformed input, 2 on a usage error.
set -euo pipefail

self="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
# shellcheck disable=SC1091 # shellcheck is not run with -x; the library is checked on its own
. "$(dirname "$self")/../lib/guard-args.sh"
# shellcheck disable=SC1091 # shellcheck is not run with -x; the library is checked on its own
. "$(dirname "$self")/badge-logos/logo.sh"

readonly GRAMMAR="[--update | --check | --self-test]"
readonly REPO=FerroHEALTH/FerroTASK
readonly BADGES=conformance/badges
readonly PQ_INVENTORY=conformance/post-quantum.tsv
readonly PQ_PAGE=docs/post-quantum.md
readonly ENDPOINT="https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2F"

# One standard per line: badge file, label, docs/VERSIONS.md row, logo, link.
readonly STANDARDS=(
  "spec-el|openEHR EL|openEHR LANG (EL)|award|docs/specs/lang/PROVENANCE.md"
  "spec-its-rest|openEHR ITS-REST|openEHR ITS-REST|exchange|docs/specs/its-rest/PROVENANCE.md"
  "spec-cds-hooks|CDS Hooks|HL7 CDS Hooks|message|docs/specs/cds-hooks/PROVENANCE.md"
  "spec-fhir-terminology|FHIR terminology|HL7 FHIR terminology|exchange|docs/VERSIONS.md#specifications-without-a-vendored-tree"
)

# One measured corpus per line: directory under conformance/, label, logo.
# The TP cases are #66; their runners are ferrotask-tp's `conformance` test
# and, for a store case, ferrotask-store's `tp_cases`.
# The CDS cases are #584; their runner is ferrotask-cds's `conformance` test.
readonly CORPORA=(
  "tp-cases|TP cases|award"
  "cds-cases|CDS cases|shield-check"
)

# One benchmark measure per line: results name under conformance/bench/,
# badge file, label, logo, measure. The history benchmark is #430 and its
# job measures #453; the change benchmark is #431, the core benchmark #429,
# the definition benchmark #428 and the evaluation benchmark #897 and #889.
readonly BENCHES=(
  "history|bench-history|History append p99|database|append"
  "history|bench-checkpoint|Head checkpoint|database|checkpoint"
  "history|bench-segment-delete|Segment delete|database|segment_delete"
  "change|bench-feed-lag|Change feed lag p99|exchange|feed_lag"
  "change|bench-change-poll|Change poll p99|exchange|change_poll"
  "core|bench-timer-lag|Timer burst lag p99|scale|timer_lag"
  "core|bench-timer-claims|Timer claims|scale|timer_claims"
  "definition|bench-execution-bytes|Bytes per execution|database|execution_bytes"
  "definition|bench-activation|Activation p99|scale|activation"
  "evaluation|bench-record-storage|Decision record storage|database|record_storage"
  "evaluation|bench-evaluation-allocations|Allocations per evaluation|scale|evaluation_allocations"
)

# One lane per line: workflow file, label. The perf gate is #97.
readonly LANES=(
  "perf.yml|perf gate"
)

readonly LICENSE_BADGE='[![License: BUSL-1.1](https://img.shields.io/badge/License-BUSL--1.1-blue?logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPHBhdGggZmlsbD0ibm9uZSIgc3Ryb2tlPSIjZmZmIiBzdHJva2Utd2lkdGg9IjIiIHN0cm9rZS1saW5lY2FwPSJyb3VuZCIgc3Ryb2tlLWxpbmVqb2luPSJyb3VuZCIgZD0iTTEyIDN2MThNNyAyMWgxME00IDdoMTZNNCA3TDEgMTRhMyAzIDAgMCAwIDYgMFpNMjAgN2wtMyA3YTMgMyAwIDAgMCA2IDBaIi8%2BPC9zdmc%2B)](LICENSE)'
readonly SCORECARD_BADGE='[![OpenSSF Scorecard](https://img.shields.io/ossf-scorecard/github.com/FerroHEALTH/FerroTASK?label=openssf%20scorecard&logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPHBhdGggZmlsbD0ibm9uZSIgc3Ryb2tlPSIjZmZmIiBzdHJva2Utd2lkdGg9IjIiIHN0cm9rZS1saW5lY2FwPSJyb3VuZCIgc3Ryb2tlLWxpbmVqb2luPSJyb3VuZCIgZD0iTTEyIDJsOCAzdjZjMCA1LTMuNSA5LjUtOCAxMS00LjUtMS41LTgtNi04LTExVjVaTTguNSAxMmwyLjUgMi41IDQuNS01Ii8%2BPC9zdmc%2B)](https://scorecard.dev/viewer/?uri=github.com/FerroHEALTH/FerroTASK)'

# The version of the docs/VERSIONS.md row $1: the release a `Release-x.y.z`
# tag names, else the first backticked version, else `development` for a
# text pinned at a development commit.
version_of() {
  local row="$1" cell version
  cell="$(awk -F'|' -v item="$row" '{ gsub(/^[[:space:]]+|[[:space:]]+$/, "", $2) }
    $2 == item { print $3; exit }' docs/VERSIONS.md)"
  if [[ -z "$cell" ]]; then
    echo "conformance: docs/VERSIONS.md has no row named $row" >&2
    return 1
  fi
  version="$(grep -oE 'Release-[0-9]+(\.[0-9]+)+' <<< "$cell" | head -n1 | sed 's/^Release-//' || true)"
  if [[ -z "$version" ]]; then
    # shellcheck disable=SC2016 # the backticks are Markdown in the pin cell
    version="$(grep -oE '`(R[0-9]+B?|[0-9]+(\.[0-9]+)+)`' <<< "$cell" | head -n1 | tr -d '`' || true)"
  fi
  if [[ -z "$version" ]] && grep -q 'DEVELOPMENT' <<< "$cell"; then
    version=development
  fi
  if [[ -z "$version" ]]; then
    echo "conformance: the docs/VERSIONS.md row $row names no version" >&2
    return 1
  fi
  echo "$version"
}

# Fails when the label $1 claims a certification.
label_claims() {
  if grep -qiE 'certified|compliant|conformant' <<< "$1"; then
    echo "conformance: the badge label '$1' claims a certification; name the version or the count" >&2
    return 1
  fi
}

# The endpoint JSON of label $1, message $2, colour $3 and logo $4.
endpoint() {
  local logo
  label_claims "$1" || return 1
  logo="$(badge_logo_fields "$4")" || return 1
  jq -cn --arg label "$1" --arg message "$2" --arg color "$3" --argjson logo "$logo" \
    '{schemaVersion: 1, label: $label, message: $message, color: $color} + $logo'
}

# Fails, naming the pass list $1, when it holds a merge-conflict marker
# line or more than one total line, either of which would count wrong.
pass_list_check() {
  local totals
  if grep -qE '^(<<<<<<<|\|\|\|\|\|\|\||=======|>>>>>>>)( |$)' "$1"; then
    echo "conformance: $1 holds merge-conflict markers; resolve them, then run $0 --update" >&2
    return 1
  fi
  totals="$(grep -cE '^total ' "$1" || true)"
  if [[ "$totals" -gt 1 ]]; then
    echo "conformance: $1 has $totals total lines, and a pass list has one" >&2
    return 1
  fi
}

# The passing cases of the pass list $1.
passes_of() {
  grep -cvE '^(#|fail |pending |total |$)' "$1" || true
}

# The total the pass list $1 records, or nothing.
total_of() {
  sed -n 's/^total \([0-9][0-9]*\)$/\1/p' "$1"
}

# True when CHANGELOG.md holds a released section.
released() {
  grep -qE '^## \[[0-9]+\.[0-9]+\.[0-9]+[^]]*\] - ' CHANGELOG.md
}

# The publishable crates under crates/ that have left 0.0.0, one per line.
published_crates() {
  local manifest name version
  for manifest in crates/*/Cargo.toml; do
    [[ -f "$manifest" ]] || continue
    grep -qE '^publish[[:space:]]*=[[:space:]]*false' "$manifest" && continue
    name="$(sed -nE 's/^name[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' "$manifest" | head -n1)"
    version="$(sed -nE 's/^version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' "$manifest" | head -n1)"
    [[ -n "$version" && "$version" != 0.0.0 ]] && echo "$name"
  done
  return 0
}

# The markdown table of the post-quantum inventory.
pq_table() {
  printf '| Use | Algorithm | Safe | Post-quantum standard | Location |\n|---|---|---|---|---|\n'
  awk -F'\t' '/^(#|$)/ { next } seen++ { printf "| %s | %s | %s | %s | `%s` |\n", $1, $2, $3, $4, $5 }' "$PQ_INVENTORY"
}

# The post-quantum page with its table, between its two markers, rewritten.
pq_page() {
  local table
  if ! grep -qx '<!-- post-quantum table -->' "$PQ_PAGE" || ! grep -qx '<!-- end of the post-quantum table -->' "$PQ_PAGE"; then
    echo "conformance: $PQ_PAGE has no post-quantum table markers" >&2
    return 1
  fi
  table="$(pq_table)"
  PQ_TABLE="$table" awk '
    /^<!-- post-quantum table -->$/ { print; print ENVIRON["PQ_TABLE"]; skip = 1; next }
    /^<!-- end of the post-quantum table -->$/ { skip = 0 }
    !skip { print }
  ' "$PQ_PAGE"
}

# Fails for each path a row of the post-quantum inventory names that the
# tree does not hold; a location without a slash names a family crate.
pq_locations() {
  local failed=0 location rest item path
  while IFS=$'\t' read -r _ _ _ _ location; do
    rest="$location"
    while [[ -n "$rest" ]]; do
      item="${rest%%, *}"
      if [[ "$rest" == *", "* ]]; then rest="${rest#*, }"; else rest=""; fi
      path="${item%% (*}"
      if [[ "$path" == */* && ! -e "$path" ]]; then
        echo "conformance: $PQ_INVENTORY names $path, which the tree does not hold" >&2
        failed=1
      fi
    done
  done < <(awk '/^(#|$)/ { next } seen++' "$PQ_INVENTORY")
  return "$failed"
}

# The message of the measure $2 of the benchmark results $1: the append
# p99 at the longest length (`1.24 ms at 100k`), the head checkpoint time
# over its chains (`812 ms at 50k`), the segment delete time
# for its records (`2.31 s at 100k`), the change feed's lag p99 or the
# empty change poll p99 at the largest seeded CDR (`41 ms at 50k`), or the
# timer burst's lag p99 or claim rate among the armed timers (`1.42 s at
# 500k`, `3518/s at 500k`), or the bytes per execution or activation p99 of
# the reference executions (`4.2 kB at 50k`, `12.3 ms at 50k`), or the share
# of decision record bytes the keep rule saves over keeping every result
# (`67% saved at 3k`), or the most allocations one evaluation of an example
# module makes (`1438 at most`).
bench_message() {
  case "$2" in
    append)
      jq -er '.append | max_by(.length) |
        "\((.p99_micros / 10 | round) / 100) ms at \(if .length >= 1000 and .length % 1000 == 0 then "\(.length / 1000)k" else .length end)"' "$1" ;;
    checkpoint)
      jq -er '.checkpoint | select(. != null) | "\(.millis) ms at \(if .chains >= 1000 then "\(.chains / 1000 | floor)k" else .chains end)"' "$1" ;;
    segment_delete)
      jq -er '.segment_delete | select(. != null) | "\(if .millis >= 1000 then "\((.millis / 10 | round) / 100) s" else "\(.millis) ms" end) at \(if .records >= 1000 then "\(.records / 1000 | floor)k" else .records end)"' "$1" ;;
    feed_lag)
      jq -er '.steps | select(length > 0) | max_by(.compositions) | "\(.feed.lag_p99_millis) ms at \(if .compositions >= 1000 then "\(.compositions / 1000 | floor)k" else .compositions end)"' "$1" ;;
    change_poll)
      jq -er '.steps | select(length > 0) | max_by(.compositions) | "\(.poll.empty_p99_millis) ms at \(if .compositions >= 1000 then "\(.compositions / 1000 | floor)k" else .compositions end)"' "$1" ;;
    timer_lag)
      jq -er 'select(.burst != null) | .burst.lag_p99_millis as $m | "\(if $m >= 1000 then "\(($m / 10 | round) / 100) s" else "\($m) ms" end) at \(if .armed_timers >= 1000 then "\(.armed_timers / 1000 | floor)k" else .armed_timers end)"' "$1" ;;
    execution_bytes)
      jq -er '.reference.executions | select(. != null) | "\((.bytes_per_execution / 100 | round) / 10) kB at \(if .count >= 1000 then "\(.count / 1000 | floor)k" else .count end)"' "$1" ;;
    activation)
      jq -er '.reference.executions | select(. != null) | "\(.activate_p99_millis) ms at \(if .count >= 1000 then "\(.count / 1000 | floor)k" else .count end)"' "$1" ;;
    timer_claims)
      jq -er 'select(.burst != null) | "\(.burst.claims_per_second)/s at \(if .armed_timers >= 1000 then "\(.armed_timers / 1000 | floor)k" else .armed_timers end)"' "$1" ;;
    evaluation_allocations)
      jq -er '.costs | select(. != null and length > 0) | map(.allocations_per_evaluation) | max | "\(.) at most"' "$1" ;;
    record_storage)
      jq -er 'select(.every_result_kept.body_bytes > 0) | "\(100 - (.kept_by_the_rule.body_bytes * 100 / .every_result_kept.body_bytes | round))% saved at \(if .evaluations >= 1000 then "\(.evaluations / 1000 | floor)k" else .evaluations end)"' "$1" ;;
    *) return 1 ;;
  esac
}

# Writes every endpoint badge into the directory $1.
write_badges() {
  local out="$1" entry file label row logo link corpus list passed total version
  mkdir -p "$out"
  for entry in "${STANDARDS[@]}"; do
    IFS='|' read -r file label row logo link <<< "$entry"
    version="$(version_of "$row")" || return 1
    endpoint "$label" "$version" blue "$logo" > "$out/$file.json" || return 1
  done
  for entry in "${CORPORA[@]}"; do
    IFS='|' read -r corpus label logo <<< "$entry"
    list="conformance/$corpus/pass-list.txt"
    [[ -f "$list" ]] || continue
    pass_list_check "$list" || return 1
    passed="$(passes_of "$list")"
    total="$(total_of "$list")"
    if [[ -z "$total" ]]; then
      echo "conformance: $list has no total line" >&2
      return 1
    fi
    endpoint "$label" "$passed / $total" "$(badge_count_color "$passed" "$total")" "$logo" > "$out/$corpus.json" || return 1
  done
  for entry in "${BENCHES[@]}"; do
    IFS='|' read -r corpus file label logo measure <<< "$entry"
    list="conformance/bench/$corpus.json"
    [[ -f "$list" ]] || continue
    passed="$(bench_message "$list" "$measure")" || {
      echo "conformance: $list holds no $measure measure" >&2
      return 1
    }
    endpoint "$label" "$passed" blue "$logo" > "$out/$file.json" || return 1
  done
  if [[ -f "$PQ_INVENTORY" ]]; then
    badge_post_quantum "$PQ_INVENTORY" > "$out/post-quantum.json" || return 1
  fi
}

# The README block with its markers, from the badges in $1.
render_block() {
  local out="$1" entry file label row logo link corpus crate measured=0
  echo '<!-- badges:begin -->'
  echo '**Project**<br>'
  if released; then
    echo "[![Release](https://img.shields.io/github/v/release/$REPO?sort=semver&logo=github&label=release)](https://github.com/$REPO/releases/latest)"
  fi
  echo "[![CI](https://img.shields.io/github/actions/workflow/status/$REPO/ci.yml?branch=main&logo=githubactions&logoColor=white&label=CI)](https://github.com/$REPO/actions/workflows/ci.yml)"
  echo "$LICENSE_BADGE"
  if released; then
    echo "[![GHCR](https://img.shields.io/badge/ghcr.io-ferrotask-2496ED?logo=docker&logoColor=white)](https://github.com/$REPO/pkgs/container/ferrotask)"
  fi
  while IFS= read -r crate; do
    [[ -n "$crate" ]] || continue
    echo "[![crates.io $crate](https://img.shields.io/crates/v/$crate?logo=rust&label=crates.io)](https://crates.io/crates/$crate)"
    echo "[![docs.rs $crate](https://img.shields.io/docsrs/$crate?logo=docsdotrs&label=docs.rs)](https://docs.rs/$crate)"
  done < <(published_crates)
  echo
  echo '**Quality and security**<br>'
  echo "$SCORECARD_BADGE"
  echo "[![Quality gate](https://img.shields.io/sonar/quality_gate/FerroHEALTH_FerroTASK?server=https%3A%2F%2Fsonarcloud.io&logo=sonarqubecloud&label=quality%20gate)](https://sonarcloud.io/summary/overall?id=FerroHEALTH_FerroTASK)"
  echo "[![Coverage](https://img.shields.io/sonar/coverage/FerroHEALTH_FerroTASK?server=https%3A%2F%2Fsonarcloud.io&logo=sonarqubecloud&label=coverage)](https://sonarcloud.io/component_measures?id=FerroHEALTH_FerroTASK&metric=coverage)"
  echo "[![CodeQL](https://img.shields.io/github/actions/workflow/status/$REPO/codeql.yml?branch=main&logo=github&label=CodeQL)](https://github.com/$REPO/actions/workflows/codeql.yml)"
  if released; then
    echo '[![Signed releases](https://img.shields.io/badge/releases-signed-brightgreen?logo=github)](docs/release.md#the-legs)'
    echo '[![SLSA Build L3](https://slsa.dev/images/gh-badge-level3.svg)](docs/release.md#the-legs)'
  fi
  for entry in "${LANES[@]}"; do
    IFS='|' read -r file label <<< "$entry"
    [[ -f ".github/workflows/$file" ]] || continue
    echo "[![$label](https://img.shields.io/github/actions/workflow/status/$REPO/$file?branch=main&logo=githubactions&logoColor=white&label=${label// /%20})](https://github.com/$REPO/actions/workflows/$file)"
  done
  echo
  echo '**Standards**<br>'
  for entry in "${STANDARDS[@]}"; do
    IFS='|' read -r file label row logo link <<< "$entry"
    echo "[![$label]($ENDPOINT$file.json)]($link)"
  done
  echo
  echo '**Specification errata**<br>'
  echo "[![Open errata](https://img.shields.io/github/issues/$REPO/errata?logo=github&label=errata)](https://github.com/$REPO/issues?q=is%3Aissue%20is%3Aopen%20label%3Aerrata)"
  for entry in "${CORPORA[@]}"; do
    IFS='|' read -r corpus label logo <<< "$entry"
    [[ -f "$out/$corpus.json" ]] || continue
    if [[ "$measured" -eq 0 ]]; then
      echo
      # shellcheck disable=SC2154 # badge-logos/logo.sh sets it
      echo "$badge_caption<br>"
      echo '**Conformance**<br>'
      measured=1
    fi
    echo "[![$label]($ENDPOINT$corpus.json)](conformance/$corpus/pass-list.txt)"
  done
  measured=0
  for entry in "${BENCHES[@]}"; do
    IFS='|' read -r corpus file label _ _ <<< "$entry"
    [[ -f "$out/$file.json" ]] || continue
    if [[ "$measured" -eq 0 ]]; then
      echo
      echo '**Performance**<br>'
      measured=1
    fi
    echo "[![$label]($ENDPOINT$file.json)](conformance/bench/$corpus.json)"
  done
  echo
  echo '**Security and compliance**<br>'
  echo '[![EHDS](https://img.shields.io/badge/EHDS-design%20record-blue?logo=europeanunion&labelColor=003399&logoColor=FFCC00)](docs/architecture.md#133-ehds)'
  echo '[![CRA](https://img.shields.io/badge/CRA-design%20record-blue?logo=europeanunion&labelColor=003399&logoColor=FFCC00)](docs/architecture.md#136-cra-and-the-dutch-standards)'
  if [[ -f "$out/post-quantum.json" ]]; then
    echo "[![Post-quantum safe uses](${ENDPOINT}post-quantum.json)]($PQ_PAGE)"
  fi
  echo '<!-- badges:end -->'
}

# README.md with its block replaced by the file $1.
readme_with() {
  awk -v block="$1" '
    /^<!-- badges:begin -->$/ { while ((getline line < block) > 0) print line; skip = 1; next }
    /^<!-- badges:end -->$/ { skip = 0; next }
    !skip { print }
  ' README.md
}

# Runs the gate in the current directory under mode $1.
run() {
  local mode="$1" work status=0 file
  if ! grep -qx '<!-- badges:begin -->' README.md || ! grep -qx '<!-- badges:end -->' README.md; then
    echo "conformance: README.md has no badges:begin and badges:end markers" >&2
    return 1
  fi
  work="$(mktemp -d)"
  write_badges "$work/badges" || { rm -rf "$work"; return 1; }
  render_block "$work/badges" > "$work/block.md"
  readme_with "$work/block.md" > "$work/README.md"
  if [[ -f "$PQ_INVENTORY" ]]; then
    pq_page > "$work/post-quantum.md" || { rm -rf "$work"; return 1; }
    pq_locations || status=1
  fi
  if [[ "$mode" == update ]]; then
    rm -rf "$BADGES"
    mkdir -p "$BADGES"
    cp "$work/badges/"*.json "$BADGES/"
    cp "$work/README.md" README.md
    if [[ -f "$work/post-quantum.md" ]]; then
      cp "$work/post-quantum.md" "$PQ_PAGE"
    fi
    echo "conformance: wrote $BADGES and the README block"
  else
    if [[ -f "$work/post-quantum.md" ]] && ! cmp -s "$work/post-quantum.md" "$PQ_PAGE"; then
      echo "conformance: the table of $PQ_PAGE differs from $PQ_INVENTORY; run $0 --update" >&2
      status=1
    fi
    for file in "$work/badges/"*.json; do
      cmp -s "$file" "$BADGES/$(basename "$file")" || {
        echo "conformance: $BADGES/$(basename "$file") differs from what its source implies; run $0 --update" >&2
        status=1
      }
    done
    for file in "$BADGES"/*.json; do
      [[ -f "$file" ]] || continue
      [[ -f "$work/badges/$(basename "$file")" ]] || {
        echo "conformance: $file has no source; run $0 --update" >&2
        status=1
      }
    done
    cmp -s "$work/README.md" README.md || {
      echo "conformance: the README badge block differs from the badges; run $0 --update" >&2
      status=1
    }
  fi
  badge_logo_check "$work/badges/"*.json || status=1
  badge_length_check "$work/badges/"*.json || status=1
  badge_color_check "$work/badges/"*.json || status=1
  if [[ -f "$work/badges/tp-cases.json" ]]; then
    badge_caption_check "$work/README.md" || status=1
  fi
  rm -rf "$work"
  if [[ "$status" -ne 0 && "$mode" == warn ]]; then
    echo "conformance: drift found; --check fails on it" >&2
    return 0
  fi
  [[ "$status" -eq 0 ]] && [[ "$mode" != update ]] && echo "conformance: OK"
  return "$status"
}

# Expects the gate under mode $3 in the fixture $2 to exit $1, else names
# the case $4.
expect() {
  local want="$1" dir="$2" mode="$3" name="$4" got=0
  (cd "$dir" && run "$mode") > "$dir/.out" 2>&1 || got=$?
  if [[ "$got" -ne "$want" ]]; then
    echo "conformance: self-test FAILED: $name exited $got, wanted $want" >&2
    cat "$dir/.out" >&2
    return 1
  fi
}

self_test() {
  local work d failed=0
  work="$(mktemp -d)"
  d="$work/repo"
  mkdir -p "$d/docs/specs/lang/patches" "$d/crates/a" "$d/.github/workflows"
  # shellcheck disable=SC2016 # the backticks are Markdown in the fixture
  printf '%s\n' '| Item | Pin |' '|---|---|' \
    '| openEHR LANG (EL) | `openEHR/specifications-LANG` at `4640`; EL DEVELOPMENT |' \
    '| openEHR ITS-REST | `openEHR/specifications-ITS-REST` tag `Release-1.1.0` at `2405` |' \
    '| HL7 CDS Hooks | `2.0.1` (STU 2 Release 2) |' \
    '| HL7 FHIR terminology | `R4`, through `ferrobridge-term` |' > "$d/docs/VERSIONS.md"
  printf '# Changelog\n\n## [Unreleased]\n' > "$d/CHANGELOG.md"
  printf '[package]\nname = "a"\nversion = "0.0.0"\n' > "$d/crates/a/Cargo.toml"
  : > "$d/docs/specs/lang/patches/1-a.patch"
  printf '# R\n\n<!-- badges:begin -->\n<!-- badges:end -->\n\n## Next\n' > "$d/README.md"
  expect 1 "$d" check "a README whose block was never rendered" || failed=1
  expect 0 "$d" update "the update" || failed=1
  expect 0 "$d" check "the rendered README" || failed=1
  grep -q '"message":"1.1.0"' "$d/conformance/badges/spec-its-rest.json" || {
    echo "conformance: self-test FAILED: the ITS-REST badge does not read 1.1.0" >&2
    failed=1
  }
  grep -q '"message":"development"' "$d/conformance/badges/spec-el.json" || {
    echo "conformance: self-test FAILED: the EL badge does not read development" >&2
    failed=1
  }
  grep -q '"message":"R4"' "$d/conformance/badges/spec-fhir-terminology.json" || {
    echo "conformance: self-test FAILED: the FHIR badge does not read R4" >&2
    failed=1
  }
  if grep -qE 'releases/latest|crates\.io|perf%20gate|tp-cases' "$d/README.md"; then
    echo "conformance: self-test FAILED: a badge without its source is rendered" >&2
    failed=1
  fi
  sed -i.bak 's/Release-1.1.0/Release-1.2.0/' "$d/docs/VERSIONS.md"
  expect 1 "$d" check "a moved pin" || failed=1
  expect 0 "$d" update "the update after the pin" || failed=1
  : > "$d/docs/specs/lang/patches/2-b.patch"
  expect 0 "$d" check "a new patch, which no committed badge counts" || failed=1
  if [[ -e "$d/conformance/badges/spec-patches.json" ]] || grep -q 'spec-patches' "$d/README.md"; then
    echo "conformance: self-test FAILED: a committed patch-count badge is written" >&2
    failed=1
  fi
  grep -qF 'img.shields.io/github/issues/' "$d/README.md" || {
    echo "conformance: self-test FAILED: the live errata count badge is missing" >&2
    failed=1
  }
  mkdir -p "$d/conformance/tp-cases"
  printf 'a.yml\nfail b.yml: reason\ntotal 2\n' > "$d/conformance/tp-cases/pass-list.txt"
  expect 1 "$d" check "a new pass list" || failed=1
  expect 0 "$d" update "the update after the pass list" || failed=1
  grep -q '"message":"1 / 2","color":"yellow"' "$d/conformance/badges/tp-cases.json" || {
    echo "conformance: self-test FAILED: the TP cases badge does not read 1 / 2 in yellow" >&2
    failed=1
  }
  grep -qxF "$badge_caption<br>" "$d/README.md" || {
    echo "conformance: self-test FAILED: the caption is missing beside the conformance badges" >&2
    failed=1
  }
  printf 'a.yml\npending E1: reason\ntotal 2\n' > "$d/conformance/tp-cases/pass-list.txt"
  expect 0 "$d" update "a pass list with a pending rule" || failed=1
  grep -q '"message":"1 / 2","color":"yellow"' "$d/conformance/badges/tp-cases.json" || {
    echo "conformance: self-test FAILED: a pending rule counts as a pass" >&2
    failed=1
  }
  printf 'total 2\n' > "$d/conformance/tp-cases/pass-list.txt"
  expect 1 "$d" check "a pass list that lost a pass" || failed=1
  printf 'a.yml\n' > "$d/conformance/tp-cases/pass-list.txt"
  expect 1 "$d" update "a pass list with no total" || failed=1
  printf 'a.yml\n<<<<<<< HEAD\ntotal 2\n=======\ntotal 3\n>>>>>>> other\n' > "$d/conformance/tp-cases/pass-list.txt"
  expect 1 "$d" update "a pass list with conflict markers" || failed=1
  grep -qF "tp-cases/pass-list.txt holds merge-conflict markers" "$d/.out" || {
    echo "conformance: self-test FAILED: a pass list with conflict markers is not named" >&2
    failed=1
  }
  printf 'a.yml\ntotal 2\ntotal 3\n' > "$d/conformance/tp-cases/pass-list.txt"
  expect 1 "$d" update "a pass list with two total lines" || failed=1
  grep -qF "tp-cases/pass-list.txt has 2 total lines" "$d/.out" || {
    echo "conformance: self-test FAILED: a pass list with two total lines is not named" >&2
    failed=1
  }
  rm -r "$d/conformance/tp-cases"
  expect 1 "$d" check "a badge whose pass list is gone" || failed=1
  expect 0 "$d" update "the update after the pass list is gone" || failed=1
  printf '# Changelog\n\n## [Unreleased]\n\n## [0.0.1] - 2026-12-09\n' > "$d/CHANGELOG.md"
  printf '[package]\nname = "a"\nversion = "0.0.1"\n' > "$d/crates/a/Cargo.toml"
  : > "$d/.github/workflows/perf.yml"
  expect 1 "$d" check "a first release" || failed=1
  expect 0 "$d" update "the update after the release" || failed=1
  for want in 'releases/latest' 'gh-badge-level3' 'crates.io/crates/a' 'docs.rs/a' 'perf%20gate' 'ghcr.io-ferrotask'; do
    grep -qF "$want" "$d/README.md" || {
      echo "conformance: self-test FAILED: the release README lacks $want" >&2
      failed=1
    }
  done
  mkdir -p "$d/conformance/bench"
  printf '%s\n' '{"append":[{"length":1,"p50_micros":800,"p99_micros":1180},{"length":100000,"p50_micros":820,"p99_micros":1238}],"checkpoint":{"chains":50001,"millis":812},"segment_delete":{"records":100000,"millis":2314}}' > "$d/conformance/bench/history.json"
  expect 1 "$d" check "new benchmark results" || failed=1
  expect 0 "$d" update "the update after the benchmark results" || failed=1
  grep -q '"label":"History append p99","message":"1.24 ms at 100k","color":"blue"' "$d/conformance/badges/bench-history.json" || {
    echo "conformance: self-test FAILED: the history benchmark badge does not read 1.24 ms at 100k" >&2
    failed=1
  }
  grep -qF 'bench-history.json)](conformance/bench/history.json)' "$d/README.md" || {
    echo "conformance: self-test FAILED: the README carries no history benchmark badge" >&2
    failed=1
  }
  grep -q '"label":"Head checkpoint","message":"812 ms at 50k","color":"blue"' "$d/conformance/badges/bench-checkpoint.json" || {
    echo "conformance: self-test FAILED: the checkpoint badge does not read 812 ms at 50k" >&2
    failed=1
  }
  grep -q '"label":"Segment delete","message":"2.31 s at 100k","color":"blue"' "$d/conformance/badges/bench-segment-delete.json" || {
    echo "conformance: self-test FAILED: the segment delete badge does not read 2.31 s at 100k" >&2
    failed=1
  }
  printf '%s\n' '{"steps":[{"compositions":1000,"feed":{"lag_p99_millis":30},"poll":{"empty_p99_millis":4}},{"compositions":50000,"feed":{"lag_p99_millis":41},"poll":{"empty_p99_millis":12}}]}' > "$d/conformance/bench/change.json"
  expect 1 "$d" check "new change benchmark results" || failed=1
  expect 0 "$d" update "the update after the change benchmark results" || failed=1
  grep -q '"label":"Change feed lag p99","message":"41 ms at 50k","color":"blue"' "$d/conformance/badges/bench-feed-lag.json" || {
    echo "conformance: self-test FAILED: the feed lag badge does not read 41 ms at 50k" >&2
    failed=1
  }
  grep -q '"label":"Change poll p99","message":"12 ms at 50k","color":"blue"' "$d/conformance/badges/bench-change-poll.json" || {
    echo "conformance: self-test FAILED: the change poll badge does not read 12 ms at 50k" >&2
    failed=1
  }
  printf '%s\n' '{"steps":[]}' > "$d/conformance/bench/change.json"
  expect 1 "$d" update "change benchmark results with no step" || failed=1
  rm "$d/conformance/bench/change.json"
  expect 1 "$d" check "a badge whose change benchmark results are gone" || failed=1
  expect 0 "$d" update "the update after the change benchmark results are gone" || failed=1
  printf '%s\n' '{"reference":{"executions":{"count":50000,"bytes_per_execution":4210,"activate_p99_millis":12.3}}}' > "$d/conformance/bench/definition.json"
  expect 1 "$d" check "new definition benchmark results" || failed=1
  expect 0 "$d" update "the update after the definition benchmark results" || failed=1
  grep -q '"label":"Bytes per execution","message":"4.2 kB at 50k","color":"blue"' "$d/conformance/badges/bench-execution-bytes.json" || {
    echo "conformance: self-test FAILED: the execution bytes badge does not read 4.2 kB at 50k" >&2
    failed=1
  }
  grep -q '"label":"Activation p99","message":"12.3 ms at 50k","color":"blue"' "$d/conformance/badges/bench-activation.json" || {
    echo "conformance: self-test FAILED: the activation badge does not read 12.3 ms at 50k" >&2
    failed=1
  }
  printf '%s\n' '{"reference":{"refused":"too deep"}}' > "$d/conformance/bench/definition.json"
  expect 1 "$d" update "definition benchmark results with no executions" || failed=1
  rm "$d/conformance/bench/definition.json"
  expect 1 "$d" check "a badge whose definition benchmark results are gone" || failed=1
  expect 0 "$d" update "the update after the definition benchmark results are gone" || failed=1
  printf '%s\n' '{"armed_timers":500000,"burst":{"claims_per_second":3518,"lag_p99_millis":1421}}' > "$d/conformance/bench/core.json"
  expect 1 "$d" check "new core benchmark results" || failed=1
  expect 0 "$d" update "the update after the core benchmark results" || failed=1
  grep -q '"label":"Timer burst lag p99","message":"1.42 s at 500k","color":"blue"' "$d/conformance/badges/bench-timer-lag.json" || {
    echo "conformance: self-test FAILED: the timer lag badge does not read 1.42 s at 500k" >&2
    failed=1
  }
  grep -q '"label":"Timer claims","message":"3518/s at 500k","color":"blue"' "$d/conformance/badges/bench-timer-claims.json" || {
    echo "conformance: self-test FAILED: the timer claims badge does not read 3518/s at 500k" >&2
    failed=1
  }
  printf '%s\n' '{"armed_timers":500000}' > "$d/conformance/bench/core.json"
  expect 1 "$d" update "core benchmark results with no burst" || failed=1
  rm "$d/conformance/bench/core.json"
  expect 1 "$d" check "a badge whose core benchmark results are gone" || failed=1
  expect 0 "$d" update "the update after the core benchmark results are gone" || failed=1
  printf '%s\n' '{"append":[{"length":1,"p50_micros":800,"p99_micros":1180},{"length":100000,"p50_micros":820,"p99_micros":1300}],"checkpoint":{"chains":50001,"millis":812},"segment_delete":{"records":100000,"millis":2314}}' > "$d/conformance/bench/history.json"
  expect 1 "$d" check "benchmark results the badge no longer shows" || failed=1
  printf '%s\n' '{"append":[{"length":1,"p50_micros":800,"p99_micros":1180}],"segment_delete":{"records":100000,"millis":2314}}' > "$d/conformance/bench/history.json"
  expect 1 "$d" update "benchmark results with no checkpoint measure" || failed=1
  printf '{}\n' > "$d/conformance/bench/history.json"
  expect 1 "$d" update "benchmark results with no append measure" || failed=1
  rm -r "$d/conformance/bench"
  expect 1 "$d" check "a badge whose benchmark results are gone" || failed=1
  expect 0 "$d" update "the update after the benchmark results are gone" || failed=1
  mkdir -p "$d/app"
  : > "$d/app/listener.rs"
  # shellcheck disable=SC2154 # badge-logos/logo.sh sets it
  printf '%s\n' "$badge_post_quantum_header" \
    $'listener\tX25519MLKEM768\tyes\tRFC 10024\tapp/listener.rs, ferrohealth-server tls' \
    $'database\tX25519\tno\tRFC 10024\tapp/listener.rs (store)' > "$d/conformance/post-quantum.tsv"
  printf '# PQ\n\n<!-- post-quantum table -->\n<!-- end of the post-quantum table -->\n\nAfter.\n' > "$d/docs/post-quantum.md"
  expect 1 "$d" check "a new post-quantum inventory" || failed=1
  expect 0 "$d" update "the update after the inventory" || failed=1
  expect 0 "$d" check "the rendered inventory" || failed=1
  grep -q '"message":"1/2"' "$d/conformance/badges/post-quantum.json" || {
    echo "conformance: self-test FAILED: the post-quantum badge does not read 1/2" >&2
    failed=1
  }
  grep -q '^| listener | X25519MLKEM768 | yes |' "$d/docs/post-quantum.md" || {
    echo "conformance: self-test FAILED: the inventory table is not written" >&2
    failed=1
  }
  grep -qF 'post-quantum.json)](docs/post-quantum.md)' "$d/README.md" || {
    echo "conformance: self-test FAILED: the README carries no post-quantum badge" >&2
    failed=1
  }
  sed -i.bak 's/^| database | X25519 | no |/| database | X25519 | yes |/' "$d/docs/post-quantum.md"
  expect 1 "$d" check "a table edited by hand" || failed=1
  expect 0 "$d" update "the update after the hand edit" || failed=1
  printf '%s\n' $'export\tX25519\tno\tRFC 10024\tapp/gone.rs' >> "$d/conformance/post-quantum.tsv"
  expect 1 "$d" update "a location the tree does not hold" || failed=1
  sed -i.bak '$d' "$d/conformance/post-quantum.tsv"
  printf '%s\n' $'export\tX25519\tmaybe\tRFC 10024\tapp/listener.rs' >> "$d/conformance/post-quantum.tsv"
  expect 1 "$d" update "a safe column that is neither yes nor no" || failed=1
  sed -i.bak '$d' "$d/conformance/post-quantum.tsv"
  expect 0 "$d" update "the update after the inventory is whole" || failed=1
  badge_post_quantum_self_test || failed=1
  badge_logo_readme "$d/README.md" || failed=1
  badge_render_check "$d/README.md" || failed=1
  rm -rf "$work"
  [[ "$failed" -eq 0 ]] || return 1
  echo "conformance: self-test OK"
}

mode=warn
case "${1:-}" in
  "") ;;
  --update) mode=update ;;
  --check) mode=check ;;
  --self-test)
    [[ "$#" -eq 1 ]] || guard_usage "$GRAMMAR"
    self_test
    exit
    ;;
  *) guard_usage "$GRAMMAR" ;;
esac
[[ "$#" -le 1 ]] || guard_usage "$GRAMMAR"
cd "$(dirname "$self")/../.."
run "$mode"
