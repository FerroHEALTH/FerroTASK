#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# A sign-in and a sign-out at the quickstart's console, as a browser without
# script takes them. No specification governs this: our own design.
#
#   scripts/release/quickstart-sign-in.sh in  CONSOLE ISSUER PAGES REALM CA JAR
#   scripts/release/quickstart-sign-in.sh out CONSOLE ISSUER PAGES REALM CA JAR
#
# CONSOLE is the console's address, ISSUER FerroSMART's, PAGES that of
# FerroSMART's own console and REALM the Keycloak realm's, each with no
# closing slash. CA is the PEM bundle that verifies them and JAR the cookie
# file. `in` goes through the console's /login, FerroSMART, Keycloak's form as
# `operator` with the password of secrets/keycloak-operator-password,
# FerroSMART's consent page when it shows one, and the console's callback.
# `out` posts the console's Log out, confirms it on FerroSMART's page and at
# Keycloak, and ends on the console's own signed-out page. It needs curl and
# jq. After FerroSMART's scripts/idp/authorize.sh and operator-sign-in.sh.
set -euo pipefail

[[ "$#" -eq 7 && ("$1" == in || "$1" == out) ]] || {
  echo "usage: quickstart-sign-in.sh in|out CONSOLE ISSUER PAGES REALM CA JAR" >&2
  exit 2
}
console=$2 issuer=$3 pages=$4 realm=$5 ca=$6 jar=$7

failed() {
  echo "::error::the console's sign-$way failed: $1" >&2
  exit 1
}
way=$1
fetch() {
  curl -sS --cacert "$ca" -c "$jar" -b "$jar" "$@"
}
redirect() {
  fetch -o /dev/null -w '%{redirect_url}' "$@"
}
watch() {
  fetch -o /dev/null -w '%{http_code}' "$console/session"
}
# attribute PAGE TAG NAME: the attribute NAME of the first TAG in PAGE, or nothing.
attribute() {
  grep -oE "$2" <<< "$1" | head -1 | grep -oE "$3=\"[^\"]*\"" | head -1 |
    sed -E "s/^$3=\"//; s/\"$//; s/&amp;/\\&/g" || true
}

if [[ "$way" == out ]]; then
  # NOTE: laravel-rust 0.6 csrf.md: a same-origin post carries Sec-Fetch-Site.
  location="$(redirect -X POST -H 'Sec-Fetch-Site: same-origin' "$console/logout")"
  [[ "$location" == "$issuer/logout"* ]] || failed "the console sent the browser to ${location%%\?*}"
  # NOTE: OpenID Connect RP-Initiated Logout 1.0 §2: a provider asks the person to confirm.
  location="$(redirect "$location")"
  [[ "$location" == "$pages/interaction?challenge="* ]] || failed "FerroSMART sent the browser to ${location%%\?*}"
  page="$(fetch "$location")"
  form_token="$(attribute "$page" '<input[^>]*name="_token"[^>]*>' value)"
  challenge="$(attribute "$page" '<input[^>]*name="challenge"[^>]*>' value)"
  [[ -n "$form_token" && -n "$challenge" ]] || failed "FerroSMART showed no confirmation"
  location="$(redirect --data-urlencode "_token=$form_token" --data-urlencode "challenge=$challenge" \
    --data-urlencode decision=accept "$pages/interaction/logout")"
  [[ "$location" == "$issuer/"* ]] || failed "FerroSMART's page sent the browser to ${location%%\?*}"
  location="$(redirect "$location")"
  if [[ "$location" == "$realm/"* ]]; then
    page="$(fetch "$location")"
    action="$(attribute "$page" '<form[^>]*logout-confirm[^>]*>' action)"
    code="$(attribute "$page" '<input[^>]*name="session_code"[^>]*>' value)"
    [[ -n "$action" && -n "$code" ]] || failed "Keycloak showed no confirmation"
    # Keycloak writes this form's address without its origin.
    [[ "$action" == /* ]] && action="${realm%/realms/*}$action"
    location="$(redirect --data-urlencode "session_code=$code" --data-urlencode confirmLogout=Logout "$action")"
    [[ "$location" == "$issuer/logout/return"* ]] || failed "Keycloak sent the browser to ${location%%\?*}"
    location="$(redirect "$location")"
  fi
  [[ "$location" == "$console/signed-out"* ]] || failed "Log out ended at ${location%%\?*}"
  status="$(watch)"
  [[ "$status" == 401 ]] || failed "the session watch answered $status after Log out"
  echo "the operator signed out and came back to the console"
  exit 0
fi

status="$(watch)"
[[ "$status" == 401 ]] || failed "the session watch answered $status before the sign-in"
location="$(redirect "$console/login")"
[[ "$location" == "$issuer/authorize"* ]] || failed "the console sent the browser to ${location%%\?*}"
location="$(redirect "$location")"
[[ "$location" == "$realm/"* ]] || failed "FerroSMART sent the browser to ${location%%\?*}"
page="$(fetch "$location")"
action="$(attribute "$page" '<form[^>]*id="kc-form-login"[^>]*>' action)"
[[ -n "$action" ]] || failed "Keycloak showed no login form"
location="$(redirect --data-urlencode username=operator \
  --data-urlencode password@secrets/keycloak-operator-password "$action")"
[[ "$location" == "$issuer/callback"* ]] || failed "Keycloak sent the browser to ${location%%\?*}"
location="$(redirect "$location")"
if [[ "$location" == "$issuer/consent"* ]]; then
  location="$(redirect "$location")"
fi
if [[ "$location" == "$pages/interaction?challenge="* ]]; then
  page="$(fetch "$location")"
  form_token="$(attribute "$page" '<input[^>]*name="_token"[^>]*>' value)"
  [[ -n "$form_token" ]] || failed "FerroSMART's consent page has no form token"
  # NOTE: Inertia protocol, The initial page visit: the page object is the JSON of the root view's data-page element.
  props="$(sed -n 's#.*<script data-page="app" type="application/json">\(.*\)</script><div[^>]* id="app">.*#\1#p' <<< "$page")"
  [[ "$(jq -r .component <<< "$props")" == Auth/Consent ]] || failed "FerroSMART showed another page than its consent"
  approve=(--data-urlencode "_token=$form_token" --data-urlencode decision=accept
    --data-urlencode "challenge=$(jq -r .props.consent.challenge <<< "$props")")
  if jq -e .props.consent.asksConsent <<< "$props" > /dev/null; then
    approve+=(--data-urlencode decides=1)
    while IFS= read -r offered; do
      approve+=(--data-urlencode "scope[]=$offered")
    done < <(jq -r '.props.consent.scopes[].scope' <<< "$props")
  fi
  location="$(redirect "${approve[@]}" "$pages/interaction/consent")"
  [[ "$location" == "$issuer/interaction/return"* ]] || failed "FerroSMART's page sent the browser to ${location%%\?*}"
  location="$(redirect "$location")"
fi
[[ "$location" == "$console/auth/callback"* ]] || failed "FerroSMART sent the browser to ${location%%\?*}"
location="$(redirect "$location")"
[[ -n "$location" ]] || failed "the console's callback did not redirect"
status="$(watch)"
[[ "$status" == 200 ]] || failed "the session watch answered $status after the sign-in"
echo "the console signed in operator through FerroSMART and Keycloak"
