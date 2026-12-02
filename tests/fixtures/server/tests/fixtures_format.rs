//! Checks that every fixture JSON file (outside `invalid/`) parses and is in
//! the canonical form from docs/SPEC.md section 11: 2-space indent, `\n`
//! line endings and a single trailing newline.

use std::path::{Path, PathBuf};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("server crate lives in tests/fixtures")
        .to_path_buf()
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
fn fixtures_are_canonical_json() {
    let mut files = Vec::new();
    json_files(&fixtures_dir(), &mut files);
    files.sort();
    assert!(
        files.len() >= 12,
        "expected the fixture collections, found {files:?}"
    );

    let mut problems = Vec::new();
    for path in &files {
        let text = std::fs::read_to_string(path).expect("read fixture");
        let value: serde_json::Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                problems.push(format!("{}: invalid JSON: {e}", path.display()));
                continue;
            }
        };
        let mut canonical = serde_json::to_string_pretty(&value).expect("serialize");
        canonical.push('\n');
        if text != canonical {
            problems.push(format!(
                "{}: not canonical (2-space indent, \\n endings, one trailing newline)",
                path.display()
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn every_project_fixture_has_config_collection_and_env() {
    for name in ["basic", "folders-vars", "matchers", "postman-export"] {
        let dir = fixtures_dir().join(name);
        for file in [
            "apiproof.json",
            "collection.json",
            "environments/local.json",
        ] {
            assert!(dir.join(file).is_file(), "{name}/{file} is missing");
        }
    }
}
