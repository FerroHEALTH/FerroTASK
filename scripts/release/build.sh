#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
#
# The steps the release build and its dry run share, so the rehearsal runs
# the bytes the release runs (no specification governs this: our own design,
# FerroBRIDGE's release lane cut into commands).
#
#   build.sh revision
#       Prints the commit being built, the checkout's HEAD, and records it as
#       FERROTASK_GIT_SHA for the later steps: the server reads it at compile
#       time and names it as the usage report's git_sha.
#   build.sh package <tag> <target>
#       Packages target/<target>/release/ferrotask, stripped, with LICENSE,
#       NOTICE and README.md as ferrotask-<tag>-<target>.tar.gz, a flat
#       archive, and writes its sha256sum beside it. It refuses a binary
#       that does not carry the revision FERROTASK_GIT_SHA names.
#   build.sh sboms <tag> <target>
#       Writes the two SBOMs of that tarball: the CycloneDX document of the
#       server's source graph (ferrotask-<tag>-<target>.cdx.json) and the SPDX
#       document syft reads from the shipped binary
#       (ferrotask-<tag>-<target>.spdx.json), refused when it carries no
#       pkg:cargo purl, the mark of a binary built without cargo auditable.
#   build.sh stage <dir> <tag>
#       Stages the two musl binaries docker/Dockerfile copies, from the
#       tarballs under <dir>/amd64 and <dir>/arm64, as
#       dist/linux_<arch>/ferrotask.
#   build.sh --self-test
#       Proves package and stage offline over a fixture binary.
#
# Under GitHub Actions, revision, package and sboms append what they named
# to GITHUB_ENV (FERROTASK_GIT_SHA, ASSET, CHECKSUM, SBOM, BUILD_SBOM). Exit 1 on a refusal, 2 on
# a usage error.
set -euo pipefail

readonly TAG_RE='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'

usage() {
  echo "usage: build.sh revision | package <tag> <target> | sboms <tag> <target> | stage <dir> <tag> | --self-test" >&2
  exit 2
}

die() {
  echo "build: $*" >&2
  exit 1
}

valid_tag() {
  [[ "$1" =~ $TAG_RE ]] || die "'$1' is not a vX.Y.Z tag"
}

sha() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$@"
  else
    shasum -a 256 "$@"
  fi
}

record() {
  if [[ -n "${GITHUB_ENV:-}" ]]; then
    printf '%s=%s\n' "$1" "$2" >>"$GITHUB_ENV"
  fi
}

readonly REVISION_RE='^[0-9a-f]{40}$'

revision() {
  local commit
  commit="$(git rev-parse HEAD 2>/dev/null)" || die "not a git checkout: no commit to name"
  [[ "$commit" =~ $REVISION_RE ]] || die "'$commit' is not a full commit id"
  echo "$commit"
  record FERROTASK_GIT_SHA "$commit"
}

package() {
  local tag="$1" target="$2" asset binary work revision="${FERROTASK_GIT_SHA:-}"
  asset="ferrotask-${tag}-${target}.tar.gz"
  binary="target/${target}/release/ferrotask"
  [[ -x "$binary" ]] || die "$binary is missing: build it first"
  [[ "$revision" =~ $REVISION_RE ]] ||
    die "FERROTASK_GIT_SHA does not name the commit being built: run build.sh revision before the build"
  # A release binary reports the commit it was built from, never 0000000.
  grep -qaF "$revision" "$binary" ||
    die "$binary does not carry the revision $revision: build it with FERROTASK_GIT_SHA set"
  work="$(mktemp -d)"
  cp "$binary" "$work/ferrotask"
  cp LICENSE NOTICE README.md "$work/"
  # The release runners are Linux on the target's own architecture, where an
  # ELF binary is stripped; a rehearsal elsewhere, and the self-test's script
  # fixture, keep the file as built.
  if [[ "$(uname -s)" == Linux ]] && [[ "$(head -c 4 "$work/ferrotask" | od -An -c | tr -d ' ')" == '177ELF' ]]; then
    strip "$work/ferrotask"
  fi
  # A flat archive: the image lane extracts the one member it needs by name,
  # and an operator drops the binary where they want it.
  tar -C "$work" -czf "$asset" ferrotask LICENSE NOTICE README.md
  rm -r "$work"
  # The bare filename, so `sha256sum -c` works wherever the two files land.
  sha "$asset" >"${asset}.sha256sum"
  cat "${asset}.sha256sum"
  record ASSET "$asset"
  record CHECKSUM "${asset}.sha256sum"
}

sboms() {
  local tag="$1" target="$2" sbom build_sbom matches count work
  sbom="ferrotask-${tag}-${target}.cdx.json"
  build_sbom="ferrotask-${tag}-${target}.spdx.json"
  command -v cargo-cyclonedx >/dev/null 2>&1 || die "cargo-cyclonedx is not installed"
  command -v syft >/dev/null 2>&1 || die "syft is not installed"
  # One document per binary with its dependency graph, at CycloneDX 1.5:
  # the tool's default is 1.3, so dropping the flag would downgrade it.
  cargo cyclonedx --manifest-path app/ferrotask-server/Cargo.toml \
    --format json --describe binaries --spec-version 1.5
  matches="$(find app/ferrotask-server -maxdepth 1 -name '*.cdx.json' | sort)"
  count="$(printf '%s' "$matches" | grep -c . || true)"
  [[ "$count" == "1" ]] || die "expected one .cdx.json beside app/ferrotask-server/Cargo.toml, found $count"
  mv "$matches" "$sbom"
  work="$(mktemp -d)"
  tar -xzf "ferrotask-${tag}-${target}.tar.gz" -C "$work" ferrotask
  syft scan "file:$work/ferrotask" -o "spdx-json=${build_sbom}"
  rm -r "$work"
  # syft writes a pkg:cargo purl only from the .dep-v0 section cargo
  # auditable embeds, so none means the binary was built without it.
  jq -e '[.packages[].externalRefs[]? | select(.referenceLocator | startswith("pkg:cargo/"))] | length > 0' \
    "$build_sbom" >/dev/null || die "$build_sbom carries no pkg:cargo purl; was the binary built with cargo auditable?"
  record SBOM "$sbom"
  record BUILD_SBOM "$build_sbom"
}

stage() {
  local dir="$1" tag="$2" arch target tarball
  for arch in amd64 arm64; do
    case "$arch" in
      amd64) target=x86_64-unknown-linux-musl ;;
      *) target=aarch64-unknown-linux-musl ;;
    esac
    tarball="$dir/$arch/ferrotask-${tag}-${target}.tar.gz"
    [[ -f "$tarball" ]] || die "$tarball is missing"
    mkdir -p "dist/linux_${arch}"
    tar -C "dist/linux_${arch}" -xzf "$tarball" ferrotask
    [[ -x "dist/linux_${arch}/ferrotask" ]] || die "dist/linux_${arch}/ferrotask is not executable"
    echo "staged dist/linux_${arch}/ferrotask from $tarball"
  done
}

self_test() {
  local self tmp failures=0 member
  self="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/build.sh"
  tmp="$(mktemp -d)"
  mkdir -p "$tmp/repo/target/x86_64-unknown-linux-musl/release" "$tmp/repo/target/aarch64-unknown-linux-musl/release"
  for member in LICENSE NOTICE README.md; do
    printf 'fixture\n' >"$tmp/repo/$member"
  done
  local commit=0123456789abcdef0123456789abcdef01234567
  printf '#!/bin/sh\necho fixture %s\n' "$commit" >"$tmp/repo/target/x86_64-unknown-linux-musl/release/ferrotask"
  cp "$tmp/repo/target/x86_64-unknown-linux-musl/release/ferrotask" "$tmp/repo/target/aarch64-unknown-linux-musl/release/ferrotask"
  chmod +x "$tmp/repo/target/"*/release/ferrotask
  (
    cd "$tmp/repo"
    GITHUB_ENV="" FERROTASK_GIT_SHA="$commit" bash "$self" package v9.9.9 x86_64-unknown-linux-musl >/dev/null
    GITHUB_ENV="" FERROTASK_GIT_SHA="$commit" bash "$self" package v9.9.9 aarch64-unknown-linux-musl >/dev/null
  ) || {
    echo "self-test: packaging a built binary was refused" >&2
    failures=1
  }
  if [[ "$(tar -tzf "$tmp/repo/ferrotask-v9.9.9-x86_64-unknown-linux-musl.tar.gz" | sort | tr '\n' ' ')" != "LICENSE NOTICE README.md ferrotask " ]]; then
    echo "self-test: the tarball is not the flat four-member archive" >&2
    failures=1
  fi
  (cd "$tmp/repo" && sha -c ferrotask-v9.9.9-x86_64-unknown-linux-musl.tar.gz.sha256sum >/dev/null) || {
    echo "self-test: the checksum does not verify the tarball" >&2
    failures=1
  }
  mkdir -p "$tmp/repo/in/amd64" "$tmp/repo/in/arm64"
  mv "$tmp/repo/ferrotask-v9.9.9-x86_64-unknown-linux-musl.tar.gz" "$tmp/repo/in/amd64/"
  mv "$tmp/repo/ferrotask-v9.9.9-aarch64-unknown-linux-musl.tar.gz" "$tmp/repo/in/arm64/"
  (cd "$tmp/repo" && bash "$self" stage in v9.9.9 >/dev/null) || {
    echo "self-test: staging both tarballs was refused" >&2
    failures=1
  }
  [[ -x "$tmp/repo/dist/linux_amd64/ferrotask" && -x "$tmp/repo/dist/linux_arm64/ferrotask" ]] || {
    echo "self-test: a platform binary was not staged" >&2
    failures=1
  }
  if (cd "$tmp/repo" && FERROTASK_GIT_SHA="$commit" bash "$self" package v9.9.9 riscv64gc-unknown-linux-musl) >/dev/null 2>&1; then
    echo "self-test: packaging a target with no binary was accepted" >&2
    failures=1
  fi
  if (cd "$tmp/repo" && FERROTASK_GIT_SHA="$commit" bash "$self" package 9.9.9 x86_64-unknown-linux-musl) >/dev/null 2>&1; then
    echo "self-test: a tag without its v was accepted" >&2
    failures=1
  fi
  if (cd "$tmp/repo" && GITHUB_ENV="" bash "$self" package v9.9.9 x86_64-unknown-linux-musl) >/dev/null 2>&1; then
    echo "self-test: a binary packaged with no revision named was accepted" >&2
    failures=1
  fi
  if (cd "$tmp/repo" && GITHUB_ENV="" FERROTASK_GIT_SHA=fedcba9876543210fedcba9876543210fedcba98 bash "$self" package v9.9.9 x86_64-unknown-linux-musl) >/dev/null 2>&1; then
    echo "self-test: a binary that does not carry the named revision was accepted" >&2
    failures=1
  fi
  git -C "$tmp/repo" init -q
  git -C "$tmp/repo" -c user.name=self-test -c user.email=self-test@example.org -c commit.gpgsign=false \
    commit -q --allow-empty -m fixture
  local named
  named="$(cd "$tmp/repo" && GITHUB_ENV="$tmp/env" bash "$self" revision)"
  if [[ "$named" != "$(git -C "$tmp/repo" rev-parse HEAD)" ]] || ! grep -qx "FERROTASK_GIT_SHA=$named" "$tmp/env"; then
    echo "self-test: revision did not name and record the checkout's commit" >&2
    failures=1
  fi
  rm -r "$tmp"
  [[ "$failures" -eq 0 ]] || exit 1
  echo "build.sh self-test OK"
}

case "${1:-}" in
  revision)
    [[ "$#" -eq 1 ]] || usage
    revision
    ;;
  package | sboms)
    [[ "$#" -eq 3 ]] || usage
    valid_tag "$2"
    "$1" "$2" "$3"
    ;;
  stage)
    [[ "$#" -eq 3 ]] || usage
    valid_tag "$3"
    stage "$2" "$3"
    ;;
  --self-test)
    [[ "$#" -eq 1 ]] || usage
    self_test
    ;;
  *) usage ;;
esac
