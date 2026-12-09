# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# shellcheck shell=bash
# The shared helpers of the corpus vendor scripts
# (.claude/rules/vendored-inputs.md; no specification governs this file: our
# own design, after FerroBRIDGE's scripts/vendor/lib/corpus.sh).
#
# A corpus script names its docs/VERSIONS.md row and the upstream paths it
# takes, checks the licence and status statements of what it fetched, sets
# the provenance text and calls `corpus_vendor`, which:
#
# - reads the row's Pin cell (`owner/repo`, an optional `tag`, and the
#   40-hex commit) and its Tree sha256 cell;
# - resolves the tag, when the pin names one, and fails when it no longer
#   points at the pinned commit;
# - downloads that commit as a tarball and proves the archive carries it
#   (GitHub names the top directory `<repo>-<commit>`);
# - lists the archive and reads every group of member names, under the named
#   paths, that differ only by case: a case-insensitive file system holds one
#   name of each, so the staged tree would depend on where the script runs.
#   A group whose members are one blob keeps the last name in byte order and
#   drops the others before extraction, so every file system stages the
#   same tree; a group whose members differ in content is refused;
# - copies the named paths at their upstream layout into a staging tree and
#   fails, before it touches docs/specs/, when the staging tree's digest
#   (scripts/lib/tree-digest.sh) differs from the Tree sha256 cell, so every
#   file is verified by its sha256;
# - replaces docs/specs/<corpus>/ with the staging tree, keeping the
#   corpus's patches/ directory, and writes its PROVENANCE.md with the sha256
#   of every file.
#
# With VENDOR_DIGEST_ONLY=1 a script prints the digest of what it fetched and
# writes nothing, which is how a new pin reads the digest for its row.
#
# Requires: curl, tar, jq, find, sort, xargs, and shasum or sha256sum.

corpus_ua="ferrotask-vendor (scripts/vendor)"
corpus_matrix="docs/VERSIONS.md"
corpus_script="$(basename "${BASH_SOURCE[1]:-${BASH_SOURCE[0]}}" .sh)"

# shellcheck source=scripts/lib/tree-digest.sh
. "$(dirname "${BASH_SOURCE[0]}")/../../lib/tree-digest.sh"

die() {
  printf '%s: %s\n' "$corpus_script" "$*" >&2
  exit 1
}

say() { printf '%s: %s\n' "$corpus_script" "$*"; }

corpus_require() {
  local tool
  for tool in "$@"; do
    command -v "$tool" > /dev/null 2>&1 || die "missing required tool: $tool"
  done
}

# The cell number $2 (2 is Item, 3 Pin, 4 Tree sha256, 5 Provenance) of the
# docs/VERSIONS.md row whose Item cell is $1, backticks removed.
corpus_cell() {
  local cell
  cell="$(awk -F'|' -v item="$1" -v n="$2" '
    NF >= 4 {
      k = $2; v = $n
      gsub(/`/, "", k); gsub(/`/, "", v)
      gsub(/^[[:space:]]+|[[:space:]]+$/, "", k)
      gsub(/^[[:space:]]+|[[:space:]]+$/, "", v)
      if (k == item) { print v; exit }
    }
  ' "$corpus_matrix")"
  [ -n "$cell" ] || die "$corpus_matrix has no '$1' row with a cell $2"
  printf '%s\n' "$cell"
}

corpus_api() {
  curl --proto '=https' --tlsv1.2 -fsSL --retry 2 -A "$corpus_ua" \
    -H 'Accept: application/vnd.github+json' "$1"
}

# The commit the tag $2 of $1 resolves to, through an annotated tag's object.
corpus_resolve_tag() {
  local repo="$1" tag="$2" ref kind sha url
  ref="$(corpus_api "https://api.github.com/repos/$repo/git/ref/tags/$tag")" ||
    die "cannot resolve tag $tag of $repo"
  kind="$(jq -r '.object.type // empty' <<< "$ref")"
  sha="$(jq -r '.object.sha // empty' <<< "$ref")"
  if [ "$kind" = "tag" ]; then
    url="$(jq -r '.object.url // empty' <<< "$ref")"
    sha="$(corpus_api "$url" | jq -r '.object.sha // empty')"
  fi
  grep -qE '^[0-9a-f]{40}$' <<< "$sha" || die "tag $tag of $repo resolves to no commit"
  printf '%s\n' "$sha"
}

# The groups of names in $1 (one path per line, sorted in byte order) that
# lie under one of the paths $2... and differ only by case, one group per
# line with its names in byte order, joined by the unit separator (0x1f).
corpus_case_groups() {
  local members="$1"
  shift
  awk -v paths="$*" '
    BEGIN { n = split(paths, p, " ") }
    {
      taken = 0
      for (i = 1; i <= n; i++) if ($0 == p[i] || index($0, p[i] "/") == 1) taken = 1
      if (!taken) next
      key = tolower($0)
      names[key] = (key in names) ? names[key] "\037" $0 : $0
      count[key]++
    }
    END { for (key in names) if (count[key] > 1) print names[key] }
  ' <<< "$members" | LC_ALL=C sort
}

# Reads the archive's member list into corpus_members (one path per line,
# the top directory removed, in byte order) and sets corpus_case_dropped to
# one `dropped<TAB>kept` line per name dropped as the case twin of a name it
# shares one blob with. Dies on a group whose members differ in content (no
# specification governs this: our own design).
corpus_read_members() {
  local top="$1" group name kept first sha
  shift
  corpus_members="$(tar -tzf "$corpus_scratch/corpus.tar.gz" | grep -v '/$' |
    sed "s#^$top/##" | LC_ALL=C sort)"
  corpus_case_dropped=""
  while IFS= read -r group; do
    [ -n "$group" ] || continue
    kept="" first=""
    while IFS= read -r name; do
      sha="$(tar -xzOf "$corpus_scratch/corpus.tar.gz" "$top/$name" | tree_sha256)"
      if [ -z "$first" ]; then
        first="$sha"
      elif [ "$sha" != "$first" ]; then
        die "the archive holds names that differ only by case and in content ($(tr '\037' ' ' <<< "$group")); a case-insensitive file system cannot hold both, so the corpus cannot be vendored as pinned"
      fi
      kept="$name"
    done < <(tr '\037' '\n' <<< "$group")
    while IFS= read -r name; do
      [ "$name" = "$kept" ] || corpus_case_dropped+="$name"$'\t'"$kept"$'\n'
    done < <(tr '\037' '\n' <<< "$group")
  done < <(corpus_case_groups "$corpus_members" "$@")
}

# corpus_fetch ITEM PATH...
#
# Fetches the commit the row ITEM pins and stages PATH... from it. Sets
# corpus_repo, corpus_tag, corpus_commit, corpus_digest and corpus_stage
# (the staging tree), corpus_upstream (the whole extracted archive, for the
# statement checks of the calling script), corpus_members (the archive's
# member list, the tree as git holds it) and corpus_case_dropped (the names
# dropped as case twins).
corpus_fetch() {
  local item="$1" pin path
  shift
  [ "$#" -gt 0 ] || die "no upstream path is named"
  corpus_item="$item"
  pin="$(corpus_cell "$item" 3)"
  corpus_repo="$(awk '{ print $1; exit }' <<< "$pin")"
  case "$corpus_repo" in
    */*) ;;
    *) die "the pin '$pin' does not open with an owner/repo" ;;
  esac
  corpus_commit="$(grep -oE '[0-9a-f]{40}' <<< "$pin" | head -n1)"
  [ -n "$corpus_commit" ] || die "the pin '$pin' names no 40-hex commit"
  corpus_tag="$(awk '{ for (i = 1; i < NF; i++) if ($i == "tag") { t = $(i + 1); gsub(/[,.;:]+$/, "", t); print t; exit } }' <<< "$pin")"
  corpus_want="$(corpus_cell "$item" 4 | grep -oE '[0-9a-f]{64}' | head -n1 || true)"

  if [ -n "$corpus_tag" ]; then
    local resolved
    resolved="$(corpus_resolve_tag "$corpus_repo" "$corpus_tag")"
    [ "$resolved" = "$corpus_commit" ] ||
      die "tag $corpus_tag of $corpus_repo now points at $resolved, the pin records $corpus_commit"
  fi

  corpus_scratch="$(mktemp -d)"
  # shellcheck disable=SC2064 # the scratch path is fixed now, on purpose
  trap "rm -rf '$corpus_scratch'" EXIT
  say "fetching $corpus_repo at $corpus_commit"
  curl --proto '=https' --tlsv1.2 -fsSL --retry 2 -m 600 -A "$corpus_ua" \
    -o "$corpus_scratch/corpus.tar.gz" "https://codeload.github.com/$corpus_repo/tar.gz/$corpus_commit" ||
    die "the download of $corpus_repo at $corpus_commit failed"
  mkdir -p "$corpus_scratch/tree" "$corpus_scratch/stage"
  local top="${corpus_repo##*/}-$corpus_commit" excludes=() dropped
  corpus_read_members "$top" "$@"
  while IFS=$'\t' read -r dropped _; do
    [ -n "$dropped" ] || continue
    # NOTE: no specification governs this: our own design; tar reads an exclude as a pattern, so its metacharacters are escaped.
    # shellcheck disable=SC2001 # one bracket class of four metacharacters, which ${var//} cannot spell in one pass
    excludes+=(--exclude "$top/$(sed 's/[][*?\\]/\\&/g' <<< "$dropped")")
  done <<< "$corpus_case_dropped"
  tar -xzf "$corpus_scratch/corpus.tar.gz" -C "$corpus_scratch/tree" ${excludes[@]+"${excludes[@]}"}
  corpus_upstream="$corpus_scratch/tree/$top"
  [ -d "$corpus_upstream" ] || die "the archive of $corpus_repo does not carry commit $corpus_commit"

  corpus_stage="$corpus_scratch/stage"
  for path in "$@"; do
    [ -e "$corpus_upstream/$path" ] || die "the archive has no $path"
    mkdir -p "$corpus_stage/$(dirname "$path")"
    cp -R "$corpus_upstream/$path" "$corpus_stage/$path"
  done
  if [ -n "$(find "$corpus_stage" ! -type f ! -type d -print -quit)" ]; then
    die "the staged paths hold an entry that is neither a file nor a directory"
  fi
  if [ -n "$(find "$corpus_stage" -mindepth 1 -maxdepth 1 \( -name PROVENANCE.md -o -name patches \) -print -quit)" ]; then
    die "the staged paths hold a top-level PROVENANCE.md or patches/, which are FerroTASK's own"
  fi
  corpus_digest="$(tree_digest "$corpus_stage")"
}

# Fails unless the upstream file $1 (a path in the archive) contains the
# fixed string $2: how a script checks a licence or status statement, so a
# statement that changed upstream fails the fetch.
corpus_expect() {
  local file="$corpus_upstream/$1"
  [ -f "$file" ] || die "the archive has no $1"
  grep -qF -- "$2" "$file" || die "$1 no longer says '$2'"
}

# corpus_vendor DIR TITLE STATEMENTS ABOUT
#
# Writes the staging tree to docs/specs/DIR/ with its PROVENANCE.md. TITLE is
# the provenance heading, STATEMENTS the Markdown bullets of the licence and
# status statements, and ABOUT the Markdown paragraphs on what the corpus is
# and what reads it.
corpus_vendor() {
  local dir="$1" title="$2" statements="$3" about="$4"
  local dest="docs/specs/$dir" keep files rows source pin_line case_note=""
  if [ "${VENDOR_DIGEST_ONLY:-}" = "1" ]; then
    printf '%s %s\n' "$dir" "$corpus_digest"
    return 0
  fi
  [ -n "$corpus_want" ] || die "the '$corpus_item' row of $corpus_matrix names no tree sha256"
  [ "$corpus_digest" = "$corpus_want" ] ||
    die "the fetched tree has digest $corpus_digest, $corpus_matrix records $corpus_want; docs/specs/ is unchanged"
  grep -qF "\`$dest/PROVENANCE.md\`" "$corpus_matrix" ||
    die "the '$corpus_item' row does not name $dest/PROVENANCE.md"

  keep="$corpus_scratch/patches"
  if [ -d "$dest/patches" ]; then
    mv "$dest/patches" "$keep"
  fi
  rm -rf "$dest"
  mkdir -p "$(dirname "$dest")"
  cp -R "$corpus_stage" "$dest"
  if [ -d "$keep" ]; then
    mv "$keep" "$dest/patches"
  fi

  files="$(find "$dest" -type f ! -path "$dest/PROVENANCE.md" ! -path "$dest/patches/*" | wc -l | tr -d '[:space:]')"
  rows="$(tree_listing "$dest" | awk '{ p = $0; sub(/^[0-9a-f]+  \.\//, "", p); printf "| `%s` | `%s` |\n", p, $1 }')"
  if [ -n "$corpus_case_dropped" ]; then
    case_note=$'\n'"$(corpus_case_note)"$'\n'
  fi
  source="https://github.com/$corpus_repo"
  if [ -n "$corpus_tag" ]; then
    pin_line="tag \`$corpus_tag\`, verified to resolve to commit \`$corpus_commit\`"
  else
    pin_line="commit \`$corpus_commit\`"
  fi

  cat > "$dest/PROVENANCE.md" << PROV
<!-- This file describes vendored third-party material; the bytes beside it
     keep their upstream licence, not the licence of this repository. -->

# Provenance: $title

Vendored verbatim by \`scripts/vendor/$corpus_script.sh\`
(.claude/rules/vendored-inputs.md). Never edit a file here: a correction is a
patch under \`patches/\` in this directory (docs/architecture.md section
14.1), applied only to an ignored build copy, and a new pin is a change of
the \`$corpus_item\` row of docs/VERSIONS.md and a re-run of the script.

- Source: <$source>
- Pin: $pin_line
- Fetched: $(date -u +%Y-%m-%d)
- Layout: the upstream paths, unchanged
- Files: $files besides this one and \`patches/\`
- Tree digest (sha256 over the sorted per-file \`sha256  ./path\` listing,
  this file and \`patches/\` excluded), which docs/VERSIONS.md records and
  \`scripts/checks/versions.sh\` checks on every run: \`$corpus_digest\`

## Licence and status

$statements

## What it is

$about
${case_note}
## Files

| File | sha256 |
|---|---|
$rows
PROV
  say "$files files, tree digest $corpus_digest"
}

# The PROVENANCE.md section on names dropped as case twins, empty when the
# archive held none.
corpus_case_note() {
  [ -n "$corpus_case_dropped" ] || return 0
  printf '## Names that differ only by case\n\n'
  printf '%s\n' "The git tree at the pin holds names that differ only by case. A
case-insensitive file system can hold one name of each, so the script keeps
the last name in byte order of each group, which is one blob with the names
it drops, and drops the others before extraction. Every file system then
stages the same tree:"
  printf '\n'
  while IFS=$'\t' read -r dropped kept; do
    [ -n "$dropped" ] || continue
    # shellcheck disable=SC2016 # the backticks are Markdown in the provenance
    printf -- '- `%s`, the same blob as `%s`, which is kept\n' "$dropped" "$kept"
  done <<< "$corpus_case_dropped"
}

# The licence statements of an openEHR specification repository, the three
# bullets docs/architecture.md section 2.2 asks every openEHR PROVENANCE.md
# to carry and scripts/checks/versions.sh checks. $1 is the repository
# LICENSE statement as the file states it, $2 the document statement and
# where it stands.
corpus_openehr_licence() {
  printf '%s\n' "- Repository LICENSE statement: $1. The file is vendored here as \`LICENSE\`.
- Document statement: $2.
- Governance page statement: <https://openehr.org/governance/> (\"What's
  covered\") puts the specifications under the Creative Commons
  Attribution-NoDerivs 3.0 Unported licence (CC BY-ND 3.0) and the
  computable artefacts (UML, XSD, JSON, BMM) under CC BY-SA 3.0.
- Governing statement: CC BY-ND 3.0, the stricter of the statements, governs
  the text (docs/architecture.md section 2.2; upstream report 12, issue #110). Using
  the text to implement it is permitted; publishing a modified copy is not,
  so these files stay verbatim and a correction is a patch applied only to
  an unpublished build copy."
}
