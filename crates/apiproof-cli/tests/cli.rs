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
