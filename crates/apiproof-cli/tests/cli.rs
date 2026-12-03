//! End-to-end tests of the `apiproof` binary.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn apiproof(args: &[&str], cwd: Option<&Path>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_apiproof"));
    cmd.args(args);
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
