# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

# apiproof

Language-agnostic API testing and docs for AI agents. Rust workspace; see docs/PLAN.md (phases) and docs/SPEC.md (formats).

**Current state:** Phases 0–7 done: `apiproof-core` has the collection model, x-assert model, JSONPath, lint, init, templating, the runner, redaction, recording, `site` (the viewer's data), `inventory` (strict `inventory.json` parsing, path normalization, endpoint matching), `endpoints`, `coverage`, `scaffold`, `postman` (the Postman export), `drift` (`diff`) and `gate` (`check`); the CLI has `lint`, `init`, `inventory add|list`, `add`, `coverage`, `run` (with `--record`), `serve`, `build`, `export-postman`, `diff` and `check`. `skill/apiproof/` holds the agent skill, and `examples/` the Express and FastAPI eval apps. Phase 8 is done apart from steps that need the maintainer: `.github/workflows/release.yml` publishes binaries for six targets on `v*` tags plus a Homebrew formula (`scripts/homebrew-formula.sh`), `install.sh` / `install.ps1` install them (plus the skill), the CLI package is named `apiproof` and is ready for crates.io (not yet published), `plugin/` is the Claude Code plugin (listed by `.claude-plugin/marketplace.json`; its `skills/apiproof/` must stay identical to `skill/apiproof/`), and `.github/workflows/docs-site.yml` builds the demo site for Pages. Check PLAN.md's checkboxes to see what's left: Spring and Laravel example apps, publishing, and the demo GIF.

## Rules
- Small dependencies only. tokio is the only async runtime; no frameworks. Ask before adding any crate, and record it in DEPENDENCIES.md. PLAN.md's "Dependency policy" table lists the pre-approved crates (serde/serde_json with `preserve_order`, reqwest with rustls and default features off, lexopt, regex-lite); JSONPath, `{{var}}` templating, diffing, JUnit XML, UTC timestamps (`clock.rs`, no date crate), the viewer's HTTP server and its Markdown subset (`site/markdown.rs`) are written in-house. `scripts/dep-budget.sh` fails CI when unique third-party crates exceed the budget in DEPENDENCIES.md (110; reqwest + rustls already bring ~97), so check `cargo tree --workspace -e normal,build,dev` (what the script counts, dev-dependencies included) before proposing a crate; raising the budget needs a reason in the PR description.
- SPEC.md is the contract. If a change affects a file format, update SPEC.md in the same PR and add a line to its §12 changelog.
- Never execute JavaScript. Assertions are data (x-assert).
- Never write secrets to disk; redaction runs before every write.
- Output files are deterministic: stable key order, 2-space indent, trailing newline.
- apiproof-core has no CLI or printing code; apiproof-cli only parses args and formats output.
- Errors are for agents. Every error or warning apiproof reports (lint, run, record, CLI usage) is an `apiproof_core::Diagnostic` with a stable `code`, location (`file`, `item_path`, `item_index`, `field`, `pointer`, `line`/`column` when known), a one-sentence `message`, `expected`, `found`, a concrete `hint` (copy-pasteable JSON where possible, "did you mean" for near misses), and a `spec` anchor. Report every problem in one pass, in document order, and offer `--format json`. New codes go in `diagnostic::codes::ALL` and SPEC.md §13 in the same PR (`crates/apiproof-core/tests/lint.rs` enforces it). Never emit a bare string error.
- Readable code over clever code. The owner reviews every line, so write Rust a newcomer can follow top to bottom (`config.rs`, `assert.rs` and `model.rs` show the style):
  - One job per function, named for what it checks (`check_env_name`, `parse_volatile`) and given a one-line doc comment. Split any function longer than about 60 lines, or nested more than two levels deep.
  - Build each diagnostic in a named `fn ..._error(...) -> Diagnostic`, not a closure.
  - Use a plain `match` and return early. Avoid let-chains (`if let … && …`), `let … else`, `bool::then`/`then_some`, and `Option`/iterator chains longer than one adapter. One `?`, `.map(...)` or `.any(...)` is fine, and so is anything clippy asks for.
  - Use full names (`entry`, `fields`, `loc`), not `v`, `o`, `e` or `at`. Put long example strings in a `const`.

## Commands
Stable toolchain (`rust-toolchain.toml`), edition 2024.
- cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings   # CI uses `cargo fmt --all --check` and runs on Linux, macOS and Windows
- cargo test --workspace
- cargo test -p <crate> <test_name>   # single test, e.g. -p apiproof-fixture-server user_lifecycle
- bash scripts/dep-budget.sh   # dependency budget check (budget lives in DEPENDENCIES.md)
- scripts/eval.sh express ~/scratch/express   # score an agent's project for an example app (examples/README.md); needs the app running and python3
- cargo run -p apiproof-fixture-server -- --port 8787   # fixture API by hand; tests use apiproof_fixture_server::spawn()
- cargo run -p apiproof -- lint tests/fixtures/invalid/unknown-operator.json   # see diagnostics; add --format json
- cargo run -p apiproof -- run tests/fixtures/basic --var base_url=http://127.0.0.1:8787   # with the fixture server running; add --format json
- cargo run -p apiproof -- serve tests/fixtures/basic   # viewer on http://127.0.0.1:8780/; `build tests/fixtures/basic --out target/site` for the static export
- cargo run -p apiproof -- coverage tests/fixtures/basic   # inventory vs. collection; `inventory list`, `add` and `inventory add` take the same PATH
- cargo package -p apiproof-core -p apiproof-viewer -p apiproof   # check the crates.io packages (never `cargo publish` without the maintainer)
- bash scripts/homebrew-formula.sh v0.1.0 dist/SHA256SUMS   # the Homebrew formula for a release
- cp -r skill/apiproof plugin/skills/   # after editing the skill; a test checks the plugin's copy
- APIPROOF_DOWNLOAD_URL=<dir> APIPROOF_INSTALL_DIR=<tmp>/bin APIPROOF_SKILL_DIR=<tmp>/skill sh install.sh   # test the installer against local assets (apiproof-<target>.tar.gz, apiproof-skill.tar.gz, SHA256SUMS)
- APIPROOF_UPDATE_SNAPSHOTS=1 cargo test -p apiproof-core --test site   # rewrite crates/apiproof-core/tests/snapshots/site-basic.json after an intended change to site.json (`--test postman` for the generated Postman scripts)
- scripts/newman-check.sh   # export the fixtures and run them in Newman against a fresh fixture server; needs Node (npx) or NEWMAN=<binary>

## Architecture (see PLAN.md "Layout")
- `crates/apiproof-core`: model, lint, JSONPath, templating, assertions, runner. Must stay usable without the CLI, because a later MCP server will reuse it. A run is `runner::load_run` (load, lint, filters, scope, preflight: nothing sent on error), then `execute::execute` (async, per item: `vars` → `safety` → `http` → `check`/`matcher`), producing a `RunOutput` (report + raw request/response `Exchange`s + final scope), then `save::finish_run` (build a `redact::Redactor`, `record` examples/`x-meta` into the stored tree with `--record`, write `runlog` to `runs/`, mask the report). `Exchange`s hold unredacted secrets: anything written goes through the `Redactor` first. The core never prompts: the CLI asks about `RunPlan::confirmations()`.
- `crates/apiproof-cli`: the binary (package `apiproof`, so `cargo run -p apiproof`).
- `crates/apiproof-viewer`: `serve` (hand-written HTTP/1.1 on `tokio::net::TcpListener`, 127.0.0.1 only) and `build` (static export). The UI in `crates/apiproof-viewer/ui/` is vanilla HTML/CSS/JS, embedded with `include_str!`, no build step, no CDN, and only renders: everything it shows (plain-language checks, Markdown descriptions as escaped HTML, curl commands, inventory source matching, run-log durations) is computed in `apiproof_core::site` into one `site.json` (SPEC.md §15). UI edits need a rebuild (and a `serve` restart), since the assets are embedded. The viewer never reads `*.secrets.json`.
- `skill/apiproof/`: the agent skill (`SKILL.md`, `references/x-assert.md`, `references/discovery.md`). Every ```json example in it must stay valid (`crates/apiproof-core/tests/skill.rs`) and every `` `apiproof <command>` `` it mentions must exist (`every_command_in_the_skill_exists` in `cli.rs`), so update it with any CLI or format change.
- `examples/`: the same notes API in Express and FastAPI, for skill evals; outside the Cargo workspace and CI. Each app's `eval/expected-inventory.json` is its answer key, checked against the app's code by `example_answer_keys_are_valid` in `tests/skill.rs`, so moving a route means updating the key. Never give the key to the agent being evaluated.
- `tests/fixtures/`: project-shaped fixtures (`basic`, `folders-vars`, `matchers`, `postman-export`, `invalid`, which also holds the `bad-inventory/` project) plus `server/`, the `apiproof-fixture-server` crate (hand-written HTTP/1.1 on tokio; routes and test credentials are documented in its `lib.rs`). Fixture JSON must stay canonical; `server/tests/fixtures_format.rs` enforces it. Fixture environments point `base_url` at `http://localhost:8787` and tests override it with the spawned server's address. The fixtures' `*.secrets.json` files hold test-only values and are committed on purpose (gitignored everywhere else). See `tests/fixtures/README.md`.
- Loading and saving go through `apiproof_core::json` (canonical form, SPEC.md §11; LF line endings via `.gitattributes`). `serde_json::Value` has no positions, so `positions.rs` rescans the source text to map JSON pointers to `line`/`column` for diagnostics.
- Storage is Postman Collection v2.1 JSON with `x-*` extensions (`x-assert`, `x-volatile`, `x-meta`). The stored form is the loaded `serde_json::Value` tree (`preserve_order` + `arbitrary_precision`), saved back as-is, so a real Postman export round-trips byte-identical. `model::parse_collection` builds a read-only typed view with hand-written parsers that also emit lint diagnostics; nodes carry their `item` index path. Later phases write results into the tree in place (existing keys stay put, new keys append). Don't switch to derive + `#[serde(flatten)]` for collections: it reorders known keys on save. serde derive is fine for `apiproof.json`, environments and reports.
- The repo is the source of truth. Postman is only an export target (`export-postman` generates `pm.test` scripts); edits made in Postman are not imported back.
- Variable precedence: CLI `--var` > captured values > environment + its secrets file > collection variables.
- Exit codes: 0 passed, 1 tests failed, 2 config/lint error, 3 network error.
- Safety: requests only go to `allowed_hosts` (localhost by default); DELETE/PUT/PATCH to non-local hosts need confirmation or `--yes`.

## Working style
- One phase per session. Plan first and wait for approval.
- Write tests alongside the code; integration tests use the fixture server, never the network. They live in `crates/apiproof-core/tests/` (`lint`, `roundtrip`, `run`, `record`, `site`, `coverage`, `skill`), `crates/apiproof-viewer/tests/viewer.rs`, `crates/apiproof-cli/tests/cli.rs` and `tests/fixtures/server/tests/` (`routes`, `fixtures_format`). Some tests run fixtures in place (leaving logs in `tests/fixtures/*/runs/`), so tests that depend on run logs copy the fixture first.
- Tick tasks in docs/PLAN.md when they're done.
- Releases: bump the workspace version, then push a `v<version>` tag; `release.yml` refuses a tag that doesn't match. "Run workflow" on Release is a dry run (builds + installer tests, no publish). Asset names stay versionless (`apiproof-<target>.tar.gz`, `apiproof-skill.tar.gz`, `SHA256SUMS`) because the install scripts fetch `releases/latest/download/<asset>`; change the scripts, the workflow and the README's asset table together. See CONTRIBUTING.md "Releasing".
- Each phase lands as its own PR; update the "Current state" line above when a phase is done.
