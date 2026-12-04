//! `run --record` and the run log against the fixture server (docs/SPEC.md
//! §14.5, §14.6): recording is stable, secrets never reach the disk, and a
//! plain run leaves the collection alone. Never touches the network.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use apiproof_core::execute::execute;
use apiproof_core::record::ExampleChange;
use apiproof_core::report::RunReport;
use apiproof_core::runner::{RunOptions, load_run};
use apiproof_core::save::finish_run;
use apiproof_fixture_server::{PASSWORD, TOKEN, refused_port, spawn};
use serde_json::Value;

/// 2026-12-02T10:15:00Z
const FIRST_RUN: u64 = 1_796_206_500;

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(rel)
}

/// A copy of a fixture project in a fresh temp directory.
fn copy_fixture(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "apiproof-record-{}-{}",
        std::process::id(),
        NEXT_DIR.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("environments")).unwrap();
    for file in [
        "apiproof.json",
        "collection.json",
        "environments/local.json",
        "environments/local.secrets.json",
    ] {
        std::fs::copy(fixture(name).join(file), dir.join(file)).unwrap();
    }
    dir
}

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

fn options(base_url: &str, record: bool) -> RunOptions {
    RunOptions {
        vars: vec![("base_url".to_string(), base_url.to_string())],
        record,
        ..RunOptions::default()
    }
}

/// Loads, runs and finishes a project, as the CLI does.
async fn run(dir: &Path, options: &RunOptions, now: SystemTime) -> RunReport {
    let plan = match load_run(dir, options) {
        Ok(plan) => plan,
        Err(problems) => panic!("{problems:#?}"),
    };
    let output = execute(&plan, false).await;
    finish_run(&plan, output, now)
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn collection(dir: &Path) -> Value {
    serde_json::from_str(&read(&dir.join("collection.json"))).unwrap()
}

/// Every file under `dir`, recursively.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(files_under(&path));
        } else {
            files.push(path);
        }
    }
    files
}

#[tokio::test]
async fn recording_twice_changes_nothing() {
    let server = spawn().await.unwrap();
    let dir = copy_fixture("basic");
    let options = options(&server.base_url(), true);

    let first = run(&dir, &options, at(FIRST_RUN)).await;
    assert_eq!(first.exit_code, 0, "{first:#?}");
    let changes: Vec<_> = first.items.iter().map(|item| item.example).collect();
    assert_eq!(changes, vec![Some(ExampleChange::Added); 5]);
    let after_first = read(&dir.join("collection.json"));

    // Same server, so the second run creates a different user ID: the
    // volatile paths and header keep the examples identical anyway.
    let second = run(&dir, &options, at(FIRST_RUN + 3600)).await;
    let changes: Vec<_> = second.items.iter().map(|item| item.example).collect();
    assert_eq!(changes, vec![Some(ExampleChange::Unchanged); 5]);
    assert_eq!(read(&dir.join("collection.json")), after_first);

    let tree = collection(&dir);
    let created = &tree["item"][2]["response"][0];
    assert_eq!(created["name"], "201 Created");
    assert_eq!(created["originalRequest"]["url"], "{{base_url}}/users");
    assert!(
        created["body"]
            .as_str()
            .unwrap()
            .contains("\"id\": \"<volatile>\"")
    );
    assert_eq!(
        tree["item"][2]["x-meta"],
        serde_json::json!({ "last_verified": "2026-12-02T10:15:00Z", "result": "pass" })
    );
    assert_eq!(
        tree["x-meta"],
        serde_json::json!({ "env": "local", "passed": 5, "failed": 0 })
    );
}

#[tokio::test]
async fn secrets_never_reach_the_disk() {
    let server = spawn().await.unwrap();
    let dir = copy_fixture("basic");
    let report = run(&dir, &options(&server.base_url(), true), at(FIRST_RUN)).await;
    assert_eq!(report.exit_code, 0, "{report:#?}");
    let log = report.log.expect("a run log is written");
    assert!(read(Path::new(&log)).contains("<redacted>"));
    for file in files_under(&dir) {
        // The secrets file is the one place the password belongs.
        if file.to_string_lossy().ends_with(".secrets.json") {
            continue;
        }
        let text = read(&file);
        assert!(!text.contains(TOKEN), "{} holds the token", file.display());
        assert!(
            !text.contains(PASSWORD),
            "{} holds the password",
            file.display()
        );
    }
}

#[tokio::test]
async fn a_plain_run_only_writes_the_log() {
    let server = spawn().await.unwrap();
    let dir = copy_fixture("basic");
    let before = read(&dir.join("collection.json"));
    let report = run(&dir, &options(&server.base_url(), false), at(FIRST_RUN)).await;
    assert_eq!(report.exit_code, 0);
    assert_eq!(read(&dir.join("collection.json")), before);
    assert!(report.items.iter().all(|item| item.example.is_none()));
    let log = report.log.unwrap();
    assert!(log.ends_with("runs/2026-12-02T10-15-00Z.json"), "{log}");
    let logged: Value = serde_json::from_str(&read(Path::new(&log))).unwrap();
    assert_eq!(logged["started"], "2026-12-02T10:15:00Z");
    assert_eq!(logged["items"][0]["response"]["status"], 200);
    assert_eq!(logged["items"][1]["request"]["method"], "POST");
}

#[tokio::test]
async fn a_failing_item_keeps_its_last_verified_date() {
    let server = spawn().await.unwrap();
    let dir = copy_fixture("basic");
    run(&dir, &options(&server.base_url(), true), at(FIRST_RUN)).await;

    // Break the 404 item's assertion, and record again an hour later.
    let broken = read(&dir.join("collection.json")).replace("\"status\": 404", "\"status\": 200");
    std::fs::write(dir.join("collection.json"), broken).unwrap();
    let report = run(
        &dir,
        &options(&server.base_url(), true),
        at(FIRST_RUN + 3600),
    )
    .await;
    assert_eq!(report.exit_code, 1);

    let tree = collection(&dir);
    assert_eq!(
        tree["item"][4]["x-meta"],
        serde_json::json!({ "last_verified": "2026-12-02T10:15:00Z", "result": "fail" })
    );
    assert_eq!(
        tree["x-meta"],
        serde_json::json!({ "env": "local", "passed": 4, "failed": 1 })
    );
}

#[tokio::test]
async fn recording_keeps_a_postman_export_intact() {
    let server = spawn().await.unwrap();
    let dir = copy_fixture("postman-export");
    let before = collection(&dir);
    let report = run(&dir, &options(&server.base_url(), true), at(FIRST_RUN)).await;
    let after = collection(&dir);
    // Unknown root keys keep their place; x-meta is appended at the end.
    let before_keys: Vec<&String> = before.as_object().unwrap().keys().collect();
    let after_keys: Vec<&String> = after.as_object().unwrap().keys().collect();
    assert_eq!(&after_keys[..before_keys.len()], &before_keys[..]);
    assert_eq!(after_keys.last().unwrap().as_str(), "x-meta");
    assert!(report.log.is_some());
}

#[tokio::test]
async fn recording_against_a_server_that_is_down_changes_nothing() {
    let server = spawn().await.unwrap();
    let dir = copy_fixture("basic");
    run(&dir, &options(&server.base_url(), true), at(FIRST_RUN)).await;
    let recorded = read(&dir.join("collection.json"));

    // Nothing listens here: Health and Login are network errors, and the
    // items that need Login's token fail without being sent.
    let refused = refused_port().unwrap();
    let dead = refused.base_url();
    let report = run(&dir, &options(&dead, true), at(FIRST_RUN + 3600)).await;
    assert_eq!(report.exit_code, 3);
    assert_eq!(read(&dir.join("collection.json")), recorded);
}
