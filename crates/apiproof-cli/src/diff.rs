//! `apiproof diff` (docs/SPEC.md §18.1): parse the arguments and print the
//! drift between the run log and the recorded examples. The comparison is
//! in `apiproof_core::drift`.

use std::path::PathBuf;
use std::process::ExitCode;

use apiproof_core::diagnostic::Diagnostic;
use apiproof_core::drift::{DriftReport, project_drift};
use lexopt::prelude::*;

use crate::output::{
    Format, format_diagnostic, lexopt_error, parse_format, plural, print_errors, print_json,
    print_warnings, unexpected_argument, unknown_option,
};

pub(crate) const DIFF_USAGE: &str = "\
apiproof diff - compare the last run with the recorded examples

USAGE:
    apiproof diff [PATH] [--log FILE] [--format human|json]

ARGS:
    PATH    A .apiproof directory, or a directory with apiproof.json and
            collection.json. Default: .apiproof

OPTIONS:
    --log <FILE>             The run log to compare (default: the newest in runs/)
    --format <human|json>    Output format (default: human)
    -h, --help               Print this help

For each item, the response in the run log is compared with the item's
recorded example for the same status: a status with no example, body
fields added or removed, and fields whose JSON type changed. Values aren't
compared, and x-volatile paths are ignored. Exit code 0 no drift, 1 drift,
2 if the project doesn't lint or there's no run log.
";

const OPTIONS: &[&str] = &["--log", "--format", "--help"];

/// Runs `apiproof diff`.
pub(crate) fn cmd_diff(mut parser: lexopt::Parser) -> Result<ExitCode, Diagnostic> {
    let mut path: Option<PathBuf> = None;
    let mut log: Option<PathBuf> = None;
    let mut format = Format::Human;
    while let Some(arg) = parser.next().map_err(lexopt_error)? {
        match arg {
            Short('h') | Long("help") => {
                print!("{DIFF_USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            Long("log") => log = Some(PathBuf::from(parser.value().map_err(lexopt_error)?)),
            Long("format") => format = parse_format(&mut parser, "apiproof diff")?,
            Value(value) if path.is_none() => path = Some(PathBuf::from(value)),
            Value(value) => {
                return Err(unexpected_argument(&value, "apiproof diff takes one PATH"));
            }
            other => return Err(unknown_option(&other, OPTIONS, "apiproof diff --help")),
        }
    }
    let path = path.unwrap_or_else(|| PathBuf::from(".apiproof"));
    let report = match project_drift(&path, log.as_deref()) {
        Ok(report) => report,
        Err(problems) => return Ok(print_errors(problems, format, "nothing was compared")),
    };
    match format {
        Format::Json => print_json(serde_json::to_value(&report)),
        Format::Human => print_drift(&report),
    }
    Ok(drift_exit_code(&report))
}

/// 1 when anything drifted, else 0.
pub(crate) fn drift_exit_code(report: &DriftReport) -> ExitCode {
    if report.drift.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// The findings, then one summary line.
pub(crate) fn print_drift(report: &DriftReport) {
    print_warnings(&report.warnings);
    for finding in &report.drift {
        println!("{}", format_diagnostic(finding));
    }
    if !report.undocumented.is_empty() {
        println!(
            "{} no recorded example yet (`apiproof run --record` adds them): {}",
            have(report.undocumented.len()),
            report.undocumented.join(", ")
        );
    }
    println!("{}", summary_line(report));
}

/// `1 item has` / `3 items have`.
fn have(count: usize) -> String {
    let verb = if count == 1 { "has" } else { "have" };
    format!("{} {verb}", plural(count, "item"))
}

fn summary_line(report: &DriftReport) -> String {
    let compared = plural(report.compared, "item");
    if report.drift.is_empty() {
        return format!(
            "no drift: {compared} match their recorded examples (log: {})",
            report.log
        );
    }
    format!(
        "drift: {} across {compared} compared (log: {})",
        plural(report.drift.len(), "difference"),
        report.log
    )
}
