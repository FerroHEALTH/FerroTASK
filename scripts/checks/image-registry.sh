#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Image-registry guard: no container image the testkit, CI or the quickstart
# pulls names Docker Hub, and every image of the family's GHCR mirror they
# name is pinned by tag and digest (#558, #685, #1180). Docker Hub pulls fail
# CI on its rate limit, so each such image is copied by digest by
# FerroHEALTH/mirror.
# No specification governs this: our own design.
#
# It reads the tracked workflows and composite actions under .github/, every
# tracked compose file, and the tracked Rust under tools/, crates/ and app/:
#
#   workflows  an `image:` value, a `uses: docker://` step, a `docker pull`
#   compose    argument and every reference pinned by `@sha256:`, and a
#              `docker/setup-buildx-action` step whose `driver-opts` names
#              no `image=`, which pulls BuildKit from Docker Hub
#   Rust       a `repository: "..."` field and a `GenericImage::new("...")`
#
# A reference names Docker Hub when its first path component is no registry
# host (no `.` or `:`, not `localhost`) or is a Docker Hub host. A reference
# under ghcr.io/ferrohealth/mirror, written whole in a workflow or compose
# file or as the `repository`, `tag` and `digest` of a testkit `PinnedImage`,
# must be `<path>:<tag>@sha256:<64 hex digits>`. An `image:` built from a
# `${{ }}` expression is not read.
#
#   scripts/checks/image-registry.sh              the checkout
#   scripts/checks/image-registry.sh --root DIR   another checkout
#   scripts/checks/image-registry.sh --self-test
#
# Exit 0 when clean, 1 naming each finding by file and line, 2 on a usage
# error.

set -euo pipefail

readonly MIRROR='ghcr.io/ferrohealth/mirror/'
# A mirror reference pinned by tag and digest, after the prefix.
readonly PINNED='^[a-z0-9][a-z0-9._/-]*:[A-Za-z0-9_][A-Za-z0-9_.-]*@sha256:[0-9a-f]{64}$'
# The image docker/setup-buildx-action starts when its step names none in
# `driver-opts` (<https://github.com/docker/setup-buildx-action>).
readonly BUILDX_DEFAULT='moby/buildkit:buildx-stable-1, the BuildKit setup-buildx-action starts with no driver-opts image='

self="${BASH_SOURCE[0]}"

# Whether the reference $1 (tag and digest allowed) names Docker Hub.
on_docker_hub() {
  local ref="${1%%@*}" first
  [[ "$ref" == */* ]] || return 0
  first="${ref%%/*}"
  case "$first" in
    docker.io | index.docker.io | registry-1.docker.io | registry.hub.docker.com) return 0 ;;
    localhost) return 1 ;;
  esac
  [[ "$first" == *.* || "$first" == *:* ]] && return 1
  return 0
}

# Prints `file<TAB>line<TAB>reference` for every image reference of the
# workflow or action $2 under the checkout $1.
workflow_refs() {
  local root="$1" file="$2"
  awk -v file="$file" -v buildkit="$BUILDX_DEFAULT" '
    { line = $0; sub(/[[:space:]]#.*$/, "", line) }
    buildx && line ~ /image=/ { buildx = 0 }
    buildx && line ~ /^[[:space:]]*-[[:space:]]/ { print file "\t" buildx "\t" buildkit; buildx = 0 }
    line ~ /uses:[[:space:]]*["\047]?docker\/setup-buildx-action@/ { buildx = NR }
    line ~ /^[[:space:]]*-?[[:space:]]*image:[[:space:]]*[^[:space:]]/ {
      v = line; sub(/^[^:]*image:[[:space:]]*/, "", v); gsub(/["\047[:space:]]/, "", v)
      if (v != "" && v !~ /\$\{\{/) print file "\t" NR "\t" v
    }
    line ~ /uses:[[:space:]]*["\047]?docker:\/\// {
      v = line; sub(/^.*docker:\/\//, "", v); gsub(/["\047[:space:]]/, "", v); print file "\t" NR "\t" v
    }
    line ~ /docker[[:space:]]+pull[[:space:]]/ {
      v = line; sub(/^.*docker[[:space:]]+pull[[:space:]]+/, "", v)
      n = split(v, w, /[[:space:]]+/)
      for (i = 1; i <= n; i++) if (w[i] !~ /^-/) { gsub(/["\047]/, "", w[i]); if (w[i] !~ /^\$/) print file "\t" NR "\t" w[i]; break }
    }
    {
      rest = line
      while (match(rest, /[A-Za-z0-9][A-Za-z0-9._\/:-]*@sha256:[0-9a-f]+/)) {
        v = substr(rest, RSTART, RLENGTH); rest = substr(rest, RSTART + RLENGTH)
        if (v !~ /^(image|docker):/) print file "\t" NR "\t" v
      }
    }
    END { if (buildx) print file "\t" buildx "\t" buildkit }
  ' "$root/$file" | sort -u
}

# Prints `file<TAB>line<TAB>reference` for every repository the Rust file $2
# under the checkout $1 names. A `PinnedImage` on the mirror gives the whole
# `repository:tag@digest` as its reference, or the repository alone when it
# names no digest.
rust_refs() {
  local root="$1" file="$2"
  awk -v file="$file" -v mirror="$MIRROR" '
    function str(s) { sub(/^[^"]*"/, "", s); sub(/".*$/, "", s); return s }
    function flush() { if (pending) print file "\t" at "\t" repo; repo = ""; pending = 0 }
    /GenericImage::new\("[^"]*",/ { v = $0; sub(/^.*GenericImage::new\(/, "", v); print file "\t" NR "\t" str(v) }
    /^[[:space:]]*repository:[[:space:]]*"/ {
      flush()
      repo = str($0); at = NR; tag = ""
      pending = index(repo, mirror) == 1
      if (!pending) print file "\t" NR "\t" repo
      next
    }
    repo != "" && /^[[:space:]]*tag:[[:space:]]*"/ { tag = str($0); next }
    repo != "" && /^[[:space:]]*digest:[[:space:]]*"/ {
      if (pending) print file "\t" at "\t" repo ":" tag "@" str($0)
      repo = ""; pending = 0; next
    }
    /^[[:space:]]*}/ { flush() }
    END { flush() }
  ' "$root/$file"
}

# Lists every finding over the checkout at $1.
scan() {
  local root="$1" file line ref
  {
    git -C "$root" ls-files -- '.github/workflows/*.yml' '.github/workflows/*.yaml' \
      '.github/actions/*.yml' '.github/actions/*.yaml' \
      ':(glob)**/compose*.yml' ':(glob)**/compose*.yaml' \
      ':(glob)**/docker-compose*.yml' ':(glob)**/docker-compose*.yaml' |
      while IFS= read -r file; do workflow_refs "$root" "$file"; done
    git -C "$root" ls-files -- 'tools/*.rs' 'crates/*.rs' 'app/*.rs' |
      while IFS= read -r file; do rust_refs "$root" "$file"; done
  } | while IFS="$(printf '\t')" read -r file line ref; do
    if on_docker_hub "$ref"; then
      printf '%s:%s\tnames Docker Hub: %s\n' "$file" "$line" "$ref"
    elif [[ "$ref" == "$MIRROR"* && ! "${ref#"$MIRROR"}" =~ $PINNED ]]; then
      printf '%s:%s\tnames a mirror image not pinned by tag and digest: %s\n' "$file" "$line" "$ref"
    fi
  done
}

check() {
  local root="$1" found
  found="$(scan "$root")"
  if [[ -n "$found" ]]; then
    echo "image-registry: a container image the testkit, CI or the quickstart pulls is not pinned on the GHCR mirror:" >&2
    printf '%s\n' "$found" | tr '\t' ' ' | sed 's/^/  /' >&2
    echo "add the image to FerroHEALTH/mirror, then pull" >&2
    echo "ghcr.io/ferrohealth/mirror/<path>:<tag>@sha256:<digest> (docs/VERSIONS.md)." >&2
    return 1
  fi
  echo "image-registry: OK, no testkit, workflow or compose image names Docker Hub, and every mirror image is pinned by tag and digest."
}

self_test() {
  local work tree failed=0 n=0 d1
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' RETURN
  d1="sha256:$(printf '1%.0s' $(seq 1 64))"
  tree="$work/repo"
  reset() {
    rm -rf "$tree"
    mkdir -p "$tree/.github/workflows" "$tree/.github/actions/a" "$tree/tools/kit/src"
    git init -q "$tree"
    printf 'jobs:\n  a:\n    steps:\n      - run: echo ok\n' >"$tree/.github/workflows/ci.yml"
    printf 'pub const P: PinnedImage = PinnedImage {\n    repository: "%spostgres",\n    tag: "19.0",\n    digest: "%s",\n};\n' "$MIRROR" "$d1" >"$tree/tools/kit/src/c.rs"
  }
  add() {
    git -C "$tree" add -A
  }
  # expect WANT NAME [NEEDLE]: the guard over the fixture exits WANT, and a
  # refusal names NEEDLE.
  expect() {
    local want="$1" name="$2" needle="${3:-}" status=0
    n=$((n + 1))
    add
    bash "$self" --root "$tree" >/dev/null 2>"$work/err" || status=$?
    if [[ "$status" -ne "$want" ]]; then
      echo "image-registry: self-test failed: $name exited $status, wanted $want: $(cat "$work/err")" >&2
      failed=1
    elif [[ -n "$needle" ]] && ! grep -qF -- "$needle" "$work/err"; then
      echo "image-registry: self-test failed: $name did not name $needle: $(cat "$work/err")" >&2
      failed=1
    fi
  }
  local unpinned='names a mirror image not pinned by tag and digest'

  reset
  # shellcheck disable=SC2016 # the ${{ }} expression is workflow text, never expanded here
  printf '    services:\n      db:\n        image: ghcr.io/ferrohealth/ferroehr-postgres:1@%s # pinned\n      - run: docker run --rm %srhysd/actionlint:1@%s\n      x:\n        image: ${{ needs.a.outputs.image }}\n      - uses: docker://ghcr.io/o/i:1\n      - run: docker pull localhost:5000/i:1\n' "$d1" "$MIRROR" "$d1" >>"$tree/.github/workflows/ci.yml"
  printf 'let i = GenericImage::new("quay.io/x/y", "1");\n' >>"$tree/tools/kit/src/c.rs"
  expect 0 "GHCR, quay, localhost, an expression and the mirror"

  reset
  printf '      - run: docker run --rm rhysd/actionlint:1@%s -color\n' "$d1" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a pinned Docker Hub image on a docker run line" ".github/workflows/ci.yml:5 names Docker Hub: rhysd/actionlint:1@"
  reset
  printf '    services:\n      db:\n        image: "postgres:19"\n' >>"$tree/.github/workflows/ci.yml"
  expect 1 "an unpinned official image under image:" "names Docker Hub: postgres:19"
  reset
  printf '  using: composite\n  steps:\n    - uses: docker://docker.io/library/alpine:3\n' >"$tree/.github/actions/a/action.yml"
  expect 1 "a docker:// step on docker.io" ".github/actions/a/action.yml:3 names Docker Hub: docker.io/library/alpine:3"
  reset
  printf '      - run: docker pull --quiet versity/versitygw:v1\n' >>"$tree/.github/workflows/ci.yml"
  expect 1 "an unpinned docker pull" "names Docker Hub: versity/versitygw:v1"
  reset
  printf 'pub const V: PinnedImage = PinnedImage {\n    repository: "versity/versitygw",\n    tag: "v1",\n    digest: "%s",\n};\n' "$d1" >>"$tree/tools/kit/src/c.rs"
  expect 1 "a testkit repository on Docker Hub" "tools/kit/src/c.rs:7 names Docker Hub: versity/versitygw"
  reset
  printf 'let i = GenericImage::new("postgres", "19");\n' >>"$tree/tools/kit/src/c.rs"
  expect 1 "a GenericImage on Docker Hub" "names Docker Hub: postgres"
  reset
  printf 'assert_eq!(1, source.matches("GenericImage::new(").count());\n' >>"$tree/tools/kit/src/c.rs"
  expect 0 "a GenericImage::new( inside a string"
  reset
  printf 'pub const Q: PinnedImage = PinnedImage {\n    repository: "%spostgres",\n    tag: "19.0",\n};\n' "$MIRROR" >>"$tree/tools/kit/src/c.rs"
  expect 1 "a testkit mirror image with no digest" "tools/kit/src/c.rs:7 $unpinned: ${MIRROR}postgres"
  reset
  printf 'pub const Q: PinnedImage = PinnedImage {\n    repository: "%spostgres",\n    digest: "%s",\n};\n' "$MIRROR" "$d1" >>"$tree/tools/kit/src/c.rs"
  expect 1 "a testkit mirror image with no tag" "$unpinned: ${MIRROR}postgres:@$d1"
  reset
  printf 'pub const Q: PinnedImage = PinnedImage {\n    repository: "%spostgres",\n    tag: "19.0",\n    digest: "sha256:12ab",\n};\n' "$MIRROR" >>"$tree/tools/kit/src/c.rs"
  expect 1 "a testkit mirror image with a short digest" "$unpinned: ${MIRROR}postgres:19.0@sha256:12ab"
  reset
  printf '      - run: docker run %spostgres@%s\n' "$MIRROR" "$d1" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a workflow mirror image with no tag" "$unpinned: ${MIRROR}postgres@$d1"
  reset
  printf '    services:\n      db:\n        image: %spostgres:19.0\n' "$MIRROR" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a workflow mirror image with no digest" ".github/workflows/ci.yml:7 $unpinned: ${MIRROR}postgres:19.0"
  reset
  printf 'services:\n  db:\n    image: postgres:19.0@%s\n' "$d1" >"$tree/compose.yaml"
  expect 1 "a Docker Hub image in a compose file" "compose.yaml:3 names Docker Hub: postgres:19.0@"
  reset
  printf 'services:\n  db:\n    image: %spostgres:19.0@%s\n' "$MIRROR" "$d1" >"$tree/compose.yaml"
  expect 0 "a compose file on the mirror"
  reset
  printf 'services:\n  db:\n    image: %spostgres:19.0\n' "$MIRROR" >"$tree/compose.yaml"
  expect 1 "a compose mirror image with no digest" "compose.yaml:3 $unpinned"
  reset
  local buildx='      - uses: docker/setup-buildx-action@0000000000000000000000000000000000000000 # v4'
  printf '%s\n      - run: echo next\n' "$buildx" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a buildx step with no driver image" ".github/workflows/ci.yml:5 names Docker Hub: moby/buildkit:buildx-stable-1"
  reset
  printf '%s\n        with:\n          version: latest\n' "$buildx" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a buildx step that closes the file with no driver image" ".github/workflows/ci.yml:5 names Docker Hub: moby/buildkit:buildx-stable-1"
  reset
  printf '%s\n        with:\n          driver-opts: |\n            image=%smoby/buildkit:v1@%s\n      - run: echo next\n' "$buildx" "$MIRROR" "$d1" >>"$tree/.github/workflows/ci.yml"
  expect 0 "a buildx step on the mirrored BuildKit"
  reset
  printf '%s\n        with:\n          driver-opts: image=moby/buildkit:v1@%s\n' "$buildx" "$d1" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a buildx step on the Docker Hub BuildKit" "names Docker Hub: moby/buildkit:v1@"

  if [[ "$failed" -ne 0 ]]; then
    exit 1
  fi
  echo "image-registry: self-test OK ($n cases: GHCR, other registries, localhost, expressions and a constructor named in a string passed; Docker Hub refused under image:, docker://, docker run, docker pull, a compose file, a testkit repository and a GenericImage; a buildx step with no mirrored BuildKit refused; a mirror image with no tag, no digest or a short digest refused in a workflow, a compose file and the testkit)."
}

root="$(cd "$(dirname "$self")/../.." && pwd)"
case "${1:-}" in
  "") check "$root" ;;
  --root)
    [[ $# -eq 2 ]] || { echo "usage: $0 [--root DIR | --self-test]" >&2; exit 2; }
    check "$2"
    ;;
  --self-test) self_test ;;
  *)
    echo "usage: $0 [--root DIR | --self-test]" >&2
    exit 2
    ;;
esac
