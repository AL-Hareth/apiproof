//! `apiproof coverage` (docs/SPEC.md §16.2) on the fixtures: which
//! inventory endpoints the collection tests, which it doesn't, and which
//! items match no endpoint.

use std::path::{Path, PathBuf};

use apiproof_core::coverage::project_coverage;
use apiproof_core::diagnostic::codes;
use apiproof_core::lint::display_path;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

/// A copy of the `basic` fixture's committed files in a fresh directory.
fn copy_basic(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("coverage-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("environments")).unwrap();
    for file in [
        "apiproof.json",
        "collection.json",
        "inventory.json",
        "environments/local.json",
    ] {
        std::fs::copy(fixture("basic").join(file), dir.join(file)).unwrap();
    }
    dir
}

const PARTIAL_INVENTORY: &str = r#"{
  "version": "0.1",
  "endpoints": [
    { "method": "POST", "path": "/auth/login", "source": { "file": "src/auth.ts", "line": 3 } },
    { "method": "POST", "path": "/users", "source": { "file": "src/users.ts", "line": 10 } },
    { "method": "DELETE", "path": "/users/{id}", "source": { "file": "src/users.ts", "line": 30 } },
    { "method": "GET", "path": "/users/{id}", "source": { "file": "src/users.ts", "line": 20 } }
  ]
}
"#;

#[test]
fn basic_tests_every_endpoint() {
    let coverage = project_coverage(&fixture("basic")).unwrap();
    let report = coverage.report;
    assert_eq!((report.total, report.covered, report.percent), (4, 4, 100));
    assert!(report.untested.is_empty() && report.unmatched_items.is_empty());
    let get_user = report
        .tested
        .iter()
        .find(|endpoint| endpoint.method == "GET" && endpoint.path == "/users/{id}")
        .unwrap();
    let items: Vec<(&str, Vec<String>)> = get_user
        .items
        .iter()
        .map(|item| (item.path.as_str(), item.statuses.clone()))
        .collect();
    assert_eq!(
        items,
        [
            ("Get user", vec!["200".to_string()]),
            ("Get missing user", vec!["404".to_string()]),
        ]
    );
}

#[test]
fn untested_endpoints_and_unmatched_items_are_listed() {
    let dir = copy_basic("partial");
    std::fs::write(dir.join("inventory.json"), PARTIAL_INVENTORY).unwrap();
    let report = project_coverage(&dir).unwrap().report;
    assert_eq!((report.total, report.covered, report.percent), (4, 3, 75));
    assert_eq!(report.untested.len(), 1);
    let untested = &report.untested[0];
    assert_eq!(
        (untested.method.as_str(), untested.path.as_str()),
        ("DELETE", "/users/{id}")
    );
    assert!(
        untested
            .add_command
            .ends_with(" --method DELETE --path '/users/{id}'"),
        "{}",
        untested.add_command
    );
    assert!(untested.add_command.contains(&display_path(&dir)));
    let unmatched: Vec<&str> = report
        .unmatched_items
        .iter()
        .map(|item| item.path.as_str())
        .collect();
    assert_eq!(unmatched, ["Health"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_project_without_an_inventory_is_an_error() {
    let errors = project_coverage(&fixture("folders-vars")).unwrap_err();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code, codes::FILE_MISSING);
    assert!(
        errors[0]
            .hint
            .as_deref()
            .unwrap()
            .contains("apiproof inventory add")
    );
}

#[test]
fn lint_errors_stop_coverage() {
    let errors = project_coverage(&fixture("invalid/bad-inventory")).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.code == codes::INVENTORY_DUPLICATE)
    );
}
