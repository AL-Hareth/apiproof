//! Evaluating matchers against JSON values (docs/SPEC.md §3.2, §3.5).
//!
//! This module only compares values. It knows nothing about requests,
//! diagnostics or variables: [`crate::check`] resolves `{{var}}` in matcher
//! strings first, finds the values with JSONPath, and turns each
//! [`Mismatch`] into a diagnostic.

use serde_json::{Number, Value};

use crate::assert::{CmpOp, Comparison, JsonType, LenSpec, Matcher, Op, SchemaLite};
use crate::json::compact;

/// Longest JSON text put in an `expected` field.
const MAX_TEXT: usize = 200;

/// One operator that didn't pass.
#[derive(Debug, Clone, PartialEq)]
pub struct Mismatch {
    /// What would have passed, in words: `"ada@example.com"`, `type string`.
    pub expected: String,
    pub reason: Reason,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Reason {
    /// The path matched nothing, but the operator needs a value.
    PathNotFound,
    /// `absent` or `exists: false`, but the path matched `count` values.
    Present { first: Value, count: usize },
    /// Match number `index` (0-based) of `count` failed.
    Value {
        found: Value,
        index: usize,
        count: usize,
    },
}

/// Checks a matcher against every value a path matched. Returns one
/// [`Mismatch`] per failing operator, in document order.
pub fn check_matcher(matcher: &Matcher, matches: &[&Value]) -> Vec<Mismatch> {
    match matcher {
        Matcher::Literal(expected) => {
            let op = Op::Equals(expected.clone());
            check_op(&op, matches).into_iter().collect()
        }
        Matcher::Ops(ops) => ops.iter().filter_map(|op| check_op(op, matches)).collect(),
    }
}

/// Checks one operator. `exists` and `absent` look at the match count; every
/// other operator must pass for every matched value.
fn check_op(op: &Op, matches: &[&Value]) -> Option<Mismatch> {
    match op {
        Op::Exists(true) => check_present(op, matches),
        Op::Exists(false) | Op::Absent => check_absent(op, matches),
        _ => check_every_value(op, matches),
    }
}

fn check_present(op: &Op, matches: &[&Value]) -> Option<Mismatch> {
    if matches.is_empty() {
        return Some(Mismatch {
            expected: describe_op(op),
            reason: Reason::PathNotFound,
        });
    }
    None
}

fn check_absent(op: &Op, matches: &[&Value]) -> Option<Mismatch> {
    let first = matches.first()?;
    Some(Mismatch {
        expected: describe_op(op),
        reason: Reason::Present {
            first: (*first).clone(),
            count: matches.len(),
        },
    })
}

fn check_every_value(op: &Op, matches: &[&Value]) -> Option<Mismatch> {
    if matches.is_empty() {
        return Some(Mismatch {
            expected: describe_op(op),
            reason: Reason::PathNotFound,
        });
    }
    for (index, value) in matches.iter().enumerate() {
        if !value_passes(op, value) {
            return Some(Mismatch {
                expected: describe_op(op),
                reason: Reason::Value {
                    found: (*value).clone(),
                    index,
                    count: matches.len(),
                },
            });
        }
    }
    None
}

/// Whether one value passes a value operator (everything but `exists` and
/// `absent`).
pub fn value_passes(op: &Op, value: &Value) -> bool {
    match op {
        Op::Equals(expected) => deep_equal(expected, value),
        Op::Exists(_) | Op::Absent => true,
        Op::Type(json_type) => has_type(*json_type, value),
        Op::Contains(needle) => contains(value, needle),
        Op::Regex(pattern) => regex_matches(pattern, value),
        Op::Compare(cmp, limit) => compare_value(*cmp, limit, value),
        Op::Len(spec) => len_passes(spec, value),
        Op::OneOf(choices) => choices.iter().any(|choice| deep_equal(choice, value)),
    }
}

/// Deep equality: numbers compare numerically, object key order is ignored.
pub fn deep_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => numbers_equal(x, y),
        (Value::Array(xs), Value::Array(ys)) => {
            xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| deep_equal(x, y))
        }
        (Value::Object(xs), Value::Object(ys)) => {
            xs.len() == ys.len()
                && xs
                    .iter()
                    .all(|(key, x)| ys.get(key).is_some_and(|y| deep_equal(x, y)))
        }
        _ => a == b,
    }
}

/// `1` equals `1.0`. Integers are compared exactly, so big IDs don't lose
/// digits; anything else is compared as `f64`.
fn numbers_equal(x: &Number, y: &Number) -> bool {
    match (integer_value(x), integer_value(y)) {
        (Some(a), Some(b)) => a == b,
        _ => x.as_f64() == y.as_f64(),
    }
}

/// The number as an exact integer, if its text is one (no `.` or exponent).
fn integer_value(number: &Number) -> Option<i128> {
    number.to_string().parse().ok()
}

/// `"integer"` is a number with no fractional part.
pub fn has_type(json_type: JsonType, value: &Value) -> bool {
    match json_type {
        JsonType::String => value.is_string(),
        JsonType::Number => value.is_number(),
        JsonType::Integer => is_integer(value),
        JsonType::Boolean => value.is_boolean(),
        JsonType::Null => value.is_null(),
        JsonType::Array => value.is_array(),
        JsonType::Object => value.is_object(),
    }
}

fn is_integer(value: &Value) -> bool {
    match value {
        Value::Number(number) => {
            integer_value(number).is_some() || number.as_f64().is_some_and(|f| f.fract() == 0.0)
        }
        _ => false,
    }
}

/// A string containing the needle as a substring, or an array with an
/// element equal to the needle.
fn contains(value: &Value, needle: &Value) -> bool {
    match (value, needle) {
        (Value::String(text), Value::String(part)) => text.contains(part.as_str()),
        (Value::Array(elements), _) => elements.iter().any(|element| deep_equal(element, needle)),
        _ => false,
    }
}

/// Unanchored match. Patterns were validated when the collection was
/// parsed, so a compile failure here just fails the match.
fn regex_matches(pattern: &str, value: &Value) -> bool {
    let text = match value.as_str() {
        Some(text) => text,
        None => return false,
    };
    match regex_lite::Regex::new(pattern) {
        Ok(regex) => regex.is_match(text),
        Err(_) => false,
    }
}

fn compare_value(cmp: CmpOp, limit: &Number, value: &Value) -> bool {
    match value.as_f64() {
        Some(actual) => compare(cmp, actual, limit),
        None => false,
    }
}

/// `actual <op> limit`.
pub fn compare(cmp: CmpOp, actual: f64, limit: &Number) -> bool {
    let limit = match limit.as_f64() {
        Some(limit) => limit,
        None => return false,
    };
    match cmp {
        CmpOp::Lt => actual < limit,
        CmpOp::Lte => actual <= limit,
        CmpOp::Gt => actual > limit,
        CmpOp::Gte => actual >= limit,
        CmpOp::Equals => actual == limit,
    }
}

/// True if `actual` passes every comparison.
pub fn comparison_passes(comparison: &Comparison, actual: f64) -> bool {
    comparison
        .0
        .iter()
        .all(|(cmp, limit)| compare(*cmp, actual, limit))
}

fn len_passes(spec: &LenSpec, value: &Value) -> bool {
    let len = match length(value) {
        Some(len) => len,
        None => return false,
    };
    match spec {
        LenSpec::Exact(expected) => len == *expected,
        LenSpec::Compare(comparison) => comparison_passes(comparison, len as f64),
    }
}

/// Characters of a string, elements of an array, or keys of an object.
pub fn length(value: &Value) -> Option<u64> {
    match value {
        Value::String(text) => Some(text.chars().count() as u64),
        Value::Array(elements) => Some(elements.len() as u64),
        Value::Object(fields) => Some(fields.len() as u64),
        _ => None,
    }
}

/// Compact JSON text, cut for messages.
fn json_text(value: &Value) -> String {
    compact(value, MAX_TEXT)
}

/// An operator in words, for `expected` fields.
pub fn describe_op(op: &Op) -> String {
    match op {
        Op::Equals(expected) => json_text(expected),
        Op::Exists(true) => "the path to exist".to_string(),
        Op::Exists(false) | Op::Absent => "the path to be absent".to_string(),
        Op::Type(json_type) => format!("type {}", type_word(*json_type)),
        Op::Contains(needle) => format!("contains {}", json_text(needle)),
        Op::Regex(pattern) => format!(
            "matches regex {}",
            json_text(&Value::String(pattern.clone()))
        ),
        Op::Compare(cmp, limit) => format!("{} {limit}", cmp_word(*cmp)),
        Op::Len(LenSpec::Exact(len)) => format!("length {len}"),
        Op::Len(LenSpec::Compare(comparison)) => {
            format!("length {}", describe_comparison(comparison))
        }
        Op::OneOf(choices) => format!("one of {}", json_text(&Value::Array(choices.clone()))),
    }
}

/// `lte 500`, or `gte 1 and lte 5`.
pub fn describe_comparison(comparison: &Comparison) -> String {
    let parts: Vec<String> = comparison
        .0
        .iter()
        .map(|(cmp, limit)| format!("{} {limit}", cmp_word(*cmp)))
        .collect();
    parts.join(" and ")
}

fn cmp_word(cmp: CmpOp) -> &'static str {
    match cmp {
        CmpOp::Lt => "lt",
        CmpOp::Lte => "lte",
        CmpOp::Gt => "gt",
        CmpOp::Gte => "gte",
        CmpOp::Equals => "equals",
    }
}

pub fn type_word(json_type: JsonType) -> &'static str {
    match json_type {
        JsonType::String => "string",
        JsonType::Number => "number",
        JsonType::Integer => "integer",
        JsonType::Boolean => "boolean",
        JsonType::Null => "null",
        JsonType::Array => "array",
        JsonType::Object => "object",
    }
}

/// One `schema_lite` problem: where it is (a JSONPath such as `$[0]`) and
/// what is wrong.
#[derive(Debug, Clone, PartialEq)]
pub struct SchemaProblem {
    pub path: String,
    pub expected: String,
    pub found: Value,
}

/// Checks the whole body against a `schema_lite`, collecting every problem.
pub fn check_schema(schema: &SchemaLite, value: &Value) -> Vec<SchemaProblem> {
    let mut problems = Vec::new();
    check_schema_at(schema, value, "$", &mut problems);
    problems
}

fn check_schema_at(
    schema: &SchemaLite,
    value: &Value,
    path: &str,
    problems: &mut Vec<SchemaProblem>,
) {
    if !has_type(schema.ty, value) {
        problems.push(SchemaProblem {
            path: path.to_string(),
            expected: format!("type {}", type_word(schema.ty)),
            found: value.clone(),
        });
        return;
    }
    check_required_keys(schema, value, path, problems);
    check_array_items(schema, value, path, problems);
}

fn check_required_keys(
    schema: &SchemaLite,
    value: &Value,
    path: &str,
    problems: &mut Vec<SchemaProblem>,
) {
    let fields = match value.as_object() {
        Some(fields) => fields,
        None => return,
    };
    for key in &schema.required {
        if !fields.contains_key(key) {
            problems.push(SchemaProblem {
                path: path.to_string(),
                expected: format!("required key {}", json_text(&Value::String(key.clone()))),
                found: value.clone(),
            });
        }
    }
}

fn check_array_items(
    schema: &SchemaLite,
    value: &Value,
    path: &str,
    problems: &mut Vec<SchemaProblem>,
) {
    let (items, elements) = match (&schema.items, value.as_array()) {
        (Some(items), Some(elements)) => (items, elements),
        _ => return,
    };
    for (index, element) in elements.iter().enumerate() {
        check_schema_at(items, element, &format!("{path}[{index}]"), problems);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn number(text: &str) -> Number {
        match crate::json::parse(text).unwrap() {
            Value::Number(number) => number,
            other => panic!("not a number: {other}"),
        }
    }

    fn passes(op: Op, value: Value) -> bool {
        value_passes(&op, &value)
    }

    #[test]
    fn deep_equality() {
        assert!(deep_equal(
            &json!({"a": 1, "b": [1, 2]}),
            &json!({"b": [1, 2], "a": 1})
        ));
        assert!(deep_equal(
            &crate::json::parse("1").unwrap(),
            &crate::json::parse("1.0").unwrap()
        ));
        assert!(!deep_equal(&json!([1, 2]), &json!([2, 1])));
        assert!(!deep_equal(&json!({"a": 1}), &json!({"a": 1, "b": 2})));
        assert!(!deep_equal(&json!("1"), &json!(1)));
        let big = crate::json::parse("12345678901234567890123").unwrap();
        let close = crate::json::parse("12345678901234567890124").unwrap();
        assert!(!deep_equal(&big, &close));
    }

    #[test]
    fn types() {
        assert!(passes(
            Op::Type(JsonType::Integer),
            crate::json::parse("3.0").unwrap()
        ));
        assert!(!passes(Op::Type(JsonType::Integer), json!(3.5)));
        assert!(passes(Op::Type(JsonType::Number), json!(3.5)));
        assert!(passes(Op::Type(JsonType::Null), Value::Null));
        assert!(!passes(Op::Type(JsonType::String), json!(1)));
    }

    #[test]
    fn contains_regex_one_of() {
        assert!(passes(
            Op::Contains(json!("json")),
            json!("application/json")
        ));
        assert!(passes(Op::Contains(json!({"a": 1})), json!([{"a": 1}])));
        assert!(!passes(Op::Contains(json!("x")), json!(5)));
        assert!(passes(Op::Regex("^usr_[0-9]+$".into()), json!("usr_12")));
        assert!(passes(Op::Regex("[0-9]".into()), json!("a1b")));
        assert!(!passes(Op::Regex("^a$".into()), json!(1)));
        assert!(passes(
            Op::OneOf(vec![json!("admin"), json!("member")]),
            json!("member")
        ));
        assert!(!passes(Op::OneOf(vec![json!(1)]), json!("1")));
    }

    #[test]
    fn comparisons_and_length() {
        assert!(passes(Op::Compare(CmpOp::Lt, number("5")), json!(4)));
        assert!(!passes(Op::Compare(CmpOp::Lt, number("5")), json!(5)));
        assert!(passes(Op::Compare(CmpOp::Gte, number("5")), json!(5.0)));
        assert!(!passes(Op::Compare(CmpOp::Gt, number("1")), json!("2")));
        assert!(passes(Op::Len(LenSpec::Exact(3)), json!("héé")));
        assert!(passes(Op::Len(LenSpec::Exact(2)), json!({"a": 1, "b": 2})));
        let at_least_one = Comparison(vec![(CmpOp::Gte, number("1"))]);
        assert!(passes(
            Op::Len(LenSpec::Compare(at_least_one.clone())),
            json!([0])
        ));
        assert!(!passes(Op::Len(LenSpec::Compare(at_least_one)), json!([])));
        assert!(!passes(Op::Len(LenSpec::Exact(0)), json!(0)));
    }

    #[test]
    fn exists_and_absent_use_the_match_count() {
        let null = Value::Null;
        let present = Matcher::Ops(vec![Op::Exists(true)]);
        assert!(check_matcher(&present, &[&null]).is_empty());
        assert_eq!(check_matcher(&present, &[])[0].reason, Reason::PathNotFound);
        let absent = Matcher::Ops(vec![Op::Absent]);
        assert!(check_matcher(&absent, &[]).is_empty());
        assert!(matches!(
            check_matcher(&absent, &[&null])[0].reason,
            Reason::Present { count: 1, .. }
        ));
    }

    #[test]
    fn every_match_must_pass() {
        let a = json!("a");
        let one = json!(1);
        let matcher = Matcher::Ops(vec![Op::Type(JsonType::String)]);
        let failures = check_matcher(&matcher, &[&a, &one]);
        assert_eq!(
            failures[0].reason,
            Reason::Value {
                found: json!(1),
                index: 1,
                count: 2
            }
        );
    }

    #[test]
    fn missing_path_fails_value_operators() {
        let matcher = Matcher::Literal(json!("x"));
        assert_eq!(check_matcher(&matcher, &[])[0].reason, Reason::PathNotFound);
    }

    #[test]
    fn schema_lite_reports_every_problem() {
        let schema = SchemaLite {
            ty: JsonType::Array,
            required: vec![],
            items: Some(Box::new(SchemaLite {
                ty: JsonType::Object,
                required: vec!["id".into(), "email".into()],
                items: None,
            })),
        };
        let body = json!([{"id": 1, "email": "a"}, {"id": 2}, "x"]);
        let problems = check_schema(&schema, &body);
        let paths: Vec<&str> = problems.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(paths, ["$[1]", "$[2]"]);
        assert_eq!(problems[0].expected, "required key \"email\"");
        assert_eq!(problems[1].expected, "type object");
    }

    #[test]
    fn descriptions() {
        assert_eq!(describe_op(&Op::Equals(json!("a"))), "\"a\"");
        assert_eq!(
            describe_op(&Op::Compare(CmpOp::Lte, number("500"))),
            "lte 500"
        );
        let range = Comparison(vec![(CmpOp::Gte, number("1")), (CmpOp::Lte, number("5"))]);
        assert_eq!(
            describe_op(&Op::Len(LenSpec::Compare(range))),
            "length gte 1 and lte 5"
        );
    }
}
