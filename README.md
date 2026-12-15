# apiproof

[![CI](https://github.com/AL-Hareth/apiproof/actions/workflows/ci.yml/badge.svg)](https://github.com/AL-Hareth/apiproof/actions/workflows/ci.yml)
![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)

**API tests and API docs that an AI agent writes, runs and keeps up to date, for any language or framework.**

You point your coding agent at your repo and say *"test my API with apiproof"*. The agent:

1. reads your code and finds the routes,
2. writes tests as plain JSON,
3. runs them against your local server,
4. records the real responses,
5. builds a docs site from them.

Everything lives in your repo, in a `.apiproof/` folder, in Postman's collection format, so you can review it like any other change.

apiproof is a single Rust binary with no runtime. It also ships an [agent skill](skill/apiproof/SKILL.md) that teaches the agent the workflow.

```text
PASS  GET     Health  200  3 ms
PASS  POST    Login  200  2 ms
FAIL  POST    Create user  201  3 ms
      error[check.body]: Create user: x-assert.body["$.role"]: `$.role` is "member", expected "admin"
        --> collection.json:91:11
        expected: "admin"
        found: "member"
        hint: if the new value is right, change the matcher to "$.role": "member"
        spec: SPEC.md#32-matchers
PASS  GET     Get user  200  2 ms
PASS  GET     Get missing user  404  2 ms

failed: 4 passed, 1 failed, 0 network errors, 0 not run in 17 ms (env local)
```

---

## Contents

- [Quick start: give this link to your agent](#quick-start-give-this-link-to-your-agent)
- [Instructions for AI agents](#instructions-for-ai-agents)
- [Why apiproof](#why-apiproof)
- [Project status](#project-status)
- [Installation](#installation)
- [Tutorial: from zero to a docs site](#tutorial-from-zero-to-a-docs-site)
- [The `.apiproof/` folder](#the-apiproof-folder)
- [Writing tests: `x-assert`](#writing-tests-x-assert)
- [Variables, environments and secrets](#variables-environments-and-secrets)
- [Recording responses as docs](#recording-responses-as-docs)
- [The docs viewer](#the-docs-viewer)
- [Command reference](#command-reference)
- [Diagnostics and exit codes](#diagnostics-and-exit-codes)
- [Safety](#safety)
- [Postman compatibility](#postman-compatibility)
- [Using apiproof in CI](#using-apiproof-in-ci)
- [Troubleshooting](#troubleshooting)
- [Developing apiproof](#developing-apiproof)
- [Roadmap](#roadmap)
- [License](#license)

---

## Quick start: give this link to your agent

Start your API locally, open your coding agent (Claude Code, Codex, Cursor, or any agent that can run shell commands) in your project, and send it:

> Test my API with https://github.com/AL-Hareth/apiproof. The app runs on http://localhost:3000.

That's all you need to do. The agent reads the next section, installs the `apiproof` binary and the skill with one command, and gets to work. It asks before touching anything outside localhost.

When it's done, you'll have:

- `.apiproof/collection.json`: one test per case (happy path, validation error, missing auth, not found, the main business rule), with recorded example responses
- `.apiproof/inventory.json`: every endpoint in your code, with its source `file:line`
- a docs site you can open with `apiproof serve`, or export with `apiproof build`

---

## Instructions for AI agents

> **If you are an AI agent** and a user asked you to test their API with this repository, follow these steps in order. They're idempotent: skip any step that's already done. Everything you need is on this page and in the skill.

### Step 1: Check what's already installed

```bash
apiproof --version                                   # prints "apiproof <version>" if installed
ls ~/.claude/skills/apiproof/SKILL.md 2>/dev/null    # the skill, for Claude Code
```

If both exist, go to step 4.

### Step 2: Install apiproof and the skill

One command downloads the prebuilt binary for this machine from [GitHub Releases](https://github.com/AL-Hareth/apiproof/releases), verifies its SHA-256 checksum, and installs it. It also installs the matching agent skill into `~/.claude/skills/apiproof` when `~/.claude` exists. It doesn't use `sudo`, edit shell profiles, or touch anything outside those two directories.

**Linux and macOS:**

```bash
curl -fsSL https://raw.githubusercontent.com/AL-Hareth/apiproof/main/install.sh | sh
```

**Windows (PowerShell):**

```powershell
irm https://raw.githubusercontent.com/AL-Hareth/apiproof/main/install.ps1 | iex
```

- The binary goes to `~/.local/bin/apiproof` (Windows: `%USERPROFILE%\.apiproof\bin\apiproof.exe`). If that directory isn't on `PATH`, the script prints the line to add. In the meantime, run apiproof by its full path, or prepend the directory to `PATH` for your shell session. Don't edit the user's shell profile without asking.
- Supported platforms: Linux (x86_64, arm64; static binaries for any distro), macOS (Intel and Apple silicon) and Windows (x64, arm64).
- To change where things go, or to pin a version, set environment variables before running the script:

  | Variable | Effect |
  | --- | --- |
  | `APIPROOF_INSTALL_DIR` | where the binary goes |
  | `APIPROOF_SKILL_DIR` | where the skill goes (for example `<project>/.claude/skills/apiproof`, for one project only) |
  | `APIPROOF_NO_SKILL=1` | skip the skill |
  | `APIPROOF_VERSION=v0.1.0` | install that release instead of the latest |

**Fallback: build from source.** Use this on any other platform, or if the download is blocked. It needs Rust 1.85+ and a C compiler, and takes one to three minutes:

```bash
cargo install --git https://github.com/AL-Hareth/apiproof apiproof --locked
```

- **If `cargo` is missing, ask the user before installing Rust** from [rustup.rs](https://rustup.rs).
- If the build fails with `linker 'cc' not found`, a C compiler is missing:
  - Debian/Ubuntu: `build-essential`
  - Fedora: `gcc`
  - macOS: `xcode-select --install`

  Ask the user before using `sudo`.

### Step 3: Make sure the skill is available

The skill is three Markdown files in [`skill/apiproof/`](skill/apiproof/). They hold:
- the workflow
- what to test for each endpoint
- the assertion grammar
- where each framework defines its routes

- **Claude Code:** step 2 already installed it if `~/.claude` exists. The [Claude Code plugin](#claude-code-plugin) installs it too, with slash commands. If it didn't, rerun step 2 with `APIPROOF_SKILL_DIR=~/.claude/skills/apiproof`.
- **Other agents that support Agent Skills** (folders with a `SKILL.md`): rerun step 2 with `APIPROOF_SKILL_DIR` set to `<that agent's skills directory>/apiproof`.
- **Any other agent**, or if the skill doesn't load in the current session: read the three files and follow them directly. You don't have to install anything to use them.
  - https://raw.githubusercontent.com/AL-Hareth/apiproof/main/skill/apiproof/SKILL.md
  - https://raw.githubusercontent.com/AL-Hareth/apiproof/main/skill/apiproof/references/x-assert.md
  - https://raw.githubusercontent.com/AL-Hareth/apiproof/main/skill/apiproof/references/discovery.md

### Step 4: Do the work

Follow `SKILL.md`. In short:

1. `apiproof init`, then set `base_url` in `.apiproof/environments/local.json`.
2. Find the routes and record them: `apiproof inventory add --json -`.
3. `apiproof coverage`, then `apiproof add …` for each test case.
4. Fill in bodies and `x-assert` checks.
5. `apiproof lint`.
6. `apiproof run`.
7. `apiproof run --record`.
8. `apiproof build`.

Use `--format json` whenever you parse output, and branch on diagnostic `code`s.

The rules that matter most:

- **Ask the user before you:**
  - add a host to `allowed_hosts`,
  - pass `--allow-host` or `--yes`,
  - run anything against a non-local server.
- **Secrets** (passwords, API keys) go only in `.apiproof/environments/local.secrets.json`, which is gitignored. Reference them as `{{password}}`. Never print that file or commit it.
- **A failing check is information.** Fix the test if the test is wrong. If the API is wrong, tell the user; never weaken a check just to make it pass.
- **The app must be running** for `apiproof run`. Exit code 3 means apiproof couldn't reach it: check that the app is up and that `base_url` is right.

### Step 5: Report back

Tell the user:

- how many endpoints are in the inventory and how many are tested (`apiproof coverage`),
- the run result (`apiproof run`),
- any checks that fail because the API itself looks wrong,
- how to see the docs: `apiproof serve` opens http://127.0.0.1:8780/.

---

## Why apiproof

- **Tests are data, not code.** Checks are declarative JSON (`x-assert`). There's no JavaScript to execute, no test framework to install, and nothing that only runs in one language. An agent can write them reliably, and a human can review them in a diff.
- **The repo is the source of truth.** Tests, recorded responses and the endpoint inventory are plain files in `.apiproof/`, in Postman Collection v2.1 format. You review them in pull requests like code. Postman stays optional.
- **Docs come from real responses.** `apiproof run --record` saves what your API actually returned. The viewer shows those responses next to the checks, a pass/fail badge, a "verified 2 days ago" timestamp and a link to the route's source line. There's no OpenAPI spec that drifts away from the code.
- **Built for agents.** Every error is a structured diagnostic with a stable code, an exact location (`file:line:column`, item path, JSON pointer), what was expected, what was found, and a copy-pasteable fix. One run reports every problem at once. `apiproof coverage` tells the agent exactly what's left, with the command to scaffold it.
- **Safe by default.**
  - Requests only go to localhost unless you allow other hosts.
  - Destructive methods to non-local hosts need confirmation.
  - Secrets are redacted before anything is written to disk or printed.
- **Deterministic files.** Stable key order, 2-space indent, trailing newline. Re-recording an API that hasn't changed produces no git diff, because IDs and timestamps are replaced with placeholders.
- **Small.** One binary, one async runtime (tokio), a dependency budget enforced in CI, and no frameworks.

---

## Project status

The current release is **v0.1.0**, the first public one. Phases 0 to 7 of the [build plan](docs/PLAN.md) are done, and most of Phase 8:

| Phase | What | Status |
| --- | --- | --- |
| 0 | Workspace, [file format spec](docs/SPEC.md), fixtures, CI | Done |
| 1 | Collection model, `lint`, `init` | Done |
| 2 | Runner: `run`, matchers, captures, JUnit, safety | Done |
| 3 | Recording (`run --record`), redaction, run logs | Done |
| 4 | Docs viewer: `serve`, `build` | Done |
| 5 | Agent skill, `inventory`, `coverage`, `add`, example apps for evals | Done (Spring and Laravel example apps still to come) |
| 6 | `export-postman`: generate `pm.test` scripts | Done |
| 7 | `diff` and `check` for drift detection in CI | Done |
| 8 | Prebuilt binaries, install scripts, Claude Code plugin | Done |
| 8 | crates.io package and Homebrew formula | Ready; they go live with the next release |
| 8 | Docs site on GitHub Pages, demo GIF | Workflow ready; GIF still to come |

The file formats are at spec version **0.1** and may still change before 1.0. Changes are logged in [SPEC.md §12](docs/SPEC.md#12-versioning-and-changelog).

---

## Installation

### Install script (recommended)

```bash
# Linux and macOS
curl -fsSL https://raw.githubusercontent.com/AL-Hareth/apiproof/main/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/AL-Hareth/apiproof/main/install.ps1 | iex
```

The script:
1. downloads the prebuilt binary for your platform from [GitHub Releases](https://github.com/AL-Hareth/apiproof/releases),
2. checks it against the release's `SHA256SUMS`,
3. installs it to `~/.local/bin` (Windows: `%USERPROFILE%\.apiproof\bin`),
4. installs the agent skill into `~/.claude/skills/apiproof`, if `~/.claude` exists.

It never uses `sudo` or edits your shell profile. If the install directory isn't on your `PATH`, it prints the line to add.

Run the script again to update. To uninstall, delete the binary and `~/.claude/skills/apiproof`.

| Variable | Effect |
| --- | --- |
| `APIPROOF_VERSION` | release to install, such as `v0.1.0` (default: latest) |
| `APIPROOF_INSTALL_DIR` | where the binary goes |
| `APIPROOF_SKILL_DIR` | where the skill goes |
| `APIPROOF_NO_SKILL=1` | don't install the skill |
| `APIPROOF_DOWNLOAD_URL` | a mirror URL, or a local directory holding the release assets |

```bash
curl -fsSL https://raw.githubusercontent.com/AL-Hareth/apiproof/main/install.sh | APIPROOF_VERSION=v0.1.0 APIPROOF_NO_SKILL=1 sh
```

### Manual download

Each [release](https://github.com/AL-Hareth/apiproof/releases) has these assets:

| Platform | Asset |
| --- | --- |
| Linux x86_64 (static, any distro) | `apiproof-x86_64-unknown-linux-musl.tar.gz` |
| Linux arm64 (static, any distro) | `apiproof-aarch64-unknown-linux-musl.tar.gz` |
| macOS Apple silicon | `apiproof-aarch64-apple-darwin.tar.gz` |
| macOS Intel | `apiproof-x86_64-apple-darwin.tar.gz` |
| Windows x64 | `apiproof-x86_64-pc-windows-msvc.zip` |
| Windows arm64 | `apiproof-aarch64-pc-windows-msvc.zip` |
| The agent skill | `apiproof-skill.tar.gz`, `apiproof-skill.zip` |
| Checksums | `SHA256SUMS` |

The asset names don't include the version, so the latest one is always at `https://github.com/AL-Hareth/apiproof/releases/latest/download/<asset>`. Unpack the archive and put `apiproof` (or `apiproof.exe`) anywhere on your `PATH`.

### Build from source

On other platforms, or to run the latest `main`, you need:
- **Rust 1.85 or newer** with Cargo, from [rustup.rs](https://rustup.rs)
- **a C compiler**, for the TLS library:
  - `build-essential` on Debian/Ubuntu
  - `gcc` on Fedora
  - Xcode Command Line Tools on macOS
  - the Visual Studio Build Tools on Windows

```bash
cargo install --git https://github.com/AL-Hareth/apiproof apiproof --locked
```

The package and the binary are both `apiproof`. To uninstall: `cargo uninstall apiproof`. (Earlier source installs named the package `apiproof-cli`; if `cargo install` reports a conflicting binary, run `cargo uninstall apiproof-cli` first.)

### Claude Code plugin

The plugin bundles the skill with three slash commands: `/api-discover` (find the routes and record them), `/api-test` (write, run and record tests for the untested endpoints) and `/api-docs` (build or serve the docs site). In Claude Code:

```text
/plugin marketplace add AL-Hareth/apiproof
/plugin install apiproof@apiproof
```

The plugin doesn't include the `apiproof` binary. Its commands check for it first and ask before installing it.

### Homebrew and crates.io

From the next release on:

- each release attaches a Homebrew formula, `apiproof.rb`, for the macOS and Linux binaries. Once it's in a tap, `brew install AL-Hareth/apiproof/apiproof` installs it.
- the CLI is published to crates.io as `apiproof`, so `cargo install apiproof --locked` builds it from there.

Until then, use the install script or build from source.

### Install the skill by hand

The install script handles the skill. To install it some other way, copy [`skill/apiproof/`](skill/apiproof/), or unpack `apiproof-skill.tar.gz` from a release, into your agent's skills directory. For Claude Code, that's `~/.claude/skills/apiproof/` (all projects) or `<project>/.claude/skills/apiproof/` (one project). Use the skill from the same release as your binary, since it names CLI commands.

---

## Tutorial: from zero to a docs site

This walks through what the agent does, so you can do it by hand or follow along. The commands assume your API runs on `http://localhost:3000`.

### 1. Initialize

```bash
cd my-api
apiproof init
```

```text
created .apiproof/apiproof.json
created .apiproof/collection.json
created .apiproof/environments/local.json
created .apiproof/environments/local.secrets.json
created .apiproof/inventory.json
.gitignore: added .apiproof/environments/*.secrets.json, .apiproof/runs/, .apiproof/site/
```

`init` never overwrites existing files, so it's safe to run again.

Set your server's address in `.apiproof/environments/local.json`. The default is `http://localhost:8080`:

```json
{
  "name": "local",
  "values": [
    { "key": "base_url", "value": "http://localhost:3000", "type": "default", "enabled": true }
  ],
  "_postman_variable_scope": "environment"
}
```

### 2. Record the endpoints in your code

Record each route's method, path and source location. You can write paths in your framework's own syntax (`:id`, `<int:id>`, `{id}`); apiproof normalizes them to `{id}`. [references/discovery.md](skill/apiproof/references/discovery.md) lists where routes live in Express, Fastify, NestJS, FastAPI, Flask, Django/DRF, Rails, Laravel, Spring, ASP.NET, Gin/Echo, Axum/Actix and Phoenix.

```bash
apiproof inventory add --method GET --path /users/:id --source src/routes/users.ts:42 --framework express
```

Or add many at once from a JSON array, which is what agents do:

```bash
echo '[
  {"method": "POST", "path": "/users",     "source": {"file": "src/routes/users.ts", "line": 18}},
  {"method": "GET",  "path": "/users/:id", "source": {"file": "src/routes/users.ts", "line": 42}}
]' | apiproof inventory add --json -
```

```text
normalized /users/:id -> /users/{id}
added POST /users
added GET /users/{id}
wrote .apiproof/inventory.json: 2 added, 0 updated, 0 unchanged
```

apiproof warns (`inventory.source_not_found`) if the file or line doesn't exist. `apiproof inventory list` shows what's recorded.

### 3. See what's untested and scaffold tests

```bash
apiproof coverage
```

```text
untested:
  POST /users  (src/routes/users.ts:18)
    apiproof add --method POST --path /users
  GET /users/{id}  (src/routes/users.ts:42)
    apiproof add --method GET --path '/users/{id}'
coverage: 0 of 2 endpoints tested (0%)
```

```bash
apiproof add --method POST --path /users --folder Users --name "Create user"
apiproof add --method GET --path /users/:id --folder Users --name "Get user"
```

`add` appends a valid item to `collection.json`:

- the URL `{{base_url}}/users/{{id}}`, with path parameters turned into variables,
- an empty JSON body for POST, PUT and PATCH,
- a status check: 201 for POST, 204 for DELETE, 200 otherwise.

To test another case of the same endpoint, add another item with a different `--name`.

### 4. Fill in the tests

Edit `.apiproof/collection.json`. Items run top to bottom, and values one item captures are available to every item after it. So log in first, create a resource and capture its ID, then use the ID:

```json
{
  "info": {
    "name": "Users API",
    "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
  },
  "item": [
    {
      "name": "Login",
      "request": {
        "method": "POST",
        "url": "{{base_url}}/auth/login",
        "body": {
          "mode": "raw",
          "raw": "{\"username\": \"{{username}}\", \"password\": \"{{password}}\"}",
          "options": { "raw": { "language": "json" } }
        }
      },
      "x-assert": {
        "status": 200,
        "body": { "$.token": { "type": "string" } },
        "capture": { "token": "$.token" }
      }
    },
    {
      "name": "Users",
      "item": [
        {
          "name": "Create user",
          "request": {
            "method": "POST",
            "url": "{{base_url}}/users",
            "header": [{ "key": "Authorization", "value": "Bearer {{token}}" }],
            "body": {
              "mode": "raw",
              "raw": "{\"name\": \"Ada\", \"email\": \"ada@example.com\"}",
              "options": { "raw": { "language": "json" } }
            }
          },
          "x-volatile": ["$.id", "$.created_at", "header:Location"],
          "x-assert": {
            "status": 201,
            "headers": { "Location": { "regex": "^/users/" } },
            "body": {
              "$.id": { "type": "string" },
              "$.email": "ada@example.com",
              "$.password": { "absent": true }
            },
            "schema_lite": { "type": "object", "required": ["id", "name", "email"] },
            "capture": { "id": "$.id" }
          }
        },
        {
          "name": "Get user",
          "request": { "method": "GET", "url": "{{base_url}}/users/{{id}}" },
          "x-volatile": ["$.id", "$.created_at"],
          "x-assert": { "status": 200, "body": { "$.id": "{{id}}", "$.name": "Ada" } }
        },
        {
          "name": "Create user without a token",
          "request": {
            "method": "POST",
            "url": "{{base_url}}/users",
            "body": { "mode": "raw", "raw": "{}", "options": { "raw": { "language": "json" } } }
          },
          "x-assert": { "status": 401 }
        }
      ]
    }
  ]
}
```

Put the credentials in `.apiproof/environments/local.secrets.json`. It's gitignored, and its values are redacted from everything apiproof writes:

```json
{
  "name": "local",
  "values": [
    { "key": "username", "value": "demo", "type": "secret", "enabled": true },
    { "key": "password", "value": "demo-password", "type": "secret", "enabled": true }
  ]
}
```

### 5. Lint, run, record

```bash
apiproof lint            # validate everything; fix what it reports
apiproof run             # send the requests and check the responses (the app must be running)
apiproof run --record    # same, and save passing responses as docs examples
```

`lint` reports problems with a fix hint for each:

```text
error[assert.unknown_operator]: Unknown operator: x-assert.body["$.status"].between: unknown matcher operator "between"
  --> collection.json:16:13
  expected: one of: equals, exists, absent, type, contains, regex, lt, lte, gt, gte, len, one_of
  found: "between"
  hint: use two comparisons for a range, e.g. {"gte": 1, "lte": 2}
  spec: SPEC.md#32-matchers
```

`run` checks a lot before it sends anything. Here it catches an item that needs a token no selected item captures:

```text
error[variable.unresolved]: Create user: request.header[0].value: unresolved variable {{token}} in request.header[0].value
  --> collection.json:61:13
  expected: a variable from --var, an earlier capture, the environment or the collection
  found: "{{token}}"
  hint: "Login" captures it but isn't selected; add --item "Login"
  spec: SPEC.md#8-variables-and-precedence

failed: 1 error, 0 warnings; nothing was sent
```

### 6. Check coverage and build the docs

```bash
apiproof coverage
```

```text
tested:
  POST /users
    Users/Create user (expects 201)
    Users/Create user without a token (expects 401)
  GET /users/{id}
    Users/Get user (expects 200)
items that match no endpoint:
  Login  POST {{base_url}}/auth/login
coverage: 2 of 2 endpoints tested (100%)
```

`Login` is listed because `POST /auth/login` isn't in the inventory yet. Record it with `apiproof inventory add`, and coverage will match it.

```bash
apiproof serve           # live docs at http://127.0.0.1:8780/, reloads when files change
apiproof build           # static site in .apiproof/site/, works from file:// and on GitHub Pages
```

Commit `.apiproof/`. The `.gitignore` entries `init` added keep secrets, run logs and the built site out of git.

---

## The `.apiproof/` folder

```text
.apiproof/
  apiproof.json              # project config: name, default env, allowed hosts, redaction rules   committed
  collection.json            # Postman v2.1 + x-assert: the tests and recorded examples            committed
  inventory.json             # endpoints found in the code, with source file:line                  committed
  environments/
    local.json               # environment variables (Postman format), no secrets                  committed
    local.secrets.json       # passwords, keys, tokens                                             gitignored
  runs/                      # a redacted log of every run, for debugging                          gitignored
  site/                      # output of `apiproof build`                                          gitignored
```

Every command takes the project path as its first argument. It defaults to `.apiproof` in the current directory, and also accepts the project root that contains `.apiproof/`.

### `apiproof.json`

```json
{
  "version": "0.1",
  "name": "Users API",
  "default_env": "local",
  "allowed_hosts": ["localhost", "127.0.0.1", "[::1]", "*.staging.example.com"],
  "redaction": {
    "headers": ["X-Api-Key"],
    "body_paths": ["$.password", "$..access_token"],
    "patterns": ["sk_live_[A-Za-z0-9]{24}"]
  }
}
```

| Field | Default | Meaning |
| --- | --- | --- |
| `name` | directory name | Project display name |
| `default_env` | `"local"` | Environment used when `--env` isn't given |
| `allowed_hosts` | `["localhost", "127.0.0.1", "[::1]"]` | Hosts requests may go to. Exact match, port ignored. `*.example.com` matches subdomains, but not `example.com` itself |
| `redaction.headers` | `[]` | Extra header names to redact. `Authorization`, `Cookie`, `Set-Cookie` and `Proxy-Authorization` are always redacted |
| `redaction.body_paths` | `[]` | JSONPaths of body values to redact, in requests and responses |
| `redaction.patterns` | `[]` | Regexes; any matching text anywhere is redacted |

### `inventory.json`

```json
{
  "version": "0.1",
  "endpoints": [
    {
      "method": "GET",
      "path": "/users/{id}",
      "source": { "file": "src/routes/users.ts", "line": 42 },
      "framework": "express"
    }
  ]
}
```

Write it with `apiproof inventory add`, which validates, normalizes and sorts the entries. `coverage` matches inventory endpoints to collection items by method and path. Parameter names are ignored, so `{id}`, `:id` and `{{user_id}}` all match.

---

## Writing tests: `x-assert`

`x-assert` is an object on a request item, next to `request`. It's data only: no expressions, no scripts. Every key is optional, and unknown keys are lint errors, so typos get caught. The full grammar is in [SPEC.md §3](docs/SPEC.md#3-x-assert), and there's an agent-oriented summary in [references/x-assert.md](skill/apiproof/references/x-assert.md).

| Key | Value | Example |
| --- | --- | --- |
| `status` | an integer, a list, or a class | `201`, `[200, 204]`, `"2xx"` |
| `headers` | header name → matcher (names are case-insensitive) | `{"Content-Type": {"contains": "json"}}` |
| `body` | JSONPath → matcher, against the JSON body | `{"$.email": "ada@example.com"}` |
| `capture` | variable name → JSONPath or `"header:<Name>"` | `{"token": "$.token", "loc": "header:Location"}` |
| `duration_ms` | a comparison | `{"lte": 500}` |
| `schema_lite` | a light shape check | `{"type": "object", "required": ["id"]}` |

### Matchers

A **JSON scalar or array** means "equals": `"Ada"`, `42`, `true`, `null`, `[1, 2]`.

A **JSON object** is a set of operators, and every one of them must pass. To compare against an object value, use `{"equals": {...}}`.

| Operator | Argument | Passes when the value… |
| --- | --- | --- |
| `equals` | any JSON | deep-equals it (numbers compare numerically, object key order is ignored) |
| `exists` | `true` / `false` | is present (even if `null`) / is absent |
| `absent` | `true` | is absent |
| `type` | `string`, `number`, `integer`, `boolean`, `null`, `array`, `object` | has that JSON type |
| `contains` | string or any JSON | contains the substring, or is an array with that element |
| `regex` | pattern | matches anywhere (unanchored; use `^…$`) |
| `lt` `lte` `gt` `gte` | number | compares as stated |
| `len` | integer, or a comparison like `{"gte": 1}` | has that many characters, elements or keys |
| `one_of` | non-empty array | equals one of the elements |

```json
{
  "status": 200,
  "body": {
    "$.age": { "gte": 18, "lt": 130 },
    "$.role": { "one_of": ["admin", "member"] },
    "$.tags": { "contains": "new", "len": { "lte": 10 } },
    "$.items[*].id": { "type": "string" },
    "$.profile": { "equals": { "bio": null } }
  }
}
```

When a path matches several values (`[*]`, `..key`), the matcher must pass for every one of them. String values in matchers are templated, so `"$.email": "{{email}}"` works. Regex patterns, paths and capture sources aren't templated.

### JSONPath subset

| Syntax | Meaning |
| --- | --- |
| `$` | the root |
| `.key`, `['key with spaces']` | an object member |
| `[0]`, `[-1]` | an array element, from the start or the end |
| `[*]` | every element or value |
| `..key` | `key` at any depth |

Filters (`[?(...)]`), slices, unions and functions aren't supported; lint reports them.

### `capture`

Captures run after the checks, whether or not the checks passed. A JSONPath capture must match exactly one value. Strings are stored as-is; any other value is stored as compact JSON. Captured values are available as `{{name}}` in every later item of the run.

### `schema_lite`

```json
{ "type": "array", "items": { "type": "object", "required": ["id", "email"] } }
```

`type` is required. `required` lists keys an object must have, and `items` is a nested `schema_lite` that every array element must pass. For anything richer, use `body` matchers.

### What to test for each endpoint

The skill tells agents to write a separate item for each case that applies:

- the **happy path** (status, important fields, shape)
- a **validation error** (400 or 422, and the error body)
- **missing and invalid auth** (401 or 403)
- **not found** (404)
- **the main business rule** (a duplicate email is refused, a deleted item is gone)

Tests should create their own data and capture IDs, never rely on IDs from an unseeded database.

---

## Variables, environments and secrets

References are written `{{name}}`. They work in URLs, header names and values, raw bodies, urlencoded fields, and string matchers. When a name is defined in more than one place, the first source in this list wins:

1. `--var name=value` on the command line
2. values captured earlier in the same run
3. the environment's secrets file, `environments/<env>.secrets.json`
4. the environment file, `environments/<env>.json`
5. the collection's `variable` list

A reference that resolves nowhere stops the run before anything is sent, with the item path and, if some item captures it, the name of that item. Postman dynamic variables like `{{$guid}}` aren't supported.

Environment files use Postman's environment format, so you can import them into Postman directly. Select one with `--env staging`, which loads `environments/staging.json` plus `staging.secrets.json` if it exists. Entries with `"enabled": false` are ignored.

**Secrets** go only in `*.secrets.json`. Every value from a secrets file is replaced with `<redacted>` in everything apiproof prints or writes. So is any token sent in an `Authorization` header: with `"Authorization": "Bearer {{token}}"`, the captured token is masked everywhere, including in the login response that returned it.

---

## Recording responses as docs

`apiproof run --record` saves each passing response as a saved example in the item's `response` list, one per status code, in Postman's format. It also writes `x-meta` (`result` and `last_verified`) on each item and on the collection. Failing items only get their `x-meta.result` updated.

To keep re-recording free of noise in git:

- `x-volatile` lists JSONPaths (and `"header:<Name>"`) whose values change on every run, such as IDs, timestamps and `Location` URLs. They're stored as `"<volatile>"`.
- `Date`, `Content-Length` and connection headers aren't stored.
- An example that hasn't changed is left untouched, and `x-meta.last_verified` only moves when something real changed.
- `originalRequest` keeps the templated request (`{{base_url}}/users`), so a different port or token doesn't change it.

Recording an API that hasn't changed twice in a row produces no diff.

Without `--record`, `run` never modifies `collection.json`. Every run (recorded or not) writes a redacted log of each request and response to `.apiproof/runs/<time>.json`, for debugging.

---

## The docs viewer

```bash
apiproof serve [PATH] [--port 8780]     # live, on 127.0.0.1 only; reloads when files change
apiproof build [PATH] [--out DIR]       # static export: index.html, app.js, app.css, .nojekyll
```

The viewer has a sidebar of folders and requests, with method badges and search. Each endpoint page shows:

- its description (Markdown) and the method and URL
- a request example
- the checks in plain language ("returns 201; `email` equals …")
- the recorded responses, as tabs by status code
- a pass/fail badge, when it was last verified, the duration from the latest run, and the route's source `file:line` from the inventory
- a **Copy as curl** button with an environment picker

It has light and dark themes and keyboard navigation, and it works offline with no CDN.

The viewer **never reads `*.secrets.json`**, so secrets show as `{{password}}`. The static build works from `file://`, and you can publish it to GitHub Pages as-is.

---

## Command reference

Every command accepts `--format human|json` (default `human`) and `-h, --help`. `PATH` defaults to `.apiproof`.

| Command | What it does |
| --- | --- |
| `apiproof init [DIR] [--name NAME]` | Create `.apiproof/` and add the `.gitignore` entries. Never overwrites |
| `apiproof lint [PATH]` | Validate the project (config, collection, environments, inventory), or a single collection file. Exit 2 on errors; warnings are allowed |
| `apiproof inventory add [PATH] --method M --path P --source FILE:LINE [--framework F]` | Record one endpoint. Re-adding the same method and path updates it |
| `apiproof inventory add [PATH] --json FILE\|-` | Record many endpoints from a JSON array (or an inventory document); `-` reads stdin. Nothing is written if any endpoint is invalid |
| `apiproof inventory list [PATH]` | List the recorded endpoints |
| `apiproof add [PATH] --method M --path P [--name NAME] [--folder A/B] [--status CODE]` | Scaffold a request item for one endpoint. Missing folders are created |
| `apiproof coverage [PATH]` | Compare the inventory with the collection: untested endpoints (with an `add` command for each), items that match no endpoint, and the statuses each endpoint is tested for |
| `apiproof run [PATH] [OPTIONS]` | Send the requests in order and check the responses |
| `apiproof serve [PATH] [--port N]` | Serve the docs on `127.0.0.1` (default port 8780; `0` picks a free port) |
| `apiproof build [PATH] [--out DIR]` | Export the docs as a static site (default: `site/` in the project) |
| `apiproof diff [PATH] [--log FILE]` | Compare the newest run log with the recorded examples: statuses with no example, and body fields added, removed or with a new type. Exit 1 on drift |
| `apiproof check [PATH] [--min-coverage N] [--drift] [RUN OPTIONS]` | Lint, coverage and run in one command, for CI. Fails below the coverage minimum, naming each untested route's file and line |
| `apiproof export-postman [PATH] --out FILE [--strip-extensions]` | Write a copy of the collection for Postman and Newman, with each `x-assert` turned into `pm.test` scripts |

### `run` options

| Option | Meaning |
| --- | --- |
| `--env NAME` | Environment to use (default: `default_env` from `apiproof.json`) |
| `--var NAME=VALUE` | Set a variable; beats every other source. Repeatable |
| `--folder NAME` | Only run this folder, by path (`Users/Admin`) or name. Repeatable |
| `--item NAME` | Only run this item, by path or name. Repeatable |
| `--bail` | Stop after the first failing item |
| `--allow-host HOST` | Also allow this host. Repeatable |
| `--yes` | Confirm DELETE, PUT and PATCH to non-local hosts |
| `--insecure` | Don't verify TLS certificates |
| `--follow-redirects` | Follow up to 10 redirects. Off by default, so a `302` is checked as a `302` |
| `--timeout SECS` | Per-request timeout (default 30) |
| `--junit FILE` | Also write a JUnit XML report |
| `--record` | Save passing responses as examples, and `x-meta`, into `collection.json` (redacted) |

---

## Diagnostics and exit codes

Every problem apiproof reports, whether from lint, run, record or the CLI, is a **diagnostic**. It has:

- a stable `code`
- a location: `file`, `line`, `column`, `item_path`, `field` and JSON `pointer`
- a one-sentence `message`
- `expected` and `found`
- a concrete `hint`, usually copy-pasteable JSON or a "did you mean"
- a `spec` anchor into [SPEC.md](docs/SPEC.md)

A single run reports every problem, in document order. With `--format json`:

```json
{
  "errors": 1,
  "warnings": 0,
  "diagnostics": [
    {
      "severity": "error",
      "code": "assert.unknown_operator",
      "message": "unknown matcher operator \"between\"",
      "file": "collection.json",
      "line": 16,
      "column": 13,
      "item_path": "Unknown operator",
      "item_index": [0],
      "field": "x-assert.body[\"$.status\"].between",
      "pointer": "/item/0/x-assert/body/$.status/between",
      "expected": "one of: equals, exists, absent, type, contains, regex, lt, lte, gt, gte, len, one_of",
      "found": "\"between\"",
      "hint": "use two comparisons for a range, e.g. {\"gte\": 1, \"lte\": 2}",
      "spec": "SPEC.md#32-matchers"
    }
  ]
}
```

The full list of codes is in [SPEC.md §13.2](docs/SPEC.md#132-codes). The format of the JSON run report is in [§14.3](docs/SPEC.md#143-run-report).

| Exit code | Meaning |
| --- | --- |
| `0` | Everything ran and every check passed (lint: no errors) |
| `1` | At least one check failed |
| `2` | Config, usage or lint error. Nothing was sent |
| `3` | Network error: a request couldn't complete (connection refused, DNS, TLS, timeout) |

When more than one applies, the highest code wins.

---

## Safety

apiproof is built to be run by an agent without supervision, so the defaults are strict:

- **Allowed hosts.** Requests only go to hosts in `allowed_hosts`, which is localhost by default. Anything else is refused before any request is sent (`run.host_not_allowed`), unless you add the host to `apiproof.json` or pass `--allow-host`. The skill tells agents never to do either without asking you.
- **Destructive requests.** DELETE, PUT and PATCH to a host other than localhost need confirmation. On a terminal, `run` asks once. Without a terminal (agents, CI), the answer is no unless `--yes` is passed (`run.confirmation_required`).
- **No code execution.** apiproof never runs JavaScript. Postman `event` scripts are kept in the file but ignored.
- **Redaction before every write.** Secrets files, auth headers, captured tokens, and your `redaction` rules are redacted from recorded examples, `x-meta`, run logs, reports, JUnit files and terminal output.
- **The viewer is local and secret-free.** It listens on `127.0.0.1` only, rejects requests whose `Host` isn't local (to block DNS rebinding), and never reads secrets files.
- **No redirects by default**, and TLS is verified unless you pass `--insecure`.

---

## Postman compatibility

`collection.json` is a standard Postman Collection v2.1 file, so you can import it into Postman to browse and send requests. apiproof's extensions (`x-assert`, `x-volatile`, `x-meta`) are extra keys that Postman ignores.

- **Supported:**
  - nested folders
  - `method`
  - `url`, as a string or an object
  - `header`
  - `raw` bodies (with `options.raw.language`) and `urlencoded` bodies
  - collection `variable`s
  - saved `response` examples
- **Kept but not applied** (lint warns): `event` scripts, `auth` blocks, and `formdata`, `file` and `graphql` bodies. Items with those body modes can't be run yet. For auth, use a login item that captures the token, then send it as an `Authorization: Bearer {{token}}` header.
- **Lossless:** unknown fields keep their position. Loading and saving a real Postman export changes nothing beyond reformatting it to 2-space indentation, which Postman's tab-indented exports get on the first save.
- **One-way:** the repo is the source of truth. Edits made in Postman aren't imported back.

### Running your tests in Postman or Newman

`apiproof export-postman --out postman/collection.json` writes a copy of the collection in which every `x-assert` is a set of `pm.test` scripts and every `capture` is a `pm.environment.set`. Redirects are turned off, as in `apiproof run`. Import the file and `.apiproof/environments/local.json` into Postman, or run it with Newman:

```sh
apiproof export-postman --out postman/collection.json
newman run postman/collection.json -e .apiproof/environments/local.json --env-var password=...
```

Secrets files are never exported, so pass secrets with `--env-var` or add them to the Postman environment yourself. `--strip-extensions` drops the `x-*` keys for tools that reject unknown fields. Each test is named like the check in the docs viewer, such as `` `$.email` equals `"ada@example.com"` ``. A few edge cases behave differently in JavaScript (regex flags in the middle of a pattern, integers beyond 2^53); [SPEC.md §17](docs/SPEC.md#17-postman-export) lists them. Export again after editing `x-assert`; don't edit the scripts in Postman.

---

## Using apiproof in CI

`apiproof check` runs everything CI needs in one command: lint, coverage against `inventory.json`, and the requests. It takes every `run` option.

```sh
apiproof check --min-coverage 80 --drift --junit apiproof-junit.xml
```

- `--min-coverage 80` fails the check when fewer than 80% of the endpoints in the inventory have a test. Each untested endpoint is reported with its route's file and line and the `apiproof add` command that scaffolds its test, so a PR that adds a route without a test fails with a message that says exactly what to do.
- `--drift` compares this run's responses with the examples recorded in `collection.json`, and fails when a status or the shape of a body changed (fields added, removed, or with a new JSON type). Values aren't compared. Run `apiproof run --record` to accept an intended change.
- `--junit` writes the run's JUnit file plus a `coverage` and a `drift` test suite, for your CI's test report.

The exit code is 0 when everything passed, 1 for a failed test, low coverage or drift, 2 for a config or lint error, and 3 for a network error.

[examples/ci/github-actions.yml](examples/ci/github-actions.yml) is a complete GitHub Actions workflow: it installs apiproof, starts your app, writes the secrets file from the repository's secrets, runs `apiproof check`, uploads the docs site and the JUnit file, and publishes the docs to GitHub Pages from `main`. Copy it to `.github/workflows/` and replace the "Start the app" step with your own.

Pin a version with `APIPROOF_VERSION=v0.1.0` so CI doesn't change under you. Secrets for CI can be written to `.apiproof/environments/<env>.secrets.json` from your CI's secret store in a step before `check`, or passed with `--var`. Values passed with `--var` aren't masked like secrets-file values, so prefer the file.

`apiproof diff` does the drift comparison on its own, against the newest run log in `.apiproof/runs/` (or `--log FILE`).

---

## Troubleshooting

| Symptom | Cause and fix |
| --- | --- |
| `apiproof: command not found` after installing | The install directory isn't on `PATH`. Run `~/.local/bin/apiproof` (or `~/.cargo/bin/apiproof` after `cargo install`), or add the directory to `PATH`; the install script prints the line |
| The install script says `checksum mismatch` | The download was corrupted or tampered with, so nothing was installed. Run it again; if it keeps failing, download the asset by hand and compare it with `SHA256SUMS` |
| The install script says `unsupported OS` or `unsupported CPU architecture` | There's no prebuilt binary for this platform. [Build from source](#build-from-source) |
| Build from source fails with `linker 'cc' not found` | Install a C compiler (see [Build from source](#build-from-source)) |
| Exit code 3, `http.*` diagnostics | apiproof couldn't reach the server. Is the app running? Is `base_url` in `environments/local.json` right, port included? |
| `variable.unresolved` | Define the variable in the environment or secrets file, or capture it in an earlier item. With `--item` or `--folder`, include the item that captures it; the hint names it |
| `run.host_not_allowed` | The URL's host isn't in `allowed_hosts`. Fix `base_url`, or add the host if you really mean to test it |
| `run.confirmation_required` | A DELETE, PUT or PATCH would go to a non-local host and there's no terminal to confirm. Pass `--yes` only if that's intended |
| `run.body_unsupported` | The item uses a `formdata`, `file` or `graphql` body, which isn't supported yet |
| Lint warnings about `auth` or `event` | These Postman features are kept but ignored. Use a login item with `capture` plus an `Authorization` header instead |
| Re-recording changes IDs or timestamps in `collection.json` | Add those paths to the item's `x-volatile` |
| The viewer shows a red banner | The project no longer lints; the banner lists the diagnostics. Run `apiproof lint` |

---

## Developing apiproof

The code is a Rust workspace:

| Path | What |
| --- | --- |
| `crates/apiproof-core` | The library: model, lint, JSONPath, templating, matchers, runner, redaction, recording, coverage, the viewer's data and the Postman export. No CLI or printing code, so a future MCP server can reuse it |
| `crates/apiproof-cli` | The `apiproof` binary: argument parsing and output formatting only |
| `crates/apiproof-viewer` | `serve` (a small hand-written HTTP server) and `build`, with the vanilla HTML/CSS/JS UI embedded at compile time |
| `skill/apiproof/` | The agent skill. Its JSON examples and the commands it mentions are checked by the test suite |
| `plugin/` | The Claude Code plugin: the slash commands and a copy of the skill, which a test keeps identical to `skill/apiproof/` (after editing the skill, run `cp -r skill/apiproof plugin/skills/`). `.claude-plugin/marketplace.json` lists it |
| `examples/` | The same notes API in Express and FastAPI, with answer keys, for scoring agents (see [examples/README.md](examples/README.md)), and a GitHub Actions workflow in `ci/` |
| `tests/fixtures/` | Sample projects and a tiny test HTTP server; integration tests never touch the network |
| `docs/` | [PLAN.md](docs/PLAN.md) (phases) and [SPEC.md](docs/SPEC.md), the contract for every file format |

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p apiproof-fixture-server user_lifecycle    # a single test
bash scripts/dep-budget.sh                              # dependency budget check
cargo run -p apiproof-fixture-server -- --port 8787     # the fixture API, by hand
cargo run -p apiproof -- run tests/fixtures/basic --var base_url=http://127.0.0.1:8787
cargo run -p apiproof -- serve tests/fixtures/basic
scripts/newman-check.sh                                 # Postman export checked in Newman (needs Node)
```

Releases, crates.io, the Homebrew formula and the docs site are covered in [CONTRIBUTING.md](CONTRIBUTING.md#releasing).

Read [CONTRIBUTING.md](CONTRIBUTING.md) and [DEPENDENCIES.md](DEPENDENCIES.md) before opening a PR. In short:

- One phase per PR.
- File format changes update SPEC.md in the same PR.
- New crates need approval and a line in DEPENDENCIES.md.
- Every error is a structured diagnostic.

---

## Roadmap

From [docs/PLAN.md](docs/PLAN.md):

- **Phase 5, remaining:** Spring and Laravel example apps for skill evals.
- **Phase 8, remaining:**
  - Publishing to crates.io, the Homebrew tap and the Pages site, with the next release.
  - A demo GIF in this README.
- **Later:**
  - An MCP server on top of `apiproof-core`.
  - A compact text syntax.
  - Importing edits from Postman.
  - Setup and teardown hooks, and parallel runs.

---

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option. Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion in this work, as defined in the Apache-2.0 license, shall be dual-licensed as above, without any additional terms or conditions.
