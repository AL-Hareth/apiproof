---
name: apiproof
description: Build, run and document HTTP API tests for any codebase with the apiproof CLI. Use when asked to test an API, add API tests, check which endpoints are untested, update tests after changing routes, set up API checks in CI, record API examples, or produce API docs from real responses. Works for any language or framework: find the routes, record them in the inventory, scaffold and fill in test items, run them against the local server, record the responses, and build the docs site.
---

# apiproof

apiproof keeps API tests and docs in the repo, in `.apiproof/`. The collection (`collection.json`) is Postman v2.1 JSON, where each request item carries an `x-assert` object with its checks. Assertions are data, never code. The CLI does the deterministic work: validating, running, recording and building. Your job is to find the endpoints, write good items, and fix what the CLI reports.

Every command takes the project path as its first argument (default `.apiproof`) and accepts `--format json`. Prefer `--format json` whenever you parse the output.

## Workflow

1. **Set up.** `apiproof init` in the project root creates `.apiproof/`. Set `base_url` in `.apiproof/environments/local.json` to where the app listens locally, such as `http://localhost:3000`.
2. **Discover the routes.** Read the code. [references/discovery.md](references/discovery.md) lists where each framework defines routes and how it writes path parameters. Note the method, path, file and line of every route. Include routes from mounted routers, controllers and prefixes; resolve the full path.
3. **Record them.** Write the endpoints as a JSON array and pipe it to `apiproof inventory add --json -`:
   ```json
   [{ "method": "GET", "path": "/users/:id", "source": { "file": "src/routes/users.ts", "line": 42 }, "framework": "express" }]
   ```
   Paths can use the framework's syntax (`:id`, `<int:id>`, `{id}`); apiproof rewrites them as `/users/{id}`. `source.file` is relative to the project root. An `inventory.source_not_found` warning means the file or line is wrong: fix it and add the endpoint again (adding an existing method and path updates it). `apiproof inventory list` shows what's recorded.
4. **Scaffold items.** `apiproof coverage` lists the untested endpoints, each with a ready `apiproof add` command. `apiproof add --method POST --path /users --folder Users --name "Create user"` appends a valid item with the URL, an empty JSON body for POST, PUT and PATCH, and a status check. Add one item per test case (see below), each with its own `--name`.
5. **Fill them in.** Edit `.apiproof/collection.json`: request bodies, headers, and `x-assert` checks. See [references/x-assert.md](references/x-assert.md). Order matters: items run top to bottom, so put login and create steps before the items that use what they capture.
6. **Lint.** `apiproof lint` until it reports no errors.
7. **Run.** Start the app locally, then `apiproof run`. Fix failures: a failing check either means the test is wrong (fix the item) or the API has a bug (tell the user; don't weaken the test to make it pass).
8. **Record.** `apiproof run --record` saves each passing response as a docs example. Add `x-volatile` paths for IDs and timestamps first, so re-recording doesn't change the examples.
9. **Check coverage.** `apiproof coverage` until every endpoint is tested and no item is unmatched.
10. **Build the docs.** `apiproof build` writes a static site to `.apiproof/site/`; `apiproof serve` previews it on `http://127.0.0.1:8780/`.

## After changing routes

Whenever you add, remove or change a route in the code, in this task or a later one, keep `.apiproof/` in step before you finish:

1. Update the inventory: `apiproof inventory add` for new or moved routes (adding an existing method and path updates its source line). For a removed route, delete its entry from `inventory.json` and its items from `collection.json`.
2. `apiproof coverage`: add items for every untested endpoint, and fix or remove items that match no endpoint.
3. `apiproof run`, then `apiproof diff`: it compares the run with the recorded examples. Each `drift.*` finding is a response whose status or body shape no longer matches the docs. If the change is intended, `apiproof run --record` updates the examples; if not, the API has regressed, so tell the user.

`apiproof check --min-coverage 80` does lint, coverage and run in one command, the way CI runs it. Add `--drift` to include step 3. Don't lower a project's `--min-coverage` to make CI pass; add the missing tests.

## Postman

If the user's team runs tests in Postman or Newman, `apiproof export-postman --out postman/collection.json` writes a copy with each `x-assert` as `pm.test` scripts. It's a one-way copy: keep editing `collection.json`, never the export, and export again after changes.

## What to test for each endpoint

Write a separate item for each case that applies:

- **Happy path**: a valid request, checking the status, the important body fields, and the shape (`schema_lite`).
- **Validation error**: a missing or malformed field, checking for 400 or 422 and the error body.
- **Auth**: no token, and an invalid token, checking for 401 (or 403 for a valid token without permission).
- **Not found**: an ID that doesn't exist, checking for 404.
- **The main business rule**: the one thing this endpoint must get right (a duplicate email is refused, a total is computed, a deleted item is gone).

`apiproof coverage` shows each tested endpoint with the statuses its items expect, so you can see when only the happy path is covered.

Use data the test creates itself. Create a resource, `capture` its ID, and use `{{id}}` in later items. Never hard-code IDs from a database you didn't seed. Give created records unique values where the API requires them.

## Variables and secrets

- `{{name}}` resolves from `--var`, then values captured earlier in the run, then the environment's secrets file, then the environment file, then collection `variable`s.
- Put passwords, API keys and tokens only in `.apiproof/environments/local.secrets.json` (gitignored). Never write them into `collection.json`, `local.json` or any committed file. Reference them as `{{password}}`.
- Capture tokens from a login item (`"capture": { "token": "$.access_token" }`) and send them as `"Authorization": "Bearer {{token}}"`. apiproof redacts them from everything it writes.
- A path parameter scaffolded by `add` becomes `{{id}}`. `run` reports `variable.unresolved` until an earlier item captures it or the environment defines it.

## Safety rules

- Only run against local or test servers. Requests go only to the hosts in `allowed_hosts` in `apiproof.json` (localhost by default).
- Never add a host to `allowed_hosts`, and never pass `--allow-host` or `--yes`, on your own. Ask the user first, and say which host and why.
- Don't point tests at production data. DELETE, PUT and PATCH tests should act on records the test created.
- Never print or commit the contents of a `*.secrets.json` file.

## Reading diagnostics

Every problem is a diagnostic with a stable `code`, a location (`file`, `line`, `item_path`, `field`, `pointer`), `expected`, `found`, a `hint` and a `spec` anchor into docs/SPEC.md. Branch on `code`, not on the message. The `hint` is usually a copy-pasteable fix. One run reports every problem, so fix them all before re-running.

Exit codes: 0 passed, 1 a check failed, 2 config, lint or usage error (nothing was sent), 3 network error (is the app running, and is `base_url` right?).

Common codes:

| Code | What to do |
| --- | --- |
| `variable.unresolved` | Define the variable in the environment, or capture it in an earlier item; the hint names the item that captures it if one does |
| `run.host_not_allowed` | The URL's host isn't allowed. Fix `base_url`, or ask the user about the host |
| `check.status`, `check.body` | Compare `expected` and `found`. Fix the item if the test is wrong; report it if the API is wrong |
| `check.capture` | The capture path matched nothing; check the response body in the failure's hint |
| `inventory.path_invalid` | Use the canonical path from the hint, or let `apiproof inventory add` normalize it |
| `add.item_exists` | Pass a different `--name` for another case of the same endpoint |
| `coverage.untested` | `check` found an endpoint with no item; run the `apiproof add` command in the hint, then fill in the item |
| `drift.status`, `drift.field_added`, `drift.field_removed`, `drift.type_changed` | The API's response no longer matches the recorded example. Re-record with `apiproof run --record` if the change is intended; otherwise tell the user |
