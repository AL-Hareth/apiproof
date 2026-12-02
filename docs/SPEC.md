# apiproof file format specification

Spec version **0.1** (draft). This document is the contract between the CLI, the viewer, the agent skill and users' repositories. Any change to a format described here is made in the same PR as the code that implements it, and is logged in [Changelog](#12-versioning-and-changelog).

The key words MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

Contents:

1. [Project layout](#1-project-layout)
2. [Collection: supported Postman v2.1 subset](#2-collection-supported-postman-v21-subset)
3. [`x-assert`](#3-x-assert)
4. [`x-volatile` and `x-meta`](#4-x-volatile-and-x-meta)
5. [`apiproof.json`](#5-apiproofjson)
6. [`inventory.json`](#6-inventoryjson)
7. [Environment files](#7-environment-files)
8. [Variables and precedence](#8-variables-and-precedence)
9. [JSONPath subset](#9-jsonpath-subset)
10. [Exit codes](#10-exit-codes)
11. [Output determinism](#11-output-determinism)
12. [Versioning and changelog](#12-versioning-and-changelog)

---

## 1. Project layout

`apiproof init` creates a `.apiproof/` directory at the root of the user's project. Every command that takes a project argument accepts the path to this directory, and defaults to `./.apiproof`.

```
.apiproof/
  apiproof.json              # project config (section 5)              committed
  collection.json            # Postman v2.1 + x-* extensions (2-4)     committed
  inventory.json             # discovered endpoints (section 6)        committed
  environments/
    local.json               # environment (section 7)                 committed, no secrets
    local.secrets.json       # secret values (section 7)               gitignored
  runs/                      # run logs and reports                    gitignored
  site/                      # output of `apiproof build`              gitignored
```

`init` appends these entries to the project's `.gitignore` (creating it if needed), and does not duplicate entries that already exist:

```gitignore
# apiproof
.apiproof/environments/*.secrets.json
.apiproof/runs/
.apiproof/site/
```

The test fixtures under `tests/fixtures/<name>/` in the apiproof repo use the same layout, minus the `.apiproof` directory level.

## 2. Collection: supported Postman v2.1 subset

`collection.json` is a [Postman Collection v2.1](https://schema.postman.com/collection/json/v2.1.0/draft-07/docs/index.html) document. The repo copy is the source of truth; Postman is only an export target (`apiproof export-postman`), and edits made in Postman are not imported back.

### 2.1 Supported fields

| Location | Field | Support |
| --- | --- | --- |
| root | `info.name`, `info.description`, `info.schema`, `info._postman_id` | Read and written |
| root, folder | `item` | Folders nest to any depth. An entry with `request` is a request item; an entry with `item` is a folder |
| root | `variable` | Collection variables: `[{key, value, type?, disabled?}]` |
| item | `name`, `description`, `request`, `response` | Read and written |
| request | `method` | Any upper-case HTTP method. Defaults to `GET` when absent |
| request | `url` | A string, or an object with `raw` (required), `protocol`, `host`, `port`, `path`, `query`, `variable`. When both `raw` and the parts are present, `raw` wins |
| request | `header` | `[{key, value, disabled?, description?}]`. Disabled headers are not sent |
| request | `body` (`mode: "raw"`) | `raw` string, plus optional `options.raw.language` (`json`, `text`, `xml`, `html`, `javascript`). With `json`, a `Content-Type: application/json` header is added if none is set |
| request | `body` (`mode: "urlencoded"`) | `urlencoded: [{key, value, disabled?}]`, sent as `application/x-www-form-urlencoded` |
| request | `description` | Markdown, shown in the viewer |
| item | `response` | Saved examples: `{name, originalRequest, status, code, header, body, _postman_previewlanguage?}` |

### 2.2 Preserved but not applied

These fields are loaded and written back unchanged, but apiproof does not act on them in the MVP. `apiproof lint` reports a **warning** for each one.

- `event` (pre-request and test scripts). apiproof never executes JavaScript.
- `auth` at any level. Use a header with a `{{token}}` variable instead. Whether to apply `auth` is decided in Phase 2.
- `body` modes `formdata`, `file` and `graphql`. Deferred; items using them can't be run.
- `protocolProfileBehavior`, `proxy`, `certificate`.

### 2.3 Unknown fields

Every object in the collection keeps fields it doesn't recognize, in their original position. Loading and saving a collection MUST NOT change it, other than the normalization in [section 11](#11-output-determinism).

### 2.4 Example

```json
{
  "info": {
    "_postman_id": "6b1f4c2e-0000-4000-8000-000000000001",
    "name": "Users API",
    "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
  },
  "item": [
    {
      "name": "Users",
      "item": [
        {
          "name": "Create user",
          "request": {
            "method": "POST",
            "url": "{{base_url}}/users",
            "header": [
              { "key": "Authorization", "value": "Bearer {{token}}" }
            ],
            "body": {
              "mode": "raw",
              "raw": "{\n  \"name\": \"Ada\",\n  \"email\": \"ada@example.com\"\n}",
              "options": { "raw": { "language": "json" } }
            }
          },
          "x-assert": {
            "status": 201,
            "body": {
              "$.email": "ada@example.com"
            },
            "capture": {
              "user_id": "$.id"
            }
          },
          "response": []
        },
        {
          "name": "Search users",
          "request": {
            "method": "GET",
            "url": {
              "raw": "{{base_url}}/users?limit=10",
              "host": ["{{base_url}}"],
              "path": ["users"],
              "query": [{ "key": "limit", "value": "10" }]
            }
          },
          "x-assert": { "status": 200 },
          "response": []
        },
        {
          "name": "Login (form)",
          "request": {
            "method": "POST",
            "url": "{{base_url}}/auth/login",
            "body": {
              "mode": "urlencoded",
              "urlencoded": [
                { "key": "username", "value": "{{username}}" },
                { "key": "password", "value": "{{password}}" }
              ]
            }
          },
          "x-assert": { "status": 200 },
          "response": []
        }
      ]
    }
  ],
  "variable": [
    { "key": "base_url", "value": "http://localhost:8787" }
  ]
}
```

Saved response example (as written by `run --record` in Phase 3):

```json
{
  "name": "201 Created",
  "originalRequest": {
    "method": "POST",
    "url": "{{base_url}}/users",
    "header": [
      { "key": "Authorization", "value": "Bearer {{token}}" }
    ],
    "body": {
      "mode": "raw",
      "raw": "{\n  \"name\": \"Ada\",\n  \"email\": \"ada@example.com\"\n}",
      "options": { "raw": { "language": "json" } }
    }
  },
  "status": "Created",
  "code": 201,
  "_postman_previewlanguage": "json",
  "header": [
    { "key": "Content-Type", "value": "application/json" }
  ],
  "body": "{\n  \"id\": \"<volatile>\",\n  \"name\": \"Ada\",\n  \"email\": \"ada@example.com\"\n}"
}
```

## 3. `x-assert`

`x-assert` is an object on a request item, next to `request`. It describes what a passing response looks like. It is data only: there are no expressions and no scripts. Every key is optional; an item with no `x-assert` passes if a response is received.

| Key | Value | Meaning |
| --- | --- | --- |
| `status` | integer, array of integers, or class string | Response status code. `"2xx"`, `"3xx"`, `"4xx"`, `"5xx"` match a class |
| `headers` | object: header name → [matcher](#32-matchers) | Header names match case-insensitively. When a header repeats, the matcher is applied to the values joined with `", "` |
| `body` | object: [JSONPath](#9-jsonpath-subset) → matcher | Evaluated against the response body parsed as JSON. A non-JSON body fails every `body` entry |
| `capture` | object: variable name → source | Stores values for later requests (see [3.4](#34-capture)) |
| `duration_ms` | comparison object | Total response time in milliseconds, for example `{"lte": 500}` |
| `schema_lite` | object | A light shape check of the whole body (see [3.5](#35-schema_lite)) |

Keys of `headers`, `body` and `capture` are checked in document order, and every failure is reported, not just the first.

### 3.1 Example

```json
{
  "x-assert": {
    "status": 201,
    "headers": {
      "Content-Type": { "contains": "application/json" },
      "Location": { "regex": "^/users/[0-9a-f-]+$" }
    },
    "body": {
      "$.id": { "type": "string", "len": { "gte": 1 } },
      "$.email": "{{email}}",
      "$.role": { "one_of": ["admin", "member"] },
      "$.tags": { "contains": "new" },
      "$.password": { "absent": true },
      "$.profile": { "equals": { "bio": null } }
    },
    "capture": {
      "user_id": "$.id",
      "user_url": "header:Location"
    },
    "duration_ms": { "lte": 500 },
    "schema_lite": {
      "type": "object",
      "required": ["id", "name", "email"]
    }
  }
}
```

### 3.2 Matchers

A matcher is one of:

- **A JSON scalar or array**: the value must equal it (deep equality, see `equals`). `"ada@example.com"`, `42`, `true`, `null`, `[1, 2]`.
- **A JSON object**: an *operator object*. Every key is an operator, and the matcher passes only if **all** of them pass. A bare object is never a literal; to compare against an object, use `{"equals": {...}}`.

| Operator | Argument | Passes when the value… |
| --- | --- | --- |
| `equals` | any JSON | deep-equals the argument. Numbers compare numerically (`1` equals `1.0`); object key order is ignored |
| `exists` | `true` / `false` | `true`: the path matches at least one value (which may be `null`). `false`: same as `absent: true` |
| `absent` | `true` | the path matches nothing |
| `type` | `"string"`, `"number"`, `"integer"`, `"boolean"`, `"null"`, `"array"`, `"object"` | has that JSON type. `"integer"` is a number with no fractional part |
| `contains` | string or any JSON | is a string containing the argument as a substring, or an array with an element equal to the argument |
| `regex` | string | is a string that the pattern matches anywhere (unanchored; use `^…$` to anchor). Syntax is that of the `regex-lite` crate |
| `lt`, `lte`, `gt`, `gte` | number | is a number less than / at most / greater than / at least the argument |
| `len` | integer, or an object of `lt`/`lte`/`gt`/`gte`/`equals` | has that length: characters of a string, elements of an array, or keys of an object |
| `one_of` | array | equals one of the elements |

Rules:

- An unknown operator, a wrong argument type (for example `{"lt": "5"}`) or an empty operator object is a **lint error**.
- If a JSONPath matches nothing, every operator except `exists: false` and `absent: true` fails with "path not found".
- If a JSONPath matches several values (`[*]`, `..key`), the matcher must pass for **every** matched value. `exists` and `absent` look at the match count instead.
- Header matchers see header values as strings. Use `regex` or `contains` for partial checks.

### 3.3 Templating inside `x-assert`

String values in matchers (literals, `equals`, `contains`, `one_of` elements) go through [variable resolution](#8-variables-and-precedence) before comparison, so `"$.email": "{{email}}"` works. `regex` patterns, JSONPath keys and `capture` sources are **not** templated.

### 3.4 `capture`

Each entry maps a variable name to a source:

- A JSONPath (starting with `$`) into the JSON body. It must match exactly one value.
- `"header:<Name>"`: a response header, matched case-insensitively.

Captures run after assertions, for passing and failing items alike, so a failing assertion doesn't cascade into unresolved-variable errors. A capture whose source matches nothing is reported as a failure. Captured strings are stored as-is; any other JSON value is stored as its compact JSON text (`42`, `true`, `{"a":1}`). Captured values are available to every later request in the run.

### 3.5 `schema_lite`

```json
{
  "schema_lite": {
    "type": "array",
    "items": {
      "type": "object",
      "required": ["id", "email"]
    }
  }
}
```

| Key | Meaning |
| --- | --- |
| `type` | Required. Same type names as the `type` operator |
| `required` | For `object`: keys that must be present |
| `items` | For `array`: a nested `schema_lite` that every element must satisfy |

That's all of it. For anything richer, use `body` matchers.

## 4. `x-volatile` and `x-meta`

Phase 3 implements the behavior; the shapes are fixed here.

### 4.1 `x-volatile`

An array of JSONPaths on a request item. When `run --record` saves a response example, each matched value in the recorded body is replaced with the string `"<volatile>"`, so IDs and timestamps don't churn git on every recording.

```json
{
  "name": "Create user",
  "request": { "method": "POST", "url": "{{base_url}}/users" },
  "x-volatile": ["$.id", "$.created_at", "$.items[*].updated_at"],
  "x-assert": { "status": 201 }
}
```

### 4.2 `x-meta`

Written by `run`, never by hand. On a request item:

```json
{
  "x-meta": {
    "last_verified": "2026-12-02T10:15:00Z",
    "result": "pass",
    "duration_ms": 42
  }
}
```

`result` is `"pass"` or `"fail"`. `last_verified` is the UTC time of the most recent passing run, in RFC 3339 format with second precision.

On the collection root:

```json
{
  "x-meta": {
    "last_run": "2026-12-02T10:15:03Z",
    "env": "local",
    "passed": 11,
    "failed": 1,
    "duration_ms": 873
  }
}
```

## 5. `apiproof.json`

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

| Field | Type | Default | Meaning |
| --- | --- | --- | --- |
| `version` | string | required | Spec version this file was written for |
| `name` | string | required | Project display name |
| `default_env` | string | `"local"` | Environment used when `--env` is not given |
| `allowed_hosts` | array of strings | `["localhost", "127.0.0.1", "[::1]"]` | Hosts requests may go to. Exact host match, port ignored; a leading `*.` matches any subdomain (but not the bare domain). Other hosts need `--allow-host` on the command line |
| `redaction.headers` | array of strings | `[]` | Extra header names whose values are redacted (case-insensitive) |
| `redaction.body_paths` | array of JSONPaths | `[]` | Body values that are redacted |
| `redaction.patterns` | array of regexes | `[]` | Any matching text, anywhere, is redacted |

Redaction rules that always apply and can't be turned off:

- The headers `Authorization`, `Cookie`, `Set-Cookie` and `Proxy-Authorization`.
- The value of every variable loaded from a `*.secrets.json` file, wherever it appears.

Redacted values are replaced with `"<redacted>"`. Redaction runs before anything is written to disk: saved examples, `x-meta`, run logs and reports.

The safety rules from PLAN.md also apply: DELETE, PUT and PATCH requests to a host that isn't `localhost`, `127.0.0.1` or `[::1]` need interactive confirmation, or `--yes`.

## 6. `inventory.json`

The endpoints that exist in the user's code, as found by an agent and recorded with `apiproof inventory add`. Used by `coverage` and by the viewer's source links.

```json
{
  "version": "0.1",
  "endpoints": [
    {
      "method": "GET",
      "path": "/users/{id}",
      "source": { "file": "src/routes/users.ts", "line": 42 },
      "framework": "express"
    },
    {
      "method": "POST",
      "path": "/users",
      "source": { "file": "src/routes/users.ts", "line": 18 }
    }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `method` | Upper-case HTTP method |
| `path` | Path only, no host or query. Path parameters are written `{name}`, whatever the framework's own syntax (`:id`, `<int:id>`, `{id}`) |
| `source.file` | Path relative to the project root, using `/` on every OS |
| `source.line` | 1-based line number of the route definition |
| `framework` | Optional free-text hint, such as `express`, `fastapi`, `spring` |

Endpoints are kept sorted by `path`, then `method`. For coverage matching, a collection item's path segments that are `:name`, `{name}` or a whole `{{var}}` count as parameters.

## 7. Environment files

`environments/<name>.json` uses the Postman environment format, so it can be imported into Postman directly. It's committed and MUST NOT contain secrets.

```json
{
  "id": "0d6c3f9a-0000-4000-8000-000000000002",
  "name": "local",
  "values": [
    { "key": "base_url", "value": "http://localhost:8787", "type": "default", "enabled": true },
    { "key": "username", "value": "ada", "type": "default", "enabled": true }
  ],
  "_postman_variable_scope": "environment"
}
```

`environments/<name>.secrets.json` has the same format and is gitignored. Its values are merged over the environment's values, key by key.

```json
{
  "name": "local",
  "values": [
    { "key": "password", "value": "correct-horse", "type": "secret", "enabled": true }
  ]
}
```

Entries with `"enabled": false` are ignored. Unknown fields are preserved.

## 8. Variables and precedence

References are written `{{name}}`. Names match `[A-Za-z0-9_.-]+`. Names starting with `$` (Postman dynamic variables such as `{{$guid}}`) aren't supported in the MVP and are reported as unresolved.

Resolution applies to the URL, header names and values, raw bodies, urlencoded keys and values, and the `x-assert` strings listed in [3.3](#33-templating-inside-x-assert). It's a single pass: a resolved value is not scanned again for `{{…}}`.

When a name is defined in more than one place, the first match in this list wins:

1. `--var name=value` on the command line
2. Values captured earlier in the same run
3. The environment's secrets file
4. The environment file
5. Collection `variable`s

A reference that resolves nowhere is an error, reported with the item path (for example `Users/Create user: unresolved variable {{token}} in header Authorization`). The request isn't sent.

## 9. JSONPath subset

| Syntax | Meaning | Example |
| --- | --- | --- |
| `$` | The root value | `$` |
| `.key` | Object member. Key characters: `[A-Za-z0-9_-]` | `$.user.email` |
| `['key']` | Object member, any characters. `\'` and `\\` are escapes | `$['content-type']` |
| `[n]` | Array element, 0-based | `$.items[0]` |
| `[-n]` | Array element from the end | `$.items[-1]` |
| `[*]` | Every element of an array, or every value of an object | `$.items[*].id` |
| `..key` | `key` at any depth (recursive descent) | `$..id` |

Not supported in the MVP: filters (`[?(...)]`), slices (`[1:3]`), unions (`[0,1]`) and functions. Using them is a lint error. A path MUST start with `$`.

Example: given

```json
{ "items": [ { "id": "a", "tags": ["x"] }, { "id": "b", "tags": [] } ], "total": 2 }
```

`$.items[*].id` matches `"a"` and `"b"`; `$.items[-1].tags` matches `[]`; `$..id` matches `"a"` and `"b"`; `$.missing` matches nothing.

## 10. Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Everything ran and every assertion passed |
| 1 | At least one assertion failed |
| 2 | Config, usage or lint error. Nothing was sent, or the run stopped before sending |
| 3 | Network error: at least one request couldn't be completed (connection refused, DNS, TLS, timeout) |

When more than one applies, the highest code wins: a run with both failed assertions and a network error exits 3.

## 11. Output determinism

Every JSON file apiproof writes MUST be byte-for-byte reproducible from the same input:

- 2-space indentation, `\n` line endings on every OS, and a single trailing newline.
- Object keys stay in their loaded order. New keys are added in the order shown in this spec's examples, after existing keys.
- Strings are UTF-8, with non-ASCII characters written as-is, not `\u` escaped. `/` is not escaped.
- Numbers are written as they were read.
- No timestamps or random values are written, except in `x-meta` and `runs/`.

Postman's own exports use tab indentation, so the first save of an imported export reindents it. After that, loading and saving MUST produce no diff.

## 12. Versioning and changelog

The spec version is `MAJOR.MINOR`. Until 1.0, any minor version may change formats; after 1.0, minor versions only add optional fields. `apiproof.json` and `inventory.json` carry the version they were written for. A tool reading a newer **major** version refuses with exit code 2.

### Changelog

- **0.1** (2026-12-02): Initial draft (Phase 0).
