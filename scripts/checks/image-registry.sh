#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Image-registry guard: no container image the testkit, CI or the quickstart
# pulls names Docker Hub, and every image of the GHCR mirror they name is one
# the mirror holds (#558, #685). Docker Hub pulls failed CI twice on 2026-12-11, so each such
# image is mirrored by digest from docker/mirror/ (scripts/mirror/images.sh).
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
# under ghcr.io/ferrohealth/ferrotask-mirror, written whole in a workflow or
# as the `repository`, `tag` and `digest` of a testkit `PinnedImage`, must be
# a mirror `scripts/mirror/images.sh list` prints. An `image:` built from a
# `${{ }}` expression is not read.
#
#   scripts/checks/image-registry.sh              the checkout
#   scripts/checks/image-registry.sh --root DIR   another checkout
#   scripts/checks/image-registry.sh --self-test
#
# Exit 0 when clean, 1 naming each finding by file and line, 2 on a usage
# error.

set -euo pipefail

readonly MIRROR='ghcr.io/ferrohealth/ferrotask-mirror/'
# The image docker/setup-buildx-action starts when its step names none in
# `driver-opts` (<https://github.com/docker/setup-buildx-action>).
readonly BUILDX_DEFAULT='moby/buildkit:buildx-stable-1, the BuildKit setup-buildx-action starts with no driver-opts image='

self="${BASH_SOURCE[0]}"
mirror_script="$(cd "$(dirname "$self")/../mirror" && pwd)/images.sh"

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
# under the checkout $1 names, and, for a `PinnedImage` on the mirror, the
# whole `repository:tag@digest` as its reference.
rust_refs() {
  local root="$1" file="$2"
  awk -v file="$file" '
    function str(s) { sub(/^[^"]*"/, "", s); sub(/".*$/, "", s); return s }
    /GenericImage::new\("[^"]*",/ { v = $0; sub(/^.*GenericImage::new\(/, "", v); print file "\t" NR "\t" str(v) }
    /^[[:space:]]*repository:[[:space:]]*"/ { repo = str($0); at = NR; tag = ""; print file "\t" NR "\t" repo; next }
    repo != "" && /^[[:space:]]*tag:[[:space:]]*"/ { tag = str($0); next }
    repo != "" && /^[[:space:]]*digest:[[:space:]]*"/ {
      if (tag != "" && index(repo, "ghcr.io/ferrohealth/ferrotask-mirror/") == 1) print file "\t" at "\t" repo ":" tag "@" str($0)
      repo = ""; next
    }
    /^[[:space:]]*}/ { repo = "" }
  ' "$root/$file"
}

# Lists every finding over the checkout at $1.
scan() {
  local root="$1" file line ref mirrors
  mirrors="$(bash "$mirror_script" list --root "$root" 2>&1 | cut -f2)" || {
    printf 'docker/mirror\t-\tthe mirror sources do not list: %s\n' "$mirrors"
    return 0
  }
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
    elif [[ "$ref" == "$MIRROR"*@sha256:* ]] && ! grep -qxF -- "$ref" <<<"$mirrors"; then
      printf '%s:%s\tis no mirror docker/mirror/ holds: %s\n' "$file" "$line" "$ref"
    fi
  done
}

check() {
  local root="$1" found
  found="$(scan "$root")"
  if [[ -n "$found" ]]; then
    echo "image-registry: a container image the testkit, CI or the quickstart pulls is not on the GHCR mirror:" >&2
    printf '%s\n' "$found" | tr '\t' ' ' | sed 's/^/  /' >&2
    echo "add its source to docker/mirror/<name>/Dockerfile, let mirror-images.yml copy it on main," >&2
    echo "and pull ghcr.io/ferrohealth/ferrotask-mirror/<path>:<tag>@<digest> (docs/VERSIONS.md)." >&2
    return 1
  fi
  echo "image-registry: OK, no testkit, workflow or compose image names Docker Hub, and every mirror image is mirrored."
}

self_test() {
  local work tree failed=0 n=0 d1 d2
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' RETURN
  d1="sha256:$(printf '1%.0s' $(seq 1 64))"
  d2="sha256:$(printf '2%.0s' $(seq 1 64))"
  tree="$work/repo"
  reset() {
    rm -rf "$tree"
    mkdir -p "$tree/.github/workflows" "$tree/.github/actions/a" "$tree/tools/kit/src" "$tree/docker/mirror/pg"
    git init -q "$tree"
    printf 'FROM postgres:19.0@%s\n' "$d1" >"$tree/docker/mirror/pg/Dockerfile"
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

  reset
  # shellcheck disable=SC2016 # the ${{ }} expression is workflow text, never expanded here
  printf '    services:\n      db:\n        image: ghcr.io/ferrohealth/ferroehr-postgres:1@%s # pinned\n      - run: docker run --rm %srhysd/actionlint:1@%s\n      x:\n        image: ${{ needs.a.outputs.image }}\n      - uses: docker://ghcr.io/o/i:1\n      - run: docker pull localhost:5000/i:1\n' "$d1" "$MIRROR" "$d1" >>"$tree/.github/workflows/ci.yml"
  mkdir -p "$tree/docker/mirror/al"
  printf 'FROM rhysd/actionlint:1@%s\n' "$d1" >"$tree/docker/mirror/al/Dockerfile"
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
  printf 'pub const Q: PinnedImage = PinnedImage {\n    repository: "%spostgres",\n    tag: "19.0",\n    digest: "%s",\n};\n' "$MIRROR" "$d2" >>"$tree/tools/kit/src/c.rs"
  expect 1 "a testkit mirror image whose digest the mirror does not hold" "is no mirror docker/mirror/ holds: ${MIRROR}postgres:19.0@$d2"
  reset
  printf '      - run: docker run %spostgres:18.7@%s\n' "$MIRROR" "$d1" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a workflow mirror image whose tag the mirror does not hold" "is no mirror docker/mirror/ holds"
  reset
  printf 'services:\n  db:\n    image: postgres:19.0@%s\n' "$d1" >"$tree/compose.yaml"
  expect 1 "a Docker Hub image in a compose file" "compose.yaml:3 names Docker Hub: postgres:19.0@"
  reset
  printf 'services:\n  db:\n    image: %spostgres:19.0@%s\n' "$MIRROR" "$d1" >"$tree/compose.yaml"
  expect 0 "a compose file on the mirror"
  reset
  local buildx='      - uses: docker/setup-buildx-action@0000000000000000000000000000000000000000 # v4'
  printf '%s\n      - run: echo next\n' "$buildx" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a buildx step with no driver image" ".github/workflows/ci.yml:5 names Docker Hub: moby/buildkit:buildx-stable-1"
  reset
  printf '%s\n        with:\n          version: latest\n' "$buildx" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a buildx step that closes the file with no driver image" ".github/workflows/ci.yml:5 names Docker Hub: moby/buildkit:buildx-stable-1"
  reset
  mkdir -p "$tree/docker/mirror/bk"
  printf 'FROM moby/buildkit:v1@%s\n' "$d1" >"$tree/docker/mirror/bk/Dockerfile"
  printf '%s\n        with:\n          driver-opts: |\n            image=%smoby/buildkit:v1@%s\n      - run: echo next\n' "$buildx" "$MIRROR" "$d1" >>"$tree/.github/workflows/ci.yml"
  expect 0 "a buildx step on the mirrored BuildKit"
  reset
  printf '%s\n        with:\n          driver-opts: image=moby/buildkit:v1@%s\n' "$buildx" "$d1" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a buildx step on the Docker Hub BuildKit" "names Docker Hub: moby/buildkit:v1@"
  reset
  printf 'FROM postgres:19.0\n' >"$tree/docker/mirror/pg/Dockerfile"
  expect 1 "a mirror source the helper refuses" "the mirror sources do not list"

  if [[ "$failed" -ne 0 ]]; then
    exit 1
  fi
  echo "image-registry: self-test OK ($n cases: GHCR, other registries, localhost, expressions and a constructor named in a string passed; Docker Hub refused under image:, docker://, docker run, docker pull, a compose file, a testkit repository and a GenericImage; a buildx step with no mirrored BuildKit refused; a mirror image the mirror does not hold refused by digest and by tag; a broken mirror source refused)."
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
