#!/usr/bin/env bash
# Fails if the number of unique third-party crates exceeds the budget in
# DEPENDENCIES.md. Counts the host platform only; CI runs it on every OS.
set -euo pipefail
cd "$(dirname "$0")/.."

budget=$(grep -oE 'Budget: [0-9]+' DEPENDENCIES.md | head -n1 | grep -oE '[0-9]+' || true)
if [[ -z "$budget" ]]; then
  echo "error: no 'Budget: N' line found in DEPENDENCIES.md" >&2
  exit 2
fi

crates=$(cargo tree --workspace -e normal,build,dev --prefix none \
  | awk '{print $1}' \
  | grep -v '^apiproof' \
  | sort -u)
count=$(printf '%s\n' "$crates" | grep -c . || true)

echo "dependency count: $count (budget $budget)"
if (( count > budget )); then
  echo "error: dependency budget exceeded. Crates:" >&2
  printf '  %s\n' $crates >&2
  exit 1
fi
