//! `apiproof export-postman` (docs/SPEC.md §17): a copy of the collection
//! for Postman and Newman, with each item's `x-assert` turned into a
//! `pm.test` script.
//!
//! The repo stays the source of truth: the export is a one-way copy, and
//! nothing edited in Postman is read back. The export is built from the
//! stored tree, so everything apiproof preserves (descriptions, saved
//! examples, unknown fields) reaches Postman unchanged.

pub mod script;

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value};

use crate::diagnostic::{Diagnostic, codes, spec};
use crate::json::write_canonical;
use crate::lint::{display_path, load_project_without_secrets, resolve_project_dir};
use crate::model::{Collection, RequestItem};
use crate::record::item_object_mut;

/// Options for an export.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExportOptions {
    /// Remove every `x-*` key from the root and the items.
    pub strip_extensions: bool,
}

/// What `export-postman --format json` prints. Field order is output order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExportReport {
    /// The file written, with `/` separators.
    pub out: String,
    /// Request items in the collection.
    pub items: usize,
    /// Items that got a generated test script.
    pub scripts: usize,
    /// `pm.test` calls across all scripts.
    pub tests: usize,
    /// Lint warnings for the project (never fatal).
    pub warnings: Vec<Diagnostic>,
}

/// Counts from building an export.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExportCounts {
    pub items: usize,
    pub scripts: usize,
    pub tests: usize,
}

/// The `listen` value of a generated event, and the marker that finds it.
const TEST_LISTEN: &str = "test";

/// Lints the project at `path` (without secrets files, like the viewer),
/// builds the export and writes it to `out` in canonical form. Lint errors
/// and write failures come back as diagnostics; nothing is written then.
pub fn export_project(
    path: &Path,
    out: &Path,
    options: ExportOptions,
) -> Result<ExportReport, Vec<Diagnostic>> {
    let project_dir = match resolve_project_dir(path) {
        Ok(dir) => dir,
        Err(diagnostic) => return Err(vec![*diagnostic]),
    };
    let collection_file = project_dir.join("collection.json");
    if is_same_file(out, &collection_file) {
        return Err(vec![overwrite_collection_error(out)]);
    }
    let loaded = match load_project_without_secrets(&project_dir) {
        Ok(loaded) => loaded,
        Err(report) => return Err(report.diagnostics),
    };
    let (export, counts) = export_collection(&loaded.value, &loaded.model, options);
    if let Err(error) = write_export(out, &export) {
        return Err(vec![write_error(out, &error)]);
    }
    Ok(ExportReport {
        out: display_path(out),
        items: counts.items,
        scripts: counts.scripts,
        tests: counts.tests,
        warnings: loaded.warnings,
    })
}

/// Builds the export from a loaded collection: a copy of `tree` where
/// every request item with checks gets a test script, redirects are off
/// as in `run` (SPEC §14), and, with `strip_extensions`, no `x-*` keys.
pub fn export_collection(
    tree: &Value,
    collection: &Collection,
    options: ExportOptions,
) -> (Value, ExportCounts) {
    let mut export = tree.clone();
    let mut counts = ExportCounts::default();
    for item in collection.requests() {
        counts.items += 1;
        let item_value = match item_object_mut(&mut export, &item.index) {
            Some(item_value) => item_value,
            None => continue,
        };
        let tests = add_test_script(item_value, item);
        if tests > 0 {
            counts.scripts += 1;
            counts.tests += tests;
        }
        turn_off_redirects(item_value);
    }
    if options.strip_extensions {
        strip_extensions(&mut export);
    }
    (export, counts)
}

/// Appends a `test` event with the item's generated script, keeping any
/// events the item already has. Returns the number of `pm.test` calls.
fn add_test_script(item_value: &mut Map<String, Value>, item: &RequestItem) -> usize {
    let assert = match &item.x_assert {
        Some(assert) => assert,
        None => return 0,
    };
    let lines = script::test_script(assert);
    if lines.is_empty() {
        return 0;
    }
    let tests = lines
        .iter()
        .filter(|line| line.starts_with("pm.test("))
        .count();
    let event = test_event(lines);
    match item_value.get_mut("event") {
        Some(Value::Array(events)) => events.push(event),
        _ => {
            item_value.insert("event".to_string(), Value::Array(vec![event]));
        }
    }
    tests
}

/// `{"listen": "test", "script": {"type": "text/javascript", "exec": [...]}}`.
fn test_event(lines: Vec<String>) -> Value {
    let exec = lines.into_iter().map(Value::String).collect();
    let mut script = Map::new();
    script.insert(
        "type".to_string(),
        Value::String("text/javascript".to_string()),
    );
    script.insert("exec".to_string(), Value::Array(exec));
    let mut event = Map::new();
    event.insert("listen".to_string(), Value::String(TEST_LISTEN.to_string()));
    event.insert("script".to_string(), Value::Object(script));
    Value::Object(event)
}

/// Postman follows redirects by default; `run` doesn't (SPEC §14), so a
/// `302` is checked as a `302` in both. An item that already sets
/// `followRedirects` keeps its own setting.
fn turn_off_redirects(item_value: &mut Map<String, Value>) {
    let behavior = item_value
        .entry("protocolProfileBehavior")
        .or_insert_with(|| Value::Object(Map::new()));
    let behavior = match behavior.as_object_mut() {
        Some(behavior) => behavior,
        None => return,
    };
    if !behavior.contains_key("followRedirects") {
        behavior.insert("followRedirects".to_string(), Value::Bool(false));
    }
}

/// Removes every key starting with `x-` from the root and from every item
/// (folders and requests), at any depth.
fn strip_extensions(node: &mut Value) {
    let fields = match node.as_object_mut() {
        Some(fields) => fields,
        None => return,
    };
    fields.retain(|key, _| !key.starts_with("x-"));
    if let Some(Value::Array(items)) = fields.get_mut("item") {
        for item in items {
            strip_extensions(item);
        }
    }
}

/// Writes the export, creating the parent directory if needed.
fn write_export(out: &Path, export: &Value) -> std::io::Result<()> {
    match out.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => std::fs::create_dir_all(parent)?,
        _ => {}
    }
    write_canonical(out, export)
}

/// Whether two paths name the same existing file.
fn is_same_file(a: &Path, b: &Path) -> bool {
    match (canonical(a), canonical(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

fn canonical(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

fn overwrite_collection_error(out: &Path) -> Diagnostic {
    let file = display_path(out);
    Diagnostic::error(
        codes::EXPORT_WOULD_OVERWRITE,
        format!("{file} is the project's own collection, so nothing was written"),
    )
    .file(file)
    .expected("an output file outside the project's collection.json")
    .hint("write the export elsewhere, e.g. `--out postman/collection.json`")
    .spec(spec::EXPORT_POSTMAN)
}

fn write_error(path: &Path, error: &std::io::Error) -> Diagnostic {
    let file = display_path(path);
    Diagnostic::error(codes::FILE_WRITE, format!("can't write {file}: {error}"))
        .file(file)
        .expected("a writable output file")
        .hint("choose another file with `--out`, or check the directory's permissions")
        .spec(spec::EXPORT_POSTMAN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse_collection;
    use serde_json::json;

    fn export(tree: Value, options: ExportOptions) -> (Value, ExportCounts) {
        let model = parse_collection(&tree).0.expect("valid collection");
        export_collection(&tree, &model, options)
    }

    fn collection() -> Value {
        json!({
            "info": { "name": "t" },
            "x-meta": { "env": "local", "passed": 1, "failed": 0 },
            "item": [
                { "name": "F", "x-note": 1, "item": [
                    {
                        "name": "A",
                        "request": { "method": "GET", "url": "{{base_url}}/a" },
                        "event": [{ "listen": "prerequest", "script": { "exec": [""] } }],
                        "x-assert": { "status": 200 },
                        "x-meta": { "result": "pass" }
                    }
                ] },
                {
                    "name": "B",
                    "request": { "method": "GET", "url": "{{base_url}}/b" },
                    "protocolProfileBehavior": { "followRedirects": true }
                }
            ]
        })
    }

    #[test]
    fn adds_scripts_after_existing_events_and_turns_off_redirects() {
        let (export, counts) = export(collection(), ExportOptions::default());
        assert_eq!(
            counts,
            ExportCounts {
                items: 2,
                scripts: 1,
                tests: 1
            }
        );
        let item = &export["item"][0]["item"][0];
        assert_eq!(item["event"][0]["listen"], "prerequest");
        assert_eq!(item["event"][1]["listen"], "test");
        assert_eq!(item["protocolProfileBehavior"]["followRedirects"], false);
        assert_eq!(item["x-assert"]["status"], 200);
        let kept = &export["item"][1];
        assert_eq!(kept["protocolProfileBehavior"]["followRedirects"], true);
        assert!(kept.get("event").is_none());
    }

    #[test]
    fn strip_removes_every_extension_key() {
        let (export, _) = export(
            collection(),
            ExportOptions {
                strip_extensions: true,
            },
        );
        let text = export.to_string();
        assert!(!text.contains("\"x-"), "{text}");
        assert_eq!(export["item"][0]["item"][0]["event"][1]["listen"], "test");
    }
}
