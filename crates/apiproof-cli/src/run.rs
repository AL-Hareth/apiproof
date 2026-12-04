//! `apiproof run`: parses the arguments, asks for confirmation when needed,
//! and prints the report. All the work happens in `apiproof_core::runner`
//! and `apiproof_core::execute`.

use std::ffi::OsString;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::SystemTime;

use apiproof_core::diagnostic::{Diagnostic, codes, spec};
use apiproof_core::execute::execute;
use apiproof_core::json::to_canonical_string;
use apiproof_core::lint::LintReport;
use apiproof_core::report::{RunReport, to_junit};
use apiproof_core::runner::{Confirmation, RunOptions, RunPlan, load_run};
use apiproof_core::save::finish_run;
use lexopt::prelude::*;

use crate::human::print_run_human;
use crate::output::{
    EXIT_ERROR, Format, lexopt_error, parse_format, print_report_errors, report_json,
    unexpected_argument, unknown_option,
};

pub(crate) const RUN_USAGE: &str = "\
apiproof run - send the collection's requests and check the responses

USAGE:
    apiproof run [PATH] [OPTIONS]

ARGS:
    PATH    A .apiproof directory, or a directory with apiproof.json and
            collection.json. Default: .apiproof

OPTIONS:
    --env <NAME>             Environment to use (default: default_env)
    --var <NAME=VALUE>       Set a variable; beats every other source. Repeatable
    --folder <NAME>          Only run this folder (path or name). Repeatable
    --item <NAME>            Only run this item (path or name). Repeatable
    --bail                   Stop after the first failing item
    --allow-host <HOST>      Also allow this host. Repeatable
    --yes                    Confirm DELETE/PUT/PATCH to non-local hosts
    --insecure               Don't verify TLS certificates
    --follow-redirects       Follow up to 10 redirects (off by default)
    --timeout <SECS>         Per-request timeout (default: 30)
    --format <human|json>    Output format (default: human)
    --junit <FILE>           Also write a JUnit XML report to FILE
    --record                 Save passing responses as examples, and x-meta,
                             into collection.json (redacted)
    -h, --help               Print this help

Every run writes a redacted log to runs/<timestamp>.json in the project.

Exit code 0 all passed, 1 a test failed, 2 config or lint error (nothing
sent) or a file couldn't be written, 3 network error.
";

const RUN_OPTIONS: &[&str] = &[
    "--env",
    "--var",
    "--folder",
    "--item",
    "--bail",
    "--allow-host",
    "--yes",
    "--insecure",
    "--follow-redirects",
    "--timeout",
    "--format",
    "--junit",
    "--record",
    "--help",
];

/// Everything parsed from the command line.
struct RunArgs {
    path: PathBuf,
    options: RunOptions,
    format: Format,
    junit: Option<PathBuf>,
}

/// Runs `apiproof run` and returns its exit code (docs/SPEC.md §10).
pub(crate) fn cmd_run(parser: lexopt::Parser) -> Result<ExitCode, Diagnostic> {
    let args = match parse_run_args(parser)? {
        Some(args) => args,
        None => return Ok(ExitCode::SUCCESS),
    };
    let plan = match load_run(&args.path, &args.options) {
        Ok(plan) => plan,
        Err(problems) => return Ok(print_errors(problems, args.format)),
    };
    let confirmations = plan.confirmations();
    if !confirmations.is_empty() && !ask_to_confirm(&confirmations) {
        let problems = plan.confirmation_errors(&confirmations);
        return Ok(print_errors(problems, args.format));
    }
    let report = run_plan(&plan, !confirmations.is_empty());
    match args.format {
        Format::Json => print!("{}", run_report_json(&report)),
        Format::Human => print_run_human(&report),
    }
    if let Some(path) = &args.junit {
        if let Err(problem) = write_junit(path, &report) {
            return Ok(print_errors(vec![problem], Format::Human));
        }
    }
    Ok(ExitCode::from(report.exit_code))
}

/// Executes the plan on a single-threaded tokio runtime, then records
/// (with `--record`), writes the run log and masks the report.
fn run_plan(plan: &RunPlan, confirmed: bool) -> RunReport {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a single-threaded tokio runtime starts");
    let output = runtime.block_on(execute(plan, confirmed));
    finish_run(plan, output, SystemTime::now())
}

fn run_report_json(report: &RunReport) -> String {
    to_canonical_string(&serde_json::to_value(report).expect("report serializes"))
}

/// Problems found before sending: printed like lint output, exit code 2.
fn print_errors(problems: Vec<Diagnostic>, format: Format) -> ExitCode {
    let report = LintReport::new(problems);
    match format {
        Format::Json => print!("{}", report_json(&report)),
        Format::Human => print_report_errors(&report, "nothing was sent"),
    }
    ExitCode::from(EXIT_ERROR)
}

fn write_junit(path: &Path, report: &RunReport) -> Result<(), Diagnostic> {
    match std::fs::write(path, to_junit(report)) {
        Ok(()) => Ok(()),
        Err(error) => Err(junit_write_error(path, &error)),
    }
}

fn junit_write_error(path: &Path, error: &std::io::Error) -> Diagnostic {
    let file = path.to_string_lossy().replace('\\', "/");
    Diagnostic::error(codes::FILE_WRITE, format!("can't write {file}: {error}"))
        .file(file)
        .expected("a writable file path")
        .hint("check that the directory exists and is writable")
        .spec(spec::RUNNING)
}

// ---------------------------------------------------------------------------
// confirmation
// ---------------------------------------------------------------------------

/// Asks once, on the terminal, before sending DELETE/PUT/PATCH to non-local
/// hosts. With no terminal (CI, agents) the answer is no.
fn ask_to_confirm(confirmations: &[Confirmation]) -> bool {
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return false;
    }
    eprintln!("These requests change data on non-local hosts:");
    for confirmation in confirmations {
        eprintln!(
            "  {} {}  ({})",
            confirmation.method, confirmation.url, confirmation.item_path
        );
    }
    eprint!("Send them? [y/N] ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    if std::io::stdin().lock().read_line(&mut answer).is_err() {
        return false;
    }
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

// ---------------------------------------------------------------------------
// arguments
// ---------------------------------------------------------------------------

/// Parses `run`'s arguments. `None` means help was printed.
fn parse_run_args(mut parser: lexopt::Parser) -> Result<Option<RunArgs>, Diagnostic> {
    let mut path: Option<PathBuf> = None;
    let mut options = RunOptions::default();
    let mut format = Format::Human;
    let mut junit: Option<PathBuf> = None;
    while let Some(arg) = parser.next().map_err(lexopt_error)? {
        match arg {
            Short('h') | Long("help") => {
                print!("{RUN_USAGE}");
                return Ok(None);
            }
            Long("env") => options.env = Some(text_value(&mut parser, "--env")?),
            Long("var") => options
                .vars
                .push(parse_var(&text_value(&mut parser, "--var")?)?),
            Long("folder") => options.folders.push(text_value(&mut parser, "--folder")?),
            Long("item") => options.items.push(text_value(&mut parser, "--item")?),
            Long("bail") => options.bail = true,
            Long("allow-host") => options
                .allow_hosts
                .push(text_value(&mut parser, "--allow-host")?),
            Long("yes") => options.yes = true,
            Long("insecure") => options.insecure = true,
            Long("follow-redirects") => options.follow_redirects = true,
            Long("record") => options.record = true,
            Long("timeout") => {
                options.timeout_secs = parse_timeout(&text_value(&mut parser, "--timeout")?)?
            }
            Long("format") => format = parse_format(&mut parser, "apiproof run")?,
            Long("junit") => junit = Some(PathBuf::from(text_value(&mut parser, "--junit")?)),
            Value(value) if path.is_none() => path = Some(PathBuf::from(value)),
            Value(value) => return Err(unexpected_argument(&value, "apiproof run takes one PATH")),
            other => return Err(unknown_option(&other, RUN_OPTIONS, "apiproof run --help")),
        }
    }
    Ok(Some(RunArgs {
        path: path.unwrap_or_else(|| PathBuf::from(".apiproof")),
        options,
        format,
        junit,
    }))
}

/// An option's value as text; empty values are rejected.
fn text_value(parser: &mut lexopt::Parser, option: &str) -> Result<String, Diagnostic> {
    let value: OsString = parser.value().map_err(lexopt_error)?;
    let text = value.to_string_lossy().into_owned();
    if text.trim().is_empty() {
        return Err(empty_value_error(option));
    }
    Ok(text)
}

fn empty_value_error(option: &str) -> Diagnostic {
    Diagnostic::error(codes::CLI_BAD_VALUE, format!("{option} can't be empty"))
        .expected(format!("a value after {option}"))
        .hint("run `apiproof run --help` to see the options")
        .spec(spec::RUNNING)
}

/// `--var name=value`. The name must be a valid variable name.
fn parse_var(text: &str) -> Result<(String, String), Diagnostic> {
    let (name, value) = match text.split_once('=') {
        Some(pair) => pair,
        None => return Err(bad_var_error(text, "has no `=`")),
    };
    if !apiproof_core::assert::is_variable_name(name) {
        return Err(bad_var_error(text, "has an invalid variable name"));
    }
    Ok((name.to_string(), value.to_string()))
}

fn bad_var_error(text: &str, problem: &str) -> Diagnostic {
    Diagnostic::error(codes::CLI_BAD_VALUE, format!("--var {text:?} {problem}"))
        .expected("NAME=VALUE, with NAME made of letters, digits, `_`, `.` and `-`")
        .found_str(text)
        .hint("for example --var base_url=http://localhost:8080")
        .spec(spec::VARIABLES)
}

/// `--timeout`: a whole number of seconds, at least 1.
fn parse_timeout(text: &str) -> Result<u64, Diagnostic> {
    match text.trim().parse::<u64>() {
        Ok(seconds) if seconds >= 1 => Ok(seconds),
        _ => Err(bad_timeout_error(text)),
    }
}

fn bad_timeout_error(text: &str) -> Diagnostic {
    Diagnostic::error(
        codes::CLI_BAD_VALUE,
        format!("--timeout {text:?} isn't a number of seconds"),
    )
    .expected("a whole number of seconds, at least 1")
    .found_str(text)
    .hint("for example --timeout 10")
    .spec(spec::RUNNING)
}
