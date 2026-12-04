//! Every JSON example in the agent skill (`skill/apiproof/`) is valid, so
//! agents never copy a broken example: `x-assert` objects and items lint
//! clean, and endpoint arrays pass `inventory add`'s checks. The example
//! apps' answer keys (`examples/*/eval/expected-inventory.json`) stay valid
//! and keep pointing at the right lines, without Node or Python in CI.

use std::path::Path;

use apiproof_core::inventory::{check_sources, parse_endpoint_batch, parse_inventory};
use apiproof_core::model::parse_collection;
use serde_json::{Value, json};

const SKILL_FILES: &[&str] = &[
    "SKILL.md",
    "references/x-assert.md",
    "references/discovery.md",
];

/// The contents of every ```json block in a Markdown file.
fn json_blocks(markdown: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut current: Option<String> = None;
    for line in markdown.lines() {
        let trimmed = line.trim();
        match &mut current {
            None if trimmed == "```json" => current = Some(String::new()),
            None => {}
            Some(block) if trimmed == "```" => {
                blocks.push(block.clone());
                current = None;
            }
            Some(block) => {
                block.push_str(line);
                block.push('\n');
            }
        }
    }
    blocks
}

/// A one-item collection around an item, or around an `x-assert` object.
fn collection_around(example: &Value) -> Value {
    let item = if example.get("request").is_some() {
        example.clone()
    } else {
        json!({
            "name": "Example",
            "request": { "method": "GET", "url": "{{base_url}}/example" },
            "x-assert": example
        })
    };
    json!({ "info": { "name": "Skill examples" }, "item": [item] })
}

#[test]
fn every_skill_example_is_valid() {
    let skill_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skill/apiproof");
    let mut checked = 0;
    for file in SKILL_FILES {
        let markdown = std::fs::read_to_string(skill_dir.join(file)).unwrap();
        for block in json_blocks(&markdown) {
            let example: Value = serde_json::from_str(&block)
                .unwrap_or_else(|error| panic!("{file}: invalid JSON ({error}):\n{block}"));
            let diagnostics = match &example {
                Value::Array(_) => parse_endpoint_batch(&example).1,
                _ => parse_collection(&collection_around(&example)).1,
            };
            assert!(diagnostics.is_empty(), "{file}:\n{block}\n{diagnostics:#?}");
            checked += 1;
        }
    }
    assert!(checked >= 10, "only {checked} examples found");
}

/// The example apps, and the endpoints every one of them serves (method and
/// path, with parameter names erased).
const EXAMPLE_APPS: &[&str] = &["express", "fastapi"];
const EXAMPLE_ENDPOINTS: &[&str] = &[
    "POST /api/auth/login",
    "GET /api/health",
    "GET /api/me",
    "GET /api/notes",
    "POST /api/notes",
    "DELETE /api/notes/{}",
    "GET /api/notes/{}",
    "PATCH /api/notes/{}",
];

/// `GET /api/notes/{note_id}` → `GET /api/notes/{}`.
fn erase_parameter_names(method: &str, path: &str) -> String {
    let segments: Vec<&str> = path
        .split('/')
        .map(|segment| {
            if segment.starts_with('{') {
                "{}"
            } else {
                segment
            }
        })
        .collect();
    format!("{method} {}", segments.join("/"))
}

#[test]
fn example_answer_keys_are_valid() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    for app in EXAMPLE_APPS {
        let app_dir = examples.join(app);
        let key = app_dir.join("eval/expected-inventory.json");
        let text = std::fs::read_to_string(&key).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        let (inventory, diagnostics) = parse_inventory(&value);
        assert!(diagnostics.is_empty(), "{app}: {diagnostics:#?}");
        let endpoints = inventory.unwrap().endpoints;
        let shapes: Vec<String> = endpoints
            .iter()
            .map(|endpoint| erase_parameter_names(&endpoint.method, &endpoint.path))
            .collect();
        assert_eq!(shapes, EXAMPLE_ENDPOINTS, "{app}: endpoints differ");
        let warnings = check_sources(&app_dir, &endpoints);
        assert!(warnings.is_empty(), "{app}: a source moved: {warnings:#?}");
        for endpoint in &endpoints {
            let source = std::fs::read_to_string(app_dir.join(&endpoint.source.file)).unwrap();
            let line = source
                .lines()
                .nth(endpoint.source.line as usize - 1)
                .unwrap();
            let method = endpoint.method.to_ascii_lowercase();
            assert!(
                line.contains(&format!(".{method}(")),
                "{app}: {} isn't defined on {}:{} (`{line}`)",
                endpoint.label(),
                endpoint.source.file,
                endpoint.source.line
            );
        }
    }
}
