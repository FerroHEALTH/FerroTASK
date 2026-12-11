#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# The GHCR mirror of the Docker Hub images the testkit and CI pull (#558).
# Each docker/mirror/<name>/Dockerfile holds one `FROM <image>:<tag>@sha256:<digest>`
# line, the source Dependabot bumps. The mirror of an image keeps its Docker
# Hub path, tag and digest under ghcr.io/ferrohealth/ferrotask-mirror, so
# `postgres:19.0@sha256:X` is pulled as
# `ghcr.io/ferrohealth/ferrotask-mirror/postgres:19.0@sha256:X`. No
# specification governs this: our own design.
#
#   scripts/mirror/images.sh list [--root DIR]  print `source<TAB>mirror` per
#                                               source, sorted by source
#   scripts/mirror/images.sh copy [--root DIR]  copy every source to its
#                                               mirror with skopeo, digest
#                                               preserved (the mirror workflow)
#   scripts/mirror/images.sh --self-test
#
# Exit 0 on success, 1 naming each refusal, 2 on a usage error.

set -euo pipefail

readonly MIRROR='ghcr.io/ferrohealth/ferrotask-mirror'
readonly SOURCE_FORM='^([a-z0-9][a-z0-9._/-]*):([A-Za-z0-9_][A-Za-z0-9_.-]*)@(sha256:[0-9a-f]{64})$'

self="${BASH_SOURCE[0]}"

die() {
  printf 'mirror-images: %s\n' "$1" >&2
  exit 1
}

# Prints the mirror reference of the Docker Hub reference $1, or fails when
# $1 is no `image:tag@sha256:digest` on Docker Hub.
mirror_of() {
  local source="$1" path tag digest first
  [[ "$source" =~ $SOURCE_FORM ]] || return 1
  path="${BASH_REMATCH[1]}"
  tag="${BASH_REMATCH[2]}"
  digest="${BASH_REMATCH[3]}"
  path="${path#docker.io/}"
  path="${path#library/}"
  first="${path%%/*}"
  if [[ "$path" == */* && ( "$first" == *.* || "$first" == localhost ) ]]; then
    return 1
  fi
  printf '%s/%s:%s@%s\n' "$MIRROR" "$path" "$tag" "$digest"
}

# Prints `source<TAB>mirror` for every source under the checkout at $1.
list() {
  local root="$1" file from count mirror found=0 pairs
  pairs="$(
    for file in "$root"/docker/mirror/*/Dockerfile; do
      [[ -f "$file" ]] || continue
      found=1
      count="$(grep -cE '^FROM[[:space:]]' "$file" || true)"
      [[ "$count" == 1 ]] || die "${file#"$root"/} holds $count FROM lines, not one"
      from="$(sed -nE 's/^FROM[[:space:]]+([^[:space:]]+)[[:space:]]*$/\1/p' "$file")"
      [[ -n "$from" ]] || die "${file#"$root"/} has a FROM line that names more than one image reference"
      mirror="$(mirror_of "$from")" ||
        die "${file#"$root"/} names '$from', not a Docker Hub image:tag@sha256:<digest>"
      printf '%s\t%s\n' "$from" "$mirror"
    done
    [[ "$found" == 1 ]] || die "no docker/mirror/*/Dockerfile under $root"
  )"
  local twice
  twice="$(cut -f2 <<<"$pairs" | sed 's/@.*//' | sort | uniq -d)"
  [[ -z "$twice" ]] || die "two sources share the mirror tag $twice"
  sort <<<"$pairs"
}

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum | cut -d' ' -f1
  else
    shasum -a 256 | cut -d' ' -f1
  fi
}

# Copies every source of the checkout at $1 to its mirror, then reads the
# mirror's tag back and refuses a manifest whose digest is not the source's.
copy() {
  local root="$1" pairs source mirror tagged digest got pulled
  command -v skopeo >/dev/null 2>&1 || die "skopeo is not on PATH"
  pairs="$(list "$root")"
  while IFS="$(printf '\t')" read -r source mirror; do
    tagged="${mirror%@*}"
    digest="${mirror##*@}"
    # NOTE: skopeo refuses a reference with both a tag and a digest, so the source is read by digest alone.
    pulled="${source%@*}"
    pulled="${pulled%:*}@$digest"
    echo "mirror-images: $source -> $tagged"
    skopeo copy --all --preserve-digests --retry-times 3 "docker://$pulled" "docker://$tagged" >&2 ||
      die "the copy of $source to $tagged failed"
    got="sha256:$(skopeo inspect --raw --retry-times 3 "docker://$tagged" | sha256_of)"
    [[ "$got" == "$digest" ]] || die "$tagged resolves to $got after the copy, not $digest"
  done <<<"$pairs"
  echo "mirror-images: OK, every source is mirrored with its digest."
}

self_test() {
  local work failed=0 n=0 manifest digest out
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' RETURN
  manifest='{"schemaVersion":2}'
  digest="sha256:$(printf '%s' "$manifest" | sha256_of)"
  mkdir -p "$work/bin"
  # shellcheck disable=SC2016 # the stub is a literal script, never expanded here
  printf '#!/usr/bin/env bash\necho "$*" >>"$STUB_LOG"\nif [[ "$1" == inspect ]]; then printf "%%s" "$STUB_MANIFEST"; fi\n' >"$work/bin/skopeo"
  chmod +x "$work/bin/skopeo"
  fixture() {
    rm -rf "$work/repo"
    local spec name
    for spec in "$@"; do
      name="${spec%%=*}"
      mkdir -p "$work/repo/docker/mirror/$name"
      printf '# SPDX-License-Identifier: BUSL-1.1\n%s\n' "${spec#*=}" >"$work/repo/docker/mirror/$name/Dockerfile"
    done
    mkdir -p "$work/repo/docker/mirror"
  }
  # expect WANT NAME ARGS...: the script with ARGS exits WANT.
  expect() {
    local want="$1" name="$2" status=0
    shift 2
    n=$((n + 1))
    PATH="$work/bin:$PATH" STUB_LOG="$work/log" STUB_MANIFEST="${STUB_MANIFEST:-$manifest}" \
      bash "$self" "$@" --root "$work/repo" >"$work/out" 2>"$work/err" || status=$?
    if [[ "$status" -ne "$want" ]]; then
      echo "mirror-images: self-test failed: $name exited $status, wanted $want: $(cat "$work/err")" >&2
      failed=1
    fi
  }

  fixture "pg=FROM postgres:19.0@$digest" "gw=FROM versity/versitygw:v1.11.0@$digest" \
    "hub=FROM docker.io/library/redis:8@$digest"
  expect 0 "three Docker Hub sources" list
  out="$(cat "$work/out")"
  [[ "$out" == *"postgres:19.0@$digest	$MIRROR/postgres:19.0@$digest"* ]] ||
    { echo "mirror-images: self-test failed: an official image kept its library/ path: $out" >&2; failed=1; }
  [[ "$out" == *"	$MIRROR/versity/versitygw:v1.11.0@$digest"* ]] ||
    { echo "mirror-images: self-test failed: a namespaced image lost its namespace: $out" >&2; failed=1; }
  [[ "$out" == *"	$MIRROR/redis:8@$digest"* ]] ||
    { echo "mirror-images: self-test failed: docker.io/library/ was kept: $out" >&2; failed=1; }

  fixture "pg=FROM postgres:19.0"
  expect 1 "a source without a digest" list
  fixture "pg=FROM postgres@$digest"
  expect 1 "a source without a tag" list
  fixture "pg=FROM quay.io/keycloak/keycloak:26@$digest"
  expect 1 "a source on another registry" list
  fixture "pg=FROM postgres:19.0@$digest AS base
FROM postgres:18.7@$digest"
  expect 1 "two FROM lines" list
  fixture "pg=FROM --platform=linux/amd64 postgres:19.0@$digest"
  expect 1 "a FROM with a flag" list
  fixture "a=FROM postgres:19.0@$digest" "b=FROM library/postgres:19.0@$digest"
  expect 1 "two sources on one mirror tag" list
  fixture
  expect 1 "no source at all" list

  fixture "pg=FROM postgres:19.0@$digest"
  rm -f "$work/log"
  expect 0 "a copy whose mirror keeps the digest" copy
  grep -qxF -- "copy --all --preserve-digests --retry-times 3 docker://postgres@$digest docker://$MIRROR/postgres:19.0" "$work/log" ||
    { echo "mirror-images: self-test failed: the copy did not preserve the digest of every platform: $(cat "$work/log")" >&2; failed=1; }
  STUB_MANIFEST='{"schemaVersion":2,"changed":true}' expect 1 "a copy whose mirror changed the digest" copy

  if [[ "$failed" -ne 0 ]]; then
    exit 1
  fi
  echo "mirror-images: self-test OK ($n cases: Docker Hub paths mapped under the mirror, a source without a tag or digest, on another registry, with two FROM lines or a flag, two sources on one tag and an empty tree refused, a copy checked against its digest)."
}

usage() {
  echo "usage: $0 {list|copy} [--root DIR] | --self-test" >&2
  exit 2
}

root="$(cd "$(dirname "$self")/../.." && pwd)"
command="${1:-}"
[[ $# -gt 0 ]] && shift
if [[ "${1:-}" == --root ]]; then
  [[ $# -eq 2 ]] || usage
  root="$2"
elif [[ $# -ne 0 ]]; then
  usage
fi
case "$command" in
  list) list "$root" ;;
  copy) copy "$root" ;;
  --self-test) self_test ;;
  *) usage ;;
esac
