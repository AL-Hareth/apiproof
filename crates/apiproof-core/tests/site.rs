//! The viewer's site data (docs/SPEC.md §15) built from the fixtures:
//! a golden snapshot for `basic`, no secrets anywhere, and recorded results
//! showing up after `run --record`. Never touches the network.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use apiproof_core::execute::execute;
use apiproof_core::json::to_canonical_string;
use apiproof_core::lint::display_path;
use apiproof_core::runner::{RunOptions, load_run};
use apiproof_core::save::finish_run;
use apiproof_core::site::{SiteData, build_site};
use apiproof_fixture_server::spawn;
use serde_json::Value;

/// Set this to rewrite the golden snapshot after an intended change.
const UPDATE_ENV: &str = "APIPROOF_UPDATE_SNAPSHOTS";

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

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

/// The site data as canonical JSON, with the version-dependent generator
/// replaced so the snapshot survives version bumps.
fn site_json(data: &SiteData) -> String {
    let mut value = serde_json::to_value(data).unwrap();
    value["generator"] = Value::from("apiproof <version>");
    to_canonical_string(&value)
}

/// A copy of a fixture project's files in a fresh temp directory. Never
/// the fixture itself: other tests run it in place, leaving logs in its
/// `runs/` that would change the durations.
fn copy_fixture(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "apiproof-site-{}-{}",
        std::process::id(),
        NEXT_DIR.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("environments")).unwrap();
    for file in [
        "apiproof.json",
        "collection.json",
        "inventory.json",
        "environments/local.json",
        "environments/local.secrets.json",
    ] {
        let source = fixture(name).join(file);
        if source.is_file() {
            std::fs::copy(source, dir.join(file)).unwrap();
        }
    }
    dir
}

/// Every value in the fixture's secrets file (none if it has no such file).
fn secret_values(name: &str) -> Vec<String> {
    let path = fixture(name).join("environments/local.secrets.json");
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(_) => return Vec::new(),
    };
    let secrets: Value = serde_json::from_str(&text).unwrap();
    let mut values = Vec::new();
    for entry in secrets["values"].as_array().unwrap() {
        values.push(entry["value"].as_str().unwrap().to_string());
    }
    values
}

#[test]
fn basic_matches_the_golden_snapshot() {
    let site = build_site(&copy_fixture("basic")).unwrap();
    assert!(site.warnings.is_empty(), "{:#?}", site.warnings);
    let actual = site_json(&site.data);
    let path = snapshot_path("site-basic.json");
    if std::env::var_os(UPDATE_ENV).is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &actual).unwrap();
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        actual == expected,
        "site data for basic changed; check it, then rerun with {UPDATE_ENV}=1\n{actual}"
    );
}

#[test]
fn every_fixture_builds_without_secrets() {
    for name in ["basic", "folders-vars", "matchers", "postman-export"] {
        let site =
            build_site(&copy_fixture(name)).unwrap_or_else(|errors| panic!("{name}: {errors:#?}"));
        let text = site_json(&site.data);
        for secret in secret_values(name) {
            assert!(
                !text.contains(&secret),
                "{name}: a secret value is in the site data"
            );
        }
        assert_eq!(
            site.data.items.len(),
            text.matches("\"checks_html\"").count(),
            "{name}"
        );
    }
}

#[test]
fn basic_curl_fills_committed_values_only() {
    let site = build_site(&copy_fixture("basic")).unwrap();
    let login = site
        .data
        .items
        .iter()
        .find(|item| item.name == "Login")
        .unwrap();
    let local = &login.curl["local"];
    assert!(
        local.contains("'http://localhost:8787/auth/login'"),
        "{local}"
    );
    assert!(local.contains("\"username\": \"ada\""), "{local}");
    assert!(local.contains("{{password}}"), "{local}");
    assert!(login.curl[""].contains("{{base_url}}"));
}

#[test]
fn files_and_bad_paths_are_errors() {
    let errors = build_site(&fixture("basic/collection.json")).unwrap_err();
    assert_eq!(errors[0].code, "project.not_found");
    let errors = build_site(&fixture("invalid")).unwrap_err();
    assert_eq!(errors[0].code, "project.not_found");
}

#[test]
fn a_bad_inventory_stops_the_build() {
    let dir = copy_fixture("basic");
    std::fs::write(
        dir.join("inventory.json"),
        "{\"version\": \"0.1\", \"endpoints\": [{\"method\": 1}]}\n",
    )
    .unwrap();
    let errors = build_site(&dir).unwrap_err();
    let found: Vec<&str> = errors.iter().map(|error| error.code).collect();
    assert_eq!(
        found,
        [
            "inventory.wrong_type",
            "inventory.field_missing",
            "inventory.field_missing"
        ]
    );
    assert_eq!(errors[0].file, display_path(&dir.join("inventory.json")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_inventory_means_no_source_links() {
    let dir = copy_fixture("basic");
    std::fs::remove_file(dir.join("inventory.json")).unwrap();
    let site = build_site(&dir).unwrap();
    assert!(site.data.items.iter().all(|item| item.source.is_none()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn recorded_results_and_durations_show_up() {
    let server = spawn().await.unwrap();
    let dir = copy_fixture("basic");
    let options = RunOptions {
        vars: vec![("base_url".to_string(), server.base_url())],
        record: true,
        ..RunOptions::default()
    };
    let plan = load_run(&dir, &options).unwrap();
    let output = execute(&plan, false).await;
    let report = finish_run(
        &plan,
        output,
        UNIX_EPOCH + Duration::from_secs(1_796_206_500),
    );
    assert_eq!(report.exit_code, 0, "{report:#?}");

    let site = build_site(&dir).unwrap();
    let data = &site.data;
    let summary = data.summary.as_ref().unwrap();
    assert_eq!((summary.passed, summary.failed), (Some(5), Some(0)));
    assert_eq!(
        data.durations_from.as_deref(),
        Some("2026-12-02T10-15-00Z.json")
    );
    let create = data
        .items
        .iter()
        .find(|item| item.name == "Create user")
        .unwrap();
    let meta = create.meta.as_ref().unwrap();
    assert_eq!(meta.result.as_deref(), Some("pass"));
    assert_eq!(meta.last_verified.as_deref(), Some("2026-12-02T10:15:00Z"));
    assert!(create.duration_ms.is_some());
    assert_eq!(create.examples.len(), 1);
    assert_eq!(create.examples[0].code, Some(201));
    assert!(
        create.examples[0]
            .body
            .as_deref()
            .unwrap()
            .contains("\"<volatile>\"")
    );
    let text = site_json(data);
    for secret in secret_values("basic") {
        assert!(
            !text.contains(&secret),
            "a secret value is in the site data"
        );
    }
    assert!(!text.contains(apiproof_fixture_server::TOKEN));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn secrets_files_are_never_opened() {
    let dir = copy_fixture("basic");
    std::fs::write(dir.join("environments/local.secrets.json"), "{ not json").unwrap();
    let site = build_site(&dir).unwrap();
    assert!(site.warnings.is_empty(), "{:#?}", site.warnings);
    let _ = std::fs::remove_dir_all(&dir);
}
