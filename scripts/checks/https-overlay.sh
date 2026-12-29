#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# The HTTPS overlay of the quickstart, checked end to end. No specification
# governs this: our own design.
#
#   scripts/checks/https-overlay.sh
#
# It runs in the release rehearsal after the plain quickstart is down, over
# the same images and secrets/ files. It registers the clients at their https
# addresses, starts compose.yaml with compose.caddy.yaml on localhost, and
# checks what docs/https.md promises: the console and the API answer over
# HTTPS, an EHR launch reaches FerroSMART, the plain ports are closed, http
# goes on to https, an operator signs in and out, the console's cookies are
# Secure, a refused form goes back to its own page over https, and no log
# names an address. It needs docker with compose, curl and jq, and ports 80
# and 443 free.
set -euo pipefail
cd "$(dirname "$0")/../.."

compose=(docker compose -f compose.yaml -f compose.caddy.yaml --profile family)
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail() {
  "${compose[@]}" ps --all >&2 || true
  "${compose[@]}" logs --no-color --tail 200 >&2 || true
  echo "::error::https overlay: $*" >&2
  exit 1
}

"${compose[@]}" config --quiet
jq '.resources[0] = "https://localhost/"' secrets/ferrotask-service-client > "$work/client.json"
cat "$work/client.json" > secrets/ferrotask-service-client
"${compose[@]}" run --rm -T ferrosmart-client > /dev/null || fail "the clients were not registered"
"${compose[@]}" run --rm -T ferrosmart-client client secret ferrotask-console \
  > "$work/secret" || fail "the console got no secret"
cat "$work/secret" > secrets/ferrotask-console-client-secret
"${compose[@]}" up --wait --wait-timeout 300 || fail "the stack did not come up"
for grant in "--operation read_change_feed --element reader=ferrotask" "--operation query_system_wide"; do
  # shellcheck disable=SC2086 # the grant's options are words of their own
  "${compose[@]}" run --rm -T ferroehr-grant party-binding grant --issuer https://localhost/smart \
    --client-id ferrotask $grant || fail "the CDR refused a grant of the server's service identity"
done
"${compose[@]}" cp caddy:/data/caddy/pki/authorities/local/root.crt "$work/root.crt" > /dev/null
export CURL_CA_BUNDLE="$work/root.crt"

curl -fsS -o /dev/null https://localhost/up || fail "the console does not answer"
status="$(curl -sS -o /dev/null -w '%{http_code}' https://localhost/ferrotask/rest/openehr/v1/setting)"
[[ "$status" == 401 ]] || fail "the REST API answered $status to a caller without a token"
curl -fsS https://localhost/smart/.well-known/smart-configuration |
  jq -e '.jwks_uri | startswith("https://localhost/smart/")' > /dev/null || fail "FerroSMART names another address"
curl -fsS --retry 10 --retry-delay 2 https://localhost/.well-known/smart-configuration |
  jq -e '.token_endpoint == "https://localhost/smart/token"' > /dev/null ||
  fail "the server's SMART configuration does not name FerroSMART"
# NOTE: SMART App Launch 2.2.0, App Launch: an EHR opens the app with `iss` and `launch`, and the app's authorization request echoes `launch`.
location="$(curl -sS -o /dev/null -w '%{redirect_url}' --get --data-urlencode iss=https://localhost/ \
  --data-urlencode launch=rehearsed-launch https://localhost/launch)"
[[ "$location" == "https://localhost/smart/authorize?"* && "$location" == *"launch=rehearsed-launch"* ]] ||
  fail "an EHR launch went to '${location%%\?*}'"
echo "OK: an EHR launch reaches FerroSMART's authorization request"
echo "OK: the console, the API and FerroSMART answer over HTTPS"

for closed in 3000 8080 8081 8082 8083 8085 8180; do
  status=0
  curl -s -o /dev/null --max-time 5 "http://localhost:$closed/" || status=$?
  # NOTE: curl's manual, EXIT CODES: 7, "Failed to connect to host".
  [[ "$status" -eq 7 ]] || fail "port $closed is open beside Caddy (curl exit $status)"
done
[[ "$(curl -sS -o /dev/null -w '%{redirect_url}' http://localhost/help)" == https://localhost/help ]] ||
  fail "Caddy does not send http to https"
if curl -sS https://localhost/health/readiness | jq -e . > /dev/null 2>&1; then
  fail "the server's health route is reachable through Caddy"
fi
echo "OK: no plain port is open, http goes on to https, and the health routes stay inside"

[[ "$("${compose[@]}" exec -T caddy id -u)" == 65532 ]] || fail "Caddy does not run as an ordinary user"

jar="$work/cookies"
sign() {
  bash scripts/release/quickstart-sign-in.sh "$1" https://localhost https://localhost/smart \
    https://localhost:8443 https://localhost/realms/ferrotask "$CURL_CA_BUNDLE" "$jar"
}
sign in || fail "the operator did not sign in"
curl -sS -b "$jar" -D "$work/headers" -o "$work/page" https://localhost/preferences
grep -qF '"component":"Preferences"' "$work/page" || fail "the signed-in page is not the operator's"
# NOTE: curl's manual, the Netscape cookie file: the fourth field is TRUE for a Secure cookie.
insecure="$(awk -F '\t' '$6 ~ /ferrotask|ferrosmart|laravel|XSRF/ && $4 != "TRUE" { print $6 }' "$jar")"
[[ -z "$insecure" ]] || fail "a cookie of a console is not Secure: $insecure"
echo "OK: the operator signs in over HTTPS, and the consoles' cookies are Secure"

back="$(curl -sS -b "$jar" -o /dev/null -w '%{redirect_url}' -X PUT \
  -H 'Sec-Fetch-Site: same-origin' -H 'X-Inertia: true' -H 'Content-Type: application/json' \
  -H 'Referer: https://localhost/preferences' -d '{"density":"invented"}' \
  'https://localhost/preferences?overlay-check=named-in-the-address')"
[[ "$back" == https://localhost/preferences ]] || fail "a refused form went to '$back'"
echo "OK: a refused form goes back to its own page over HTTPS"

sign out || fail "the operator did not sign out"

for service in caddy console ferrotask ferrosmart-console; do
  "${compose[@]}" logs --no-color --no-log-prefix "$service" > "$work/log" 2>&1
  if grep -qE 'named-in-the-address|[?&](code|state)=' "$work/log"; then
    fail "the log of $service names an address"
  fi
done
echo "OK: no log names an address"
"${compose[@]}" down --volumes
echo "https overlay: OK"
