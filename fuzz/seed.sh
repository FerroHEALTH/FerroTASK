#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Fills fuzz/corpus/<target>/ with the seeds of one fuzz target, taken from
# the vendored GDL2 corpora (#53): every guideline for gdl2_reader, and every
# expression string of those guidelines, one per file, for gdl2_expression.
# No specification governs this: our own design.
#
# Usage: fuzz/seed.sh gdl2_reader|gdl2_expression
# Exit 0 when the seeds are written, 2 on a usage error. Requires: jq.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
target="${1:-}"
case "$target" in
  gdl2_reader | gdl2_expression) ;;
  *)
    echo "usage: $0 gdl2_reader|gdl2_expression" >&2
    exit 2
    ;;
esac
out="$root/fuzz/corpus/$target"
mkdir -p "$out"
n=0
while IFS= read -r -d '' file; do
  if [[ "$target" == gdl2_reader ]]; then
    n=$((n + 1))
    cp "$file" "$out/guideline-$n.json"
  else
    while IFS= read -r line; do
      n=$((n + 1))
      jq -j . <<< "$line" > "$out/expression-$n.txt"
    done < <(jq -c '(.definition.pre_conditions[]?), (.definition.default_actions[]?), (.definition.rules[]? | .when[]?, .then[]?), (.definition.data_bindings[]?.predicates[]?)' "$file" 2> /dev/null || true)
  fi
done < <(find "$root/docs/specs/gdl-guideline-models/guidelines" "$root/docs/specs/gdl2-test-resources" -name '*.gdl2.json' -print0)
echo "seed: $n seeds for $target in fuzz/corpus/$target"
