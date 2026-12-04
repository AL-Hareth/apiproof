//! Reading `inventory.json` (docs/SPEC.md §6) and matching collection items
//! to the endpoints in it, for the viewer's source links (§15.3).
//!
//! The file is read leniently: it's optional, and a bad entry is a warning
//! that skips that entry. Strict validation comes with
//! `apiproof inventory` (Phase 5), which will reuse [`match_endpoint`].

use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use crate::diagnostic::{Diagnostic, codes, spec};
use crate::lint::display_path;

/// Where a route is defined in the user's code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Source {
    pub file: String,
    pub line: u64,
}

/// One endpoint from `inventory.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub method: String,
    pub path: String,
    pub source: Source,
}

/// Reads `<project_dir>/inventory.json`. A missing file is an empty
/// inventory; problems are warnings.
pub fn read_inventory(project_dir: &Path) -> (Vec<Endpoint>, Vec<Diagnostic>) {
    let path = project_dir.join("inventory.json");
    let file = display_path(&path);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => return (Vec::new(), Vec::new()),
    };
    let root = match crate::json::parse(&text) {
        Ok(root) => root,
        Err(error) => {
            let message = format!("inventory.json isn't valid JSON: {}", error.message);
            let warning = inventory_warning(&file, "", message).position(error.line, error.column);
            return (Vec::new(), vec![warning]);
        }
    };
    parse_endpoints(&root, &file)
}

/// The endpoints in a parsed inventory, skipping (and warning about) bad
/// entries.
fn parse_endpoints(root: &Value, file: &str) -> (Vec<Endpoint>, Vec<Diagnostic>) {
    let entries = match root.get("endpoints").and_then(Value::as_array) {
        Some(entries) => entries,
        None => {
            let message = "inventory.json has no \"endpoints\" array".to_string();
            return (
                Vec::new(),
                vec![inventory_warning(file, "/endpoints", message)],
            );
        }
    };
    let mut endpoints = Vec::new();
    let mut warnings = Vec::new();
    for (position, entry) in entries.iter().enumerate() {
        match parse_endpoint(entry) {
            Some(endpoint) => endpoints.push(endpoint),
            None => warnings.push(bad_endpoint_warning(file, position)),
        }
    }
    (endpoints, warnings)
}

/// One endpoint, or `None` if `method`, `path`, `source.file` or
/// `source.line` is missing or has the wrong type.
fn parse_endpoint(entry: &Value) -> Option<Endpoint> {
    let method = entry.get("method")?.as_str()?;
    let path = entry.get("path")?.as_str()?;
    let source = entry.get("source")?;
    Some(Endpoint {
        method: method.to_ascii_uppercase(),
        path: path.to_string(),
        source: Source {
            file: source.get("file")?.as_str()?.to_string(),
            line: source.get("line")?.as_u64()?,
        },
    })
}

/// The endpoint that `method` and the item's raw URL point at, if any.
/// When several match, the one with the most literal segments wins (so
/// `/users/me` beats `/users/{id}` for an item calling `/users/me`).
pub fn match_endpoint<'a>(
    endpoints: &'a [Endpoint],
    method: &str,
    raw_url: &str,
) -> Option<&'a Endpoint> {
    let item_path = url_path(raw_url);
    let item_segments = segments(&item_path);
    let mut best: Option<(usize, &Endpoint)> = None;
    for endpoint in endpoints {
        if !endpoint.method.eq_ignore_ascii_case(method) {
            continue;
        }
        let score = match path_match_score(&segments(&endpoint.path), &item_segments) {
            Some(score) => score,
            None => continue,
        };
        let is_better = match best {
            Some((best_score, _)) => score > best_score,
            None => true,
        };
        if is_better {
            best = Some((score, endpoint));
        }
    }
    best.map(|(_, endpoint)| endpoint)
}

/// The number of segments that are equal literals, or `None` if the paths
/// don't match. A parameter on either side matches any segment.
fn path_match_score(endpoint: &[&str], item: &[&str]) -> Option<usize> {
    if endpoint.len() != item.len() {
        return None;
    }
    let mut literal_matches = 0;
    for (endpoint_segment, item_segment) in endpoint.iter().zip(item) {
        if is_parameter(endpoint_segment) || is_parameter(item_segment) {
            continue;
        }
        if endpoint_segment != item_segment {
            return None;
        }
        literal_matches += 1;
    }
    Some(literal_matches)
}

/// The path part of an item's raw URL: no scheme, host (or leading
/// `{{base_url}}`), query or fragment. `{{base_url}}/users?x=1` → `/users`.
fn url_path(raw_url: &str) -> String {
    let without_query = raw_url.split(['?', '#']).next().unwrap_or("");
    let without_scheme = match without_query.find("://") {
        Some(position) => &without_query[position + 3..],
        None => without_query,
    };
    if without_scheme.starts_with('/') {
        return without_scheme.to_string();
    }
    match without_scheme.find('/') {
        Some(position) => without_scheme[position..].to_string(),
        None => "/".to_string(),
    }
}

/// Non-empty path segments.
fn segments(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|segment| !segment.is_empty())
        .collect()
}

/// `:id`, `{id}` or a whole `{{id}}` (SPEC §6).
fn is_parameter(segment: &str) -> bool {
    if segment.len() > 1 && segment.starts_with(':') {
        return true;
    }
    let name = match segment.strip_prefix("{{") {
        Some(rest) => rest.strip_suffix("}}"),
        None => segment
            .strip_prefix('{')
            .and_then(|rest| rest.strip_suffix('}')),
    };
    match name {
        Some(name) => !name.is_empty() && !name.contains(['{', '}']),
        None => false,
    }
}

fn inventory_warning(file: &str, pointer: &str, message: String) -> Diagnostic {
    let mut warning = Diagnostic::warning(codes::INVENTORY_INVALID, message)
        .file(file)
        .expected(r#"{"version": "0.1", "endpoints": [...]}"#)
        .hint("fix inventory.json, or delete it; the viewer shows no source links without it")
        .spec(spec::INVENTORY);
    warning.pointer = pointer.to_string();
    warning
}

fn bad_endpoint_warning(file: &str, position: usize) -> Diagnostic {
    let mut warning = Diagnostic::warning(
        codes::INVENTORY_INVALID,
        format!("inventory endpoint {position} is missing method, path or source, so it's skipped"),
    )
    .file(file)
    .expected(ENDPOINT_EXAMPLE)
    .hint(format!(
        "give the entry every field, for example {ENDPOINT_EXAMPLE}"
    ))
    .spec(spec::INVENTORY);
    warning.field = format!("endpoints[{position}]");
    warning.pointer = format!("/endpoints/{position}");
    warning
}

const ENDPOINT_EXAMPLE: &str = r#"{"method": "GET", "path": "/users/{id}", "source": {"file": "src/routes/users.ts", "line": 42}}"#;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn endpoint(method: &str, path: &str, line: u64) -> Endpoint {
        Endpoint {
            method: method.to_string(),
            path: path.to_string(),
            source: Source {
                file: "src/routes.ts".to_string(),
                line,
            },
        }
    }

    #[test]
    fn url_paths() {
        assert_eq!(url_path("{{base_url}}/users/{{id}}?x=1"), "/users/{{id}}");
        assert_eq!(url_path("http://localhost:8787/users#top"), "/users");
        assert_eq!(url_path("localhost:8787/a/b"), "/a/b");
        assert_eq!(url_path("/health"), "/health");
        assert_eq!(url_path("{{base_url}}"), "/");
    }

    #[test]
    fn parameters() {
        for segment in [":id", "{id}", "{{user_id}}"] {
            assert!(is_parameter(segment), "{segment}");
        }
        for segment in ["users", ":", "{}", "{{}}", "{a}b", "{{a}}{{b}}"] {
            assert!(!is_parameter(segment), "{segment}");
        }
    }

    #[test]
    fn matches_by_method_and_path() {
        let endpoints = vec![
            endpoint("GET", "/users/{id}", 10),
            endpoint("GET", "/users/me", 20),
            endpoint("POST", "/users", 30),
        ];
        let line = |method: &str, url: &str| {
            match_endpoint(&endpoints, method, url).map(|found| found.source.line)
        };
        assert_eq!(line("GET", "{{base_url}}/users/{{user_id}}"), Some(10));
        assert_eq!(line("GET", "{{base_url}}/users/usr_1"), Some(10));
        assert_eq!(line("GET", "{{base_url}}/users/me"), Some(20));
        assert_eq!(line("POST", "{{base_url}}/users/"), Some(30));
        assert_eq!(line("DELETE", "{{base_url}}/users/1"), None);
        assert_eq!(line("GET", "{{base_url}}/users/1/posts"), None);
    }

    #[test]
    fn bad_entries_are_skipped_with_a_warning() {
        let root = json!({ "version": "0.1", "endpoints": [
            { "method": "get", "path": "/a", "source": { "file": "a.py", "line": 3 } },
            { "method": "GET", "path": "/b" }
        ] });
        let (endpoints, warnings) = parse_endpoints(&root, "inventory.json");
        assert_eq!(
            endpoints,
            vec![Endpoint {
                method: "GET".into(),
                path: "/a".into(),
                source: Source {
                    file: "a.py".into(),
                    line: 3
                },
            }]
        );
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].code, codes::INVENTORY_INVALID);
        assert_eq!(warnings[0].pointer, "/endpoints/1");
    }
}
