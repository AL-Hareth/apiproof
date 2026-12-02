# Invalid fixtures

Malformed collections for `apiproof lint` (Phase 1). Each file should produce at least the errors listed.

| File | Expected lint errors |
| --- | --- |
| `bad-status.json` | `Bad status`: `x-assert.status` must be an integer, an array of integers, or a class like `"2xx"` |
| `unknown-operator.json` | `Unknown operator`: unknown matcher operator `between` at `x-assert.body["$.status"]` |
| `wrong-argument-type.json` | `Wrong argument`: `lt` needs a number at `x-assert.body["$.status"]`; empty operator object at `x-assert.body["$.code"]` |
| `unsupported-jsonpath.json` | `Filter path`: JSONPath filters aren't supported (`$.items[?(@.id)]`); `status` doesn't start with `$` |
| `missing-url.json` | `Users/No URL`: `request.url` is required |
| `not-json.json` | Not valid JSON (exit code 2) |
