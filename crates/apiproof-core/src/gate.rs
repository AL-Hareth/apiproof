//! `apiproof check` (docs/SPEC.md §18.2): one CI gate made of lint, the
//! coverage minimum, the run and, optionally, drift. This module combines
//! the parts' results into one report, exit code and JUnit file; the CLI
//! runs the parts.

use serde::Serialize;

use crate::coverage::{CoverageReport, minimum_failures};
use crate::diagnostic::Diagnostic;
use crate::drift::DriftReport;
use crate::report::{JunitCase, JunitSuite, RunReport, to_junit_with};

/// The coverage part of a check.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckCoverage {
    /// `--min-coverage`, if given.
    pub minimum: Option<usize>,
    #[serde(flatten)]
    pub report: CoverageReport,
}

/// What `apiproof check --format json` prints. Field order is output order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckReport {
    /// As in SPEC §10; the highest code of every part wins.
    pub exit_code: u8,
    /// Why the check failed besides the run: `coverage.*` failures, and
    /// any problem that stopped the drift comparison.
    pub errors: Vec<Diagnostic>,
    /// `None` when the project has no `inventory.json` and no minimum
    /// was asked for.
    pub coverage: Option<CheckCoverage>,
    /// `None` without `--drift`.
    pub drift: Option<DriftReport>,
    pub run: RunReport,
}

/// Combines the parts. `drift_errors` are problems that stopped the drift
/// comparison (exit 2).
pub fn check_report(
    run: RunReport,
    coverage: Option<CheckCoverage>,
    drift: Option<DriftReport>,
    drift_errors: Vec<Diagnostic>,
) -> CheckReport {
    let mut errors = coverage_failures(coverage.as_ref());
    let mut exit_code = run.exit_code;
    let drifted = drift.as_ref().is_some_and(|drift| !drift.drift.is_empty());
    if !errors.is_empty() || drifted {
        exit_code = exit_code.max(1);
    }
    if !drift_errors.is_empty() {
        exit_code = exit_code.max(2);
    }
    errors.extend(drift_errors);
    CheckReport {
        exit_code,
        errors,
        coverage,
        drift,
        run,
    }
}

fn coverage_failures(coverage: Option<&CheckCoverage>) -> Vec<Diagnostic> {
    let coverage = match coverage {
        Some(coverage) => coverage,
        None => return Vec::new(),
    };
    match coverage.minimum {
        Some(minimum) => minimum_failures(&coverage.report, minimum),
        None => Vec::new(),
    }
}

/// The run's JUnit XML, plus a `coverage` suite when a minimum was given
/// and a `drift` suite with `--drift`.
pub fn check_junit(report: &CheckReport) -> String {
    let mut suites = Vec::new();
    if let Some(suite) = coverage_suite(report) {
        suites.push(suite);
    }
    if let Some(drift) = &report.drift {
        suites.push(drift_suite(drift));
    }
    to_junit_with(&report.run, &suites)
}

/// One `minimum coverage` case, failing with every coverage failure.
fn coverage_suite(report: &CheckReport) -> Option<JunitSuite> {
    let coverage = report.coverage.as_ref()?;
    let minimum = coverage.minimum?;
    let failures = minimum_failures(&coverage.report, minimum);
    Some(JunitSuite {
        name: "coverage".to_string(),
        cases: vec![JunitCase {
            classname: "coverage".to_string(),
            name: format!("at least {minimum}% of endpoints tested"),
            failures,
        }],
    })
}

/// One case per compared item, failing with its drift findings.
fn drift_suite(drift: &DriftReport) -> JunitSuite {
    let mut cases: Vec<JunitCase> = Vec::new();
    for finding in &drift.drift {
        let position = cases.iter().position(|case| case.name == finding.item_path);
        match position {
            Some(position) => cases[position].failures.push(finding.clone()),
            None => cases.push(JunitCase {
                classname: "drift".to_string(),
                name: finding.item_path.clone(),
                failures: vec![finding.clone()],
            }),
        }
    }
    let unchanged = drift.compared.saturating_sub(cases.len());
    if unchanged > 0 {
        cases.push(JunitCase {
            classname: "drift".to_string(),
            name: format!("{unchanged} other items match their recorded examples"),
            failures: Vec::new(),
        });
    }
    JunitSuite {
        name: "drift".to_string(),
        cases,
    }
}
