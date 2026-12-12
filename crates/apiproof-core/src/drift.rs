//! `apiproof diff` (docs/SPEC.md §18.1): compares the responses in a run
//! log with the examples recorded in the collection, so docs that no longer
//! match the API are noticed.
//!
//! The comparison is about shape, not values: a status code the item has
//! no example for, body fields that appeared or disappeared, and fields
//! whose JSON type changed. Values change all the time (IDs, counts,
//! timestamps), so they aren't compared.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::diagnostic::{Diagnostic, codes, spec};
use crate::lint::{display_path, load_project_without_secrets, resolve_project_dir};
use crate::model::{Collection, RequestItem, SavedResponse, Volatile};
use crate::runlog::newest_log;
use crate::runner::item_loc;

/// The string `run --record` writes for an `x-volatile` value.
const VOLATILE: &str = "<volatile>";

/// What `apiproof diff --format json` prints. Field order is output order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DriftReport {
    /// The run log compared against, with `/` separators.
    pub log: String,
    /// Items whose logged response was compared with a recorded example.
    pub compared: usize,
    /// Items with a logged response but no recorded example, by item path.
    pub undocumented: Vec<String>,
    /// Items with no response in the log (not run, not sent, network
    /// error), by item path.
    pub not_in_log: Vec<String>,
    /// One `drift.*` diagnostic per difference, in document order.
    pub drift: Vec<Diagnostic>,
    /// Lint warnings for the project (never fatal).
    pub warnings: Vec<Diagnostic>,
}

/// Lints the project at `path` (without secrets files) and compares its
/// recorded examples with `log`, or with the newest log in `runs/`.
pub fn project_drift(path: &Path, log: Option<&Path>) -> Result<DriftReport, Vec<Diagnostic>> {
    let project_dir = match resolve_project_dir(path) {
        Ok(dir) => dir,
        Err(diagnostic) => return Err(vec![*diagnostic]),
    };
    let loaded = match load_project_without_secrets(&project_dir) {
        Ok(loaded) => loaded,
        Err(report) => return Err(report.diagnostics),
    };
    let log_path = match chosen_log(&project_dir, log) {
        Ok(log_path) => log_path,
        Err(diagnostic) => return Err(vec![*diagnostic]),
    };
    let log_value = match read_log(&log_path) {
        Ok(log_value) => log_value,
        Err(diagnostic) => return Err(vec![*diagnostic]),
    };
    let mut report = drift(&loaded.model, &log_value);
    report.log = display_path(&log_path);
    report.warnings = loaded.warnings;
    Ok(report)
}

/// The log to compare: the one given, or the newest in `runs/`.
fn chosen_log(project_dir: &Path, log: Option<&Path>) -> Result<PathBuf, Box<Diagnostic>> {
    if let Some(log) = log {
        return Ok(log.to_path_buf());
    }
    match newest_log(project_dir) {
        Some(log_path) => Ok(log_path),
        None => Err(Box::new(no_run_log_error(project_dir))),
    }
}

fn no_run_log_error(project_dir: &Path) -> Diagnostic {
    let runs = display_path(&project_dir.join("runs"));
    Diagnostic::error(
        codes::DIFF_NO_RUN_LOG,
        format!("there's no run log in {runs} to compare"),
    )
    .file(runs)
    .expected("a log written by `apiproof run`")
    .hint("run `apiproof run` first, or pass --log FILE")
    .spec(spec::DRIFT)
}

/// Reads and parses a run log.
fn read_log(path: &Path) -> Result<Value, Box<Diagnostic>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => return Err(Box::new(log_read_error(path, &error.to_string()))),
    };
    match serde_json::from_str(&text) {
        Ok(value) => Ok(value),
        Err(error) => Err(Box::new(log_read_error(path, &error.to_string()))),
    }
}

fn log_read_error(path: &Path, problem: &str) -> Diagnostic {
    let file = display_path(path);
    Diagnostic::error(
        codes::FILE_READ,
        format!("can't read the run log {file}: {problem}"),
    )
    .file(file)
    .expected("a run log written by `apiproof run` (runs/<time>.json)")
    .hint("pass a file from the project's runs/ directory, or leave --log out")
    .spec(spec::DRIFT)
}

/// Compares every request item's logged response with its recorded
/// examples. `log` and `warnings` are left empty for the caller.
pub fn drift(collection: &Collection, log: &Value) -> DriftReport {
    let mut report = DriftReport {
        log: String::new(),
        compared: 0,
        undocumented: Vec::new(),
        not_in_log: Vec::new(),
        drift: Vec::new(),
        warnings: Vec::new(),
    };
    for item in collection.requests() {
        let response = match logged_response(log, item) {
            Some(response) => response,
            None => {
                report.not_in_log.push(item.path.clone());
                continue;
            }
        };
        if item.responses.is_empty() {
            report.undocumented.push(item.path.clone());
            continue;
        }
        report.compared += 1;
        report.drift.extend(item_drift(item, response));
    }
    report
}

/// The `response` the log has for `item`: the log entry with the same
/// item path and index, else the first with the same item path.
fn logged_response<'a>(log: &'a Value, item: &RequestItem) -> Option<&'a Value> {
    let entries = log.get("items")?.as_array()?;
    let same_path: Vec<&Value> = entries
        .iter()
        .filter(|entry| entry.get("item_path").and_then(Value::as_str) == Some(item.path.as_str()))
        .collect();
    let index = serde_json::to_value(&item.index).ok()?;
    let exact = same_path
        .iter()
        .find(|entry| entry.get("item_index") == Some(&index));
    let entry = match exact {
        Some(entry) => *entry,
        None => *same_path.first()?,
    };
    entry.get("response")
}

/// The differences between one logged response and the item's examples.
fn item_drift(item: &RequestItem, response: &Value) -> Vec<Diagnostic> {
    let status = match response.get("status").and_then(Value::as_u64) {
        Some(status) => status,
        None => return Vec::new(),
    };
    let example = item
        .responses
        .iter()
        .find(|example| example.code.map(u64::from) == Some(status));
    let example = match example {
        Some(example) => example,
        None => return vec![status_drift(item, status)],
    };
    let documented = match documented_body(example) {
        Some(documented) => documented,
        None => return Vec::new(),
    };
    let mut actual = match response.get("body") {
        Some(actual) if !actual.is_null() => actual.clone(),
        _ => return Vec::new(),
    };
    replace_volatile_paths(&mut actual, &item.x_volatile);
    shape_drift(item, status, &shape_of(&documented), &shape_of(&actual))
}

/// The example's body as JSON. Text bodies aren't compared.
fn documented_body(example: &SavedResponse) -> Option<Value> {
    if example.language.as_deref() != Some("json") {
        return None;
    }
    let text = example.body.as_deref()?;
    serde_json::from_str(text).ok()
}

fn replace_volatile_paths(json: &mut Value, volatile: &[Volatile]) {
    let replacement = Value::from(VOLATILE);
    for entry in volatile {
        if let Volatile::Body(path) = entry {
            path.replace_all(json, &replacement);
        }
    }
}

fn status_drift(item: &RequestItem, status: u64) -> Diagnostic {
    let documented = documented_statuses(item);
    Diagnostic::error(
        codes::DRIFT_STATUS,
        format!("returned status {status}, which has no recorded example"),
    )
    .at(&item_loc(item).key("response"))
    .expected(format!("a documented status: {documented}"))
    .found(&Value::from(status))
    .hint(RERECORD_HINT)
    .spec(spec::DRIFT)
}

/// `200, 404`: the codes of the item's examples.
fn documented_statuses(item: &RequestItem) -> String {
    let mut codes: Vec<String> = Vec::new();
    for example in &item.responses {
        if let Some(code) = example.code {
            codes.push(code.to_string());
        }
    }
    codes.join(", ")
}

/// Hint for every drift finding.
const RERECORD_HINT: &str = "if the API changed on purpose, run `apiproof run --record` to update the docs; otherwise the API has regressed";

// ---------------------------------------------------------------------------
// shapes
// ---------------------------------------------------------------------------

/// The shape of a JSON value: the JSON types seen at each path (array
/// elements share the path `[*]`), and the paths of empty arrays.
#[derive(Debug, Default, PartialEq)]
struct Shape {
    types: BTreeMap<String, BTreeSet<&'static str>>,
    empty_arrays: BTreeSet<String>,
}

fn shape_of(value: &Value) -> Shape {
    let mut shape = Shape::default();
    add_shape(value, "$".to_string(), &mut shape);
    shape
}

fn add_shape(value: &Value, path: String, shape: &mut Shape) {
    shape
        .types
        .entry(path.clone())
        .or_default()
        .insert(json_type(value));
    match value {
        Value::Object(fields) => {
            for (key, child) in fields {
                add_shape(child, child_path(&path, key), shape);
            }
        }
        Value::Array(elements) => {
            if elements.is_empty() {
                shape.empty_arrays.insert(path.clone());
            }
            for element in elements {
                add_shape(element, format!("{path}[*]"), shape);
            }
        }
        _ => {}
    }
}

/// `$.name` for a plain key, `$['a key']` otherwise (SPEC §9).
fn child_path(parent: &str, key: &str) -> String {
    let plain = !key.is_empty()
        && !key.starts_with(|c: char| c.is_ascii_digit())
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if plain {
        return format!("{parent}.{key}");
    }
    let escaped = key.replace('\\', "\\\\").replace('\'', "\\'");
    format!("{parent}['{escaped}']")
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Fields added, removed or with a new type. A path under an array that is
/// empty on the other side isn't compared: an empty list says nothing
/// about its elements.
fn shape_drift(
    item: &RequestItem,
    status: u64,
    documented: &Shape,
    actual: &Shape,
) -> Vec<Diagnostic> {
    let mut findings = Vec::new();
    for (path, documented_types) in &documented.types {
        if let Some(finding) = documented_field_drift(item, status, path, documented_types, actual)
        {
            findings.push(finding);
        }
    }
    for (path, actual_types) in &actual.types {
        let is_new = !documented.types.contains_key(path)
            && !under_empty_array(path, &documented.empty_arrays)
            && !parent_differs(path, documented);
        if is_new {
            findings.push(field_drift(item, status, path, actual_types, true));
        }
    }
    findings
}

/// What became of one field of the example: gone, a new type, or nothing.
fn documented_field_drift(
    item: &RequestItem,
    status: u64,
    path: &str,
    documented_types: &BTreeSet<&'static str>,
    actual: &Shape,
) -> Option<Diagnostic> {
    match actual.types.get(path) {
        Some(actual_types) if type_changed(documented_types, actual_types) => Some(type_drift(
            item,
            status,
            path,
            documented_types,
            actual_types,
        )),
        Some(_) => None,
        None if under_empty_array(path, &actual.empty_arrays) || parent_differs(path, actual) => {
            None
        }
        None => Some(field_drift(item, status, path, documented_types, false)),
    }
}

/// True when the field now has a type the example never had, or shares
/// none with it. A nullable field that happens to be set isn't a change.
fn type_changed(documented: &BTreeSet<&str>, actual: &BTreeSet<&str>) -> bool {
    !actual.is_subset(documented) || documented.is_disjoint(actual)
}

/// True when `path` is inside an array that `empty_arrays` lists.
fn under_empty_array(path: &str, empty_arrays: &BTreeSet<String>) -> bool {
    empty_arrays
        .iter()
        .any(|array| path.starts_with(&format!("{array}[*]")))
}

/// True when the field's parent is missing from `other`, or isn't the
/// same kind of container there, so only the topmost difference is
/// reported (a new object's fields aren't each new).
fn parent_differs(path: &str, other: &Shape) -> bool {
    let parent = match parent_path(path) {
        Some(parent) => parent,
        None => return false,
    };
    let container = if path.ends_with("[*]") {
        "array"
    } else {
        "object"
    };
    match other.types.get(parent) {
        Some(types) => !types.contains(container),
        None => true,
    }
}

/// `$.a.b` → `$.a`; `$.a[*]` → `$.a`; `$['k']` → `$`; `$` → none.
fn parent_path(path: &str) -> Option<&str> {
    if let Some(stripped) = path.strip_suffix("[*]") {
        return Some(stripped);
    }
    if path.ends_with("']") {
        let start = path.rfind("['")?;
        return Some(&path[..start]);
    }
    let dot = path.rfind('.')?;
    Some(&path[..dot])
}

fn type_drift(
    item: &RequestItem,
    status: u64,
    path: &str,
    documented: &BTreeSet<&str>,
    actual: &BTreeSet<&str>,
) -> Diagnostic {
    Diagnostic::error(
        codes::DRIFT_TYPE_CHANGED,
        format!("`{path}` changed type in the {status} response"),
    )
    .at(&item_loc(item).key("response"))
    .expected(type_list(documented))
    .found_str(&type_list(actual))
    .hint(RERECORD_HINT)
    .spec(spec::DRIFT)
}

fn field_drift(
    item: &RequestItem,
    status: u64,
    path: &str,
    types: &BTreeSet<&str>,
    added: bool,
) -> Diagnostic {
    let location = item_loc(item).key("response");
    let diagnostic = if added {
        Diagnostic::error(
            codes::DRIFT_FIELD_ADDED,
            format!(
                "`{path}` ({}) is new in the {status} response",
                type_list(types)
            ),
        )
        .expected("only the fields in the recorded example")
        .found_str(path)
    } else {
        Diagnostic::error(
            codes::DRIFT_FIELD_REMOVED,
            format!("`{path}` is gone from the {status} response"),
        )
        .expected(format!(
            "`{path}` ({}), as in the recorded example",
            type_list(types)
        ))
    };
    diagnostic
        .at(&location)
        .hint(RERECORD_HINT)
        .spec(spec::DRIFT)
}

/// `string or null`.
fn type_list(types: &BTreeSet<&str>) -> String {
    let names: Vec<&str> = types.iter().copied().collect();
    names.join(" or ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn paths(shape: &Shape) -> Vec<&str> {
        shape.types.keys().map(String::as_str).collect()
    }

    #[test]
    fn shapes_merge_array_elements() {
        let shape = shape_of(&json!({"items": [{"id": 1}, {"id": "a", "x": null}], "a b": []}));
        assert_eq!(
            paths(&shape),
            [
                "$",
                "$.items",
                "$.items[*]",
                "$.items[*].id",
                "$.items[*].x",
                "$['a b']"
            ]
        );
        assert_eq!(shape.types["$.items[*].id"].len(), 2);
        assert!(shape.empty_arrays.contains("$['a b']"));
    }

    #[test]
    fn parents() {
        assert_eq!(parent_path("$.a.b"), Some("$.a"));
        assert_eq!(parent_path("$.a[*]"), Some("$.a"));
        assert_eq!(parent_path("$['k']"), Some("$"));
        assert_eq!(parent_path("$"), None);
    }

    #[test]
    fn nullable_fields_are_not_a_type_change() {
        let documented: BTreeSet<&str> = ["null", "string"].into();
        let set: BTreeSet<&str> = ["string"].into();
        let number: BTreeSet<&str> = ["number"].into();
        assert!(!type_changed(&documented, &set));
        assert!(type_changed(&set, &documented));
        assert!(type_changed(&set, &number));
    }
}
