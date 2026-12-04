//! `{{var}}` templating (docs/SPEC.md §8).
//!
//! A [`Scope`] holds the five places a variable can come from. Looking a name
//! up checks them in precedence order: `--var`, captured values, the
//! environment's secrets file, the environment file, then collection
//! variables. Resolution is a single pass: a resolved value is never scanned
//! again for `{{…}}`.

use std::collections::HashMap;

use crate::assert::is_variable_name;

/// Every variable visible to a run, by source.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    cli: HashMap<String, String>,
    captured: HashMap<String, String>,
    secrets: HashMap<String, String>,
    environment: HashMap<String, String>,
    collection: HashMap<String, String>,
}

/// One `{{…}}` reference found in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// The text between the braces, e.g. `token` or `$guid`.
    pub name: String,
    /// Byte offset of the opening `{{`.
    pub start: usize,
    /// Byte offset just past the closing `}}`.
    pub end: usize,
}

impl Scope {
    /// Adds a `--var name=value` from the command line.
    pub fn set_cli(&mut self, name: &str, value: &str) {
        self.cli.insert(name.to_string(), value.to_string());
    }

    /// Stores a value captured from a response, for later requests.
    pub fn set_captured(&mut self, name: &str, value: &str) {
        self.captured.insert(name.to_string(), value.to_string());
    }

    /// Adds a value from the environment's `.secrets.json` file.
    pub fn set_secret(&mut self, name: &str, value: &str) {
        self.secrets.insert(name.to_string(), value.to_string());
    }

    /// Adds a value from the environment file.
    pub fn set_environment(&mut self, name: &str, value: &str) {
        self.environment.insert(name.to_string(), value.to_string());
    }

    /// Adds a collection variable.
    pub fn set_collection(&mut self, name: &str, value: &str) {
        self.collection.insert(name.to_string(), value.to_string());
    }

    /// The value of `name`, from the first source that defines it.
    pub fn get(&self, name: &str) -> Option<&str> {
        let layers = [
            &self.cli,
            &self.captured,
            &self.secrets,
            &self.environment,
            &self.collection,
        ];
        for layer in layers {
            if let Some(value) = layer.get(name) {
                return Some(value);
            }
        }
        None
    }

    /// True if `name` is defined anywhere other than captured values, so it
    /// is known before the run starts.
    pub fn is_defined_before_run(&self, name: &str) -> bool {
        self.cli.contains_key(name)
            || self.secrets.contains_key(name)
            || self.environment.contains_key(name)
            || self.collection.contains_key(name)
    }

    /// Secret values that are in effect (not overridden by `--var`), longest
    /// first, so a report can mask them before anything is printed or
    /// written. Empty values are skipped.
    pub fn secret_values(&self) -> Vec<String> {
        let mut values: Vec<String> = Vec::new();
        for (name, value) in &self.secrets {
            if value.is_empty() || self.cli.contains_key(name) || self.captured.contains_key(name) {
                continue;
            }
            values.push(value.clone());
        }
        values.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        values.dedup();
        values
    }

    /// Replaces every `{{name}}` in `text`. On failure, returns the names that
    /// resolve nowhere, in order of first appearance.
    pub fn resolve(&self, text: &str) -> Result<String, Vec<String>> {
        let mut out = String::with_capacity(text.len());
        let mut unresolved: Vec<String> = Vec::new();
        let mut copied_up_to = 0;
        for reference in references(text) {
            out.push_str(&text[copied_up_to..reference.start]);
            copied_up_to = reference.end;
            match self.lookup(&reference.name) {
                Some(value) => out.push_str(value),
                None => {
                    if !unresolved.contains(&reference.name) {
                        unresolved.push(reference.name);
                    }
                }
            }
        }
        out.push_str(&text[copied_up_to..]);
        if unresolved.is_empty() {
            Ok(out)
        } else {
            Err(unresolved)
        }
    }

    /// Replaces every `{{name}}` that resolves, and leaves the others as
    /// written. The viewer uses this so a secret shows as `{{password}}`.
    pub fn resolve_partial(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut copied_up_to = 0;
        for reference in references(text) {
            out.push_str(&text[copied_up_to..reference.start]);
            copied_up_to = reference.end;
            match self.lookup(&reference.name) {
                Some(value) => out.push_str(value),
                None => out.push_str(&text[reference.start..reference.end]),
            }
        }
        out.push_str(&text[copied_up_to..]);
        out
    }

    /// Like [`Scope::get`], but Postman dynamic variables (`$guid`) never
    /// resolve.
    fn lookup(&self, name: &str) -> Option<&str> {
        if name.starts_with('$') {
            return None;
        }
        self.get(name)
    }
}

/// Every `{{name}}` reference in `text`, in order. Text between braces that
/// isn't a variable name (such as `{{ spaced }}` or `{{}}`) is left alone, so
/// it is sent as written. `{{$name}}` counts as a reference.
pub fn references(text: &str) -> Vec<Reference> {
    let mut found = Vec::new();
    let mut search_from = 0;
    while let Some(offset) = text[search_from..].find("{{") {
        let start = search_from + offset;
        let name_start = start + 2;
        let close = match text[name_start..].find("}}") {
            Some(close) => name_start + close,
            None => break,
        };
        let name = &text[name_start..close];
        if is_reference_name(name) {
            found.push(Reference {
                name: name.to_string(),
                start,
                end: close + 2,
            });
            search_from = close + 2;
        } else {
            search_from = start + 1;
        }
    }
    found
}

/// A variable name (SPEC §8), optionally with a leading `$`.
fn is_reference_name(name: &str) -> bool {
    match name.strip_prefix('$') {
        Some(rest) => is_variable_name(rest),
        None => is_variable_name(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<String> {
        references(text).into_iter().map(|r| r.name).collect()
    }

    #[test]
    fn finds_references_in_order() {
        assert_eq!(
            names("{{base_url}}/users/{{user.id}}?x={{$guid}}"),
            ["base_url", "user.id", "$guid"]
        );
        assert!(names("no braces").is_empty());
        assert!(names("{{ spaced }} {{}} {{unclosed").is_empty());
        assert_eq!(names("{{{a}}}"), ["a"]);
    }

    #[test]
    fn precedence_order() {
        let mut scope = Scope::default();
        scope.set_collection("x", "collection");
        assert_eq!(scope.get("x"), Some("collection"));
        scope.set_environment("x", "environment");
        assert_eq!(scope.get("x"), Some("environment"));
        scope.set_secret("x", "secret");
        assert_eq!(scope.get("x"), Some("secret"));
        scope.set_captured("x", "captured");
        assert_eq!(scope.get("x"), Some("captured"));
        scope.set_cli("x", "cli");
        assert_eq!(scope.get("x"), Some("cli"));
    }

    #[test]
    fn resolves_in_a_single_pass() {
        let mut scope = Scope::default();
        scope.set_environment("a", "{{b}}");
        scope.set_environment("b", "never");
        assert_eq!(scope.resolve("<{{a}}>").unwrap(), "<{{b}}>");
    }

    #[test]
    fn reports_each_unresolved_name_once() {
        let mut scope = Scope::default();
        scope.set_environment("known", "1");
        let err = scope
            .resolve("{{missing}}{{known}}{{missing}}{{$guid}}")
            .unwrap_err();
        assert_eq!(err, ["missing", "$guid"]);
    }

    #[test]
    fn dynamic_variables_never_resolve() {
        let mut scope = Scope::default();
        scope.set_cli("$guid", "x");
        assert!(scope.resolve("{{$guid}}").is_err());
    }

    #[test]
    fn leaves_non_references_alone() {
        let scope = Scope::default();
        assert_eq!(scope.resolve("{{ not a var }}").unwrap(), "{{ not a var }}");
    }

    #[test]
    fn partial_resolution_keeps_unknown_names() {
        let mut scope = Scope::default();
        scope.set_environment("base_url", "http://localhost:8787");
        scope.set_environment("a", "{{b}}");
        assert_eq!(
            scope.resolve_partial("{{base_url}}/login?p={{password}}&g={{$guid}}&a={{a}}"),
            "http://localhost:8787/login?p={{password}}&g={{$guid}}&a={{b}}"
        );
    }

    #[test]
    fn defined_before_run_excludes_captures() {
        let mut scope = Scope::default();
        scope.set_captured("token", "t");
        assert!(!scope.is_defined_before_run("token"));
        scope.set_collection("token", "c");
        assert!(scope.is_defined_before_run("token"));
    }

    #[test]
    fn secret_values_skip_overridden_and_empty() {
        let mut scope = Scope::default();
        scope.set_secret("password", "correct-horse");
        scope.set_secret("api_key", "k");
        scope.set_secret("empty", "");
        scope.set_secret("overridden", "old");
        scope.set_cli("overridden", "new");
        assert_eq!(scope.secret_values(), ["correct-horse", "k"]);
    }
}
