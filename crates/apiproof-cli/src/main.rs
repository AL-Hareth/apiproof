//! The `apiproof` binary. Parses arguments and formats output only; all logic
//! lives in `apiproof-core`.

// Usage errors are rare, cold-path values; boxing every `Diagnostic` here
// would only add noise.
#![allow(clippy::result_large_err)]

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use apiproof_core::diagnostic::{Diagnostic, codes, did_you_mean, spec};
use apiproof_core::init::InitReport;
use apiproof_core::json::to_canonical_string;
use apiproof_core::lint::{LintReport, lint_path};
use apiproof_core::{Severity, init, lint};
use lexopt::prelude::*;

const USAGE: &str = "\
apiproof - API testing and docs for AI agents

USAGE:
    apiproof <COMMAND> [OPTIONS]

COMMANDS:
    init     Create .apiproof/ in a project and add the gitignore entries
    lint     Check a project or collection file for problems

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

const COMMANDS: &[&str] = &["init", "lint"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Human,
    Json,
}

/// Exit code 2: config, usage or lint error (docs/SPEC.md §10).
const EXIT_ERROR: u8 = 2;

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

fn parse_format(parser: &mut lexopt::Parser, command: &str) -> Result<Format, Diagnostic> {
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

fn unknown_option(arg: &lexopt::Arg, known: &[&str], help: &str) -> Diagnostic {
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

fn unexpected_argument(v: &OsString, why: &str) -> Diagnostic {
    let text = v.to_string_lossy();
    Diagnostic::error(
        codes::CLI_UNEXPECTED_ARGUMENT,
        format!("unexpected argument {text:?}"),
    )
    .found_str(&text)
    .hint(format!("{why}; remove the extra argument"))
    .spec(spec::LINT)
}

fn lexopt_error(e: lexopt::Error) -> Diagnostic {
    Diagnostic::error(codes::CLI_BAD_VALUE, e.to_string())
        .hint("run `apiproof --help` to see the usage")
        .spec(spec::LINT)
}

fn report_usage_error(d: Diagnostic, format: Format) {
    match format {
        Format::Json => print!("{}", report_json(&LintReport::new(vec![d]))),
        Format::Human => eprint!("{}", format_diagnostic(&d)),
    }
}

fn report_json(report: &LintReport) -> String {
    to_canonical_string(&serde_json::to_value(report).expect("report serializes"))
}

/// One header line, a location line, then expected/found/hint/spec.
fn format_diagnostic(d: &Diagnostic) -> String {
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

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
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
