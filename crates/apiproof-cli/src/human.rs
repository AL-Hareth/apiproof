//! The human format for `apiproof run` (docs/SPEC.md §14): one line per
//! item, failure details indented under it, then a summary line. Colour is
//! used only when stdout is a terminal and `NO_COLOR` isn't set.

use std::io::IsTerminal;

use apiproof_core::record::ExampleChange;
use apiproof_core::report::{ItemFailure, ItemResult, Outcome, RunReport};

use crate::output::{format_diagnostic, plural};

const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";

/// Wraps text in an ANSI colour, or not.
struct Painter {
    enabled: bool,
}

impl Painter {
    /// Colour on a terminal unless `NO_COLOR` is set (https://no-color.org).
    fn for_stdout() -> Painter {
        let no_color = std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
        Painter {
            enabled: std::io::stdout().is_terminal() && !no_color,
        }
    }

    fn paint(&self, colour: &str, text: &str) -> String {
        if self.enabled {
            format!("{colour}{text}{RESET}")
        } else {
            text.to_string()
        }
    }
}

/// Prints the whole report.
pub(crate) fn print_run_human(report: &RunReport) {
    let painter = Painter::for_stdout();
    for item in &report.items {
        println!("{}", item_line(item, &painter));
        for failure in &item.failures {
            print!("{}", failure_block(failure, &painter));
        }
    }
    println!();
    println!("{}", summary_line(report, &painter));
    if let Some(line) = recorded_line(report) {
        println!("{line}");
    }
    if let Some(log) = &report.log {
        println!("{}", painter.paint(DIM, &format!("log: {log}")));
    }
    for error in &report.errors {
        print!("{}", format_diagnostic(error));
    }
    if !report.warnings.is_empty() {
        println!(
            "{}",
            painter.paint(
                DIM,
                &format!(
                    "{} in the project; run `apiproof lint` to see them",
                    plural(report.warnings.len(), "lint warning")
                )
            )
        );
    }
}

/// `PASS  GET     Users/Create user  201  12 ms`
fn item_line(item: &ItemResult, painter: &Painter) -> String {
    let label = match item.outcome {
        Outcome::Passed => painter.paint(GREEN, "PASS"),
        Outcome::Failed => painter.paint(RED, "FAIL"),
        Outcome::NetworkError => painter.paint(RED, "ERR "),
        Outcome::NotRun => painter.paint(YELLOW, "SKIP"),
    };
    let mut line = format!("{label}  {:<7} {}", item.method, item.item_path);
    if let Some(status) = item.status {
        line.push_str(&format!("  {status}"));
    }
    if let Some(duration_ms) = item.duration_ms {
        line.push_str(&painter.paint(DIM, &format!("  {duration_ms} ms")));
    }
    if item.outcome == Outcome::NotRun {
        line.push_str(&painter.paint(DIM, "  (not run: --bail)"));
    }
    line
}

/// The diagnostic in the lint format, indented, followed by any diff.
fn failure_block(failure: &ItemFailure, painter: &Painter) -> String {
    let mut block = String::new();
    for line in format_diagnostic(&failure.diagnostic).lines() {
        block.push_str(&format!("      {line}\n"));
    }
    if !failure.diff.is_empty() {
        block.push_str("      diff (- expected, + actual):\n");
        for line in &failure.diff {
            block.push_str(&format!("        {}\n", diff_line(line, painter)));
        }
    }
    block
}

fn diff_line(line: &str, painter: &Painter) -> String {
    match line.chars().next() {
        Some('-') => painter.paint(RED, line),
        Some('+') => painter.paint(GREEN, line),
        _ => line.to_string(),
    }
}

/// `passed: 5 passed, 0 failed, 0 network errors, 0 not run in 42 ms (env local)`
fn summary_line(report: &RunReport, painter: &Painter) -> String {
    let status = match report.exit_code {
        0 => painter.paint(GREEN, "passed"),
        2 => painter.paint(RED, "error"),
        _ => painter.paint(RED, "failed"),
    };
    format!(
        "{status}: {} passed, {} failed, {}, {} not run in {} ms (env {})",
        report.passed,
        report.failed,
        plural(report.network_errors, "network error"),
        report.not_run,
        report.duration_ms,
        report.env
    )
}

/// `recorded: 2 added, 1 updated, 3 unchanged`, when `--record` was used.
fn recorded_line(report: &RunReport) -> Option<String> {
    let changes: Vec<ExampleChange> = report
        .items
        .iter()
        .filter_map(|item| item.example)
        .collect();
    if changes.is_empty() {
        return None;
    }
    let count = |wanted: ExampleChange| changes.iter().filter(|change| **change == wanted).count();
    Some(format!(
        "recorded: {} added, {} updated, {} unchanged",
        count(ExampleChange::Added),
        count(ExampleChange::Updated),
        count(ExampleChange::Unchanged)
    ))
}
