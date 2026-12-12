//! `apiproof coverage` (docs/SPEC.md §16.2): which endpoints in
//! `inventory.json` the collection tests, which it doesn't, and which items
//! test no known endpoint.

use std::path::Path;

use serde::Serialize;

use crate::assert::StatusSpec;
use crate::diagnostic::{Diagnostic, codes, spec};
use crate::endpoints::missing_inventory_error;
use crate::inventory::{Endpoint, Source, match_endpoint};
use crate::lint::{
    display_path, load_inventory, load_project_without_secrets, resolve_project_dir,
};
use crate::model::{Collection, RequestItem};

/// The coverage of a project, plus the warnings from loading it.
#[derive(Debug, Clone)]
pub struct Coverage {
    pub report: CoverageReport,
    pub warnings: Vec<Diagnostic>,
}

/// What `coverage --format json` prints. Field order is output order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CoverageReport {
    /// Endpoints in the inventory.
    pub total: usize,
    /// Endpoints at least one request item matches.
    pub covered: usize,
    /// `covered * 100 / total`, rounded down; 0 for an empty inventory.
    pub percent: usize,
    /// Covered endpoints, in inventory order, with the items that test them.
    pub tested: Vec<TestedEndpoint>,
    /// Endpoints no item matches, in inventory order.
    pub untested: Vec<UntestedEndpoint>,
    /// Request items that match no endpoint, in document order.
    pub unmatched_items: Vec<ItemRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TestedEndpoint {
    pub method: String,
    pub path: String,
    pub source: Source,
    pub items: Vec<ItemRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UntestedEndpoint {
    pub method: String,
    pub path: String,
    pub source: Source,
    /// A command that scaffolds an item for this endpoint.
    pub add_command: String,
}

/// A request item, as coverage shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ItemRef {
    pub path: String,
    pub index: Vec<usize>,
    pub method: String,
    pub url: String,
    /// The statuses its `x-assert` expects: `"201"`, `"2xx"`. Empty when it
    /// checks none.
    pub statuses: Vec<String>,
}

/// Loads the project at `path` (without secrets) and its inventory, and
/// computes coverage. Lint errors, or a missing `inventory.json`, come back
/// as diagnostics.
pub fn project_coverage(path: &Path) -> Result<Coverage, Vec<Diagnostic>> {
    let project_dir = match resolve_project_dir(path) {
        Ok(dir) => dir,
        Err(diagnostic) => return Err(vec![*diagnostic]),
    };
    let collection = match load_project_without_secrets(&project_dir) {
        Ok(collection) => collection,
        Err(report) => return Err(report.diagnostics),
    };
    let inventory = match load_inventory(&project_dir) {
        Ok(Some(loaded)) => loaded.inventory,
        Ok(None) => return Err(vec![missing_inventory_error(&project_dir)]),
        Err(report) => return Err(report.diagnostics),
    };
    let project_arg = project_argument(path);
    let report = coverage(&collection.model, &inventory.endpoints, &project_arg);
    Ok(Coverage {
        report,
        warnings: collection.warnings,
    })
}

/// Matches every request item to its endpoint. `project_arg` is the project
/// path to put in each `add_command` (empty for the default `.apiproof`).
pub fn coverage(
    collection: &Collection,
    endpoints: &[Endpoint],
    project_arg: &str,
) -> CoverageReport {
    let mut items_per_endpoint: Vec<Vec<ItemRef>> = vec![Vec::new(); endpoints.len()];
    let mut unmatched_items = Vec::new();
    for item in collection.requests() {
        let request = &item.request;
        match match_endpoint(endpoints, &request.method, &request.url.raw) {
            Some(endpoint) => {
                let position = endpoint_position(endpoints, endpoint);
                items_per_endpoint[position].push(item_ref(item));
            }
            None => unmatched_items.push(item_ref(item)),
        }
    }
    let mut tested = Vec::new();
    let mut untested = Vec::new();
    for (endpoint, items) in endpoints.iter().zip(items_per_endpoint) {
        if items.is_empty() {
            untested.push(untested_endpoint(endpoint, project_arg));
        } else {
            tested.push(tested_endpoint(endpoint, items));
        }
    }
    let total = endpoints.len();
    let covered = tested.len();
    CoverageReport {
        total,
        covered,
        percent: percent(covered, total),
        tested,
        untested,
        unmatched_items,
    }
}

/// What `check --min-coverage` reports when `report.percent` is below
/// `minimum`: one `coverage.below_minimum`, then a `coverage.untested` for
/// each untested endpoint, located at its route in the source. Nothing
/// when the minimum is met.
pub fn minimum_failures(report: &CoverageReport, minimum: usize) -> Vec<Diagnostic> {
    if report.percent >= minimum {
        return Vec::new();
    }
    let mut failures = vec![below_minimum_error(report, minimum)];
    for endpoint in &report.untested {
        failures.push(untested_error(endpoint));
    }
    failures
}

fn below_minimum_error(report: &CoverageReport, minimum: usize) -> Diagnostic {
    Diagnostic::error(
        codes::COVERAGE_BELOW_MINIMUM,
        format!(
            "coverage is {}% ({} of {} endpoints tested), below the minimum of {minimum}%",
            report.percent, report.covered, report.total
        ),
    )
    .file("inventory.json")
    .expected(format!(
        "at least {minimum}% of the endpoints in inventory.json tested"
    ))
    .found_str(&format!("{}%", report.percent))
    .hint("add a request item for each untested endpoint below (`apiproof add` scaffolds one)")
    .spec(spec::CHECK)
}

fn untested_error(endpoint: &UntestedEndpoint) -> Diagnostic {
    let line = usize::try_from(endpoint.source.line).unwrap_or(usize::MAX);
    Diagnostic::error(
        codes::COVERAGE_UNTESTED,
        format!("{} {} has no test", endpoint.method, endpoint.path),
    )
    .file(endpoint.source.file.clone())
    .position(line, 1)
    .expected("at least one request item that calls this endpoint")
    .hint(format!(
        "scaffold one with `{}`, then fill in its x-assert",
        endpoint.add_command
    ))
    .spec(spec::CHECK)
}

/// The index of `endpoint` (a reference into `endpoints`).
fn endpoint_position(endpoints: &[Endpoint], endpoint: &Endpoint) -> usize {
    endpoints
        .iter()
        .position(|candidate| std::ptr::eq(candidate, endpoint))
        .expect("match_endpoint returns one of the endpoints")
}

fn tested_endpoint(endpoint: &Endpoint, items: Vec<ItemRef>) -> TestedEndpoint {
    TestedEndpoint {
        method: endpoint.method.clone(),
        path: endpoint.path.clone(),
        source: endpoint.source.clone(),
        items,
    }
}

fn untested_endpoint(endpoint: &Endpoint, project_arg: &str) -> UntestedEndpoint {
    UntestedEndpoint {
        method: endpoint.method.clone(),
        path: endpoint.path.clone(),
        source: endpoint.source.clone(),
        add_command: add_command(endpoint, project_arg),
    }
}

/// `apiproof add --method GET --path '/users/{id}'`, with the project path
/// first when it isn't the default.
fn add_command(endpoint: &Endpoint, project_arg: &str) -> String {
    let mut command = "apiproof add".to_string();
    if !project_arg.is_empty() {
        command.push(' ');
        command.push_str(&shell_quote(project_arg));
    }
    command.push_str(&format!(
        " --method {} --path {}",
        endpoint.method,
        shell_quote(&endpoint.path)
    ));
    command
}

/// Single-quotes `text` for a POSIX shell when it needs quoting.
fn shell_quote(text: &str) -> String {
    let is_plain = text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c));
    if is_plain && !text.is_empty() {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn item_ref(item: &RequestItem) -> ItemRef {
    let status = match &item.x_assert {
        Some(x_assert) => x_assert.status.as_ref(),
        None => None,
    };
    let statuses = match status {
        Some(status) => status_strings(status),
        None => Vec::new(),
    };
    ItemRef {
        path: item.path.clone(),
        index: item.index.clone(),
        method: item.request.method.clone(),
        url: item.request.url.raw.clone(),
        statuses,
    }
}

/// `201` → `["201"]`, `[200, 204]` → `["200", "204"]`, `"2xx"` → `["2xx"]`.
fn status_strings(status: &StatusSpec) -> Vec<String> {
    match status {
        StatusSpec::Code(code) => vec![code.to_string()],
        StatusSpec::Codes(codes) => codes.iter().map(u16::to_string).collect(),
        StatusSpec::Class(class) => vec![format!("{class}xx")],
    }
}

fn percent(covered: usize, total: usize) -> usize {
    if total == 0 {
        return 0;
    }
    covered * 100 / total
}

/// The project path as typed, or empty for the default `.apiproof`.
fn project_argument(path: &Path) -> String {
    let shown = display_path(path);
    if shown == ".apiproof" {
        return String::new();
    }
    shown
}
