//! `apiproof init`: creates `.apiproof/` and adds the gitignore entries
//! (docs/SPEC.md §1). Never overwrites an existing file.

use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};

use crate::config::{ProjectConfig, SPEC_VERSION};
use crate::diagnostic::{Diagnostic, codes, spec};
use crate::json::to_canonical_string;
use crate::lint::display_path;

/// The lines `init` adds to `.gitignore`, after a `# apiproof` header.
pub const GITIGNORE_ENTRIES: &[&str] = &[
    ".apiproof/environments/*.secrets.json",
    ".apiproof/runs/",
    ".apiproof/site/",
];

const GITIGNORE_HEADER: &str = "# apiproof";
const POSTMAN_SCHEMA: &str = "https://schema.getpostman.com/json/collection/v2.1.0/collection.json";

/// What `init` did. Paths use `/` separators.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InitReport {
    pub project_dir: String,
    pub created: Vec<String>,
    pub skipped: Vec<String>,
    pub gitignore: String,
    pub gitignore_added: Vec<String>,
}

/// The files `init` writes, relative to `.apiproof/`, in creation order.
pub fn template_files(name: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "apiproof.json",
            serde_json::to_value(ProjectConfig::new(name)).expect("config serializes"),
        ),
        (
            "collection.json",
            json!({
                "info": { "name": name, "schema": POSTMAN_SCHEMA },
                "item": []
            }),
        ),
        (
            "environments/local.json",
            json!({
                "name": "local",
                "values": [
                    { "key": "base_url", "value": "http://localhost:8080", "type": "default", "enabled": true }
                ],
                "_postman_variable_scope": "environment"
            }),
        ),
        (
            "environments/local.secrets.json",
            json!({ "name": "local", "values": [] }),
        ),
        (
            "inventory.json",
            json!({ "version": SPEC_VERSION, "endpoints": [] }),
        ),
    ]
}

/// Creates `<root>/.apiproof/` with any missing files and updates
/// `<root>/.gitignore`. `name` defaults to the root directory's name.
pub fn init(root: &Path, name: Option<&str>) -> Result<InitReport, Box<Diagnostic>> {
    if !root.is_dir() {
        return Err(Diagnostic::error(
            codes::INIT_ROOT_NOT_FOUND,
            format!("{} is not a directory", display_path(root)),
        )
        .file(display_path(root))
        .expected("an existing project directory")
        .hint("create the directory first, or run `apiproof init` from the project root")
        .spec(spec::LAYOUT)
        .into());
    }
    let name = match name {
        Some(n) => n.to_string(),
        None => std::fs::canonicalize(root)
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "API".to_string()),
    };
    let dir = root.join(".apiproof");
    let mut report = InitReport {
        project_dir: display_path(&dir),
        created: Vec::new(),
        skipped: Vec::new(),
        gitignore: display_path(&root.join(".gitignore")),
        gitignore_added: Vec::new(),
    };
    for (rel, value) in template_files(&name) {
        let path = dir.join(rel);
        if path.exists() {
            report.skipped.push(display_path(&path));
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| write_error(parent, &e))?;
        }
        std::fs::write(&path, to_canonical_string(&value)).map_err(|e| write_error(&path, &e))?;
        report.created.push(display_path(&path));
    }
    report.gitignore_added = update_gitignore(&root.join(".gitignore"))?;
    Ok(report)
}

/// Appends the missing entries; returns the lines added (entries only).
fn update_gitignore(path: &Path) -> Result<Vec<String>, Box<Diagnostic>> {
    let existing = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            return Err(Diagnostic::error(
                codes::FILE_READ,
                format!("can't read {}: {e}", display_path(path)),
            )
            .file(display_path(path))
            .hint("check the file's permissions")
            .into());
        }
    };
    let lines: Vec<&str> = existing.lines().map(str::trim).collect();
    let missing: Vec<&str> = GITIGNORE_ENTRIES
        .iter()
        .copied()
        .filter(|e| !lines.contains(e))
        .collect();
    if missing.is_empty() {
        return Ok(Vec::new());
    }
    let mut text = existing.clone();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !lines.contains(&GITIGNORE_HEADER) {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(GITIGNORE_HEADER);
        text.push('\n');
    }
    for e in &missing {
        text.push_str(e);
        text.push('\n');
    }
    std::fs::write(path, text).map_err(|e| write_error(path, &e))?;
    Ok(missing.into_iter().map(String::from).collect())
}

fn write_error(path: &Path, e: &std::io::Error) -> Box<Diagnostic> {
    Box::new(
        Diagnostic::error(
            codes::FILE_WRITE,
            format!("can't write {}: {e}", display_path(path)),
        )
        .file(display_path(path))
        .hint("check that the directory is writable"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("apiproof-init-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn gitignore_appends_only_missing_entries() {
        let dir = temp_dir("gitignore");
        let gi = dir.join(".gitignore");
        std::fs::write(&gi, "target\n.apiproof/runs/").unwrap();
        let added = update_gitignore(&gi).unwrap();
        assert_eq!(added, vec![GITIGNORE_ENTRIES[0], GITIGNORE_ENTRIES[2]]);
        assert_eq!(
            std::fs::read_to_string(&gi).unwrap(),
            "target\n.apiproof/runs/\n\n# apiproof\n.apiproof/environments/*.secrets.json\n.apiproof/site/\n"
        );
        assert!(update_gitignore(&gi).unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_root_is_an_error() {
        let err = init(Path::new("/definitely/not/here"), None).unwrap_err();
        assert_eq!(err.code, codes::INIT_ROOT_NOT_FOUND);
    }
}
