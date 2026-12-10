#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Applies the FerroTASK corrections to a copy of the vendored corpora
# (docs/architecture.md section 14.1, owner decision 12; no specification
# governs this: our own design).
#
# Each corpus under docs/specs/ is copied, without its PROVENANCE.md and its
# patches/, to <into>/<corpus>/, and the zero-context patches under
# docs/specs/<corpus>/patches/ are applied to the copy in the order of the
# issue number each file name starts with (<issue>-<slug>.patch). A patch
# that needs another applied first says so in its header and carries the
# higher issue number.
# The vendored tree is never written. The default <into> is
# target/specs-patched/, which git ignores: the patched text is never
# committed and never put in a release artefact, image, crate or book. The
# model diff tests, the corpus runners and the grammar-derived tests read it.
#
# A patch that is already present in the text (it reverse-applies) or that
# no longer applies stops the run with "drop or rebase this patch", so an
# upstream fix or a moved pin is noticed.
#
# Usage:
#   scripts/vendor/apply-patches.sh [--into DIR] [CORPUS...]
#
# Exit 0 when every patch applies, 1 naming the patch that does not, 2 on a
# usage error. Requires: git.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
specs="${SPECS_ROOT:-$root/docs/specs}"
into="$root/target/specs-patched"

usage() {
  echo "usage: $0 [--into DIR] [CORPUS...]" >&2
  exit 2
}

corpora=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --into)
      [[ $# -ge 2 ]] || usage
      into="$2"
      shift 2
      ;;
    -*) usage ;;
    *)
      corpora+=("$1")
      shift
      ;;
  esac
done
if [[ "${#corpora[@]}" -eq 0 ]]; then
  for tree in "$specs"/*/; do
    [[ -d "$tree" ]] && corpora+=("$(basename "$tree")")
  done
fi

scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
# git apply runs in the scratch copy, outside any repository, so it reads the
# patch paths against the corpus root.
GIT_CEILING_DIRECTORIES="$(dirname "$scratch")"
export GIT_CEILING_DIRECTORIES

# Prints the first hunk of the patch $2 that does not apply at its stated line
# in the tree $1: the lines a hunk removes must stand at the line its header
# names, and an insertion must name a line the file has. git apply would
# search for an offset instead, and a reader that applies each hunk at its
# line, as FerroEHR's class-table test does, would then read another text.
misplaced_hunk() {
  awk -v tree="$1" '
    function load(path,   line, n) {
      delete lines
      n = 0
      while ((getline line < path) > 0) lines[++n] = line
      close(path)
      count = n
    }
    function finish() {
      if (!inhunk || file == "") return
      if (removed == 0 && start > count) { print file ": the insertion after line " start " names no line of the file"; found = 1 }
      for (i = 1; i <= removed; i++) {
        if (lines[start + i - 1] != gone[i]) { print file ": the hunk at line " start " does not stand at its stated line"; found = 1; break }
      }
      inhunk = 0
    }
    found { exit }
    /^--- / { finish(); file = substr($0, 5); if (file == "/dev/null") file = ""; else { sub(/^a\//, "", file); load(tree "/" file) }; next }
    /^\+\+\+ / { next }
    /^@@ / { finish(); split($2, old, ","); start = substr(old[1], 2) + 0; removed = 0; inhunk = 1; next }
    inhunk && /^-/ { gone[++removed] = substr($0, 2); next }
    END { finish() }
  ' "$2" | head -n 1
}

fail=0
for corpus in ${corpora[@]+"${corpora[@]}"}; do
  src="$specs/$corpus"
  [[ -d "$src" ]] || {
    echo "apply-patches: no corpus $corpus under docs/specs/" >&2
    exit 1
  }
  copy="$scratch/$corpus"
  cp -R "$src" "$copy"
  rm -rf "$copy/patches" "$copy/PROVENANCE.md"
  applied=0
  broken=0
  while IFS= read -r patch; do
    [[ -f "$patch" ]] || continue
    name="docs/specs/$corpus/patches/$(basename "$patch")"
    # The forward check runs first: the reverse of a pure deletion always
    # applies, so it alone cannot tell an applied patch.
    if ! (cd "$copy" && git apply --unidiff-zero --whitespace=nowarn --check "$patch") > /dev/null 2>&1; then
      if (cd "$copy" && git apply --unidiff-zero --whitespace=nowarn -R --check "$patch") > /dev/null 2>&1; then
        echo "apply-patches: $name is already present in the text: drop or rebase this patch" >&2
      else
        echo "apply-patches: $name no longer applies to the pinned text: drop or rebase this patch" >&2
      fi
      broken=1
      continue
    fi
    misplaced="$(misplaced_hunk "$copy" "$patch")"
    if [[ -n "$misplaced" ]]; then
      echo "apply-patches: $name: $misplaced: rebase this patch to offset 0" >&2
      broken=1
      continue
    fi
    (cd "$copy" && git apply --unidiff-zero --whitespace=nowarn "$patch")
    applied=$((applied + 1))
  done < <(find "$src/patches" -maxdepth 1 -name '*.patch' -type f 2> /dev/null | awk -F/ '{ print $NF "\t" $0 }' | LC_ALL=C sort -t- -k1,1n -k2 | cut -f2-)
  if [[ "$broken" -ne 0 ]]; then
    fail=1
  else
    mkdir -p "$into"
    rm -rf "${into:?}/$corpus"
    mv "$copy" "$into/$corpus"
    echo "apply-patches: $corpus: $applied patch(es) applied into ${into#"$root"/}/$corpus"
  fi
done
exit "$fail"
