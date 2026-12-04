//! What happens after the requests are sent (docs/SPEC.md §14.5, §14.6):
//! redact, record examples and `x-meta` with `--record`, save the
//! collection, write the run log, and mask the report.
//!
//! Redaction runs before every write: the [`Redactor`] is built and taught
//! every secret first, and only redacted data reaches the tree, the log or
//! the report.

use std::path::Path;
use std::time::SystemTime;

use serde_json::Value;

use crate::clock::{file_stamp, rfc3339};
use crate::diagnostic::{Diagnostic, codes, spec};
use crate::execute::{Exchange, RunOutput};
use crate::json::to_canonical_string;
use crate::lint::display_path;
use crate::record::{RecordInput, record_run};
use crate::redact::Redactor;
use crate::report::{EXIT_ERROR, RunReport};
use crate::runlog::{build_log, write_log};
use crate::runner::RunPlan;

/// Finishes a run. Returns the masked report, with `log`, the example
/// changes and any write errors filled in. A write error sets the exit
/// code to 2.
pub fn finish_run(plan: &RunPlan, output: RunOutput, now: SystemTime) -> RunReport {
    let redactor = run_redactor(plan, &output);
    let mut report = output.report;
    report.mask_with(&redactor);
    let mut errors = Vec::new();

    if plan.options.record {
        if let Err(problem) = record_and_save(plan, &mut report, &output.exchanges, &redactor, now)
        {
            errors.push(*problem);
        }
    }

    let log = build_log(&report, &output.exchanges, &redactor, &rfc3339(now));
    match write_log(&plan.project_dir, &file_stamp(now), &log) {
        Ok(path) => report.log = Some(display_path(&path)),
        Err(problem) => errors.push(*problem),
    }

    if !errors.is_empty() {
        report.errors = errors;
        report.exit_code = EXIT_ERROR;
    }
    report
}

/// A redactor that knows every secret of this run: the secrets file, the
/// variables used in sensitive headers, and the sensitive header values
/// that were sent or received.
fn run_redactor(plan: &RunPlan, output: &RunOutput) -> Redactor {
    let mut redactor = Redactor::new(&plan.redaction);
    redactor.add_run_secrets(&plan.model, &plan.scope, &output.final_scope);
    for exchange in &output.exchanges {
        redactor.learn_from_headers(&exchange.request.headers);
        redactor.learn_from_headers(&exchange.response.headers);
    }
    redactor
}

/// Records examples and `x-meta` into a copy of the stored tree, notes each
/// item's example change in the report, and saves `collection.json` if
/// anything changed.
fn record_and_save(
    plan: &RunPlan,
    report: &mut RunReport,
    exchanges: &[Exchange],
    redactor: &Redactor,
    now: SystemTime,
) -> Result<(), Box<Diagnostic>> {
    let mut tree = plan.tree.clone();
    let now_text = rfc3339(now);
    let input = RecordInput {
        items: &plan.items,
        results: &report.items,
        exchanges,
        redactor,
        env: &plan.env_name,
        now: &now_text,
    };
    let changes = record_run(&mut tree, &input);
    for (item, change) in report.items.iter_mut().zip(changes) {
        item.example = change;
    }
    if tree == plan.tree {
        return Ok(());
    }
    save_collection(&plan.collection_path, &tree)
}

/// Writes the collection in canonical form to a temporary file next to it,
/// then renames it over the original, so a failed write never leaves a
/// half-written `collection.json`.
fn save_collection(path: &Path, tree: &Value) -> Result<(), Box<Diagnostic>> {
    let temporary = path.with_extension("json.tmp");
    if let Err(error) = std::fs::write(&temporary, to_canonical_string(tree)) {
        return Err(Box::new(collection_write_error(path, &error)));
    }
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(Box::new(collection_write_error(path, &error)));
    }
    Ok(())
}

fn collection_write_error(path: &Path, error: &std::io::Error) -> Diagnostic {
    let file = display_path(path);
    Diagnostic::error(
        codes::FILE_WRITE,
        format!("can't save recorded examples to {file}: {error}"),
    )
    .file(file)
    .expected("a writable collection.json")
    .hint("check the file's permissions, then re-run with --record; nothing was recorded")
    .spec(spec::RECORDING)
}
