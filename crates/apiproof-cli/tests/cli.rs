//! End-to-end tests of the `apiproof` binary.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

fn apiproof(args: &[&str], cwd: Option<&Path>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_apiproof"));
    // No terminal on stdin, so `run` never prompts for confirmation.
    cmd.args(args).stdin(Stdio::null());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd.output().expect("run apiproof")
}

fn fixture(rel: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(rel)
        .to_string_lossy()
        .into_owned()
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A copy of a fixture project in a fresh temp directory, because every
/// `run` writes a log into the project's `runs/`.
fn copy_project(name: &str, fixture_name: &str) -> PathBuf {
    let project = temp_dir(name);
    std::fs::create_dir_all(project.join("environments")).unwrap();
    for file in [
        "apiproof.json",
        "collection.json",
        "environments/local.json",
        "environments/local.secrets.json",
    ] {
        std::fs::copy(
            Path::new(&fixture(fixture_name)).join(file),
            project.join(file),
        )
        .unwrap();
    }
    let inventory = Path::new(&fixture(fixture_name)).join("inventory.json");
    if inventory.is_file() {
        std::fs::copy(inventory, project.join("inventory.json")).unwrap();
    }
    project
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

#[test]
fn lint_exit_codes() {
    for (path, code) in [
        ("basic", 0),
        ("postman-export", 0),
        ("invalid/bad-status.json", 2),
        ("invalid/not-json.json", 2),
        ("invalid/missing-url.json", 2),
    ] {
        let out = apiproof(&["lint", &fixture(path)], None);
        assert_eq!(out.status.code(), Some(code), "{path}: {}", stdout(&out));
    }
}

#[test]
fn lint_human_output_has_location_and_fix() {
    let out = apiproof(&["lint", &fixture("invalid/unknown-operator.json")], None);
    let text = stdout(&out);
    assert!(text.contains(
        "error[assert.unknown_operator]: Unknown operator: x-assert.body[\"$.status\"].between: unknown matcher operator \"between\""
    ), "{text}");
    assert!(text.contains("unknown-operator.json:16:13"), "{text}");
    assert!(text.contains("  hint: "), "{text}");
    assert!(text.contains("failed: 1 error, 0 warnings"), "{text}");
}

#[test]
fn lint_json_is_parseable_and_deterministic() {
    let args = [
        "lint",
        &fixture("invalid/wrong-argument-type.json"),
        "--format",
        "json",
    ];
    let a = apiproof(&args, None);
    let b = apiproof(&args, None);
    assert_eq!(a.status.code(), Some(2));
    assert_eq!(stdout(&a), stdout(&b));
    assert!(stdout(&a).ends_with("}\n"));
    let v: Value = serde_json::from_str(&stdout(&a)).unwrap();
    assert_eq!(v["errors"], 2);
    assert_eq!(v["warnings"], 0);
    let d = &v["diagnostics"][0];
    for key in [
        "severity",
        "code",
        "message",
        "file",
        "line",
        "column",
        "item_path",
        "item_index",
        "field",
        "pointer",
        "expected",
        "found",
        "hint",
        "spec",
    ] {
        assert!(d.get(key).is_some(), "missing {key} in {d}");
    }
    assert_eq!(d["code"], "assert.wrong_argument");
}

#[test]
fn usage_errors_are_diagnostics_too() {
    let out = apiproof(&["lnt"], None);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("error[cli.unknown_command]"), "{err}");
    assert!(err.contains("did you mean `apiproof lint`?"), "{err}");

    let out = apiproof(&["lint", "--formt", "x", "--format", "json"], None);
    assert_eq!(out.status.code(), Some(2));
    let v: Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["diagnostics"][0]["code"], "cli.unknown_option");
    assert_eq!(v["diagnostics"][0]["hint"], "did you mean --format?");

    let out = apiproof(&["lint", "--format", "xml"], None);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("cli.bad_value")
    );
}

#[test]
fn help_and_version() {
    assert!(stdout(&apiproof(&["--help"], None)).contains("COMMANDS:"));
    assert!(stdout(&apiproof(&["lint", "--help"], None)).contains("--format"));
    assert!(stdout(&apiproof(&["init", "-h"], None)).contains("--name"));
    assert!(stdout(&apiproof(&["-V"], None)).starts_with("apiproof "));
    assert!(stdout(&apiproof(&["inventory", "--help"], None)).contains("--json"));
    assert!(stdout(&apiproof(&["add", "--help"], None)).contains("--folder"));
    assert!(stdout(&apiproof(&["coverage", "-h"], None)).contains("apiproof add"));
}

#[test]
fn init_creates_a_project_that_lints_clean() {
    let root = temp_dir("init");
    std::fs::write(root.join(".gitignore"), "target").unwrap();

    let out = apiproof(&["init", "--name", "Demo API"], Some(&root));
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    for f in [
        "apiproof.json",
        "collection.json",
        "environments/local.json",
        "environments/local.secrets.json",
        "inventory.json",
    ] {
        let path = root.join(".apiproof").join(f);
        let text = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{f} missing"));
        assert!(
            text.ends_with("}\n") && !text.contains('\t') && !text.contains('\r'),
            "{f} not canonical"
        );
    }
    assert!(!root.join(".apiproof/runs").exists());
    let collection = std::fs::read_to_string(root.join(".apiproof/collection.json")).unwrap();
    assert!(collection.contains("\"name\": \"Demo API\""));
    assert_eq!(
        std::fs::read_to_string(root.join(".gitignore")).unwrap(),
        "target\n\n# apiproof\n.apiproof/environments/*.secrets.json\n.apiproof/runs/\n.apiproof/site/\n"
    );

    let lint = apiproof(&["lint"], Some(&root));
    assert_eq!(lint.status.code(), Some(0), "{}", stdout(&lint));
    assert!(stdout(&lint).contains("ok: no problems found"));

    // A second run changes nothing.
    let before = std::fs::read_to_string(root.join(".gitignore")).unwrap();
    let again = apiproof(&["init", "--format", "json"], Some(&root));
    assert_eq!(again.status.code(), Some(0));
    let v: Value = serde_json::from_str(&stdout(&again)).unwrap();
    assert_eq!(v["created"], serde_json::json!([]));
    assert_eq!(v["skipped"].as_array().unwrap().len(), 5);
    assert_eq!(v["gitignore_added"], serde_json::json!([]));
    assert_eq!(
        std::fs::read_to_string(root.join(".gitignore")).unwrap(),
        before
    );
    assert!(collection == std::fs::read_to_string(root.join(".apiproof/collection.json")).unwrap());
}

#[test]
fn init_defaults_name_to_directory_and_reports_bad_root() {
    let root = temp_dir("init-default");
    let out = apiproof(&["init", root.to_str().unwrap()], None);
    assert_eq!(out.status.code(), Some(0));
    let config = std::fs::read_to_string(root.join(".apiproof/apiproof.json")).unwrap();
    assert!(
        config.contains("\"name\": \"cli-init-default\""),
        "{config}"
    );

    let out = apiproof(&["init", "does/not/exist", "--format", "json"], None);
    assert_eq!(out.status.code(), Some(2));
    let v: Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["diagnostics"][0]["code"], "init.root_not_found");
}

/// Starts a fixture server on a background thread and returns its base URL.
/// The server lives until the test process exits.
fn fixture_server() -> String {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let server = apiproof_fixture_server::spawn().await.unwrap();
            sender.send(server.base_url()).unwrap();
            std::future::pending::<()>().await;
        });
    });
    receiver.recv().unwrap()
}

fn json(o: &Output) -> Value {
    serde_json::from_str(&stdout(o)).unwrap_or_else(|e| panic!("{e}: {}", stdout(o)))
}

#[test]
fn run_basic_passes() {
    let base_url = format!("base_url={}", fixture_server());
    let project = copy_project("run-basic", "basic");
    let out = apiproof(
        &["run", project.to_str().unwrap(), "--var", &base_url],
        None,
    );
    let text = stdout(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains("PASS  POST    Create user  201"), "{text}");
    assert!(text.contains("log: "), "{text}");
    assert!(
        text.contains("passed: 5 passed, 0 failed, 0 network errors, 0 not run"),
        "{text}"
    );
}

#[test]
fn run_json_report() {
    let base_url = format!("base_url={}", fixture_server());
    let project = copy_project("run-json", "basic");
    let out = apiproof(
        &[
            "run",
            project.to_str().unwrap(),
            "--var",
            &base_url,
            "--item",
            "Health",
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(out.status.code(), Some(0));
    let report = json(&out);
    assert_eq!(report["exit_code"], 0);
    assert_eq!(report["env"], "local");
    assert_eq!(report["items"][0]["item_path"], "Health");
    assert_eq!(report["items"][0]["outcome"], "passed");
    assert_eq!(report["items"][0]["status"], 200);
    assert!(report["items"][0].get("example").is_none());
    let log = report["log"].as_str().unwrap();
    assert!(Path::new(log).is_file(), "{log}");
}

#[test]
fn run_record_saves_examples_and_reports_them() {
    let base_url = format!("base_url={}", fixture_server());
    let project = copy_project("run-record", "basic");
    let args = [
        "run",
        project.to_str().unwrap(),
        "--var",
        &base_url,
        "--record",
        "--format",
        "json",
    ];
    let first = apiproof(&args, None);
    assert_eq!(first.status.code(), Some(0), "{}", stdout(&first));
    let report = json(&first);
    assert_eq!(report["items"][0]["example"], "added");
    let after_first = std::fs::read_to_string(project.join("collection.json")).unwrap();
    assert!(after_first.contains("\"200 OK\""), "{after_first}");

    let second = apiproof(&args, None);
    assert_eq!(json(&second)["items"][2]["example"], "unchanged");
    let after_second = std::fs::read_to_string(project.join("collection.json")).unwrap();
    assert_eq!(after_first, after_second);

    let human = apiproof(&args[..5], None);
    assert!(
        stdout(&human).contains("recorded: 0 added, 0 updated, 5 unchanged"),
        "{}",
        stdout(&human)
    );
}

#[test]
fn run_failure_writes_junit_and_exits_1() {
    let base_url = format!("base_url={}", fixture_server());
    let dir = temp_dir("run-failure");
    let project = dir.join("project");
    std::fs::create_dir_all(project.join("environments")).unwrap();
    for file in [
        "apiproof.json",
        "environments/local.json",
        "environments/local.secrets.json",
    ] {
        std::fs::copy(Path::new(&fixture("basic")).join(file), project.join(file)).unwrap();
    }
    let collection = std::fs::read_to_string(fixture("basic/collection.json"))
        .unwrap()
        .replace("\"status\": 404", "\"status\": 200");
    std::fs::write(project.join("collection.json"), collection).unwrap();
    let junit = dir.join("report.xml");
    let out = apiproof(
        &[
            "run",
            project.to_str().unwrap(),
            "--var",
            &base_url,
            "--junit",
            junit.to_str().unwrap(),
        ],
        None,
    );
    let text = stdout(&out);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("FAIL  GET     Get missing user  404"),
        "{text}"
    );
    assert!(
        text.contains(
            "error[check.status]: Get missing user: x-assert.status: expected status 200, got 404"
        ),
        "{text}"
    );
    let xml = std::fs::read_to_string(&junit).unwrap();
    assert!(xml.contains("<failure type=\"check.status\""), "{xml}");
    assert!(!xml.contains("correct-horse"), "{xml}");
}

#[test]
fn run_network_error_exits_3() {
    let refused = apiproof_fixture_server::refused_port().unwrap();
    let base_url = format!("base_url={}", refused.base_url());
    let project = copy_project("run-network", "basic");
    let out = apiproof(
        &[
            "run",
            project.to_str().unwrap(),
            "--var",
            &base_url,
            "--bail",
        ],
        None,
    );
    let text = stdout(&out);
    assert_eq!(out.status.code(), Some(3), "{text}");
    assert!(text.contains("error[http.connect]"), "{text}");
    assert!(
        text.contains("SKIP  POST    Login  (not run: --bail)"),
        "{text}"
    );
}

#[test]
fn run_refuses_unconfirmed_remote_changes() {
    let dir = temp_dir("run-confirm");
    std::fs::create_dir_all(dir.join("environments")).unwrap();
    for file in ["apiproof.json", "environments/local.json"] {
        std::fs::copy(Path::new(&fixture("basic")).join(file), dir.join(file)).unwrap();
    }
    let collection = r#"{"info": {"name": "Remote", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"}, "item": [{"name": "Delete", "request": {"method": "DELETE", "url": "{{base_url}}/users/1"}}]}"#;
    std::fs::write(dir.join("collection.json"), collection).unwrap();
    let out = apiproof(
        &[
            "run",
            dir.to_str().unwrap(),
            "--var",
            "base_url=http://api.example.com",
            "--allow-host",
            "api.example.com",
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(out.status.code(), Some(2));
    let report = json(&out);
    assert_eq!(
        report["diagnostics"][0]["code"],
        "run.confirmation_required"
    );
    assert_eq!(
        report["diagnostics"][0]["hint"],
        "re-run with --yes if changing data on this host is intended"
    );
}

#[test]
fn run_usage_errors_are_diagnostics() {
    for (args, code) in [
        (vec!["run", "--var", "no-equals-sign"], "cli.bad_value"),
        (vec!["run", "--timeout", "0"], "cli.bad_value"),
        (vec!["run", "--bial"], "cli.unknown_option"),
    ] {
        let mut args = args.clone();
        args.extend(["--format", "json"]);
        let out = apiproof(&args, None);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert_eq!(json(&out)["diagnostics"][0]["code"], code, "{args:?}");
    }
    let out = apiproof(&["run", "--bial", "--format", "json"], None);
    assert_eq!(json(&out)["diagnostics"][0]["hint"], "did you mean --bail?");
}

#[test]
fn build_writes_the_site_and_reports_json() {
    let project = copy_project("build", "basic");
    let out = apiproof(
        &["build", project.to_str().unwrap(), "--format", "json"],
        None,
    );
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    let report = json(&out);
    assert_eq!(
        report["files"],
        serde_json::json!(["index.html", "app.js", "app.css", ".nojekyll"])
    );
    assert_eq!(report["warnings"], serde_json::json!([]));
    let index = std::fs::read_to_string(project.join("site/index.html")).unwrap();
    assert!(index.contains("id=\"site-data\""));

    let custom = project.join("public");
    let out = apiproof(
        &[
            "build",
            project.to_str().unwrap(),
            "--out",
            custom.to_str().unwrap(),
        ],
        None,
    );
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout(&out).contains("wrote "), "{}", stdout(&out));
    assert!(custom.join("app.js").is_file());
}

#[test]
fn build_and_serve_stop_on_lint_errors() {
    let project = copy_project("viewer-invalid", "basic");
    std::fs::write(project.join("collection.json"), "{").unwrap();
    for command in ["build", "serve"] {
        let out = apiproof(
            &[command, project.to_str().unwrap(), "--format", "json"],
            None,
        );
        assert_eq!(out.status.code(), Some(2), "{command}");
        assert_eq!(
            json(&out)["diagnostics"][0]["code"],
            "json.syntax",
            "{command}"
        );
    }
    let out = apiproof(&["build", project.to_str().unwrap()], None);
    assert!(
        stdout(&out).contains("nothing was built"),
        "{}",
        stdout(&out)
    );
}

#[test]
fn viewer_usage_errors_are_diagnostics() {
    for (args, code) in [
        (vec!["serve", "--port", "70000"], "cli.bad_value"),
        (vec!["serve", "--prot", "1"], "cli.unknown_option"),
        (vec!["build", "a", "b"], "cli.unexpected_argument"),
    ] {
        let mut args = args.clone();
        args.extend(["--format", "json"]);
        let out = apiproof(&args, None);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert_eq!(json(&out)["diagnostics"][0]["code"], code, "{args:?}");
    }
    let help = stdout(&apiproof(&["--help"], None));
    assert!(help.contains("serve") && help.contains("build"), "{help}");
}

#[test]
fn export_postman_writes_scripts_and_guards_the_collection() {
    let project = copy_project("export-postman", "basic");
    let out_file = project.join("postman/collection.json");
    let out = apiproof(
        &[
            "export-postman",
            project.to_str().unwrap(),
            "--out",
            out_file.to_str().unwrap(),
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    let report = json(&out);
    assert_eq!(report["items"], 5);
    assert_eq!(report["scripts"], 5);
    let written = std::fs::read_to_string(&out_file).unwrap();
    assert!(written.contains("pm.test("), "{written}");
    assert!(written.contains("x-assert"));
    assert!(
        !written.contains("correct-horse"),
        "a secret reached the export"
    );

    let stripped = project.join("stripped.json");
    let out = apiproof(
        &[
            "export-postman",
            project.to_str().unwrap(),
            "--out",
            stripped.to_str().unwrap(),
            "--strip-extensions",
        ],
        None,
    );
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout(&out).contains("wrote "), "{}", stdout(&out));
    let written = std::fs::read_to_string(&stripped).unwrap();
    assert!(!written.contains("\"x-"), "{written}");

    let collection = project.join("collection.json");
    let before = std::fs::read_to_string(&collection).unwrap();
    let out = apiproof(
        &[
            "export-postman",
            project.to_str().unwrap(),
            "--out",
            collection.to_str().unwrap(),
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        json(&out)["diagnostics"][0]["code"],
        "export.would_overwrite"
    );
    assert_eq!(std::fs::read_to_string(&collection).unwrap(), before);
}

#[test]
fn export_postman_usage_errors_are_diagnostics() {
    for (args, code) in [
        (vec!["export-postman"], "cli.bad_value"),
        (
            vec!["export-postman", "--outt", "x.json"],
            "cli.unknown_option",
        ),
        (
            vec!["export-postman", "a", "b", "--out", "x.json"],
            "cli.unexpected_argument",
        ),
    ] {
        let mut args = args.clone();
        args.extend(["--format", "json"]);
        let out = apiproof(&args, None);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert_eq!(json(&out)["diagnostics"][0]["code"], code, "{args:?}");
    }
}

/// Adds an endpoint that no item tests to a project's inventory.
fn add_untested_endpoint(project: &Path) {
    let out = apiproof(
        &[
            "inventory",
            "add",
            project.to_str().unwrap(),
            "--method",
            "GET",
            "--path",
            "/slow",
            "--source",
            "tests/fixtures/server/src/lib.rs:360",
        ],
        None,
    );
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
}

#[test]
fn check_fails_when_an_endpoint_has_no_test() {
    let base_url = format!("base_url={}", fixture_server());
    let project = copy_project("check-untested", "basic");
    let out = apiproof(
        &[
            "check",
            project.to_str().unwrap(),
            "--var",
            &base_url,
            "--min-coverage",
            "100",
        ],
        None,
    );
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    assert!(stdout(&out).contains("check: passed"), "{}", stdout(&out));

    add_untested_endpoint(&project);
    let junit = project.join("junit.xml");
    let out = apiproof(
        &[
            "check",
            project.to_str().unwrap(),
            "--var",
            &base_url,
            "--min-coverage",
            "100",
            "--junit",
            junit.to_str().unwrap(),
        ],
        None,
    );
    let text = stdout(&out);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("error[coverage.below_minimum]"), "{text}");
    assert!(
        text.contains("error[coverage.untested]: GET /slow has no test"),
        "{text}"
    );
    assert!(
        text.contains("--> tests/fixtures/server/src/lib.rs:360:1"),
        "{text}"
    );
    assert!(text.contains("apiproof add"), "{text}");
    assert!(
        text.contains("check: failed (coverage below the minimum)"),
        "{text}"
    );
    let xml = std::fs::read_to_string(&junit).unwrap();
    assert!(xml.contains("<testsuite name=\"coverage\""), "{xml}");
    assert!(xml.contains("type=\"coverage.untested\""), "{xml}");

    let out = apiproof(
        &[
            "check",
            project.to_str().unwrap(),
            "--var",
            &base_url,
            "--min-coverage",
            "80",
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    let report = json(&out);
    assert_eq!(report["coverage"]["percent"], 80);
    assert_eq!(report["coverage"]["minimum"], 80);
    assert_eq!(report["run"]["passed"], 5);
}

#[test]
fn check_usage_and_lint_errors_exit_2() {
    for (args, code) in [
        (vec!["check", "--min-coverage", "101"], "cli.bad_value"),
        (vec!["check", "--min-coverag", "1"], "cli.unknown_option"),
        (vec!["check", "a", "b"], "cli.unexpected_argument"),
    ] {
        let mut args = args.clone();
        args.extend(["--format", "json"]);
        let out = apiproof(&args, None);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert_eq!(json(&out)["diagnostics"][0]["code"], code, "{args:?}");
    }
    let project = copy_project("check-invalid", "basic");
    std::fs::write(project.join("collection.json"), "{").unwrap();
    let out = apiproof(&["check", project.to_str().unwrap()], None);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stdout(&out).contains("nothing was sent"),
        "{}",
        stdout(&out)
    );
}

#[test]
fn diff_reports_drift_from_the_recorded_examples() {
    let base_url = format!("base_url={}", fixture_server());
    let project = copy_project("diff", "basic");
    let out = apiproof(
        &["diff", project.to_str().unwrap(), "--format", "json"],
        None,
    );
    assert_eq!(out.status.code(), Some(2), "{}", stdout(&out));
    assert_eq!(json(&out)["diagnostics"][0]["code"], "diff.no_run_log");

    let project_arg = project.to_str().unwrap();
    let out = apiproof(&["run", project_arg, "--var", &base_url, "--record"], None);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    let out = apiproof(&["diff", project_arg], None);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    assert!(
        stdout(&out).contains("no drift: 5 items"),
        "{}",
        stdout(&out)
    );

    // Pretend the docs were recorded when /health returned another shape.
    let collection_file = project.join("collection.json");
    let text = std::fs::read_to_string(&collection_file).unwrap();
    let changed = text.replacen(
        r#""body": "{\n  \"status\": \"ok\"\n}""#,
        r#""body": "{\n  \"status\": \"ok\",\n  \"uptime\": 1\n}""#,
        1,
    );
    assert_ne!(changed, text, "the recorded /health example wasn't found");
    std::fs::write(&collection_file, changed).unwrap();
    let out = apiproof(&["diff", project_arg, "--format", "json"], None);
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    let report = json(&out);
    assert_eq!(report["drift"][0]["code"], "drift.field_removed");
    assert_eq!(report["drift"][0]["item_path"], "Health");

    let out = apiproof(&["check", project_arg, "--var", &base_url, "--drift"], None);
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    assert!(
        stdout(&out).contains("docs drifted (1 difference)"),
        "{}",
        stdout(&out)
    );
}

#[test]
fn serve_prints_its_url_and_answers() {
    use std::io::{BufRead, BufReader, Read, Write};

    let mut child = Command::new(env!("CARGO_BIN_EXE_apiproof"))
        .args([
            "serve",
            &fixture("basic"),
            "--port",
            "0",
            "--format",
            "json",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start apiproof serve");
    let mut first_line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut first_line)
        .unwrap();
    let started: Value = serde_json::from_str(&first_line).unwrap();
    let url = started["url"].as_str().unwrap().to_string();
    let addr = url
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();

    let mut stream = std::net::TcpStream::connect(&addr).unwrap();
    write!(stream, "GET /site.json HTTP/1.1\r\nHost: {addr}\r\n\r\n").unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    child.kill().unwrap();
    let _ = child.wait();

    assert!(reply.starts_with("HTTP/1.1 200 OK\r\n"), "{reply}");
    assert!(reply.contains("\"project\": \"Fixture: basic\""), "{reply}");
    assert_eq!(started["warnings"], serde_json::json!([]));
}

// ---------------------------------------------------------------------------
// Phase 5: inventory, coverage, add, and the skill
// ---------------------------------------------------------------------------

/// Runs apiproof with `input` on stdin.
fn apiproof_with_stdin(args: &[&str], cwd: &Path, input: &str) -> Output {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_apiproof"))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start apiproof");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().expect("run apiproof")
}

/// A fresh `apiproof init` project with a three-line `src/users.js`.
fn agent_project(name: &str) -> PathBuf {
    let root = temp_dir(name);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/users.js"), "a\nb\nc\n").unwrap();
    let out = apiproof(&["init", "--name", "Agent API"], Some(&root));
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    root
}

fn codes_in(document: &Value) -> Vec<String> {
    document["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap().to_string())
        .collect()
}

const BATCH: &str = r#"[
  { "method": "POST", "path": "/users", "source": { "file": "src/users.js", "line": 9 } },
  { "method": "GET", "path": "/users/:id", "source": { "file": "src/users.js", "line": 2 } }
]"#;

#[test]
fn inventory_add_with_flags_then_a_batch() {
    let root = agent_project("inventory-add");
    let out = apiproof(
        &[
            "inventory",
            "add",
            "--method",
            "get",
            "--path",
            "/users/:id",
            "--source",
            "src/users.js:2",
            "--framework",
            "express",
            "--format",
            "json",
        ],
        Some(&root),
    );
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    let report = json(&out);
    assert_eq!(report["added"], serde_json::json!(["GET /users/{id}"]));
    assert_eq!(
        report["normalized"],
        serde_json::json!([{ "from": "/users/:id", "to": "/users/{id}" }])
    );
    assert_eq!(report["warnings"], serde_json::json!([]));

    let out = apiproof_with_stdin(
        &["inventory", "add", "--json", "-", "--format", "json"],
        &root,
        BATCH,
    );
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    let report = json(&out);
    assert_eq!(report["added"], serde_json::json!(["POST /users"]));
    // Same source as before; the framework from the flags is kept.
    assert_eq!(report["unchanged"], serde_json::json!(["GET /users/{id}"]));
    assert_eq!(
        codes_in(&serde_json::json!({ "diagnostics": report["warnings"] })),
        ["inventory.source_not_found"]
    );

    let text = std::fs::read_to_string(root.join(".apiproof/inventory.json")).unwrap();
    let stored: Value = serde_json::from_str(&text).unwrap();
    let mut canonical = serde_json::to_string_pretty(&stored).unwrap();
    canonical.push('\n');
    assert_eq!(text, canonical);
    let paths: Vec<&str> = stored["endpoints"]
        .as_array()
        .unwrap()
        .iter()
        .map(|endpoint| endpoint["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["/users", "/users/{id}"]);
    assert_eq!(stored["endpoints"][1]["framework"], "express");

    let list = apiproof(&["inventory", "list"], Some(&root));
    assert_eq!(list.status.code(), Some(0));
    assert!(
        stdout(&list).contains("GET     /users/{id}  src/users.js:2 (express)"),
        "{}",
        stdout(&list)
    );
    let list = json(&apiproof(
        &["inventory", "list", "--format", "json"],
        Some(&root),
    ));
    assert_eq!(list["endpoints"].as_array().unwrap().len(), 2);
}

#[test]
fn inventory_add_writes_nothing_when_anything_is_wrong() {
    let root = agent_project("inventory-bad");
    let before = std::fs::read_to_string(root.join(".apiproof/inventory.json")).unwrap();
    let batch = r#"[
  { "method": "GET", "path": "/ok", "source": { "file": "src/users.js", "line": 1 } },
  { "method": "get it", "path": "/bad", "source": { "file": "/abs/users.js", "line": 1 } }
]"#;
    let out = apiproof_with_stdin(
        &["inventory", "add", "--json", "-", "--format", "json"],
        &root,
        batch,
    );
    assert_eq!(out.status.code(), Some(2), "{}", stdout(&out));
    let report = json(&out);
    assert_eq!(
        codes_in(&report),
        ["inventory.method_invalid", "inventory.source_invalid"]
    );
    assert_eq!(report["diagnostics"][0]["file"], "-");
    assert_eq!(report["diagnostics"][0]["pointer"], "/1/method");
    assert_eq!(report["diagnostics"][0]["line"], 3);
    assert_eq!(
        std::fs::read_to_string(root.join(".apiproof/inventory.json")).unwrap(),
        before
    );

    let mixed = apiproof(
        &[
            "inventory",
            "add",
            "--json",
            "x.json",
            "--method",
            "GET",
            "--format",
            "json",
        ],
        Some(&root),
    );
    assert_eq!(mixed.status.code(), Some(2));
    assert!(
        stdout(&mixed).contains("can't be combined"),
        "{}",
        stdout(&mixed)
    );
    let missing = apiproof(
        &["inventory", "add", "--method", "GET", "--format", "json"],
        Some(&root),
    );
    assert_eq!(
        json(&missing)["diagnostics"][0]["message"],
        "missing --path, --source"
    );
    let typo = apiproof(&["inventory", "ad"], Some(&root));
    assert!(
        String::from_utf8_lossy(&typo.stderr).contains("did you mean `apiproof inventory add`?")
    );
}

#[test]
fn coverage_reports_human_and_json() {
    let out = apiproof(&["coverage", &fixture("basic")], None);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    let text = stdout(&out);
    assert!(
        text.contains("coverage: 4 of 4 endpoints tested (100%)"),
        "{text}"
    );
    assert!(
        text.contains("    Get missing user (expects 404)"),
        "{text}"
    );

    let report = json(&apiproof(
        &["coverage", &fixture("basic"), "--format", "json"],
        None,
    ));
    assert_eq!(
        (report["covered"].clone(), report["percent"].clone()),
        (4.into(), 100.into())
    );
    assert_eq!(report["warnings"], serde_json::json!([]));

    let missing = apiproof(
        &["coverage", &fixture("folders-vars"), "--format", "json"],
        None,
    );
    assert_eq!(missing.status.code(), Some(2));
    assert_eq!(codes_in(&json(&missing)), ["file.missing"]);
}

#[test]
fn add_scaffolds_an_item_that_lints_and_needs_its_variables() {
    let root = agent_project("add");
    let out = apiproof(
        &[
            "add",
            "--method",
            "get",
            "--path",
            "/users/:id",
            "--folder",
            "Users",
            "--format",
            "json",
        ],
        Some(&root),
    );
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    let report = json(&out);
    assert_eq!(report["item_path"], "Users/GET /users/{id}");
    assert_eq!(report["item_index"], serde_json::json!([0, 0]));
    assert_eq!(report["url"], "{{base_url}}/users/{{id}}");

    let lint = apiproof(&["lint"], Some(&root));
    assert_eq!(lint.status.code(), Some(0), "{}", stdout(&lint));

    let run = apiproof(&["run", "--format", "json"], Some(&root));
    assert_eq!(run.status.code(), Some(2), "{}", stdout(&run));
    let run = json(&run);
    assert_eq!(codes_in(&run), ["variable.unresolved"]);
    assert!(
        run["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("{{id}}")
    );

    let again = apiproof(
        &[
            "add",
            "--method",
            "GET",
            "--path",
            "/users/{id}",
            "--folder",
            "Users",
            "--format",
            "json",
        ],
        Some(&root),
    );
    assert_eq!(again.status.code(), Some(2));
    assert_eq!(codes_in(&json(&again)), ["add.item_exists"]);
    let bad = apiproof(
        &["add", "--path", "/x", "--status", "99", "--format", "json"],
        Some(&root),
    );
    assert_eq!(json(&bad)["diagnostics"][0]["code"], "cli.bad_value");
}

/// The repository root.
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The skill's files, and the plugin's slash commands, relative to the root.
const AGENT_DOCS: &[&str] = &[
    "skill/apiproof/SKILL.md",
    "skill/apiproof/references/x-assert.md",
    "skill/apiproof/references/discovery.md",
    "plugin/commands/api-discover.md",
    "plugin/commands/api-test.md",
    "plugin/commands/api-docs.md",
];

/// Adds each `` `apiproof <command>` `` mentioned in a text to `commands`.
fn collect_commands(text: &str, commands: &mut Vec<Vec<String>>) {
    for mention in text.split("`apiproof ").skip(1) {
        let words: Vec<&str> = mention.split([' ', '`']).take(2).collect();
        let mut command = vec![words[0].to_string()];
        if words[0] == "inventory" {
            command.push(words[1].to_string());
        }
        if !commands.contains(&command) {
            commands.push(command);
        }
    }
}

#[test]
fn every_command_in_the_skill_exists() {
    let mut commands = Vec::new();
    for file in AGENT_DOCS {
        let text = std::fs::read_to_string(repo_root().join(file)).unwrap();
        collect_commands(&text, &mut commands);
    }
    assert!(commands.len() >= 8, "{commands:?}");
    for command in commands {
        let mut args: Vec<&str> = command.iter().map(String::as_str).collect();
        if args[0] == "--version" {
            continue;
        }
        args.push("--help");
        let out = apiproof(&args, None);
        assert_eq!(
            out.status.code(),
            Some(0),
            "`apiproof {}` isn't a command",
            command.join(" ")
        );
    }
}

// Phase 8: the Claude Code plugin

#[test]
fn the_plugin_bundles_the_current_skill() {
    for file in [
        "SKILL.md",
        "references/x-assert.md",
        "references/discovery.md",
    ] {
        let skill = std::fs::read_to_string(repo_root().join("skill/apiproof").join(file)).unwrap();
        let bundled = repo_root().join("plugin/skills/apiproof").join(file);
        let bundled = std::fs::read_to_string(bundled).unwrap();
        assert!(
            skill == bundled,
            "plugin/skills/apiproof/{file} differs from skill/apiproof/{file}: run `cp -r skill/apiproof plugin/skills/`"
        );
    }
}

#[test]
fn the_plugin_manifests_match_the_release() {
    let read = |file: &str| -> Value {
        serde_json::from_str(&std::fs::read_to_string(repo_root().join(file)).unwrap()).unwrap()
    };
    let plugin = read("plugin/.claude-plugin/plugin.json");
    assert_eq!(plugin["name"], "apiproof");
    assert_eq!(plugin["version"], env!("CARGO_PKG_VERSION"));
    let marketplace = read(".claude-plugin/marketplace.json");
    assert_eq!(marketplace["plugins"][0]["name"], "apiproof");
    assert_eq!(marketplace["plugins"][0]["source"], "./plugin");
    for name in ["api-discover", "api-test", "api-docs"] {
        let file = repo_root().join(format!("plugin/commands/{name}.md"));
        let text = std::fs::read_to_string(file).unwrap();
        assert!(
            text.starts_with("---\ndescription: "),
            "{name}.md: no description"
        );
    }
}
