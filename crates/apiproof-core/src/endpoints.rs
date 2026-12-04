//! `apiproof inventory add` and `apiproof inventory list` (docs/SPEC.md
//! §16.1): recording the endpoints an agent found into a project's
//! `inventory.json`, and reading them back.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::diagnostic::{Diagnostic, codes, spec};
use crate::inventory::{
    Endpoint, Upsert, check_sources, empty_inventory, normalize_path, project_root,
    upsert_endpoints,
};
use crate::json::write_canonical;
use crate::lint::{LoadedInventory, display_path, load_inventory, resolve_project_dir};

/// What `inventory add` did. Endpoints are written `GET /users/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InventoryAddReport {
    pub file: String,
    pub added: Vec<String>,
    pub updated: Vec<String>,
    pub unchanged: Vec<String>,
    /// Paths that were rewritten into canonical form.
    pub normalized: Vec<Normalized>,
    pub warnings: Vec<Diagnostic>,
}

/// A path as given, and as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Normalized {
    pub from: String,
    pub to: String,
}

/// Adds `endpoints` to the project's `inventory.json`, creating the file if
/// there is none. `input_diagnostics` are the problems found while reading
/// the endpoints. Nothing is written if any of them, or the existing file,
/// has an error; then every diagnostic comes back at once.
pub fn add_endpoints(
    path: &Path,
    endpoints: Vec<Endpoint>,
    input_diagnostics: Vec<Diagnostic>,
) -> Result<InventoryAddReport, Vec<Diagnostic>> {
    let project_dir = match resolve_project_dir(path) {
        Ok(dir) => dir,
        Err(diagnostic) => return Err(vec![*diagnostic]),
    };
    let mut diagnostics = input_diagnostics;
    let existing = match load_inventory(&project_dir) {
        Ok(existing) => existing,
        Err(report) => {
            diagnostics.extend(report.diagnostics);
            return Err(diagnostics);
        }
    };
    if diagnostics.iter().any(Diagnostic::is_error) {
        return Err(diagnostics);
    }
    let (endpoints, normalized) = normalize_endpoints(endpoints);
    let mut warnings = diagnostics;
    let mut value = match existing {
        Some(loaded) => {
            warnings.extend(loaded.warnings);
            loaded.value
        }
        None => empty_inventory(),
    };
    let outcomes = upsert_endpoints(&mut value, &endpoints);
    let file = project_dir.join("inventory.json");
    if let Err(error) = write_canonical(&file, &value) {
        return Err(vec![write_error(&file, &error)]);
    }
    warnings.extend(check_sources(&project_root(&project_dir), &endpoints));
    let mut report = InventoryAddReport {
        file: display_path(&file),
        added: Vec::new(),
        updated: Vec::new(),
        unchanged: Vec::new(),
        normalized,
        warnings,
    };
    for (endpoint, outcome) in endpoints.iter().zip(outcomes) {
        let list = match outcome {
            Upsert::Added => &mut report.added,
            Upsert::Updated => &mut report.updated,
            Upsert::Unchanged => &mut report.unchanged,
        };
        list.push(endpoint.label());
    }
    Ok(report)
}

/// The project's inventory, for `inventory list`. A project without
/// `inventory.json` is an error.
pub fn list_endpoints(path: &Path) -> Result<LoadedInventory, Vec<Diagnostic>> {
    let project_dir = match resolve_project_dir(path) {
        Ok(dir) => dir,
        Err(diagnostic) => return Err(vec![*diagnostic]),
    };
    match load_inventory(&project_dir) {
        Ok(Some(loaded)) => Ok(loaded),
        Ok(None) => Err(vec![missing_inventory_error(&project_dir)]),
        Err(report) => Err(report.diagnostics),
    }
}

/// The endpoints with canonical paths, plus the paths that changed.
fn normalize_endpoints(endpoints: Vec<Endpoint>) -> (Vec<Endpoint>, Vec<Normalized>) {
    let mut normalized = Vec::new();
    let mut result = Vec::new();
    for mut endpoint in endpoints {
        let path = normalize_path(&endpoint.path);
        if path != endpoint.path {
            normalized.push(Normalized {
                from: endpoint.path.clone(),
                to: path.clone(),
            });
            endpoint.path = path;
        }
        result.push(endpoint);
    }
    (result, normalized)
}

/// The project has no `inventory.json`.
pub(crate) fn missing_inventory_error(project_dir: &Path) -> Diagnostic {
    let file: PathBuf = project_dir.join("inventory.json");
    Diagnostic::error(codes::FILE_MISSING, "the project has no inventory.json")
        .file(display_path(&file))
        .expected(format!("inventory.json in {}", display_path(project_dir)))
        .hint("record the endpoints in your code with `apiproof inventory add`")
        .spec(spec::INVENTORY_COMMAND)
}

fn write_error(path: &Path, error: &std::io::Error) -> Diagnostic {
    Diagnostic::error(
        codes::FILE_WRITE,
        format!("can't write {}: {error}", display_path(path)),
    )
    .file(display_path(path))
    .hint("check that the project directory is writable")
}
