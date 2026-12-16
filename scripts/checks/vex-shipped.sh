#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# The shipped-binary gate for `component_not_present`: a VEX statement that
# says an affected crate is absent from a product is refused while
# `cargo tree -p <product> -e normal,build` finds the crate in it (no
# specification governs this: our own design).
#
# `vex-reachability.sh` compares each statement's path claim against the
# widest graph, dev-dependencies included, so a crate a product reaches only
# through a test crate is a correct claim there. What it cannot see is which
# of those paths a released binary links. A statement once said the server
# did not link `rsa`, and the server named `pgp` as a normal dependency.
#
# A statement's products of the form `pkg:cargo/<name>` name the workspace
# members whose binaries ship; the affected package is the `package` of its
# reachability block. The graph is every feature and every target with the
# normal and build edges, the widest build of the binary a consumer can make.
#
# Usage:
#   scripts/checks/vex-shipped.sh              check the published document
#   scripts/checks/vex-shipped.sh --self-test  prove each refusal and pass
# VEX_DIR moves the VEX directory (default security/vex) and
# VEX_REACHABILITY_KEY names the extension key (default ferrotask:reachability).
# Exit 1 naming each false statement, 2 on a usage error, 0 otherwise.
set -euo pipefail

# shellcheck source=scripts/lib/guard-args.sh
. "$(dirname "$0")/../lib/guard-args.sh"
readonly GRAMMAR="[--self-test]"
guard_known_flags "$GRAMMAR" "--self-test" "$@"
[[ "$#" -le 1 ]] || guard_usage "$GRAMMAR"
[[ "$#" -eq 0 || "$1" == "--self-test" ]] || guard_usage "$GRAMMAR"
cd "$(dirname "$0")/../.."

# check: reads the document and reports each false `component_not_present`.
check() {
  local doc key statement id package products product tree fail=0 judged=0 net tool
  for tool in cargo jq; do
    command -v "$tool" > /dev/null || { echo "vex-shipped: $tool is required" >&2; return 1; }
  done
  doc="${VEX_DIR:-security/vex}/rust-advisories.openvex.json"
  key="${VEX_REACHABILITY_KEY:-ferrotask:reachability}"
  [[ -f "$doc" ]] || {
    echo "vex-shipped: $doc does not exist: run scripts/security/vex-generate.sh" >&2
    return 1
  }
  jq -e '.statements | type == "array"' "$doc" > /dev/null || {
    echo "vex-shipped: $doc declares no statements array, so nothing would be checked" >&2
    return 1
  }
  # Offline when the local registry cache allows it, online otherwise; the
  # committed lock file either way.
  net="--locked"
  if cargo tree --workspace --depth 0 --locked --offline > /dev/null 2>&1; then
    net="--locked --offline"
  fi
  while IFS= read -r statement; do
    [[ -n "$statement" ]] || continue
    id="$(jq -r '.vulnerability.name // "<no id>"' <<< "$statement")"
    package="$(jq -r --arg k "$key" '.[$k].package // ""' <<< "$statement")"
    if [[ -z "$package" ]]; then
      echo "vex-shipped: $id: no '$key' package names the crate it judges absent" >&2
      fail=1
      continue
    fi
    products="$(jq -r '.products[]?."@id" | select(startswith("pkg:cargo/")) | ltrimstr("pkg:cargo/")' <<< "$statement")"
    if [[ -z "$products" ]]; then
      echo "vex-shipped: $id: judges $package absent and names no pkg:cargo product to hold that against" >&2
      fail=1
      continue
    fi
    judged=$((judged + 1))
    while IFS= read -r product; do
      [[ -n "$product" ]] || continue
      # shellcheck disable=SC2086 # $net is two flags or one, split on purpose
      if ! tree="$(cargo tree -p "$product" --all-features --target all -e normal,build \
          --invert "$package" --prefix none --format '{p}' $net 2> /dev/null)"; then
        echo "vex-shipped: $id: cargo tree over $product failed:" >&2
        # shellcheck disable=SC2086 # as above
        cargo tree -p "$product" --all-features --target all -e normal,build \
          --invert "$package" $net 2>&1 | sed "s/^/    /" >&2 || true
        fail=1
        continue
      fi
      if [[ -n "$tree" ]]; then
        echo "vex-shipped: $id says $package is not present, and the shipped binary of $product links it:" >&2
        printf '%s\n' "$tree" | sed 's/^/    /' >&2
        fail=1
      fi
    done <<< "$products"
  done < <(jq -c '.statements[] | select(.justification == "component_not_present")' "$doc")
  if [[ "$fail" -ne 0 ]]; then
    echo >&2
    echo "A component_not_present statement for a crate the binary links is a false" >&2
    echo "claim to every reader of the document. Judge the advisory again in" >&2
    echo "security/vex/rust-advisories.toml and regenerate:" >&2
    echo "  bash scripts/security/vex-generate.sh" >&2
    return 1
  fi
  echo "ok: $judged component_not_present statements, no shipped binary links its crate"
}

# The self-test runs check over fixture documents with a stub cargo whose
# graph is a list of "<product> <package>" pairs.
self_test() {
  local work failed=0 n=0
  work="$(mktemp -d)"
  # shellcheck disable=SC2064 # expand $work now: the local is gone at EXIT.
  trap "rm -rf '$work'" EXIT
  mkdir -p "$work/bin"
  cat > "$work/bin/cargo" << 'STUB'
#!/usr/bin/env bash
set -euo pipefail
[[ "${1:-}" == "tree" ]] || exit 0
product='' package=''
while [[ "$#" -gt 0 ]]; do
  case "$1" in
    -p) product="$2"; shift ;;
    --invert) package="$2"; shift ;;
    *) ;;
  esac
  shift
done
[[ -n "$product" ]] || exit 0
[[ "$product" != "broken" ]] || { echo "error: no such package" >&2; exit 101; }
if grep -qx "$product $package" "$VEX_SHIPPED_GRAPH"; then
  printf '%s v1.0.0\nsome-carrier v1.0.0\n%s v0.0.0\n' "${package%@*}" "$product"
else
  echo "warning: nothing to print." >&2
fi
STUB
  chmod +x "$work/bin/cargo"
  printf 'ferrotask-server rsa@0.9.10\n' > "$work/graph"

  # statement JUSTIFICATION PACKAGE PRODUCT...: one statement as JSON.
  statement() {
    local justification="$1" package="$2" products
    shift 2
    products="$(printf '%s\n' "$@" | jq -R '{"@id": .}' | jq -s -c '.')"
    jq -n -c --arg j "$justification" --arg p "$package" --argjson products "$products" \
      '{vulnerability: {name: "RUSTSEC-0000-0001"}, products: $products,
        status: "not_affected", justification: $j,
        "ferrotask:reachability": {package: $p, direct_dependents: [], workspace_roots: []}}'
  }
  # expect WANT LABEL NEEDLE STATEMENTS: check over the document exits WANT,
  # and a failure names NEEDLE.
  expect() {
    local want="$1" label="$2" needle="$3" statements="$4" status=0
    n=$((n + 1))
    mkdir -p "$work/case-$n"
    jq -n --argjson s "$statements" '{statements: $s}' > "$work/case-$n/rust-advisories.openvex.json"
    PATH="$work/bin:$PATH" VEX_DIR="$work/case-$n" VEX_SHIPPED_GRAPH="$work/graph" \
      check > "$work/out" 2>&1 || status=$?
    if [[ "$status" -ne "$want" ]]; then
      echo "vex-shipped: self-test failed: $label exited $status, wanted $want." >&2
      sed 's/^/    /' "$work/out" >&2
      failed=1
    elif [[ -n "$needle" ]] && ! grep -qF -- "$needle" "$work/out"; then
      echo "vex-shipped: self-test failed: $label does not name '$needle'." >&2
      failed=1
    fi
  }
  local absent present other oci_only broken no_package
  absent="$(statement component_not_present astral-tokio-tar pkg:cargo/ferrotask-server pkg:oci/ferrotask)"
  present="$(statement component_not_present rsa@0.9.10 pkg:cargo/ferrotask-server pkg:oci/ferrotask)"
  other="$(statement vulnerable_code_not_in_execute_path rsa@0.9.10 pkg:cargo/ferrotask-server)"
  oci_only="$(statement component_not_present astral-tokio-tar pkg:oci/ferrotask)"
  broken="$(statement component_not_present astral-tokio-tar pkg:cargo/broken)"
  no_package="$(jq -c '.["ferrotask:reachability"].package = ""' <<< "$absent")"

  expect 0 'a crate the binary does not link' '' "[$absent]"
  expect 1 'a crate the binary links' 'rsa@0.9.10 is not present' "[$present]"
  expect 1 'a linked crate beside an absent one' 'ferrotask-server links it' "[$absent,$present]"
  expect 0 'another justification over a linked crate' '' "[$other]"
  expect 1 'no pkg:cargo product' 'names no pkg:cargo product' "[$oci_only]"
  expect 1 'a cargo tree that fails' 'cargo tree over broken failed' "[$broken]"
  expect 1 'no reachability package' "no 'ferrotask:reachability' package" "[$no_package]"
  expect 0 'no statement' '' '[]'

  n=$((n + 1))
  mkdir -p "$work/case-$n"
  printf '{}\n' > "$work/case-$n/rust-advisories.openvex.json"
  if PATH="$work/bin:$PATH" VEX_DIR="$work/case-$n" check > /dev/null 2>&1; then
    echo "vex-shipped: self-test failed: a document with no statements array passed." >&2
    failed=1
  fi

  n=$((n + 1))
  local status=0
  bash "$0" --unknown > /dev/null 2>&1 || status=$?
  if [[ "$status" -ne 2 ]]; then
    echo "vex-shipped: self-test failed: an unknown flag exited $status, wanted 2." >&2
    failed=1
  fi

  if [[ "$failed" -ne 0 ]]; then
    echo "vex-shipped --self-test: FAILED" >&2
    exit 1
  fi
  echo "vex-shipped: self-test OK ($n cases)."
}

if [[ "${1:-}" == "--self-test" ]]; then
  self_test
else
  check
fi
