#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Reruns the published-image vulnerability scan locally, the same scan
# image-scan.yml runs on Mondays, in the same configuration: trivy over
# `trivy.yaml` (HIGH/CRITICAL floor, ignore-unfixed, `.trivyignore.yaml`) with
# every OpenVEX document under security/vex/ applied.
#
# Two modes:
#
#   scripts/security/scan-images.sh
#       scan every PUBLISHED image at ghcr.io, the server's and the
#       console's (tag $SCAN_TAG, default `latest`), both platform variants
#       each, because the published index is dual-arch and trivy reads one
#       variant per invocation. An image no release has published at that
#       tag is named and skipped, as the scheduled lane skips it.
#
#   scripts/security/scan-images.sh --candidate IMAGE [IMAGE...]
#       scan locally built or explicitly named image refs instead, the fix
#       loop for a finding: rebuild, scan the candidate, merge only at 0.
#       A local candidate is single-platform (whatever the builder produced).
#
# Exit status: non-zero when any scanned image carries a fixable HIGH/CRITICAL
# finding the adjudications do not cover, the same verdict the scheduled lane
# reaches (security/vex/README.md); 2 on a usage error, a missing tool or a
# registry answer that does not say whether an image is published.
set -euo pipefail
cd "$(dirname "$0")/../.."

command -v trivy >/dev/null || { echo "trivy is required (brew install trivy)" >&2; exit 2; }
command -v jq >/dev/null || { echo "jq is required" >&2; exit 2; }

SCAN_TAG=${SCAN_TAG:-latest}
OWNER=${OWNER:-ferrohealth}

out_dir=$(mktemp -d)
trap 'rm -r -- "$out_dir"' EXIT

# Whether ghcr.io/$OWNER/$1 is published at $SCAN_TAG, read from the registry
# API anonymously (the OCI Distribution Specification, "Checking if content
# exists in the registry"). GHCR denies an anonymous pull token for a
# repository no release has pushed yet, and a pushed repository answers 404
# for a tag it does not hold; both are "not published". Any other answer is
# an error, so an outage never passes as an image to skip.
published() {
  local image="$1" token status accept
  accept='application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json'
  status=$(curl -sS -o "$out_dir/token.json" -w '%{http_code}' \
    "https://ghcr.io/token?scope=repository:${OWNER}/${image}:pull") || exit 2
  if [[ "$status" == 403 ]] && jq -e '.errors[]? | select(.code == "DENIED")' "$out_dir/token.json" >/dev/null; then
    return 1
  fi
  [[ "$status" == 200 ]] || { echo "ghcr.io answered ${status} for a pull token of ${image}" >&2; exit 2; }
  token=$(jq -r '.token // empty' "$out_dir/token.json")
  [[ -n "$token" ]] || { echo "ghcr.io issued no pull token for ${image}" >&2; exit 2; }
  status=$(curl -sS -o /dev/null -w '%{http_code}' -I -H "Authorization: Bearer ${token}" -H "Accept: ${accept}" \
    "https://ghcr.io/v2/${OWNER}/${image}/manifests/${SCAN_TAG}") || exit 2
  case "$status" in
    200) return 0 ;;
    404) return 1 ;;
    *) echo "ghcr.io answered ${status} for ${image}:${SCAN_TAG}" >&2; exit 2 ;;
  esac
}

# Each entry is "ref|platform"; an empty platform scans the ref as built.
targets=()
if [[ "${1:-}" = "--candidate" ]]; then
  shift
  [[ $# -ge 1 ]] || { echo "--candidate needs at least one image ref" >&2; exit 2; }
  for ref in "$@"; do
    targets+=("${ref}|")
  done
elif [[ $# -gt 0 ]]; then
  echo "unknown argument: $1 (only --candidate IMAGE... is accepted)" >&2
  exit 2
else
  command -v curl >/dev/null || { echo "curl is required" >&2; exit 2; }
  for image in ferrotask ferrotask-console; do
    if ! published "$image"; then
      echo "notice: ghcr.io/${OWNER}/${image}:${SCAN_TAG} is not published yet; skipped"
      continue
    fi
    for platform in linux/amd64 linux/arm64; do
      targets+=("ghcr.io/${OWNER}/${image}:${SCAN_TAG}|${platform}")
    done
  done
fi

# Every VEX document, exactly as the scheduled lane passes them.
vex_args=()
for doc in security/vex/*.json; do
  [[ -e "$doc" ]] || continue
  vex_args+=(--vex "$doc")
done

total=0
for target in ${targets[@]+"${targets[@]}"}; do
  ref=${target%|*}
  platform=${target##*|}
  platform_args=()
  [[ -n "$platform" ]] && platform_args=(--platform "$platform")
  safe=$(printf '%s' "${ref}_${platform}" | tr '/:@' '___')
  report="$out_dir/${safe}.json"
  echo "── scanning ${ref} ${platform:-(as built)}"
  trivy image --skip-version-check --config trivy.yaml --scanners vuln \
    ${platform_args[@]+"${platform_args[@]}"} ${vex_args[@]+"${vex_args[@]}"} \
    -f json -o "$report" "$ref"
  count=$(jq '[.Results[]?.Vulnerabilities // [] | .[]] | length' "$report")
  if [[ "$count" -gt 0 ]]; then
    jq -r '.Results[]? | .Target as $t | (.Vulnerabilities // [])[]
           | "  \($t) | \(.PkgName) \(.InstalledVersion) \(.VulnerabilityID) \(.Severity) -> \(.FixedVersion)"' \
      "$report"
  fi
  echo "   findings: ${count}"
  total=$((total + count))
done

echo "total fixable HIGH/CRITICAL findings: ${total}"
[[ "$total" -eq 0 ]]
