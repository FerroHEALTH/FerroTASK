#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
#
# The A/B performance gate (#871): `ferrohealth-perf ab` over perf/plan.toml,
# the head of the checkout judged against its base measured beside it. Each
# arm is its own tree's `ferrotask` and `ferrotask-bench`, built in release,
# and its own `ferrotask-bench perf-arm`: a store seeded to the reference
# load and an authenticated reference CDR, each in the testkit's containers.
#
#   scripts/perf/gate.sh [BASE]
#
# BASE is a commit or ref. With none, the base is the newest v* tag before
# HEAD; a base from before the arm preparer existed moves to the oldest
# commit after it that has one. Exit 0 when the head holds, 1 when it
# breaches, 2 when the run cannot be judged or set up.
#
# Needs git, cargo, ferrohealth-perf at its docs/VERSIONS.md pin on PATH and
# a container engine the testkit reaches; the servers' CPU and memory are
# read from /proc, so the gate judges them on Linux alone. No specification
# governs this: our own design.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
readonly ARM=tools/ferrotask-bench/src/perf_arm.rs
readonly WORK=target/perf-run
readonly BASE_TREE=target/perf-base

die() {
  echo "perf-gate: $*" >&2
  exit 2
}

base="${1:-}"
if [ -z "$base" ]; then
  base="$(git describe --tags --abbrev=0 --match 'v*' 'HEAD^' 2>/dev/null)" || die "no v* tag before HEAD"
fi
base="$(git rev-parse --verify "$base^{commit}")" || die "no commit $base"
if ! git cat-file -e "$base:$ARM" 2>/dev/null; then
  # TODO(#991): ferrohealth-perf resolves the base of a run, so no product keeps this rule.
  moved="$(git log --reverse --format=%H "$base..HEAD" -- "$ARM" | head -n 1)"
  [ -n "$moved" ] || die "neither $base nor a commit after it has $ARM"
  echo "perf-gate: $base has no arm preparer; the base is $moved, the first commit with one"
  base="$moved"
fi
echo "perf-gate: base $base, head $(git rev-parse HEAD)"

mkdir -p "$WORK"
if [ ! -d "$BASE_TREE" ]; then
  git worktree add --detach "$BASE_TREE" "$base" >/dev/null
fi
git -C "$BASE_TREE" checkout --quiet --detach "$base"
for tree in . "$BASE_TREE"; do
  cargo build --release --locked --manifest-path "$tree/Cargo.toml" \
    --target-dir "$tree/target/perf-build" -p ferrotask-server -p ferrotask-bench
done

pids=()
# shellcheck disable=SC2329 # the EXIT trap invokes it
stop() {
  for pid in ${pids[@]+"${pids[@]}"}; do
    kill -TERM "$pid" 2>/dev/null || true
  done
  wait
}
trap stop EXIT

# arm NAME TREE PORT: starts the arm and waits for its arm.env.
arm() {
  local name="$1" tree="$2" port="$3" dir="$root/$WORK/$1"
  rm -f "$dir/arm.env"
  mkdir -p "$dir"
  FERROTASK_E2E=1 "$tree/target/perf-build/release/ferrotask-bench" perf-arm \
    --binary "$tree/target/perf-build/release/ferrotask" --dir "$dir" --port "$port" \
    >"$dir/arm.log" 2>&1 &
  pids+=("$!")
}

# value NAME KEY: the KEY line of arm NAME's arm.env.
value() {
  sed -n "s/^$2=//p" "$root/$WORK/$1/arm.env"
}

arm base "$BASE_TREE" 18081
arm head . 18080
for name in base head; do
  for _ in $(seq 1 360); do
    [ -f "$WORK/$name/arm.env" ] && break
    kill -0 "${pids[0]}" "${pids[1]}" 2>/dev/null || die "an arm stopped; see $WORK/*/arm.log"
    sleep 5
  done
  [ -f "$WORK/$name/arm.env" ] || die "the $name arm was not ready within 30 minutes"
done

status=0
ferrohealth-perf ab --plan perf/plan.toml --out-dir "$WORK/report" \
  --base-url "$(value base URL)" --base-pid "$(value base PID)" \
  --base-database-url "$(value base DATABASE_URL)" \
  --base-var "TOKEN=$(value base TOKEN)" --base-var "VERSION=$(value base VERSION)" \
  --base-var "EHR=$(value base EHR)" \
  --head-url "$(value head URL)" --head-pid "$(value head PID)" \
  --head-database-url "$(value head DATABASE_URL)" \
  --head-var "TOKEN=$(value head TOKEN)" --head-var "VERSION=$(value head VERSION)" \
  --head-var "EHR=$(value head EHR)" \
  || status=$?
exit "$status"
