//! `apiproof lint`: validates a project or a single collection file and
//! reports every problem as a [`Diagnostic`] (docs/SPEC.md §13).

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::config::{parse_config, parse_environment};
use crate::diagnostic::{Diagnostic, codes, spec};
use crate::inventory::{Endpoint, Inventory, parse_endpoint_batch, parse_inventory};
use crate::json::{self, JsonError};
use crate::model::{Collection, parse_collection};
use crate::positions::PositionIndex;

/// All diagnostics from one lint run, in file then document order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LintReport {
    pub errors: usize,
    pub warnings: usize,
    pub diagnostics: Vec<Diagnostic>,
}

impl LintReport {
    pub fn new(diagnostics: Vec<Diagnostic>) -> Self {
        let errors = diagnostics.iter().filter(|d| d.is_error()).count();
        LintReport {
            errors,
            warnings: diagnostics.len() - errors,
            diagnostics,
        }
    }

    pub fn has_errors(&self) -> bool {
        self.errors > 0
    }
}

/// What kind of file is being linted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Collection,
    Config,
    Inventory,
    Environment { secrets: bool },
}

/// Lints a project directory (`.apiproof/`, or a directory holding
/// `collection.json`) or a single collection file.
pub fn lint_path(path: &Path) -> LintReport {
    if path.is_file() {
        return LintReport::new(lint_file(path, Kind::Collection).0);
    }
    let dir = match resolve_project_dir(path) {
        Ok(d) => d,
        Err(d) => return LintReport::new(vec![*d]),
    };
    LintReport::new(lint_dir(&dir, SecretsFiles::Lint).diagnostics)
}

/// Whether a project lint opens `*.secrets.json` files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SecretsFiles {
    Lint,
    Skip,
}

/// The diagnostics for a project directory, plus the parsed
/// `collection.json` when it parsed.
struct DirLint {
    diagnostics: Vec<Diagnostic>,
    collection: Option<Value>,
}

/// Lints `apiproof.json`, `collection.json`, `inventory.json` (when there
/// is one) and the environment files in a project directory.
fn lint_dir(dir: &Path, secrets_files: SecretsFiles) -> DirLint {
    let mut diags = Vec::new();
    let mut collection = None;
    for (name, kind) in [
        ("apiproof.json", Kind::Config),
        ("collection.json", Kind::Collection),
    ] {
        let file = dir.join(name);
        if !file.is_file() {
            diags.push(missing_file_error(name, &file, dir));
            continue;
        }
        let (file_diags, value) = lint_file(&file, kind);
        diags.extend(file_diags);
        if name == "collection.json" {
            collection = value;
        }
    }
    let inventory = dir.join("inventory.json");
    if inventory.is_file() {
        diags.extend(lint_file(&inventory, Kind::Inventory).0);
    }
    for file in environment_files(&dir.join("environments")) {
        let secrets = is_secrets_file(&file);
        if secrets && secrets_files == SecretsFiles::Skip {
            continue;
        }
        diags.extend(lint_file(&file, Kind::Environment { secrets }).0);
    }
    DirLint {
        diagnostics: diags,
        collection,
    }
}

/// Every `.json` file in `env_dir`, sorted. None if it doesn't exist.
fn environment_files(env_dir: &Path) -> Vec<PathBuf> {
    let entries = match std::fs::read_dir(env_dir) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let is_json = path
            .extension()
            .is_some_and(|extension| extension == "json");
        if path.is_file() && is_json {
            files.push(path);
        }
    }
    files.sort();
    files
}

/// True for a file named `*.secrets.json`.
fn is_secrets_file(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    name.ends_with(".secrets.json")
}

fn missing_file_error(name: &str, file: &Path, dir: &Path) -> Diagnostic {
    Diagnostic::error(codes::FILE_MISSING, format!("the project has no {name}"))
        .file(display_path(file))
        .expected(format!("{name} in {}", display_path(dir)))
        .hint("run `apiproof init` in the project root to create the missing files")
        .spec(spec::LAYOUT)
}

/// Lints a project directory without opening any `*.secrets.json` file,
/// and returns the collection it parsed, so callers don't parse it twice.
/// The viewer uses this. On success, `warnings` holds the warnings for
/// every project file, not only the collection.
pub fn load_project_without_secrets(dir: &Path) -> Result<LoadedCollection, LintReport> {
    let lint = lint_dir(dir, SecretsFiles::Skip);
    let report = LintReport::new(lint.diagnostics);
    if report.has_errors() {
        return Err(report);
    }
    let value = lint
        .collection
        .expect("no errors means the collection parsed");
    let model = parse_collection(&value)
        .0
        .expect("no errors means the model parsed");
    Ok(LoadedCollection {
        value,
        model,
        warnings: report.diagnostics,
    })
}

/// Finds the project directory: `path` itself if it holds `collection.json`
/// or `apiproof.json`, else `path/.apiproof`.
pub fn resolve_project_dir(path: &Path) -> Result<PathBuf, Box<Diagnostic>> {
    let holds_project =
        |p: &Path| p.join("collection.json").is_file() || p.join("apiproof.json").is_file();
    if path.is_dir() && holds_project(path) {
        return Ok(path.to_path_buf());
    }
    let nested = path.join(".apiproof");
    if nested.is_dir() {
        return Ok(nested);
    }
    Err(Diagnostic::error(
        codes::PROJECT_NOT_FOUND,
        format!("no apiproof project at {}", display_path(path)),
    )
    .file(display_path(path))
    .expected("a .apiproof directory, a directory with collection.json, or a collection .json file")
    .hint("run `apiproof init` in the project root, or pass the path to a collection file")
    .spec(spec::LAYOUT)
    .into())
}

/// A collection that loaded without errors, plus any warnings.
#[derive(Debug, Clone)]
pub struct LoadedCollection {
    /// The stored form; write this back to save.
    pub value: Value,
    pub model: Collection,
    pub warnings: Vec<Diagnostic>,
}

/// Loads a collection file for running. Errors come back as a report.
pub fn load_collection(path: &Path) -> Result<LoadedCollection, LintReport> {
    let (diags, value) = lint_file(path, Kind::Collection);
    let report = LintReport::new(diags);
    if report.has_errors() {
        return Err(report);
    }
    let value = value.expect("no errors means the file parsed");
    let model = parse_collection(&value)
        .0
        .expect("no errors means the model parsed");
    Ok(LoadedCollection {
        value,
        model,
        warnings: report.diagnostics,
    })
}

/// A valid `inventory.json`.
#[derive(Debug, Clone)]
pub struct LoadedInventory {
    /// The stored form; write this back to save.
    pub value: Value,
    pub inventory: Inventory,
    pub warnings: Vec<Diagnostic>,
}

/// Loads `<project_dir>/inventory.json`; `Ok(None)` when there is none.
/// Errors come back as a report.
pub fn load_inventory(project_dir: &Path) -> Result<Option<LoadedInventory>, LintReport> {
    let path = project_dir.join("inventory.json");
    if !path.is_file() {
        return Ok(None);
    }
    let (diags, value) = lint_file(&path, Kind::Inventory);
    let report = LintReport::new(diags);
    if report.has_errors() {
        return Err(report);
    }
    let value = value.expect("no errors means the file parsed");
    let inventory = parse_inventory(&value)
        .0
        .expect("no errors means the inventory parsed");
    Ok(Some(LoadedInventory {
        value,
        inventory,
        warnings: report.diagnostics,
    }))
}

/// Reads the endpoints given to `inventory add --json` from JSON text.
/// `file` names where the text came from (`-` for stdin). Returns the
/// valid endpoints and every diagnostic, with positions.
pub fn read_endpoint_batch(text: &str, file: &str) -> (Vec<Endpoint>, Vec<Diagnostic>) {
    let value = match json::parse(text) {
        Ok(value) => value,
        Err(error) => return (Vec::new(), vec![syntax_diagnostic(&error, file)]),
    };
    let (endpoints, diags) = parse_endpoint_batch(&value);
    (endpoints, with_positions(diags, text, file))
}

/// Path with `/` separators, for diagnostics.
pub fn display_path(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    s.strip_prefix("./").map(String::from).unwrap_or(s)
}

fn lint_file(path: &Path, kind: Kind) -> (Vec<Diagnostic>, Option<Value>) {
    let file = display_path(path);
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            return (
                vec![
                    Diagnostic::error(codes::FILE_READ, format!("can't read {file}: {e}"))
                        .file(file)
                        .hint("check that the file exists, is readable, and is UTF-8 text"),
                ],
                None,
            );
        }
    };
    let value = match json::parse(&text) {
        Ok(v) => v,
        Err(e) => return (vec![syntax_diagnostic(&e, &file)], None),
    };
    let diags = match kind {
        Kind::Collection => parse_collection(&value).1,
        Kind::Config => parse_config(&value).1,
        Kind::Inventory => parse_inventory(&value).1,
        Kind::Environment { secrets } => parse_environment(&value, secrets).1,
    };
    (with_positions(diags, &text, &file), Some(value))
}

/// Sets each diagnostic's `file`, and its line and column from its pointer
/// into `text`.
fn with_positions(diags: Vec<Diagnostic>, text: &str, file: &str) -> Vec<Diagnostic> {
    let positions = PositionIndex::build(text);
    diags
        .into_iter()
        .map(|mut d| {
            d.file = file.to_string();
            if let Some((line, col)) = positions.lookup(&d.pointer) {
                d = d.position(line, col);
            }
            d
        })
        .collect()
}

fn syntax_diagnostic(e: &JsonError, file: &str) -> Diagnostic {
    let hint = if e.message.contains("trailing comma") {
        "remove the comma before the closing bracket or brace"
    } else if e.message.contains("EOF while parsing") {
        "the file ends early; close every open `{` and `[` and finish the last value"
    } else if e.message.contains("key must be a string") {
        "quote object keys with double quotes, and remove any trailing comma"
    } else if e.message.contains("control character") {
        "escape newlines and tabs inside strings as \\n and \\t"
    } else {
        "fix the JSON syntax at this position; comments and single quotes aren't allowed in JSON"
    };
    Diagnostic::error(codes::JSON_SYNTAX, format!("invalid JSON: {}", e.message))
        .file(file)
        .position(e.line, e.column)
        .expected("valid JSON (RFC 8259)")
        .hint(hint)
        .spec(spec::LINT)
}
