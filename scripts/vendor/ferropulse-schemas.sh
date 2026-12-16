#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# scripts/vendor/ferropulse-schemas.sh
#
# Vendors FerroPULSE's report envelope v2, the machine-readable half of the
# usage report contract: the JSON Schema and its valid and invalid examples
# (.claude/rules/vendored-inputs.md). It reads the pin from the "FerroPULSE
# report envelope v2" row of docs/VERSIONS.md (the repository, a commit and
# the sha256 of the schema), copies the files verbatim into
# app/ferrotask-server/tests/fixtures/ferropulse/, checks the schema against
# the pinned digest, and writes a PROVENANCE.md beside them. The server's
# integration tests validate every report it builds against the schema.
# FerroPULSE owns the contract; never hand-edit the copy, move the pin and
# re-run. After FerroBRIDGE's script of the same name.
#
# The repository is private, so the fetch goes through the authenticated
# GitHub API (`gh api`, raw media type).
#
# Usage: scripts/vendor/ferropulse-schemas.sh
# Requires: gh (authenticated with read access to FerroHEALTH/FerroPULSE),
# shasum, awk, grep.
#
# No specification governs this file; it is FerroTASK's own design.

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"

die() {
  printf 'ferropulse-schemas: %s\n' "$*" >&2
  exit 1
}

for tool in gh shasum awk grep; do
  command -v "$tool" > /dev/null 2>&1 || die "missing required tool: $tool"
done

item="FerroPULSE report envelope v2"
dest="app/ferrotask-server/tests/fixtures/ferropulse"
schema="schemas/report-envelope.v2.json"

row="$(grep -F "| $item |" docs/VERSIONS.md | head -n1 || true)"
[ -n "$row" ] || die "docs/VERSIONS.md has no '$item' row"
repo="$(grep -m1 '^FerroHEALTH/' < <(grep -oE '[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+' <<< "$row") || true)"
sha="$(grep -oE '\b[0-9a-f]{40}\b' <<< "$row" | head -n1 || true)"
want="$(grep -oE '\b[0-9a-f]{64}\b' <<< "$row" | head -n1 || true)"
[ -n "$repo" ] && [ -n "$sha" ] && [ -n "$want" ] ||
  die "the '$item' row names no repository, commit or schema sha256"

fetch() {
  local path="$1"
  mkdir -p "$(dirname "$dest/$path")"
  gh api -H 'Accept: application/vnd.github.raw' "repos/$repo/contents/$path?ref=$sha" > "$dest/$path"
}

list() {
  gh api "repos/$repo/contents/$1?ref=$sha" --jq '.[] | select(.type == "file") | .name'
}

printf 'ferropulse-schemas: %s at %s\n' "$repo" "$sha"
rm -rf "$dest"
fetch "$schema"
got="$(shasum -a 256 "$dest/$schema" | awk '{ print $1 }')"
[ "$got" = "$want" ] || die "$schema at $sha has sha256 $got, and docs/VERSIONS.md pins $want"
for validity in valid invalid; do
  dir="schemas/examples/report-envelope.v2/$validity"
  while IFS= read -r name; do
    fetch "$dir/$name"
  done < <(list "$dir")
done
count="$(find "$dest/schemas" -type f | wc -l | tr -d ' ')"

cat > "$dest/PROVENANCE.md" << PROV
<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Provenance: the FerroPULSE report envelope v2

- Source: <https://github.com/$repo> (private; Cadasto B.V., the Licensor
  of this repository too)
- Commit: $sha
- Schema sha256: $want
- Files: $count, verbatim, under \`schemas/\`
- Fetched by: \`scripts/vendor/ferropulse-schemas.sh\`, from the
  "$item" row of \`docs/VERSIONS.md\`

FerroPULSE owns the contract (\`docs/report-v2.md\` at the same commit);
never hand-edit these files, move the pin and re-run the script.
PROV
printf 'ferropulse-schemas: %s files vendored into %s\n' "$count" "$dest"
