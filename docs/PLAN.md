# API Testing Harness — Multi-Phase Build Plan

Dec 2, 2026 · @Alhareth

Build the tool in nine phases. Each phase ends with something that works and can be tested, so you can stop after any of them and still have a usable tool.

## How to use this plan with Claude Code

1. Export this doc to Markdown and commit it as `docs/PLAN.md`. Copy the CLAUDE.md starter (below) to the repo root.
2. Run one phase per session. Start with: *"Read docs/PLAN.md and docs/SPEC.md. Plan Phase N in plan mode. Don't write code until I approve the plan."*
3. Review the plan against the phase's acceptance criteria, then let it build.
4. Before closing the session, have it tick the phase's tasks in PLAN.md and record any spec changes in SPEC.md.
5. Open one PR per phase so each diff stays reviewable.

## Locked decisions

| Area | Decision |
| --- | --- |
| Language | Rust (stable), single binary, no runtime needed |
| Storage format | Postman Collection v2.1 JSON, plus an `x-assert` extension on each request item |
| Source of truth | The repo. Postman is a viewer and runner only; edits made in Postman aren't round-tripped in the MVP |
| Assertions | Declarative data in `x-assert`. The core never executes JavaScript |
| Postman tests | Generated on demand by `apiproof export-postman` (`pm.test` scripts in a separate output file) |
| Docs | Built from saved example responses recorded by real runs. No OpenAPI anywhere |
| Viewer | Own web UI built into the binary: `serve` for local browsing, `build` to export a static site |
| Agent interface | A skill first; the CLI does all the deterministic work. MCP comes later and stays optional |
| Errors | Written for agents: every error is a diagnostic with a stable code, exact location, expected/found, a concrete fix and a SPEC anchor, all reported in one pass and available as JSON (SPEC.md §13) |
| Collection storage | The loaded JSON tree is the stored form and is saved back as-is; the typed model is a read-only view parsed from it, so nothing is reordered or lost |

### Dependency policy

Allowed: small, focused crates (parsers, TLS, small HTTP clients), plus tokio as the one async runtime. Not allowed: frameworks, other async runtimes, or anything that pulls in a large dependency tree. Every new crate needs a line in `DEPENDENCIES.md` explaining why it's there. CI runs `cargo tree` and fails if the dependency count goes over a budget you set.

| Need | Proposed crate | Why / alternative |
| --- | --- | --- |
| JSON | `serde` + `serde_json` (with `preserve_order`) | Standard parser. Key order stays stable, so diffs stay clean |
| HTTP client | `reqwest` (rustls, default features off) on `tokio` | Standard async client. Makes parallel runs easy later. Stays lean with default features off |
| CLI args | `lexopt` | Tiny. Use `clap` only if the subcommands grow complex |
| Regex assertions | `regex-lite` | Much smaller than `regex`, and enough for assertions |
| Viewer server | Hand-written on `tokio::net::TcpListener` | It only serves static files plus one JSON endpoint |
| UI assets | `include_str!` / `include_bytes!` | Built into std. The UI is vanilla HTML/CSS/JS with no build step |
| JSONPath, `{{var}}` templating, diffing, JUnit XML | Written in-house | Each one is small and central to the product |

## Layout

### This project's repo

One Cargo workspace. The core library stays usable without the CLI, so the MCP server can reuse it later.

```
apiproof/
  Cargo.toml              # workspace
  crates/
    apiproof-core/        # model, lint, jsonpath, templating, assertions, runner
    apiproof-cli/         # binary: arg parsing and output formatting only
    apiproof-viewer/      # static server + embedded UI assets
      ui/                 # vanilla HTML/CSS/JS, embedded at compile time (inside the crate so it can be published)
  skill/apiproof/         # SKILL.md + references/
  plugin/                 # Claude Code plugin bundle (Phase 8)
  tests/fixtures/         # sample collections + a tiny test API server
  examples/               # sample apps in several languages for skill evals
  docs/PLAN.md  docs/SPEC.md  DEPENDENCIES.md  CLAUDE.md
```

### What `apiproof init` creates in a user's project

```
.apiproof/
  apiproof.json           # project config: name, default env, allowed hosts, redaction rules
  collection.json         # Postman v2.1 + x-assert, the source of truth
  environments/
    local.json            # Postman environment format; committed, no secrets
    local.secrets.json    # gitignored
  inventory.json          # endpoints the agent found: method, path, source file:line
  runs/                   # run logs and reports, gitignored
  site/                   # output of `apiproof build`, gitignored by default
```

## Phases

Phases 0–4 deliver the MVP: a CLI that runs tests and a viewer that shows docs. Phase 5 makes it agent-native. Phases 6–8 are about polish and distribution.

### Phase 0 — Foundations and spec

Goal: lock the file formats before writing any code.

- [x] Set up the Cargo workspace with the three crates, rustfmt, clippy (`-D warnings`), and CI on Linux, macOS and Windows
- [x] Write `docs/SPEC.md`: which parts of Postman v2.1 are supported, the full `x-assert` grammar, `apiproof.json`, `inventory.json`, environment files, the variable precedence order, and exit codes
- [x] Write `DEPENDENCIES.md` and add the CI dependency-budget check
- [x] Add `tests/fixtures/`: 3–5 sample collections and a tiny test HTTP server on tokio (used by integration tests, so no network)
- [x] Choose a license (MIT/Apache-2.0 dual is the Rust norm) and write CONTRIBUTING.md

Done when: CI is green on all three OSes, and SPEC.md has example JSON for every construct.

### Phase 1 — Data model, lint, init

Goal: read, validate and write collections without losing anything.

- [x] Typed model for the supported subset (parsed from the JSON tree, see Locked decisions): collection, folders (`item` nested), request, url, header, body (raw, urlencoded; form-data later), variables, saved `response` examples, events
- [x] Keep unknown fields, so loading and saving a real Postman export changes nothing (the JSON tree is the stored form; derive + `#[serde(flatten)]` was dropped because it reorders known keys)
- [x] Typed model for `x-assert`: `status`, `headers`, `body` (JSONPath → matcher), `capture`, `duration_ms`, `schema_lite` (type and required keys)
- [x] `apiproof lint`: errors include the item's path (`Users/Create user`), the field, and a fix hint. Add `--format json` so agents can parse the output
- [x] `apiproof init`: creates `.apiproof/` and adds the gitignore entries
- [x] Round-trip tests: load and save each fixture plus a real Postman export, and get byte-identical output after normalization

Done when: lint catches every malformed fixture with a clear message, and round-trips cause no diff.

### Phase 2 — Runner

Goal: `apiproof run` runs the collection against a live API and reports the results.

- [x] `{{var}}` resolution. Precedence: CLI `--var`, then captured values, then the environment plus its secrets file, then collection variables. Fail on unresolved variables with the item path
- [x] JSONPath subset parser and evaluator: `$`, `.key`, `['key']`, `[n]`, `[-n]`, `[*]`, `..key`. Leave filters out of the MVP
- [x] Matchers: equals, `exists`, `absent`, `type:string|number|…`, `contains`, `regex:`, `< > <= >=`, `len`, `one_of`
- [x] Send requests with `reqwest on tokio`: timeouts, redirects off by default, TLS on, `--insecure` as an explicit opt-in
- [x] Run in document order with captures passing between requests. Filter with `--folder` and `--item`. Add `--bail`
- [x] Safety: only send to hosts listed in `allowed_hosts` (localhost by default); anything else needs `--allow-host`. Ask for confirmation before DELETE, PUT and PATCH against non-local hosts unless `--yes` is passed
- [x] Reporters: human output with colors and a diff on failure, `--format json`, and `--junit path.xml`
- [x] Exit codes: 0 all passed, 1 tests failed, 2 config or lint error, 3 network error

Done when: the fixture suite passes against the test server, and failures show expected vs. actual with the JSONPath.

### Phase 3 — Recording and logs

Goal: passing runs write real responses back into the collection as docs examples.

- [x] `run --record`: for each passing request, add or replace one saved example per status code (`originalRequest`, `code`, `header`, `body`)
- [x] Redaction before anything is written: `Authorization`, `Cookie`, `Set-Cookie`, plus rules from `apiproof.json` (header names, JSONPath body fields, regexes). Secret values are never written to disk
- [x] Volatile-field handling: `x-volatile` JSONPaths (IDs, timestamps) are replaced with stable placeholders, so re-recording doesn't churn git
- [x] Store `x-meta` per item: last verified time, pass/fail, duration. Store it per collection for the run summary (durations moved to the run log so `x-meta` only changes on a real change; SPEC §4.2)
- [x] Write full run logs to `runs/<timestamp>.json` (redacted) for debugging
- [x] Deterministic output: stable key order, 2-space indent, trailing newline

Done when: recording twice in a row with no API changes produces no git diff, and a grep for the fixture's secret token finds nothing on disk.

### Phase 4 — Viewer

Goal: a clean, readable docs UI. This completes the MVP.

- [x] `apiproof serve [--port]`: a tokio TcpListener that serves embedded assets and `/site.json` (the ready-to-render data built from the collection; SPEC §15). It reloads when the files change (the page polls `/revision`)
- [x] `apiproof build --out site/`: a static export with the collection inlined, ready for GitHub Pages
- [x] Layout: a sidebar tree of folders and requests with method badges, plus search
- [x] Endpoint page, top to bottom: name and description (Markdown), method and URL, a request example, then response examples as tabs by status code (200, 400, 401, 404)
- [x] Trust signals: a pass/fail badge, "verified 2 days ago", duration (from the newest run log, since Phase 3 moved durations out of `x-meta`), and the source `file:line` from `inventory.json`
- [x] A "Copy as curl" button with an environment picker; secrets show as `{{token}}`
- [x] Assertions shown in plain language: "returns 201; `email` equals the input"
- [x] Dark and light themes, keyboard navigation, no external CDN, works offline

Done when: a fixture collection renders as a site you'd be happy to share, and the static build works when opened from `file://`.

### Phase 5 — Agent skill and inventory

Goal: any coding agent can point at a repo and produce a working, recorded collection.

- [x] `skill/apiproof/SKILL.md`: the workflow (discover → inventory → write items → lint → run → record → build), rules for what to test per endpoint (happy path, validation error, missing or invalid auth, not found, and the main business rule), and safety rules (never add hosts to allowed hosts on its own, never write secrets)
- [x] `references/x-assert.md`: a compact grammar plus examples, written for agents
- [x] `references/discovery.md`: where routes live in Express, Fastify, NestJS, FastAPI, Flask, Django/DRF, Rails, Laravel, Spring, ASP.NET, Gin/Echo, Axum/Actix, and Phoenix
- [x] `apiproof inventory add|list`: the agent records endpoints with source file:line, and the CLI validates the format (lint now validates `inventory.json` strictly; SPEC §6, §16.1)
- [x] `apiproof coverage`: inventory vs. collection. Lists untested endpoints and items with no matching endpoint. Has JSON output
- [x] `apiproof add`: scaffolds a valid item from method + path, so the agent edits a correct template instead of writing JSON from scratch
- [x] Evals: run the skill against `examples/` and record coverage and lint-pass rate per app. Express and FastAPI apps, answer keys and `scripts/eval.sh` are in place (Phase 5b); results go in `examples/README.md`
- [ ] Spring and Laravel versions of the example app, with answer keys

Done when: on each example app, a fresh agent session reaches at least 90% endpoint coverage with all tests passing, without manual edits.

### Phase 6 — Postman export

Goal: teams can still use Postman.

- [x] `apiproof export-postman --out file.json`: copies the collection and turns each `x-assert` into equivalent `pm.test` scripts (`pm.response.to.have.status`, `pm.expect(json.email).to.eql(…)`, `pm.environment.set` for captures)
- [x] Optional: strip the `x-*` fields from the export (`--strip-extensions`)
- [x] Golden tests: snapshot the generated scripts for every matcher type (`crates/apiproof-core/tests/postman.rs`)
- [ ] Manual check: import into Postman and run the collection, and the results match `apiproof run` (checked with Newman 6 against the fixture server: `scripts/newman-check.sh`, 0 failures for basic, folders-vars and matchers, and every deliberately broken check fails; the Postman app itself is still to be tried by hand)
- [x] Write down in SPEC.md that edits made in Postman aren't imported back in the MVP (§17)

Done when: the fixture export runs green in Postman and Newman.

### Phase 7 — Drift detection and CI

Goal: the docs can't go stale without someone noticing.

- [x] `apiproof diff`: compares the last two recorded examples per item and reports added, removed or changed fields and status codes (compares the newest run log with the recorded examples; shape only, see SPEC §18.1)
- [x] `apiproof check`: lint + coverage + run in one command for CI, with configurable thresholds (`--min-coverage 80`, plus `--drift`)
- [x] A GitHub Actions example: start the app, run `apiproof check --junit`, and upload `site/` as an artifact or Pages deploy (`examples/ci/github-actions.yml`)
- [x] Skill update: after changing route code, the agent runs `coverage` and updates items

Done when: a PR that adds an endpoint without a test fails CI with a clear message.

### Phase 8 — Distribution and launch

Goal: one-line install for people and for agents.

- [x] Prebuilt binaries for Linux, macOS and Windows (x86\_64 + arm64) on GitHub Releases; `cargo install apiproof`; a Homebrew tap (`.github/workflows/release.yml` builds all six targets on `v*` tags and attaches a Homebrew formula from `scripts/homebrew-formula.sh`; `install.sh` / `install.ps1` install them with the skill; the CLI package is renamed `apiproof` and `cargo package` passes for all three crates. Still to do by the maintainer: `cargo publish`, and creating the tap repository)
- [x] `plugin/`: a Claude Code plugin bundling the skill plus slash commands (`/api-discover`, `/api-test`, `/api-docs`), listed by `.claude-plugin/marketplace.json`; a test keeps its skill copy identical to `skill/apiproof/`
- [x] A docs site for the project, built with `apiproof build` on its own example collection (`.github/workflows/docs-site.yml`, from the basic fixture's recorded examples; deploys once Pages is turned on and `DOCS_SITE` is set)
- [ ] A README with a demo GIF going from repo to agent run to shared docs site

Done when: someone new goes from install to a viewer showing their own API in under 10 minutes.

## CLAUDE.md starter

Copy this to the repo root at the start of Phase 0.

```markdown
# apiproof

Language-agnostic API testing and docs for AI agents. Rust workspace; see docs/PLAN.md (phases) and docs/SPEC.md (formats).

## Rules
- Small dependencies only. tokio is the only async runtime; no frameworks. Ask before adding any crate, and record it in DEPENDENCIES.md.
- SPEC.md is the contract. If a change affects a file format, update SPEC.md in the same PR.
- Never execute JavaScript. Assertions are data (x-assert).
- Never write secrets to disk; redaction runs before every write.
- Output files are deterministic: stable key order, 2-space indent, trailing newline.
- apiproof-core has no CLI or printing code; apiproof-cli only parses args and formats output.

## Commands
- cargo fmt --all && cargo clippy --all-targets -- -D warnings
- cargo test --workspace
- cargo run -p apiproof -- run --env local tests/fixtures/basic

## Working style
- One phase per session. Plan first and wait for approval.
- Write tests alongside the code; integration tests use the fixture server, never the network.
- Tick tasks in docs/PLAN.md when they're done.
```

## Open questions and later ideas

Settle these before or during the phase listed.

- [x] **Name.** Settled: `apiproof` is the name (unused on crates.io); v0.1.0 shipped under it
- [x] **`x-assert` placement.** Inline on each item. Settled in Phase 1: unknown keys survive Postman-shaped exports unchanged, so no sidecar file is needed
- [x] **Auth flows.** A setup item that captures the token is enough; there is no built-in auth, and `auth` blocks stay warnings. Settled in Phase 2 (SPEC §2.2)
- [x] **form-data and file uploads.** Deferred past the MVP; `run` fails such items with `run.body_unsupported`. Settled in Phase 2
- [x] **Committing recorded examples.** Committed: examples live in `collection.json`, and recording is opt-in with `run --record`. Volatile values and change-only `x-meta` keep re-recording diff-free. Settled in Phase 3 (SPEC §4, §14.5)

Later, after Phase 8:

- An MCP server on top of `apiproof-core` for clients without a shell
- A compact Hurl-style text syntax that converts to and from the JSON, for people who prefer writing by hand
- Importing edits made in Postman back into the collection
- Data setup and teardown hooks, and parallel runs
