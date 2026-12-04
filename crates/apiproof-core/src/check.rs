//! Checking a response against an item's `x-assert` (docs/SPEC.md §3).
//!
//! Every failing assertion becomes a [`Diagnostic`] located at the
//! assertion in `collection.json` (`x-assert.body["$.email"]`), with what was
//! expected, what was found and a hint. Checks run in the order of SPEC §3:
//! status, headers, body, `duration_ms`, `schema_lite`, then captures. Every
//! failure is reported, not just the first. Captures run whether or not the
//! assertions passed.

use serde_json::Value;

use crate::assert::{Assert, Capture, CaptureSource, Matcher, Op, StatusSpec};
use crate::diagnostic::{Diagnostic, Loc, codes, spec};
use crate::diff::json_diff;
use crate::json::{compact, type_name};
use crate::jsonpath::JsonPath;
use crate::matcher::{
    Mismatch, Reason, check_matcher, check_schema, comparison_passes, describe_comparison,
};
use crate::vars::Scope;

/// Longest JSON or body text put in a message, `found` or hint.
const MAX_TEXT: usize = 200;

/// What the runner received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// In the order received. Names keep their original case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub duration_ms: u64,
}

/// One failed assertion. `diff` is filled for `equals` failures on objects
/// and arrays (see [`crate::diff`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub diagnostic: Diagnostic,
    pub diff: Vec<String>,
}

/// The result of checking one response.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckResult {
    pub failures: Vec<Failure>,
    /// Captured `(name, value)` pairs, in document order.
    pub captured: Vec<(String, String)>,
}

/// Checks `response` against `assert`. `loc` is the item's location (the
/// field is empty); `scope` resolves `{{var}}` in matcher strings (§3.3).
pub fn check_response(
    assert: &Assert,
    response: &Response,
    scope: &Scope,
    loc: &Loc,
) -> CheckResult {
    let assert_loc = loc.key("x-assert");
    let body = parse_json_body(&response.body);
    let mut result = CheckResult::default();
    if let Some(status) = &assert.status {
        check_status(status, response, &assert_loc, &mut result.failures);
    }
    for (name, matcher) in &assert.headers {
        let header_loc = assert_loc.key("headers").key(name);
        check_header(
            name,
            matcher,
            response,
            scope,
            &header_loc,
            &mut result.failures,
        );
    }
    for (path, matcher) in &assert.body {
        let body_loc = assert_loc.key("body").key(&path.source);
        check_body_entry(
            path,
            matcher,
            body.as_ref(),
            response,
            scope,
            &body_loc,
            &mut result.failures,
        );
    }
    if let Some(comparison) = &assert.duration_ms {
        if !comparison_passes(comparison, response.duration_ms as f64) {
            let expected = describe_comparison(comparison);
            result.failures.push(plain(duration_error(
                &expected,
                response.duration_ms,
                &assert_loc,
            )));
        }
    }
    if let Some(schema) = &assert.schema_lite {
        let schema_loc = assert_loc.key("schema_lite");
        check_schema_lite(
            schema,
            body.as_ref(),
            response,
            &schema_loc,
            &mut result.failures,
        );
    }
    for capture in &assert.capture {
        let capture_loc = assert_loc.key("capture").key(&capture.name);
        run_capture(capture, body.as_ref(), response, &capture_loc, &mut result);
    }
    result
}

/// The body as JSON, or `None` if it is empty or not JSON.
fn parse_json_body(body: &[u8]) -> Option<Value> {
    let text = std::str::from_utf8(body).ok()?;
    crate::json::parse(text).ok()
}

/// A failure with no diff.
fn plain(diagnostic: Diagnostic) -> Failure {
    Failure {
        diagnostic,
        diff: Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// status
// ---------------------------------------------------------------------------

fn check_status(status: &StatusSpec, response: &Response, loc: &Loc, failures: &mut Vec<Failure>) {
    if status_matches(status, response.status) {
        return;
    }
    failures.push(plain(status_error(status, response, &loc.key("status"))));
}

/// Whether `code` matches a code, a list of codes, or a class like `2xx`.
pub fn status_matches(status: &StatusSpec, code: u16) -> bool {
    match status {
        StatusSpec::Code(expected) => code == *expected,
        StatusSpec::Codes(expected) => expected.contains(&code),
        StatusSpec::Class(class) => code / 100 == u16::from(*class),
    }
}

fn describe_status(status: &StatusSpec) -> String {
    match status {
        StatusSpec::Code(code) => code.to_string(),
        StatusSpec::Codes(codes) => {
            let list: Vec<String> = codes.iter().map(u16::to_string).collect();
            format!("one of [{}]", list.join(", "))
        }
        StatusSpec::Class(class) => format!("{class}xx"),
    }
}

fn status_error(status: &StatusSpec, response: &Response, loc: &Loc) -> Diagnostic {
    let expected = describe_status(status);
    Diagnostic::error(
        codes::CHECK_STATUS,
        format!("expected status {expected}, got {}", response.status),
    )
    .at(loc)
    .expected(expected)
    .found(&Value::from(response.status))
    .hint(format!(
        "the response body was: {}",
        body_snippet(&response.body)
    ))
    .spec(spec::X_ASSERT)
}

/// The start of the body on one line, for hints: compact JSON when the
/// body is JSON, otherwise the text with whitespace runs collapsed.
fn body_snippet(body: &[u8]) -> String {
    if body.is_empty() {
        return "(empty)".to_string();
    }
    if let Some(json) = parse_json_body(body) {
        return compact(&json, MAX_TEXT);
    }
    let text = String::from_utf8_lossy(body);
    let words: Vec<&str> = text.split_whitespace().collect();
    let one_line = words.join(" ");
    if one_line.chars().count() <= MAX_TEXT {
        return one_line;
    }
    let cut: String = one_line.chars().take(MAX_TEXT).collect();
    format!("{cut}…")
}

// ---------------------------------------------------------------------------
// headers
// ---------------------------------------------------------------------------

/// A header's value, matched case-insensitively. Repeated headers are
/// joined with `", "` (SPEC §3).
pub fn header_value(response: &Response, name: &str) -> Option<String> {
    let mut values: Vec<&str> = Vec::new();
    for (header, value) in &response.headers {
        if header.eq_ignore_ascii_case(name) {
            values.push(value);
        }
    }
    if values.is_empty() {
        return None;
    }
    Some(values.join(", "))
}

fn check_header(
    name: &str,
    matcher: &Matcher,
    response: &Response,
    scope: &Scope,
    loc: &Loc,
    failures: &mut Vec<Failure>,
) {
    let matcher = match resolve_matcher(matcher, scope) {
        Ok(matcher) => matcher,
        Err(names) => {
            failures.push(plain(unresolved_in_matcher_error(&names, loc)));
            return;
        }
    };
    let value = header_value(response, name).map(Value::String);
    let matches: Vec<&Value> = value.iter().collect();
    for mismatch in check_matcher(&matcher, &matches) {
        failures.push(plain(header_error(name, &mismatch, response, loc)));
    }
}

fn header_error(name: &str, mismatch: &Mismatch, response: &Response, loc: &Loc) -> Diagnostic {
    let diagnostic = match &mismatch.reason {
        Reason::PathNotFound => Diagnostic::error(
            codes::CHECK_HEADER,
            format!("the response has no `{name}` header"),
        )
        .hint(format!(
            "the response headers were: {}",
            header_names(response)
        )),
        Reason::Present { first, .. } => Diagnostic::error(
            codes::CHECK_HEADER,
            format!("header `{name}` should be absent"),
        )
        .found(first)
        .hint(format!(
            "remove the `{name}` check if the header is expected"
        )),
        Reason::Value { found, .. } => Diagnostic::error(
            codes::CHECK_HEADER,
            format!(
                "header `{name}` is {}, expected {}",
                compact(found, MAX_TEXT),
                mismatch.expected
            ),
        )
        .found(found)
        .hint(format!(
            "if the new value is right, change the matcher to \"{name}\": {}",
            compact(found, MAX_TEXT)
        )),
    };
    diagnostic
        .at(loc)
        .expected(mismatch.expected.clone())
        .spec(spec::X_ASSERT)
}

fn header_names(response: &Response) -> String {
    if response.headers.is_empty() {
        return "(none)".to_string();
    }
    let names: Vec<&str> = response
        .headers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    names.join(", ")
}

// ---------------------------------------------------------------------------
// body
// ---------------------------------------------------------------------------

fn check_body_entry(
    path: &JsonPath,
    matcher: &Matcher,
    body: Option<&Value>,
    response: &Response,
    scope: &Scope,
    loc: &Loc,
    failures: &mut Vec<Failure>,
) {
    let body = match body {
        Some(body) => body,
        None => {
            failures.push(plain(not_json_error(response, loc)));
            return;
        }
    };
    let matcher = match resolve_matcher(matcher, scope) {
        Ok(matcher) => matcher,
        Err(names) => {
            failures.push(plain(unresolved_in_matcher_error(&names, loc)));
            return;
        }
    };
    let matches = path.eval(body);
    for mismatch in check_matcher(&matcher, &matches) {
        let diff = equals_diff(&matcher, &mismatch);
        let diagnostic = body_error(path, &matcher, &mismatch, body, loc);
        failures.push(Failure { diagnostic, diff });
    }
}

fn body_error(
    path: &JsonPath,
    matcher: &Matcher,
    mismatch: &Mismatch,
    body: &Value,
    loc: &Loc,
) -> Diagnostic {
    let diagnostic = match &mismatch.reason {
        Reason::PathNotFound => Diagnostic::error(
            codes::CHECK_BODY,
            format!("`{path}` matched nothing in the response body"),
        )
        .hint(body_shape_hint(body)),
        Reason::Present { first, count } => Diagnostic::error(
            codes::CHECK_BODY,
            format!("`{path}` should be absent, but matched {count} value(s)"),
        )
        .found(first)
        .hint(format!(
            "remove the `{path}` check if the field is expected"
        )),
        Reason::Value {
            found,
            index,
            count,
        } => Diagnostic::error(
            codes::CHECK_BODY,
            format!(
                "`{path}`{} is {}, expected {}",
                match_label(*index, *count),
                compact(found, MAX_TEXT),
                mismatch.expected
            ),
        )
        .found(found)
        .hint(value_hint(path, matcher, found)),
    };
    diagnostic
        .at(loc)
        .expected(mismatch.expected.clone())
        .spec(spec::MATCHERS)
}

/// ` (match 2 of 3)` when a path matched several values.
fn match_label(index: usize, count: usize) -> String {
    if count == 1 {
        return String::new();
    }
    format!(" (match {} of {count})", index + 1)
}

/// For a literal, a copy-pasteable replacement; otherwise the value's type.
fn value_hint(path: &JsonPath, matcher: &Matcher, found: &Value) -> String {
    match matcher {
        Matcher::Literal(_) => format!(
            "if the new value is right, change the matcher to \"{path}\": {}",
            compact(found, MAX_TEXT)
        ),
        Matcher::Ops(_) => format!(
            "the value is {} {}; fix the API or adjust the matcher",
            article_type(found),
            compact(found, MAX_TEXT)
        ),
    }
}

/// "a string", "an object", ...
fn article_type(value: &Value) -> String {
    let name = type_name(value);
    match name {
        "array" | "object" => format!("an {name}"),
        _ => format!("a {name}"),
    }
}

/// Describes the body so a missing path can be fixed.
fn body_shape_hint(body: &Value) -> String {
    match body {
        Value::Object(fields) if fields.is_empty() => "the body is an empty object".to_string(),
        Value::Object(fields) => {
            let keys: Vec<&str> = fields.keys().map(String::as_str).collect();
            format!("the body's top-level keys are: {}", keys.join(", "))
        }
        other => format!(
            "the body is {}: {}",
            article_type(other),
            compact(other, MAX_TEXT)
        ),
    }
}

/// A diff when an `equals` (or literal) on an object or array failed.
fn equals_diff(matcher: &Matcher, mismatch: &Mismatch) -> Vec<String> {
    let found = match &mismatch.reason {
        Reason::Value { found, .. } => found,
        _ => return Vec::new(),
    };
    let expected = match equals_argument(matcher) {
        Some(expected) => expected,
        None => return Vec::new(),
    };
    if !is_container(expected) || !is_container(found) {
        return Vec::new();
    }
    json_diff(expected, found)
}

/// The value an `equals` or literal matcher compares against.
fn equals_argument(matcher: &Matcher) -> Option<&Value> {
    match matcher {
        Matcher::Literal(expected) => Some(expected),
        Matcher::Ops(ops) => ops.iter().find_map(|op| match op {
            Op::Equals(expected) => Some(expected),
            _ => None,
        }),
    }
}

fn is_container(value: &Value) -> bool {
    value.is_object() || value.is_array()
}

fn not_json_error(response: &Response, loc: &Loc) -> Diagnostic {
    let content_type =
        header_value(response, "Content-Type").unwrap_or_else(|| "(none)".to_string());
    Diagnostic::error(codes::CHECK_NOT_JSON, "the response body isn't JSON")
        .at(loc)
        .expected("a JSON response body")
        .found_str(&body_snippet(&response.body))
        .hint(format!(
            "the response's Content-Type is {content_type}; check the status first, or remove body checks for this item"
        ))
        .spec(spec::X_ASSERT)
}

// ---------------------------------------------------------------------------
// templating inside x-assert (§3.3)
// ---------------------------------------------------------------------------

/// Resolves `{{var}}` in matcher strings: literals and the arguments of
/// `equals`, `contains` and `one_of`. `regex` patterns are left as written.
pub fn resolve_matcher(matcher: &Matcher, scope: &Scope) -> Result<Matcher, Vec<String>> {
    let mut unresolved = Vec::new();
    let resolved = match matcher {
        Matcher::Literal(value) => Matcher::Literal(resolve_value(value, scope, &mut unresolved)),
        Matcher::Ops(ops) => Matcher::Ops(
            ops.iter()
                .map(|op| resolve_op(op, scope, &mut unresolved))
                .collect(),
        ),
    };
    if unresolved.is_empty() {
        Ok(resolved)
    } else {
        Err(unresolved)
    }
}

fn resolve_op(op: &Op, scope: &Scope, unresolved: &mut Vec<String>) -> Op {
    match op {
        Op::Equals(value) => Op::Equals(resolve_value(value, scope, unresolved)),
        Op::Contains(value) => Op::Contains(resolve_value(value, scope, unresolved)),
        Op::OneOf(choices) => Op::OneOf(
            choices
                .iter()
                .map(|choice| resolve_value(choice, scope, unresolved))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Resolves every string inside a JSON value; other values are unchanged.
fn resolve_value(value: &Value, scope: &Scope, unresolved: &mut Vec<String>) -> Value {
    match value {
        Value::String(text) => match scope.resolve(text) {
            Ok(resolved) => Value::String(resolved),
            Err(names) => {
                add_unique(unresolved, names);
                value.clone()
            }
        },
        Value::Array(elements) => Value::Array(
            elements
                .iter()
                .map(|element| resolve_value(element, scope, unresolved))
                .collect(),
        ),
        Value::Object(fields) => {
            let mut resolved = serde_json::Map::new();
            for (key, field) in fields {
                resolved.insert(key.clone(), resolve_value(field, scope, unresolved));
            }
            Value::Object(resolved)
        }
        other => other.clone(),
    }
}

fn add_unique(list: &mut Vec<String>, names: Vec<String>) {
    for name in names {
        if !list.contains(&name) {
            list.push(name);
        }
    }
}

fn unresolved_in_matcher_error(names: &[String], loc: &Loc) -> Diagnostic {
    let list: Vec<String> = names.iter().map(|name| format!("{{{{{name}}}}}")).collect();
    Diagnostic::error(
        codes::VARIABLE_UNRESOLVED,
        format!("unresolved variable {} in the matcher", list.join(", ")),
    )
    .at(loc)
    .expected("a variable defined by --var, a capture, the environment or the collection")
    .found_str(&list.join(", "))
    .hint("check that the item that captures it ran and passed, or define it in the environment")
    .spec(spec::VARIABLES)
}

// ---------------------------------------------------------------------------
// duration_ms and schema_lite
// ---------------------------------------------------------------------------

fn duration_error(expected: &str, duration_ms: u64, assert_loc: &Loc) -> Diagnostic {
    Diagnostic::error(
        codes::CHECK_DURATION,
        format!("the response took {duration_ms} ms, expected {expected}"),
    )
    .at(&assert_loc.key("duration_ms"))
    .expected(expected)
    .found(&Value::from(duration_ms))
    .hint("if the endpoint is slow on purpose, raise the limit in `duration_ms`")
    .spec(spec::X_ASSERT)
}

fn check_schema_lite(
    schema: &crate::assert::SchemaLite,
    body: Option<&Value>,
    response: &Response,
    loc: &Loc,
    failures: &mut Vec<Failure>,
) {
    let body = match body {
        Some(body) => body,
        None => {
            failures.push(plain(not_json_error(response, loc)));
            return;
        }
    };
    for problem in check_schema(schema, body) {
        failures.push(plain(schema_error(&problem, loc)));
    }
}

fn schema_error(problem: &crate::matcher::SchemaProblem, loc: &Loc) -> Diagnostic {
    Diagnostic::error(
        codes::CHECK_SCHEMA_LITE,
        format!("`{}` doesn't have {}", problem.path, problem.expected),
    )
    .at(loc)
    .expected(problem.expected.clone())
    .found(&problem.found)
    .hint(format!(
        "the value at `{}` is {}; fix the API or adjust `schema_lite`",
        problem.path,
        article_type(&problem.found)
    ))
    .spec(spec::SCHEMA_LITE)
}

// ---------------------------------------------------------------------------
// captures (§3.4)
// ---------------------------------------------------------------------------

fn run_capture(
    capture: &Capture,
    body: Option<&Value>,
    response: &Response,
    loc: &Loc,
    result: &mut CheckResult,
) {
    let value = match &capture.source {
        CaptureSource::Header(name) => capture_header(name, response, loc),
        CaptureSource::Body(path) => capture_body(path, body, response, loc),
    };
    match value {
        Ok(value) => result.captured.push((capture.name.clone(), value)),
        Err(diagnostic) => result.failures.push(plain(*diagnostic)),
    }
}

fn capture_header(name: &str, response: &Response, loc: &Loc) -> Result<String, Box<Diagnostic>> {
    match header_value(response, name) {
        Some(value) => Ok(value),
        None => Err(Box::new(capture_error(
            &format!("the response has no `{name}` header to capture"),
            &format!("the response headers were: {}", header_names(response)),
            loc,
        ))),
    }
}

fn capture_body(
    path: &JsonPath,
    body: Option<&Value>,
    response: &Response,
    loc: &Loc,
) -> Result<String, Box<Diagnostic>> {
    let body = match body {
        Some(body) => body,
        None => return Err(Box::new(not_json_error(response, loc))),
    };
    let matches = path.eval(body);
    match matches.as_slice() {
        [value] => Ok(captured_text(value)),
        [] => Err(Box::new(capture_error(
            &format!("`{path}` matched nothing, so there is nothing to capture"),
            &body_shape_hint(body),
            loc,
        ))),
        many => Err(Box::new(capture_error(
            &format!(
                "`{path}` matched {} values; a capture needs exactly one",
                many.len()
            ),
            "address one value, e.g. with `[0]` instead of `[*]`",
            loc,
        ))),
    }
}

/// Strings are stored as-is; other values as compact JSON text (§3.4).
pub fn captured_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn capture_error(message: &str, hint: &str, loc: &Loc) -> Diagnostic {
    Diagnostic::error(codes::CHECK_CAPTURE, message)
        .at(loc)
        .expected("a capture source that matches exactly one value")
        .hint(hint)
        .spec(spec::CAPTURE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assert::parse_assert;

    fn assert_from(json: &str) -> Assert {
        let value = crate::json::parse(json).unwrap();
        let mut diags = Vec::new();
        let loc = Loc::default().key("x-assert");
        parse_assert(&value, &loc, &mut diags).unwrap_or_else(|| panic!("{diags:#?}"))
    }

    fn response(status: u16, body: &str) -> Response {
        Response {
            status,
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("Set-Cookie".into(), "a=1".into()),
                ("set-cookie".into(), "b=2".into()),
            ],
            body: body.as_bytes().to_vec(),
            duration_ms: 42,
        }
    }

    fn check(assert_json: &str, response: &Response) -> CheckResult {
        let mut scope = Scope::default();
        scope.set_environment("email", "ada@example.com");
        check_response(&assert_from(assert_json), response, &scope, &Loc::default())
    }

    fn codes_and_fields(result: &CheckResult) -> Vec<(&'static str, &str)> {
        result
            .failures
            .iter()
            .map(|failure| (failure.diagnostic.code, failure.diagnostic.field.as_str()))
            .collect()
    }

    #[test]
    fn passing_response_has_no_failures() {
        let result = check(
            r#"{"status": "2xx", "headers": {"content-type": {"contains": "json"}},
                "body": {"$.email": "{{email}}", "$.tags": {"contains": "new"}},
                "duration_ms": {"lte": 500}, "schema_lite": {"type": "object", "required": ["email"]}}"#,
            &response(201, r#"{"email": "ada@example.com", "tags": ["new"]}"#),
        );
        assert!(result.failures.is_empty(), "{:#?}", result.failures);
    }

    #[test]
    fn every_failure_is_reported_in_order() {
        let result = check(
            r#"{"status": 201, "headers": {"Location": {"exists": true}},
                "body": {"$.email": "bob@example.com", "$.missing": {"type": "string"}},
                "duration_ms": {"lt": 10}, "schema_lite": {"type": "array"}}"#,
            &response(400, r#"{"email": "ada@example.com"}"#),
        );
        assert_eq!(
            codes_and_fields(&result),
            [
                (codes::CHECK_STATUS, "x-assert.status"),
                (codes::CHECK_HEADER, "x-assert.headers.Location"),
                (codes::CHECK_BODY, "x-assert.body[\"$.email\"]"),
                (codes::CHECK_BODY, "x-assert.body[\"$.missing\"]"),
                (codes::CHECK_DURATION, "x-assert.duration_ms"),
                (codes::CHECK_SCHEMA_LITE, "x-assert.schema_lite"),
            ]
        );
        let email = &result.failures[2].diagnostic;
        assert_eq!(email.expected.as_deref(), Some("\"bob@example.com\""));
        assert_eq!(email.found.as_deref(), Some("\"ada@example.com\""));
        assert_eq!(
            email.hint.as_deref(),
            Some(
                "if the new value is right, change the matcher to \"$.email\": \"ada@example.com\""
            )
        );
        assert_eq!(email.pointer, "/x-assert/body/$.email");
        assert_eq!(
            result.failures[3].diagnostic.hint.as_deref(),
            Some("the body's top-level keys are: email")
        );
    }

    #[test]
    fn repeated_headers_are_joined() {
        let result = check(
            r#"{"headers": {"set-cookie": "a=1, b=2"}}"#,
            &response(200, "{}"),
        );
        assert!(result.failures.is_empty(), "{:#?}", result.failures);
    }

    #[test]
    fn non_json_body_fails_body_entries() {
        let result = check(
            r#"{"body": {"$.a": 1, "$.b": 2}}"#,
            &response(200, "<html>"),
        );
        assert_eq!(
            codes_and_fields(&result),
            [
                (codes::CHECK_NOT_JSON, "x-assert.body[\"$.a\"]"),
                (codes::CHECK_NOT_JSON, "x-assert.body[\"$.b\"]"),
            ]
        );
    }

    #[test]
    fn equals_on_objects_has_a_diff() {
        let result = check(
            r#"{"body": {"$.profile": {"equals": {"bio": "x", "age": 1}}}}"#,
            &response(200, r#"{"profile": {"bio": "y", "age": 1}}"#),
        );
        assert!(
            result.failures[0]
                .diff
                .contains(&"-  \"bio\": \"x\",".to_string())
        );
        assert!(
            result.failures[0]
                .diff
                .contains(&"+  \"bio\": \"y\",".to_string())
        );
    }

    #[test]
    fn several_matches_name_the_failing_one() {
        let result = check(
            r#"{"body": {"$.items[*].id": {"type": "string"}}}"#,
            &response(200, r#"{"items": [{"id": "a"}, {"id": 2}]}"#),
        );
        assert_eq!(
            result.failures[0].diagnostic.message,
            "`$.items[*].id` (match 2 of 2) is 2, expected type string"
        );
    }

    #[test]
    fn unresolved_variable_in_matcher() {
        let result = check(
            r#"{"body": {"$.a": "{{nope}}"}}"#,
            &response(200, r#"{"a": 1}"#),
        );
        assert_eq!(
            codes_and_fields(&result),
            [(codes::VARIABLE_UNRESOLVED, "x-assert.body[\"$.a\"]")]
        );
    }

    #[test]
    fn captures_run_even_when_assertions_fail() {
        let result = check(
            r#"{"status": 200, "capture": {"id": "$.id", "n": "$.n", "loc": "header:content-type",
                "many": "$.items[*]", "none": "$.nope"}}"#,
            &response(500, r#"{"id": "usr_1", "n": 42, "items": [1, 2]}"#),
        );
        assert_eq!(
            result.captured,
            [
                ("id".to_string(), "usr_1".to_string()),
                ("n".to_string(), "42".to_string()),
                ("loc".to_string(), "application/json".to_string()),
            ]
        );
        assert_eq!(
            codes_and_fields(&result),
            [
                (codes::CHECK_STATUS, "x-assert.status"),
                (codes::CHECK_CAPTURE, "x-assert.capture.many"),
                (codes::CHECK_CAPTURE, "x-assert.capture.none"),
            ]
        );
    }

    #[test]
    fn status_forms() {
        assert!(status_matches(&StatusSpec::Codes(vec![200, 201]), 201));
        assert!(status_matches(&StatusSpec::Class(4), 404));
        assert!(!status_matches(&StatusSpec::Class(2), 302));
    }
}
