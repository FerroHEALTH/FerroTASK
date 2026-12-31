#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Makes the secret files of the quickstart into ./secrets, beside the
# compose.yaml it is run next to: the passwords and URLs of the databases, the
# keys of the server, the console and FerroSMART, the passwords of the two
# invented administrators, and the documents that register the console and the
# server at FerroSMART. Every release attaches it beside compose.yaml.
#
#   bash secrets.sh             for http://localhost, as compose.yaml runs
#   bash secrets.sh --https     for compose.caddy.yaml, at https://FERROTASK_HOST,
#                               by default https://localhost
#   bash secrets.sh --self-test prove that a public key is read whole
#
# A file that exists is kept, so a second run changes no password and no key.
# The two documents hold no secret and are written again, since they name the
# addresses. Each file is readable by every user, for the containers' own
# users, and the directory's mode 0700 keeps them private on your machine. This
# is a local example, never a deployment: docs/deployment.md says what one
# needs. It needs openssl and docker, whose images compose.yaml pins make the
# keys an older openssl cannot. No specification governs this script: our own
# design, in the shape of FerroEHR's docker/ferrosmart/secrets.sh.
set -euo pipefail

fail() {
  echo "secrets.sh: $*" >&2
  exit 1
}

b64url() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }

# The `pub` of an AKP key (RFC 9964 §3) whose ML-DSA-65 SubjectPublicKeyInfo
# stdin holds as DER: its last 1952 octets (RFC 9881 §4). Fails when it holds
# fewer, so a document never carries part of a key.
public_of() {
  local key size
  key="$(mktemp)"
  tail -c 1952 > "$key"
  size="$(wc -c < "$key" | tr -d ' ')"
  b64url < "$key"
  unlink "$key"
  [[ "$size" -eq 1952 ]]
}

self_test() {
  local whole short
  whole="$(head -c 1974 /dev/zero | public_of)" || fail "self-test: a whole key is refused"
  [[ "${#whole}" -eq 2603 ]] || fail "self-test: a key of 1952 octets reads as ${#whole} characters"
  if short="$(head -c 1951 /dev/zero | public_of)"; then
    fail "self-test: a key cut short is read as ${#short} characters"
  fi
  echo "secrets.sh: self-test OK (a whole key is read, a short one is refused)."
}

server=http://localhost:8080 console=http://localhost:3000
case "${1-}" in
  "") ;;
  --https)
    server="https://${FERROTASK_HOST:-localhost}"
    console="$server"
    ;;
  --self-test)
    self_test
    exit
    ;;
  *) fail "usage: secrets.sh [--https | --self-test]" ;;
esac

[[ -f compose.yaml ]] || fail "no compose.yaml here; download it beside this script"

# image SERVICE: the image compose.yaml names for SERVICE, FERROTASK_VERSION or
# the file's own version in its tag.
image() {
  local named
  named="$(awk -v service="  $1:" '
    $0 == service { found = 1; next }
    found && /^  [^ ]/ { exit }
    found && $1 == "image:" { print $2; exit }' compose.yaml)"
  [[ -n "$named" ]] || fail "compose.yaml names no image for $1"
  if [[ "$named" =~ ^(.*)\$\{FERROTASK_VERSION:-([^}]+)\}$ ]]; then
    named="${BASH_REMATCH[1]}${FERROTASK_VERSION:-${BASH_REMATCH[2]}}"
  fi
  printf '%s' "$named"
}
ferrotask="$(image ferrotask)"
ferrosmart="$(image ferrosmart)"
postgres="$(image dev-tls)"

mkdir -p secrets
chmod 0700 secrets
umask 022
kept() { [[ -s "secrets/$1" ]]; }
# make NAME COMMAND...: writes what COMMAND prints to secrets/NAME, whole or
# not at all.
make() {
  local name="$1"
  shift
  if kept "$name"; then
    return 0
  fi
  "$@" > "secrets/$name.part" || fail "secrets/$name could not be made"
  [[ -s "secrets/$name.part" ]] || fail "secrets/$name came out empty"
  mv "secrets/$name.part" "secrets/$name"
}
password() { openssl rand -hex 16 | tr -d '\n'; }
key_256() { openssl rand -hex 32 | tr -d '\n'; }
rsa() { openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:3072 2> /dev/null; }
openssl_ml_dsa() { docker run --rm -i --entrypoint openssl "$postgres" "$@"; }
ml_dsa() { openssl_ml_dsa genpkey -algorithm ML-DSA-65; }
# url USER HOST DATABASE PASSWORD_FILE
url() {
  printf 'postgresql://%s:%s@%s:5432/%s?sslmode=verify-full&sslrootcert=/etc/dev-ca/ca.pem' \
    "$1" "$(cat "secrets/$4")" "$2" "$3"
}
app_key() { printf 'APP_KEY=base64:%s\n' "$(openssl rand -base64 32)"; }
journal_key() { docker run --rm "$ferrotask" keys journal-key --role "$1"; }
journal_certificates() {
  cat secrets/ferrotask-{application,privacy,signer}-journal-key |
    docker run --rm -i "$ferrotask" keys journal-certificates
}

for name in postgres-password ferrotask-owner-password ferrotask-password ferrosmart-password \
  ferroehr-postgres-password ferroehr-password keycloak-operator-password keycloak-approver-password \
  keycloak-nurse-password; do
  make "$name" password
done
make ferrotask-owner-url url ferrotask_owner postgres ferrotask ferrotask-owner-password
make ferrotask-url url ferrotask postgres ferrotask ferrotask-password
make ferrosmart-database-url url ferrosmart postgres ferrosmart ferrosmart-password
make ferroehr-database-url url ferroehr ferroehr-postgres ferroehr ferroehr-password
make ferrotask-kek key_256
make ferrotask-lookup-key key_256
for role in application privacy signer; do
  if ! kept "ferrotask-$role-journal-key"; then
    # The certificates belong to the three keys.
    rm -f secrets/ferrotask-journal-certificates
    make "ferrotask-$role-journal-key" journal_key "$role"
  fi
done
make ferrotask-journal-certificates journal_certificates
make ferrosmart-rs256-key rsa
make ferrosmart-upstream-key rsa
make ferrotask-setup-key rsa
if ! kept ferrosmart-ml-dsa-key; then
  docker run --rm --user "$(id -u):$(id -g)" -v "$PWD/secrets:/secrets" "$ferrosmart" \
    key generate --algorithm ML-DSA-65 --out /secrets/ferrosmart-ml-dsa-key > /dev/null ||
    fail "secrets/ferrosmart-ml-dsa-key could not be made"
fi
make ferrotask-service-key ml_dsa
make ferrotask-console-key ml_dsa
make console.env app_key
make ferrosmart-console-key ml_dsa
make ferrosmart-console.env app_key

# jwks KEY: the public half of the ML-DSA-65 key secrets/KEY as a JWK Set.
jwks() {
  local public
  public="$(openssl_ml_dsa pkey -pubout -outform DER < "secrets/$1" | public_of)" ||
    fail "the public half of secrets/$1 could not be read"
  printf '{"keys": [{"kty": "AKP", "kid": "%s", "alg": "ML-DSA-65", "use": "sig", "pub": "%s"}]}' "$2" "$public"
}
# The server: its own token at the CDR, whose scopes docs/deployment.md lists
# ("The service identity"), and the exchange of a person's, whose scopes are the
# `cdr` setting's ceiling. FerroSMART 0.27.1 matches a resource by its whole
# name or by `*` alone, so the queries FerroTASK registers need `system/*.crs`.
service_jwks="$(jwks ferrotask-service-key ferrotask)"
cat > secrets/ferrotask-service-client << JSON
{
  "client_id": "ferrotask",
  "client_name": "FerroTASK",
  "token_endpoint_auth_method": "private_key_jwt",
  "jwks": $service_jwks,
  "scope": "system/*.crs system/composition-*.c user/composition-*.cr user/aql-*.s user/template-*.r",
  "grant_types": ["client_credentials", "urn:ietf:params:oauth:grant-type:token-exchange"],
  "resources": ["$server/", "https://localhost:8082/ferroehr/rest/openehr/v1"]
}
JSON
# The console: a confidential client of the authorization code flow, for the
# server alone, its ID Token signed with ML-DSA-65 and no patient scope.
console_jwks="$(jwks ferrotask-console-key ferrotask-console)"
cat > secrets/ferrotask-console-client << JSON
{
  "client_id": "ferrotask-console",
  "client_name": "FerroTASK console",
  "token_endpoint_auth_method": "private_key_jwt",
  "jwks": $console_jwks,
  "grant_types": ["authorization_code"],
  "redirect_uris": ["$console/auth/callback"],
  "post_logout_redirect_uris": ["$console/signed-out"],
  "scope": "openid user/admin-operator.r user/plan-*.s user/plan-*.r user/module-*.s user/module-*.r user/admin-setting.s user/admin-setting.r user/admin-change_request.cruds user/admin-halt.cruds",
  "resources": ["$server/"],
  "id_token_signed_response_alg": "ML-DSA-65",
  "first_party": true
}
JSON
# FerroSMART's console, which draws the pages a person decides on.
interaction_jwks="$(jwks ferrosmart-console-key console)"
cat > secrets/ferrosmart-console-client << JSON
{
  "client_id": "ferrosmart-console",
  "client_name": "FerroSMART console",
  "token_endpoint_auth_method": "private_key_jwt",
  "jwks": $interaction_jwks,
  "scope": "system/interaction",
  "grant_types": ["client_credentials"]
}
JSON
# The quickstart's setup, which brings the invented people into FerroEHR over
# SCIM and holds no other right there. openssl alone signs for it, with RS384.
modulus="$(openssl rsa -in secrets/ferrotask-setup-key -noout -modulus | sed 's/^Modulus=//' |
  sed 's/../\\x&/g')"
modulus="$(printf '%b' "$modulus" | b64url)"
cat > secrets/ferrotask-setup-client << JSON
{
  "client_id": "ferrotask-setup",
  "client_name": "FerroTASK quickstart setup",
  "token_endpoint_auth_method": "private_key_jwt",
  "token_endpoint_auth_signing_alg": "RS384",
  "jwks": {"keys": [{"kty": "RSA", "kid": "ferrotask-setup", "alg": "RS384", "use": "sig", "e": "AQAB", "n": "$modulus"}]},
  "scope": "ferroehr/scim",
  "grant_types": ["client_credentials"],
  "resources": ["https://localhost:8082/ferroehr/rest/openehr/v1"]
}
JSON
find secrets -maxdepth 1 -type f -exec chmod 0644 {} +
echo "The secrets are in ./secrets. Sign in at $console as operator, with the password in secrets/keycloak-operator-password."
