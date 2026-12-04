//! The typed `x-assert` model (docs/SPEC.md §3) and its parser.
//!
//! Parsing never stops at the first problem: every issue becomes a
//! [`Diagnostic`] and the typed value is returned only when there were none.

use serde_json::{Map, Number, Value};

use crate::diagnostic::{Diagnostic, Loc, codes, did_you_mean, spec};
use crate::json::type_name;
use crate::jsonpath::{JsonPath, supported_syntax};

/// A parsed `x-assert` object. Lists keep document order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Assert {
    pub status: Option<StatusSpec>,
    pub headers: Vec<(String, Matcher)>,
    pub body: Vec<(JsonPath, Matcher)>,
    pub capture: Vec<Capture>,
    pub duration_ms: Option<Comparison>,
    pub schema_lite: Option<SchemaLite>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusSpec {
    Code(u16),
    Codes(Vec<u16>),
    /// `"2xx"` is `Class(2)`.
    Class(u8),
}

/// A literal (deep equality) or an operator object (all must pass).
#[derive(Debug, Clone, PartialEq)]
pub enum Matcher {
    Literal(Value),
    Ops(Vec<Op>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Equals(Value),
    Exists(bool),
    Absent,
    Type(JsonType),
    Contains(Value),
    Regex(String),
    Compare(CmpOp, Number),
    Len(LenSpec),
    OneOf(Vec<Value>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Lt,
    Lte,
    Gt,
    Gte,
    Equals,
}

impl CmpOp {
    fn parse(name: &str) -> Option<CmpOp> {
        Some(match name {
            "lt" => CmpOp::Lt,
            "lte" => CmpOp::Lte,
            "gt" => CmpOp::Gt,
            "gte" => CmpOp::Gte,
            "equals" => CmpOp::Equals,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LenSpec {
    Exact(u64),
    Compare(Comparison),
}

/// A non-empty list of comparisons that must all pass.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison(pub Vec<(CmpOp, Number)>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonType {
    String,
    Number,
    Integer,
    Boolean,
    Null,
    Array,
    Object,
}

pub const TYPE_NAMES: &[&str] = &[
    "string", "number", "integer", "boolean", "null", "array", "object",
];

impl JsonType {
    fn parse(name: &str) -> Option<JsonType> {
        Some(match name {
            "string" => JsonType::String,
            "number" => JsonType::Number,
            "integer" => JsonType::Integer,
            "boolean" => JsonType::Boolean,
            "null" => JsonType::Null,
            "array" => JsonType::Array,
            "object" => JsonType::Object,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Capture {
    pub name: String,
    pub source: CaptureSource,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CaptureSource {
    Body(JsonPath),
    Header(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SchemaLite {
    pub ty: JsonType,
    pub required: Vec<String>,
    pub items: Option<Box<SchemaLite>>,
}

const ASSERT_KEYS: &[&str] = &[
    "status",
    "headers",
    "body",
    "capture",
    "duration_ms",
    "schema_lite",
];

pub const OPERATORS: &[&str] = &[
    "equals", "exists", "absent", "type", "contains", "regex", "lt", "lte", "gt", "gte", "len",
    "one_of",
];

const SCHEMA_LITE_KEYS: &[&str] = &["type", "required", "items"];

pub(crate) fn error_count(diags: &[Diagnostic]) -> usize {
    diags.iter().filter(|d| d.is_error()).count()
}

// ---------------------------------------------------------------------------
// x-assert
// ---------------------------------------------------------------------------

/// Parses `x-assert`. Diagnostics go to `diags`; `None` if any were errors.
pub fn parse_assert(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<Assert> {
    let fields = match value.as_object() {
        Some(fields) => fields,
        None => {
            diags.push(not_an_object_error(
                loc,
                "x-assert",
                value,
                r#"for example "x-assert": {"status": 200}"#,
            ));
            return None;
        }
    };

    let errors_before = error_count(diags);
    let mut assert = Assert::default();
    for (key, field_value) in fields {
        let field_loc = loc.key(key);
        match key.as_str() {
            "status" => assert.status = parse_status(field_value, &field_loc, diags),
            "headers" => assert.headers = parse_header_matchers(field_value, &field_loc, diags),
            "body" => assert.body = parse_body_matchers(field_value, &field_loc, diags),
            "capture" => assert.capture = parse_captures(field_value, &field_loc, diags),
            "duration_ms" => {
                assert.duration_ms =
                    parse_comparison(field_value, &field_loc, false, "duration_ms", diags);
            }
            "schema_lite" => assert.schema_lite = parse_schema_lite(field_value, &field_loc, diags),
            unknown => diags.push(unknown_assert_key_error(unknown, &field_loc)),
        }
    }

    if error_count(diags) > errors_before {
        return None;
    }
    Some(assert)
}

/// `headers`: header name to matcher.
fn parse_header_matchers(
    value: &Value,
    loc: &Loc,
    diags: &mut Vec<Diagnostic>,
) -> Vec<(String, Matcher)> {
    let mut headers = Vec::new();
    let map = match value.as_object() {
        Some(map) => map,
        None => {
            diags.push(not_an_object_error(
                loc,
                "x-assert.headers",
                value,
                r#"for example "headers": {"Content-Type": {"contains": "application/json"}}"#,
            ));
            return headers;
        }
    };

    for (name, matcher_value) in map {
        let header_loc = loc.key(name);
        if !is_header_name(name) {
            diags.push(invalid_header_name_error(name, &header_loc));
        }
        if let Some(matcher) = parse_matcher(matcher_value, &header_loc, diags) {
            headers.push((name.clone(), matcher));
        }
    }
    headers
}

/// `body`: JSONPath to matcher.
fn parse_body_matchers(
    value: &Value,
    loc: &Loc,
    diags: &mut Vec<Diagnostic>,
) -> Vec<(JsonPath, Matcher)> {
    let mut body = Vec::new();
    let map = match value.as_object() {
        Some(map) => map,
        None => {
            diags.push(not_an_object_error(
                loc,
                "x-assert.body",
                value,
                r#"for example "body": {"$.id": {"exists": true}}"#,
            ));
            return body;
        }
    };

    for (path_text, matcher_value) in map {
        let path_loc = loc.key(path_text);
        let path = parse_path_at(path_text, &path_loc, diags);
        let matcher = parse_matcher(matcher_value, &path_loc, diags);
        if let (Some(path), Some(matcher)) = (path, matcher) {
            body.push((path, matcher));
        }
    }
    body
}

/// `capture`: variable name to source.
fn parse_captures(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Vec<Capture> {
    let mut captures = Vec::new();
    let map = match value.as_object() {
        Some(map) => map,
        None => {
            diags.push(not_an_object_error(
                loc,
                "x-assert.capture",
                value,
                r#"for example "capture": {"user_id": "$.id"}"#,
            ));
            return captures;
        }
    };

    for (name, source) in map {
        if let Some(capture) = parse_capture(name, source, &loc.key(name), diags) {
            captures.push(capture);
        }
    }
    captures
}

/// Whether `name` is a valid HTTP header name (an RFC 9110 token).
pub(crate) fn is_header_name(name: &str) -> bool {
    let is_header_char = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
    !name.is_empty() && name.chars().all(is_header_char)
}

/// Parses a JSONPath and reports a diagnostic at `loc` if it is invalid.
pub(crate) fn parse_path_at(
    path: &str,
    loc: &Loc,
    diags: &mut Vec<Diagnostic>,
) -> Option<JsonPath> {
    match JsonPath::parse(path) {
        Ok(parsed) => Some(parsed),
        Err(error) => {
            diags.push(
                Diagnostic::error(error.code, error.message)
                    .at(loc)
                    .expected(format!("a JSONPath using {}", supported_syntax()))
                    .found_str(path)
                    .hint(error.hint)
                    .spec(spec::JSONPATH),
            );
            None
        }
    }
}

// ---------------------------------------------------------------------------
// status
// ---------------------------------------------------------------------------

const STATUS_FORMS_HINT: &str = "use 200, [200, 201] or \"2xx\"";

/// `status`: `200`, `[200, 201]` or `"2xx"`.
fn parse_status(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<StatusSpec> {
    // Each branch gives the parsed status, or the hint for the error.
    let result = match value {
        Value::Number(_) => match status_code(value) {
            Some(code) => Ok(StatusSpec::Code(code)),
            None => Err("use a status code between 100 and 599, e.g. 200".to_string()),
        },
        Value::Array(items) => parse_status_list(items),
        Value::String(text) => parse_status_class(text),
        _ => Err(STATUS_FORMS_HINT.to_string()),
    };

    match result {
        Ok(status) => Some(status),
        Err(hint) => {
            diags.push(
                Diagnostic::error(
                    codes::ASSERT_STATUS_INVALID,
                    "x-assert.status must be an integer, an array of integers, or a class like \"2xx\"",
                )
                .at(loc)
                .expected(
                    "an integer 100-599, an array of them, or \"2xx\", \"3xx\", \"4xx\", \"5xx\"",
                )
                .found(value)
                .hint(hint)
                .spec(spec::X_ASSERT),
            );
            None
        }
    }
}

/// An integer from 100 to 599.
fn status_code(value: &Value) -> Option<u16> {
    let number = value.as_u64()?;
    if (100..=599).contains(&number) {
        Some(number as u16)
    } else {
        None
    }
}

fn parse_status_list(items: &[Value]) -> Result<StatusSpec, String> {
    if items.is_empty() {
        return Err("list at least one code, e.g. [200, 201]".to_string());
    }
    let mut codes = Vec::new();
    for item in items {
        match status_code(item) {
            Some(code) => codes.push(code),
            None => {
                return Err(
                    "every element must be a status code between 100 and 599, e.g. [200, 201]"
                        .to_string(),
                );
            }
        }
    }
    Ok(StatusSpec::Codes(codes))
}

/// `"2xx"` to `"5xx"`, with targeted hints for near misses.
fn parse_status_class(text: &str) -> Result<StatusSpec, String> {
    let bytes = text.as_bytes();
    let is_class = bytes.len() == 3 && (b'2'..=b'5').contains(&bytes[0]) && &bytes[1..] == b"xx";
    if is_class {
        return Ok(StatusSpec::Class(bytes[0] - b'0'));
    }
    if let Ok(number) = text.parse::<u16>() {
        return Err(format!(
            "write the number without quotes: \"status\": {number}"
        ));
    }
    let is_upper_case_class = bytes.len() == 3 && bytes[1..].eq_ignore_ascii_case(b"xx");
    if is_upper_case_class {
        return Err(format!("use lower-case: \"{}xx\"", bytes[0] as char));
    }
    Err(STATUS_FORMS_HINT.to_string())
}

// ---------------------------------------------------------------------------
// matchers
// ---------------------------------------------------------------------------

/// Why one operator of a matcher object was rejected.
enum OperatorError {
    Unknown,
    WrongArgument {
        expected: &'static str,
        hint: String,
    },
    /// A `regex` pattern that doesn't compile; holds the compiler's message.
    InvalidRegex(String),
}

fn wrong_argument(expected: &'static str, hint: impl Into<String>) -> OperatorError {
    OperatorError::WrongArgument {
        expected,
        hint: hint.into(),
    }
}

/// Parses a matcher: a literal, or an operator object.
pub fn parse_matcher(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<Matcher> {
    let operators = match value.as_object() {
        Some(operators) => operators,
        None => return Some(Matcher::Literal(value.clone())),
    };
    if operators.is_empty() {
        diags.push(
            Diagnostic::error(codes::ASSERT_EMPTY_MATCHER, "empty operator object")
                .at(loc)
                .expected(format!("at least one operator: {}", OPERATORS.join(", ")))
                .found(value)
                .hint(r#"use {"exists": true} to check that the value is present, or {"equals": {}} to match an empty object"#)
                .spec(spec::MATCHERS),
        );
        return None;
    }

    let errors_before = error_count(diags);
    let mut ops = Vec::new();
    for (name, argument) in operators {
        let operator_loc = loc.key(name);
        // `len` can hold a comparison object, which reports its own errors.
        if name == "len" {
            if let Some(len) = parse_len(argument, &operator_loc, diags) {
                ops.push(Op::Len(len));
            }
            continue;
        }
        match parse_operator(name, argument) {
            Ok(op) => ops.push(op),
            Err(OperatorError::Unknown) => {
                diags.push(unknown_operator_error(name, &operator_loc));
            }
            Err(OperatorError::InvalidRegex(reason)) => {
                diags.push(invalid_regex_error(argument, &reason, &operator_loc));
            }
            Err(OperatorError::WrongArgument { expected, hint }) => {
                diags.push(
                    Diagnostic::error(
                        codes::ASSERT_WRONG_ARGUMENT,
                        format!("`{name}` needs {expected}, not {}", describe(argument)),
                    )
                    .at(&operator_loc)
                    .expected(expected)
                    .found(argument)
                    .hint(hint)
                    .spec(spec::MATCHERS),
                );
            }
        }
    }

    if error_count(diags) > errors_before {
        return None;
    }
    Some(Matcher::Ops(ops))
}

/// One operator of a matcher object other than `len`, e.g. `"lt": 5`.
fn parse_operator(name: &str, argument: &Value) -> Result<Op, OperatorError> {
    match name {
        "equals" => Ok(Op::Equals(argument.clone())),
        "contains" => Ok(Op::Contains(argument.clone())),
        "exists" => parse_exists(argument),
        "absent" => parse_absent(argument),
        "type" => parse_type_operator(argument),
        "regex" => parse_regex(argument),
        "lt" => parse_compare_operator(CmpOp::Lt, name, argument),
        "lte" => parse_compare_operator(CmpOp::Lte, name, argument),
        "gt" => parse_compare_operator(CmpOp::Gt, name, argument),
        "gte" => parse_compare_operator(CmpOp::Gte, name, argument),
        "one_of" => parse_one_of(argument),
        _ => Err(OperatorError::Unknown),
    }
}

fn parse_exists(argument: &Value) -> Result<Op, OperatorError> {
    match argument {
        Value::Bool(should_exist) => Ok(Op::Exists(*should_exist)),
        _ => Err(wrong_argument(
            "a boolean",
            r#"use {"exists": true} or {"exists": false}"#,
        )),
    }
}

fn parse_absent(argument: &Value) -> Result<Op, OperatorError> {
    match argument {
        Value::Bool(true) => Ok(Op::Absent),
        Value::Bool(false) => Err(wrong_argument(
            "true",
            r#"`absent` only takes true; to require the value, use {"exists": true}"#,
        )),
        _ => Err(wrong_argument("true", r#"use {"absent": true}"#)),
    }
}

fn parse_type_operator(argument: &Value) -> Result<Op, OperatorError> {
    const EXPECTED: &str = "a type name (string, number, integer, boolean, null, array, object)";
    if let Some(text) = argument.as_str() {
        if let Some(json_type) = JsonType::parse(text) {
            return Ok(Op::Type(json_type));
        }
        if let Some(suggestion) = did_you_mean(text, TYPE_NAMES) {
            return Err(wrong_argument(
                EXPECTED,
                format!("did you mean {suggestion:?}?"),
            ));
        }
    }
    Err(wrong_argument(
        EXPECTED,
        format!("use one of: {}", TYPE_NAMES.join(", ")),
    ))
}

fn parse_regex(argument: &Value) -> Result<Op, OperatorError> {
    match argument {
        Value::String(pattern) => match regex_lite::Regex::new(pattern) {
            Ok(_) => Ok(Op::Regex(pattern.clone())),
            Err(error) => Err(OperatorError::InvalidRegex(error.to_string())),
        },
        _ => Err(wrong_argument(
            "a string pattern",
            r#"for example {"regex": "^[0-9a-f-]+$"}"#,
        )),
    }
}

fn parse_compare_operator(op: CmpOp, name: &str, argument: &Value) -> Result<Op, OperatorError> {
    match argument {
        Value::Number(number) => Ok(Op::Compare(op, number.clone())),
        Value::String(text) if text.trim().parse::<f64>().is_ok() => Err(wrong_argument(
            "a number",
            format!(
                "write the number without quotes: {{\"{name}\": {}}}",
                text.trim()
            ),
        )),
        _ => Err(wrong_argument(
            "a number",
            format!("for example {{\"{name}\": 5}}"),
        )),
    }
}

fn parse_one_of(argument: &Value) -> Result<Op, OperatorError> {
    match argument {
        Value::Array(choices) if !choices.is_empty() => Ok(Op::OneOf(choices.clone())),
        Value::Array(_) => Err(wrong_argument(
            "a non-empty array",
            r#"list the allowed values, e.g. {"one_of": ["admin", "member"]}"#,
        )),
        _ => Err(wrong_argument(
            "an array",
            format!("wrap the values in an array, e.g. {{\"one_of\": [{argument}]}}"),
        )),
    }
}

fn invalid_regex_error(pattern: &Value, reason: &str, loc: &Loc) -> Diagnostic {
    let first_line = reason.lines().find(|line| !line.trim().is_empty());
    Diagnostic::error(
        codes::ASSERT_REGEX_INVALID,
        "the `regex` pattern doesn't compile",
    )
    .at(loc)
    .expected("a valid regex-lite pattern")
    .found(pattern)
    .hint(format!(
        "{}; in JSON, a literal backslash is written `\\\\` (e.g. \"\\\\d+\")",
        first_line.unwrap_or(reason).trim()
    ))
    .spec(spec::MATCHERS)
}

fn unknown_operator_error(name: &str, loc: &Loc) -> Diagnostic {
    Diagnostic::error(
        codes::ASSERT_UNKNOWN_OPERATOR,
        format!("unknown matcher operator {name:?}"),
    )
    .at(loc)
    .expected(format!("one of: {}", OPERATORS.join(", ")))
    .found_str(name)
    .hint(unknown_operator_hint(name))
    .spec(spec::MATCHERS)
}

/// A "did you mean", or the operator that does what `name` suggests.
fn unknown_operator_hint(name: &str) -> String {
    if let Some(suggestion) = did_you_mean(name, OPERATORS) {
        return format!("did you mean {suggestion:?}?");
    }
    match name {
        "between" | "range" => {
            r#"use two comparisons for a range, e.g. {"gte": 1, "lte": 2}"#.to_string()
        }
        "matches" | "pattern" => r#"use {"regex": "..."}"#.to_string(),
        "in" => r#"use {"one_of": [...]}"#.to_string(),
        "length" | "size" | "count" => r#"use {"len": ...}"#.to_string(),
        _ => format!(
            "operators: {}. To compare against an object literally, wrap it: {{\"equals\": {{...}}}}",
            OPERATORS.join(", ")
        ),
    }
}

/// "the string \"5\"", "a number", "an array", ... for error messages.
fn describe(value: &Value) -> String {
    match value {
        Value::String(text) => format!("the string {text:?}"),
        other => {
            let name = type_name(other);
            format!("{} {name}", article(name))
        }
    }
}

fn article(word: &str) -> &'static str {
    if word.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    }
}

/// `len`: an exact length, or a comparison object such as `{"gte": 1}`.
fn parse_len(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<LenSpec> {
    if let Some(length) = value.as_u64() {
        return Some(LenSpec::Exact(length));
    }
    if value.is_object() {
        return parse_comparison(value, loc, true, "len", diags).map(LenSpec::Compare);
    }
    diags.push(
        Diagnostic::error(
            codes::ASSERT_WRONG_ARGUMENT,
            format!(
                "`len` needs a non-negative integer or a comparison object, not {}",
                describe(value)
            ),
        )
        .at(loc)
        .expected("a non-negative integer, or an object of lt/lte/gt/gte/equals")
        .found(value)
        .hint(r#"for example {"len": 3} or {"len": {"gte": 1}}"#)
        .spec(spec::MATCHERS),
    );
    None
}

// ---------------------------------------------------------------------------
// comparisons (duration_ms, len)
// ---------------------------------------------------------------------------

/// A comparison object: `lt`/`lte`/`gt`/`gte` (and `equals` when allowed).
/// `what` names the field for messages: `"duration_ms"` or `"len"`.
fn parse_comparison(
    value: &Value,
    loc: &Loc,
    allow_equals: bool,
    what: &str,
    diags: &mut Vec<Diagnostic>,
) -> Option<Comparison> {
    let allowed: &[&str] = if allow_equals {
        &["lt", "lte", "gt", "gte", "equals"]
    } else {
        &["lt", "lte", "gt", "gte"]
    };
    let comparisons = match value.as_object() {
        Some(map) if !map.is_empty() => map,
        _ => {
            diags.push(invalid_comparison_object_error(value, loc, allowed, what));
            return None;
        }
    };

    let errors_before = error_count(diags);
    let mut parsed = Vec::new();
    for (name, number) in comparisons {
        let entry_loc = loc.key(name);
        let op = match CmpOp::parse(name) {
            Some(op) if allowed.contains(&name.as_str()) => op,
            _ => {
                diags.push(unknown_comparison_error(name, &entry_loc, allowed, what));
                continue;
            }
        };
        match number {
            Value::Number(number) => parsed.push((op, number.clone())),
            other => diags.push(
                Diagnostic::error(
                    codes::ASSERT_COMPARISON_INVALID,
                    format!(
                        "`{name}` in `{what}` needs a number, not {}",
                        describe(other)
                    ),
                )
                .at(&entry_loc)
                .expected("a number")
                .found(other)
                .hint(format!("for example {{\"{name}\": 10}}"))
                .spec(spec::X_ASSERT),
            ),
        }
    }

    if error_count(diags) > errors_before {
        return None;
    }
    Some(Comparison(parsed))
}

fn invalid_comparison_object_error(
    value: &Value,
    loc: &Loc,
    allowed: &[&str],
    what: &str,
) -> Diagnostic {
    let example = if what == "len" {
        r#"{"gte": 1}"#
    } else {
        r#"{"lte": 500}"#
    };
    let hint = match value {
        Value::Number(number) if what == "duration_ms" => {
            format!("for an upper limit write {{\"lte\": {number}}}")
        }
        _ => format!("for example \"{what}\": {example}"),
    };
    Diagnostic::error(
        codes::ASSERT_COMPARISON_INVALID,
        format!("`{what}` must be a non-empty comparison object"),
    )
    .at(loc)
    .expected(format!("an object of {} with numbers", allowed.join("/")))
    .found(value)
    .hint(hint)
    .spec(spec::X_ASSERT)
}

fn unknown_comparison_error(name: &str, loc: &Loc, allowed: &[&str], what: &str) -> Diagnostic {
    let hint = match did_you_mean(name, allowed) {
        Some(suggestion) => format!("did you mean {suggestion:?}?"),
        None => format!("use {}", allowed.join(", ")),
    };
    Diagnostic::error(
        codes::ASSERT_COMPARISON_INVALID,
        format!("unknown comparison {name:?} in `{what}`"),
    )
    .at(loc)
    .expected(format!("one of: {}", allowed.join(", ")))
    .found_str(name)
    .hint(hint)
    .spec(spec::X_ASSERT)
}

// ---------------------------------------------------------------------------
// capture
// ---------------------------------------------------------------------------

/// Variable names: `[A-Za-z0-9_.-]+` (SPEC §8).
pub fn is_variable_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(is_variable_char)
}

fn is_variable_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-'
}

/// One capture: `"user_id": "$.id"` or `"location": "header:Location"`.
fn parse_capture(
    name: &str,
    source: &Value,
    loc: &Loc,
    diags: &mut Vec<Diagnostic>,
) -> Option<Capture> {
    let errors_before = error_count(diags);
    if !is_variable_name(name) {
        diags.push(invalid_capture_name_error(name, loc));
    }
    let source = parse_capture_source(name, source, loc, diags);

    if error_count(diags) > errors_before {
        return None;
    }
    source.map(|source| Capture {
        name: name.to_string(),
        source,
    })
}

fn parse_capture_source(
    name: &str,
    source: &Value,
    loc: &Loc,
    diags: &mut Vec<Diagnostic>,
) -> Option<CaptureSource> {
    // A non-string source gets the same hint as an empty one.
    let text = source.as_str().unwrap_or("");
    if text.starts_with('$') {
        return parse_path_at(text, loc, diags).map(CaptureSource::Body);
    }
    if let Some(header) = text.strip_prefix("header:") {
        let header = header.trim();
        if !header.is_empty() {
            return Some(CaptureSource::Header(header.to_string()));
        }
    }

    diags.push(
        Diagnostic::error(
            codes::ASSERT_CAPTURE_SOURCE_INVALID,
            format!("capture {name:?} has an invalid source"),
        )
        .at(loc)
        .expected("a JSONPath starting with `$`, or \"header:<Name>\"")
        .found(source)
        .hint(capture_source_hint(text))
        .spec(spec::CAPTURE),
    );
    None
}

/// Guesses what an invalid capture source meant.
fn capture_source_hint(text: &str) -> String {
    if text.starts_with("header:") {
        "name the header after the colon, e.g. \"header:Location\"".to_string()
    } else if text.starts_with('.') || text.starts_with('[') {
        format!("write \"${text}\"")
    } else if !text.is_empty() && !text.contains(':') {
        format!("for the body write \"$.{text}\"; for a header write \"header:{text}\"")
    } else {
        r#"use "$.field" for a body value or "header:Name" for a header"#.to_string()
    }
}

fn invalid_capture_name_error(name: &str, loc: &Loc) -> Diagnostic {
    // Suggest the same name with every invalid character replaced by `_`.
    let mut suggestion = String::new();
    for c in name.chars() {
        if is_variable_char(c) {
            suggestion.push(c);
        } else {
            suggestion.push('_');
        }
    }
    let hint = if suggestion.is_empty() {
        "give the capture a name such as \"user_id\"".to_string()
    } else {
        format!("rename it to {suggestion:?}")
    };
    Diagnostic::error(
        codes::ASSERT_CAPTURE_NAME_INVALID,
        format!("capture name {name:?} is not a valid variable name"),
    )
    .at(loc)
    .expected("a name matching [A-Za-z0-9_.-]+")
    .found_str(name)
    .hint(hint)
    .spec(spec::VARIABLES)
}

// ---------------------------------------------------------------------------
// schema_lite
// ---------------------------------------------------------------------------

/// `schema_lite`: `{"type": ..., "required": [...], "items": {...}}`.
fn parse_schema_lite(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<SchemaLite> {
    let fields = match value.as_object() {
        Some(fields) => fields,
        None => {
            diags.push(schema_lite_error(
                loc,
                "schema_lite must be an object",
                "an object with `type`, and optionally `required` or `items`",
                value,
                r#"for example {"type": "object", "required": ["id"]}"#,
            ));
            return None;
        }
    };

    let errors_before = error_count(diags);
    let schema_type = parse_schema_type(fields, value, loc, diags);
    let mut required = Vec::new();
    let mut items = None;
    for (key, field_value) in fields {
        let field_loc = loc.key(key);
        match key.as_str() {
            "type" => {} // already parsed above
            "required" => {
                required = parse_schema_required(field_value, schema_type, &field_loc, diags);
            }
            "items" => {
                if schema_type.is_some() && schema_type != Some(JsonType::Array) {
                    diags.push(schema_lite_error(
                        &field_loc,
                        "`items` only applies when `type` is \"array\"",
                        "`items` together with \"type\": \"array\"",
                        field_value,
                        "remove `items`, or set \"type\": \"array\"",
                    ));
                }
                items = parse_schema_lite(field_value, &field_loc, diags).map(Box::new);
            }
            unknown => diags.push(unknown_schema_lite_key_error(unknown, &field_loc)),
        }
    }

    if error_count(diags) > errors_before {
        return None;
    }
    schema_type.map(|ty| SchemaLite {
        ty,
        required,
        items,
    })
}

/// The required `type` key. `schema` is the whole object, for messages.
fn parse_schema_type(
    fields: &Map<String, Value>,
    schema: &Value,
    loc: &Loc,
    diags: &mut Vec<Diagnostic>,
) -> Option<JsonType> {
    let type_value = match fields.get("type") {
        Some(type_value) => type_value,
        None => {
            diags.push(schema_lite_error(
                loc,
                "schema_lite needs a `type`",
                "a `type` key",
                schema,
                r#"add "type": "object" (or "array", "string", ...)"#,
            ));
            return None;
        }
    };
    if let Some(json_type) = type_value.as_str().and_then(JsonType::parse) {
        return Some(json_type);
    }
    diags.push(schema_lite_error(
        &loc.key("type"),
        "schema_lite `type` is not a known type name",
        "one of: string, number, integer, boolean, null, array, object",
        type_value,
        "use one of: string, number, integer, boolean, null, array, object",
    ));
    None
}

/// `required`: an array of key names, only for `"type": "object"`.
fn parse_schema_required(
    value: &Value,
    schema_type: Option<JsonType>,
    loc: &Loc,
    diags: &mut Vec<Diagnostic>,
) -> Vec<String> {
    if schema_type.is_some() && schema_type != Some(JsonType::Object) {
        diags.push(schema_lite_error(
            loc,
            "`required` only applies when `type` is \"object\"",
            "`required` together with \"type\": \"object\"",
            value,
            "remove `required`, or set \"type\": \"object\"",
        ));
    }
    match string_array(value) {
        Some(keys) => keys,
        None => {
            diags.push(schema_lite_error(
                loc,
                "`required` must be an array of key names",
                "an array of strings",
                value,
                r#"for example "required": ["id", "email"]"#,
            ));
            Vec::new()
        }
    }
}

/// The strings of an array, or `None` if it isn't an array of strings.
fn string_array(value: &Value) -> Option<Vec<String>> {
    let items = value.as_array()?;
    let mut strings = Vec::new();
    for item in items {
        strings.push(item.as_str()?.to_string());
    }
    Some(strings)
}

fn schema_lite_error(
    loc: &Loc,
    message: &str,
    expected: &str,
    found: &Value,
    hint: &str,
) -> Diagnostic {
    Diagnostic::error(codes::ASSERT_SCHEMA_LITE_INVALID, message.to_string())
        .at(loc)
        .expected(expected.to_string())
        .found(found)
        .hint(hint.to_string())
        .spec(spec::SCHEMA_LITE)
}

fn unknown_schema_lite_key_error(key: &str, loc: &Loc) -> Diagnostic {
    let hint = match did_you_mean(key, SCHEMA_LITE_KEYS) {
        Some(suggestion) => format!("did you mean {suggestion:?}?"),
        None => {
            "schema_lite only has type, required and items; use body matchers for anything richer"
                .to_string()
        }
    };
    Diagnostic::error(
        codes::ASSERT_UNKNOWN_KEY,
        format!("unknown schema_lite key {key:?}"),
    )
    .at(loc)
    .expected("one of: type, required, items")
    .found_str(key)
    .hint(hint)
    .spec(spec::SCHEMA_LITE)
}

// ---------------------------------------------------------------------------
// shared diagnostics
// ---------------------------------------------------------------------------

/// `assert.wrong_type`: `name` (e.g. "x-assert.body") must be an object.
fn not_an_object_error(loc: &Loc, name: &str, found: &Value, hint: &str) -> Diagnostic {
    Diagnostic::error(
        codes::ASSERT_WRONG_TYPE,
        format!("{name} must be an object"),
    )
    .at(loc)
    .expected("object")
    .found(found)
    .hint(hint.to_string())
    .spec(spec::X_ASSERT)
}

fn invalid_header_name_error(name: &str, loc: &Loc) -> Diagnostic {
    Diagnostic::error(
        codes::ASSERT_HEADER_NAME_INVALID,
        format!("header name {name:?} is not a valid HTTP header name"),
    )
    .at(loc)
    .expected("a header name such as \"Content-Type\"")
    .found_str(name)
    .hint("header names are letters, digits and `-`; no spaces or `:`")
    .spec(spec::X_ASSERT)
}

fn unknown_assert_key_error(key: &str, loc: &Loc) -> Diagnostic {
    let hint = match did_you_mean(key, ASSERT_KEYS) {
        Some(suggestion) => {
            format!("did you mean {suggestion:?}? Rename the key to {suggestion:?}")
        }
        None => "remove the key, or move it out of x-assert".to_string(),
    };
    Diagnostic::error(
        codes::ASSERT_UNKNOWN_KEY,
        format!("unknown x-assert key {key:?}"),
    )
    .at(loc)
    .expected(format!("one of: {}", ASSERT_KEYS.join(", ")))
    .found_str(key)
    .hint(hint)
    .spec(spec::X_ASSERT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(v: Value) -> (Option<Assert>, Vec<Diagnostic>) {
        let mut d = Vec::new();
        let a = parse_assert(&v, &Loc::default().key("x-assert"), &mut d);
        (a, d)
    }

    fn codes_of(v: Value) -> Vec<&'static str> {
        parse(v).1.into_iter().map(|d| d.code).collect()
    }

    #[test]
    fn spec_example_parses() {
        let (a, d) = parse(json!({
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
            "capture": { "user_id": "$.id", "user_url": "header:Location" },
            "duration_ms": { "lte": 500 },
            "schema_lite": { "type": "object", "required": ["id", "name", "email"] }
        }));
        assert!(d.is_empty(), "{d:#?}");
        let a = a.unwrap();
        assert_eq!(a.status, Some(StatusSpec::Code(201)));
        assert_eq!(a.body.len(), 6);
        assert_eq!(a.body[0].0.source, "$.id");
        assert_eq!(
            a.capture[1].source,
            CaptureSource::Header("Location".into())
        );
    }

    #[test]
    fn status_forms() {
        let st = |v| parse(json!({ "status": v })).0.unwrap().status.unwrap();
        assert_eq!(st(json!(200)), StatusSpec::Code(200));
        assert_eq!(st(json!([200, 201])), StatusSpec::Codes(vec![200, 201]));
        assert_eq!(st(json!("4xx")), StatusSpec::Class(4));
        for bad in [
            json!("two hundred"),
            json!("200"),
            json!(42),
            json!([]),
            json!("2XX"),
            json!(true),
        ] {
            assert_eq!(
                codes_of(json!({ "status": bad })),
                vec![codes::ASSERT_STATUS_INVALID]
            );
        }
        let d = parse(json!({ "status": "200" })).1;
        assert_eq!(
            d[0].hint.as_deref(),
            Some("write the number without quotes: \"status\": 200")
        );
    }

    #[test]
    fn matcher_errors() {
        assert_eq!(
            codes_of(json!({ "body": { "$.a": { "between": [1, 2] } } })),
            vec![codes::ASSERT_UNKNOWN_OPERATOR]
        );
        assert_eq!(
            codes_of(json!({ "body": { "$.a": { "lt": "5" }, "$.b": {} } })),
            vec![codes::ASSERT_WRONG_ARGUMENT, codes::ASSERT_EMPTY_MATCHER]
        );
        assert_eq!(
            codes_of(
                json!({ "body": { "$.a": { "exists": "yes", "absent": false, "type": "str", "one_of": [], "len": -1, "regex": 1 } } })
            ),
            vec![codes::ASSERT_WRONG_ARGUMENT; 6]
        );
        assert_eq!(
            codes_of(json!({ "body": { "$.a": { "len": { "about": 3 } } } })),
            vec![codes::ASSERT_COMPARISON_INVALID]
        );
    }

    #[test]
    fn unknown_key_suggests() {
        let d = parse(json!({ "header": {} })).1;
        assert_eq!(d[0].code, codes::ASSERT_UNKNOWN_KEY);
        assert!(d[0].hint.as_deref().unwrap().contains("\"headers\""));
    }

    #[test]
    fn capture_errors() {
        assert_eq!(
            codes_of(
                json!({ "capture": { "user id": "$.id", "a": "id", "b": "header:", "c": 5 } })
            ),
            vec![
                codes::ASSERT_CAPTURE_NAME_INVALID,
                codes::ASSERT_CAPTURE_SOURCE_INVALID,
                codes::ASSERT_CAPTURE_SOURCE_INVALID,
                codes::ASSERT_CAPTURE_SOURCE_INVALID
            ]
        );
        assert_eq!(
            codes_of(json!({ "capture": { "a": "$.items[?(@.x)]" } })),
            vec![codes::JSONPATH_FILTER_UNSUPPORTED]
        );
    }

    #[test]
    fn duration_and_schema_lite_errors() {
        assert_eq!(
            codes_of(json!({ "duration_ms": 500 })),
            vec![codes::ASSERT_COMPARISON_INVALID]
        );
        assert_eq!(
            codes_of(json!({ "duration_ms": { "equals": 5 } })),
            vec![codes::ASSERT_COMPARISON_INVALID]
        );
        assert_eq!(
            codes_of(json!({ "schema_lite": { "type": "string", "required": ["a"] } })),
            vec![codes::ASSERT_SCHEMA_LITE_INVALID]
        );
        assert_eq!(
            codes_of(json!({ "schema_lite": { "type": "array", "items": { "required": ["a"] } } })),
            vec![codes::ASSERT_SCHEMA_LITE_INVALID]
        );
        let ok = parse(
            json!({ "schema_lite": { "type": "array", "items": { "type": "object", "required": ["id"] } } }),
        );
        assert!(ok.1.is_empty());
    }
}
