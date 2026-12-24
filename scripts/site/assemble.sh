#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
#
# assemble.sh: put https://ferrotask.eu/ together in one directory, as GitHub
# Pages serves it. No specification governs this: our own design, the
# FerroHEALTH family's.
#
#   scripts/site/assemble.sh OUT
#
# The pages are drawn with @ferrohealth/site, the package website/package.json
# pins and its lock file holds to a checksum. Install it first:
#
#   npm ci --prefix website --ignore-scripts
#
#   * The newest published release is read again into website/site/figures.json.
#     The committed file holds a real one, so an assembly without a network or a
#     token makes a true page that is as old as the checkout. FERRO_OFFLINE=1
#     leaves the file as it is.
#   * The figures of the page are the badges under conformance/badges/, which
#     scripts/checks/conformance.sh holds to the records they are drawn from.
#   * The sitemap names each page a visitor may look for.
#
# The package then checks the result: no script, nothing from another host, no
# link inside the site that leads nowhere, and every address of
# website/site/addresses.txt answers. Exit 0 when the site holds, 1 when a step
# or the check fails, 2 on a usage error.
set -euo pipefail

[[ "$#" -eq 1 && -n "$1" ]] || {
  echo "usage: $0 OUT" >&2
  exit 2
}
mkdir -p "$1"
out="$(cd "$1" && pwd)"
cd "$(dirname "$0")/../.."

readonly SITE=website/site
readonly TOOL=website/node_modules/.bin/ferrohealth-site

if [[ ! -x "$TOOL" ]]; then
  echo "assemble: run 'npm ci --prefix website --ignore-scripts' first" >&2
  exit 1
fi
if [[ -n "$(ls -A "$out")" ]]; then
  echo "assemble: $out is not empty" >&2
  exit 1
fi

[[ "${FERRO_OFFLINE:-}" == 1 ]] || "$TOOL" figures "$SITE"
"$TOOL" build "$SITE" "$out"

mkdir -p "$out/assets/brand"
cp assets/brand/favicon.svg assets/brand/ferrotask-icon-dark.svg "$out/assets/brand/"
# A browser asks for this address whatever a page names.
cp assets/brand/favicon.ico "$out/favicon.ico"

# The date is that of the commit the site is built from.
lastmod="$(git log -1 --format=%cs)"
{
  printf '<?xml version="1.0" encoding="UTF-8"?>\n'
  printf '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n'
  while IFS= read -r page; do
    printf '  <url><loc>https://ferrotask.eu/%s</loc><lastmod>%s</lastmod></url>\n' \
      "${page%index.html}" "$lastmod"
  done < <(cd "$out" && find . -name '*.html' ! -name 404.html | sed 's|^\./||' | LC_ALL=C sort)
  printf '</urlset>\n'
} > "$out/sitemap.xml"

"$TOOL" check "$SITE" "$out"
