#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# The corpus isolation guard: no vendored corpus under docs/specs/ is
# reachable from the server binary's build (owner decision 7: examples are
# for development, tests and demonstration only, and the server binary
# carries none; docs/architecture.md section 14). No specification governs
# this: our own design.
#
# It refuses, among the tracked files:
#
#   build input   a Rust source, a build script, a Cargo manifest or a Cargo
#                 configuration that names docs/specs, outside a test-only
#                 path (a tests/ or benches/ directory, or a testkit crate);
#   image         a Dockerfile or Containerfile that names docs/specs;
#   context       a Dockerfile or Containerfile that copies its whole build
#                 context while .dockerignore does not exclude docs/specs.
#
# Usage:
#   scripts/checks/corpus-isolation.sh [--root DIR]   check this repository, or DIR
#   scripts/checks/corpus-isolation.sh --self-test    prove each refusal and pass
#
# Exit 0 when no corpus is reachable, 1 naming each file that reaches one,
# 2 on a usage error.
set -euo pipefail
self="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
# shellcheck source=scripts/lib/guard-args.sh
. "$(dirname "$self")/../lib/guard-args.sh"
root="$(dirname "$self")/../.."

readonly GRAMMAR="[--root DIR] | --self-test"

# Lists every refusal of the checkout at $1, one `file: reason` per line.
scan() {
  local tree="$1" file
  while IFS= read -r file; do
    case "$file" in
      tests/* | */tests/* | benches/* | */benches/* | *testkit*/*) continue ;;
      *.rs | */Cargo.toml | Cargo.toml | */.cargo/config.toml | .cargo/config.toml | */.cargo/config | .cargo/config) ;;
      *) continue ;;
    esac
    if grep -qF 'docs/specs' "$tree/$file"; then
      echo "$file: a build input of the server names docs/specs"
    fi
  done < <(git -C "$tree" ls-files)
  while IFS= read -r file; do
    if grep -qF 'docs/specs' "$tree/$file"; then
      echo "$file: an image recipe names docs/specs"
    fi
    if grep -qiE '^[[:space:]]*(COPY|ADD)([[:space:]]+--[^[:space:]]+)*[[:space:]]+\.[[:space:]]' "$tree/$file" &&
      ! grep -qE '^/?docs/specs/?(\*\*)?[[:space:]]*$' "$tree/.dockerignore" 2> /dev/null; then
      echo "$file: copies its whole build context and .dockerignore does not exclude docs/specs"
    fi
  done < <(git -C "$tree" ls-files -- '*Dockerfile*' '*Containerfile*' '*.dockerfile')
}

check() {
  local tree="$1" found
  found="$(scan "$tree")"
  if [[ -n "$found" ]]; then
    echo "corpus-isolation: a vendored corpus is reachable from the server's build:" >&2
    printf '%s\n' "$found" | sed 's/^/  /' >&2
    echo "only tests, benches and the testkit read docs/specs/ (docs/architecture.md section 14)." >&2
    return 1
  fi
  echo "corpus-isolation: OK, no corpus under docs/specs/ is reachable from the server's build."
}

self_test() {
  local work tree failed=0
  work="$(mktemp -d)"
  tree="$work/repo"
  git init -q "$tree"
  mkdir -p "$tree/docs/specs/corpus" "$tree/crates/ferrotask-server/src" "$tree/crates/ferrotask-server/tests" "$tree/crates/ferrotask-testkit/src" "$tree/docker"
  printf 'upstream\n' > "$tree/docs/specs/corpus/case.json"
  printf 'fn main() {}\n' > "$tree/crates/ferrotask-server/src/main.rs"
  printf 'const C: &str = include_str!("../../../docs/specs/corpus/case.json");\n' > "$tree/crates/ferrotask-server/tests/corpus.rs"
  printf 'const C: &str = "docs/specs/corpus";\n' > "$tree/crates/ferrotask-testkit/src/lib.rs"
  printf 'FROM scratch\nCOPY dist/ferrotask /ferrotask\n' > "$tree/docker/Dockerfile"
  git -C "$tree" add -A
  # expect WANT NAME: the guard over the fixture exits WANT.
  expect() {
    local want="$1" name="$2" status=0
    git -C "$tree" add -A
    check "$tree" > /dev/null 2>&1 || status=$?
    if [[ "$status" -ne "$want" ]]; then
      echo "corpus-isolation: self-test failed: $name exited $status, wanted $want." >&2
      failed=1
    fi
  }
  expect 0 "a server that reads no corpus, beside a test and a testkit that do"
  printf 'const C: &[u8] = include_bytes!("../../../docs/specs/corpus/case.json");\n' >> "$tree/crates/ferrotask-server/src/main.rs"
  expect 1 "a server source that includes a corpus file"
  printf 'fn main() {}\n' > "$tree/crates/ferrotask-server/src/main.rs"
  printf '[package]\ninclude = ["../../docs/specs/**"]\n' > "$tree/crates/ferrotask-server/Cargo.toml"
  expect 1 "a server manifest that packages a corpus"
  printf '[package]\nname = "ferrotask-server"\n' > "$tree/crates/ferrotask-server/Cargo.toml"
  expect 0 "a server manifest that names no corpus"
  printf 'COPY docs/specs /specs\n' >> "$tree/docker/Dockerfile"
  expect 1 "an image recipe that copies a corpus"
  printf 'FROM scratch\nCOPY . /src\n' > "$tree/docker/Dockerfile"
  expect 1 "an image recipe that copies the whole context with no .dockerignore"
  printf 'target\ndocs/specs\n' > "$tree/.dockerignore"
  expect 0 "an image recipe that copies the whole context with docs/specs ignored"
  rm -rf "$work"
  [[ "$failed" -eq 0 ]] || exit 1
  echo "corpus-isolation: self-test OK."
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --self-test)
      self_test
      exit 0
      ;;
    --root)
      [[ $# -ge 2 ]] || guard_usage "$GRAMMAR"
      root="$2"
      shift 2
      ;;
    *) guard_usage "$GRAMMAR" ;;
  esac
done
check "$root"
