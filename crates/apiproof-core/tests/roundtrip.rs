//! Loading and saving must not change a collection (docs/SPEC.md §2.3, §11).

use std::path::{Path, PathBuf};

use apiproof_core::json::{parse, to_canonical_string};
use apiproof_core::model::parse_collection;
use serde_json::Value;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

fn json_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read fixtures dir") {
        let path = entry.expect("dir entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if path.is_dir() {
            if !matches!(name, "invalid" | "server" | "target") {
                json_files(&path, out);
            }
        } else if name.ends_with(".json") {
            out.push(path);
        }
    }
}

#[test]
fn every_fixture_round_trips_byte_for_byte() {
    let mut files = Vec::new();
    json_files(&fixtures_dir(), &mut files);
    files.sort();
    assert!(
        files.len() >= 12,
        "expected the fixture files, found {files:?}"
    );
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let value = parse(&text).unwrap_or_else(|e| panic!("{}: {e:?}", path.display()));
        assert_eq!(
            to_canonical_string(&value),
            text,
            "{} changed on save",
            path.display()
        );
    }
}

/// Re-serializes like a real Postman export: tab indent and CRLF line endings.
fn as_postman_export(value: &Value) -> String {
    let mut buf = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b"\t");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    serde::Serialize::serialize(value, &mut ser).unwrap();
    String::from_utf8(buf).unwrap().replace('\n', "\r\n")
}

#[test]
fn a_postman_export_normalizes_once_then_never_changes() {
    let canonical =
        std::fs::read_to_string(fixtures_dir().join("postman-export/collection.json")).unwrap();
    let export = as_postman_export(&parse(&canonical).unwrap());
    assert!(export.contains("\r\n\t\"info\""));

    let first = to_canonical_string(&parse(&export).unwrap());
    assert_eq!(first, canonical, "first save reindents to canonical form");
    let second = to_canonical_string(&parse(&first).unwrap());
    assert_eq!(second, first, "second save changes nothing");
}

#[test]
fn unknown_fields_keep_their_position_in_the_typed_round_trip() {
    let text =
        std::fs::read_to_string(fixtures_dir().join("postman-export/collection.json")).unwrap();
    let mut value = parse(&text).unwrap();

    // The typed view sees the requests...
    let (model, diags) = parse_collection(&value);
    assert!(diags.iter().all(|d| !d.is_error()), "{diags:#?}");
    let model = model.unwrap();
    let paths: Vec<&str> = model.requests().iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "Users/Get user by id",
            "Users/Create user",
            "Users/Upload avatar (form-data, unsupported)"
        ]
    );

    // ...and an in-place edit (as Phase 3 will make) appends a key without
    // moving any other key.
    let create = &model.requests()[1].index;
    let mut item = &mut value;
    for i in create {
        item = &mut item["item"][*i];
    }
    let before: Vec<String> = item.as_object().unwrap().keys().cloned().collect();
    item.as_object_mut()
        .unwrap()
        .insert("x-meta".into(), serde_json::json!({ "result": "pass" }));
    let after: Vec<String> = item.as_object().unwrap().keys().cloned().collect();
    assert_eq!(after[..before.len()], before[..]);
    assert_eq!(after.last().map(String::as_str), Some("x-meta"));
    assert_eq!(before, ["name", "event", "request", "response"]);

    // Everything outside that item is unchanged.
    let saved = to_canonical_string(&value);
    let without_meta = saved.replace(
        ",\n          \"x-meta\": {\n            \"result\": \"pass\"\n          }",
        "",
    );
    assert_eq!(without_meta, text);
}
