#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
#
# The steps the release build and its dry run share, so the rehearsal runs
# the bytes the release runs (no specification governs this: our own design,
# FerroBRIDGE's release lane cut into commands).
#
# A <binary> is one of the two shipped binaries: `ferrotask`, the server
# (package ferrotask-server), and `ferrotask-console`, the console (package
# ferrotask-console).
#
#   build.sh revision
#       Prints the commit being built, the checkout's HEAD, and records it as
#       FERROTASK_GIT_SHA for the later steps: both binaries read it at
#       compile time, the server to name it as the usage report's git_sha and
#       the console to report it in `--version`.
#   build.sh build <binary> <target>
#       Builds <binary> for <target> with cargo auditable, --release and
#       --locked, from the package its crate directory names. For the
#       console it first builds the page bundle with `npm ci` and `npm run
#       build` under app/ferrotask-console.
#   build.sh package <binary> <tag> <target>
#       Packages target/<target>/release/<binary>, stripped, with LICENSE,
#       NOTICE and README.md as <binary>-<tag>-<target>.tar.gz, and writes
#       its sha256sum beside it. The console's archive also holds public/
#       (the page bundle) and resources/views/, which the binary reads from
#       its working directory. It refuses a binary that does not carry the
#       revision FERROTASK_GIT_SHA names, and a console without its bundle.
#   build.sh sboms <binary> <tag> <target>
#       Writes the two SBOMs of that tarball: the CycloneDX document of the
#       binary's source graph (<binary>-<tag>-<target>.cdx.json) and the SPDX
#       document syft reads from the shipped binary
#       (<binary>-<tag>-<target>.spdx.json), refused when it carries no
#       pkg:cargo purl, the mark of a binary built without cargo auditable.
#   build.sh stage <binary> <dir> <tag>
#       Stages the two musl binaries the binary's Dockerfile copies, from the
#       tarballs under <dir>/amd64 and <dir>/arm64, as
#       dist/linux_<arch>/<binary>, and the console's public/ and resources/
#       as dist/console/linux_<arch>/ beside its binary.
#   build.sh --self-test
#       Proves package and stage offline over fixture binaries.
#
# Under GitHub Actions, revision, package and sboms append what they named
# to GITHUB_ENV (FERROTASK_GIT_SHA, ASSET, CHECKSUM, SBOM, BUILD_SBOM). Exit 1 on a refusal, 2 on
# a usage error.
set -euo pipefail

readonly TAG_RE='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'

usage() {
  echo "usage: build.sh revision | build <binary> <target> | package <binary> <tag> <target> | sboms <binary> <tag> <target> | stage <binary> <dir> <tag> | --self-test" >&2
  exit 2
}

die() {
  echo "build: $*" >&2
  exit 1
}

valid_tag() {
  [[ "$1" =~ $TAG_RE ]] || die "'$1' is not a vX.Y.Z tag"
}

# The crate directory that builds <binary>; any other name is a usage error.
crate_dir() {
  case "$1" in
    ferrotask) echo app/ferrotask-server ;;
    ferrotask-console) echo app/ferrotask-console ;;
    *)
      echo "build: '$1' is not a shipped binary (ferrotask or ferrotask-console)" >&2
      exit 2
      ;;
  esac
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

build() {
  local name="$1" target="$2" crate
  crate="$(crate_dir "$name")"
  if [[ "$name" == ferrotask-console ]]; then
    (cd "$crate" && npm ci --ignore-scripts --no-audit --no-fund && npm run build)
  fi
  cargo auditable build --release --locked -p "${crate#app/}" --target "$target"
}

package() {
  local name="$1" tag="$2" target="$3" asset binary work revision="${FERROTASK_GIT_SHA:-}"
  asset="${name}-${tag}-${target}.tar.gz"
  binary="target/${target}/release/${name}"
  [[ -x "$binary" ]] || die "$binary is missing: build it first"
  # A release binary reports the commit it was built from.
  [[ "$revision" =~ $REVISION_RE ]] ||
    die "FERROTASK_GIT_SHA does not name the commit being built: run build.sh revision before the build"
  grep -qaF "$revision" "$binary" ||
    die "$binary does not carry the revision $revision: build it with FERROTASK_GIT_SHA set"
  work="$(mktemp -d)"
  cp "$binary" "$work/$name"
  cp LICENSE NOTICE README.md "$work/"
  local members=("$name" LICENSE NOTICE README.md)
  if [[ "$name" == ferrotask-console ]]; then
    [[ -f app/ferrotask-console/public/build/manifest.json ]] ||
      die "app/ferrotask-console/public/build is missing: build the console first"
    mkdir -p "$work/resources"
    cp -R app/ferrotask-console/public "$work/public"
    cp -R app/ferrotask-console/resources/views "$work/resources/views"
    members+=(public resources)
  fi
  # The release runners are Linux on the target's own architecture, where an
  # ELF binary is stripped; a rehearsal elsewhere, and the self-test's script
  # fixture, keep the file as built.
  if [[ "$(uname -s)" == Linux ]] && [[ "$(head -c 4 "$work/$name" | od -An -c | tr -d ' ')" == '177ELF' ]]; then
    strip "$work/$name"
  fi
  # The binary at the top: the image lane extracts the members it needs by
  # name, and an operator drops the binary where they want it.
  tar -C "$work" -czf "$asset" "${members[@]}"
  rm -r "$work"
  # The bare filename, so `sha256sum -c` works wherever the two files land.
  sha "$asset" >"${asset}.sha256sum"
  cat "${asset}.sha256sum"
  record ASSET "$asset"
  record CHECKSUM "${asset}.sha256sum"
}

sboms() {
  local name="$1" tag="$2" target="$3" crate sbom build_sbom matches count work
  crate="$(crate_dir "$name")"
  sbom="${name}-${tag}-${target}.cdx.json"
  build_sbom="${name}-${tag}-${target}.spdx.json"
  command -v cargo-cyclonedx >/dev/null 2>&1 || die "cargo-cyclonedx is not installed"
  command -v syft >/dev/null 2>&1 || die "syft is not installed"
  # One document per binary with its dependency graph, at CycloneDX 1.5:
  # the tool's default is 1.3, so dropping the flag would downgrade it.
  cargo cyclonedx --manifest-path "$crate/Cargo.toml" \
    --format json --describe binaries --spec-version 1.5
  matches="$(find "$crate" -maxdepth 1 -name '*.cdx.json' | sort)"
  count="$(printf '%s' "$matches" | grep -c . || true)"
  [[ "$count" == "1" ]] || die "expected one .cdx.json beside $crate/Cargo.toml, found $count"
  mv "$matches" "$sbom"
  work="$(mktemp -d)"
  tar -xzf "${name}-${tag}-${target}.tar.gz" -C "$work" "$name"
  syft scan "file:$work/$name" -o "spdx-json=${build_sbom}"
  rm -r "$work"
  # syft writes a pkg:cargo purl only from the .dep-v0 section cargo
  # auditable embeds, so none means the binary was built without it.
  jq -e '[.packages[].externalRefs[]? | select(.referenceLocator | startswith("pkg:cargo/"))] | length > 0' \
    "$build_sbom" >/dev/null || die "$build_sbom carries no pkg:cargo purl; was the binary built with cargo auditable?"
  record SBOM "$sbom"
  record BUILD_SBOM "$build_sbom"
}

stage() {
  local name="$1" dir="$2" tag="$3" arch target tarball
  for arch in amd64 arm64; do
    case "$arch" in
      amd64) target=x86_64-unknown-linux-musl ;;
      *) target=aarch64-unknown-linux-musl ;;
    esac
    tarball="$dir/$arch/${name}-${tag}-${target}.tar.gz"
    [[ -f "$tarball" ]] || die "$tarball is missing"
    mkdir -p "dist/linux_${arch}"
    tar -C "dist/linux_${arch}" -xzf "$tarball" "$name"
    [[ -x "dist/linux_${arch}/$name" ]] || die "dist/linux_${arch}/$name is not executable"
    echo "staged dist/linux_${arch}/$name from $tarball"
    if [[ "$name" == ferrotask-console ]]; then
      mkdir -p "dist/console/linux_${arch}"
      tar -C "dist/console/linux_${arch}" -xzf "$tarball" public resources
      [[ -f "dist/console/linux_${arch}/public/build/manifest.json" ]] ||
        die "$tarball holds no page bundle"
      echo "staged dist/console/linux_${arch}/{public,resources} from $tarball"
    fi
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
    GITHUB_ENV="" FERROTASK_GIT_SHA="$commit" bash "$self" package ferrotask v9.9.9 x86_64-unknown-linux-musl >/dev/null
    GITHUB_ENV="" FERROTASK_GIT_SHA="$commit" bash "$self" package ferrotask v9.9.9 aarch64-unknown-linux-musl >/dev/null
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
  (cd "$tmp/repo" && bash "$self" stage ferrotask in v9.9.9 >/dev/null) || {
    echo "self-test: staging both tarballs was refused" >&2
    failures=1
  }
  [[ -x "$tmp/repo/dist/linux_amd64/ferrotask" && -x "$tmp/repo/dist/linux_arm64/ferrotask" ]] || {
    echo "self-test: a platform binary was not staged" >&2
    failures=1
  }
  if (cd "$tmp/repo" && FERROTASK_GIT_SHA="$commit" bash "$self" package ferrotask v9.9.9 riscv64gc-unknown-linux-musl) >/dev/null 2>&1; then
    echo "self-test: packaging a target with no binary was accepted" >&2
    failures=1
  fi
  if (cd "$tmp/repo" && FERROTASK_GIT_SHA="$commit" bash "$self" package ferrotask 9.9.9 x86_64-unknown-linux-musl) >/dev/null 2>&1; then
    echo "self-test: a tag without its v was accepted" >&2
    failures=1
  fi
  if (cd "$tmp/repo" && GITHUB_ENV="" bash "$self" package ferrotask v9.9.9 x86_64-unknown-linux-musl) >/dev/null 2>&1; then
    echo "self-test: a binary packaged with no revision named was accepted" >&2
    failures=1
  fi
  if (cd "$tmp/repo" && GITHUB_ENV="" FERROTASK_GIT_SHA=fedcba9876543210fedcba9876543210fedcba98 bash "$self" package ferrotask v9.9.9 x86_64-unknown-linux-musl) >/dev/null 2>&1; then
    echo "self-test: a binary that does not carry the named revision was accepted" >&2
    failures=1
  fi
  # The console carries the revision as the server does, and stages beside
  # the server under its own name.
  printf '#!/bin/sh\necho console fixture\n' >"$tmp/repo/target/x86_64-unknown-linux-musl/release/ferrotask-console"
  chmod +x "$tmp/repo/target/x86_64-unknown-linux-musl/release/ferrotask-console"
  if (cd "$tmp/repo" && GITHUB_ENV="" FERROTASK_GIT_SHA="$commit" bash "$self" package ferrotask-console v9.9.9 x86_64-unknown-linux-musl) >/dev/null 2>&1; then
    echo "self-test: a console that does not carry the named revision was accepted" >&2
    failures=1
  fi
  if (cd "$tmp/repo" && GITHUB_ENV="" bash "$self" package ferrotask-console v9.9.9 x86_64-unknown-linux-musl) >/dev/null 2>&1; then
    echo "self-test: a console packaged with no revision named was accepted" >&2
    failures=1
  fi
  printf '#!/bin/sh\necho console fixture %s\n' "$commit" >"$tmp/repo/target/x86_64-unknown-linux-musl/release/ferrotask-console"
  cp "$tmp/repo/target/x86_64-unknown-linux-musl/release/ferrotask-console" "$tmp/repo/target/aarch64-unknown-linux-musl/release/ferrotask-console"
  chmod +x "$tmp/repo/target/"*/release/ferrotask-console
  if (cd "$tmp/repo" && GITHUB_ENV="" FERROTASK_GIT_SHA="$commit" bash "$self" package ferrotask-console v9.9.9 x86_64-unknown-linux-musl) >/dev/null 2>&1; then
    echo "self-test: a console without its page bundle was accepted" >&2
    failures=1
  fi
  mkdir -p "$tmp/repo/app/ferrotask-console/public/build" "$tmp/repo/app/ferrotask-console/resources/views"
  printf '{}\n' >"$tmp/repo/app/ferrotask-console/public/build/manifest.json"
  printf 'fixture\n' >"$tmp/repo/app/ferrotask-console/resources/views/app.html"
  (
    cd "$tmp/repo"
    GITHUB_ENV="" FERROTASK_GIT_SHA="$commit" bash "$self" package ferrotask-console v9.9.9 x86_64-unknown-linux-musl >/dev/null
    GITHUB_ENV="" FERROTASK_GIT_SHA="$commit" bash "$self" package ferrotask-console v9.9.9 aarch64-unknown-linux-musl >/dev/null
  ) || {
    echo "self-test: packaging the console was refused" >&2
    failures=1
  }
  if [[ "$(tar -tzf "$tmp/repo/ferrotask-console-v9.9.9-x86_64-unknown-linux-musl.tar.gz" | grep -v '/$' | sort | tr '\n' ' ')" != "LICENSE NOTICE README.md ferrotask-console public/build/manifest.json resources/views/app.html " ]]; then
    echo "self-test: the console tarball does not hold the binary, its bundle and its views" >&2
    failures=1
  fi
  mv "$tmp/repo/ferrotask-console-v9.9.9-x86_64-unknown-linux-musl.tar.gz" "$tmp/repo/in/amd64/"
  mv "$tmp/repo/ferrotask-console-v9.9.9-aarch64-unknown-linux-musl.tar.gz" "$tmp/repo/in/arm64/"
  (cd "$tmp/repo" && bash "$self" stage ferrotask-console in v9.9.9 >/dev/null) || {
    echo "self-test: staging the console tarballs was refused" >&2
    failures=1
  }
  [[ -x "$tmp/repo/dist/linux_amd64/ferrotask-console" && -x "$tmp/repo/dist/linux_arm64/ferrotask-console" ]] || {
    echo "self-test: a platform console binary was not staged" >&2
    failures=1
  }
  [[ -f "$tmp/repo/dist/console/linux_arm64/public/build/manifest.json" && -f "$tmp/repo/dist/console/linux_amd64/resources/views/app.html" ]] || {
    echo "self-test: the console's bundle and views were not staged" >&2
    failures=1
  }
  local status=0
  (cd "$tmp/repo" && bash "$self" package ferrotask-viewer v9.9.9 x86_64-unknown-linux-musl) >/dev/null 2>&1 || status=$?
  if [[ "$status" -ne 2 ]]; then
    echo "self-test: a binary the release does not ship was not a usage error (exit $status)" >&2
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
  build)
    [[ "$#" -eq 3 ]] || usage
    crate_dir "$2" >/dev/null
    build "$2" "$3"
    ;;
  package | sboms)
    [[ "$#" -eq 4 ]] || usage
    crate_dir "$2" >/dev/null
    valid_tag "$3"
    "$1" "$2" "$3" "$4"
    ;;
  stage)
    [[ "$#" -eq 4 ]] || usage
    crate_dir "$2" >/dev/null
    valid_tag "$4"
    stage "$2" "$3" "$4"
    ;;
  --self-test)
    [[ "$#" -eq 1 ]] || usage
    self_test
    ;;
  *) usage ;;
esac
