# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

# apiproof

Language-agnostic API testing and docs for AI agents. Rust workspace; see docs/PLAN.md (phases) and docs/SPEC.md (formats).

**Current state:** Phase 0 done: workspace, SPEC.md v0.1, fixtures and CI exist; the three product crates are still stubs. Check PLAN.md's checkboxes to see which phase is next.

## Rules
- Small dependencies only. tokio is the only async runtime; no frameworks. Ask before adding any crate, and record it in DEPENDENCIES.md. PLAN.md's "Dependency policy" table lists the pre-approved crates (serde/serde_json with `preserve_order`, reqwest with rustls and default features off, lexopt, regex-lite); JSONPath, `{{var}}` templating, diffing and JUnit XML are written in-house.
- SPEC.md is the contract. If a change affects a file format, update SPEC.md in the same PR.
- Never execute JavaScript. Assertions are data (x-assert).
- Never write secrets to disk; redaction runs before every write.
- Output files are deterministic: stable key order, 2-space indent, trailing newline.
- apiproof-core has no CLI or printing code; apiproof-cli only parses args and formats output.

## Commands
- cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
- cargo test --workspace
- cargo test -p <crate> <test_name>   # single test, e.g. -p apiproof-fixture-server user_lifecycle
- bash scripts/dep-budget.sh   # dependency budget check (budget lives in DEPENDENCIES.md)
- cargo run -p apiproof-fixture-server -- --port 8787   # fixture API by hand; tests use apiproof_fixture_server::spawn()
- cargo run -p apiproof-cli -- run --env local tests/fixtures/basic   # once Phase 2 lands

## Architecture (see PLAN.md "Layout")
- `crates/apiproof-core`: model, lint, JSONPath, templating, assertions, runner. Must stay usable without the CLI, because a later MCP server will reuse it.
- `crates/apiproof-cli`: the binary.
- `crates/apiproof-viewer`: hand-written static server on `tokio::net::TcpListener` serving `ui/` (vanilla HTML/CSS/JS, embedded with `include_str!`/`include_bytes!`, no build step, no CDN).
- `tests/fixtures/`: project-shaped fixtures (`basic`, `folders-vars`, `matchers`, `postman-export`, `invalid`) plus `server/`, the `apiproof-fixture-server` crate (hand-written HTTP/1.1 on tokio; routes and test credentials are documented in its `lib.rs`). Fixture JSON must stay canonical; `server/tests/fixtures_format.rs` enforces it. See `tests/fixtures/README.md`.
- Storage is Postman Collection v2.1 JSON with `x-*` extensions (`x-assert`, `x-volatile`, `x-meta`). Unknown fields are kept via `#[serde(flatten)] extra` so a real Postman export round-trips byte-identical.
- The repo is the source of truth. Postman is only an export target (`export-postman` generates `pm.test` scripts); edits made in Postman are not imported back.
- Variable precedence: CLI `--var` > captured values > environment + its secrets file > collection variables.
- Exit codes: 0 passed, 1 tests failed, 2 config/lint error, 3 network error.
- Safety: requests only go to `allowed_hosts` (localhost by default); DELETE/PUT/PATCH to non-local hosts need confirmation or `--yes`.

## Working style
- One phase per session. Plan first and wait for approval.
- Write tests alongside the code; integration tests use the fixture server, never the network.
- Tick tasks in docs/PLAN.md when they're done.
