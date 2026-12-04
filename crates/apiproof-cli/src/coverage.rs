//! `apiproof coverage` (docs/SPEC.md §16.2): parse the arguments and print
//! the report from `apiproof_core::coverage`.

use std::path::PathBuf;
use std::process::ExitCode;

use apiproof_core::coverage::{Coverage, ItemRef, project_coverage};
use apiproof_core::diagnostic::Diagnostic;
use lexopt::prelude::*;
use serde_json::Value;

use crate::output::{
    Format, lexopt_error, parse_format, print_errors, print_json, print_warnings,
    unexpected_argument, unknown_option,
};

pub(crate) const COVERAGE_USAGE: &str = "\
apiproof coverage - compare the inventory with the collection

USAGE:
    apiproof coverage [PATH] [--format human|json]

ARGS:
    PATH    A .apiproof directory, or a directory with apiproof.json and
            collection.json. Default: .apiproof

OPTIONS:
    --format <human|json>    Output format (default: human)
    -h, --help               Print this help

Lists the endpoints in inventory.json that no request item tests (with an
`apiproof add` command for each), the items that match no endpoint, and the
statuses each tested endpoint is checked for. Exit code 0, or 2 if the
project doesn't lint or has no inventory.json.
";

const OPTIONS: &[&str] = &["--format", "--help"];

/// Runs `apiproof coverage`.
pub(crate) fn cmd_coverage(mut parser: lexopt::Parser) -> Result<ExitCode, Diagnostic> {
    let mut path: Option<PathBuf> = None;
    let mut format = Format::Human;
    while let Some(arg) = parser.next().map_err(lexopt_error)? {
        match arg {
            Short('h') | Long("help") => {
                print!("{COVERAGE_USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            Long("format") => format = parse_format(&mut parser, "apiproof coverage")?,
            Value(value) if path.is_none() => path = Some(PathBuf::from(value)),
            Value(value) => {
                return Err(unexpected_argument(
                    &value,
                    "apiproof coverage takes one PATH",
                ));
            }
            other => return Err(unknown_option(&other, OPTIONS, "apiproof coverage --help")),
        }
    }
    let path = path.unwrap_or_else(|| PathBuf::from(".apiproof"));
    let coverage = match project_coverage(&path) {
        Ok(coverage) => coverage,
        Err(problems) => return Ok(print_errors(problems, format, "no coverage computed")),
    };
    match format {
        Format::Json => print_json(coverage_json(&coverage)),
        Format::Human => print_coverage(&coverage),
    }
    Ok(ExitCode::SUCCESS)
}

/// The report, with the warnings appended.
fn coverage_json(coverage: &Coverage) -> Result<Value, serde_json::Error> {
    let mut document = serde_json::to_value(&coverage.report)?;
    let warnings = serde_json::to_value(&coverage.warnings)?;
    if let Value::Object(fields) = &mut document {
        fields.insert("warnings".to_string(), warnings);
    }
    Ok(document)
}

fn print_coverage(coverage: &Coverage) {
    let report = &coverage.report;
    print_warnings(&coverage.warnings);
    if !report.tested.is_empty() {
        println!("tested:");
    }
    for endpoint in &report.tested {
        println!("  {} {}", endpoint.method, endpoint.path);
        for item in &endpoint.items {
            println!("    {}{}", item.path, statuses(item));
        }
    }
    if !report.untested.is_empty() {
        println!("untested:");
    }
    for endpoint in &report.untested {
        let source = &endpoint.source;
        println!(
            "  {} {}  ({}:{})",
            endpoint.method, endpoint.path, source.file, source.line
        );
        println!("    {}", endpoint.add_command);
    }
    if !report.unmatched_items.is_empty() {
        println!("items that match no endpoint:");
    }
    for item in &report.unmatched_items {
        println!("  {}  {} {}", item.path, item.method, item.url);
    }
    println!(
        "coverage: {} of {} endpoints tested ({}%)",
        report.covered, report.total, report.percent
    );
}

/// ` (expects 201, 4xx)`, or nothing when the item checks no status.
fn statuses(item: &ItemRef) -> String {
    if item.statuses.is_empty() {
        return String::new();
    }
    format!(" (expects {})", item.statuses.join(", "))
}
