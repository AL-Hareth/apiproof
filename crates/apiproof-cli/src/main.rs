//! The `apiproof` binary. Parses arguments and formats output only; all logic
//! lives in `apiproof-core`.

// Usage errors are rare, cold-path values; boxing every `Diagnostic` here
// would only add noise.
#![allow(clippy::result_large_err)]

mod add;
mod check;
mod coverage;
mod diff;
mod export;
mod human;
mod inventory;
mod output;
mod run;
mod viewer;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use apiproof_core::diagnostic::{Diagnostic, codes, did_you_mean, spec};
use apiproof_core::init::InitReport;
use apiproof_core::json::to_canonical_string;
use apiproof_core::lint::{LintReport, lint_path};
use apiproof_core::{init, lint};
use lexopt::prelude::*;

use output::{
    EXIT_ERROR, Format, format_diagnostic, lexopt_error, parse_format, plural, report_json,
    report_usage_error, unexpected_argument, unknown_option,
};

const USAGE: &str = "\
apiproof - API testing and docs for AI agents

USAGE:
    apiproof <COMMAND> [OPTIONS]

COMMANDS:
    init             Create .apiproof/ in a project and add the gitignore entries
    lint             Check a project or collection file for problems
    inventory        Record (add) and list the endpoints in your code
    add              Add a request item for one endpoint to the collection
    coverage         Show which inventory endpoints have no test
    run              Send the collection's requests and check the responses
    serve            Browse the docs in a local web viewer
    build            Export the docs as a static site
    diff             Compare the last run with the recorded examples
    check            Lint, coverage and run in one command, for CI
    export-postman   Write a Postman collection with test scripts

OPTIONS:
    -h, --help       Print this help (or a command's help: apiproof lint --help)
    -V, --version    Print the version
";

const LINT_USAGE: &str = "\
apiproof lint - check a project or collection file for problems

USAGE:
    apiproof lint [PATH] [--format human|json]

ARGS:
    PATH    A .apiproof directory, a directory with collection.json, or a
            collection .json file. Default: .apiproof

OPTIONS:
    --format <human|json>    Output format (default: human)
    -h, --help               Print this help

Exit code 0 when there are no errors (warnings allowed), 2 otherwise.
";

const INIT_USAGE: &str = "\
apiproof init - create .apiproof/ in a project

USAGE:
    apiproof init [DIR] [--name NAME] [--format human|json]

ARGS:
    DIR    Project root (default: the current directory)

OPTIONS:
    --name <NAME>            Project name (default: the directory name)
    --format <human|json>    Output format (default: human)
    -h, --help               Print this help

Existing files are never overwritten. Safe to run again.
";

const COMMANDS: &[&str] = &[
    "init",
    "lint",
    "inventory",
    "add",
    "coverage",
    "run",
    "serve",
    "build",
    "diff",
    "check",
    "export-postman",
];

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let format = sniff_format(&args);
    match run(args) {
        Ok(code) => code,
        Err(d) => {
            report_usage_error(d, format);
            ExitCode::from(EXIT_ERROR)
        }
    }
}

/// Looks for `--format json` before parsing, so usage errors can be JSON too.
fn sniff_format(args: &[OsString]) -> Format {
    let json = args
        .windows(2)
        .any(|w| w[0] == "--format" && w[1] == "json")
        || args.iter().any(|a| a == "--format=json");
    if json { Format::Json } else { Format::Human }
}

fn run(args: Vec<OsString>) -> Result<ExitCode, Diagnostic> {
    let mut parser = lexopt::Parser::from_args(args);
    match parser.next().map_err(lexopt_error)? {
        None | Some(Short('h') | Long("help")) => {
            print!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        Some(Short('V') | Long("version")) => {
            println!("apiproof {}", apiproof_core::VERSION);
            Ok(ExitCode::SUCCESS)
        }
        Some(Value(cmd)) => match cmd.to_string_lossy().as_ref() {
            "lint" => cmd_lint(parser),
            "init" => cmd_init(parser),
            "inventory" => inventory::cmd_inventory(parser),
            "add" => add::cmd_add(parser),
            "coverage" => coverage::cmd_coverage(parser),
            "run" => run::cmd_run(parser),
            "serve" => viewer::cmd_serve(parser),
            "build" => viewer::cmd_build(parser),
            "export-postman" => export::cmd_export_postman(parser),
            "diff" => diff::cmd_diff(parser),
            "check" => check::cmd_check(parser),
            other => {
                let d = Diagnostic::error(
                    codes::CLI_UNKNOWN_COMMAND,
                    format!("unknown command {other:?}"),
                )
                .expected(format!("one of: {}", COMMANDS.join(", ")))
                .found_str(other)
                .spec(spec::LINT);
                Err(match did_you_mean(other, COMMANDS) {
                    Some(s) => d.hint(format!("did you mean `apiproof {s}`?")),
                    None => d.hint("run `apiproof --help` to see the commands"),
                })
            }
        },
        Some(arg) => Err(unknown_option(
            &arg,
            &["--help", "--version"],
            "apiproof --help",
        )),
    }
}

fn cmd_lint(mut parser: lexopt::Parser) -> Result<ExitCode, Diagnostic> {
    let mut path: Option<PathBuf> = None;
    let mut format = Format::Human;
    while let Some(arg) = parser.next().map_err(lexopt_error)? {
        match arg {
            Short('h') | Long("help") => {
                print!("{LINT_USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            Long("format") => format = parse_format(&mut parser, "apiproof lint")?,
            Value(v) if path.is_none() => path = Some(PathBuf::from(v)),
            Value(v) => return Err(unexpected_argument(&v, "apiproof lint takes one PATH")),
            other => {
                return Err(unknown_option(
                    &other,
                    &["--format", "--help"],
                    "apiproof lint --help",
                ));
            }
        }
    }
    let path = path.unwrap_or_else(|| PathBuf::from(".apiproof"));
    let report = lint_path(&path);
    match format {
        Format::Json => print!("{}", report_json(&report)),
        Format::Human => print_report_human(&report, &lint::display_path(&path)),
    }
    Ok(if report.has_errors() {
        ExitCode::from(EXIT_ERROR)
    } else {
        ExitCode::SUCCESS
    })
}

fn cmd_init(mut parser: lexopt::Parser) -> Result<ExitCode, Diagnostic> {
    let mut dir: Option<PathBuf> = None;
    let mut name: Option<String> = None;
    let mut format = Format::Human;
    while let Some(arg) = parser.next().map_err(lexopt_error)? {
        match arg {
            Short('h') | Long("help") => {
                print!("{INIT_USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            Long("format") => format = parse_format(&mut parser, "apiproof init")?,
            Long("name") => {
                let v = parser.value().map_err(lexopt_error)?;
                let v = v.to_string_lossy().trim().to_string();
                if v.is_empty() {
                    return Err(
                        Diagnostic::error(codes::CLI_BAD_VALUE, "--name can't be empty")
                            .expected("a project name")
                            .hint("for example --name \"Users API\"")
                            .spec(spec::LAYOUT),
                    );
                }
                name = Some(v);
            }
            Value(v) if dir.is_none() => dir = Some(PathBuf::from(v)),
            Value(v) => return Err(unexpected_argument(&v, "apiproof init takes one DIR")),
            other => {
                return Err(unknown_option(
                    &other,
                    &["--name", "--format", "--help"],
                    "apiproof init --help",
                ));
            }
        }
    }
    let dir = dir.unwrap_or_else(|| PathBuf::from("."));
    match init::init(&dir, name.as_deref()) {
        Ok(report) => {
            match format {
                Format::Json => print!(
                    "{}",
                    to_canonical_string(&serde_json::to_value(&report).expect("report serializes"))
                ),
                Format::Human => print_init_human(&report),
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(d) => {
            let report = LintReport::new(vec![*d]);
            match format {
                Format::Json => print!("{}", report_json(&report)),
                Format::Human => eprint!("{}", format_diagnostic(&report.diagnostics[0])),
            }
            Ok(ExitCode::from(EXIT_ERROR))
        }
    }
}

fn print_report_human(report: &LintReport, path: &str) {
    for d in &report.diagnostics {
        println!("{}", format_diagnostic(d));
    }
    if report.diagnostics.is_empty() {
        println!("ok: no problems found in {path}");
    } else {
        let status = if report.has_errors() { "failed" } else { "ok" };
        println!(
            "{status}: {}, {} in {path}",
            plural(report.errors, "error"),
            plural(report.warnings, "warning")
        );
    }
}

fn print_init_human(report: &InitReport) {
    for f in &report.created {
        println!("created {f}");
    }
    for f in &report.skipped {
        println!("skipped {f} (already exists)");
    }
    if report.gitignore_added.is_empty() {
        println!("{}: entries already present", report.gitignore);
    } else {
        println!(
            "{}: added {}",
            report.gitignore,
            report.gitignore_added.join(", ")
        );
    }
    println!(
        "next: add requests to {}/collection.json, then run `apiproof lint {}`",
        report.project_dir, report.project_dir
    );
}
