//! `apiproof check` (docs/SPEC.md §18.2): lint, the coverage minimum, the
//! run and optionally drift, as one CI gate with one exit code. The parts
//! live in `apiproof_core`; `apiproof_core::gate` combines them.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use apiproof_core::coverage::project_coverage;
use apiproof_core::diagnostic::{Diagnostic, codes, spec};
use apiproof_core::drift::{DriftReport, project_drift};
use apiproof_core::gate::{CheckCoverage, CheckReport, check_junit, check_report};
use apiproof_core::report::RunReport;
use apiproof_core::runner::load_run;

use crate::diff::print_drift;
use crate::human::print_run_human;
use crate::output::{
    Format, format_diagnostic, lexopt_error, plural, print_json, unexpected_argument,
};
use crate::run::{
    OwnedArg, RunArgs, apply_run_option, ask_to_confirm, print_errors, run_plan, write_junit_xml,
};

pub(crate) const CHECK_USAGE: &str = "\
apiproof check - lint, coverage and run in one command, for CI

USAGE:
    apiproof check [PATH] [--min-coverage N] [--drift] [RUN OPTIONS]

ARGS:
    PATH    A .apiproof directory, or a directory with apiproof.json and
            collection.json. Default: .apiproof

OPTIONS:
    --min-coverage <N>       Fail unless at least N% (0-100) of the endpoints
                             in inventory.json have a request item
    --drift                  Also compare the run with the recorded examples,
                             like `apiproof diff`, and fail on any difference
    -h, --help               Print this help

    Every `apiproof run` option is accepted too: --env, --var, --folder,
    --item, --bail, --allow-host, --yes, --insecure, --follow-redirects,
    --timeout, --format, --junit and --record. --junit adds a coverage
    suite (with --min-coverage) and a drift suite (with --drift).

The project is linted first; with lint errors nothing is sent. Coverage
failures name each untested endpoint and where its route is defined.
Exit code 0 all passed, 1 a test failed, coverage is below the minimum or
the docs drifted, 2 config or lint error, 3 network error.
";

const OPTIONS: &[&str] = &[
    "--min-coverage",
    "--drift",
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

/// `apiproof check`'s arguments.
struct CheckArgs {
    run: RunArgs,
    min_coverage: Option<usize>,
    drift: bool,
}

/// Runs `apiproof check`.
pub(crate) fn cmd_check(parser: lexopt::Parser) -> Result<ExitCode, Diagnostic> {
    let args = match parse_args(parser)? {
        Some(args) => args,
        None => return Ok(ExitCode::SUCCESS),
    };
    let format = args.run.format;
    let plan = match load_run(&args.run.path, &args.run.options) {
        Ok(plan) => plan,
        Err(problems) => return Ok(print_errors(problems, format)),
    };
    let coverage = match check_coverage(&args.run.path, args.min_coverage) {
        Ok(coverage) => coverage,
        Err(problems) => return Ok(print_errors(problems, format)),
    };
    let confirmations = plan.confirmations();
    if !confirmations.is_empty() && !ask_to_confirm(&confirmations) {
        return Ok(print_errors(
            plan.confirmation_errors(&confirmations),
            format,
        ));
    }
    let run = run_plan(&plan, !confirmations.is_empty());
    let (drift, drift_errors) = if args.drift {
        compare_with_examples(&args.run.path, &run)
    } else {
        (None, Vec::new())
    };
    let report = check_report(run, coverage, drift, drift_errors);
    match format {
        Format::Json => print_json(serde_json::to_value(&report)),
        Format::Human => print_check(&report),
    }
    if let Some(path) = &args.run.junit {
        if let Err(problem) = write_junit_xml(path, &check_junit(&report)) {
            return Ok(print_errors(vec![problem], Format::Human));
        }
    }
    Ok(ExitCode::from(report.exit_code))
}

/// The coverage part. Without `inventory.json` there is no coverage to
/// check, which is an error only when a minimum was asked for.
fn check_coverage(
    path: &Path,
    minimum: Option<usize>,
) -> Result<Option<CheckCoverage>, Vec<Diagnostic>> {
    match project_coverage(path) {
        Ok(coverage) => Ok(Some(CheckCoverage {
            minimum,
            report: coverage.report,
        })),
        Err(problems) if minimum.is_none() && is_missing_inventory(&problems) => Ok(None),
        Err(problems) => Err(problems),
    }
}

fn is_missing_inventory(problems: &[Diagnostic]) -> bool {
    problems.len() == 1 && problems[0].code == codes::FILE_MISSING
}

/// Drift between the run's own log and the recorded examples.
fn compare_with_examples(path: &Path, run: &RunReport) -> (Option<DriftReport>, Vec<Diagnostic>) {
    let log = match &run.log {
        Some(log) => PathBuf::from(log),
        None => return (None, vec![no_log_error()]),
    };
    match project_drift(path, Some(&log)) {
        Ok(drift) => (Some(drift), Vec::new()),
        Err(problems) => (None, problems),
    }
}

fn no_log_error() -> Diagnostic {
    Diagnostic::error(
        codes::DIFF_NO_RUN_LOG,
        "the run wrote no log, so there's nothing to compare for --drift",
    )
    .expected("a run log in runs/")
    .hint("check the file.write error above, then run again")
    .spec(spec::CHECK)
}

// ---------------------------------------------------------------------------
// output
// ---------------------------------------------------------------------------

/// The run, then the coverage and drift parts, then one verdict line.
fn print_check(report: &CheckReport) {
    print_run_human(&report.run);
    if let Some(coverage) = &report.coverage {
        println!();
        println!(
            "coverage: {} of {} endpoints tested ({}%){}",
            coverage.report.covered,
            coverage.report.total,
            coverage.report.percent,
            minimum_note(coverage.minimum)
        );
    }
    if let Some(drift) = &report.drift {
        println!();
        print_drift(drift);
    }
    for error in &report.errors {
        println!();
        print!("{}", format_diagnostic(error));
    }
    println!();
    println!("{}", verdict(report));
}

fn minimum_note(minimum: Option<usize>) -> String {
    match minimum {
        Some(minimum) => format!(", minimum {minimum}%"),
        None => String::new(),
    }
}

/// `check: passed` or `check: failed (...)` with what failed.
fn verdict(report: &CheckReport) -> String {
    let mut reasons = Vec::new();
    let run = &report.run;
    if run.failed > 0 {
        reasons.push(format!("{} failed", plural(run.failed, "item")));
    }
    if run.network_errors > 0 {
        reasons.push(plural(run.network_errors, "network error"));
    }
    if !run.errors.is_empty() {
        reasons.push(plural(run.errors.len(), "write error"));
    }
    let below_minimum = report
        .errors
        .iter()
        .any(|error| error.code == codes::COVERAGE_BELOW_MINIMUM);
    if below_minimum {
        reasons.push("coverage below the minimum".to_string());
    }
    if let Some(drift) = &report.drift {
        if !drift.drift.is_empty() {
            reasons.push(format!(
                "docs drifted ({})",
                plural(drift.drift.len(), "difference")
            ));
        }
    }
    if reasons.is_empty() && report.exit_code == 0 {
        return "check: passed".to_string();
    }
    if reasons.is_empty() {
        reasons.push("see the errors above".to_string());
    }
    format!("check: failed ({})", reasons.join(", "))
}

// ---------------------------------------------------------------------------
// arguments
// ---------------------------------------------------------------------------

/// Parses the arguments; `None` after printing the help.
fn parse_args(mut parser: lexopt::Parser) -> Result<Option<CheckArgs>, Diagnostic> {
    let mut args = CheckArgs {
        run: RunArgs::new(),
        min_coverage: None,
        drift: false,
    };
    let mut path_given = false;
    while let Some(arg) = parser.next().map_err(lexopt_error)? {
        let arg = OwnedArg::from(arg);
        if arg.is_help() {
            print!("{CHECK_USAGE}");
            return Ok(None);
        }
        match arg.long() {
            Some("min-coverage") => {
                args.min_coverage = Some(parse_minimum(&mut parser)?);
                continue;
            }
            Some("drift") => {
                args.drift = true;
                continue;
            }
            _ => {}
        }
        if apply_run_option(&arg, &mut parser, &mut args.run)? {
            continue;
        }
        match arg {
            OwnedArg::Value(value) if !path_given => {
                args.run.path = PathBuf::from(value);
                path_given = true;
            }
            OwnedArg::Value(value) => {
                return Err(unexpected_argument(&value, "apiproof check takes one PATH"));
            }
            other => return Err(other.unknown(OPTIONS, "apiproof check --help")),
        }
    }
    Ok(Some(args))
}

/// `--min-coverage N`: a whole percentage from 0 to 100.
fn parse_minimum(parser: &mut lexopt::Parser) -> Result<usize, Diagnostic> {
    let value = parser.value().map_err(lexopt_error)?;
    let text = value.to_string_lossy().into_owned();
    match text.trim().trim_end_matches('%').parse::<usize>() {
        Ok(percent) if percent <= 100 => Ok(percent),
        _ => Err(bad_minimum_error(&text)),
    }
}

fn bad_minimum_error(text: &str) -> Diagnostic {
    Diagnostic::error(
        codes::CLI_BAD_VALUE,
        format!("--min-coverage {text:?} isn't a percentage"),
    )
    .expected("a whole number from 0 to 100")
    .found_str(text)
    .hint("for example --min-coverage 80")
    .spec(spec::CHECK)
}
