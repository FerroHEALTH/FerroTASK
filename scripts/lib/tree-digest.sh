# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# shellcheck shell=bash
# The tree digest of a vendored corpus (no specification governs this: our
# own design), shared by the vendor scripts, which compare it with the pin
# before they write a tree, and by scripts/checks/versions.sh, which compares
# it with the pin on every run, so an edited vendored file fails CI.
#
# The digest is the sha256 of the sorted per-file `sha256  ./path` listing of
# the tree. Two paths are FerroTASK's own and are left out: the top-level
# PROVENANCE.md and the top-level patches/ directory, where the corrections
# of owner decision 12 live (docs/architecture.md section 14.1).
#
# Requires: find, sort, xargs, and shasum or sha256sum.

# Prints the sha256 of standard input, through whichever tool the host has.
tree_sha256() {
  if command -v shasum > /dev/null 2>&1; then
    shasum -a 256 | cut -d' ' -f1
  else
    sha256sum | cut -d' ' -f1
  fi
}

# Prints the sha256 of the file $1.
tree_file_sha256() {
  tree_sha256 < "$1"
}

# Prints the per-file `sha256  ./path` listing of the tree $1, sorted by path.
tree_listing() {
  (
    cd "$1" || exit 1
    if command -v shasum > /dev/null 2>&1; then
      set -- shasum -a 256
    else
      set -- sha256sum
    fi
    find . -type f ! -path ./PROVENANCE.md ! -path './patches/*' -print0 |
      LC_ALL=C sort -z |
      xargs -0 "$@"
  )
}

# Prints the tree digest of the tree $1.
tree_digest() {
  tree_listing "$1" | tree_sha256
}
