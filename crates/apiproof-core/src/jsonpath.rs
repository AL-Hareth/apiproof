//! The JSONPath subset from docs/SPEC.md §9: the parser, and the evaluator
//! the runner uses to find values in a response body.

use std::fmt;

use serde_json::Value;

use crate::diagnostic::codes;

/// A parsed JSONPath. `source` is the text it was parsed from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonPath {
    pub source: String,
    pub segments: Vec<Segment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    /// `.key` or `['key']`
    Child(String),
    /// `[n]` or `[-n]`
    Index(i64),
    /// `[*]`
    Wildcard,
    /// `..key`
    Descendant(String),
}

impl fmt::Display for JsonPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.source)
    }
}

/// Why a path was rejected, with a diagnostic code and a fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonPathError {
    pub code: &'static str,
    pub message: String,
    /// Character offset of the problem in the path.
    pub offset: usize,
    pub hint: String,
}

const SUPPORTED: &str = "$, .key, ['key'], [n], [-n], [*], ..key";

impl JsonPath {
    pub fn parse(source: &str) -> Result<JsonPath, JsonPathError> {
        Parser {
            chars: source.chars().collect(),
            pos: 0,
            source,
        }
        .parse()
    }
}

impl JsonPath {
    /// Every value the path matches in `root`, in document order. An empty
    /// list means the path matched nothing.
    pub fn eval<'a>(&self, root: &'a Value) -> Vec<&'a Value> {
        let mut current = vec![root];
        for segment in &self.segments {
            let mut next = Vec::new();
            for value in current {
                apply_segment(segment, value, &mut next);
            }
            current = next;
        }
        current
    }
}

impl JsonPath {
    /// Replaces every value the path matches in `root` with `with`, and
    /// returns how many were replaced. Used to blank out volatile and
    /// redacted body fields before they are written.
    pub fn replace_all(&self, root: &mut Value, with: &Value) -> usize {
        replace_matches(&self.segments, root, with)
    }
}

/// Applies the first segment to `value`, then the rest to what it selects.
/// With no segments left, `value` itself is a match.
fn replace_matches(segments: &[Segment], value: &mut Value, with: &Value) -> usize {
    let (segment, rest) = match segments.split_first() {
        Some(split) => split,
        None => {
            *value = with.clone();
            return 1;
        }
    };
    match segment {
        Segment::Child(key) => match value.get_mut(key.as_str()) {
            Some(child) => replace_matches(rest, child, with),
            None => 0,
        },
        Segment::Index(index) => match array_element_mut(value, *index) {
            Some(element) => replace_matches(rest, element, with),
            None => 0,
        },
        Segment::Wildcard => replace_in_children(rest, value, with),
        Segment::Descendant(key) => replace_descendants(key, rest, value, with),
    }
}

/// `[*]`: applies `rest` to every array element or object value.
fn replace_in_children(rest: &[Segment], value: &mut Value, with: &Value) -> usize {
    let mut count = 0;
    match value {
        Value::Array(elements) => {
            for element in elements {
                count += replace_matches(rest, element, with);
            }
        }
        Value::Object(fields) => {
            for child in fields.values_mut() {
                count += replace_matches(rest, child, with);
            }
        }
        _ => {}
    }
    count
}

/// `..key`: applies `rest` to every member named `key`, at any depth.
fn replace_descendants(key: &str, rest: &[Segment], value: &mut Value, with: &Value) -> usize {
    let mut count = 0;
    match value {
        Value::Object(fields) => {
            for (name, child) in fields.iter_mut() {
                if name == key {
                    count += replace_matches(rest, child, with);
                }
                count += replace_descendants(key, rest, child, with);
            }
        }
        Value::Array(elements) => {
            for element in elements {
                count += replace_descendants(key, rest, element, with);
            }
        }
        _ => {}
    }
    count
}

/// The mutable counterpart of [`array_element`].
fn array_element_mut(value: &mut Value, index: i64) -> Option<&mut Value> {
    let elements = value.as_array_mut()?;
    let len = elements.len() as i64;
    let position = if index < 0 { len + index } else { index };
    if position < 0 {
        return None;
    }
    elements.get_mut(position as usize)
}

/// Adds what one segment selects from `value` to `out`.
fn apply_segment<'a>(segment: &Segment, value: &'a Value, out: &mut Vec<&'a Value>) {
    match segment {
        Segment::Child(key) => {
            if let Some(child) = value.get(key.as_str()) {
                out.push(child);
            }
        }
        Segment::Index(index) => {
            if let Some(element) = array_element(value, *index) {
                out.push(element);
            }
        }
        Segment::Wildcard => match value {
            Value::Array(elements) => out.extend(elements),
            Value::Object(fields) => out.extend(fields.values()),
            _ => {}
        },
        Segment::Descendant(key) => collect_descendants(key, value, out),
    }
}

/// `[n]` counts from the start, `[-n]` from the end.
fn array_element(value: &Value, index: i64) -> Option<&Value> {
    let elements = value.as_array()?;
    let len = elements.len() as i64;
    let position = if index < 0 { len + index } else { index };
    if position < 0 {
        return None;
    }
    elements.get(position as usize)
}

/// `..key`: every member named `key` at any depth, parents before children.
fn collect_descendants<'a>(key: &str, value: &'a Value, out: &mut Vec<&'a Value>) {
    match value {
        Value::Object(fields) => {
            for (name, child) in fields {
                if name == key {
                    out.push(child);
                }
                collect_descendants(key, child, out);
            }
        }
        Value::Array(elements) => {
            for element in elements {
                collect_descendants(key, element, out);
            }
        }
        _ => {}
    }
}

/// The syntax JSONPath supports, for `expected` fields in diagnostics.
pub fn supported_syntax() -> &'static str {
    SUPPORTED
}

struct Parser<'a> {
    chars: Vec<char>,
    pos: usize,
    source: &'a str,
}

fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.chars.get(self.pos + n).copied()
    }

    fn err(&self, code: &'static str, message: String, hint: String) -> JsonPathError {
        JsonPathError {
            code,
            message,
            offset: self.pos,
            hint,
        }
    }

    fn syntax(&self, what: &str) -> JsonPathError {
        let near: String = self.chars[self.pos.min(self.chars.len())..]
            .iter()
            .collect();
        let message = if near.is_empty() {
            format!("JSONPath `{}` {what} at the end", self.source)
        } else {
            format!("JSONPath `{}` {what} at `{near}`", self.source)
        };
        self.err(
            codes::JSONPATH_SYNTAX,
            message,
            format!("supported syntax: {SUPPORTED}"),
        )
    }

    fn parse(mut self) -> Result<JsonPath, JsonPathError> {
        if self.peek() != Some('$') {
            let hint = if self.source.is_empty() {
                "use `$` for the whole body, or `$.field` for a member".to_string()
            } else if self.source.starts_with('.') || self.source.starts_with('[') {
                format!("write `${}`", self.source)
            } else {
                format!("write `$.{}`", self.source)
            };
            return Err(self.err(
                codes::JSONPATH_MISSING_ROOT,
                format!("JSONPath `{}` doesn't start with `$`", self.source),
                hint,
            ));
        }
        self.pos += 1;
        let mut segments = Vec::new();
        while let Some(c) = self.peek() {
            match c {
                '.' if self.peek_at(1) == Some('.') => {
                    self.pos += 2;
                    let key = self.key()?;
                    if key.is_empty() {
                        return Err(self.syntax("needs a key after `..`"));
                    }
                    segments.push(Segment::Descendant(key));
                }
                '.' => {
                    self.pos += 1;
                    if self.peek() == Some('*') {
                        return Err(self.err(
                            codes::JSONPATH_SYNTAX,
                            format!("JSONPath `{}` uses `.*`", self.source),
                            "use `[*]` for every element".to_string(),
                        ));
                    }
                    let key = self.key()?;
                    if key.is_empty() {
                        return Err(self.syntax("needs a key after `.`"));
                    }
                    segments.push(Segment::Child(key));
                }
                '[' => segments.push(self.bracket()?),
                _ => return Err(self.syntax("has unexpected text")),
            }
        }
        Ok(JsonPath {
            source: self.source.to_string(),
            segments,
        })
    }

    /// Reads `[A-Za-z0-9_-]*` and rejects function calls such as `length()`.
    fn key(&mut self) -> Result<String, JsonPathError> {
        let start = self.pos;
        while self.peek().is_some_and(is_key_char) {
            self.pos += 1;
        }
        let key: String = self.chars[start..self.pos].iter().collect();
        if self.peek() == Some('(') {
            self.pos = start;
            return Err(self.err(
                codes::JSONPATH_FUNCTION_UNSUPPORTED,
                format!("JSONPath functions aren't supported (`{key}()`)"),
                "use the `len` operator to check a length".to_string(),
            ));
        }
        if let Some(c) = self.peek()
            && c != '.'
            && c != '['
        {
            return Err(self.err(
                codes::JSONPATH_SYNTAX,
                format!(
                    "JSONPath `{}` has character `{c}` that isn't allowed in `.key`",
                    self.source
                ),
                format!(
                    "use bracket notation for this key: `['{key}{}']`",
                    self.chars[self.pos..]
                        .iter()
                        .take_while(|c| **c != '.' && **c != '[')
                        .collect::<String>()
                ),
            ));
        }
        Ok(key)
    }

    fn bracket(&mut self) -> Result<Segment, JsonPathError> {
        let open = self.pos;
        self.pos += 1; // [
        match self.peek() {
            Some('?') => {
                self.pos = open;
                Err(self.err(
                    codes::JSONPATH_FILTER_UNSUPPORTED,
                    format!("JSONPath filters aren't supported (`{}`)", self.source),
                    "match the whole array with `[*]` and check it with a matcher such as `contains`, or address one element with `[n]`".to_string(),
                ))
            }
            Some('(') => {
                self.pos = open;
                Err(self.err(
                    codes::JSONPATH_FILTER_UNSUPPORTED,
                    format!(
                        "JSONPath script expressions aren't supported (`{}`)",
                        self.source
                    ),
                    "address the element with `[n]` or `[-n]`".to_string(),
                ))
            }
            Some('*') => {
                self.pos += 1;
                self.close()?;
                Ok(Segment::Wildcard)
            }
            Some('\'') => {
                let key = self.quoted()?;
                if self.peek() == Some(',') {
                    self.pos = open;
                    return Err(self.union());
                }
                self.close()?;
                Ok(Segment::Child(key))
            }
            Some('"') => Err(self.err(
                codes::JSONPATH_SYNTAX,
                format!("JSONPath `{}` uses double quotes in brackets", self.source),
                "use single quotes: `['key']`".to_string(),
            )),
            Some(':') => {
                self.pos = open;
                Err(self.slice())
            }
            Some(c) if c == '-' || c.is_ascii_digit() => {
                let start = self.pos;
                if c == '-' {
                    self.pos += 1;
                }
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.pos += 1;
                }
                let text: String = self.chars[start..self.pos].iter().collect();
                match self.peek() {
                    Some(':') => {
                        self.pos = open;
                        return Err(self.slice());
                    }
                    Some(',') => {
                        self.pos = open;
                        return Err(self.union());
                    }
                    _ => {}
                }
                let n: i64 = text
                    .parse()
                    .map_err(|_| self.syntax("has an invalid index"))?;
                self.close()?;
                Ok(Segment::Index(n))
            }
            _ => Err(self.syntax("has an invalid bracket")),
        }
    }

    fn slice(&self) -> JsonPathError {
        self.err(
            codes::JSONPATH_SLICE_UNSUPPORTED,
            format!("JSONPath slices aren't supported (`{}`)", self.source),
            "address elements one at a time with `[n]`, or all of them with `[*]`".to_string(),
        )
    }

    fn union(&self) -> JsonPathError {
        self.err(
            codes::JSONPATH_UNION_UNSUPPORTED,
            format!("JSONPath unions aren't supported (`{}`)", self.source),
            "write one `x-assert.body` entry per path".to_string(),
        )
    }

    fn close(&mut self) -> Result<(), JsonPathError> {
        if self.peek() == Some(']') {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.syntax("is missing `]`"))
        }
    }

    /// Reads `'...'` with `\'` and `\\` escapes.
    fn quoted(&mut self) -> Result<String, JsonPathError> {
        self.pos += 1; // '
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return Err(self.syntax("is missing a closing `'`")),
                Some('\'') => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some('\\') => match self.peek_at(1) {
                    Some(c @ ('\'' | '\\')) => {
                        out.push(c);
                        self.pos += 2;
                    }
                    _ => {
                        return Err(self.err(
                            codes::JSONPATH_SYNTAX,
                            format!("JSONPath `{}` has an unknown escape", self.source),
                            "only `\\'` and `\\\\` are escapes inside `['...']`".to_string(),
                        ));
                    }
                },
                Some(c) => {
                    out.push(c);
                    self.pos += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Segment::*;

    fn ok(s: &str) -> Vec<Segment> {
        JsonPath::parse(s)
            .unwrap_or_else(|e| panic!("{s}: {e:?}"))
            .segments
    }

    fn code(s: &str) -> &'static str {
        JsonPath::parse(s).expect_err(s).code
    }

    #[test]
    fn valid_paths() {
        assert_eq!(ok("$"), vec![]);
        assert_eq!(
            ok("$.user.email"),
            vec![Child("user".into()), Child("email".into())]
        );
        assert_eq!(ok("$['content-type']"), vec![Child("content-type".into())]);
        assert_eq!(ok(r"$['it\'s']"), vec![Child("it's".into())]);
        assert_eq!(ok("$.items[0]"), vec![Child("items".into()), Index(0)]);
        assert_eq!(ok("$.items[-1]"), vec![Child("items".into()), Index(-1)]);
        assert_eq!(
            ok("$.items[*].id"),
            vec![Child("items".into()), Wildcard, Child("id".into())]
        );
        assert_eq!(ok("$..id"), vec![Descendant("id".into())]);
        assert_eq!(ok("$.a_b-c9"), vec![Child("a_b-c9".into())]);
    }

    #[test]
    fn rejected_paths() {
        assert_eq!(code("status"), codes::JSONPATH_MISSING_ROOT);
        assert_eq!(code(""), codes::JSONPATH_MISSING_ROOT);
        assert_eq!(code("$.items[?(@.id)]"), codes::JSONPATH_FILTER_UNSUPPORTED);
        assert_eq!(code("$.items[1:3]"), codes::JSONPATH_SLICE_UNSUPPORTED);
        assert_eq!(code("$.items[:3]"), codes::JSONPATH_SLICE_UNSUPPORTED);
        assert_eq!(code("$.items[0,1]"), codes::JSONPATH_UNION_UNSUPPORTED);
        assert_eq!(code("$['a','b']"), codes::JSONPATH_UNION_UNSUPPORTED);
        assert_eq!(
            code("$.items.length()"),
            codes::JSONPATH_FUNCTION_UNSUPPORTED
        );
        assert_eq!(code("$."), codes::JSONPATH_SYNTAX);
        assert_eq!(code("$.items[0"), codes::JSONPATH_SYNTAX);
        assert_eq!(code("$.a b"), codes::JSONPATH_SYNTAX);
        assert_eq!(code("$.*"), codes::JSONPATH_SYNTAX);
        assert_eq!(code("$[\"a\"]"), codes::JSONPATH_SYNTAX);
        assert_eq!(code("$['a"), codes::JSONPATH_SYNTAX);
    }

    /// The example document from SPEC.md §9.
    fn spec_document() -> Value {
        serde_json::json!({
            "items": [ { "id": "a", "tags": ["x"] }, { "id": "b", "tags": [] } ],
            "total": 2
        })
    }

    fn eval(path: &str, root: &Value) -> Vec<Value> {
        let path = JsonPath::parse(path).unwrap();
        path.eval(root).into_iter().cloned().collect()
    }

    #[test]
    fn eval_spec_examples() {
        let doc = spec_document();
        assert_eq!(eval("$.items[*].id", &doc), ["a", "b"]);
        assert_eq!(eval("$.items[-1].tags", &doc), [serde_json::json!([])]);
        assert_eq!(eval("$..id", &doc), ["a", "b"]);
        assert!(eval("$.missing", &doc).is_empty());
    }

    #[test]
    fn eval_each_segment() {
        let doc = spec_document();
        assert_eq!(eval("$", &doc), std::slice::from_ref(&doc));
        assert_eq!(eval("$.total", &doc), [2]);
        assert_eq!(eval("$['total']", &doc), [2]);
        assert_eq!(eval("$.items[0].id", &doc), ["a"]);
        assert_eq!(eval("$.items[0].tags[0]", &doc), ["x"]);
        assert!(eval("$.items[2]", &doc).is_empty());
        assert!(eval("$.items[-3]", &doc).is_empty());
        assert!(eval("$.total[0]", &doc).is_empty());
        assert!(eval("$.total.id", &doc).is_empty());
    }

    #[test]
    fn wildcard_over_object_values() {
        let doc = serde_json::json!({"a": 1, "b": {"c": 2}});
        assert_eq!(
            eval("$[*]", &doc),
            [serde_json::json!(1), serde_json::json!({"c": 2})]
        );
        assert!(eval("$.a[*]", &doc).is_empty());
    }

    #[test]
    fn descendant_includes_nested_matches_in_document_order() {
        let doc = serde_json::json!({"id": 1, "child": {"id": 2, "list": [{"id": 3}]}});
        assert_eq!(eval("$..id", &doc), [1, 2, 3]);
        assert_eq!(eval("$.child..id", &doc), [2, 3]);
    }

    #[test]
    fn null_values_count_as_matches() {
        let doc = serde_json::json!({"bio": null});
        assert_eq!(eval("$.bio", &doc), [Value::Null]);
    }

    #[test]
    fn missing_root_hint_suggests_a_fix() {
        let e = JsonPath::parse("status").unwrap_err();
        assert_eq!(e.hint, "write `$.status`");
    }

    fn replaced(path: &str, mut value: Value) -> (Value, usize) {
        let count = JsonPath::parse(path)
            .unwrap()
            .replace_all(&mut value, &Value::from("<x>"));
        (value, count)
    }

    #[test]
    fn replace_all_handles_every_segment() {
        let doc = serde_json::json!({
            "id": 1,
            "items": [{ "id": 2, "at": "t1" }, { "id": 3, "at": "t2" }],
            "meta": { "id": 4 }
        });
        let (value, count) = replaced("$.id", doc.clone());
        assert_eq!((value["id"].clone(), count), (Value::from("<x>"), 1));
        let (value, count) = replaced("$.items[*].at", doc.clone());
        assert_eq!(count, 2);
        assert_eq!(value["items"][1]["at"], "<x>");
        let (value, count) = replaced("$.items[-1].id", doc.clone());
        assert_eq!(
            (value["items"][1]["id"].clone(), count),
            (Value::from("<x>"), 1)
        );
        let (value, count) = replaced("$..id", doc.clone());
        assert_eq!(count, 4);
        assert_eq!(value["meta"]["id"], "<x>");
        let (value, count) = replaced("$.missing", doc.clone());
        assert_eq!((value, count), (doc, 0));
    }
}
