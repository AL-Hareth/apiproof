#!/usr/bin/env bash
# Exports each runnable fixture with `apiproof export-postman` and runs it
# with Newman against a fresh fixture server, so the generated pm.test
# scripts are checked by Postman's own runtime. Needs Node.js; Newman is
# run with npx unless NEWMAN points at a binary. Not part of `cargo test`,
# because it needs Node and the network loopback.
#
#   scripts/newman-check.sh            # basic, folders-vars, matchers
#   NEWMAN=/path/to/newman scripts/newman-check.sh matchers
set -euo pipefail
cd "$(dirname "$0")/.."

port=${PORT:-8787}
newman=${NEWMAN:-"npx --yes newman@6"}
fixtures=("$@")
if (( ${#fixtures[@]} == 0 )); then
  fixtures=(basic folders-vars matchers)
fi

cargo build --quiet -p apiproof-cli -p apiproof-fixture-server
out=$(mktemp -d)
server_pid=""
stop_server() {
  if [[ -n "$server_pid" ]]; then
    kill "$server_pid" 2>/dev/null || true
    wait "$server_pid" 2>/dev/null || true
    server_pid=""
  fi
}
trap 'stop_server; rm -rf "$out"' EXIT

# The fixture server keeps state, so each fixture gets a fresh one.
start_server() {
  ./target/debug/fixture-server --port "$port" >/dev/null 2>&1 &
  server_pid=$!
  for _ in $(seq 50); do
    if curl -fsS "http://127.0.0.1:$port/health" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.1
  done
  echo "error: the fixture server didn't start on port $port" >&2
  exit 2
}

# Secrets files are never exported; pass their values to Newman instead.
secret_args() {
  local secrets="tests/fixtures/$1/environments/local.secrets.json"
  if [[ -f "$secrets" ]]; then
    node -e '
      const values = require(process.argv[1]).values || [];
      for (const v of values) console.log("--env-var\n" + v.key + "=" + v.value);
    ' "$PWD/$secrets"
  fi
}

failed=0
for fixture in "${fixtures[@]}"; do
  echo "== $fixture"
  ./target/debug/apiproof export-postman "tests/fixtures/$fixture" --out "$out/$fixture.json" >/dev/null
  mapfile -t extra < <(secret_args "$fixture")
  start_server
  if ! $newman run "$out/$fixture.json" \
      -e "tests/fixtures/$fixture/environments/local.json" \
      "${extra[@]}" --reporters cli --color off; then
    failed=1
  fi
  stop_server
done
exit "$failed"
