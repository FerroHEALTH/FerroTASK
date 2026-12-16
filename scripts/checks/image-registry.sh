#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Image-registry guard: no container image the testkit, CI or the quickstart
# pulls names Docker Hub, and every image of the family's GHCR mirror they
# name is pinned by a tag and digest GHCR holds (#558, #685, #1180, #1186).
# Docker Hub pulls fail CI on its rate limit, so each such image is copied
# by digest by FerroHEALTH/mirror.
# No specification governs this: our own design.
#
# It reads the tracked workflows and composite actions under .github/, every
# tracked compose file, and the tracked Rust under tools/, crates/ and app/:
#
#   workflows  an `image:` value, a `uses: docker://` step, a `docker pull`
#   compose    argument and every reference pinned by `@sha256:`, and a
#              `docker/setup-buildx-action` step whose `driver-opts` names
#              no `image=`, which pulls BuildKit from Docker Hub
#   Rust       a `repository: "..."` field and a `GenericImage::new("...")`
#
# A reference names Docker Hub when its first path component is no registry
# host (no `.` or `:`, not `localhost`) or is a Docker Hub host. A reference
# under ghcr.io/ferrohealth/mirror, written whole in a workflow or compose
# file or as the `repository`, `tag` and `digest` of a testkit `PinnedImage`,
# must be `<path>:<tag>@sha256:<64 hex digits>`. An `image:` built from a
# `${{ }}` expression is not read.
#
# Each pinned mirror reference is then asked of GHCR once, through the
# registry's anonymous token (`/token`) and a `HEAD` of its manifest by
# digest and by tag (`/v2/<name>/manifests/<reference>`): a repository, a
# digest or a tag GHCR does not hold, and a tag that resolves to another
# digest, are findings. A run that cannot reach GHCR, or that GHCR answers
# with an unexpected status, fails and says so; it never passes. The
# self-test points IMAGE_REGISTRY_BASE_URL at a stub; a real run leaves it
# unset and asks https://ghcr.io.
#
#   scripts/checks/image-registry.sh              the checkout
#   scripts/checks/image-registry.sh --root DIR   another checkout
#   scripts/checks/image-registry.sh --self-test
#
# Exit 0 when clean, 1 naming each finding by file and line or naming why
# the registry could not be asked, 2 on a usage error.

set -euo pipefail

readonly MIRROR='ghcr.io/ferrohealth/mirror/'
readonly REGISTRY="${IMAGE_REGISTRY_BASE_URL:-https://ghcr.io}"
# Every manifest kind the mirror copies: an OCI index or manifest and a
# Docker manifest list or v2 manifest
# (<https://github.com/opencontainers/distribution-spec/blob/main/spec.md#pulling-manifests>).
readonly ACCEPT='application/vnd.oci.image.index.v1+json, application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.docker.distribution.manifest.v2+json'
# A mirror reference pinned by tag and digest, after the prefix.
readonly PINNED='^[a-z0-9][a-z0-9._/-]*:[A-Za-z0-9_][A-Za-z0-9_.-]*@sha256:[0-9a-f]{64}$'
# The image docker/setup-buildx-action starts when its step names none in
# `driver-opts` (<https://github.com/docker/setup-buildx-action>).
readonly BUILDX_DEFAULT='moby/buildkit:buildx-stable-1, the BuildKit setup-buildx-action starts with no driver-opts image='

self="${BASH_SOURCE[0]}"

# Whether the reference $1 (tag and digest allowed) names Docker Hub.
on_docker_hub() {
  local ref="${1%%@*}" first
  [[ "$ref" == */* ]] || return 0
  first="${ref%%/*}"
  case "$first" in
    docker.io | index.docker.io | registry-1.docker.io | registry.hub.docker.com) return 0 ;;
    localhost) return 1 ;;
  esac
  [[ "$first" == *.* || "$first" == *:* ]] && return 1
  return 0
}

# Prints `file<TAB>line<TAB>reference` for every image reference of the
# workflow or action $2 under the checkout $1.
workflow_refs() {
  local root="$1" file="$2"
  awk -v file="$file" -v buildkit="$BUILDX_DEFAULT" '
    { line = $0; sub(/[[:space:]]#.*$/, "", line) }
    buildx && line ~ /image=/ { buildx = 0 }
    buildx && line ~ /^[[:space:]]*-[[:space:]]/ { print file "\t" buildx "\t" buildkit; buildx = 0 }
    line ~ /uses:[[:space:]]*["\047]?docker\/setup-buildx-action@/ { buildx = NR }
    line ~ /^[[:space:]]*-?[[:space:]]*image:[[:space:]]*[^[:space:]]/ {
      v = line; sub(/^[^:]*image:[[:space:]]*/, "", v); gsub(/["\047[:space:]]/, "", v)
      if (v != "" && v !~ /\$\{\{/) print file "\t" NR "\t" v
    }
    line ~ /uses:[[:space:]]*["\047]?docker:\/\// {
      v = line; sub(/^.*docker:\/\//, "", v); gsub(/["\047[:space:]]/, "", v); print file "\t" NR "\t" v
    }
    line ~ /docker[[:space:]]+pull[[:space:]]/ {
      v = line; sub(/^.*docker[[:space:]]+pull[[:space:]]+/, "", v)
      n = split(v, w, /[[:space:]]+/)
      for (i = 1; i <= n; i++) if (w[i] !~ /^-/) { gsub(/["\047]/, "", w[i]); if (w[i] !~ /^\$/) print file "\t" NR "\t" w[i]; break }
    }
    {
      rest = line
      while (match(rest, /[A-Za-z0-9][A-Za-z0-9._\/:-]*@sha256:[0-9a-f]+/)) {
        v = substr(rest, RSTART, RLENGTH); rest = substr(rest, RSTART + RLENGTH)
        if (v !~ /^(image|docker):/) print file "\t" NR "\t" v
      }
    }
    END { if (buildx) print file "\t" buildx "\t" buildkit }
  ' "$root/$file" | sort -u
}

# Prints `file<TAB>line<TAB>reference` for every repository the Rust file $2
# under the checkout $1 names. A `PinnedImage` on the mirror gives the whole
# `repository:tag@digest` as its reference, or the repository alone when it
# names no digest.
rust_refs() {
  local root="$1" file="$2"
  awk -v file="$file" -v mirror="$MIRROR" '
    function str(s) { sub(/^[^"]*"/, "", s); sub(/".*$/, "", s); return s }
    function flush() { if (pending) print file "\t" at "\t" repo; repo = ""; pending = 0 }
    /GenericImage::new\("[^"]*",/ { v = $0; sub(/^.*GenericImage::new\(/, "", v); print file "\t" NR "\t" str(v) }
    /^[[:space:]]*repository:[[:space:]]*"/ {
      flush()
      repo = str($0); at = NR; tag = ""
      pending = index(repo, mirror) == 1
      if (!pending) print file "\t" NR "\t" repo
      next
    }
    repo != "" && /^[[:space:]]*tag:[[:space:]]*"/ { tag = str($0); next }
    repo != "" && /^[[:space:]]*digest:[[:space:]]*"/ {
      if (pending) print file "\t" at "\t" repo ":" tag "@" str($0)
      repo = ""; pending = 0; next
    }
    /^[[:space:]]*}/ { flush() }
    END { flush() }
  ' "$root/$file"
}

# Lists every finding over the checkout at $1 that the text alone shows, and
# appends `reference<TAB>file:line` for each pinned mirror reference to the
# file $2.
scan() {
  local root="$1" pinned="$2" file line ref
  {
    git -C "$root" ls-files -- '.github/workflows/*.yml' '.github/workflows/*.yaml' \
      '.github/actions/*.yml' '.github/actions/*.yaml' \
      ':(glob)**/compose*.yml' ':(glob)**/compose*.yaml' \
      ':(glob)**/docker-compose*.yml' ':(glob)**/docker-compose*.yaml' |
      while IFS= read -r file; do workflow_refs "$root" "$file"; done
    git -C "$root" ls-files -- 'tools/*.rs' 'crates/*.rs' 'app/*.rs' |
      while IFS= read -r file; do rust_refs "$root" "$file"; done
  } | while IFS="$(printf '\t')" read -r file line ref; do
    if on_docker_hub "$ref"; then
      printf '%s:%s\tnames Docker Hub: %s\n' "$file" "$line" "$ref"
    elif [[ "$ref" == "$MIRROR"* && ! "${ref#"$MIRROR"}" =~ $PINNED ]]; then
      printf '%s:%s\tnames a mirror image not pinned by tag and digest: %s\n' "$file" "$line" "$ref"
    elif [[ "$ref" == "$MIRROR"* ]]; then
      printf '%s\t%s:%s\n' "$ref" "$file" "$line" >>"$pinned"
    fi
  done
}

# Asks the registry for the URL $2 with the curl arguments after it, writing
# the response body to $1, and prints the HTTP status. Says on stderr why
# and returns 1 when the registry cannot be reached.
ask() {
  local out="$1" url="$2" status err
  shift 2
  err="$(mktemp)"
  if status="$(curl --proto '=https' --tlsv1.2 -sS -m 30 --retry 2 -A 'ferrotask-image-registry' \
    -o "$out" -w '%{http_code}' "$@" "$url" 2>"$err")"; then
    rm -f "$err"
    printf '%s\n' "$status"
    return 0
  fi
  echo "image-registry: cannot reach $REGISTRY to check the mirror images: $(tr '\n' ' ' <"$err")" >&2
  rm -f "$err"
  return 1
}

# Prints the digest the manifest response headers in $1 name.
digest_of() {
  awk 'tolower($1) == "docker-content-digest:" { d = $2 } END { gsub(/\r/, "", d); print d }' "$1"
}

# Reads `reference<TAB>…` lines from $1 and prints `reference<TAB>problem`
# for each distinct reference GHCR refuses, asking once per reference. Says
# on stderr why and returns 1 when the registry cannot be asked.
resolve() {
  local refs="$1" work ref rest path tag digest status got token="" token_for=""
  work="$(mktemp -d)"
  # shellcheck disable=SC2064 # expand $work now: the trap outlives the local
  trap "rm -rf '$work'" RETURN
  while IFS= read -r ref; do
    rest="${ref#"$MIRROR"}"
    digest="${rest##*@}"
    rest="${rest%@*}"
    tag="${rest##*:}"
    path="${rest%:*}"
    if [[ "$path" != "$token_for" ]]; then
      status="$(ask "$work/token" "$REGISTRY/token?scope=repository:${MIRROR#*/}$path:pull&service=ghcr.io")" || return 1
      token_for="$path"
      case "$status" in
        200)
          token="$(sed -n 's/.*"token":"\([^"]*\)".*/\1/p' "$work/token")"
          if [[ -z "$token" ]]; then
            echo "image-registry: $REGISTRY answered the token request for $path with no token" >&2
            return 1
          fi
          ;;
        401 | 403 | 404) token="" ;;
        *)
          echo "image-registry: $REGISTRY answered $status to the token request for $path" >&2
          return 1
          ;;
      esac
    fi
    if [[ -z "$token" ]]; then
      printf '%s\tnames a repository the GHCR mirror does not hold\n' "$ref"
      continue
    fi
    status="$(ask /dev/null "$REGISTRY/v2/${MIRROR#*/}$path/manifests/$digest" \
      --head -D "$work/headers" -H "Authorization: Bearer $token" -H "Accept: $ACCEPT")" || return 1
    case "$status" in
      200) ;;
      404)
        printf '%s\tnames a digest the GHCR mirror does not hold\n' "$ref"
        continue
        ;;
      *)
        echo "image-registry: $REGISTRY answered $status to the manifest request for $path@$digest" >&2
        return 1
        ;;
    esac
    status="$(ask /dev/null "$REGISTRY/v2/${MIRROR#*/}$path/manifests/$tag" \
      --head -D "$work/headers" -H "Authorization: Bearer $token" -H "Accept: $ACCEPT")" || return 1
    case "$status" in
      200)
        got="$(digest_of "$work/headers")"
        if [[ "$got" != "$digest" ]]; then
          printf '%s\tnames a tag that resolves to %s on the GHCR mirror, not its pinned digest\n' "$ref" "${got:-no digest}"
        fi
        ;;
      404) printf '%s\tnames a tag the GHCR mirror does not hold\n' "$ref" ;;
      *)
        echo "image-registry: $REGISTRY answered $status to the manifest request for $path:$tag" >&2
        return 1
        ;;
    esac
  done < <(cut -f1 "$refs" | sort -u)
}

check() {
  local root="$1" found pinned refused
  pinned="$(mktemp)"
  # shellcheck disable=SC2064 # expand $pinned now: the trap outlives the local
  trap "rm -f '$pinned'" RETURN
  found="$(scan "$root" "$pinned")"
  if ! refused="$(resolve "$pinned")"; then
    [[ -z "$found" ]] || printf '%s\n' "$found" | tr '\t' ' ' | sed 's/^/  /' >&2
    echo "image-registry: the guard needs GHCR to check the mirror images and never passes without it." >&2
    return 1
  fi
  if [[ -n "$refused" ]]; then
    found="$(printf '%s\n%s\n' "$found" "$(printf '%s\n' "$refused" | awk -F '\t' '
      NR == FNR { problem[$1] = $2; next }
      ($1 in problem) { print $2 "\t" problem[$1] ": " $1 }
    ' - "$pinned")" | sed '/^$/d')"
  fi
  if [[ -n "$found" ]]; then
    echo "image-registry: a container image the testkit, CI or the quickstart pulls is not on the GHCR mirror as pinned:" >&2
    printf '%s\n' "$found" | tr '\t' ' ' | sed 's/^/  /' >&2
    echo "add the image to FerroHEALTH/mirror, then pull" >&2
    echo "ghcr.io/ferrohealth/mirror/<path>:<tag>@sha256:<digest> (docs/VERSIONS.md)." >&2
    return 1
  fi
  echo "image-registry: OK, no testkit, workflow or compose image names Docker Hub, and GHCR holds every mirror image at the tag and digest it is pinned by."
}

self_test() {
  local work tree stub failed=0 n=0 d1 d2
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' RETURN
  d1="sha256:$(printf '1%.0s' $(seq 1 64))"
  d2="sha256:$(printf '2%.0s' $(seq 1 64))"
  tree="$work/repo"
  stub="$work/stub"
  # A curl on PATH that answers as the registry at https://registry.invalid
  # from $stub: a repository is a folder, a manifest a file under it named
  # by tag or digest holding its digest. $stub/offline fails as an
  # unreachable host, $stub/status answers every manifest request with that
  # status, and $stub/log records each URL asked.
  mkdir -p "$work/bin"
  sed "s|@STUB@|$stub|" >"$work/bin/curl" <<'CURL'
#!/usr/bin/env bash
set -euo pipefail
stub='@STUB@'
base='https://registry.invalid'
out=/dev/null headers=/dev/null url='' auth='' accept=''
while [[ $# -gt 0 ]]; do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    -D) headers="$2"; shift 2 ;;
    -H)
      case "$2" in
        'Authorization: Bearer stub-token') auth=1 ;;
        Accept:*application/vnd.oci.image.index.v1+json*application/vnd.docker.distribution.manifest.v2+json*) accept=1 ;;
      esac
      shift 2
      ;;
    -m | -A | -w | --retry | --proto) shift 2 ;;
    https://*) url="$1"; shift ;;
    *) shift ;;
  esac
done
printf '%s\n' "$url" >>"$stub/log"
if [[ -e "$stub/offline" ]]; then
  echo 'curl: (6) Could not resolve host: registry.invalid' >&2
  exit 6
fi
case "$url" in
  "$base/token?scope=repository:ferrohealth/mirror/"*)
    path="${url#*ferrohealth/mirror/}"
    path="${path%%:pull*}"
    if [[ -d "$stub/registry/$path" ]]; then
      printf '{"token":"stub-token"}' >"$out"
      printf 200
    else
      printf '{"errors":[{"code":"DENIED"}]}' >"$out"
      printf 403
    fi
    ;;
  "$base/v2/ferrohealth/mirror/"*/manifests/*)
    rest="${url#"$base/v2/ferrohealth/mirror/"}"
    path="${rest%/manifests/*}"
    ref="${rest##*/manifests/}"
    if [[ -e "$stub/status" ]]; then
      cat "$stub/status"
    elif [[ -z "$auth" ]]; then
      printf 401
    elif [[ -z "$accept" ]]; then
      printf 406
    elif [[ -f "$stub/registry/$path/$ref" ]]; then
      printf 'HTTP/2 200\r\ndocker-content-digest: %s\r\n\r\n' "$(cat "$stub/registry/$path/$ref")" >"$headers"
      printf 200
    else
      printf 'HTTP/2 404\r\n\r\n' >"$headers"
      printf 404
    fi
    ;;
  *)
    echo "curl stub: unexpected URL $url" >&2
    exit 3
    ;;
esac
CURL
  chmod +x "$work/bin/curl"
  # hold PATH TAG DIGEST: the stub registry holds PATH at TAG and DIGEST,
  # the tag resolving to the digest.
  hold() {
    mkdir -p "$stub/registry/$1"
    printf '%s' "$3" >"$stub/registry/$1/$2"
    printf '%s' "$3" >"$stub/registry/$1/$3"
  }
  reset() {
    rm -rf "$tree" "$stub"
    mkdir -p "$tree/.github/workflows" "$tree/.github/actions/a" "$tree/tools/kit/src" "$stub"
    git init -q "$tree"
    printf 'jobs:\n  a:\n    steps:\n      - run: echo ok\n' >"$tree/.github/workflows/ci.yml"
    printf 'pub const P: PinnedImage = PinnedImage {\n    repository: "%spostgres",\n    tag: "19.0",\n    digest: "%s",\n};\n' "$MIRROR" "$d1" >"$tree/tools/kit/src/c.rs"
    hold postgres 19.0 "$d1"
    hold rhysd/actionlint 1 "$d1"
    hold moby/buildkit v1 "$d1"
  }
  add() {
    git -C "$tree" add -A
  }
  # expect WANT NAME [NEEDLE]: the guard over the fixture exits WANT, and a
  # refusal names NEEDLE.
  expect() {
    local want="$1" name="$2" needle="${3:-}" status=0
    n=$((n + 1))
    add
    PATH="$work/bin:$PATH" IMAGE_REGISTRY_BASE_URL='https://registry.invalid' \
      bash "$self" --root "$tree" >/dev/null 2>"$work/err" || status=$?
    if [[ "$status" -ne "$want" ]]; then
      echo "image-registry: self-test failed: $name exited $status, wanted $want: $(cat "$work/err")" >&2
      failed=1
    elif [[ -n "$needle" ]] && ! grep -qF -- "$needle" "$work/err"; then
      echo "image-registry: self-test failed: $name did not name $needle: $(cat "$work/err")" >&2
      failed=1
    fi
  }
  local unpinned='names a mirror image not pinned by tag and digest'

  reset
  # shellcheck disable=SC2016 # the ${{ }} expression is workflow text, never expanded here
  printf '    services:\n      db:\n        image: ghcr.io/ferrohealth/ferroehr-postgres:1@%s # pinned\n      - run: docker run --rm %srhysd/actionlint:1@%s\n      x:\n        image: ${{ needs.a.outputs.image }}\n      - uses: docker://ghcr.io/o/i:1\n      - run: docker pull localhost:5000/i:1\n' "$d1" "$MIRROR" "$d1" >>"$tree/.github/workflows/ci.yml"
  printf 'let i = GenericImage::new("quay.io/x/y", "1");\n' >>"$tree/tools/kit/src/c.rs"
  expect 0 "GHCR, quay, localhost, an expression and the mirror"

  reset
  printf '      - run: docker run --rm rhysd/actionlint:1@%s -color\n' "$d1" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a pinned Docker Hub image on a docker run line" ".github/workflows/ci.yml:5 names Docker Hub: rhysd/actionlint:1@"
  reset
  printf '    services:\n      db:\n        image: "postgres:19"\n' >>"$tree/.github/workflows/ci.yml"
  expect 1 "an unpinned official image under image:" "names Docker Hub: postgres:19"
  reset
  printf '  using: composite\n  steps:\n    - uses: docker://docker.io/library/alpine:3\n' >"$tree/.github/actions/a/action.yml"
  expect 1 "a docker:// step on docker.io" ".github/actions/a/action.yml:3 names Docker Hub: docker.io/library/alpine:3"
  reset
  printf '      - run: docker pull --quiet versity/versitygw:v1\n' >>"$tree/.github/workflows/ci.yml"
  expect 1 "an unpinned docker pull" "names Docker Hub: versity/versitygw:v1"
  reset
  printf 'pub const V: PinnedImage = PinnedImage {\n    repository: "versity/versitygw",\n    tag: "v1",\n    digest: "%s",\n};\n' "$d1" >>"$tree/tools/kit/src/c.rs"
  expect 1 "a testkit repository on Docker Hub" "tools/kit/src/c.rs:7 names Docker Hub: versity/versitygw"
  reset
  printf 'let i = GenericImage::new("postgres", "19");\n' >>"$tree/tools/kit/src/c.rs"
  expect 1 "a GenericImage on Docker Hub" "names Docker Hub: postgres"
  reset
  printf 'assert_eq!(1, source.matches("GenericImage::new(").count());\n' >>"$tree/tools/kit/src/c.rs"
  expect 0 "a GenericImage::new( inside a string"
  reset
  printf 'pub const Q: PinnedImage = PinnedImage {\n    repository: "%spostgres",\n    tag: "19.0",\n};\n' "$MIRROR" >>"$tree/tools/kit/src/c.rs"
  expect 1 "a testkit mirror image with no digest" "tools/kit/src/c.rs:7 $unpinned: ${MIRROR}postgres"
  reset
  printf 'pub const Q: PinnedImage = PinnedImage {\n    repository: "%spostgres",\n    digest: "%s",\n};\n' "$MIRROR" "$d1" >>"$tree/tools/kit/src/c.rs"
  expect 1 "a testkit mirror image with no tag" "$unpinned: ${MIRROR}postgres:@$d1"
  reset
  printf 'pub const Q: PinnedImage = PinnedImage {\n    repository: "%spostgres",\n    tag: "19.0",\n    digest: "sha256:12ab",\n};\n' "$MIRROR" >>"$tree/tools/kit/src/c.rs"
  expect 1 "a testkit mirror image with a short digest" "$unpinned: ${MIRROR}postgres:19.0@sha256:12ab"
  reset
  printf '      - run: docker run %spostgres@%s\n' "$MIRROR" "$d1" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a workflow mirror image with no tag" "$unpinned: ${MIRROR}postgres@$d1"
  reset
  printf '    services:\n      db:\n        image: %spostgres:19.0\n' "$MIRROR" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a workflow mirror image with no digest" ".github/workflows/ci.yml:7 $unpinned: ${MIRROR}postgres:19.0"
  reset
  printf 'services:\n  db:\n    image: postgres:19.0@%s\n' "$d1" >"$tree/compose.yaml"
  expect 1 "a Docker Hub image in a compose file" "compose.yaml:3 names Docker Hub: postgres:19.0@"
  reset
  printf 'services:\n  db:\n    image: %spostgres:19.0@%s\n' "$MIRROR" "$d1" >"$tree/compose.yaml"
  expect 0 "a compose file on the mirror"
  reset
  printf 'services:\n  db:\n    image: %spostgres:19.0\n' "$MIRROR" >"$tree/compose.yaml"
  expect 1 "a compose mirror image with no digest" "compose.yaml:3 $unpinned"
  reset
  local buildx='      - uses: docker/setup-buildx-action@0000000000000000000000000000000000000000 # v4'
  printf '%s\n      - run: echo next\n' "$buildx" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a buildx step with no driver image" ".github/workflows/ci.yml:5 names Docker Hub: moby/buildkit:buildx-stable-1"
  reset
  printf '%s\n        with:\n          version: latest\n' "$buildx" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a buildx step that closes the file with no driver image" ".github/workflows/ci.yml:5 names Docker Hub: moby/buildkit:buildx-stable-1"
  reset
  printf '%s\n        with:\n          driver-opts: |\n            image=%smoby/buildkit:v1@%s\n      - run: echo next\n' "$buildx" "$MIRROR" "$d1" >>"$tree/.github/workflows/ci.yml"
  expect 0 "a buildx step on the mirrored BuildKit"
  reset
  printf '%s\n        with:\n          driver-opts: image=moby/buildkit:v1@%s\n' "$buildx" "$d1" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a buildx step on the Docker Hub BuildKit" "names Docker Hub: moby/buildkit:v1@"

  reset
  printf 'pub const Q: PinnedImage = PinnedImage {\n    repository: "%spostgres",\n    tag: "19.0",\n    digest: "%s",\n};\n' "$MIRROR" "$d2" >>"$tree/tools/kit/src/c.rs"
  expect 1 "a testkit mirror image whose digest GHCR does not hold" "tools/kit/src/c.rs:7 names a digest the GHCR mirror does not hold: ${MIRROR}postgres:19.0@$d2"
  reset
  hold postgres 18.7 "$d2"
  printf '      - run: docker run %spostgres:18.7@%s\n' "$MIRROR" "$d1" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a workflow mirror image whose tag resolves to another digest" ".github/workflows/ci.yml:5 names a tag that resolves to $d2 on the GHCR mirror, not its pinned digest: ${MIRROR}postgres:18.7@$d1"
  reset
  printf 'services:\n  db:\n    image: %spostgres:18.6@%s\n' "$MIRROR" "$d1" >"$tree/compose.yaml"
  expect 1 "a compose mirror image whose tag GHCR does not hold" "compose.yaml:3 names a tag the GHCR mirror does not hold: ${MIRROR}postgres:18.6@$d1"
  reset
  printf '      - run: docker run %sversity/versitygw:v1@%s\n' "$MIRROR" "$d1" >>"$tree/.github/workflows/ci.yml"
  expect 1 "a mirror image whose repository GHCR does not hold" ".github/workflows/ci.yml:5 names a repository the GHCR mirror does not hold: ${MIRROR}versity/versitygw:v1@$d1"
  reset
  touch "$stub/offline"
  expect 1 "a registry that cannot be reached" "cannot reach https://registry.invalid to check the mirror images"
  reset
  printf '503' >"$stub/status"
  expect 1 "a registry that answers 503" "answered 503 to the manifest request for postgres@$d1"
  reset
  printf '      - run: docker run %spostgres:19.0@%s\n' "$MIRROR" "$d1" >>"$tree/.github/workflows/ci.yml"
  printf 'services:\n  db:\n    image: %spostgres:19.0@%s\n' "$MIRROR" "$d1" >"$tree/compose.yaml"
  expect 0 "one mirror image named three times"
  if [[ "$(grep -c '/manifests/' "$stub/log")" -ne 2 || "$(grep -c '/token?' "$stub/log")" -ne 1 ]]; then
    echo "image-registry: self-test failed: one mirror image named three times was not asked once: $(cat "$stub/log")" >&2
    failed=1
  fi

  if [[ "$failed" -ne 0 ]]; then
    exit 1
  fi
  echo "image-registry: self-test OK ($n cases: GHCR, other registries, localhost, expressions and a constructor named in a string passed; Docker Hub refused under image:, docker://, docker run, docker pull, a compose file, a testkit repository and a GenericImage; a buildx step with no mirrored BuildKit refused; a mirror image with no tag, no digest or a short digest refused in a workflow, a compose file and the testkit; against a stub GHCR, a digest, a tag or a repository the mirror does not hold and a tag resolving to another digest refused, an unreachable or failing registry refused, and an image named three times asked once)."
}

root="$(cd "$(dirname "$self")/../.." && pwd)"
case "${1:-}" in
  "") check "$root" ;;
  --root)
    [[ $# -eq 2 ]] || { echo "usage: $0 [--root DIR | --self-test]" >&2; exit 2; }
    check "$2"
    ;;
  --self-test) self_test ;;
  *)
    echo "usage: $0 [--root DIR | --self-test]" >&2
    exit 2
    ;;
esac
