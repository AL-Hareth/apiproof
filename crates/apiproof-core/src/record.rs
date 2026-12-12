//! `run --record` (docs/SPEC.md §4, §14.5): writes saved examples and
//! `x-meta` into the stored collection tree, in place.
//!
//! Recording must not churn git. So an example is only touched when its
//! content changed, `x-meta` only changes when a result flips or an example
//! changes, and volatile values (IDs, timestamps) are replaced with
//! `"<volatile>"` before comparing. Everything goes through the
//! [`Redactor`] first, so nothing secret reaches the tree.

use serde::Serialize;
use serde_json::{Map, Value};

use crate::check::Response;
use crate::execute::Exchange;
use crate::json::to_canonical_string;
use crate::model::{RequestItem, Volatile};
use crate::redact::Redactor;
use crate::report::{ItemResult, Outcome};

/// The replacement for every volatile value.
pub const VOLATILE: &str = "<volatile>";

/// Response headers that change on every request and are never recorded.
const SKIPPED_HEADERS: &[&str] = &[
    "date",
    "content-length",
    "connection",
    "keep-alive",
    "transfer-encoding",
];

/// Example keys apiproof generates; any other key on an existing example
/// (such as `id` or `cookie`) is left alone.
const GENERATED_KEYS: &[&str] = &[
    "originalRequest",
    "status",
    "code",
    "header",
    "body",
    "_postman_previewlanguage",
];

/// What recording did to an item's saved example.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExampleChange {
    Added,
    Updated,
    Unchanged,
}

/// Everything recording needs about the run.
pub struct RecordInput<'a> {
    /// The selected items, in the same order as `results`.
    pub items: &'a [RequestItem],
    pub results: &'a [ItemResult],
    pub exchanges: &'a [Exchange],
    pub redactor: &'a Redactor,
    pub env: &'a str,
    /// The run's time, already formatted (RFC 3339).
    pub now: &'a str,
}

/// Records every passing item's example and updates `x-meta` on items and
/// the root. Returns one entry per result: the example change for passing
/// items, `None` for the rest.
pub fn record_run(tree: &mut Value, input: &RecordInput<'_>) -> Vec<Option<ExampleChange>> {
    let mut changes = Vec::new();
    for (item, result) in input.items.iter().zip(input.results) {
        let item_value = match item_object_mut(tree, &item.index) {
            Some(item_value) => item_value,
            None => {
                changes.push(None);
                continue;
            }
        };
        changes.push(record_item(item_value, item, result, input));
    }
    update_root_meta(tree, input.env);
    changes
}

/// Records one item according to its outcome.
fn record_item(
    item_value: &mut Map<String, Value>,
    item: &RequestItem,
    result: &ItemResult,
    input: &RecordInput<'_>,
) -> Option<ExampleChange> {
    match result.outcome {
        Outcome::Passed => {
            let exchange = find_exchange(input.exchanges, &item.index)?;
            let request = item_value.get("request").cloned().unwrap_or(Value::Null);
            let example = build_example(
                &request,
                &exchange.response,
                input.redactor,
                &item.x_volatile,
            );
            let change = record_example(item_value, example);
            update_item_meta(item_value, true, change, input.now);
            Some(change)
        }
        // Only a failure with a response says something about the API. An
        // item that wasn't sent (say, its capture failed upstream) is like a
        // network error or an item that didn't run: x-meta stays as it was.
        Outcome::Failed if result.status.is_some() => {
            update_item_meta(item_value, false, ExampleChange::Unchanged, input.now);
            None
        }
        Outcome::Failed | Outcome::NetworkError | Outcome::NotRun => None,
    }
}

fn find_exchange<'a>(exchanges: &'a [Exchange], index: &[usize]) -> Option<&'a Exchange> {
    exchanges
        .iter()
        .find(|exchange| exchange.item_index == index)
}

/// The item object at an index path through the nested `item` arrays.
pub(crate) fn item_object_mut<'a>(
    tree: &'a mut Value,
    index: &[usize],
) -> Option<&'a mut Map<String, Value>> {
    let mut current = tree;
    for position in index {
        current = current.get_mut("item")?.get_mut(*position)?;
    }
    current.as_object_mut()
}

// ---------------------------------------------------------------------------
// building an example
// ---------------------------------------------------------------------------

/// A saved example for one response, with keys in SPEC §2.1 order.
/// `request` is the item's stored (still templated) request, so the example
/// doesn't change when `base_url` or a token does.
pub fn build_example(
    request: &Value,
    response: &Response,
    redactor: &Redactor,
    volatile: &[Volatile],
) -> Map<String, Value> {
    let reason = reason_phrase(response.status);
    let mut original_request = request.clone();
    redactor.mask_value(&mut original_request);
    let (body, language) = recorded_body(response, redactor, volatile);
    let mut example = Map::new();
    example.insert(
        "name".into(),
        Value::from(example_name(response.status, reason)),
    );
    example.insert("originalRequest".into(), original_request);
    example.insert("status".into(), Value::from(reason));
    example.insert("code".into(), Value::from(response.status));
    example.insert(
        "header".into(),
        recorded_headers(&response.headers, redactor, volatile),
    );
    if let Some(body) = body {
        example.insert("body".into(), Value::from(body));
    }
    example.insert("_postman_previewlanguage".into(), Value::from(language));
    example
}

/// The status's reason phrase, such as `Created`; empty for unknown codes.
fn reason_phrase(status: u16) -> &'static str {
    match reqwest::StatusCode::from_u16(status) {
        Ok(code) => code.canonical_reason().unwrap_or(""),
        Err(_) => "",
    }
}

/// `201 Created`, or just `599` when the code has no reason phrase.
fn example_name(status: u16, reason: &str) -> String {
    if reason.is_empty() {
        status.to_string()
    } else {
        format!("{status} {reason}")
    }
}

/// Response headers in received order, minus [`SKIPPED_HEADERS`], with
/// sensitive values redacted, volatile ones replaced and the rest masked.
fn recorded_headers(
    headers: &[(String, String)],
    redactor: &Redactor,
    volatile: &[Volatile],
) -> Value {
    let mut recorded = Vec::new();
    for (name, value) in headers {
        let lower = name.to_ascii_lowercase();
        if SKIPPED_HEADERS.contains(&lower.as_str()) {
            continue;
        }
        let value = if redactor.is_redacted_header(name) {
            crate::redact::REDACTED.to_string()
        } else if is_volatile_header(name, volatile) {
            VOLATILE.to_string()
        } else {
            redactor.mask_text(value)
        };
        let mut entry = Map::new();
        entry.insert("key".into(), Value::from(name.as_str()));
        entry.insert("value".into(), Value::from(value));
        recorded.push(Value::Object(entry));
    }
    Value::Array(recorded)
}

fn is_volatile_header(name: &str, volatile: &[Volatile]) -> bool {
    volatile.iter().any(|entry| match entry {
        Volatile::Header(header) => header.eq_ignore_ascii_case(name),
        Volatile::Body(_) => false,
    })
}

/// The body as stored in the example, and its preview language. JSON is
/// redacted, made stable and masked, then written in canonical form. Other
/// UTF-8 text is masked. A body that isn't UTF-8 isn't recorded.
fn recorded_body(
    response: &Response,
    redactor: &Redactor,
    volatile: &[Volatile],
) -> (Option<String>, &'static str) {
    let content_type = header_value(&response.headers, "content-type").unwrap_or_default();
    let text = match std::str::from_utf8(&response.body) {
        Ok(text) => text,
        Err(_) => return (None, text_language(&content_type)),
    };
    let mut json = match parse_json_body(text, &content_type) {
        Some(json) => json,
        None => return (Some(redactor.mask_text(text)), text_language(&content_type)),
    };
    redactor.redact_body(&mut json);
    replace_volatile_paths(&mut json, volatile);
    redactor.mask_value(&mut json);
    let mut canonical = to_canonical_string(&json);
    canonical.pop(); // the trailing newline belongs to files, not to a string field
    (Some(canonical), "json")
}

/// The body as JSON when the content type says so, or when it is an object
/// or array with no content type saying otherwise.
fn parse_json_body(text: &str, content_type: &str) -> Option<Value> {
    let value = crate::json::parse(text).ok()?;
    let says_json = content_type.contains("json");
    let looks_structured = content_type.is_empty() && (value.is_object() || value.is_array());
    if says_json || looks_structured {
        Some(value)
    } else {
        None
    }
}

fn replace_volatile_paths(json: &mut Value, volatile: &[Volatile]) {
    let replacement = Value::from(VOLATILE);
    for entry in volatile {
        if let Volatile::Body(path) = entry {
            path.replace_all(json, &replacement);
        }
    }
}

/// Postman's preview language for a non-JSON body.
fn text_language(content_type: &str) -> &'static str {
    if content_type.contains("html") {
        "html"
    } else if content_type.contains("xml") {
        "xml"
    } else {
        "text"
    }
}

/// The first value of a header, lower-cased, matched case-insensitively.
fn header_value(headers: &[(String, String)], name: &str) -> Option<String> {
    let found = headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name));
    found.map(|(_, value)| value.to_ascii_lowercase())
}

// ---------------------------------------------------------------------------
// writing an example into the item
// ---------------------------------------------------------------------------

/// Adds `example` to the item's `response` list, or updates the first
/// saved example with the same `code`. An existing example keeps its
/// `name`, its key order and any keys apiproof doesn't generate.
pub fn record_example(item: &mut Map<String, Value>, example: Map<String, Value>) -> ExampleChange {
    let responses = item
        .entry("response")
        .or_insert_with(|| Value::Array(Vec::new()));
    let responses = match responses.as_array_mut() {
        Some(responses) => responses,
        // Lint rejects a non-array `response`, so this can't happen in a run.
        None => return ExampleChange::Unchanged,
    };
    let code = example.get("code").and_then(Value::as_u64);
    let existing = responses
        .iter_mut()
        .find(|saved| saved.get("code").and_then(Value::as_u64) == code);
    let existing = match existing.and_then(Value::as_object_mut) {
        Some(existing) => existing,
        None => {
            responses.push(Value::Object(example));
            return ExampleChange::Added;
        }
    };
    if same_content(existing, &example) {
        return ExampleChange::Unchanged;
    }
    for key in GENERATED_KEYS {
        match example.get(*key) {
            Some(value) => {
                existing.insert(key.to_string(), value.clone());
            }
            None => {
                existing.shift_remove(*key);
            }
        }
    }
    ExampleChange::Updated
}

/// Whether every generated key has the same value in both examples.
fn same_content(existing: &Map<String, Value>, example: &Map<String, Value>) -> bool {
    GENERATED_KEYS
        .iter()
        .all(|key| existing.get(*key) == example.get(*key))
}

// ---------------------------------------------------------------------------
// x-meta
// ---------------------------------------------------------------------------

/// Updates an item's `x-meta` (SPEC §4.2). A pass sets `result` to
/// `"pass"`, and sets `last_verified` to `now` only when it was missing, the
/// example changed, or the item was failing before. A failure sets `result`
/// to `"fail"` and keeps `last_verified`.
pub fn update_item_meta(
    item: &mut Map<String, Value>,
    passed: bool,
    change: ExampleChange,
    now: &str,
) {
    let meta = object_entry(item, "x-meta");
    if !passed {
        meta.insert("result".into(), Value::from("fail"));
        return;
    }
    let was_passing = meta.get("result").and_then(Value::as_str) == Some("pass");
    let has_date = meta.contains_key("last_verified");
    if !has_date || !was_passing || change != ExampleChange::Unchanged {
        meta.insert("last_verified".into(), Value::from(now));
    }
    meta.insert("result".into(), Value::from("pass"));
}

/// Updates the root `x-meta`: the environment last recorded against, and
/// pass/fail counts over every item's `x-meta.result`, so the counts don't
/// depend on which items this run selected.
pub fn update_root_meta(tree: &mut Value, env: &str) {
    let mut counts = ResultCounts::default();
    count_results(tree, &mut counts);
    let root = match tree.as_object_mut() {
        Some(root) => root,
        None => return,
    };
    let meta = object_entry(root, "x-meta");
    meta.insert("env".into(), Value::from(env));
    meta.insert("passed".into(), Value::from(counts.passed));
    meta.insert("failed".into(), Value::from(counts.failed));
}

#[derive(Debug, Default)]
struct ResultCounts {
    passed: u64,
    failed: u64,
}

/// Counts `x-meta.result` over every request item under `node`.
fn count_results(node: &Value, counts: &mut ResultCounts) {
    let items = match node.get("item").and_then(Value::as_array) {
        Some(items) => items,
        None => return,
    };
    for item in items {
        let result = item.pointer("/x-meta/result").and_then(Value::as_str);
        match result {
            Some("pass") => counts.passed += 1,
            Some("fail") => counts.failed += 1,
            _ => {}
        }
        count_results(item, counts);
    }
}

/// The object under `key`, created (appended) if missing. A non-object
/// value there is replaced, because only apiproof writes `x-meta`.
fn object_entry<'a>(object: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let entry = object
        .entry(key)
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    entry.as_object_mut().expect("just made an object")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Redaction;
    use crate::jsonpath::JsonPath;
    use serde_json::json;

    fn response(status: u16, headers: &[(&str, &str)], body: &str) -> Response {
        Response {
            status,
            headers: headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
            body: body.as_bytes().to_vec(),
            duration_ms: 3,
        }
    }

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn builds_an_example_in_spec_order() {
        let created = response(
            201,
            &[
                ("content-type", "application/json"),
                ("date", "Fri, 04 Dec 2026 10:00:00 GMT"),
                ("location", "/users/usr_7"),
                ("set-cookie", "s=1"),
            ],
            r#"{"id":"usr_7","name":"Ada","token":"t-1"}"#,
        );
        let volatile = vec![
            Volatile::Body(JsonPath::parse("$.id").unwrap()),
            Volatile::Header("Location".into()),
        ];
        let mut redactor = Redactor::new(&Redaction::default());
        redactor.add_secret("t-1");
        let request = json!({ "method": "POST", "url": "{{base_url}}/users" });
        let example = build_example(&request, &created, &redactor, &volatile);
        let keys: Vec<&String> = example.keys().collect();
        assert_eq!(
            keys,
            [
                "name",
                "originalRequest",
                "status",
                "code",
                "header",
                "body",
                "_postman_previewlanguage"
            ]
        );
        assert_eq!(example["name"], "201 Created");
        assert_eq!(example["originalRequest"], request);
        assert_eq!(
            example["header"],
            json!([
                { "key": "content-type", "value": "application/json" },
                { "key": "location", "value": "<volatile>" },
                { "key": "set-cookie", "value": "<redacted>" }
            ])
        );
        assert_eq!(
            example["body"],
            "{\n  \"id\": \"<volatile>\",\n  \"name\": \"Ada\",\n  \"token\": \"<redacted>\"\n}"
        );
        assert_eq!(example["_postman_previewlanguage"], "json");
    }

    #[test]
    fn records_text_and_empty_bodies() {
        let redactor = Redactor::new(&Redaction::default());
        let html = build_example(
            &Value::Null,
            &response(200, &[("Content-Type", "text/html")], "<p>hi</p>"),
            &redactor,
            &[],
        );
        assert_eq!(
            (
                html["body"].clone(),
                html["_postman_previewlanguage"].clone()
            ),
            (json!("<p>hi</p>"), json!("html"))
        );
        let empty = build_example(&Value::Null, &response(204, &[], ""), &redactor, &[]);
        assert_eq!(
            (empty["body"].clone(), empty["name"].clone()),
            (json!(""), json!("204 No Content"))
        );
    }

    #[test]
    fn adds_then_leaves_an_unchanged_example_alone() {
        let redactor = Redactor::new(&Redaction::default());
        let example = build_example(
            &Value::Null,
            &response(200, &[], "{\"a\":1}"),
            &redactor,
            &[],
        );
        let mut item = object(json!({ "name": "x", "request": "u" }));
        assert_eq!(
            record_example(&mut item, example.clone()),
            ExampleChange::Added
        );
        let before = item.clone();
        assert_eq!(record_example(&mut item, example), ExampleChange::Unchanged);
        assert_eq!(item, before);
    }

    #[test]
    fn updates_in_place_keeping_name_and_unknown_keys() {
        let redactor = Redactor::new(&Redaction::default());
        let mut item = object(json!({
            "name": "x",
            "request": "u",
            "response": [
                { "id": "keep", "name": "My name", "code": 200, "body": "old", "cookie": [] },
                { "name": "404", "code": 404 }
            ]
        }));
        let example = build_example(
            &Value::Null,
            &response(200, &[], "{\"a\":2}"),
            &redactor,
            &[],
        );
        assert_eq!(record_example(&mut item, example), ExampleChange::Updated);
        let saved = item["response"][0].as_object().unwrap();
        let keys: Vec<&String> = saved.keys().collect();
        assert_eq!(
            keys,
            [
                "id",
                "name",
                "code",
                "body",
                "cookie",
                "originalRequest",
                "status",
                "header",
                "_postman_previewlanguage"
            ]
        );
        assert_eq!(saved["name"], "My name");
        assert_eq!(saved["body"], "{\n  \"a\": 2\n}");
        assert_eq!(item["response"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn item_meta_changes_only_on_real_changes() {
        let mut item = object(json!({ "name": "x" }));
        update_item_meta(&mut item, true, ExampleChange::Added, "T1");
        assert_eq!(
            item["x-meta"],
            json!({ "last_verified": "T1", "result": "pass" })
        );
        update_item_meta(&mut item, true, ExampleChange::Unchanged, "T2");
        assert_eq!(item["x-meta"]["last_verified"], "T1");
        update_item_meta(&mut item, true, ExampleChange::Updated, "T3");
        assert_eq!(item["x-meta"]["last_verified"], "T3");
        update_item_meta(&mut item, false, ExampleChange::Unchanged, "T4");
        assert_eq!(
            item["x-meta"],
            json!({ "last_verified": "T3", "result": "fail" })
        );
        update_item_meta(&mut item, true, ExampleChange::Unchanged, "T5");
        assert_eq!(
            item["x-meta"],
            json!({ "last_verified": "T5", "result": "pass" })
        );
    }

    #[test]
    fn root_meta_counts_every_item() {
        let mut tree = json!({
            "info": { "name": "t" },
            "item": [
                { "name": "a", "x-meta": { "result": "pass" } },
                { "name": "f", "item": [
                    { "name": "b", "x-meta": { "result": "fail" } },
                    { "name": "c", "x-meta": { "result": "pass" } },
                    { "name": "d" }
                ] }
            ]
        });
        update_root_meta(&mut tree, "local");
        assert_eq!(
            tree["x-meta"],
            json!({ "env": "local", "passed": 2, "failed": 1 })
        );
    }
}
