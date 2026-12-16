#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Test launchers switch the usage report off.
#
# `ferrotask serve` sends the installation report by default, so every
# server a test lane starts would report from a throwaway runner and count as
# an installation. A launcher is a tracked shell script or workflow that
# starts the server: the binary itself (`target/release/ferrotask`,
# `"$bin/ferrotask"`, `/usr/local/bin/ferrotask`, `cargo run -p
# ferrotask-server`), `docker compose ... up`, `helm install` / `helm
# upgrade`, or `docker run` of the server image. Each one carries the switch
# (`FERROTASK__USAGE_REPORT__ENABLED=false`, the same key in a workflow
# `env:` map, or `usageReport.enabled=false` for a chart), or is only ever
# sourced by scripts that carry it. A `docker run` of the server image
# carries it on its own command line (`--env
# FERROTASK__USAGE_REPORT__ENABLED=false`): a container inherits nothing
# from the shell. A Rust test that starts the binary with `serve` sets
# `.env("FERROTASK__USAGE_REPORT__ENABLED", "false")` on that `Command`.
# A one-shot job (`migrate`, `keys`, `config`, `healthcheck`, `--help`,
# `--version`) sends no report and is not a launch. The server also stays silent when
# `GITHUB_ACTIONS` or `CI` is set; this guard covers what that misses, a
# container that does not inherit the runner's environment.
# No specification governs this: our own design.
#
# A launcher can also start a sibling family server (FerroEHR, FerroPIX,
# FerroTERM, FerroFED, FerroBRIDGE), which reports under its own key,
# `<PRODUCT>__USAGE_REPORT__ENABLED`. A Compose service running a family image
# sets that key to false or to an interpolation of `FERROTASK__USAGE_REPORT__ENABLED`, a
# `docker run` of a sibling image hands the container its key, and a crate
# whose Rust source names a sibling image sets `"<PRODUCT>__USAGE_REPORT__ENABLED",
# "false"` on the container. Those checks are the family's reference copy,
# scripts/lib/usage-report-siblings.sh, which FerroEHR owns and this
# repository carries verbatim. After FerroBRIDGE's guard of the same name.
#
# Exempt: this file, which reads the commands as data.
#
#   scripts/checks/usage-report-off.sh [--self-test]
set -euo pipefail

# shellcheck source=scripts/lib/usage-report-siblings.sh
. "$(dirname "${BASH_SOURCE[0]}")/../lib/usage-report-siblings.sh"

cd "$(dirname "${BASH_SOURCE[0]}")/../.."

readonly SELF='scripts/checks/usage-report-off.sh'
readonly OWN_KEY='FERROTASK__USAGE_REPORT__ENABLED'
readonly SWITCH='FERROTASK__USAGE_REPORT__ENABLED(=|:[[:space:]]*["'\'']?)["'\'']?false|usageReport\.enabled=false'
# shellcheck disable=SC2016 # a regular expression, never expanded
readonly BINARY='(target/(release|debug)/|/usr/local/bin/|\$bin/|\$\{bin\}/)ferrotask(["'\''[:space:]]|$)|cargo[[:space:]]+run[[:space:]].*(-p|--package)[[:space:]=]+ferrotask-server|cargo[[:space:]]+run[[:space:]].*--bin[[:space:]=]+ferrotask([[:space:]]|$)'
readonly COMPOSE_UP='docker[ -]compose([[:space:]].*)?[[:space:]]up([[:space:]]|$)'
readonly HELM_INSTALL='(^|[;&|(`[:space:]])helm[[:space:]]+(upgrade|install)[[:space:]]'
readonly DOCKER_RUN='docker[[:space:]]+run[[:space:]].*(ghcr\.io/ferrohealth/ferrotask[:@]|SERVER_IMAGE|FERROTASK_IMAGE)'
# The switch handed to a container on its own `docker run` command line.
readonly RUN_SWITCH='(-e|--env)[[:space:]=]+["'\'']?FERROTASK__USAGE_REPORT__ENABLED=false'
# A Rust test that starts the binary as a server, and the switch it carries.
readonly RUST_BINARY='CARGO_BIN_EXE_ferrotask'
readonly RUST_LAUNCH='\.arg\( ?"serve" ?\)'
readonly RUST_SWITCH='\.env\( ?"FERROTASK__USAGE_REPORT__ENABLED", ?"false",? ?\)'
# A one-shot job that starts no server.
readonly ONE_SHOT='[[:space:]"'\'',](migrate|keys|config|healthcheck|--help|--version)(["'\''[:space:],]|$)'

# Prints the file's content without comment lines, one logical line per
# backslash-continued command.
logical_lines() {
  local file="$1"
  awk '/^[[:space:]]*#/ { next }
       { l = $0; if (sub(/\\$/, "", l)) { buf = buf l " "; next } print buf l; buf = "" }
       END { if (buf != "") print buf }' "$file"
}

# The predicates grep a captured copy, never a pipe: `grep -q` exits at the
# first match, and under pipefail the writer's SIGPIPE would read as no match.
is_launcher() {
  local lines starts
  lines="$(logical_lines "$1")"
  grep -qE "$COMPOSE_UP|$HELM_INSTALL" <<< "$lines" && return 0
  starts="$(grep -E "$BINARY|$DOCKER_RUN" <<< "$lines" || true)"
  [[ -n "$starts" ]] && grep -qvE "$ONE_SHOT" <<< "$starts"
}

# Whether $1 starts the server with a `docker run` that does not hand the
# container the switch itself.
bare_docker_run() {
  local lines runs
  lines="$(logical_lines "$1")"
  runs="$(grep -E "$DOCKER_RUN" <<< "$lines" | grep -vE "$ONE_SHOT" || true)"
  [[ -n "$runs" ]] && grep -qvE "$RUN_SWITCH" <<< "$runs"
}

carries_switch() {
  local lines
  lines="$(logical_lines "$1")"
  grep -qE "$SWITCH" <<< "$lines"
}

# Lists the candidate files: shell scripts and workflow and action YAML.
candidates() {
  local f
  while IFS= read -r f; do
    case "$f" in
      "$SELF") continue ;;
      .github/*.yml | .github/*.yaml | *.sh) printf '%s\n' "$f" ;;
      scripts/* | docker/*)
        grep -qE '^#!.*(ba)?sh' < <(head -n 1 "$f" 2> /dev/null) && printf '%s\n' "$f"
        ;;
      *) ;;
    esac
  done < <("$@" | grep -E '^(scripts|docker|\.github/(workflows|actions))/' | sort)
}

# Prints every candidate that sources `$1` (`. path` or `source path`).
sourcers() {
  local target="$1" list="$2" f
  while IFS= read -r f; do
    [[ "$f" = "$target" ]] && continue
    grep -qE "^[[:space:]]*(\.|source)[[:space:]]+[\"']?([^[:space:]]*/)?${target//./\\.}([\"'[:space:]]|$)" "$f" &&
      printf '%s\n' "$f"
  done <<< "$list"
}

# Prints one finding per launcher that neither carries the switch nor is
# covered by every script that sources it. $@ = the file-listing command.
findings() {
  local list f carriers c covered
  list="$(candidates "$@")"
  while IFS= read -r f; do
    [[ -n "$f" ]] || continue
    is_launcher "$f" || continue
    if bare_docker_run "$f"; then
      printf '%s\n' "$f"
      continue
    fi
    carries_switch "$f" && continue
    carriers="$(sourcers "$f" "$list")"
    covered=0
    if [[ -n "$carriers" ]]; then
      covered=1
      while IFS= read -r c; do
        carries_switch "$c" || covered=0
      done <<< "$carriers"
    fi
    [[ "$covered" -eq 1 ]] || printf '%s\n' "$f"
  done <<< "$list"
  rust_findings "$@"
  sibling_findings "$OWN_KEY" '' "$list" "$@"
}

# Prints every tracked Rust source that starts the binary with `serve`
# without the switch. The source is read with its line breaks folded, so a
# call that rustfmt wraps still matches.
rust_findings() {
  local f text
  while IFS= read -r f; do
    [[ -n "$f" ]] || continue
    text="$(tr '\n' ' ' < "$f" | tr -s '[:space:]' ' ')"
    if grep -q "$RUST_BINARY" "$f" && grep -qE "$RUST_LAUNCH" <<< "$text"; then
      grep -qE "$RUST_SWITCH" <<< "$text" || printf '%s\n' "$f"
    fi
  done < <("$@" | grep -E '^(app|tools|crates)/.*\.rs$' | sort |
    xargs grep -lE "$RUST_BINARY" -- 2>/dev/null || true)
}

# Lists the self-test's fixture tree the way `git ls-files` lists the repo.
tracked_fixtures() { find . -type f | sed 's|^\./||'; }

self_test() {
  local tmp found failures=0 name
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064 # expand $tmp now, while it is still in scope
  trap "rm -rf '$tmp'" RETURN
  mkdir -p "$tmp/scripts/fam" "$tmp/scripts/checks" "$tmp/docker" "$tmp/.github/workflows" "$tmp/app/server/tests"
  printf '#!/usr/bin/env bash\nFERROTASK__USAGE_REPORT__ENABLED=false target/release/ferrotask serve &\n' > "$tmp/scripts/off.sh"
  printf '#!/usr/bin/env bash\nFERROTASK__SERVER__LISTEN=127.0.0.1:1 target/release/ferrotask serve > log 2>&1 &\n' > "$tmp/scripts/on.sh"
  # shellcheck disable=SC2016 # the fixture is literal shell text, never expanded here
  printf '#!/usr/bin/env bash\nFERROTASK_CONFIG=x \\\n  "$bin/ferrotask" serve >log &\n' > "$tmp/scripts/bin-on.sh"
  # shellcheck disable=SC2016 # the fixture is literal shell text, never expanded here
  printf '#!/usr/bin/env bash\nexport FERROTASK__USAGE_REPORT__ENABLED=false\n"$bin/ferrotask" serve &\n' > "$tmp/scripts/bin-off.sh"
  printf '#!/usr/bin/env bash\ncargo run --release -p ferrotask-server -- serve\n' > "$tmp/scripts/cargo-on.sh"
  printf '#!/usr/bin/env bash\ndocker compose -f compose.yaml up -d\n' > "$tmp/scripts/compose-on.sh"
  # A launch early in a long file: a predicate that piped into grep -q would miss it.
  {
    printf '#!/usr/bin/env bash\ndocker compose up -d\n'
    seq 1 20000 | sed 's/^/echo /'
  } > "$tmp/scripts/long-on.sh"
  printf '#!/usr/bin/env bash\nhelm upgrade --install r chart \\\n  --set image.tag=x\n' > "$tmp/scripts/helm-on.sh"
  printf '#!/usr/bin/env bash\nhelm upgrade --install r chart \\\n  --set usageReport.enabled=false\n' > "$tmp/scripts/helm-off.sh"
  printf '#!/usr/bin/env bash\n# target/release/ferrotask serve &\necho done\n' > "$tmp/scripts/commented.sh"
  printf '#!/usr/bin/env bash\ntarget/release/ferrotask-testkit\ntarget/release/ferrotask migrate\n' > "$tmp/scripts/jobs.sh"
  printf '#!/usr/bin/env bash\n/usr/local/bin/ferrotask keys journal-key\n' > "$tmp/scripts/check.sh"
  printf 'target/release/ferrotask serve &\n' > "$tmp/scripts/fam/covered.sh"
  printf '#!/usr/bin/env bash\nexport FERROTASK__USAGE_REPORT__ENABLED=false\n. scripts/fam/covered.sh\n' > "$tmp/scripts/carrier.sh"
  printf 'target/release/ferrotask serve &\n' > "$tmp/scripts/fam/orphan.sh"
  printf '#!/usr/bin/env bash\n. scripts/fam/orphan.sh\n' > "$tmp/scripts/bare-carrier.sh"
  printf 'jobs:\n  a:\n    steps:\n      - run: |\n          docker run -d ghcr.io/ferrohealth/ferrotask:main\n' > "$tmp/.github/workflows/run-on.yml"
  # shellcheck disable=SC2016 # the fixture is literal shell text, never expanded here
  printf 'env:\n  FERROTASK__USAGE_REPORT__ENABLED: "false"\njobs:\n  a:\n    steps:\n      - run: docker run -d "$SERVER_IMAGE"\n' > "$tmp/.github/workflows/run-job-env.yml"
  # shellcheck disable=SC2016 # the fixture is literal shell text, never expanded here
  printf 'jobs:\n  a:\n    steps:\n      - run: docker run -d --env FERROTASK__USAGE_REPORT__ENABLED=false "$SERVER_IMAGE"\n' > "$tmp/.github/workflows/run-off.yml"
  printf 'env:\n  FERROTASK__USAGE_REPORT__ENABLED: "false"\njobs:\n  a:\n    steps:\n      - run: target/release/ferrotask serve &\n' > "$tmp/.github/workflows/bin-off.yml"
  printf 'jobs:\n  a:\n    steps:\n      - run: target/release/ferrotask serve &\n' > "$tmp/.github/workflows/bin-on.yml"
  printf '#!/usr/bin/env bash\ngrep "target/release/ferrotask serve &" x\n' > "$tmp/$SELF"
  printf '#!/usr/bin/env bash\ndocker run --rm ghcr.io/ferrohealth/ferrotask:main --version\n' > "$tmp/docker/one-shot.sh"
  printf 'Command::new(env!("CARGO_BIN_EXE_ferrotask"))\n    .arg("serve")\n    .output()\n' > "$tmp/app/server/tests/on.rs"
  printf 'Command::new(env!("CARGO_BIN_EXE_ferrotask"))\n    .arg("serve")\n    .env(\n        "FERROTASK__USAGE_REPORT__ENABLED",\n        "false",\n    )\n' > "$tmp/app/server/tests/off.rs"
  printf 'Command::new(env!("CARGO_BIN_EXE_ferrotask"))\n    .args(["migrate"])\n' > "$tmp/app/server/tests/job.rs"

  # Sibling servers: Compose services, a docker run and a Rust harness.
  mkdir -p "$tmp/scripts" "$tmp/tools/bare/src" "$tmp/tools/held/src"
  # shellcheck disable=SC2016 # the fixture is literal Compose text, never expanded here
  printf 'x-node: &node\n  image: ghcr.io/ferrohealth/ferroehr:1.0.0\nservices:\n  ferrotask:\n    image: ghcr.io/ferrohealth/ferrotask:1.0.0\n    environment:\n      FERROTASK__USAGE_REPORT__ENABLED: ${FERROTASK__USAGE_REPORT__ENABLED:-true}\n  ferroehr:\n    image: ghcr.io/ferrohealth/ferroehr:1.0.0\n    environment:\n      FERROEHR__USAGE_REPORT__ENABLED: ${FERROTASK__USAGE_REPORT__ENABLED:-true}\n  ferropix:\n    image: ghcr.io/ferrohealth/ferropix:1.0.0@sha256:0\n    environment:\n      - X=1\n  ferropix-off:\n    image: ghcr.io/ferrohealth/ferropix:1.0.0\n    environment:\n      FERROPIX__USAGE_REPORT__ENABLED: "false"\n  node-a:\n    <<: *node\n    environment:\n      X: "1"\n  ferroehr-postgres:\n    image: ghcr.io/ferrohealth/ferroehr-postgres:1.0.0\n  ferropix-build:\n    image: ghcr.io/ferrohealth/ferropix:1.0.0\n    entrypoint: ["/usr/local/bin/ferropix-build"]\n  ferroehr-serve:\n    image: ghcr.io/ferrohealth/ferroehr:1.0.0\n    entrypoint: ["/usr/local/bin/ferroehr", "serve"]\n  ferroehr-job:\n    image: ghcr.io/ferrohealth/ferroehr:1.0.0\n    command: ["db", "migrate"]\n  ferropix-serve:\n    image: ghcr.io/ferrohealth/ferropix:1.0.0\n    command: ["serve"]\n' > "$tmp/compose.sib.yaml"
  printf '#!/usr/bin/env bash\nexport FERROTASK__USAGE_REPORT__ENABLED=false\ndocker run -d ghcr.io/ferrohealth/ferroehr:1.0.0\n' > "$tmp/scripts/sib-run-on.sh"
  printf '#!/usr/bin/env bash\ndocker run -d \\\n  -e FERROEHR__USAGE_REPORT__ENABLED=false ghcr.io/ferrohealth/ferroehr:1.0.0\n' > "$tmp/scripts/sib-run-off.sh"
  printf '#!/usr/bin/env bash\ndocker run --rm ghcr.io/ferrohealth/ferroehr:1.0.0 healthcheck\n' > "$tmp/scripts/sib-run-job.sh"
  printf 'const IMAGE: &str = "ghcr.io/ferrohealth/ferropix";\n' > "$tmp/tools/bare/src/images.rs"
  printf 'const IMAGE: &str = "ghcr.io/ferrohealth/ferropix";\n' > "$tmp/tools/held/src/images.rs"
  printf 'fn f(i: I) -> I {\n    i.with_env_var("FERROPIX__USAGE_REPORT__ENABLED", "false")\n}\n' > "$tmp/tools/held/src/start.rs"

  found="$(cd "$tmp" && findings tracked_fixtures)"
  for name in "compose.sib.yaml: ferropix (FERROPIX__USAGE_REPORT__ENABLED)" "compose.sib.yaml: ferroehr-serve (FERROEHR__USAGE_REPORT__ENABLED)" "compose.sib.yaml: ferropix-serve (FERROPIX__USAGE_REPORT__ENABLED)" "compose.sib.yaml: node-a (FERROEHR__USAGE_REPORT__ENABLED)" \
    "scripts/sib-run-on.sh (FERROEHR__USAGE_REPORT__ENABLED)" "tools/bare (FERROPIX__USAGE_REPORT__ENABLED)"; do
    grep -qxF "$name" <<< "$found" || {
      echo "self-test: $name was not caught" >&2
      failures=1
    }
  done
  if grep -E 'compose\.sib\.yaml: (ferrotask|ferroehr|ferropix-off|ferroehr-postgres|ferropix-build|ferroehr-job) |sib-run-off|sib-run-job|tools/held' <<< "$found"; then
    echo "self-test: a switched sibling, a one-shot job or a non-server image was wrongly caught" >&2
    failures=1
  fi
  for name in scripts/on.sh scripts/bin-on.sh scripts/cargo-on.sh scripts/compose-on.sh scripts/long-on.sh \
    scripts/helm-on.sh scripts/fam/orphan.sh .github/workflows/run-on.yml .github/workflows/run-job-env.yml \
    .github/workflows/bin-on.yml app/server/tests/on.rs; do
    grep -qxF "$name" <<< "$found" || {
      echo "self-test: $name was not caught" >&2
      failures=1
    }
  done
  for name in scripts/off.sh scripts/bin-off.sh scripts/helm-off.sh scripts/commented.sh scripts/jobs.sh \
    scripts/check.sh scripts/fam/covered.sh scripts/carrier.sh scripts/bare-carrier.sh .github/workflows/run-off.yml \
    .github/workflows/bin-off.yml "$SELF" docker/one-shot.sh app/server/tests/off.rs app/server/tests/job.rs; do
    if grep -qxF "$name" <<< "$found"; then
      echo "self-test: $name was wrongly caught" >&2
      failures=1
    fi
  done
  [[ "$failures" -eq 0 ]] || return 1
  echo "usage-report-off: self-test OK (eleven unswitched launchers and six unswitched sibling servers caught, fifteen clean or exempt files and eight sibling cases allowed)."
}

report() {
  local found="$1"
  if [[ -z "$found" ]]; then
    echo "usage-report-off: OK (every launcher switches the usage report off)."
    return 0
  fi
  echo "error: a launcher starts a FerroTASK server with the usage report on" >&2
  local f
  while IFS= read -r f; do printf '  %s\n' "$f" >&2; done <<< "$found"
  echo "Set FERROTASK__USAGE_REPORT__ENABLED=false in the launcher (or in every script" >&2
  echo "that sources it, or in the workflow env); a docker run of the server passes" >&2
  echo "--env FERROTASK__USAGE_REPORT__ENABLED=false on its own command line, and a Rust" >&2
  echo "test that starts the binary with serve sets the variable on its Command." >&2
  echo "A sibling server named (KEY) takes its own key: false, or \${FERROTASK__USAGE_REPORT__ENABLED...}," >&2
  echo "in its Compose environment, --env KEY=false on a docker run, and" >&2
  echo ".with_env_var(\"KEY\", \"false\") in a Rust harness." >&2
  return 1
}

case "${1:-}" in
  --self-test) self_test ;;
  "") report "$(findings git ls-files)" ;;
  *)
    echo "usage: scripts/checks/usage-report-off.sh [--self-test]" >&2
    exit 2
    ;;
esac
