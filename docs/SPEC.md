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
13. [Lint and diagnostics](#13-lint-and-diagnostics)
14. [Running](#14-running)
15. [Viewer](#15-viewer)
16. [Agent commands](#16-agent-commands)
17. [Postman export](#17-postman-export)
18. [Drift and CI](#18-drift-and-ci)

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

`init` takes the project root (default: the current directory) and an optional `--name` (default: the root directory's name). It creates only the files that don't exist yet and never overwrites one, so running it again is safe. It writes these files, all deterministic (no random IDs):

| File | Contents |
| --- | --- |
| `apiproof.json` | `{"version": "0.1", "name": <name>, "default_env": "local", "allowed_hosts": ["localhost", "127.0.0.1", "[::1]"], "redaction": {"headers": [], "body_paths": [], "patterns": []}}` |
| `collection.json` | `{"info": {"name": <name>, "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"}, "item": []}` |
| `environments/local.json` | `{"name": "local", "values": [{"key": "base_url", "value": "http://localhost:8080", "type": "default", "enabled": true}], "_postman_variable_scope": "environment"}` |
| `environments/local.secrets.json` | `{"name": "local", "values": []}` |
| `inventory.json` | `{"version": "0.1", "endpoints": []}` |

`runs/` and `site/` are created by the commands that write to them (`run` and `build`, §15). In `.gitignore`, only missing entries are appended, and the `# apiproof` header is added only if it isn't already there.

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
- `auth` at any level. apiproof has no built-in auth: a setup item logs in and captures the token (`"capture": {"token": "$.token"}`), and later items send `Authorization: Bearer {{token}}` as a header. Decided in Phase 2.
- `body` modes `formdata`, `file` and `graphql`. Deferred past the MVP; `run` fails such an item with `run.body_unsupported` and sends nothing.
- `protocolProfileBehavior`, `proxy`, `certificate`.

### 2.3 Unknown fields

Every object in the collection keeps fields it doesn't recognize, in their original position. Loading and saving a collection MUST NOT change it, other than the normalization in [section 11](#11-output-determinism).

Implementation note: apiproof stores a collection as the loaded JSON tree (with key order and number text preserved) and saves that tree back, so known and unknown fields alike keep their position. The typed model used by lint and the runner is a read-only view parsed from the tree. Changes (recorded examples, `x-meta`) are made to the tree in place: existing keys keep their position, new keys are appended.

### 2.4 Shorthands and lenient reads

These Postman forms are accepted as they appear in real exports:

- `"request": "<url>"` is a `GET` to that URL.
- `"body": {}` (no `mode`) and `"header": null` mean no body and no headers.
- A missing header, query or urlencoded `value` (or `null`) is the empty string.
- `description` may be a string or an object with `content`.
- Saved `response` examples are read leniently; malformed fields in them are kept but not reported.

### 2.5 Example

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

Any other key inside `x-assert` is a lint error (`assert.unknown_key`). `status` codes must be 100–599; a status array must not be empty; the class string is lower-case. `duration_ms` takes `lt`, `lte`, `gt` and `gte`. Header names in `headers` must be valid HTTP header names.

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
| `len` | non-negative integer, or an object of `lt`/`lte`/`gt`/`gte`/`equals` | has that length: characters of a string, elements of an array, or keys of an object |
| `one_of` | non-empty array | equals one of the elements |

Rules:

- An unknown operator, a wrong argument type (for example `{"lt": "5"}`) or an empty operator object is a **lint error**. `absent` only accepts `true`.
- `regex` patterns are compiled when the collection is loaded, so `lint` reports invalid syntax as `assert.regex_invalid`.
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

Both keep `run --record` (§14.5) from churning git: re-recording an API that hasn't changed MUST produce no diff.

### 4.1 `x-volatile`

An array on a request item. Each entry is either a JSONPath into the response body, or `"header:<Name>"` for a response header (matched case-insensitively, as in `capture`). When `run --record` saves a response example, each matched body value and each named header's value is replaced with the string `"<volatile>"`, so IDs, timestamps and `Location` URLs don't churn git on every recording.

```json
{
  "name": "Create user",
  "request": { "method": "POST", "url": "{{base_url}}/users" },
  "x-volatile": ["$.id", "$.created_at", "$.items[*].updated_at", "header:Location"],
  "x-assert": { "status": 201 }
}
```

An entry that isn't a string is a `volatile.wrong_type` error; `header:` followed by an invalid header name is `volatile.header_invalid`.

### 4.2 `x-meta`

Written by `run --record`, never by hand. It changes only when something real changes, so it holds no durations or run times (those are in the run log, §14.6). On a request item:

```json
{
  "x-meta": {
    "last_verified": "2026-12-02T10:15:00Z",
    "result": "pass"
  }
}
```

`result` is `"pass"` or `"fail"`. `last_verified` is a UTC time in RFC 3339 format with second precision. When an item is recorded:

- **Passed:** `result` becomes `"pass"`. `last_verified` is set to the run's time only if it was missing, the item's saved example was added or updated, or `result` was not already `"pass"`. Re-recording an unchanged passing item changes nothing.
- **Failed after a response:** `result` becomes `"fail"`; `last_verified` keeps the time the item last passed.
- **Failed without being sent** (for example an unresolved variable after an earlier item failed), **network error, or not run:** `x-meta` is left as it was, because nothing was learned about the API.

On the collection root:

```json
{
  "x-meta": {
    "env": "local",
    "passed": 11,
    "failed": 1
  }
}
```

`env` is the environment of the latest recording. `passed` and `failed` count the items whose `x-meta.result` is `"pass"` or `"fail"`, across the whole collection, whichever items the latest run selected.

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

Redacted values are replaced with `"<redacted>"`. Redaction runs before anything is written to disk or printed: saved examples, `x-meta`, run logs, reports and JUnit files. It has two steps, in this order:

1. **Structural.** The value of every redacted header, and every body value matched by `redaction.body_paths` (in request and response bodies), becomes `"<redacted>"`.
2. **Masking.** Every known secret string, and every match of `redaction.patterns`, is replaced with `<redacted>` in every string value (object keys are left alone). The known secrets are:
   - every value from the environment's `*.secrets.json` file (not overridden by `--var`);
   - the value, at the end of the run, of every variable used inside a redacted request header anywhere in the collection. With `"Authorization": "Bearer {{token}}"`, the captured `token` is masked everywhere, including in the login response that returned it, even when only the login item runs;
   - the value of every redacted header sent or received during the run, and its credential after a `Bearer`, `Basic` or `Token` scheme.

   Values learned in the last two ways are masked only if they are at least 8 characters long, so a short value doesn't garble unrelated text; they are still redacted wherever they appear as a redacted header.

A `redaction.patterns` entry that doesn't compile is a lint error (`config.pattern_invalid`), because a pattern that can't run would let secrets through.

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
| `version` | Required. Spec version the file was written for (§12) |
| `endpoints` | Required. Array of endpoints |
| `method` | Required. Upper-case HTTP method |
| `path` | Required. Path only, in canonical form (below) |
| `source.file` | Required. Path relative to the project root, using `/` on every OS. Not absolute, and no `..` segment |
| `source.line` | Required. 1-based line number of the route definition |
| `framework` | Optional free-text hint, such as `express`, `fastapi`, `spring` |

The project root is the directory that holds `.apiproof/` (for a project directory not named `.apiproof`, such as the test fixtures, the project directory itself).

**Canonical paths.** A path starts with `/`, has no query, fragment, empty segment or trailing `/` (except the root path `/`), and writes every path parameter as `{name}`, whatever the framework's own syntax. `apiproof inventory add` rewrites paths into this form; lint rejects any other form, with the canonical path in the hint:

| Written | Canonical |
| --- | --- |
| `/users/:id`, `/users/:id(\d+)` (Express, Gin, Rails) | `/users/{id}` |
| `/files/*filepath`, `/files/{*rest}` (Gin, Axum) | `/files/{filepath}`, `/files/{rest}` |
| `/users/<int:id>`, `/users/<id>` (Flask, Django) | `/users/{id}` |
| `/users/{id:int}`, `/users/{id?}` (ASP.NET, Laravel) | `/users/{id}` |
| `/posts/[slug]`, `/docs/[...path]` (Next.js) | `/posts/{slug}`, `/docs/{path}` |
| `{{base_url}}/users/{{id}}`, `http://localhost:3000/users?page=2` | `/users/{id}`, `/users` |

A parameter name is the leading run of `[A-Za-z0-9_-]` characters inside the syntax (`{id:\d+}` → `id`).

The same method and path MUST NOT appear twice. Writers keep endpoints sorted by `path`, then `method`; readers accept any order.

For matching (`coverage`, §16.2, and the viewer's source links, §15.3), a collection item's path segments that are `:name`, `{name}` or a whole `{{var}}` count as parameters.

The file is optional: without it, `coverage` reports `file.missing` and the viewer shows no source links. When it exists, `lint`, `run`, `serve`, `build`, `add` and `coverage` validate it (§13), so a malformed inventory stops them.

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
| 2 | Config, usage or lint error: nothing was sent, or the run stopped before sending. Also used when the requests ran but the run log or the recorded collection couldn't be written (`file.write`, in the report's `errors`) |
| 3 | Network error: at least one request couldn't be completed (connection refused, DNS, TLS, timeout) |

When more than one applies, the highest code wins: a run with both failed assertions and a network error exits 3.

## 11. Output determinism

Every JSON file apiproof writes MUST be byte-for-byte reproducible from the same input:

- 2-space indentation, `\n` line endings on every OS, and a single trailing newline.
- Object keys stay in their loaded order. New keys are added in the order shown in this spec's examples, after existing keys.
- Strings are UTF-8, with non-ASCII characters written as-is, not `\u` escaped. `/` is not escaped.
- Numbers are written as they were read (`1.10` stays `1.10`, big integers keep every digit). The one exception: exponents are written with a lower-case `e` and an explicit sign (`1E3` becomes `1e+3`).
- A leading UTF-8 byte order mark is dropped.
- No timestamps or random values are written, except `x-meta.last_verified` (§4.2) and the files in `runs/`.

Postman's own exports use tab indentation, so the first save of an imported export reindents it. After that, loading and saving MUST produce no diff.

## 12. Versioning and changelog

The spec version is `MAJOR.MINOR`. Until 1.0, any minor version may change formats; after 1.0, minor versions only add optional fields. `apiproof.json` and `inventory.json` carry the version they were written for. A tool reading a newer **major** version refuses with exit code 2.

### Changelog

- **0.1** (2026-12-02): Initial draft (Phase 0).
- **0.1, Phase 1 amendment** (2026-12-02): Added §13 (lint and diagnostics), the `init` file contents (§1), the stored-tree note and lenient reads (§2.3, §2.4), stricter `x-assert` rules (§3, §3.2), and the number and BOM notes (§11). No file format changed, so the version stays 0.1.
- **0.1, Phase 2 amendment** (2026-12-03): Added §14 (running: options, preflight, the run report and JUnit output), the run and network diagnostic codes in §13.2, the auth and form-data decisions (§2.2), and regex validation at load time (§3.2). No stored file format changed, so the version stays 0.1.
- **0.1, Phase 3 amendment** (2026-12-04): Added `run --record` (§14.5) and the run log (§14.6). `x-volatile` accepts `header:<Name>` entries (§4.1). `x-meta` drops `duration_ms` and `last_run`, and changes only on a real change (§4.2). Redaction gained its two-step order and learned secrets (§5). New codes `volatile.header_invalid` and `config.pattern_invalid`; a write failure after a run exits 2 (§10). The version stays 0.1: the formats are still a draft and no released tool wrote the old `x-meta` shape.
- **0.1, Phase 4 amendment** (2026-12-04): Added §15 (the viewer: `serve`, `build` and `site.json`), the lenient `inventory.json` read (§6), and the codes `inventory.invalid`, `serve.bind_failed` and `build.would_overwrite`. No stored file format changed, so the version stays 0.1.
- **0.1, Phase 5 amendment** (2026-12-04): Added §16 (the agent commands `inventory add`, `inventory list`, `coverage` and `add`). `inventory.json` is now validated strictly by lint, with canonical paths and no duplicates (§6), replacing the lenient read and its `inventory.invalid` warning (never released) with the `inventory.*` codes in §13.2. New codes `inventory.source_not_found`, `add.item_exists` and `add.folder_is_request`. The file's fields didn't change, so the version stays 0.1.
- **0.1, Phase 6 amendment** (2026-12-12): Added §17 (`export-postman`: a one-way copy of the collection for Postman and Newman, with each `x-assert` turned into a test script) and the code `export.would_overwrite`. No stored file format changed, so the version stays 0.1.
- **0.1, Phase 7 amendment** (2026-12-12): Added §18 (`diff`, which compares the newest run log with the recorded examples, and `check`, the CI gate) and the codes `diff.no_run_log`, `drift.status`, `drift.field_added`, `drift.field_removed`, `drift.type_changed`, `coverage.below_minimum` and `coverage.untested`. No stored file format changed, so the version stays 0.1.

## 13. Lint and diagnostics

`apiproof lint [PATH] [--format human|json]` checks a project and reports every problem in one pass. `PATH` may be a `.apiproof/` directory, a directory holding `collection.json` (the fixture layout), a project root containing `.apiproof/`, or a single collection file. For a project it checks `apiproof.json`, `collection.json`, `inventory.json` (when it exists) and every `environments/*.json`, in that order.

Exit code 0 means no errors (warnings are allowed); 2 means at least one error, including invalid JSON or a missing project.

### 13.1 Diagnostics

Every error and warning apiproof reports, from lint and every later command, including command-line usage errors, is a diagnostic. Diagnostics are written for agents: one should carry enough to fix the problem without re-reading the file.

| Field | Always | Meaning |
| --- | --- | --- |
| `severity` | yes | `"error"` or `"warning"`. Only errors fail lint |
| `code` | yes | Stable dotted identifier (table below). Never renamed once released; branch on this, not on `message` |
| `message` | yes | One sentence: what is wrong |
| `file` | yes | Path as given on the command line, with `/` separators on every OS; empty when not about a file |
| `line`, `column` | when known | 1-based position of the offending key (or of its nearest existing parent, when a key is missing). Always present for invalid JSON |
| `item_path` | yes | Folder and item names joined by `/`, e.g. `Users/Create user`; `""` for the collection root and for other files. An item with no name shows as `[n]` |
| `item_index` | yes | Index path through the nested `item` arrays, e.g. `[0, 2]`; unambiguous even when names repeat or contain `/` |
| `field` | yes | Location inside the item (or file): member names joined by `.`, array indexes as `[n]`, and keys that aren't plain `[A-Za-z0-9_-]` names quoted as `["key"]`, e.g. `x-assert.body["$.id"].lt`, `request.header[1]` |
| `pointer` | yes | RFC 6901 JSON pointer from the file root, e.g. `/item/0/item/2/x-assert/body/$.id/lt` |
| `expected` | usually | What would be valid |
| `found` | usually | Compact JSON of the offending value or key (cut at 200 characters) |
| `hint` | usually | A concrete fix, often copy-pasteable JSON, or a "did you mean" suggestion for near-miss names |
| `spec` | usually | Anchor of the rule in this document, e.g. `SPEC.md#32-matchers` |

Diagnostics are ordered by file, then document order. Output is deterministic.

`--format json` prints one canonical JSON document ([section 11](#11-output-determinism)); fields with no value are omitted:

```json
{
  "errors": 1,
  "warnings": 0,
  "diagnostics": [
    {
      "severity": "error",
      "code": "request.url_missing",
      "message": "`request.url` is required",
      "file": "tests/fixtures/invalid/missing-url.json",
      "line": 12,
      "column": 11,
      "item_path": "Users/No URL",
      "item_index": [0, 0],
      "field": "request.url",
      "pointer": "/item/0/item/0/request/url",
      "expected": "a URL string, or an object with a `raw` string",
      "hint": "add \"url\": \"{{base_url}}/path\"",
      "spec": "SPEC.md#21-supported-fields"
    }
  ]
}
```

The human format prints one header line, then the location and the details:

```
error[request.url_missing]: Users/No URL: request.url: `request.url` is required
  --> tests/fixtures/invalid/missing-url.json:12:11
  expected: a URL string, or an object with a `raw` string
  hint: add "url": "{{base_url}}/path"
  spec: SPEC.md#21-supported-fields
```

Command-line usage errors use the same shape, on stderr in human format, or on stdout as the JSON document above when `--format json` is among the arguments. `apiproof init --format json` prints `{"project_dir", "created", "skipped", "gitignore", "gitignore_added"}` on success.

### 13.2 Codes

| Code | Severity | Raised when |
| --- | --- | --- |
| `file.read` | error | A file can't be read |
| `file.write` | error | A file can't be written, including the run log and the collection saved by `--record` |
| `file.missing` | error | A project lacks `apiproof.json` or `collection.json` |
| `project.not_found` | error | `PATH` is not a project directory or file |
| `json.syntax` | error | The file is not valid JSON |
| `collection.wrong_type` | error | A collection field has the wrong JSON type (e.g. `item` not an array, a header without a `key` string) |
| `collection.name_missing` | error | `info` or `info.name` is missing |
| `item.name_missing` | error | An item has no `name` |
| `item.ambiguous` | error | An item has both `request` and `item` |
| `item.empty` | error | An item has neither `request` nor `item` |
| `item.duplicate_name` | warning | Two siblings share a name, making item paths ambiguous |
| `request.method_invalid` | error | `method` isn't an upper-case HTTP method |
| `request.url_missing` | error | `url` (or `url.raw`) is missing or empty |
| `request.body_mode_invalid` | error | `body.mode` is unknown or not a string |
| `variable.key_missing` | error | A collection variable has no `key` |
| `script.ignored` | warning | A non-blank `event` script exists; it is kept but never run |
| `auth.ignored` | warning | `auth` (other than `noauth`/`inherit`) is kept but not applied |
| `body.unsupported_mode` | warning | Body mode `formdata`, `file` or `graphql`; the item can't be run |
| `request.option_ignored` | warning | `protocolProfileBehavior`, `proxy` or `certificate` is kept but not applied |
| `variable.dynamic` | warning | A Postman dynamic variable such as `{{$guid}}` is used |
| `assert.wrong_type` | error | `x-assert`, `headers`, `body` or `capture` is not an object |
| `assert.unknown_key` | error | Unknown key in `x-assert` or `schema_lite` |
| `assert.status_invalid` | error | `status` isn't a code, a non-empty code array, or a class string |
| `assert.unknown_operator` | error | Unknown matcher operator |
| `assert.wrong_argument` | error | An operator's argument has the wrong type or value |
| `assert.empty_matcher` | error | `{}` used as a matcher |
| `assert.header_name_invalid` | error | A `headers` key isn't a valid HTTP header name |
| `assert.capture_name_invalid` | error | A capture name doesn't match `[A-Za-z0-9_.-]+` |
| `assert.capture_source_invalid` | error | A capture source is neither a JSONPath nor `header:<Name>` |
| `assert.comparison_invalid` | error | `duration_ms` or a `len` object isn't a valid comparison object |
| `assert.schema_lite_invalid` | error | `schema_lite` has a missing or invalid `type`, or `required`/`items` misplaced |
| `assert.regex_invalid` | error | A `regex` pattern doesn't compile (`regex-lite` syntax) |
| `volatile.wrong_type` | error | `x-volatile` isn't an array of strings |
| `volatile.header_invalid` | error | An `x-volatile` entry `header:<Name>` doesn't name a valid HTTP header |
| `jsonpath.missing_root` | error | A JSONPath doesn't start with `$` |
| `jsonpath.filter_unsupported` | error | A JSONPath uses a filter `[?(...)]` or script `[(...)]` |
| `jsonpath.slice_unsupported` | error | A JSONPath uses a slice `[a:b]` |
| `jsonpath.union_unsupported` | error | A JSONPath uses a union `[a,b]` |
| `jsonpath.function_unsupported` | error | A JSONPath calls a function such as `length()` |
| `jsonpath.syntax` | error | Any other JSONPath syntax error |
| `config.wrong_type` | error | An `apiproof.json` field has the wrong type |
| `config.field_missing` | error | `apiproof.json` lacks `version` or `name` |
| `config.unknown_field` | warning | `apiproof.json` has a field this version doesn't know |
| `config.version_unsupported` | error | `version` is not `MAJOR.MINOR`, or its major version is newer than apiproof's |
| `config.pattern_invalid` | error | A `redaction.patterns` entry doesn't compile (`regex-lite` syntax) |
| `env.wrong_type` | error | An environment file field has the wrong type, or a value has no `key` |
| `env.secret_in_committed_file` | warning | A `"type": "secret"` value has a value in a committed (non-`.secrets.json`) environment file |
| `env.not_found` | error | `run --env NAME` names an environment with no `environments/NAME.json` |
| `init.root_not_found` | error | The directory given to `init` doesn't exist |
| `inventory.wrong_type` | error | An `inventory.json` field (or an endpoint given to `inventory add --json`) has the wrong JSON type |
| `inventory.field_missing` | error | `version`, `endpoints`, or an endpoint's `method`, `path`, `source`, `source.file` or `source.line` is missing |
| `inventory.unknown_field` | warning | An inventory, endpoint or `source` object has a field this version doesn't know; it is kept |
| `inventory.version_unsupported` | error | `version` is not `MAJOR.MINOR`, or its major version is newer than apiproof's |
| `inventory.method_invalid` | error | `method` isn't an upper-case HTTP method |
| `inventory.path_invalid` | error | `path` isn't in canonical form (§6); the hint has the canonical path |
| `inventory.source_invalid` | error | `source.file` is empty, absolute, uses `\` or contains `..`, or `source.line` is 0 |
| `inventory.duplicate` | error | The same method and path appear twice |
| `inventory.source_not_found` | warning | `inventory add`: an endpoint's `source.file` doesn't exist under the project root, or has fewer than `source.line` lines (§16.1) |
| `add.item_exists` | error | `add`: the folder already has an item with that name (§16.3) |
| `add.folder_is_request` | error | `add`: a `--folder` segment names a request, not a folder (§16.3) |
| `serve.bind_failed` | error | `serve` can't listen on `127.0.0.1:<port>`, usually because the port is taken |
| `build.would_overwrite` | error | `build`'s output directory holds an `index.html`, `app.js` or `app.css` that an earlier `build` didn't write; nothing is written (§15.2) |
| `export.would_overwrite` | error | `export-postman --out` names the project's own `collection.json`; nothing is written (§17) |
| `diff.no_run_log` | error | `diff` found no log in `runs/` (or `check --drift` ran without writing one); nothing is compared (§18.1) |
| `drift.status` | error | A logged response has a status that the item has no recorded example for (§18.1) |
| `drift.field_added` | error | A body field in the logged response isn't in the recorded example (§18.1) |
| `drift.field_removed` | error | A body field in the recorded example is missing from the logged response (§18.1) |
| `drift.type_changed` | error | A body field's JSON type differs from the recorded example's (§18.1) |
| `coverage.below_minimum` | error | `check --min-coverage N`: fewer than N% of the inventory's endpoints are tested (§18.2) |
| `coverage.untested` | error | `check`, below the minimum: one per untested endpoint, located at its `source` (§18.2) |
| `variable.unresolved` | error | A `{{name}}` resolves nowhere (§8). Before the run: exit 2, nothing sent. During the run (e.g. after a failed capture): that item fails and isn't sent |
| `run.filter_no_match` | error | A `--folder` or `--item` value matches no folder or item |
| `run.host_not_allowed` | error | A request's host isn't in `allowed_hosts` or `--allow-host` |
| `run.confirmation_required` | error | DELETE, PUT or PATCH to a non-local host wasn't confirmed, and there was no `--yes` |
| `run.body_unsupported` | error | The item's body mode (`formdata`, `file`, `graphql`) can't be sent; the item fails |
| `run.url_invalid` | error | The resolved URL isn't an absolute `http://` or `https://` URL |
| `run.header_invalid` | error | A resolved header name or value can't be sent (e.g. it contains a newline) |
| `check.status` | error | The response status doesn't match `x-assert.status` |
| `check.header` | error | A `headers` matcher failed, or the header is missing |
| `check.body` | error | A `body` matcher failed, or its path matched nothing |
| `check.not_json` | error | The body isn't JSON, so a `body` entry, `schema_lite` or a body capture can't be checked |
| `check.duration` | error | The response took longer (or shorter) than `duration_ms` allows |
| `check.schema_lite` | error | The body doesn't have the `schema_lite` shape |
| `check.capture` | error | A capture source matched nothing, or a JSONPath matched more than one value |
| `http.connect` | error | The connection failed (refused, DNS lookup, unreachable host) |
| `http.timeout` | error | No complete response within `--timeout` |
| `http.tls` | error | The TLS handshake or certificate check failed |
| `http.other` | error | Any other transport error (invalid response, too many redirects, body read failure) |
| `cli.unknown_command` | error | Unknown subcommand |
| `cli.unknown_option` | error | Unknown option for the command |
| `cli.bad_value` | error | An option's value is missing or invalid |
| `cli.unexpected_argument` | error | Too many positional arguments |

New codes are added to this table in the same change that introduces them.

## 14. Running

`apiproof run [PATH] [OPTIONS]` sends the collection's requests in document order, checks each response against its `x-assert` (§3), and passes captured values to later requests. `PATH` is a project directory (`.apiproof/`, a directory with `apiproof.json` and `collection.json`, or a project root containing `.apiproof/`); default `.apiproof`. A single collection file isn't enough, because `run` needs `apiproof.json` and the environments.

| Option | Meaning |
| --- | --- |
| `--env NAME` | Environment to load: `environments/NAME.json` plus `NAME.secrets.json` if present. Default: `default_env` |
| `--var NAME=VALUE` | Highest-precedence variable (§8). Repeatable; a later one wins |
| `--folder NAME` | Run only the requests inside this folder, given as a full path (`Users/Admin`) or a name. Repeatable |
| `--item NAME` | Run only this request, by full path or name. Repeatable. With several filters, the union runs, in document order |
| `--bail` | Stop after the first item that fails or has a network error; the rest are `not_run` |
| `--allow-host HOST` | Allow one more host, with the same matching as `allowed_hosts` (§5). Repeatable |
| `--yes` | Confirm DELETE, PUT and PATCH to non-local hosts |
| `--insecure` | Don't verify TLS certificates |
| `--follow-redirects` | Follow up to 10 redirects. Off by default, so a `302` is checked as a `302` |
| `--timeout SECS` | Per-request timeout, covering the whole response; default 30 |
| `--format human\|json` | Output format; default `human` |
| `--junit FILE` | Also write a JUnit XML report to `FILE` |
| `--record` | Save each passing response as a saved example, and update `x-meta`, in `collection.json` (§14.5) |

Every run that gets past preflight writes a run log to the project's `runs/` directory (§14.6). Without `--record`, `run` never changes `collection.json`.

### 14.1 Before sending

`run` first lints the whole project (§13). Then, before any request is sent, it reports every one of these problems at once and exits 2:

- lint errors in `apiproof.json`, `collection.json` or any environment file
- an unknown `--env` (`env.not_found`) or a `--folder`/`--item` that matches nothing (`run.filter_no_match`)
- a `{{name}}` that isn't defined by `--var`, the environment, its secrets file or the collection, and isn't captured by an earlier selected item (`variable.unresolved`). Postman dynamic variables (`{{$guid}}`) always count as unresolved. The hint names the item that captures the variable when one exists
- a URL that resolves without captured values but isn't an absolute `http(s)` URL (`run.url_invalid`), or whose host isn't allowed (`run.host_not_allowed`)
- DELETE, PUT or PATCH to a host other than `localhost`, `127.0.0.1` or `[::1]`, without `--yes`. On a terminal, `run` lists these requests and asks once, `Send them? [y/N]`. With no terminal on stdin (CI, agents), the answer is no and `run.confirmation_required` is reported

In JSON format, these problems are printed as the lint document of §13.1 (`errors`, `warnings`, `diagnostics`).

### 14.2 Each item

For each selected item, in document order:

1. Resolve variables in the URL, enabled headers and the body (§8). An item with an unsupported body mode fails with `run.body_unsupported`. A variable that is still unresolved (for example because the item that captures it failed) fails the item with `variable.unresolved`. In both cases, the request isn't sent.
2. Check the resolved host against the allowed hosts and the confirmation rule again, for URLs that depended on a capture.
3. Send the request. A raw body with `options.raw.language` `json` gets `Content-Type: application/json`, and a urlencoded body gets `Content-Type: application/x-www-form-urlencoded`, unless the request sets one. A connection, TLS or timeout problem is a network error (`http.*`).
4. Check the response (§3): status, headers, body, `duration_ms`, `schema_lite`, in that order, reporting every failure. `duration_ms` covers sending through the last byte of the body.
5. Run the captures, whether or not the assertions passed (§3.4).

Each item ends as `passed`, `failed` (an assertion or capture failed, or the request wasn't sent), `network_error` or `not_run`. The exit code follows §10: 3 if any item had a network error, else 1 if any failed, else 0.

Every failure is a diagnostic located at the assertion in `collection.json` (`file`, `line`, `column`, `field`, `pointer`), with `expected`, `found` and a `hint`. When an `equals` (or literal) matcher on an object or array fails, the failure also has a `diff`: lines of the canonical JSON, starting with `-` (expected), `+` (actual) or a space.

Every value loaded from the environment's `.secrets.json` file is replaced with `<redacted>` in all output, including the JUnit file, unless `--var` overrode it.

### 14.3 Run report

`--format json` prints one canonical JSON document. Fields with no value are omitted.

```json
{
  "collection": "Fixture: basic",
  "env": "local",
  "passed": 0,
  "failed": 1,
  "network_errors": 0,
  "not_run": 0,
  "duration_ms": 4,
  "exit_code": 1,
  "items": [
    {
      "item_path": "Get missing user",
      "item_index": [4],
      "outcome": "failed",
      "method": "GET",
      "url": "http://127.0.0.1:8787/users/usr_missing",
      "status": 404,
      "duration_ms": 2,
      "failures": [
        {
          "severity": "error",
          "code": "check.status",
          "message": "expected status 200, got 404",
          "file": "tests/fixtures/basic/collection.json",
          "line": 123,
          "column": 9,
          "item_path": "Get missing user",
          "item_index": [4],
          "field": "x-assert.status",
          "pointer": "/item/4/x-assert/status",
          "expected": "200",
          "found": "404",
          "hint": "the response body was: {\"error\":\"not_found\"}",
          "spec": "SPEC.md#3-x-assert"
        }
      ]
    }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `collection`, `env` | The collection's `info.name` and the environment used |
| `passed`, `failed`, `network_errors`, `not_run` | Item counts by outcome |
| `duration_ms`, `exit_code` | Whole run; exit code as in §10 |
| `warnings` | Lint warnings for the project (never fatal) |
| `items[].captured` | Names of the variables the item captured (never their values) |
| `items[].example` | With `--record`, for passing items: `"added"`, `"updated"` or `"unchanged"` (§14.5) |
| `log` | Path of the run log written for this run (§14.6) |
| `errors` | Problems after the requests ran, such as a `file.write` for the run log or the collection. Any error makes `exit_code` 2 |
| `items[].failures[].diff` | Present for `equals` failures on objects and arrays |

The human format prints one line per item (`PASS`, `FAIL`, `ERR` or `SKIP`, method, item path, status, duration), each failure underneath in the §13.1 format, and a summary line:

```
FAIL  GET     Get missing user  404  2 ms
      error[check.status]: Get missing user: x-assert.status: expected status 200, got 404
        --> tests/fixtures/basic/collection.json:123:9
        expected: 200
        found: 404
        hint: the response body was: {"error":"not_found"}
        spec: SPEC.md#3-x-assert

failed: 0 passed, 1 failed, 0 network errors, 0 not run in 4 ms (env local)
log: .apiproof/runs/2026-12-04T10-15-03Z.json
```

With `--record`, a `recorded: 2 added, 1 updated, 3 unchanged` line follows the summary. Errors from `errors` are printed after the log line, in the §13.1 format, and the summary starts with `error:`.

Colour is used only when stdout is a terminal and `NO_COLOR` isn't set.

### 14.4 JUnit

`--junit FILE` writes one `<testsuites>` holding one `<testsuite>` named after the collection, with one `<testcase>` per selected item. `classname` is the item's folder path (the collection name for root items) and `name` is the item's name. A failed item gets one `<failure type="<code>" message="…">` per diagnostic; a network error gets an `<error>`; an item that didn't run gets `<skipped/>`. Times are seconds with three decimals. The file uses `\n` line endings and ends with a newline.

### 14.5 Recording

`run --record` runs as usual, then, for each selected item, in document order:

- **Passed:** its response is saved as an example in the item's `response` list (below), and `x-meta` is updated (§4.2).
- **Failed after a response:** only `x-meta` is updated.
- **Failed without being sent, network error, or not run:** nothing changes.

The root `x-meta` is then updated, and `collection.json` is saved (in canonical form, through a temporary file and a rename) only if anything changed. Everything is redacted first (§5).

An example has these keys, in this order:

| Key | Value |
| --- | --- |
| `name` | `"<code> <reason>"`, such as `"201 Created"`, or just the code when it has no standard reason phrase |
| `originalRequest` | A copy of the item's stored `request`, still templated (`{{base_url}}/users`), so a changed port or token doesn't change the example. Masked (§5) |
| `status` | The reason phrase, such as `"Created"` |
| `code` | The status code |
| `header` | `[{key, value}]`: the response headers in the order received, except `Date`, `Content-Length`, `Connection`, `Keep-Alive` and `Transfer-Encoding`. Redacted headers have the value `"<redacted>"`, `x-volatile` headers `"<volatile>"`; other values are masked |
| `body` | For a JSON body (a `Content-Type` containing `json`, or an object or array with no `Content-Type`): body paths redacted, `x-volatile` paths replaced with `"<volatile>"`, masked, then written as canonical JSON text (2-space indent, no trailing newline). Other UTF-8 bodies are stored masked as-is. A body that isn't UTF-8 has no `body` key |
| `_postman_previewlanguage` | `json` for JSON bodies; otherwise `html`, `xml` or `text` from the `Content-Type` |

There is at most one recorded example per status code. If the item already has an example with the same `code` (the first one, if several do):

- when its `originalRequest`, `status`, `code`, `header`, `body` and `_postman_previewlanguage` are all the same as the new example's, it is left untouched (`"unchanged"`);
- otherwise those keys are overwritten in place (`"updated"`). The existing `name`, the key order and any other keys (such as Postman's `id` or `cookie`) are kept.

With no example for that code, the new one is appended (`"added"`), creating the `response` list if needed.

### 14.6 Run log

Every run that gets past preflight writes `runs/<time>.json` in the project directory, with or without `--record`. `<time>` is the run's start in UTC, written `2026-12-04T10-15-03Z` (no colons, so the name is valid on Windows). If that file exists, `-2`, `-3`, … is appended. `init` adds `runs/` to `.gitignore` (§1).

The log is a canonical JSON document: `started` (RFC 3339), then every field of the run report (§14.3). Each item that got a response also has:

- `request`: `method`, `url` and `headers` as sent, and `body` if there was one.
- `response`: `status`, `headers`, `body` and `duration_ms`.

Headers are `[{key, value}]`. A body is the parsed JSON when it parses, otherwise text, or `"<N bytes, not UTF-8>"`. Everything is redacted (§5): redacted headers and body paths become `"<redacted>"`, and secrets and patterns are masked.

## 15. Viewer

The viewer turns a project into a docs site: a sidebar of folders and requests, and one page per request with its description, request, checks, recorded responses and a curl command. It is served live by `apiproof serve` and exported by `apiproof build`. Both read the same document, `site.json` (§15.3), which apiproof builds from the project; the page only renders it.

Neither command reads a `*.secrets.json` file. Environments contribute only their committed values, so a secret shows as `{{password}}` everywhere in the site.

Before building, both commands lint the project (§13) as `lint` does, except that secrets files are skipped. With lint errors they print them as `lint` does and exit 2. Warnings are printed and don't stop them.

### 15.1 `serve`

`apiproof serve [PATH] [--port N] [--format human|json]`. `PATH` is a project directory, as for `run` (§14); default `.apiproof`.

| Option | Meaning |
| --- | --- |
| `--port N` | Port to listen on, from 0 to 65535; default 8780. `0` picks a free port |
| `--format human\|json` | `human` prints `serving <project> at <url> (Ctrl-C to stop)`. `json` prints one line, `{"url", "project", "warnings"}`, before serving |

The server listens on `127.0.0.1` only and answers `GET` and `HEAD`:

| Path | Response |
| --- | --- |
| `/`, `/index.html` | The page |
| `/app.js`, `/app.css` | The page's script and style sheet |
| `/site.json` | `site.json`, rebuilt from the project files on every request. If the project no longer lints, `{"errors": [diagnostics]}` (status 200), which the page shows as a banner |
| `/revision` | A short text that changes whenever `apiproof.json`, `collection.json`, `inventory.json`, a committed environment file or the newest run log changes. The page polls it every 1.5 seconds and reloads the data when it changes |

Other paths are 404, other methods 405. A request without a `Host` header gets 400, and one whose `Host` names anything other than `127.0.0.1`, `localhost` or `[::1]` gets 421, so a page on another site can't read the docs by pointing its DNS at 127.0.0.1. A client that doesn't send its request head within 10 seconds gets 408. Every response has `Cache-Control: no-store` and closes the connection. If the port can't be bound, `serve` exits 2 with `serve.bind_failed`. It runs until it is stopped.

### 15.2 `build`

`apiproof build [PATH] [--out DIR] [--format human|json]` writes a static copy of the viewer to `DIR` (default: `site/` in the project, which `init` gitignores, §1):

| File | Contents |
| --- | --- |
| `index.html` | The page, with `site.json` inlined in `<script type="application/json" id="site-data">`. Every `<` in the inlined JSON is written `\u003c`, so the data can't end the element early |
| `app.js`, `app.css` | The page's script and style sheet |
| `.nojekyll` | Empty; tells GitHub Pages to serve the files as they are |

The site loads no external resources and works when opened from `file://`. The output is deterministic: building twice from the same project writes the same bytes. Files with other names in `DIR` are left alone. If `DIR` already holds an `index.html`, `app.js` or `app.css` and its `index.html` wasn't written by `build` (it lacks `<meta name="generator" content="apiproof">`), `build` writes nothing and reports `build.would_overwrite` for each such file, exit 2. `--format json` prints `{"out", "files", "warnings"}`. A file that can't be written is `file.write`, exit 2.

### 15.3 `site.json`

A canonical JSON document (§11). Fields with no value are omitted unless shown as `null` below.

```json
{
  "generator": "apiproof 0.1.0",
  "project": "Users API",
  "collection": { "name": "Users API", "description_html": "<p>…</p>\n" },
  "environments": ["local", "staging"],
  "default_env": "local",
  "summary": { "env": "local", "passed": 11, "failed": 1 },
  "durations_from": "2026-12-04T10-15-03Z.json",
  "tree": [
    { "kind": "folder", "name": "Users", "index": "1", "children": [
      { "kind": "request", "name": "Create user", "index": "1.0", "method": "POST" }
    ] }
  ],
  "items": [
    {
      "index": "1.0",
      "path": "Users/Create user",
      "name": "Create user",
      "method": "POST",
      "url": "{{base_url}}/users",
      "description_html": "<p>Creates a user.</p>\n",
      "request": {
        "headers": [{ "key": "Authorization", "value": "Bearer {{token}}" }],
        "body": { "language": "json", "text": "{\"email\": \"ada@example.com\"}" }
      },
      "examples": [
        { "name": "201 Created", "code": 201, "status": "Created", "headers": [], "body": "{\n  \"id\": \"<volatile>\"\n}", "language": "json" }
      ],
      "checks_html": ["returns <code>201</code>", "<code>$.email</code> equals <code>&quot;ada@example.com&quot;</code>"],
      "captures_html": ["saves <code>$.id</code> as <code>{{user_id}}</code>"],
      "meta": { "result": "pass", "last_verified": "2026-12-04T10:15:03Z" },
      "duration_ms": 12,
      "source": { "file": "src/routes/users.ts", "line": 18 },
      "curl": { "": "curl -X POST '{{base_url}}/users' …", "local": "curl -X POST 'http://localhost:8080/users' …" },
      "search": "post users/create user {{base_url}}/users creates a user."
    }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `project` | `name` from `apiproof.json` |
| `collection.description_html` | `info.description` rendered as HTML (below) |
| `environments` | Committed environment names, sorted |
| `summary` | The collection root's `x-meta` (§4.2), when there is one. Missing fields are `null` |
| `durations_from` | The run log (§14.6) that `duration_ms` values come from: the newest file in `runs/`, ordered by its time stamp, then its `-2`, `-3` suffix. A missing or unreadable log just means no durations |
| `tree` | Folders and requests in document order. `index` is the item's index path through the nested `item` arrays, joined by `.` |
| `items` | One per request item, in document order |
| `items[].description_html` | The item's `description`, or else the request's, rendered as HTML |
| `items[].request` | Enabled headers, and the body as written. `body.language` is the raw body's `options.raw.language` (default `text`), `urlencoded` (enabled fields, one `key=value` per line), or the mode of a body apiproof can't send (`formdata`, `file`, `graphql`, with empty `text`) |
| `items[].examples` | Saved examples (`response`), sorted by `code` (examples without one last). `language` is `_postman_previewlanguage`; a `json` body that parses is re-indented in canonical form |
| `items[].checks_html`, `captures_html` | What `x-assert` checks and captures, as plain-language HTML sentences (§15.4) |
| `items[].meta` | The item's `x-meta` (§4.2), when there is one. Missing fields are `null` |
| `items[].duration_ms` | The item's duration in the newest run log, if it got a response there |
| `items[].source` | The `source` of the `inventory.json` endpoint (§6) matching the item: same method, and the URL's path matches segment by segment after the scheme and host (or a leading `{{base_url}}`-style segment) are removed. `:name`, `{name}` and a whole `{{var}}` segment, on either side, match any segment. When several endpoints match, the one with the most equal literal segments wins |
| `items[].curl` | A curl command per environment (§15.4); the key `""` is the command with nothing filled in |
| `items[].search` | Lower-case method, path, URL and description, for the search box |

Descriptions are a Markdown subset: `#` headings (rendered from `<h3>` down, since the page has its own title), paragraphs, `-`/`*`/`+` and `1.` lists, fenced code blocks, inline code, `**bold**`, `*emphasis*` (only when the text inside starts and ends with a non-space character, so `2 * 3 * 4` stays plain) and `[text](url)` links (parentheses inside the URL must balance). All text is HTML-escaped, so raw HTML shows as text. A link is made only for `http:`, `https:`, `mailto:`, `#` and relative targets; any other link keeps its text and drops the target.

### 15.4 Checks and curl

Each `x-assert` entry becomes one sentence, in `x-assert` order (status, headers, body, `duration_ms`, `schema_lite`), with values and paths in `<code>`:

| `x-assert` | Sentence |
| --- | --- |
| `"status": 201`, `[200, 204]`, `"2xx"` | returns `201`; returns `200` or `204`; returns `2xx` |
| `"$.email": "ada@example.com"` (or `equals`) | `$.email` equals `"ada@example.com"` |
| `exists: true`; `exists: false` or `absent` | … is present; … is absent |
| `type`, `contains`, `regex` | … is a string; … contains `"x"`; … matches `/^usr_/` |
| `lt`, `lte`, `gt`, `gte` | … is under / at most / more than / at least `5` |
| `len`, `one_of` | … has length `3` (or at least `1`); … is one of `"a"` or `"b"` |
| a header matcher | header `Content-Type` contains `"json"` |
| `duration_ms` | responds in under `500` ms |
| `schema_lite` | body is an array; each element is an object with keys `id`, `email` |
| `capture` | saves `$.token` as `{{token}}`; saves header `Location` as `{{loc}}` |

Several operators on one path are joined with "and". Long values are cut at 120 characters with `…`.

A curl command has the method (left out for a `GET` without a body), the URL, one `-H` per enabled header, plus the `Content-Type` that `run` would add (§14.2), and the body: `--data-raw` for a raw body, one `--data-urlencode` per enabled urlencoded field, nothing for bodies apiproof can't send. Every value is single-quoted for a POSIX shell. Variables are filled in from the collection variables and the environment's committed values, except values with `"type": "secret"`, in one pass (§8). Anything else (secrets, captured values, dynamic variables) stays as `{{name}}`.

## 16. Agent commands

These commands let an agent build a collection from a codebase: record the endpoints it finds (`inventory add`), scaffold an item per endpoint (`add`), and see what is still untested (`coverage`). Each takes a project `PATH` as `run` does (§14), default `.apiproof`, accepts `--format human|json`, and reports problems as diagnostics (§13) in the lint document shape, exit 2. `add` and `coverage` lint the project first (without secrets files, as the viewer does, §15) and stop when it has errors; `inventory` validates only `inventory.json`, so endpoints can be recorded before the collection is ready.

### 16.1 `inventory`

`apiproof inventory add [PATH] --method M --path P --source FILE:LINE [--framework F] [--format human|json]` records one endpoint. `apiproof inventory add [PATH] --json FILE [--format human|json]` records many: `FILE` (or `-` for stdin) holds a JSON array of endpoints in the §6 format, or a whole inventory document; diagnostics point into it (`file` is the path given, or `-`). `--json` can't be combined with the single-endpoint flags (`cli.bad_value`).

| Option | Meaning |
| --- | --- |
| `--method M` | HTTP method; lower case is accepted and upper-cased |
| `--path P` | Route path in any syntax from §6's table; written in canonical form |
| `--source FILE:LINE` | Where the route is defined, split at the last `:` |
| `--framework F` | Optional hint |
| `--json FILE` | Endpoints to add, instead of the flags above |

`inventory add` creates `inventory.json` (`{"version": "0.1", "endpoints": []}`) if it doesn't exist. Every endpoint is validated as in §6, except that paths may be in any form; then each path is rewritten in canonical form. If any endpoint, or the existing file, has an error, nothing is written and every diagnostic is reported. Otherwise each endpoint is added, or, when an endpoint with the same method and path exists, its `source` (and `framework`, when given) is replaced; other fields of an existing entry are kept. The file is then sorted (§6) and written in canonical form (§11).

After writing, each endpoint's source is checked: an `inventory.source_not_found` warning is reported when `source.file` doesn't exist under the project root (§6) or has fewer than `source.line` lines. These checks catch guessed locations; they are warnings, and lint doesn't repeat them.

`--format json` prints:

```json
{
  "file": ".apiproof/inventory.json",
  "added": ["GET /users/{id}"],
  "updated": [],
  "unchanged": ["POST /users"],
  "normalized": [{ "from": "/users/:id", "to": "/users/{id}" }],
  "warnings": []
}
```

`apiproof inventory list [PATH] [--format human|json]` prints the endpoints, one per line (`GET     /users/{id}  src/routes/users.ts:42 (express)`), or `{"endpoints", "warnings"}`. A project without `inventory.json` is `file.missing`.

### 16.2 `coverage`

`apiproof coverage [PATH] [--format human|json]` matches every request item in the collection to the inventory endpoint its method and URL point at, as the viewer does (§15.3: same method, segment-by-segment path match, most literal segments wins). An endpoint is covered when at least one item matches it. Exit code 0 whatever the coverage (thresholds come with `check`), 2 when the project doesn't lint or has no `inventory.json` (`file.missing`).

```json
{
  "total": 3,
  "covered": 2,
  "percent": 66,
  "tested": [
    {
      "method": "GET",
      "path": "/users/{id}",
      "source": { "file": "src/routes/users.ts", "line": 42 },
      "items": [
        { "path": "Users/Get user", "index": [1, 0], "method": "GET", "url": "{{base_url}}/users/{{user_id}}", "statuses": ["200"] },
        { "path": "Users/Get missing user", "index": [1, 1], "method": "GET", "url": "{{base_url}}/users/usr_missing", "statuses": ["404"] }
      ]
    }
  ],
  "untested": [
    {
      "method": "DELETE",
      "path": "/users/{id}",
      "source": { "file": "src/routes/users.ts", "line": 60 },
      "add_command": "apiproof add --method DELETE --path '/users/{id}'"
    }
  ],
  "unmatched_items": [],
  "warnings": []
}
```

| Field | Meaning |
| --- | --- |
| `total`, `covered` | Endpoints in the inventory, and those with at least one matching item |
| `percent` | `covered * 100 / total`, rounded down; 0 when the inventory is empty |
| `tested` | Covered endpoints, in inventory order, each with its matching items in document order |
| `items[].statuses` | The statuses the item's `x-assert.status` accepts, as strings (`"201"`, `"2xx"`); empty when it checks none. Shows whether error cases are tested |
| `untested` | Endpoints no item matches, in inventory order. `add_command` scaffolds an item for one; it names `PATH` when it isn't the default |
| `unmatched_items` | Request items that match no endpoint, in document order: a missing inventory entry, or a test of an endpoint that no longer exists |

### 16.3 `add`

`apiproof add [PATH] --method M --path P [--name NAME] [--folder A/B] [--status CODE] [--format human|json]` appends a new request item to `collection.json`, so an agent edits a valid item instead of writing one from scratch.

| Option | Meaning |
| --- | --- |
| `--method M` | HTTP method; upper-cased. Not an HTTP method: `request.method_invalid` |
| `--path P` | Endpoint path in any syntax from §6's table |
| `--name NAME` | Item name. Default: `METHOD /canonical-path`, e.g. `GET /users/{id}` |
| `--folder A/B` | Folder path from the collection root; missing folders are created at the end of their parent |
| `--status CODE` | Expected status, 100 to 599. Default: 201 for POST, 204 for DELETE, 200 otherwise |

The new item is appended to the end of the folder (or the collection root), with keys in this order:

```json
{
  "name": "POST /users/{id}/posts",
  "request": {
    "method": "POST",
    "header": [],
    "body": { "mode": "raw", "raw": "{}", "options": { "raw": { "language": "json" } } },
    "url": "{{base_url}}/users/{{id}}/posts"
  },
  "x-assert": { "status": 201 }
}
```

The URL is `{{base_url}}` plus the canonical path, with each `{name}` parameter written as the variable `{{name}}`, so `run` reports `variable.unresolved` until the variable is defined or captured by an earlier item (§14.1). Only POST, PUT and PATCH get the empty JSON body; `run` adds its `Content-Type` (§14.2).

If the folder already holds an item with that name, nothing is written (`add.item_exists`); so too when a `--folder` segment names a request (`add.folder_is_request`). The rest of `collection.json` is saved as it was loaded (§2.3, §11). `--format json` prints `{"file", "item_path", "item_index", "url", "warnings"}`.

## 17. Postman export

`apiproof export-postman [PATH] --out FILE [--strip-extensions] [--format human|json]` writes a copy of the collection that runs in Postman and Newman, for teams that keep using them. The collection in the repo stays the source of truth: the export is one-way, and nothing edited in Postman is ever read back. To change a check, edit `x-assert` and export again.

| Option | Meaning |
| --- | --- |
| `--out FILE` | Required. The file to write; missing parent directories are created. It MUST NOT be the project's own `collection.json` (`export.would_overwrite`) |
| `--strip-extensions` | Remove every key that starts with `x-` from the root and every item, for tools that reject unknown keys |

The project is linted first, without its secrets files (as for the viewer, §15). Lint errors are printed and nothing is written, exit 2; warnings are printed and the export goes ahead. A file that can't be written is `file.write`, exit 2. `--format json` prints `{"out", "items", "scripts", "tests", "warnings"}`: request items, items that got a script, and `pm.test` calls across all scripts.

### 17.1 What changes in the copy

The export is the stored tree (§2.3) written canonically (§11), so descriptions, saved examples and unknown fields reach Postman unchanged. Two things are added to every request item:

- When `x-assert` holds any check, a `{"listen": "test", "script": {"type": "text/javascript", "exec": [...]}}` event is appended to `event`, after any events the item already has. Existing scripts are kept, never rewritten.
- `protocolProfileBehavior.followRedirects` is set to `false`, because `run` doesn't follow redirects (§14). An item that already sets it keeps its value.

Secrets files are never read, so no secret reaches the export. In Postman, import `environments/<name>.json` as the environment and add the secrets by hand; with Newman, pass each one with `--env-var name=value`.

### 17.2 The generated script

Each script starts with a comment saying it was generated and that edits belong in `x-assert`, then defines only the helpers it uses on a local `apiproof` object. It then has one `pm.test` per check, in `run`'s order (§14.2): status, each header, each body path, `duration_ms`, `schema_lite`, then one per capture in `capture` order. Each test is named with the same sentence the viewer shows for that check (§15), so a failure in Postman reads like one in apiproof.

| `x-assert` | Script |
| --- | --- |
| `status` | `pm.response.to.have.status(N)`; an array is `oneOf` the codes; a class compares `Math.floor(code / 100)` |
| `headers` | Values found case-insensitively; repeated headers are joined with `", "`, as in §3.1 |
| `body` | The body is parsed with `JSON.parse`; a body that isn't JSON fails every body check. Paths are evaluated by a helper that implements §9 exactly (`*`, `..`, negative indexes, quoted keys) |
| Matchers | `exists`, `absent` on the match list; every other operator applies to every match, like §3.3. `equals`, `contains`, `one_of` and `len` use helpers with apiproof's semantics: deep equality, string or array-element containment, length in Unicode code points, array elements or object keys |
| `duration_ms` | `pm.response.responseTime` with the same comparisons |
| `schema_lite` | A helper that returns every mismatch; the test expects none |
| `capture` | Exactly one match is required; the value is saved with `pm.environment.set` (strings as-is, anything else as JSON), so later items see it as `{{name}}` |

Expected values that contain `{{` are resolved with `pm.variables.replaceIn` at run time, as `run` resolves them (§8).

Known differences from `run`, which stays the reference:

- Regex: JavaScript's `RegExp` has no inline flags, so a leading `(?i)`, `(?m)`, `(?s)` or a mix such as `(?is)` becomes `RegExp` flags; inline flags anywhere else make the pattern invalid in JavaScript and the test fails. Classes such as `\d` and `\w` are ASCII-only in JavaScript and Unicode-aware in apiproof.
- Numbers: `JSON.parse` reads every number as a 64-bit float, so integers beyond 2^53 and long decimals can compare differently.
- Variables: a `{{name}}` that Postman can't resolve is sent as literal text, where `run` stops with `variable.unresolved` (§14.1).
- Timing: Postman measures `responseTime` its own way, so `duration_ms` limits near the edge can differ.

## 18. Drift and CI

### 18.1 `diff`

`apiproof diff [PATH] [--log FILE] [--format human|json]` compares the responses in a run log (§14.6) with the examples recorded in the collection (§14.5), so docs that no longer match the API are noticed. The log is the newest in `runs/` unless `--log` names one; with none, `diff.no_run_log`, exit 2. The project is linted first, without secrets files.

For each request item, the log entry with the same item path (and index, when several share the path) is compared with the item's recorded example for the same status code:

| Finding | When |
| --- | --- |
| `drift.status` | The item has examples, but none for the logged status |
| `drift.field_added` | A body path in the logged response isn't in the example |
| `drift.field_removed` | A body path in the example isn't in the logged response |
| `drift.type_changed` | A path's JSON types in the response (`null`, `boolean`, `number`, `string`, `array`, `object`) include one the example doesn't have, or share none with it |

The comparison is about shape. Values aren't compared, because IDs, counts and timestamps change on every run. Paths are written as in §9 (`$.items[*].id`, `$['a key']`); the elements of an array share the path `[*]`, and the types seen at a path across all elements are merged, so a field that is `null` in one element and a string in another accepts both. Only the topmost difference is reported: a new object is one `field_added`, not one per key. Nothing under an array that is empty on either side is compared. The item's `x-volatile` body paths are replaced with `"<volatile>"` in the logged body first, as recording does. Only JSON bodies are compared (examples whose `_postman_previewlanguage` is `json`); text bodies and a missing body on either side aren't.

Items with no response in the log (not selected, not sent, network error) are listed in `not_in_log`; items with a response but no recorded example are listed in `undocumented`. Neither is drift.

Exit code 0 when nothing drifted, 1 otherwise. `--format json` prints `{"log", "compared", "undocumented", "not_in_log", "drift", "warnings"}`, where `drift` holds the findings as diagnostics located at the item's `response`. To accept an intended change, run `apiproof run --record`.

### 18.2 `check`

`apiproof check [PATH] [--min-coverage N] [--drift] [RUN OPTIONS]` is one command for CI. It accepts every `run` option (§14), and:

1. Lints the project, with secrets, as `run` does. Errors stop everything, exit 2, nothing sent.
2. Computes coverage (§16.2). Without `inventory.json`, coverage is skipped, unless `--min-coverage` is given, which makes the missing file an error (exit 2).
3. Runs the requests as `run` does, writing the run log, and recording with `--record`.
4. With `--drift`, compares the run's own log with the recorded examples as in §18.1.

`--min-coverage N` (0 to 100) fails the check when the coverage percentage is below N: one `coverage.below_minimum`, then one `coverage.untested` per untested endpoint, located at the endpoint's `source` file and line, with its `apiproof add` command in the hint. So a change that adds a route to the inventory without a test fails with the route's location and the command that scaffolds its test.

The exit code is the highest of: the run's (§10), 1 when coverage is below the minimum or anything drifted, and 2 when the drift comparison couldn't run. `--format json` prints `{"exit_code", "errors", "coverage", "drift", "run"}`: `errors` holds the coverage failures and any problem that stopped the drift comparison, `coverage` is the §16.2 report plus `minimum` (or `null` when skipped), `drift` the §18.1 report (or `null` without `--drift`), and `run` the run report (§14.3). The human format prints the run, the coverage line, the drift findings, the errors, and a last line `check: passed` or `check: failed (<reasons>)`.

`--junit FILE` writes the run's JUnit file (§14.4) followed by a `coverage` suite with one test case that fails with the coverage failures (only with `--min-coverage`), and a `drift` suite with one test case per drifted item and one passing case for the rest (only with `--drift`). The `<testsuites>` totals count every suite.
