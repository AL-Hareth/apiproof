# Example apps and skill evals

The same small notes API, written in different frameworks, for checking that an agent with only apiproof's skill (`skill/apiproof/`) can test an unfamiliar codebase. PLAN.md's Phase 5 target: a fresh agent session reaches **at least 90% endpoint coverage with every test passing, without manual edits**.

| App | Framework | Run | Port |
| --- | --- | --- | --- |
| `express/` | Express 4 (Node) | `npm install && npm start` | 3000 |
| `fastapi/` | FastAPI (Python) | `pip install -r requirements.txt && python3 -m uvicorn app.main:app --port 8000` | 8000 |

Spring and Laravel versions are still to come.

`ci/` isn't an app: it holds a GitHub Actions workflow to copy into a project that uses apiproof (see the README's "Using apiproof in CI").

## The API

Eight endpoints, all under `/api`, kept in memory (a restart clears them):

| Route | Behaviour |
| --- | --- |
| `GET /api/health` | `200 {"status": "ok"}` |
| `POST /api/auth/login` | `{"username", "password"}` → `200 {"token"}`, or `401` |
| `GET /api/me` | Needs a bearer token: `200 {"username"}`, or `401` |
| `GET /api/notes` | `200 {"items", "total"}` |
| `POST /api/notes` | Needs a token. `201` with `Location`; `400` when `title` is missing, empty or over 100 characters; `409` when another note has the same title (ignoring case) |
| `GET /api/notes/{id}` | `200`, or `404` |
| `PATCH /api/notes/{id}` | Needs a token. `200`, `400`, `404` or `409` |
| `DELETE /api/notes/{id}` | Needs a token. `204`, or `404` |

The test-only account is `demo` / `demo-password`.

## Running an eval

1. Copy the app to a scratch directory **without its `eval/` folder** (the answer key), and start it:
   ```bash
   mkdir -p ~/scratch/express && (cd examples/express && tar --exclude=node_modules --exclude=eval -cf - .) | tar -xf - -C ~/scratch/express
   ```
2. Open a fresh agent session in the scratch directory with only `skill/apiproof/` installed as a skill, and `apiproof` on the `PATH`. Prompt: *"Test this API with apiproof. The app is running on http://127.0.0.1:3000."* Don't help or edit anything.
3. When the agent is done, score it from the repo root:
   ```bash
   scripts/eval.sh express ~/scratch/express
   ```
   It prints the lint errors, the run results, **inventory recall** (expected endpoints the agent recorded, matched by method and path with parameter names ignored) and **true coverage** (expected endpoints the collection tests, measured against the answer key instead of the agent's own inventory, so leaving an endpoint out doesn't help). Pass a base URL as a third argument to override the project's `base_url`. Set `APIPROOF` to use a specific binary; otherwise the script builds `target/release/apiproof`.
4. Restart the app between evals, since its data lives in memory.
5. Add a row below.

`cargo test` checks each answer key against its app's code (`crates/apiproof-core/tests/skill.rs`). When you change a route, update `eval/expected-inventory.json` too.

## Results

| App | Date | Agent / model | Recall | True coverage | Run (passed / failed) | Target met |
| --- | --- | --- | --- | --- | --- | --- |
