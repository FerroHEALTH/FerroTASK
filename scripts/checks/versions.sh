#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# The pin and licence guard (no specification governs this: our own design).
#
#   1. Toolchain: the toolchain, MSRV and edition rows of docs/VERSIONS.md
#      agree with rust-toolchain.toml, the root Cargo.toml and rustfmt.toml,
#      each checked once the file exists.
#   2. Corpora: every tree under docs/specs/ carries a PROVENANCE.md, is
#      named in a row of the corpus table of docs/VERSIONS.md, and has the
#      tree digest (scripts/lib/tree-digest.sh) that row records, so an
#      edited vendored file fails. The PROVENANCE.md of an openEHR
#      specification corpus carries the repository LICENSE, document,
#      governance page and governing statements (docs/architecture.md
#      section 2.2). No `*.g4` grammar is tracked: the EL grammar lives in
#      openehr-lang and FerroTASK keeps no second copy.
#   3. Repeated pins: every backticked value of the Pin cell of each row
#      REPEATED_ROWS names is carried word for word by every file its
#      "Repeated in" cell names.
#   4. Family crates: a dependency line of the root Cargo.toml, or of the
#      fuzz crate's fuzz/Cargo.toml, that names a crate of the Family crates
#      table carries its pin.
#   5. Licence: every tracked first-party file names Cadasto B.V. in an
#      `SPDX-FileCopyrightText` line within its first 25 lines, and no
#      header there claims a licence other than BUSL-1.1. LICENSE, NOTICE,
#      the lockfiles, JSON (which has no comment syntax), the raster images
#      (PNG and ICO, which have none either), test fixtures, the fuzz seeds
#      (inputs a target reads whole) and the changelog fragments (text the
#      release cut moves into CHANGELOG.md, which carries the header) carry no
#      header. The specification drafts under docs/drafts/ take openEHR's own
#      specification licences instead (the owner's decision of 2026-12-13):
#      their text (AsciiDoc and Markdown) claims CC-BY-ND-3.0, every other
#      file there that carries a header claims CC-BY-SA-3.0, and each draft
#      schema (`*.bmm.json`, JSON with no header) names CC BY-SA 3.0 in its
#      `schema_description`. No file outside docs/drafts/ claims either.
#
# Usage:
#   scripts/checks/versions.sh [--root DIR]   check this repository, or DIR
#   scripts/checks/versions.sh --self-test    prove each refusal on fixtures
#
# Exit 0 when everything agrees, 1 on drift, 2 on a usage error.
set -euo pipefail
self="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
root="$(dirname "$0")/../.."

# shellcheck source=scripts/lib/tree-digest.sh
. "$(dirname "$self")/../lib/tree-digest.sh"

# The pin of the docs/VERSIONS.md row whose first cell is $1, backticks off.
pin() {
  local item="$1"
  awk -F'|' -v item="$item" '{ gsub(/^[[:space:]]+|[[:space:]]+$/, "", $2) }
    $2 == item { v = $3; gsub(/[[:space:]`]/, "", v); print v; exit }' docs/VERSIONS.md
}

# The rows whose pin each file their "Repeated in" cell names must carry
# word for word: the build and test tools a workflow or a script installs.
readonly REPEATED_ROWS=(
  "actionlint"
  "actionlint image"
  "shellcheck"
  "zizmor"
  "EL grammar"
  "openEHR BASE"
  "openEHR RM"
  "openEHR AQL"
  "HL7 CDS Hooks"
  "HL7 FHIR terminology"
  "SMART App Launch"
  "PostgreSQL"
  "cargo-nextest"
  "cargo-deny"
  "cargo-llvm-cov"
  "cargo-fuzz"
  "Trivy"
  "syft"
  "cargo-auditable"
  "cargo-cyclonedx"
  "Container base image"
  "Quickstart PostgreSQL image"
  "Chrome for Testing"
  "Chrome for Testing chrome-linux64.zip"
  "Chrome for Testing chrome-mac-arm64.zip"
  "Chrome for Testing chromedriver-linux64.zip"
  "Chrome for Testing chromedriver-mac-arm64.zip"
)

# Every backticked value of the Pin cell of the row whose first cell is $1,
# one per line.
pin_values() {
  local item="$1"
  awk -F'|' -v item="$item" '{ gsub(/^[[:space:]]+|[[:space:]]+$/, "", $2) }
    $2 == item { n = split($3, part, "`"); for (i = 2; i <= n; i += 2) print part[i]; exit }' docs/VERSIONS.md
}

# The fourth cell of the row whose last cell names the provenance $1: the
# Tree sha256 of a corpus row, its 64-hex digest.
tree_pin() {
  local provenance="$1"
  awk -F'|' -v want="\`$provenance\`" 'index($5, want) { print $4; exit }' docs/VERSIONS.md |
    grep -oE '[0-9a-f]{64}' | head -n1 || true
}

# The `crate pin` pairs of the Family crates table, one per line.
family_crates() {
  awk -F'|' '/^## /{ on = ($0 == "## Family crates") } on && NF >= 4 {
      c = $2; v = $3; gsub(/[[:space:]`]/, "", c); gsub(/^[[:space:]]+|[[:space:]]+$/, "", v)
      if (c ~ /^[a-z][a-z0-9-]+$/ && v ~ /^`[^`]+`$/) { gsub(/`/, "", v); print c, v }
    }' docs/VERSIONS.md
}

# The four statements every openEHR specification PROVENANCE.md carries.
readonly OPENEHR_STATEMENTS=(
  "- Repository LICENSE statement:"
  "- Document statement:"
  "- Governance page statement:"
  "- Governing statement: CC BY-ND 3.0"
)

# Every backticked path of the "Repeated in" cell, the last, of the row
# whose first cell is $1, one per line.
repeats() {
  local item="$1"
  awk -F'|' -v item="$item" '{ gsub(/^[[:space:]]+|[[:space:]]+$/, "", $2) }
    $2 == item { n = split($(NF - 1), part, "`"); for (i = 2; i <= n; i += 2) print part[i]; exit }' docs/VERSIONS.md
}

# The value of key $2 in the TOML file $1, read as a quoted string.
toml_value() {
  local file="$1" key="$2"
  awk -v key="$key" '$1 == key { if (match($0, /"[^"]*"/)) { print substr($0, RSTART + 1, RLENGTH - 2); exit } }' "$file"
}

# The self-test builds one fixture repository per case and runs the guard
# over it.
self_test() {
  local work n=0 failed=0 d
  work="$(mktemp -d)"
  # case_dir: a fresh, passing fixture repository in $d.
  case_dir() {
    n=$((n + 1))
    d="$work/$n"
    mkdir -p "$d/docs"
    git -C "$d" init -q
    # shellcheck disable=SC2016 # the backticks are Markdown in the fixture
    printf '<!-- SPDX-FileCopyrightText: Cadasto B.V. -->\n| Item | Pin |\n|---|---|\n| Rust toolchain | `1.98.1` |\n| Minimum supported Rust version | `1.97` |\n| Edition | `2024` |\n' > "$d/docs/VERSIONS.md"
    printf '# SPDX-FileCopyrightText: Cadasto B.V.\n# SPDX-License-Identifier: BUSL-1.1\n[toolchain]\nchannel = "1.98.1"\n' > "$d/rust-toolchain.toml"
    printf '# SPDX-FileCopyrightText: Cadasto B.V.\n# SPDX-License-Identifier: BUSL-1.1\n[workspace.package]\nedition = "2024"\nrust-version = "1.97"\n' > "$d/Cargo.toml"
    printf 'MIT text\n' > "$d/LICENSE"
    git -C "$d" add -A
  }
  # expect WANT NAME: the guard over $d exits WANT.
  expect() {
    local want="$1" name="$2" status=0
    git -C "$d" add -A
    bash "$self" --root "$d" > /dev/null 2>&1 || status=$?
    if [[ "$status" -ne "$want" ]]; then
      echo "versions: self-test failed: $name exited $status, wanted $want." >&2
      failed=1
    fi
  }
  case_dir
  expect 0 "a repository that agrees"
  case_dir
  sed -i.bak 's/1.98.1/1.98.0/' "$d/rust-toolchain.toml" && rm "$d/rust-toolchain.toml.bak"
  expect 1 "a toolchain behind its pin"
  case_dir
  sed -i.bak 's/"1.97"/"1.96"/' "$d/Cargo.toml" && rm "$d/Cargo.toml.bak"
  expect 1 "an MSRV off its pin"
  case_dir
  printf 'edition = "2021"\n' > "$d/rustfmt.toml"
  expect 1 "a rustfmt edition off its pin"
  case_dir
  printf 'echo hi\n' > "$d/run.sh"
  expect 1 "a first-party file without the header"
  case_dir
  printf '# SPDX-FileCopyrightText: Cadasto B.V.\n# SPDX-License-Identifier: MIT\n' > "$d/run.sh"
  expect 1 "a first-party file claiming another licence"
  case_dir
  printf '# SPDX-FileCopyrightText: Cadasto B.V.\n# SPDX-License-Identifier: CC-BY-ND-3.0\n' > "$d/run.sh"
  expect 1 "a file outside the drafts claiming a draft licence"
  case_dir
  mkdir -p "$d/docs/drafts/proc/examples"
  printf '// SPDX-FileCopyrightText: Cadasto B.V.\n// SPDX-License-Identifier: CC-BY-ND-3.0\n= A draft\n' > "$d/docs/drafts/proc/draft.adoc"
  printf '<!-- SPDX-FileCopyrightText: Cadasto B.V. -->\n<!-- SPDX-License-Identifier: CC-BY-SA-3.0 -->\n<template/>\n' > "$d/docs/drafts/proc/examples/t.opt"
  printf '{\n  "schema_description": "A draft schema. Licence: CC BY-SA 3.0."\n}\n' > "$d/docs/drafts/proc/draft.bmm.json"
  expect 0 "draft text under CC BY-ND 3.0 and a draft artefact under CC BY-SA 3.0"
  printf '{\n  "schema_description": "A draft schema."\n}\n' > "$d/docs/drafts/proc/draft.bmm.json"
  expect 1 "a draft schema that names no licence"
  printf '{\n  "schema_description": "A draft schema. Licence: CC BY-SA 3.0."\n}\n' > "$d/docs/drafts/proc/draft.bmm.json"
  printf '// SPDX-FileCopyrightText: Cadasto B.V.\n// SPDX-License-Identifier: BUSL-1.1\n= A draft\n' > "$d/docs/drafts/proc/draft.adoc"
  expect 1 "draft text under BUSL-1.1"
  printf '// SPDX-FileCopyrightText: Cadasto B.V.\n// SPDX-License-Identifier: CC-BY-SA-3.0\n= A draft\n' > "$d/docs/drafts/proc/draft.adoc"
  expect 1 "draft text under the artefact licence"
  case_dir
  mkdir -p "$d/docs/specs/openehr-proc"
  printf 'upstream text\nSPDX-License-Identifier: CC-BY-4.0\n' > "$d/docs/specs/openehr-proc/page.md"
  expect 1 "a vendored tree without a provenance"
  printf 'provenance\n' > "$d/docs/specs/openehr-proc/PROVENANCE.md"
  expect 1 "a vendored tree without a row"
  # shellcheck disable=SC2016 # the backticks are Markdown in the fixture
  printf '| openEHR PROC | Release-1.7.0 | `%s` | `docs/specs/openehr-proc/PROVENANCE.md` |\n' \
    "$(tree_digest "$d/docs/specs/openehr-proc")" >> "$d/docs/VERSIONS.md"
  expect 0 "a vendored tree with its provenance, its row and its digest"
  printf 'edited\n' >> "$d/docs/specs/openehr-proc/page.md"
  expect 1 "a vendored file edited after its digest was pinned"
  sed -i.bak 's/^edited$//' "$d/docs/specs/openehr-proc/page.md" && rm "$d/docs/specs/openehr-proc/page.md.bak"
  printf 'upstream text\nSPDX-License-Identifier: CC-BY-4.0\n' > "$d/docs/specs/openehr-proc/page.md"
  mkdir -p "$d/docs/specs/openehr-proc/patches"
  printf 'a correction\n' > "$d/docs/specs/openehr-proc/patches/0001-a.patch"
  expect 0 "a corpus with a patch beside its verbatim tree"
  printf 'Source: <https://github.com/openEHR/specifications-PROC>\n' > "$d/docs/specs/openehr-proc/PROVENANCE.md"
  expect 1 "an openEHR provenance without the licence statements"
  printf -- '- Repository LICENSE statement: CC BY-SA 3.0.\n- Document statement: CC BY-ND 3.0.\n- Governance page statement: CC BY-ND 3.0.\n- Governing statement: CC BY-ND 3.0.\n' \
    >> "$d/docs/specs/openehr-proc/PROVENANCE.md"
  expect 0 "an openEHR provenance with the four licence statements"
  case_dir
  printf '// SPDX-FileCopyrightText: Cadasto B.V.\n// SPDX-License-Identifier: BUSL-1.1\ngrammar G;\n' > "$d/ElParser.g4"
  expect 1 "a tracked grammar file"
  case_dir
  # shellcheck disable=SC2016 # the backticks are Markdown in the fixture
  printf '\n## Family crates\n\n| Crate | Pin | Home |\n|---|---|---|\n| `openehr-rm` | `0.8.1` | FerroEHR |\n' >> "$d/docs/VERSIONS.md"
  printf '[workspace.dependencies]\nopenehr-rm = "0.8.1"\n' >> "$d/Cargo.toml"
  expect 0 "a family crate at its pin"
  sed -i.bak 's/openehr-rm = "0.8.1"/openehr-rm = "0.8.0"/' "$d/Cargo.toml" && rm "$d/Cargo.toml.bak"
  expect 1 "a family crate off its pin"
  mkdir -p "$d/fuzz"
  sed -i.bak 's/openehr-rm = "0.8.0"/openehr-rm = "0.8.1"/' "$d/Cargo.toml" && rm "$d/Cargo.toml.bak"
  printf '# SPDX-FileCopyrightText: Cadasto B.V.\n# SPDX-License-Identifier: BUSL-1.1\n[dependencies]\nopenehr-rm = "0.8.1"\n' > "$d/fuzz/Cargo.toml"
  expect 0 "a family crate at its pin in the fuzz crate"
  sed -i.bak 's/openehr-rm = "0.8.1"/openehr-rm = "0.8.0"/' "$d/fuzz/Cargo.toml" && rm "$d/fuzz/Cargo.toml.bak"
  expect 1 "a family crate off its pin in the fuzz crate"
  case_dir
  mkdir -p "$d/scripts"
  # shellcheck disable=SC2016 # the backticks are Markdown in the fixture
  printf '| actionlint | `0.13.1` | `scripts/tools.sh` |\n' >> "$d/docs/VERSIONS.md"
  printf '# SPDX-FileCopyrightText: Cadasto B.V.\n# SPDX-License-Identifier: BUSL-1.1\nversion="0.13.1"\n' > "$d/scripts/tools.sh"
  expect 0 "a tool pin its script repeats"
  sed -i.bak 's/0\.13\.1/0.13.0/' "$d/scripts/tools.sh" && rm "$d/scripts/tools.sh.bak"
  expect 1 "a tool pin its script does not repeat"
  case_dir
  mkdir -p "$d/changelog.d"
  printf -- '- An entry (#1).\n' > "$d/changelog.d/1-an-entry.added.md"
  expect 0 "a changelog fragment without the header"
  printf 'The fragment format.\n' > "$d/changelog.d/README.md"
  expect 1 "the fragment README without the header"
  case_dir
  mkdir -p "$d/fuzz/seeds/el_expression"
  printf 'flag and count > 2' > "$d/fuzz/seeds/el_expression/scope-boolean"
  expect 0 "a fuzz seed without the header"
  printf 'echo hi\n' > "$d/fuzz/run.sh"
  expect 1 "a fuzz crate file without the header"
  rm -r "$work"
  if [[ "$failed" -ne 0 ]]; then
    exit 1
  fi
  echo "versions: self-test OK ($n fixtures)."
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --self-test)
      self_test
      exit 0
      ;;
    --root)
      root="${2:?usage: versions.sh --root DIR}"
      shift 2
      ;;
    *)
      echo "usage: versions.sh [--root DIR] | --self-test" >&2
      exit 2
      ;;
  esac
done
cd "$root"

fail=0
drift() {
  echo "  DRIFT: $*" >&2
  fail=1
}

[[ -f docs/VERSIONS.md ]] || {
  echo "versions: docs/VERSIONS.md is missing" >&2
  exit 1
}

# 1. Toolchain.
if [[ -f rust-toolchain.toml ]]; then
  want="$(pin "Rust toolchain")"
  got="$(toml_value rust-toolchain.toml channel)"
  [[ "$got" == "$want" ]] || drift "rust-toolchain.toml pins $got, docs/VERSIONS.md $want"
fi
if [[ -f Cargo.toml ]]; then
  want="$(pin "Minimum supported Rust version")"
  got="$(toml_value Cargo.toml rust-version)"
  [[ "$got" == "$want" ]] || drift "Cargo.toml rust-version is ${got:-unset}, docs/VERSIONS.md $want"
  want="$(pin Edition)"
  got="$(toml_value Cargo.toml edition)"
  [[ "$got" == "$want" ]] || drift "Cargo.toml edition is ${got:-unset}, docs/VERSIONS.md $want"
fi
if [[ -f rustfmt.toml ]]; then
  want="$(pin Edition)"
  got="$(toml_value rustfmt.toml edition)"
  [[ "$got" == "$want" ]] || drift "rustfmt.toml edition is ${got:-unset}, docs/VERSIONS.md $want"
fi

# 2. Corpora.
if [[ -d docs/specs ]]; then
  for tree in docs/specs/*/; do
    tree="${tree%/}"
    [[ -d "$tree" ]] || continue
    [[ -f "$tree/PROVENANCE.md" ]] || drift "$tree has no PROVENANCE.md"
    if ! grep -qF "\`$tree/" docs/VERSIONS.md; then
      drift "$tree is named in no row of docs/VERSIONS.md"
      continue
    fi
    want="$(tree_pin "$tree/PROVENANCE.md")"
    if [[ -z "$want" ]]; then
      drift "the row of $tree records no tree sha256"
    else
      got="$(tree_digest "$tree")"
      [[ "$got" == "$want" ]] ||
        drift "$tree has tree digest $got, docs/VERSIONS.md $want: a vendored file was edited or the pin moved without a re-vendor"
    fi
    if [[ -f "$tree/PROVENANCE.md" ]] && grep -qF 'github.com/openEHR/specifications-' "$tree/PROVENANCE.md"; then
      for statement in "${OPENEHR_STATEMENTS[@]}"; do
        grep -qF -- "$statement" "$tree/PROVENANCE.md" ||
          drift "$tree/PROVENANCE.md, an openEHR specification corpus, lacks the line '$statement'"
      done
    fi
  done
fi
while IFS= read -r file; do
  drift "$file is a grammar file; the EL grammar lives in openehr-lang and FerroTASK keeps no copy"
done < <(git ls-files '*.g4')

# 3. The repeated pins, each value in every file its row names.
for item in "${REPEATED_ROWS[@]}"; do
  while IFS= read -r want; do
    [[ -n "$want" ]] || continue
    while IFS= read -r file; do
      [[ -f "$file" ]] || continue
      grep -qF -- "$want" "$file" || drift "$file does not carry the $item pin $want of docs/VERSIONS.md"
    done < <(repeats "$item")
  done < <(pin_values "$item")
done

# 4. The family crates, in the root Cargo.toml and in the fuzz crate's, which
#    sits outside the workspace and names its own.
for manifest in Cargo.toml fuzz/Cargo.toml; do
  [[ -f "$manifest" ]] || continue
  while read -r crate want; do
    line="$(grep -E "^[[:space:]]*${crate}[[:space:]]*=" "$manifest" | head -n1 || true)"
    [[ -n "$line" ]] || continue
    grep -qF -- "\"$want\"" <<< "$line" ||
      drift "$manifest names $crate as '$line', docs/VERSIONS.md pins $want"
  done < <(family_crates)
done

# 5. Licence.
while IFS= read -r file; do
  case "$file" in
    LICENSE | */LICENSE | NOTICE | Cargo.lock | */Cargo.lock | *.json | *.png | *.ico | docs/specs/* | .agents/skills/[a-z]*/* | .agents/skills/LICENSE.md | */testdata/* | */fixtures/* | fuzz/seeds/* | changelog.d/[0-9]*.md) continue ;;
    *) ;;
  esac
  [[ -f "$file" ]] || continue
  grep -q 'SPDX-FileCopyrightText: Cadasto B.V.' < <(head -n 25 "$file") ||
    drift "$file carries no SPDX-FileCopyrightText: Cadasto B.V. header"
  want=BUSL-1.1
  case "$file" in
    docs/drafts/*.adoc | docs/drafts/*.md) want=CC-BY-ND-3.0 ;;
    docs/drafts/*) want=CC-BY-SA-3.0 ;;
    *) ;;
  esac
  if [[ "$want" != BUSL-1.1 ]] && ! grep -q "SPDX-License-Identifier: $want" < <(head -n 25 "$file"); then
    drift "$file does not claim its licence $want"
  fi
  if grep -qv "SPDX-License-Identifier: $want" < <(head -n 25 "$file" | grep 'SPDX-License-Identifier:'); then
    drift "$file claims a licence other than $want"
  fi
done < <(git ls-files)
while IFS= read -r file; do
  [[ -f "$file" ]] || continue
  grep -q '"schema_description": ".*CC BY-SA 3.0' "$file" ||
    drift "$file, a draft schema, does not name CC BY-SA 3.0 in its schema_description"
done < <(git ls-files 'docs/drafts/*.bmm.json')

if [[ "$fail" -ne 0 ]]; then
  echo "versions: drift found; docs/VERSIONS.md is the source of truth" >&2
  exit 1
fi
echo "versions: OK (toolchain, corpora, tool pins and licence headers agree)"
