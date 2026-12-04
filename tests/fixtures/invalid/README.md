# Invalid fixtures

Malformed collections for `apiproof lint` (Phase 1), plus `bad-inventory/`, a project whose `inventory.json` is malformed (Phase 5). Each file should produce at least the errors listed; `crates/apiproof-core/tests/lint.rs` checks the exact codes, fields and positions.

| File | Expected lint errors | Codes |
| --- | --- | --- |
| `bad-status.json` | `Bad status`: `x-assert.status` must be an integer, an array of integers, or a class like `"2xx"` | `assert.status_invalid` |
| `unknown-operator.json` | `Unknown operator`: unknown matcher operator `between` at `x-assert.body["$.status"]` | `assert.unknown_operator` |
| `wrong-argument-type.json` | `Wrong argument`: `lt` needs a number at `x-assert.body["$.status"]`; empty operator object at `x-assert.body["$.code"]` | `assert.wrong_argument`, `assert.empty_matcher` |
| `unsupported-jsonpath.json` | `Filter path`: JSONPath filters aren't supported (`$.items[?(@.id)]`); `status` doesn't start with `$` | `jsonpath.filter_unsupported`, `jsonpath.missing_root` |
| `bad-regex.json` | `Bad regex`: the `regex` pattern `^(ok` doesn't compile at `x-assert.body["$.status"].regex` | `assert.regex_invalid` |
| `missing-url.json` | `Users/No URL`: `request.url` is required | `request.url_missing` |
| `not-json.json` | Not valid JSON (exit code 2) | `json.syntax` |
| `bad-inventory/inventory.json` | Lower-case method, a `:id` path, a Windows path and line 0 in `source`; an endpoint without `source`; a misspelled `framework`; `GET /health` twice | `inventory.method_invalid`, `inventory.path_invalid`, `inventory.source_invalid`, `inventory.field_missing`, `inventory.unknown_field` (warning), `inventory.duplicate` |
