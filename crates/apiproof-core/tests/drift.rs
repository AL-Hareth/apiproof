//! `apiproof diff` (docs/SPEC.md §18.1): recorded examples compared with a
//! run log, built in memory. Never touches the network.

use apiproof_core::drift::drift;
use apiproof_core::model::parse_collection;
use serde_json::{Value, json};

/// A collection with one item whose 200 example has `body`.
fn collection_with_example(body: &Value, volatile: &[&str]) -> Value {
    json!({
        "info": {
            "name": "Drift",
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
        },
        "item": [{
            "name": "Get user",
            "request": { "method": "GET", "url": "{{base_url}}/users/1" },
            "x-volatile": volatile,
            "response": [{
                "name": "200 OK",
                "status": "OK",
                "code": 200,
                "header": [],
                "body": serde_json::to_string_pretty(body).unwrap(),
                "_postman_previewlanguage": "json"
            }]
        }]
    })
}

/// A run log in which `Get user` returned `status` and `body`.
fn log_with_response(status: u16, body: &Value) -> Value {
    json!({
        "items": [{
            "item_path": "Get user",
            "item_index": [0],
            "response": { "status": status, "headers": [], "body": body }
        }]
    })
}

/// The `drift.*` codes and the first word of each message.
fn findings(example: &Value, volatile: &[&str], status: u16, actual: &Value) -> Vec<String> {
    let tree = collection_with_example(example, volatile);
    let (collection, diagnostics) = parse_collection(&tree);
    let collection = collection.unwrap_or_else(|| panic!("{diagnostics:?}"));
    let report = drift(&collection, &log_with_response(status, actual));
    let mut found = Vec::new();
    for diagnostic in report.drift {
        let subject = diagnostic
            .message
            .split(' ')
            .next()
            .unwrap_or("")
            .to_string();
        found.push(format!("{} {subject}", diagnostic.code));
    }
    found
}

#[test]
fn the_same_shape_with_other_values_is_no_drift() {
    let example = json!({"id": 1, "name": "Ada", "tags": ["a"], "nickname": null});
    let actual = json!({"id": 7, "name": "Grace", "tags": ["b", "c"], "nickname": "G"});
    // `nickname` was null in the example; a string now is a new type.
    assert_eq!(
        findings(&example, &[], 200, &actual),
        ["drift.type_changed `$.nickname`"]
    );
    let nullable = json!({"items": [{"nickname": null}, {"nickname": "x"}]});
    let set = json!({"items": [{"nickname": "y"}]});
    assert!(findings(&nullable, &[], 200, &set).is_empty());
}

#[test]
fn added_removed_and_changed_fields_are_reported_once_each() {
    let example = json!({"id": 1, "profile": {"bio": "x"}, "age": 36});
    let actual = json!({"id": 1, "age": "36", "settings": {"theme": "dark"}});
    assert_eq!(
        findings(&example, &[], 200, &actual),
        [
            "drift.type_changed `$.age`",
            "drift.field_removed `$.profile`",
            "drift.field_added `$.settings`",
        ]
    );
}

#[test]
fn empty_arrays_and_volatile_paths_are_not_compared() {
    let example = json!({"items": [], "created_at": "<volatile>"});
    let actual = json!({"items": [{"id": 1}], "created_at": {"seconds": 5}});
    assert!(findings(&example, &["$.created_at"], 200, &actual).is_empty());
    let reversed = findings(
        &json!({"items": [{"id": 1}]}),
        &[],
        200,
        &json!({"items": []}),
    );
    assert!(reversed.is_empty(), "{reversed:?}");
}

#[test]
fn a_status_without_an_example_is_drift() {
    let example = json!({"id": 1});
    assert_eq!(
        findings(&example, &[], 404, &json!({"error": "not_found"})),
        ["drift.status returned"]
    );
}

#[test]
fn items_missing_from_the_log_or_without_examples_are_listed() {
    let mut tree = collection_with_example(&json!({"id": 1}), &[]);
    tree["item"].as_array_mut().unwrap().push(json!({
        "name": "List users",
        "request": { "method": "GET", "url": "{{base_url}}/users" }
    }));
    let (collection, _) = parse_collection(&tree);
    let empty_log = json!({"items": []});
    let report = drift(&collection.unwrap(), &empty_log);
    assert_eq!(report.not_in_log, ["Get user", "List users"]);
    assert_eq!(report.compared, 0);

    let (collection, _) = parse_collection(&tree);
    let mut log = log_with_response(200, &json!({"id": 2}));
    log["items"].as_array_mut().unwrap().push(json!({
        "item_path": "List users",
        "item_index": [1],
        "response": { "status": 200, "headers": [], "body": [] }
    }));
    let report = drift(&collection.unwrap(), &log);
    assert_eq!(report.undocumented, ["List users"]);
    assert_eq!(report.compared, 1);
    assert!(report.drift.is_empty());
}
