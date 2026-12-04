//! `x-assert` in plain language, for the viewer (docs/SPEC.md §15.3):
//! "returns 201", "`$.email` equals `"ada@example.com"`".
//!
//! A sentence is a list of parts, each either plain text or a code span, so
//! the viewer can render code without parsing Markdown and tests can compare
//! plain text.

use serde_json::{Number, Value};

use crate::assert::{
    Assert, Capture, CaptureSource, CmpOp, Comparison, JsonType, LenSpec, Matcher, Op, SchemaLite,
    StatusSpec,
};
use crate::json::compact;

/// Longest literal shown in a sentence before it is cut with `…`.
const MAX_LITERAL: usize = 120;

/// One piece of a sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(String),
    Code(String),
}

/// A sentence such as "`$.id` is a string".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sentence {
    pub parts: Vec<Part>,
}

impl Sentence {
    /// Appends plain text.
    fn text(mut self, text: &str) -> Self {
        self.parts.push(Part::Text(text.to_string()));
        self
    }

    /// Appends a code span.
    fn code(mut self, code: &str) -> Self {
        self.parts.push(Part::Code(code.to_string()));
        self
    }

    /// Appends every part of another sentence.
    fn append(mut self, other: Sentence) -> Self {
        self.parts.extend(other.parts);
        self
    }

    /// The sentence as text, with code spans in backticks.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for part in &self.parts {
            match part {
                Part::Text(text) => out.push_str(text),
                Part::Code(code) => {
                    out.push('`');
                    out.push_str(code);
                    out.push('`');
                }
            }
        }
        out
    }

    /// The sentence as HTML, with code spans in `<code>`. Everything is
    /// escaped.
    pub fn to_html(&self) -> String {
        let mut out = String::new();
        for part in &self.parts {
            match part {
                Part::Text(text) => out.push_str(&super::markdown::escape_html(text)),
                Part::Code(code) => {
                    out.push_str("<code>");
                    out.push_str(&super::markdown::escape_html(code));
                    out.push_str("</code>");
                }
            }
        }
        out
    }
}

/// What an item checks, one sentence per check, in `x-assert` order:
/// status, headers, body, `duration_ms`, `schema_lite`.
pub fn describe_checks(assert: &Assert) -> Vec<Sentence> {
    let mut sentences = Vec::new();
    if let Some(status) = &assert.status {
        sentences.push(describe_status(status));
    }
    for (name, matcher) in &assert.headers {
        let subject = Sentence::default().text("header ").code(name);
        sentences.push(describe_matcher(subject, matcher));
    }
    for (path, matcher) in &assert.body {
        let subject = Sentence::default().code(&path.source);
        sentences.push(describe_matcher(subject, matcher));
    }
    if let Some(comparison) = &assert.duration_ms {
        sentences.push(describe_duration(comparison));
    }
    if let Some(schema) = &assert.schema_lite {
        let sentence = Sentence::default().text("body is ");
        sentences.push(sentence.append(describe_schema(schema)));
    }
    sentences
}

/// What an item saves for later requests, one sentence per capture.
pub fn describe_captures(assert: &Assert) -> Vec<Sentence> {
    let mut sentences = Vec::new();
    for capture in &assert.capture {
        sentences.push(describe_capture(capture));
    }
    sentences
}

/// "returns 201", "returns 200 or 204", "returns 2xx".
fn describe_status(status: &StatusSpec) -> Sentence {
    let sentence = Sentence::default().text("returns ");
    match status {
        StatusSpec::Code(code) => sentence.code(&code.to_string()),
        StatusSpec::Codes(codes) => {
            let names: Vec<String> = codes.iter().map(u16::to_string).collect();
            append_alternatives(sentence, &names, "or")
        }
        StatusSpec::Class(class) => sentence.code(&format!("{class}xx")),
    }
}

/// `subject` followed by what the matcher requires, e.g. "`$.age` is a
/// number and is at least 18".
fn describe_matcher(subject: Sentence, matcher: &Matcher) -> Sentence {
    let ops = match matcher {
        Matcher::Literal(value) => return subject.text(" equals ").code(&literal(value)),
        Matcher::Ops(ops) => ops,
    };
    let mut sentence = subject;
    for (position, op) in ops.iter().enumerate() {
        let joiner = if position == 0 { " " } else { " and " };
        sentence = sentence.text(joiner).append(describe_op(op));
    }
    sentence
}

/// One operator as a verb phrase: "is a string", "contains `x`".
fn describe_op(op: &Op) -> Sentence {
    let phrase = Sentence::default();
    match op {
        Op::Equals(value) => phrase.text("equals ").code(&literal(value)),
        Op::Exists(true) => phrase.text("is present"),
        Op::Exists(false) | Op::Absent => phrase.text("is absent"),
        Op::Type(json_type) => phrase.text("is ").text(type_with_article(*json_type)),
        Op::Contains(value) => phrase.text("contains ").code(&literal(value)),
        Op::Regex(pattern) => phrase.text("matches ").code(&format!("/{pattern}/")),
        Op::Compare(cmp, number) => phrase.text("is ").append(describe_comparison(*cmp, number)),
        Op::Len(LenSpec::Exact(length)) => phrase.text("has length ").code(&length.to_string()),
        Op::Len(LenSpec::Compare(comparison)) => phrase
            .text("has length ")
            .append(describe_comparisons(comparison, "")),
        Op::OneOf(values) => {
            let names: Vec<String> = values.iter().map(literal).collect();
            append_alternatives(phrase.text("is one of "), &names, "or")
        }
    }
}

/// "responds in under 500 ms".
fn describe_duration(comparison: &Comparison) -> Sentence {
    let sentence = Sentence::default().text("responds in ");
    sentence.append(describe_comparisons(comparison, " ms"))
}

/// Every comparison of a `len` or `duration_ms` object, joined by "and".
fn describe_comparisons(comparison: &Comparison, unit: &str) -> Sentence {
    let mut sentence = Sentence::default();
    for (position, (cmp, number)) in comparison.0.iter().enumerate() {
        if position > 0 {
            sentence = sentence.text(" and ");
        }
        sentence = sentence.append(describe_comparison(*cmp, number));
        if !unit.is_empty() {
            sentence = sentence.text(unit);
        }
    }
    sentence
}

/// "less than 5", "at most 5", "more than 5", "at least 5", "exactly 5".
fn describe_comparison(cmp: CmpOp, number: &Number) -> Sentence {
    let words = match cmp {
        CmpOp::Lt => "under ",
        CmpOp::Lte => "at most ",
        CmpOp::Gt => "more than ",
        CmpOp::Gte => "at least ",
        CmpOp::Equals => "exactly ",
    };
    Sentence::default().text(words).code(&number.to_string())
}

/// "an object with keys `id`, `email`", "an array; each element is …".
fn describe_schema(schema: &SchemaLite) -> Sentence {
    let mut sentence = Sentence::default().text(type_with_article(schema.ty));
    if !schema.required.is_empty() {
        let noun = if schema.required.len() == 1 {
            " with key "
        } else {
            " with keys "
        };
        sentence = append_list(sentence.text(noun), &schema.required);
    }
    if let Some(items) = &schema.items {
        sentence = sentence
            .text("; each element is ")
            .append(describe_schema(items));
    }
    sentence
}

/// "saves `$.token` as `{{token}}`", "saves header `Location` as …".
fn describe_capture(capture: &Capture) -> Sentence {
    let sentence = Sentence::default().text("saves ");
    let sentence = match &capture.source {
        CaptureSource::Body(path) => sentence.code(&path.source),
        CaptureSource::Header(name) => sentence.text("header ").code(name),
    };
    sentence
        .text(" as ")
        .code(&format!("{{{{{}}}}}", capture.name))
}

/// "a string", "an integer", "null".
fn type_with_article(json_type: JsonType) -> &'static str {
    match json_type {
        JsonType::String => "a string",
        JsonType::Number => "a number",
        JsonType::Integer => "an integer",
        JsonType::Boolean => "a boolean",
        JsonType::Null => "null",
        JsonType::Array => "an array",
        JsonType::Object => "an object",
    }
}

/// A JSON value as compact text, cut when long.
fn literal(value: &Value) -> String {
    compact(value, MAX_LITERAL)
}

/// Code spans joined with commas: "`a`, `b`, `c`".
fn append_list(mut sentence: Sentence, names: &[String]) -> Sentence {
    for (position, name) in names.iter().enumerate() {
        if position > 0 {
            sentence = sentence.text(", ");
        }
        sentence = sentence.code(name);
    }
    sentence
}

/// Code spans joined like a sentence: "`a`, `b` or `c`".
fn append_alternatives(mut sentence: Sentence, names: &[String], word: &str) -> Sentence {
    let last = names.len().saturating_sub(1);
    for (position, name) in names.iter().enumerate() {
        if position == last && position > 0 {
            sentence = sentence.text(&format!(" {word} "));
        } else if position > 0 {
            sentence = sentence.text(", ");
        }
        sentence = sentence.code(name);
    }
    sentence
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assert::parse_assert;
    use crate::diagnostic::Loc;
    use serde_json::json;

    fn checks(value: Value) -> Vec<String> {
        let mut diags = Vec::new();
        let assert = parse_assert(&value, &Loc::default(), &mut diags).expect("valid x-assert");
        describe_checks(&assert)
            .iter()
            .map(Sentence::to_text)
            .collect()
    }

    fn captures(value: Value) -> Vec<String> {
        let mut diags = Vec::new();
        let assert = parse_assert(&value, &Loc::default(), &mut diags).expect("valid x-assert");
        describe_captures(&assert)
            .iter()
            .map(Sentence::to_text)
            .collect()
    }

    #[test]
    fn status_forms() {
        assert_eq!(checks(json!({ "status": 201 })), ["returns `201`"]);
        assert_eq!(checks(json!({ "status": "2xx" })), ["returns `2xx`"]);
        assert_eq!(
            checks(json!({ "status": [200, 201, 204] })),
            ["returns `200`, `201` or `204`"]
        );
    }

    #[test]
    fn literal_and_templated_values() {
        assert_eq!(
            checks(json!({ "body": { "$.email": "ada@example.com", "$.id": "{{user_id}}" } })),
            [
                "`$.email` equals `\"ada@example.com\"`",
                "`$.id` equals `\"{{user_id}}\"`"
            ]
        );
    }

    #[test]
    fn every_operator() {
        let sentences = checks(json!({ "body": {
            "$.a": { "equals": { "x": 1 } },
            "$.b": { "exists": true },
            "$.c": { "exists": false },
            "$.d": { "absent": true },
            "$.e": { "type": "integer" },
            "$.f": { "contains": "ada" },
            "$.g": { "regex": "^usr_[0-9]+$" },
            "$.h": { "gte": 18, "lt": 130 },
            "$.i": { "len": 3 },
            "$.j": { "len": { "gte": 1 } },
            "$.k": { "one_of": ["admin", "member"] },
            "$.l": { "type": "array", "len": { "gt": 0, "lte": 10 } }
        } }));
        assert_eq!(
            sentences,
            [
                "`$.a` equals `{\"x\":1}`",
                "`$.b` is present",
                "`$.c` is absent",
                "`$.d` is absent",
                "`$.e` is an integer",
                "`$.f` contains `\"ada\"`",
                "`$.g` matches `/^usr_[0-9]+$/`",
                "`$.h` is at least `18` and is under `130`",
                "`$.i` has length `3`",
                "`$.j` has length at least `1`",
                "`$.k` is one of `\"admin\"` or `\"member\"`",
                "`$.l` is an array and has length more than `0` and at most `10`",
            ]
        );
    }

    #[test]
    fn headers_duration_and_schema() {
        let sentences = checks(json!({
            "headers": { "Content-Type": { "contains": "json" } },
            "duration_ms": { "lt": 500 },
            "schema_lite": {
                "type": "array",
                "items": { "type": "object", "required": ["id", "email"] }
            }
        }));
        assert_eq!(
            sentences,
            [
                "header `Content-Type` contains `\"json\"`",
                "responds in under `500` ms",
                "body is an array; each element is an object with keys `id`, `email`",
            ]
        );
    }

    #[test]
    fn capture_sentences() {
        assert_eq!(
            captures(json!({ "capture": { "token": "$.token", "loc": "header:Location" } })),
            [
                "saves `$.token` as `{{token}}`",
                "saves header `Location` as `{{loc}}`"
            ]
        );
    }

    #[test]
    fn html_is_escaped() {
        let sentence = Sentence::default().text("a <b> ").code("<script>");
        assert_eq!(
            sentence.to_html(),
            "a &lt;b&gt; <code>&lt;script&gt;</code>"
        );
    }
}
