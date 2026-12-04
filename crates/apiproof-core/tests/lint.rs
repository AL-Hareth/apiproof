//! Lint catches every malformed fixture (tests/fixtures/invalid/README.md)
//! with agent-friendly diagnostics, and passes the valid ones.

use std::path::{Path, PathBuf};

use apiproof_core::diagnostic::{Diagnostic, codes};
use apiproof_core::lint::{LintReport, lint_path, load_collection};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(rel)
}

fn lint(rel: &str) -> LintReport {
    lint_path(&fixture(rel))
}

/// Every error must carry enough to be fixed without reading the file.
fn assert_actionable(d: &Diagnostic) {
    assert!(codes::ALL.contains(&d.code), "undocumented code {}", d.code);
    assert!(!d.message.is_empty());
    assert!(
        d.file.ends_with(".json") && !d.file.contains('\\'),
        "file: {}",
        d.file
    );
    assert!(
        d.line.is_some() && d.column.is_some(),
        "no position: {d:#?}"
    );
    assert!(
        d.hint.as_deref().is_some_and(|h| !h.is_empty()),
        "no hint: {d:#?}"
    );
    assert!(d.expected.is_some(), "no expected: {d:#?}");
    assert!(d.spec.is_some(), "no spec anchor: {d:#?}");
}

/// (code, item_path, field, line, column) for each diagnostic.
fn summary(report: &LintReport) -> Vec<(&'static str, &str, &str, usize, usize)> {
    report
        .diagnostics
        .iter()
        .map(|d| {
            assert_actionable(d);
            (
                d.code,
                d.item_path.as_str(),
                d.field.as_str(),
                d.line.unwrap(),
                d.column.unwrap(),
            )
        })
        .collect()
}

#[test]
fn bad_status() {
    let r = lint("invalid/bad-status.json");
    assert_eq!(
        summary(&r),
        [(
            codes::ASSERT_STATUS_INVALID,
            "Bad status",
            "x-assert.status",
            14,
            9
        )]
    );
    assert!(
        r.diagnostics[0]
            .message
            .contains("integer, an array of integers, or a class like \"2xx\"")
    );
    assert_eq!(r.diagnostics[0].found.as_deref(), Some("\"two hundred\""));
}

#[test]
fn unknown_operator() {
    let r = lint("invalid/unknown-operator.json");
    assert_eq!(
        summary(&r),
        [(
            codes::ASSERT_UNKNOWN_OPERATOR,
            "Unknown operator",
            "x-assert.body[\"$.status\"].between",
            16,
            13
        )]
    );
    assert!(r.diagnostics[0].message.contains("between"));
}

#[test]
fn wrong_argument_type() {
    let r = lint("invalid/wrong-argument-type.json");
    assert_eq!(
        summary(&r),
        [
            (
                codes::ASSERT_WRONG_ARGUMENT,
                "Wrong argument",
                "x-assert.body[\"$.status\"].lt",
                16,
                13
            ),
            (
                codes::ASSERT_EMPTY_MATCHER,
                "Wrong argument",
                "x-assert.body[\"$.code\"]",
                18,
                11
            ),
        ]
    );
    assert!(r.diagnostics[0].message.contains("`lt` needs a number"));
    assert_eq!(
        r.diagnostics[0].hint.as_deref(),
        Some("write the number without quotes: {\"lt\": 5}")
    );
}

#[test]
fn unsupported_jsonpath() {
    let r = lint("invalid/unsupported-jsonpath.json");
    assert_eq!(
        summary(&r),
        [
            (
                codes::JSONPATH_FILTER_UNSUPPORTED,
                "Filter path",
                "x-assert.body[\"$.items[?(@.id)]\"]",
                15,
                11
            ),
            (
                codes::JSONPATH_MISSING_ROOT,
                "Filter path",
                "x-assert.body.status",
                18,
                11
            ),
        ]
    );
    assert!(
        r.diagnostics[0]
            .message
            .contains("filters aren't supported")
    );
    assert_eq!(r.diagnostics[1].hint.as_deref(), Some("write `$.status`"));
}

#[test]
fn bad_regex() {
    let r = lint("invalid/bad-regex.json");
    assert_eq!(
        summary(&r),
        [(
            codes::ASSERT_REGEX_INVALID,
            "Bad regex",
            "x-assert.body[\"$.status\"].regex",
            16,
            13
        )]
    );
    assert_eq!(r.diagnostics[0].found.as_deref(), Some("\"^(ok\""));
}

#[test]
fn missing_url() {
    let r = lint("invalid/missing-url.json");
    assert_eq!(
        summary(&r),
        [(
            codes::REQUEST_URL_MISSING,
            "Users/No URL",
            "request.url",
            12,
            11
        )]
    );
    assert_eq!(r.diagnostics[0].item_index, [0, 0]);
    assert_eq!(r.diagnostics[0].pointer, "/item/0/item/0/request/url");
}

#[test]
fn not_json() {
    let r = lint("invalid/not-json.json");
    assert_eq!(summary(&r), [(codes::JSON_SYNTAX, "", "", 3, 1)]);
    assert!(r.has_errors());
}

#[test]
fn bad_inventory() {
    let r = lint("invalid/bad-inventory");
    assert_eq!(
        summary(&r),
        [
            (
                codes::INVENTORY_METHOD_INVALID,
                "",
                "endpoints[0].method",
                5,
                7
            ),
            (codes::INVENTORY_PATH_INVALID, "", "endpoints[0].path", 6, 7),
            (
                codes::INVENTORY_SOURCE_INVALID,
                "",
                "endpoints[0].source.file",
                8,
                9
            ),
            (
                codes::INVENTORY_SOURCE_INVALID,
                "",
                "endpoints[0].source.line",
                9,
                9
            ),
            (
                codes::INVENTORY_FIELD_MISSING,
                "",
                "endpoints[1].source",
                12,
                5
            ),
            (
                codes::INVENTORY_UNKNOWN_FIELD,
                "",
                "endpoints[2].frameworks",
                23,
                7
            ),
            (codes::INVENTORY_DUPLICATE, "", "endpoints[3]", 25, 5),
        ]
    );
    assert_eq!((r.errors, r.warnings), (6, 1));
    let path_hint = r.diagnostics[1].hint.as_deref().unwrap();
    assert!(
        path_hint.contains(r#""path": "/users/{id}""#),
        "{path_hint}"
    );
    assert_eq!(
        r.diagnostics[5].hint.as_deref(),
        Some("did you mean `framework`?")
    );
}

#[test]
fn every_invalid_fixture_fails() {
    let mut names: Vec<String> = std::fs::read_dir(fixture("invalid"))
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".json"))
        .collect();
    names.sort();
    assert_eq!(names.len(), 7, "{names:?}");
    for n in names {
        assert!(
            lint(&format!("invalid/{n}")).has_errors(),
            "{n} passed lint"
        );
    }
}

#[test]
fn valid_fixtures_are_clean() {
    for name in ["basic", "folders-vars", "matchers"] {
        let r = lint(name);
        assert!(r.diagnostics.is_empty(), "{name}: {:#?}", r.diagnostics);
    }
}

#[test]
fn postman_export_has_only_the_expected_warnings() {
    let r = lint("postman-export");
    assert_eq!(r.errors, 0, "{:#?}", r.diagnostics);
    let got: Vec<(&str, &str, &str)> = r
        .diagnostics
        .iter()
        .map(|d| (d.code, d.item_path.as_str(), d.field.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            (codes::AUTH_IGNORED, "", "auth"),
            (codes::SCRIPT_IGNORED, "Users/Get user by id", "event"),
            (
                codes::REQUEST_OPTION_IGNORED,
                "Users/Get user by id",
                "protocolProfileBehavior"
            ),
            (codes::SCRIPT_IGNORED, "Users/Create user", "event"),
            (codes::AUTH_IGNORED, "Users/Create user", "request.auth"),
            (
                codes::BODY_UNSUPPORTED_MODE,
                "Users/Upload avatar (form-data, unsupported)",
                "request.body.mode"
            ),
        ]
    );
    for d in &r.diagnostics {
        assert!(d.hint.is_some() && d.line.is_some(), "{d:#?}");
    }
}

#[test]
fn missing_project_is_a_clear_error() {
    let r = lint_path(Path::new("definitely/not/a/project"));
    assert_eq!(r.diagnostics.len(), 1);
    assert_eq!(r.diagnostics[0].code, codes::PROJECT_NOT_FOUND);
    assert!(
        r.diagnostics[0]
            .hint
            .as_deref()
            .unwrap()
            .contains("apiproof init")
    );
}

#[test]
fn load_collection_returns_the_model_or_the_report() {
    let ok = load_collection(&fixture("basic/collection.json")).unwrap();
    assert!(ok.warnings.is_empty());
    assert!(!ok.model.requests().is_empty());
    let err = load_collection(&fixture("invalid/bad-status.json")).unwrap_err();
    assert_eq!(err.errors, 1);
}

#[test]
fn every_code_is_documented_in_the_spec() {
    let spec =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/SPEC.md"))
            .unwrap();
    let section = spec
        .split("## 13. Lint and diagnostics")
        .nth(1)
        .expect("SPEC.md has section 13");
    let missing: Vec<&str> = codes::ALL
        .iter()
        .copied()
        .filter(|c| !section.contains(&format!("`{c}`")))
        .collect();
    assert!(
        missing.is_empty(),
        "codes missing from SPEC.md §13: {missing:?}"
    );
}

#[test]
fn codes_list_is_complete() {
    // Every `pub const X: &str = "..."` in the codes module must be in ALL.
    let src =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/diagnostic.rs"))
            .unwrap();
    let module = src
        .split("pub mod codes")
        .nth(1)
        .unwrap()
        .split("pub const ALL")
        .next()
        .unwrap();
    for line in module.lines() {
        if let Some(rest) = line.trim().strip_prefix("pub const ")
            && let Some(code) = rest.split('"').nth(1)
        {
            assert!(codes::ALL.contains(&code), "{code} is not in codes::ALL");
        }
    }
    let mut sorted = codes::ALL.to_vec();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), codes::ALL.len(), "duplicate codes");
}
