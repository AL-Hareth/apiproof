# x-assert reference

`x-assert` sits on a request item, next to `request`. It is data only: no expressions, no scripts. Every key is optional. Unknown keys are lint errors, so `apiproof lint` catches typos. The full grammar is in docs/SPEC.md §3.

| Key | Value |
| --- | --- |
| `status` | `201`, `[200, 204]`, or a class: `"2xx"`, `"4xx"` |
| `headers` | header name → matcher (names match case-insensitively) |
| `body` | JSONPath → matcher, against the JSON body |
| `capture` | variable name → JSONPath, or `"header:<Name>"` |
| `duration_ms` | comparison object, e.g. `{ "lte": 500 }` |
| `schema_lite` | `{ "type": "object", "required": [...] }`, or `{ "type": "array", "items": {...} }` |

## Matchers

A JSON scalar or array means "equals". An object is an operator object, and every operator in it must pass.

| Operator | Argument | Passes when the value |
| --- | --- | --- |
| `equals` | any JSON | deep-equals it (use this to compare objects) |
| `exists` | `true` / `false` | is present (even `null`) / is absent |
| `absent` | `true` | is absent |
| `type` | `"string"`, `"number"`, `"integer"`, `"boolean"`, `"null"`, `"array"`, `"object"` | has that type |
| `contains` | string or JSON | contains the substring, or the array has the element |
| `regex` | string | matches the pattern (unanchored; use `^…$`) |
| `lt`, `lte`, `gt`, `gte` | number | compares as stated |
| `len` | integer, or `{ "gte": 1 }` etc. | has that many characters, elements or keys |
| `one_of` | non-empty array | equals one of the elements |

A path that matches several values (`[*]`, `..key`) must pass for every value. String values are templated, so `"$.email": "{{email}}"` works. `regex` patterns, paths and capture sources are not templated.

## JSONPath subset

`$` root, `.key`, `['key with spaces']`, `[0]`, `[-1]` (from the end), `[*]` (every element), `..key` (any depth). Every path starts with `$`. Filters `[?(...)]`, slices `[1:3]`, unions `[0,1]` and functions are not supported. Lint reports them.

## Examples

Each example below is a complete `x-assert` object. They are linted by apiproof's own test suite, so they stay valid.

Create a resource, check its shape, and capture its ID for later items:

```json
{
  "status": 201,
  "headers": { "Content-Type": { "contains": "application/json" } },
  "body": {
    "$.id": { "type": "string", "len": { "gte": 1 } },
    "$.email": "{{email}}",
    "$.password": { "absent": true }
  },
  "capture": { "user_id": "$.id" },
  "schema_lite": { "type": "object", "required": ["id", "email"] }
}
```

Log in and capture the token (send it later as `"Authorization": "Bearer {{token}}"`):

```json
{
  "status": 200,
  "body": { "$.token": { "type": "string" } },
  "capture": { "token": "$.token" }
}
```

A validation error:

```json
{
  "status": [400, 422],
  "body": { "$.error": { "exists": true } }
}
```

Missing or invalid auth:

```json
{
  "status": 401
}
```

Not found:

```json
{
  "status": 404,
  "body": { "$.error": { "type": "string" } }
}
```

A list: every element has the right shape, and the list isn't empty:

```json
{
  "status": 200,
  "body": {
    "$.items": { "len": { "gte": 1 } },
    "$.items[*].id": { "type": "string" },
    "$.items[*].role": { "one_of": ["admin", "member"] },
    "$.total": { "type": "integer", "gte": 1 }
  },
  "schema_lite": { "type": "object", "required": ["items", "total"] },
  "duration_ms": { "lte": 1000 }
}
```

A redirect, capturing the `Location` header:

```json
{
  "status": "3xx",
  "headers": { "Location": { "regex": "^/users/" } },
  "capture": { "user_url": "header:Location" }
}
```

## Stable recordings

`apiproof run --record` saves passing responses as docs examples. Values that change on every run (IDs, timestamps, `Location`) would churn git, so list them in `x-volatile` on the item. They are saved as `"<volatile>"`:

```json
{
  "name": "Create user",
  "request": { "method": "POST", "url": "{{base_url}}/users" },
  "x-volatile": ["$.id", "$.created_at", "header:Location"],
  "x-assert": { "status": 201 }
}
```
