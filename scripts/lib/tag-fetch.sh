# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# shellcheck shell=bash
# The one way a script fetches a release tag the checkout lacks (no
# specification governs this: our own design), shared by
# scripts/checks/changelog-released.sh and scripts/release/plan.sh.
#
# A shallow checkout fetches the tag with --depth=1, so it reads one commit
# and not the history behind it. A full clone fetches it without a depth: a
# depth there records the tag's commit as a shallow boundary, and when that
# commit is HEAD every later step loses HEAD^1 (git-fetch(1), --depth).

# Fetches refs/tags/$1 from origin into refs/tags/$1, quietly and with no
# other tag. Returns git fetch's status.
fetch_tag() {
  local tag="$1"
  if [[ "$(git rev-parse --is-shallow-repository)" == true ]]; then
    git fetch --quiet --no-tags --depth=1 origin "refs/tags/$tag:refs/tags/$tag"
  else
    git fetch --quiet --no-tags origin "refs/tags/$tag:refs/tags/$tag"
  fi
}
