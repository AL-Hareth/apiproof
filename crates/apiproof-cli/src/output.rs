//! Output helpers shared by every command: the `--format` option, usage
//! errors, and printing diagnostics in the human format (docs/SPEC.md §13.1).

use std::ffi::OsString;
use std::process::ExitCode;

use apiproof_core::Severity;
use apiproof_core::diagnostic::{Diagnostic, codes, did_you_mean, spec};
use apiproof_core::json::to_canonical_string;
use apiproof_core::lint::LintReport;
use lexopt::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Human,
    Json,
}

/// Exit code 2: config, usage or lint error (docs/SPEC.md §10).
pub(crate) const EXIT_ERROR: u8 = 2;

pub(crate) fn parse_format(
    parser: &mut lexopt::Parser,
    command: &str,
) -> Result<Format, Diagnostic> {
    let v = parser.value().map_err(lexopt_error)?;
    match v.to_string_lossy().as_ref() {
        "human" => Ok(Format::Human),
        "json" => Ok(Format::Json),
        other => Err(Diagnostic::error(
            codes::CLI_BAD_VALUE,
            format!("unknown --format {other:?}"),
        )
        .expected("human or json")
        .found_str(other)
        .hint(format!(
            "use `{command} --format json` for machine-readable output"
        ))
        .spec(spec::LINT)),
    }
}

pub(crate) fn unknown_option(arg: &lexopt::Arg, known: &[&str], help: &str) -> Diagnostic {
    let text = match arg {
        Short(c) => format!("-{c}"),
        Long(l) => format!("--{l}"),
        Value(v) => v.to_string_lossy().into_owned(),
    };
    let d = Diagnostic::error(codes::CLI_UNKNOWN_OPTION, format!("unknown option {text}"))
        .expected(format!("one of: {}", known.join(", ")))
        .found_str(&text)
        .spec(spec::LINT);
    match did_you_mean(&text, known) {
        Some(s) => d.hint(format!("did you mean {s}?")),
        None => d.hint(format!("run `{help}` to see the options")),
    }
}

pub(crate) fn unexpected_argument(v: &OsString, why: &str) -> Diagnostic {
    let text = v.to_string_lossy();
    Diagnostic::error(
        codes::CLI_UNEXPECTED_ARGUMENT,
        format!("unexpected argument {text:?}"),
    )
    .found_str(&text)
    .hint(format!("{why}; remove the extra argument"))
    .spec(spec::LINT)
}

pub(crate) fn lexopt_error(e: lexopt::Error) -> Diagnostic {
    Diagnostic::error(codes::CLI_BAD_VALUE, e.to_string())
        .hint("run `apiproof --help` to see the usage")
        .spec(spec::LINT)
}

pub(crate) fn report_usage_error(d: Diagnostic, format: Format) {
    match format {
        Format::Json => print!("{}", report_json(&LintReport::new(vec![d]))),
        Format::Human => eprint!("{}", format_diagnostic(&d)),
    }
}

pub(crate) fn report_json(report: &LintReport) -> String {
    to_canonical_string(&serde_json::to_value(report).expect("report serializes"))
}

/// One header line, a location line, then expected/found/hint/spec.
pub(crate) fn format_diagnostic(d: &Diagnostic) -> String {
    let severity = match d.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
    };
    let mut head = format!("{severity}[{}]: ", d.code);
    if !d.item_path.is_empty() {
        head.push_str(&d.item_path);
        head.push_str(": ");
    }
    if !d.field.is_empty() {
        head.push_str(&d.field);
        head.push_str(": ");
    }
    head.push_str(&d.message);
    let mut out = format!("{head}\n");
    if !d.file.is_empty() {
        let pos = match (d.line, d.column) {
            (Some(l), Some(c)) => format!(":{l}:{c}"),
            _ => String::new(),
        };
        out.push_str(&format!("  --> {}{pos}\n", d.file));
    }
    for (label, value) in [
        ("expected", d.expected.as_deref()),
        ("found", d.found.as_deref()),
        ("hint", d.hint.as_deref()),
        ("spec", d.spec),
    ] {
        if let Some(v) = value {
            out.push_str(&format!("  {label}: {v}\n"));
        }
    }
    out
}

pub(crate) fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// Prints problems that stopped a command, then a summary line ending in
/// `outcome`, e.g. "nothing was sent".
pub(crate) fn print_report_errors(report: &LintReport, outcome: &str) {
    for diagnostic in &report.diagnostics {
        println!("{}", format_diagnostic(diagnostic));
    }
    println!(
        "failed: {}, {}; {outcome}",
        plural(report.errors, "error"),
        plural(report.warnings, "warning")
    );
}

/// Prints warnings in the human format, one block each.
pub(crate) fn print_warnings(warnings: &[Diagnostic]) {
    for warning in warnings {
        println!("{}", format_diagnostic(warning));
    }
}

/// Problems that stopped a command: printed like lint output, exit 2.
/// `outcome` ends the human summary line, e.g. "nothing was written".
pub(crate) fn print_errors(problems: Vec<Diagnostic>, format: Format, outcome: &str) -> ExitCode {
    let report = LintReport::new(problems);
    match format {
        Format::Json => print!("{}", report_json(&report)),
        Format::Human => print_report_errors(&report, outcome),
    }
    ExitCode::from(EXIT_ERROR)
}

/// Prints a report as one canonical JSON document. Pass
/// `serde_json::to_value(&report)`.
pub(crate) fn print_json(report: Result<serde_json::Value, serde_json::Error>) {
    let value = report.expect("reports serialize");
    print!("{}", to_canonical_string(&value));
}

/// The value of an option that must not be empty, e.g. `--name`.
pub(crate) fn non_empty_value(
    parser: &mut lexopt::Parser,
    option: &str,
    example: &str,
    anchor: &'static str,
) -> Result<String, Diagnostic> {
    let value = parser.value().map_err(lexopt_error)?;
    let text = value.to_string_lossy().trim().to_string();
    if text.is_empty() {
        return Err(empty_value_error(option, example, anchor));
    }
    Ok(text)
}

fn empty_value_error(option: &str, example: &str, anchor: &'static str) -> Diagnostic {
    Diagnostic::error(codes::CLI_BAD_VALUE, format!("{option} can't be empty"))
        .expected(format!("a value for {option}"))
        .hint(format!("for example {option} {example}"))
        .spec(anchor)
}

/// Required options that weren't given: one diagnostic naming them all.
pub(crate) fn missing_options_error(
    missing: &[&str],
    example: &str,
    anchor: &'static str,
) -> Diagnostic {
    Diagnostic::error(
        codes::CLI_BAD_VALUE,
        format!("missing {}", missing.join(", ")),
    )
    .expected(format!("all of: {}", missing.join(", ")))
    .hint(format!("for example `{example}`"))
    .spec(anchor)
}
