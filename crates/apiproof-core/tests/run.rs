//! `run` against the fixture server: the fixture suites pass, failures carry
//! expected/found with their location, and safety rules hold. Never touches
//! the network: every request goes to a spawned `127.0.0.1` server.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use apiproof_core::diagnostic::{Diagnostic, codes};
use apiproof_core::execute::execute;
use apiproof_core::report::{Outcome, RunReport, to_junit};
use apiproof_core::runner::{RunOptions, load_run};
use apiproof_fixture_server::{PASSWORD, spawn};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(rel)
}

fn options_for(base_url: &str) -> RunOptions {
    RunOptions {
        vars: vec![("base_url".to_string(), base_url.to_string())],
        ..RunOptions::default()
    }
}

/// Loads and runs a project, panicking with the diagnostics if it doesn't load.
async fn run(path: &Path, options: &RunOptions) -> RunReport {
    let plan = match load_run(path, options) {
        Ok(plan) => plan,
        Err(problems) => panic!("{problems:#?}"),
    };
    execute(&plan, false).await
}

/// The diagnostics from a run that fails before sending.
fn preflight_errors(path: &Path, options: &RunOptions) -> Vec<Diagnostic> {
    match load_run(path, options) {
        Ok(plan) => panic!(
            "expected preflight errors, got a plan for {} items",
            plan.items.len()
        ),
        Err(problems) => problems,
    }
}

fn outcomes(report: &RunReport) -> Vec<(&str, Outcome)> {
    report
        .items
        .iter()
        .map(|item| (item.item_path.as_str(), item.outcome))
        .collect()
}

fn assert_all_passed(report: &RunReport) {
    let failures: Vec<_> = report
        .items
        .iter()
        .filter(|item| item.outcome != Outcome::Passed)
        .collect();
    assert!(failures.is_empty(), "{failures:#?}");
    assert_eq!(report.exit_code, 0);
}

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

/// A fresh project directory with the basic fixture's config and
/// environments, and the given collection.
fn temp_project(collection: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "apiproof-run-{}-{}",
        std::process::id(),
        NEXT_DIR.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("environments")).unwrap();
    let basic = fixture("basic");
    for file in [
        "apiproof.json",
        "environments/local.json",
        "environments/local.secrets.json",
    ] {
        std::fs::copy(basic.join(file), dir.join(file)).unwrap();
    }
    std::fs::write(dir.join("collection.json"), collection).unwrap();
    dir
}

/// A collection with one item per `(name, request JSON, x-assert JSON)`.
fn collection(items: &[(&str, &str, &str)]) -> String {
    let items: Vec<String> = items
        .iter()
        .map(|(name, request, assert)| {
            format!(r#"{{"name": "{name}", "request": {request}, "x-assert": {assert}}}"#)
        })
        .collect();
    format!(
        r#"{{"info": {{"name": "Temp", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"}}, "item": [{}]}}"#,
        items.join(", ")
    )
}

#[tokio::test]
async fn basic_fixture_passes() {
    let server = spawn().await.unwrap();
    let report = run(&fixture("basic"), &options_for(&server.base_url())).await;
    assert_all_passed(&report);
    assert_eq!(report.passed, 5);
    assert_eq!(report.items[1].captured, ["token"]);
    assert_eq!(report.items[2].status, Some(201));
}

#[tokio::test]
async fn folders_vars_fixture_passes() {
    let server = spawn().await.unwrap();
    let report = run(&fixture("folders-vars"), &options_for(&server.base_url())).await;
    assert_all_passed(&report);
}

#[tokio::test]
async fn matchers_fixture_passes() {
    let server = spawn().await.unwrap();
    let report = run(&fixture("matchers"), &options_for(&server.base_url())).await;
    assert_all_passed(&report);
}

#[tokio::test]
async fn cli_var_beats_environment() {
    let server = spawn().await.unwrap();
    let mut options = options_for(&server.base_url());
    options
        .vars
        .push(("client_name".to_string(), "from-cli".to_string()));
    options.items = vec!["Precedence/Echo variables".to_string()];
    let report = run(&fixture("folders-vars"), &options).await;
    let failure = &report.items[0].failures[0].diagnostic;
    assert_eq!(failure.code, codes::CHECK_BODY);
    assert_eq!(failure.found.as_deref(), Some("\"from-cli\""));
}

#[tokio::test]
async fn failing_assertion_points_at_the_matcher() {
    let server = spawn().await.unwrap();
    let text = std::fs::read_to_string(fixture("basic/collection.json"))
        .unwrap()
        .replace(
            "\"$.email\": \"ada@example.com\"",
            "\"$.email\": \"bob@example.com\"",
        );
    let dir = temp_project(&text);
    let report = run(&dir, &options_for(&server.base_url())).await;
    assert_eq!(report.exit_code, 1);
    let create = &report.items[2];
    assert_eq!(create.outcome, Outcome::Failed);
    let failure = &create.failures[0].diagnostic;
    assert_eq!(failure.code, codes::CHECK_BODY);
    assert_eq!(failure.item_path, "Create user");
    assert_eq!(failure.field, "x-assert.body[\"$.email\"]");
    assert_eq!(failure.expected.as_deref(), Some("\"bob@example.com\""));
    assert_eq!(failure.found.as_deref(), Some("\"ada@example.com\""));
    assert!(failure.file.ends_with("collection.json"));
    assert_eq!((failure.line, failure.column), (Some(88), Some(11)));
    // Later items still run, with the capture from the failing item.
    assert_eq!(report.items[3].outcome, Outcome::Passed);
}

#[tokio::test]
async fn bail_stops_after_the_first_failure() {
    let server = spawn().await.unwrap();
    let text = collection(&[
        (
            "Wrong status",
            r#""{{base_url}}/health""#,
            r#"{"status": 500}"#,
        ),
        ("Health", r#""{{base_url}}/health""#, r#"{"status": 200}"#),
    ]);
    let dir = temp_project(&text);
    let mut options = options_for(&server.base_url());
    options.bail = true;
    let report = run(&dir, &options).await;
    assert_eq!(
        outcomes(&report),
        [
            ("Wrong status", Outcome::Failed),
            ("Health", Outcome::NotRun)
        ]
    );
    assert_eq!(report.exit_code, 1);
}

#[tokio::test]
async fn connection_refused_is_a_network_error() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let report = run(&fixture("basic"), &options_for(&base_url)).await;
    assert_eq!(report.exit_code, 3);
    assert_eq!(report.items[0].outcome, Outcome::NetworkError);
    assert_eq!(
        report.items[0].failures[0].diagnostic.code,
        codes::HTTP_CONNECT
    );
}

#[tokio::test]
async fn slow_responses_time_out() {
    let server = spawn().await.unwrap();
    let dir = temp_project(&collection(&[(
        "Slow",
        r#""{{base_url}}/slow?ms=3000""#,
        r#"{"status": 200}"#,
    )]));
    let mut options = options_for(&server.base_url());
    options.timeout_secs = 1;
    let report = run(&dir, &options).await;
    assert_eq!(
        report.items[0].failures[0].diagnostic.code,
        codes::HTTP_TIMEOUT
    );
    assert_eq!(report.exit_code, 3);
}

#[tokio::test]
async fn redirects_are_off_unless_asked_for() {
    let server = spawn().await.unwrap();
    let dir = temp_project(&collection(&[(
        "Redirect",
        r#""{{base_url}}/redirect""#,
        r#"{"status": 302}"#,
    )]));
    let options = options_for(&server.base_url());
    assert_all_passed(&run(&dir, &options).await);
    let mut following = options.clone();
    following.follow_redirects = true;
    let report = run(&dir, &following).await;
    assert_eq!(report.items[0].status, Some(200));
}

#[tokio::test]
async fn hosts_outside_allowed_hosts_are_refused() {
    let problems = preflight_errors(&fixture("basic"), &options_for("http://api.example.com"));
    // "Get user" uses a captured {{user_id}}, so its host is checked when it runs.
    assert_eq!(problems.len(), 4);
    assert!(
        problems
            .iter()
            .all(|problem| problem.code == codes::RUN_HOST_NOT_ALLOWED)
    );
    assert_eq!(problems[0].field, "request.url");
    assert!(
        problems[0]
            .hint
            .as_deref()
            .unwrap()
            .contains("--allow-host api.example.com")
    );
}

#[tokio::test]
async fn unsafe_methods_on_remote_hosts_need_confirmation() {
    let dir = temp_project(&collection(&[(
        "Patch",
        r#"{"method": "PATCH", "url": "{{base_url}}/users/1"}"#,
        r#"{"status": 200}"#,
    )]));
    let mut options = options_for("http://api.example.com");
    options.allow_hosts = vec!["api.example.com".to_string()];
    let plan = load_run(&dir, &options).unwrap();
    let confirmations = plan.confirmations();
    assert_eq!(confirmations.len(), 1);
    assert_eq!(confirmations[0].method, "PATCH");
    let errors = plan.confirmation_errors(&confirmations);
    assert_eq!(errors[0].code, codes::RUN_CONFIRMATION_REQUIRED);
    assert!(errors[0].line.is_some());

    options.yes = true;
    assert!(load_run(&dir, &options).unwrap().confirmations().is_empty());
}

#[tokio::test]
async fn filters_select_items() {
    let server = spawn().await.unwrap();
    let mut options = options_for(&server.base_url());
    options.folders = vec!["Admin".to_string()];
    options.items = vec!["Auth/Login (form)".to_string()];
    let report = run(&fixture("folders-vars"), &options).await;
    let paths: Vec<&str> = report
        .items
        .iter()
        .map(|item| item.item_path.as_str())
        .collect();
    assert_eq!(
        paths,
        ["Auth/Login (form)", "Users/Admin/List users (URL object)"]
    );
}

#[test]
fn unmatched_filter_suggests_a_name() {
    let mut options = options_for("http://localhost:1");
    options.folders = vec!["Usres".to_string()];
    let problems = preflight_errors(&fixture("folders-vars"), &options);
    assert_eq!(problems[0].code, codes::RUN_FILTER_NO_MATCH);
    assert_eq!(
        problems[0].hint.as_deref(),
        Some("did you mean `--folder \"Users\"`?")
    );
}

#[test]
fn unresolved_variable_names_the_capturing_item() {
    let mut options = options_for("http://localhost:1");
    options.items = vec!["Get user".to_string()];
    let problems = preflight_errors(&fixture("basic"), &options);
    let fields: Vec<&str> = problems
        .iter()
        .map(|problem| problem.field.as_str())
        .collect();
    assert_eq!(fields, ["request.url", "x-assert.body[\"$.id\"]"]);
    let problem = &problems[0];
    assert_eq!(problem.code, codes::VARIABLE_UNRESOLVED);
    assert_eq!(problem.field, "request.url");
    assert_eq!(
        problem.hint.as_deref(),
        Some("\"Create user\" captures it but isn't selected; add --item \"Create user\"")
    );
    assert!(problem.line.is_some());
}

#[test]
fn unknown_environment_lists_the_available_ones() {
    let mut options = options_for("http://localhost:1");
    options.env = Some("lcoal".to_string());
    let problems = preflight_errors(&fixture("basic"), &options);
    assert_eq!(problems[0].code, codes::ENV_NOT_FOUND);
    assert_eq!(
        problems[0].hint.as_deref(),
        Some("did you mean `--env local`?")
    );
}

#[test]
fn a_single_file_is_not_a_project() {
    let problems = preflight_errors(&fixture("basic/collection.json"), &RunOptions::default());
    assert_eq!(problems[0].code, codes::PROJECT_NOT_FOUND);
}

#[tokio::test]
async fn secrets_never_reach_the_report() {
    let server = spawn().await.unwrap();
    let dir = temp_project(&collection(&[(
        "Echo secret",
        r#"{"method": "POST", "url": "{{base_url}}/echo?p={{password}}", "body": {"mode": "raw", "raw": "{{password}}"}}"#,
        r#"{"body": {"$.body": "something else"}}"#,
    )]));
    let report = run(&dir, &options_for(&server.base_url())).await;
    assert_eq!(report.exit_code, 1);
    let json = serde_json::to_string(&report).unwrap();
    let junit = to_junit(&report);
    assert!(!json.contains(PASSWORD), "{json}");
    assert!(!junit.contains(PASSWORD), "{junit}");
    assert!(json.contains("<redacted>"));
}

#[tokio::test]
async fn unsupported_body_fails_the_item_without_sending() {
    let server = spawn().await.unwrap();
    let dir = temp_project(&collection(&[(
        "Upload",
        r#"{"method": "POST", "url": "{{base_url}}/echo", "body": {"mode": "formdata", "formdata": []}}"#,
        r#"{"status": 200}"#,
    )]));
    let report = run(&dir, &options_for(&server.base_url())).await;
    let failure = &report.items[0].failures[0].diagnostic;
    assert_eq!(failure.code, codes::RUN_BODY_UNSUPPORTED);
    assert_eq!(report.items[0].status, None);
}
