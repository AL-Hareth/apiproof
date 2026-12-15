//! `apiproof export-postman` (docs/SPEC.md §17): parse the arguments and
//! print the outcome. The export is built in `apiproof_core::postman`.

use std::path::PathBuf;
use std::process::ExitCode;

use apiproof_core::diagnostic::{Diagnostic, spec};
use apiproof_core::postman::{ExportOptions, ExportReport, export_project};
use lexopt::prelude::*;

use crate::output::{
    Format, lexopt_error, missing_options_error, parse_format, print_errors, print_json,
    print_warnings, unexpected_argument, unknown_option,
};

pub(crate) const EXPORT_USAGE: &str = "\
apiproof export-postman - write a Postman collection with test scripts

USAGE:
    apiproof export-postman [PATH] --out FILE [--strip-extensions] [--format human|json]

ARGS:
    PATH    A .apiproof directory, or a directory with apiproof.json and
            collection.json. Default: .apiproof

OPTIONS:
    --out <FILE>             The Postman collection to write (required)
    --strip-extensions       Leave the x-assert, x-volatile and x-meta keys out
    --format <human|json>    Output format (default: human)
    -h, --help               Print this help

Each item's x-assert becomes pm.test scripts, and captures become
pm.environment.set calls, so the export runs in Postman and Newman. The
collection in the repo stays the source of truth: edits made in Postman
aren't imported back. Import environments/<name>.json as the Postman
environment. Exit code 2 if the project doesn't lint or the file can't be
written.
";

const OPTIONS: &[&str] = &["--out", "--strip-extensions", "--format", "--help"];

/// `apiproof export-postman`'s arguments.
struct ExportArgs {
    path: PathBuf,
    out: PathBuf,
    options: ExportOptions,
    format: Format,
}

/// Runs `apiproof export-postman`.
pub(crate) fn cmd_export_postman(parser: lexopt::Parser) -> Result<ExitCode, Diagnostic> {
    let args = match parse_args(parser)? {
        Some(args) => args,
        None => return Ok(ExitCode::SUCCESS),
    };
    let report = match export_project(&args.path, &args.out, args.options) {
        Ok(report) => report,
        Err(problems) => return Ok(print_errors(problems, args.format, "nothing was written")),
    };
    match args.format {
        Format::Json => print_json(serde_json::to_value(&report)),
        Format::Human => print_exported(&report),
    }
    Ok(ExitCode::SUCCESS)
}

/// Parses the arguments; `None` after printing the help.
fn parse_args(mut parser: lexopt::Parser) -> Result<Option<ExportArgs>, Diagnostic> {
    let mut path: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut options = ExportOptions::default();
    let mut format = Format::Human;
    while let Some(arg) = parser.next().map_err(lexopt_error)? {
        match arg {
            Short('h') | Long("help") => {
                print!("{EXPORT_USAGE}");
                return Ok(None);
            }
            Long("out") => out = Some(PathBuf::from(parser.value().map_err(lexopt_error)?)),
            Long("strip-extensions") => options.strip_extensions = true,
            Long("format") => format = parse_format(&mut parser, "apiproof export-postman")?,
            Value(value) if path.is_none() => path = Some(PathBuf::from(value)),
            Value(value) => {
                return Err(unexpected_argument(
                    &value,
                    "apiproof export-postman takes one PATH",
                ));
            }
            other => {
                return Err(unknown_option(
                    &other,
                    OPTIONS,
                    "apiproof export-postman --help",
                ));
            }
        }
    }
    let out = match out {
        Some(out) => out,
        None => {
            return Err(missing_options_error(
                &["--out"],
                "apiproof export-postman --out postman/collection.json",
                spec::EXPORT_POSTMAN,
            ));
        }
    };
    Ok(Some(ExportArgs {
        path: path.unwrap_or_else(|| PathBuf::from(".apiproof")),
        out,
        options,
        format,
    }))
}

fn print_exported(report: &ExportReport) {
    print_warnings(&report.warnings);
    println!(
        "wrote {}: {} items, {} with test scripts ({} tests)",
        report.out, report.items, report.scripts, report.tests
    );
    println!(
        "next: import it into Postman with an environment from environments/, or run `newman run {}`",
        report.out
    );
}
