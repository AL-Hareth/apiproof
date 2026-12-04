# Test fixtures

Each directory except `server/` and `invalid/` is an apiproof project, laid out like `.apiproof/` (see docs/SPEC.md section 1). Every collection targets the fixture server; `environments/local.json` points `base_url` at `http://localhost:8787`, and tests override it with the spawned server's address.

| Fixture | Covers |
| --- | --- |
| `basic/` | Login → capture token → create user → get user; a 404 case. Also has Markdown descriptions and an `inventory.json` (source lines in the fixture server), for the viewer and `coverage` |
| `folders-vars/` | Nested folders, URL objects, urlencoded bodies, disabled entries, variable precedence |
| `matchers/` | Every `x-assert` key and matcher operator, all passing |
| `postman-export/` | A realistic Postman export (scripts, auth, form-data, saved examples, unknown fields) for round-trip tests |
| `invalid/` | Malformed collections for lint, and `bad-inventory/`, a project with a malformed `inventory.json`; see its README |
| `server/` | The fixture HTTP server (`apiproof-fixture-server` crate) |

The `*.secrets.json` files here hold test-only values and are committed on purpose; the root `.gitignore` excludes secrets files everywhere else.

All JSON (outside `invalid/`) must be in canonical form: 2-space indent, `\n` line endings, one trailing newline. `tests/fixtures/server/tests/fixtures_format.rs` checks this.
