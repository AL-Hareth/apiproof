//! The result of a run (docs/SPEC.md §14): what each item did, the exit
//! code (§10), JUnit XML for CI, and masking of secret values.

use serde::Serialize;

use crate::diagnostic::Diagnostic;
use crate::record::ExampleChange;
use crate::redact::Redactor;

/// What happened to one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Sent, and every assertion and capture passed.
    Passed,
    /// An assertion or capture failed, or the request couldn't be sent
    /// (unresolved variable, invalid URL, host not allowed, ...).
    Failed,
    /// The request couldn't be completed: connection, TLS or timeout.
    NetworkError,
    /// Not run because `--bail` stopped the run earlier.
    NotRun,
}

/// One failure: a diagnostic, plus a line diff for `equals` failures on
/// objects and arrays.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemFailure {
    #[serde(flatten)]
    pub diagnostic: Diagnostic,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub diff: Vec<String>,
}

/// The result of one request item.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemResult {
    pub item_path: String,
    pub item_index: Vec<usize>,
    pub outcome: Outcome,
    pub method: String,
    /// The resolved URL, with secret values masked. Absent if the URL
    /// couldn't be resolved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Names of the variables this item captured.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub captured: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<ItemFailure>,
    /// With `--record`: what happened to the item's saved example.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub example: Option<ExampleChange>,
}

/// The result of a whole run.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunReport {
    /// The collection's `info.name`.
    pub collection: String,
    pub env: String,
    pub passed: usize,
    pub failed: usize,
    pub network_errors: usize,
    pub not_run: usize,
    pub duration_ms: u64,
    pub exit_code: u8,
    /// Lint warnings for the project; they never fail a run.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Diagnostic>,
    /// Problems after the requests were sent, such as a file that couldn't
    /// be written. Any of them makes the exit code 2.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<Diagnostic>,
    /// The run log written for this run (SPEC §14.6).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
    pub items: Vec<ItemResult>,
}

/// Exit code 0: every item passed.
pub const EXIT_PASSED: u8 = 0;
/// Exit code 1: at least one item failed.
pub const EXIT_FAILED: u8 = 1;
/// Exit code 2: config, usage or lint error; nothing was sent.
pub const EXIT_ERROR: u8 = 2;
/// Exit code 3: at least one network error.
pub const EXIT_NETWORK: u8 = 3;

impl RunReport {
    /// Builds a report and fills in the counts and the exit code.
    pub fn new(
        collection: String,
        env: String,
        items: Vec<ItemResult>,
        duration_ms: u64,
    ) -> RunReport {
        let count = |outcome: Outcome| items.iter().filter(|item| item.outcome == outcome).count();
        let mut report = RunReport {
            collection,
            env,
            passed: count(Outcome::Passed),
            failed: count(Outcome::Failed),
            network_errors: count(Outcome::NetworkError),
            not_run: count(Outcome::NotRun),
            duration_ms,
            exit_code: EXIT_PASSED,
            warnings: Vec::new(),
            errors: Vec::new(),
            log: None,
            items,
        };
        report.exit_code = report.compute_exit_code();
        report
    }

    /// The highest code that applies wins (SPEC §10).
    fn compute_exit_code(&self) -> u8 {
        if self.network_errors > 0 {
            return EXIT_NETWORK;
        }
        if self.failed > 0 {
            return EXIT_FAILED;
        }
        EXIT_PASSED
    }

    /// Replaces every secret value with `<redacted>` in every string of the
    /// report. `secrets` are the secrets file values (see
    /// [`crate::vars::Scope::secret_values`]).
    pub fn mask_secrets(&mut self, secrets: &[String]) {
        let mut redactor = Redactor::default();
        for secret in secrets {
            redactor.add_secret(secret);
        }
        self.mask_with(&redactor);
    }

    /// Masks every string of the report that can hold a value from a
    /// request or response: URLs, failure messages, expected/found/hint and
    /// diffs, in items and warnings.
    pub fn mask_with(&mut self, redactor: &Redactor) {
        for item in &mut self.items {
            mask_item(item, redactor);
        }
        for warning in &mut self.warnings {
            mask_diagnostic(warning, redactor);
        }
    }
}

fn mask_item(item: &mut ItemResult, redactor: &Redactor) {
    if let Some(url) = &item.url {
        item.url = Some(redactor.mask_text(url));
    }
    for failure in &mut item.failures {
        mask_diagnostic(&mut failure.diagnostic, redactor);
        for line in &mut failure.diff {
            *line = redactor.mask_text(line);
        }
    }
}

fn mask_diagnostic(diagnostic: &mut Diagnostic, redactor: &Redactor) {
    diagnostic.message = redactor.mask_text(&diagnostic.message);
    let fields = [
        &mut diagnostic.expected,
        &mut diagnostic.found,
        &mut diagnostic.hint,
    ];
    for text in fields.into_iter().flatten() {
        *text = redactor.mask_text(text);
    }
}

// ---------------------------------------------------------------------------
// JUnit XML
// ---------------------------------------------------------------------------

/// The report as JUnit XML: one `<testsuite>` for the collection and one
/// `<testcase>` per item. Failed items get a `<failure>` per diagnostic,
/// network errors an `<error>`, and items not run a `<skipped/>`. Output
/// ends with a newline and uses `\n` line endings.
pub fn to_junit(report: &RunReport) -> String {
    to_junit_with(report, &[])
}

/// An extra JUnit `<testsuite>` after the collection's, such as `check`'s
/// coverage and drift results.
#[derive(Debug, Clone, PartialEq)]
pub struct JunitSuite {
    pub name: String,
    pub cases: Vec<JunitCase>,
}

/// One `<testcase>` of a [`JunitSuite`]; it fails with one `<failure>` per
/// diagnostic.
#[derive(Debug, Clone, PartialEq)]
pub struct JunitCase {
    pub classname: String,
    pub name: String,
    pub failures: Vec<Diagnostic>,
}

/// [`to_junit`], followed by the `extra` suites. The `<testsuites>` totals
/// count every suite.
pub fn to_junit_with(report: &RunReport, extra: &[JunitSuite]) -> String {
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let suite_counts = format!(
        "tests=\"{}\" failures=\"{}\" errors=\"{}\" skipped=\"{}\" time=\"{}\"",
        report.items.len(),
        report.failed,
        report.network_errors,
        report.not_run,
        seconds(report.duration_ms)
    );
    let extra_cases: usize = extra.iter().map(|suite| suite.cases.len()).sum();
    let extra_failures: usize = extra.iter().map(failed_cases).sum();
    let total_counts = format!(
        "tests=\"{}\" failures=\"{}\" errors=\"{}\" skipped=\"{}\" time=\"{}\"",
        report.items.len() + extra_cases,
        report.failed + extra_failures,
        report.network_errors,
        report.not_run,
        seconds(report.duration_ms)
    );
    xml.push_str(&format!("<testsuites name=\"apiproof\" {total_counts}>\n"));
    xml.push_str(&format!(
        "  <testsuite name=\"{}\" {suite_counts}>\n",
        escape(&report.collection)
    ));
    for item in &report.items {
        push_testcase(&mut xml, item, &report.collection);
    }
    xml.push_str("  </testsuite>\n");
    for suite in extra {
        push_extra_suite(&mut xml, suite);
    }
    xml.push_str("</testsuites>\n");
    xml
}

fn failed_cases(suite: &JunitSuite) -> usize {
    suite
        .cases
        .iter()
        .filter(|case| !case.failures.is_empty())
        .count()
}

fn push_extra_suite(xml: &mut String, suite: &JunitSuite) {
    xml.push_str(&format!(
        "  <testsuite name=\"{}\" tests=\"{}\" failures=\"{}\" errors=\"0\" skipped=\"0\" time=\"0.000\">\n",
        escape(&suite.name),
        suite.cases.len(),
        failed_cases(suite)
    ));
    for case in &suite.cases {
        push_extra_case(xml, case);
    }
    xml.push_str("  </testsuite>\n");
}

fn push_extra_case(xml: &mut String, case: &JunitCase) {
    let open = format!(
        "    <testcase classname=\"{}\" name=\"{}\" time=\"0.000\"",
        escape(&case.classname),
        escape(&case.name)
    );
    if case.failures.is_empty() {
        xml.push_str(&format!("{open}/>\n"));
        return;
    }
    xml.push_str(&format!("{open}>\n"));
    for diagnostic in &case.failures {
        let failure = ItemFailure {
            diagnostic: diagnostic.clone(),
            diff: Vec::new(),
        };
        xml.push_str(&format!(
            "      <failure type=\"{}\" message=\"{}\">{}</failure>\n",
            diagnostic.code,
            escape(&diagnostic.message),
            escape(&failure_details(&failure))
        ));
    }
    xml.push_str("    </testcase>\n");
}

fn push_testcase(xml: &mut String, item: &ItemResult, collection: &str) {
    let (classname, name) = split_item_path(&item.item_path, collection);
    let time = seconds(item.duration_ms.unwrap_or(0));
    let open = format!(
        "    <testcase classname=\"{}\" name=\"{}\" time=\"{time}\"",
        escape(&classname),
        escape(&name)
    );
    match item.outcome {
        Outcome::Passed => xml.push_str(&format!("{open}/>\n")),
        Outcome::NotRun => xml.push_str(&format!("{open}>\n      <skipped/>\n    </testcase>\n")),
        Outcome::Failed => push_with_children(xml, &open, item, "failure"),
        Outcome::NetworkError => push_with_children(xml, &open, item, "error"),
    }
}

fn push_with_children(xml: &mut String, open: &str, item: &ItemResult, tag: &str) {
    xml.push_str(&format!("{open}>\n"));
    for failure in &item.failures {
        let diagnostic = &failure.diagnostic;
        xml.push_str(&format!(
            "      <{tag} type=\"{}\" message=\"{}\">{}</{tag}>\n",
            diagnostic.code,
            escape(&diagnostic.message),
            escape(&failure_details(failure))
        ));
    }
    xml.push_str("    </testcase>\n");
}

/// The body of a `<failure>`: field, location and the details lines.
fn failure_details(failure: &ItemFailure) -> String {
    let diagnostic = &failure.diagnostic;
    let mut lines = Vec::new();
    if !diagnostic.field.is_empty() {
        lines.push(format!("field: {}", diagnostic.field));
    }
    if let (Some(line), Some(column)) = (diagnostic.line, diagnostic.column) {
        lines.push(format!("at: {}:{line}:{column}", diagnostic.file));
    }
    for (label, value) in [
        ("expected", &diagnostic.expected),
        ("found", &diagnostic.found),
        ("hint", &diagnostic.hint),
    ] {
        if let Some(value) = value {
            lines.push(format!("{label}: {value}"));
        }
    }
    lines.extend(failure.diff.iter().cloned());
    lines.join("\n")
}

/// `Users/Admin/List` → (`Users/Admin`, `List`); a root item uses the
/// collection name as its class.
fn split_item_path(item_path: &str, collection: &str) -> (String, String) {
    match item_path.rsplit_once('/') {
        Some((folder, name)) => (folder.to_string(), name.to_string()),
        None => (collection.to_string(), item_path.to_string()),
    }
}

/// Milliseconds as seconds with three decimals.
fn seconds(ms: u64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

/// Escapes text for XML attributes and content. Control characters that XML
/// 1.0 doesn't allow are dropped.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\n' | '\t' | '\r' => out.push(c),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostic::codes;

    fn item(path: &str, outcome: Outcome) -> ItemResult {
        ItemResult {
            item_path: path.to_string(),
            item_index: vec![0],
            outcome,
            method: "GET".to_string(),
            url: Some("http://localhost/x?key=s3cret".to_string()),
            status: Some(200),
            duration_ms: Some(1234),
            captured: Vec::new(),
            failures: Vec::new(),
            example: None,
        }
    }

    fn failed(path: &str, code: &'static str, message: &str) -> ItemResult {
        let mut result = item(path, Outcome::Failed);
        result.failures.push(ItemFailure {
            diagnostic: Diagnostic::error(code, message).found_str("s3cret"),
            diff: vec!["-a".into(), "+s3cret".into()],
        });
        result
    }

    #[test]
    fn exit_code_highest_wins() {
        let report = RunReport::new(
            "c".into(),
            "local".into(),
            vec![item("a", Outcome::Passed)],
            0,
        );
        assert_eq!(report.exit_code, EXIT_PASSED);
        let report = RunReport::new(
            "c".into(),
            "local".into(),
            vec![
                failed("a", codes::CHECK_STATUS, "x"),
                item("b", Outcome::NetworkError),
            ],
            0,
        );
        assert_eq!(
            (report.failed, report.network_errors, report.exit_code),
            (1, 1, EXIT_NETWORK)
        );
    }

    #[test]
    fn masks_secrets_everywhere() {
        let mut report = RunReport::new(
            "c".into(),
            "local".into(),
            vec![failed("a", codes::CHECK_BODY, "got s3cret")],
            0,
        );
        report.mask_secrets(&["s3cret".to_string()]);
        let json = serde_json::to_string(&report).unwrap();
        assert!(!json.contains("s3cret"), "{json}");
        assert!(json.contains("<redacted>"));
    }

    #[test]
    fn junit_shape() {
        let report = RunReport::new(
            "Users & co".into(),
            "local".into(),
            vec![
                item("Health", Outcome::Passed),
                failed(
                    "Users/Create",
                    codes::CHECK_STATUS,
                    "expected status 201, got 400",
                ),
                item("Users/Later", Outcome::NotRun),
            ],
            2500,
        );
        let xml = to_junit(&report);
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"apiproof\" tests=\"3\" failures=\"1\" errors=\"0\" skipped=\"1\" time=\"2.500\">\n"));
        assert!(xml.contains("<testsuite name=\"Users &amp; co\""));
        assert!(
            xml.contains("<testcase classname=\"Users &amp; co\" name=\"Health\" time=\"1.234\"/>")
        );
        assert!(xml.contains("<testcase classname=\"Users\" name=\"Create\" time=\"1.234\">\n      <failure type=\"check.status\" message=\"expected status 201, got 400\">"));
        assert!(xml.contains("<skipped/>"));
        assert!(xml.ends_with("</testsuites>\n"));
    }
}
