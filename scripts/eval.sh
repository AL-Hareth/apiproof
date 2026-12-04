#!/usr/bin/env bash
# Scores an agent's apiproof project for one example app (examples/README.md).
#
#   scripts/eval.sh APP APP_DIR [BASE_URL]
#
# APP is an app under examples/ (express, fastapi); its answer key is
# examples/APP/eval/expected-inventory.json. APP_DIR is the scratch copy the
# agent worked in, holding its .apiproof/. The app must be running. BASE_URL,
# when given, overrides the project's base_url for the run.
#
# Prints lint errors, run results, inventory recall (expected endpoints the
# agent recorded) and true coverage (expected endpoints the collection tests,
# using the answer key, not the agent's own inventory). Exits 0 after
# scoring, or 2 on a usage or setup error. Needs python3 to read the JSON.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"

usage() {
    echo "usage: scripts/eval.sh APP APP_DIR [BASE_URL]   (APP: express or fastapi)" >&2
    exit 2
}

[ $# -ge 2 ] && [ $# -le 3 ] || usage
app="$1"
app_dir="$2"
base_url="${3:-}"
key="$repo/examples/$app/eval/expected-inventory.json"
project="$app_dir/.apiproof"

[ -f "$key" ] || { echo "error: no answer key at $key" >&2; usage; }
[ -d "$project" ] || { echo "error: no .apiproof/ in $app_dir" >&2; exit 2; }
command -v python3 >/dev/null || { echo "error: python3 is required" >&2; exit 2; }

apiproof="${APIPROOF:-$repo/target/release/apiproof}"
if [ ! -x "$apiproof" ]; then
    echo "building apiproof (release)..." >&2
    cargo build --release -q -p apiproof-cli --manifest-path "$repo/Cargo.toml"
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# Each command's JSON goes to a file; a non-zero exit is part of the score.
"$apiproof" lint "$project" --format json > "$work/lint.json" || true
run_args=(run "$project" --format json)
if [ -n "$base_url" ]; then
    run_args+=(--var "base_url=$base_url")
fi
set +e
"$apiproof" "${run_args[@]}" > "$work/run.json"
run_exit=$?
set -e

# True coverage: the agent's project with the answer key as its inventory.
mkdir "$work/keyed"
for entry in "$project"/*; do
    [ "$(basename "$entry")" = "runs" ] || cp -R "$entry" "$work/keyed/"
done
cp "$key" "$work/keyed/inventory.json"
"$apiproof" coverage "$work/keyed" --format json > "$work/coverage.json" || true

python3 - "$app" "$key" "$project/inventory.json" "$work" "$run_exit" <<'PY'
import json
import re
import sys

app, key_path, inventory_path, work, run_exit = sys.argv[1:]


def load(path):
    try:
        with open(path) as file:
            return json.load(file)
    except (OSError, ValueError):
        return None


def shape(endpoint):
    """Method and path with parameter names erased: /notes/{id} == /notes/{note_id}."""
    return endpoint["method"], re.sub(r"\{[^}]*\}", "{}", endpoint["path"])


expected = load(key_path)["endpoints"]
lint = load(f"{work}/lint.json") or {}
run = load(f"{work}/run.json") or {}
coverage = load(f"{work}/coverage.json") or {}
inventory = load(inventory_path) or {}

recorded = {shape(endpoint) for endpoint in inventory.get("endpoints", [])}
found = [endpoint for endpoint in expected if shape(endpoint) in recorded]
recall = 100 * len(found) // len(expected)

lint_errors = lint.get("errors", "?")
print(f"app:            {app}")
print(f"lint:           {lint_errors} errors, {lint.get('warnings', '?')} warnings")
if "passed" in run:
    print(
        f"run:            {run['passed']} passed, {run['failed']} failed, "
        f"{run['network_errors']} network errors, {run['not_run']} not run (exit {run_exit})"
    )
    run_ok = run_exit == "0"
else:
    codes = sorted({d["code"] for d in run.get("diagnostics", [])})
    print(f"run:            stopped before sending (exit {run_exit}): {', '.join(codes) or 'no output'}")
    run_ok = False
print(f"inventory:      {len(found)}/{len(expected)} expected endpoints recorded (recall {recall}%)")

if "total" in coverage:
    covered, total, percent = coverage["covered"], coverage["total"], coverage["percent"]
    print(f"true coverage:  {covered}/{total} expected endpoints tested ({percent}%)")
    for endpoint in coverage["untested"]:
        print(f"  untested:     {endpoint['method']} {endpoint['path']}")
else:
    percent = 0
    codes = sorted({d["code"] for d in coverage.get("diagnostics", [])})
    print(f"true coverage:  not computed: {', '.join(codes) or 'no output'}")

met = percent >= 90 and run_ok and lint_errors == 0
print(f"target met:     {'yes' if met else 'no'} (>= 90% true coverage, every item passed, no lint errors)")
PY
