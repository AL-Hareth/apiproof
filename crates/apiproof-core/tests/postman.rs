//! `export-postman` (docs/SPEC.md §17): golden snapshots of the generated
//! test scripts for the fixtures and for one item that uses every matcher,
//! plus the shape of the export. Never touches the network; Newman runs
//! the export against the fixture server in `scripts/newman-check.sh`.

use std::path::{Path, PathBuf};

use apiproof_core::model::parse_collection;
use apiproof_core::postman::{ExportOptions, export_collection};
use serde_json::{Value, json};

/// Set this to rewrite the golden snapshots after an intended change.
const UPDATE_ENV: &str = "APIPROOF_UPDATE_SNAPSHOTS";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn snapshot_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(name)
}

fn read_collection(name: &str) -> Value {
    let text = std::fs::read_to_string(fixture(name).join("collection.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// Exports a collection tree with the given options.
fn export(tree: &Value, options: ExportOptions) -> Value {
    let (collection, diagnostics) = parse_collection(tree);
    let collection = collection.unwrap_or_else(|| panic!("{diagnostics:?}"));
    export_collection(tree, &collection, options).0
}

/// Every generated script in the export, one `// <item name>` header
/// per request item, as plain text that diffs well.
fn scripts_text(export: &Value) -> String {
    let mut text = String::new();
    collect_scripts(&export["item"], &mut text);
    text
}

fn collect_scripts(items: &Value, text: &mut String) {
    for item in items.as_array().unwrap() {
        if item.get("item").is_some() {
            collect_scripts(&item["item"], text);
            continue;
        }
        text.push_str(&format!(
            "// ==== {} ====\n",
            item["name"].as_str().unwrap()
        ));
        for line in generated_lines(item) {
            text.push_str(&line);
            text.push('\n');
        }
        text.push('\n');
    }
}

/// The lines of the item's generated `test` event (its last one).
fn generated_lines(item: &Value) -> Vec<String> {
    let events = match item.get("event").and_then(Value::as_array) {
        Some(events) => events,
        None => return Vec::new(),
    };
    let last = events.last().unwrap();
    assert_eq!(last["listen"], "test");
    let mut lines = Vec::new();
    for line in last["script"]["exec"].as_array().unwrap() {
        lines.push(line.as_str().unwrap().to_string());
    }
    lines
}

/// Compares `actual` with a golden file, or rewrites it with UPDATE_ENV.
fn check_snapshot(name: &str, actual: &str) {
    let path = snapshot_path(name);
    if std::env::var_os(UPDATE_ENV).is_some() {
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("missing snapshot {name}; run with {UPDATE_ENV}=1"));
    assert_eq!(
        actual, expected,
        "the scripts for {name} changed; run with {UPDATE_ENV}=1 if intended"
    );
}

/// One request item whose `x-assert` uses every check and matcher form
/// the fixtures don't, so the snapshot covers the whole mapping.
fn every_matcher_collection() -> Value {
    json!({
        "info": {
            "name": "Every matcher",
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
        },
        "item": [
            {
                "name": "Status class and duration",
                "request": { "method": "GET", "url": "{{baseUrl}}/health" },
                "x-assert": { "status": "2xx", "duration_ms": { "gte": 0, "lt": 5000 } }
            },
            {
                "name": "Status codes and headers",
                "request": { "method": "GET", "url": "{{baseUrl}}/health" },
                "x-assert": {
                    "status": [200, 204],
                    "headers": {
                        "Content-Type": { "contains": "json" },
                        "X-Missing": { "absent": true },
                        "Cache-Control": { "exists": false },
                        "Content-Length": { "regex": "(?i)^[0-9]+$" }
                    }
                }
            },
            {
                "name": "Body forms",
                "request": { "method": "GET", "url": "{{baseUrl}}/users/{{userId}}" },
                "x-assert": {
                    "status": 200,
                    "body": {
                        "$.id": "{{userId}}",
                        "$.name": { "type": "string", "len": { "gte": 1, "lte": 64 } },
                        "$.age": { "type": "integer", "gt": 17, "lte": 130 },
                        "$.score": { "type": "number" },
                        "$.active": { "type": "boolean" },
                        "$.nickname": { "type": "null" },
                        "$.tags": { "type": "array", "contains": "admin", "len": 2 },
                        "$.address": { "type": "object", "equals": { "city": "Amman" } },
                        "$.role": { "one_of": ["admin", "{{role}}"] },
                        "$.email": { "regex": "(?im)@EXAMPLE\\.com$" },
                        "$..id": { "exists": true },
                        "$.deleted_at": { "absent": true }
                    },
                    "schema_lite": {
                        "type": "object",
                        "required": ["id", "tags"]
                    },
                    "capture": {
                        "userName": "$.name",
                        "requestId": "header:X-Request-Id"
                    }
                }
            }
        ]
    })
}

#[test]
fn every_fixture_script_matches_its_snapshot() {
    for name in ["basic", "folders-vars", "matchers"] {
        let export = export(&read_collection(name), ExportOptions::default());
        check_snapshot(&format!("postman-{name}.js"), &scripts_text(&export));
    }
}

#[test]
fn every_matcher_script_matches_its_snapshot() {
    let export = export(&every_matcher_collection(), ExportOptions::default());
    check_snapshot("postman-every-matcher.js", &scripts_text(&export));
}

#[test]
fn every_item_gets_redirects_off_and_keeps_its_fields() {
    let tree = read_collection("matchers");
    let export = export(&tree, ExportOptions::default());
    for item in export["item"].as_array().unwrap() {
        assert_eq!(item["protocolProfileBehavior"]["followRedirects"], false);
        assert!(item.get("x-assert").is_some() || item.get("item").is_some());
    }
    assert_eq!(export["info"], tree["info"]);
}

#[test]
fn strip_extensions_leaves_no_x_keys_but_keeps_scripts() {
    let export = export(
        &read_collection("basic"),
        ExportOptions {
            strip_extensions: true,
        },
    );
    let text = serde_json::to_string(&export).unwrap();
    assert!(!text.contains("\"x-"), "an x-* key survived the strip");
    assert!(text.contains("pm.test("));
}

#[test]
fn every_test_name_is_unique_within_an_item() {
    let export = export(&every_matcher_collection(), ExportOptions::default());
    for item in export["item"].as_array().unwrap() {
        let names: Vec<String> = generated_lines(item)
            .into_iter()
            .filter(|line| line.starts_with("pm.test("))
            .collect();
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(names.len(), unique.len(), "{names:?}");
    }
}
