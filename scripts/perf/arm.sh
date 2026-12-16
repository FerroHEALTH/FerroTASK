#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
#
# The arm command of FerroTASK's A/B gate (#871, #991): `ferrohealth-perf
# gate` runs it once per arm, in the arm's tree ($FERROHEALTH_PERF_DIR)
# after its release build. It starts that tree's `ferrotask-bench
# perf-arm`, which seeds a store and serves the tree's `ferrotask`, and
# returns once the arm has written its values file
# ($FERROHEALTH_PERF_VALUES), leaving the arm running; the gate stops it by
# the file's STOP line. No specification governs this: our own design.
set -euo pipefail

port=18080
if [ "$FERROHEALTH_PERF_ARM" = base ]; then
  port=18081
fi
release="$FERROHEALTH_PERF_DIR/target/release"
dir="$FERROHEALTH_PERF_DIR/target/perf-arm"
# The report upload carries the checkout's target/perf, so both arms write
# their diagnostics there.
diagnostics="${GITHUB_WORKSPACE:-$FERROHEALTH_PERF_DIR}/target/perf/arm-$FERROHEALTH_PERF_ARM"
# The arm settles under the idle limit of the plan the gate runs, the
# checkout's, before it publishes its values.
plan="${GITHUB_WORKSPACE:-$FERROHEALTH_PERF_DIR}/perf/plan.toml"
limit=$(awk -F ' *= *' '$1 == "max_transactions_per_second" { print $2; exit }' "$plan")
mkdir -p "$dir"
FERROTASK_E2E=1 nohup "$release/ferrotask-bench" perf-arm --binary "$release/ferrotask" \
  --dir "$dir" --port "$port" --values "$FERROHEALTH_PERF_VALUES" \
  --diagnostics "$diagnostics" --settle-below "$limit" >"$dir/arm.log" 2>&1 &
arm=$!
until [ -s "$FERROHEALTH_PERF_VALUES" ]; do
  if ! kill -0 "$arm" 2>/dev/null; then
    cat "$dir/arm.log" >&2
    exit 1
  fi
  sleep 5
done
