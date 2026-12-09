#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# The errata and patch guard (docs/architecture.md sections 14.1 and 16; no
# specification governs this: our own design). It holds
# docs/profile/errata.yaml and the patches under docs/specs/*/patches/:
#
#   schema    every entry has the fields, values and forms of
#             docs/profile/errata.schema.json, with a unique id, and names
#             the pin its corpus row of docs/VERSIONS.md records.
#   tests     every entry names at least one test, and each exists: a
#             rust:<file>::<fn> test function, a check:<file>#<case> guard
#             self-test case, the errata:<id> check of the entry's own patch,
#             or pending:#<n> while issue n is open.
#   issues    every open upstream-report issue with a spec: label has an
#             entry, and every issue an entry names exists.
#   patches   every patch has exactly one entry, every entry that corrects
#             text has its patch, each patch opens with the errata id, the
#             issue and the attribution, and carries zero-context hunks only.
#   apply     each corpus's patches apply in order to a copy of its pinned
#             verbatim tree (scripts/vendor/apply-patches.sh); a patch that is
#             already present or no longer applies fails with "drop or rebase
#             this patch"; and each entry's asserts hold on the patched copy.
#
# The issues come from `gh issue list`, or from a JSON file of the same shape
# with --issues FILE.
#
# Usage:
#   scripts/checks/errata.sh [--root DIR] [--issues FILE]
#   scripts/checks/errata.sh --self-test
#
# Exit 0 when everything holds, 1 naming each finding, 2 on a usage error.
# Requires: yq (mikefarah, v4), jq, git, and gh unless --issues is given.
set -euo pipefail
self="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
# shellcheck source=scripts/lib/guard-args.sh
. "$(dirname "$self")/../lib/guard-args.sh"
apply="$(dirname "$self")/../vendor/apply-patches.sh"
root="$(dirname "$self")/../.."
issues_file=""
readonly GRAMMAR="[--root DIR] [--issues FILE] | --self-test"

# The schema rules of docs/profile/errata.schema.json, as one jq program that
# prints one finding per line.
# shellcheck disable=SC2016 # a jq program, never expanded by the shell
readonly SCHEMA_JQ='
def keys_ok($allowed): (keys - $allowed) as $extra | if ($extra | length) > 0 then "unknown field(s) \($extra | join(", "))" else empty end;
def str($k): if (.[$k] | type) != "string" or (.[$k] | length) == 0 then "\($k) is not a non-empty string" else empty end;
( if type != "object" then "the file is not a mapping" else
  ( keys_ok(["schema", "entries"]),
    (if .schema != 1 then "schema is not 1" else empty end),
    (if (.entries | type) != "array" or (.entries | length) == 0 then "entries is not a non-empty list" else empty end) )
  end ),
( (.entries // []) | to_entries[] | .key as $i | .value as $e |
  ($e.id // "entry \($i + 1)") as $who |
  ( if ($e | type) != "object" then "\($who): not a mapping" else
    ( ($e | keys_ok(["id", "specification", "corpus", "pin", "section", "kind", "corrects_text", "description", "behaviour", "tests", "upstream_report", "implemented_by", "patch", "asserts"])),
      ($e | str("specification"), str("section"), str("description"), str("behaviour")),
      (if ($e.id | type) != "string" or ($e.id | test("^ERR-(TP|TPX|DL|EL|GDL2|ITS|LIC)-[0-9]{3}$") | not) then "\($who): id is not ERR-<SPEC>-<NNN>" else empty end),
      (if ($e.corpus | type) != "string" or ($e.corpus | test("^[a-z0-9][a-z0-9-]*$") | not) then "\($who): corpus is not a corpus name" else empty end),
      (if ($e.pin | type) != "string" or ($e.pin | test("^[0-9a-f]{40}$") | not) then "\($who): pin is not a 40-hex commit" else empty end),
      (if ([$e.kind] | inside(["typo", "missing", "contradiction", "silent", "broken-link"]) | not) or ($e.kind | type) != "string" then "\($who): kind is not typo, missing, contradiction, silent or broken-link" else empty end),
      (if ($e.corrects_text | type) != "boolean" then "\($who): corrects_text is not true or false" else empty end),
      (if ($e.tests | type) != "array" or ($e.tests | length) == 0 then "\($who): tests is not a non-empty list"
       elif ($e.tests | unique | length) != ($e.tests | length) then "\($who): tests repeats an id"
       else ($e.tests[] | select((type != "string") or (test("^(rust:[^:]+\\.rs::[A-Za-z_][A-Za-z0-9_]*|check:[^#]+#.+|errata:ERR-[A-Z0-9]+-[0-9]{3}|pending:#[0-9]+)$") | not)) | "\($who): test \(.) is not rust:, check:, errata: or pending:") end),
      ($e | to_entries[] | select(.key == "upstream_report" or .key == "implemented_by") | select((.value | type) != "number" or .value < 1 or (.value | floor) != .value) | "\($who): \(.key) is not an issue number"),
      (if $e.corrects_text == true then
         ( (if ($e.patch | type) != "string" or ($e.patch | test("^docs/specs/[a-z0-9-]+/patches/[0-9]+-[a-z0-9-]+\\.patch$") | not) then "\($who): an entry that corrects text names no patch docs/specs/<corpus>/patches/NNNN-<slug>.patch or <issue>-<slug>.patch" else empty end),
           (if ($e.asserts | type) != "array" or ($e.asserts | length) == 0 then "\($who): an entry that corrects text has no asserts"
            else ($e.asserts[] | select((type != "object") or ((keys - ["file", "present", "absent"]) | length) > 0 or ([.file, .present, .absent] | map(type == "string" and length > 0) | all | not)) | "\($who): an assert is not file, present and absent") end) )
       elif ($e | has("patch")) or ($e | has("asserts")) then "\($who): only an entry that corrects text names a patch or asserts"
       else empty end) )
    end ) ),
( [(.entries // [])[] | .id? // empty] | group_by(.) | map(select(length > 1) | .[0]) | .[] | "\(.): the id is used twice" )
'

# The commit of the docs/VERSIONS.md row whose last cell names the
# provenance of corpus $1.
corpus_pin() {
  awk -F'|' -v want="\`docs/specs/$1/PROVENANCE.md\`" 'index($0, want) { print $3; exit }' docs/VERSIONS.md |
    grep -oE '[0-9a-f]{40}' | head -n1 || true
}

# Lists every finding over the checkout in the current directory, one per
# line, given the errata as JSON in $1 and the issues as JSON in $2.
scan() {
  local errata="$1" issues="$2" n id corpus pin want test file name kind patch header entries patched
  jq -r "$SCHEMA_JQ" <<< "$errata"
  n="$(jq '(.entries // []) | length' <<< "$errata")"
  [[ "$n" =~ ^[0-9]+$ ]] || n=0

  for ((i = 0; i < n; i++)); do
    id="$(jq -r ".entries[$i].id // \"entry $((i + 1))\"" <<< "$errata")"
    corpus="$(jq -r ".entries[$i].corpus // empty" <<< "$errata")"
    pin="$(jq -r ".entries[$i].pin // empty" <<< "$errata")"
    if [[ -n "$corpus" ]]; then
      if [[ ! -d "docs/specs/$corpus" ]]; then
        echo "$id: corpus $corpus is not a tree under docs/specs/"
      else
        want="$(corpus_pin "$corpus")"
        [[ "$pin" == "$want" ]] || echo "$id: pin $pin is not the commit $want docs/VERSIONS.md records for $corpus"
      fi
    fi
    while IFS= read -r test; do
      [[ -n "$test" ]] || continue
      case "$test" in
        rust:*)
          file="${test#rust:}"
          name="${file##*::}"
          file="${file%::*}"
          if ! git ls-files --error-unmatch -- "$file" > /dev/null 2>&1; then
            echo "$id: test $test names $file, which is not a tracked file"
          elif ! grep -qE "fn[[:space:]]+${name}[[:space:]]*\\(" "$file"; then
            echo "$id: test $test names no function $name in $file"
          fi
          ;;
        check:*)
          file="${test#check:}"
          name="${file#*#}"
          file="${file%%#*}"
          if [[ ! -f "$file" ]]; then
            echo "$id: test $test names $file, which does not exist"
          elif ! grep -qF -- "\"$name\"" "$file"; then
            echo "$id: test $test names no self-test case \"$name\" in $file"
          fi
          ;;
        errata:*)
          [[ "${test#errata:}" == "$id" ]] || echo "$id: test $test names another entry's patch check"
          [[ "$(jq -r ".entries[$i].corrects_text" <<< "$errata")" == true ]] ||
            echo "$id: test $test names a patch check, and the entry corrects no text"
          ;;
        pending:*)
          [[ "$(jq -r --argjson n "${test#pending:#}" 'map(select(.number == $n)) | .[0].state // "MISSING"' <<< "$issues")" == OPEN ]] ||
            echo "$id: test $test waits on an issue that is not open: name the test that landed"
          ;;
        *) ;;
      esac
    done < <(jq -r ".entries[$i].tests // [] | .[] | strings" <<< "$errata")
    for kind in upstream_report implemented_by; do
      name="$(jq -r ".entries[$i].$kind // empty | numbers" <<< "$errata")"
      [[ -n "$name" ]] || continue
      [[ "$(jq -r --argjson n "$name" 'map(select(.number == $n)) | length' <<< "$issues")" -eq 1 ]] ||
        echo "$id: $kind #$name is not an issue of this repository"
      if [[ "$kind" == upstream_report ]] &&
        [[ "$(jq -r --argjson n "$name" 'map(select(.number == $n and any(.labels[]; .name == "upstream-report"))) | length' <<< "$issues")" -ne 1 ]]; then
        echo "$id: upstream_report #$name is not an upstream-report issue"
      fi
    done
  done

  while IFS= read -r name; do
    [[ -n "$name" ]] || continue
    jq -e --argjson n "$name" '(.entries // []) | any(.upstream_report? == $n)' <<< "$errata" > /dev/null ||
      echo "issue #$name: an open upstream-report on a specification has no errata entry"
  done < <(jq -r '.[] | select(.state == "OPEN" and any(.labels[]; .name == "upstream-report") and any(.labels[]; .name | startswith("spec:"))) | .number' <<< "$issues")

  while IFS= read -r patch; do
    [[ -n "$patch" ]] || continue
    case "$patch" in
      docs/specs/*/patches/[0-9]*-*.patch) ;;
      *)
        echo "$patch: a file under patches/ that is not NNNN-<slug>.patch or <issue>-<slug>.patch"
        continue
        ;;
    esac
    entries="$(jq -r --arg p "$patch" '[(.entries // [])[] | select(.patch? == $p) | .id] | join(" ")' <<< "$errata")"
    if [[ -z "$entries" ]]; then
      echo "$patch: no errata entry names this patch"
      continue
    fi
    if [[ "$entries" == *" "* ]]; then
      echo "$patch: more than one entry names this patch ($entries)"
      continue
    fi
    corpus="$(jq -r --arg p "$patch" '(.entries // [])[] | select(.patch? == $p) | .corpus' <<< "$errata")"
    [[ "$patch" == "docs/specs/$corpus/patches/"* ]] || echo "$patch: entry $entries is about corpus $corpus"
    header="$(awk '/^(--- |diff )/ { exit } { print }' "$patch")"
    # NOTE: a patch named by its issue carries that issue in its header and no errata id (owner decision 2026-12-09).
    named="$(basename "$patch")"
    named="${named%%-*}"
    if [[ ${#named} -ne 4 ]]; then
      grep -qE "^Issue: #$named( |\$)" <<< "$header" || echo "$patch: the header does not name its issue #$named"
      ! grep -q '^Errata: ' <<< "$header" || echo "$patch: a patch named by its issue carries no Errata: line"
    else
      grep -qxF "Errata: $entries" <<< "$header" || echo "$patch: the header does not open with Errata: $entries"
    fi
    grep -qE '^Issue: #[0-9]+' <<< "$header" || echo "$patch: the header names no Issue: #<n>"
    grep -q '^Attribution: ' <<< "$header" || echo "$patch: the header carries no Attribution: line"
    tr '\n' ' ' <<< "$header" | grep -qF 'not an openEHR publication' ||
      echo "$patch: the attribution does not say the patch is not an openEHR publication"
    awk -v p="$patch" '
      /^@@ / { hunk = 1; next }
      /^(--- |\+\+\+ |diff )/ { hunk = 0; next }
      hunk && /^ / { print p ": a context line; patches are zero-context (-U0)"; exit }
      hunk && !/^[-+\\]/ { print p ": a hunk line that is not a removal or an addition"; exit }
    ' "$patch"
  done < <(find docs/specs -path '*/patches/*' -type f 2> /dev/null | LC_ALL=C sort)

  while IFS=$'\t' read -r id patch; do
    [[ -f "$patch" ]] || echo "$id: its patch $patch does not exist"
  done < <(jq -r '(.entries // [])[] | select(.corrects_text == true and (.patch? | type) == "string") | [.id, .patch] | @tsv' <<< "$errata")

  patched="$(mktemp -d)"
  local corpora=()
  while IFS= read -r corpus; do
    [[ -n "$corpus" ]] && corpora+=("$corpus")
  done < <(find docs/specs -mindepth 2 -maxdepth 2 -type d -name patches 2> /dev/null | awk -F/ '{ print $3 }' | LC_ALL=C sort -u)
  if [[ "${#corpora[@]}" -gt 0 ]]; then
    SPECS_ROOT="$PWD/docs/specs" bash "$apply" --into "$patched" ${corpora[@]+"${corpora[@]}"} 2>&1 > /dev/null | sed 's/^apply-patches: //' || true
  fi
  while IFS=$'\t' read -r id corpus file present absent; do
    [[ -n "$id" ]] || continue
    if [[ ! -f "$patched/$corpus/$file" ]]; then
      echo "$id: the patched $corpus has no $file to assert on"
      continue
    fi
    grep -qF -- "$present" "$patched/$corpus/$file" || echo "$id: the patched $corpus/$file lacks the corrected text the entry asserts"
    if grep -qF -- "$absent" "$patched/$corpus/$file"; then
      echo "$id: the patched $corpus/$file still holds the text the entry corrects"
    fi
  done < <(jq -r '(.entries // [])[] | select(.corrects_text == true) | . as $e | (.asserts // [])[] | [$e.id, $e.corpus, .file, .present, .absent] | @tsv' <<< "$errata")
  rm -rf "$patched"
}

check() {
  local errata issues found
  cd "$root"
  [[ -f docs/profile/errata.yaml ]] || {
    echo "errata: docs/profile/errata.yaml is missing" >&2
    return 1
  }
  yq --version 2>&1 | grep -q 'mikefarah' || {
    echo "errata: needs yq from https://github.com/mikefarah/yq, version 4" >&2
    return 1
  }
  errata="$(yq -o=json '.' docs/profile/errata.yaml)" || {
    echo "errata: docs/profile/errata.yaml is not YAML" >&2
    return 1
  }
  if [[ -n "$issues_file" ]]; then
    issues="$(cat "$issues_file")"
  else
    issues="$(gh issue list --state all --limit 2000 --json number,state,labels)" || {
      echo "errata: cannot read the issues with gh" >&2
      return 1
    }
  fi
  found="$(scan "$errata" "$issues")"
  if [[ -n "$found" ]]; then
    echo "errata: the errata file and the patches disagree:" >&2
    printf '%s\n' "$found" | sed 's/^/  /' >&2
    return 1
  fi
  echo "errata: OK ($(jq '.entries | length' <<< "$errata") entries, $(find docs/specs -path '*/patches/*.patch' -type f 2> /dev/null | wc -l | tr -d '[:space:]') patches applied and asserted)."
}

self_test() {
  local work d failed=0 n=0
  work="$(mktemp -d)"
  # case_dir: a fresh, passing fixture repository in $d.
  case_dir() {
    n=$((n + 1))
    d="$work/$n"
    mkdir -p "$d/docs/specs/spec/patches" "$d/docs/profile" "$d/scripts/checks" "$d/crates/x/tests"
    git -C "$d" init -q
    # shellcheck disable=SC2016 # the backticks are Markdown in the fixture
    printf '| Item | Pin | Tree sha256 | Provenance |\n|---|---|---|---|\n| spec | `o/spec` at `%s` | `-` | `docs/specs/spec/PROVENANCE.md` |\n' \
      "1111111111111111111111111111111111111111" > "$d/docs/VERSIONS.md"
    printf 'provenance\n' > "$d/docs/specs/spec/PROVENANCE.md"
    printf 'one\nthe attribute test\nthree\n' > "$d/docs/specs/spec/text.adoc"
    printf 'Errata: ERR-TP-001\nIssue: #10\nAttribution: the text is the publisher'"'"'s; this patch is not an openEHR publication.\n\n--- a/text.adoc\n+++ b/text.adoc\n@@ -2 +2 @@\n-the attribute test\n+the attribute value\n' \
      > "$d/docs/specs/spec/patches/0001-value.patch"
    printf 'expect 1 "a refused case"\n' > "$d/scripts/checks/guard.sh"
    printf '#[test]\nfn reads_value() {}\n' > "$d/crates/x/tests/value.rs"
    cat > "$d/docs/profile/errata.yaml" << 'YAML'
schema: 1
entries:
  - id: ERR-TP-001
    specification: spec
    corpus: spec
    pin: "1111111111111111111111111111111111111111"
    section: "§2"
    kind: typo
    corrects_text: true
    description: the attribute is misnamed.
    behaviour: FerroTASK reads value.
    tests: ["errata:ERR-TP-001", "rust:crates/x/tests/value.rs::reads_value"]
    upstream_report: 10
    implemented_by: 11
    patch: docs/specs/spec/patches/0001-value.patch
    asserts:
      - file: text.adoc
        present: "attribute value"
        absent: "attribute test"
  - id: ERR-TP-002
    specification: spec
    corpus: spec
    pin: "1111111111111111111111111111111111111111"
    section: "§3"
    kind: silent
    corrects_text: false
    description: the text says nothing.
    behaviour: FerroTASK decides.
    tests: ["pending:#11", "check:scripts/checks/guard.sh#a refused case"]
YAML
    printf '[{"number":10,"state":"OPEN","labels":[{"name":"upstream-report"},{"name":"spec:PROC"}]},{"number":11,"state":"OPEN","labels":[]},{"number":12,"state":"CLOSED","labels":[]}]\n' > "$d/issues.json"
    git -C "$d" add -A
  }
  # expect WANT NAME [TEXT]: the guard over $d exits WANT, and names TEXT.
  expect() {
    local want="$1" name="$2" text="${3:-}" status=0
    git -C "$d" add -A
    bash "$self" --root "$d" --issues "$d/issues.json" > "$work/out" 2>&1 || status=$?
    if [[ "$status" -ne "$want" ]]; then
      echo "errata: self-test failed: $name exited $status, wanted $want." >&2
      sed 's/^/    /' "$work/out" >&2
      failed=1
    elif [[ -n "$text" ]] && ! grep -qF -- "$text" "$work/out"; then
      echo "errata: self-test failed: $name did not say '$text'." >&2
      failed=1
    fi
  }
  edit() {
    sed -i.bak "$2" "$d/$1" && rm "$d/$1.bak"
  }
  case_dir
  expect 0 "an errata file that agrees with its patches, tests and issues"
  case_dir
  edit docs/profile/errata.yaml 's/kind: silent/kind: vague/'
  expect 1 "an entry with an unknown kind" "kind is not"
  case_dir
  printf '    extra: 1\n' >> "$d/docs/profile/errata.yaml"
  expect 1 "an entry with an unknown field" "unknown field"
  case_dir
  edit docs/profile/errata.yaml 's/pending:#11/pending:#12/'
  expect 1 "a pending test on a closed issue" "not open"
  case_dir
  edit docs/profile/errata.yaml 's/reads_value/reads_nothing/'
  expect 1 "a rust test that does not exist" "no function reads_nothing"
  case_dir
  edit docs/profile/errata.yaml 's/#a refused case/#a missing case/'
  expect 1 "a guard case that does not exist" "no self-test case"
  case_dir
  edit docs/profile/errata.yaml 's/upstream_report: 10/upstream_report: 99/'
  expect 1 "an entry naming an issue that does not exist" "not an issue of this repository"
  case_dir
  printf '[{"number":10,"state":"OPEN","labels":[{"name":"upstream-report"},{"name":"spec:PROC"}]},{"number":11,"state":"OPEN","labels":[]},{"number":13,"state":"OPEN","labels":[{"name":"upstream-report"},{"name":"spec:CDS"}]}]\n' > "$d/issues.json"
  expect 1 "an open upstream report with no entry" "issue #13"
  case_dir
  edit docs/profile/errata.yaml 's/1111111111111111111111111111111111111111/2222222222222222222222222222222222222222/'
  expect 1 "an entry off its corpus pin" "is not the commit"
  case_dir
  cp "$d/docs/specs/spec/patches/0001-value.patch" "$d/docs/specs/spec/patches/0002-other.patch"
  expect 1 "a patch no entry names" "no errata entry names this patch"
  case_dir
  rm "$d/docs/specs/spec/patches/0001-value.patch"
  expect 1 "an entry that corrects text without its patch" "does not exist"
  case_dir
  edit docs/specs/spec/patches/0001-value.patch 's/^Errata: .*$/Errata: ERR-TP-009/'
  expect 1 "a patch whose header names another entry" "Errata: ERR-TP-001"
  case_dir
  edit docs/specs/spec/patches/0001-value.patch '/^Attribution: /d'
  expect 1 "a patch without its attribution" "Attribution"
  case_dir
  printf 'Errata: ERR-TP-001\nIssue: #10\nAttribution: not an openEHR publication.\n\n--- a/text.adoc\n+++ b/text.adoc\n@@ -1,2 +1,2 @@\n one\n-the attribute test\n+the attribute value\n' \
    > "$d/docs/specs/spec/patches/0001-value.patch"
  expect 1 "a patch with a context line" "zero-context"
  case_dir
  edit docs/specs/spec/text.adoc 's/attribute test/attribute value/'
  expect 1 "a patch already present in the text" "drop or rebase this patch"
  case_dir
  edit docs/specs/spec/text.adoc 's/attribute test/attribute other/'
  expect 1 "a patch that no longer applies" "drop or rebase this patch"
  case_dir
  edit docs/profile/errata.yaml 's/present: "attribute value"/present: "attribute novalue"/'
  expect 1 "an assert the patched text does not meet" "lacks the corrected text"
  case_dir
  edit docs/profile/errata.yaml 's/corrects_text: false/corrects_text: true/'
  expect 1 "an entry that corrects text with no patch named" "names no patch"
  case_dir
  mv "$d/docs/specs/spec/patches/0001-value.patch" "$d/docs/specs/spec/patches/10-value.patch"
  edit docs/specs/spec/patches/10-value.patch '/^Errata: /d'
  edit docs/profile/errata.yaml 's#patches/0001-value.patch#patches/10-value.patch#'
  expect 0 "a patch named by its issue, with that issue in its header"
  case_dir
  mv "$d/docs/specs/spec/patches/0001-value.patch" "$d/docs/specs/spec/patches/11-value.patch"
  edit docs/specs/spec/patches/11-value.patch '/^Errata: /d'
  edit docs/profile/errata.yaml 's#patches/0001-value.patch#patches/11-value.patch#'
  expect 1 "a patch named by an issue its header does not name" "does not name its issue #11"
  rm -rf "$work"
  [[ "$failed" -eq 0 ]] || exit 1
  echo "errata: self-test OK ($n fixtures)."
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --self-test)
      self_test
      exit 0
      ;;
    --root)
      [[ $# -ge 2 ]] || guard_usage "$GRAMMAR"
      root="$2"
      shift 2
      ;;
    --issues)
      [[ $# -ge 2 ]] || guard_usage "$GRAMMAR"
      issues_file="$2"
      shift 2
      ;;
    *) guard_usage "$GRAMMAR" ;;
  esac
done
check
