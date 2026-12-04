//! `apiproof lint`: validates a project or a single collection file and
//! reports every problem as a [`Diagnostic`] (docs/SPEC.md §13).

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::config::{parse_config, parse_environment};
use crate::diagnostic::{Diagnostic, codes, spec};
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
    let mut diags = Vec::new();
    for (name, kind) in [
        ("apiproof.json", Kind::Config),
        ("collection.json", Kind::Collection),
    ] {
        let file = dir.join(name);
        if file.is_file() {
            diags.extend(lint_file(&file, kind).0);
        } else {
            diags.push(
                Diagnostic::error(codes::FILE_MISSING, format!("the project has no {name}"))
                    .file(display_path(&file))
                    .expected(format!("{name} in {}", display_path(&dir)))
                    .hint("run `apiproof init` in the project root to create the missing files")
                    .spec(spec::LAYOUT),
            );
        }
    }
    let env_dir = dir.join("environments");
    if let Ok(entries) = std::fs::read_dir(&env_dir) {
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        for f in files {
            let secrets = f
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".secrets.json"));
            diags.extend(lint_file(&f, Kind::Environment { secrets }).0);
        }
    }
    LintReport::new(diags)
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
        Kind::Environment { secrets } => parse_environment(&value, secrets).1,
    };
    let positions = PositionIndex::build(&text);
    let diags = diags
        .into_iter()
        .map(|mut d| {
            d.file = file.clone();
            if let Some((line, col)) = positions.lookup(&d.pointer) {
                d = d.position(line, col);
            }
            d
        })
        .collect();
    (diags, Some(value))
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
