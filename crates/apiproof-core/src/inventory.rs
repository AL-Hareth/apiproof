//! `inventory.json` (docs/SPEC.md §6): the endpoints an agent found in the
//! user's code.
//!
//! Lint validates the file strictly ([`parse_inventory`]).
//! `apiproof inventory add` validates new endpoints ([`parse_endpoint_batch`],
//! [`validate_endpoint`]), normalizes their paths ([`normalize_path`]) and
//! writes them into the stored tree ([`upsert_endpoints`]). `coverage` and
//! the viewer match collection items to endpoints with [`match_endpoint`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::config::{SPEC_VERSION, VersionedFile, check_version};
use crate::diagnostic::{Diagnostic, Loc, codes, did_you_mean, spec};
use crate::json::type_name;
use crate::model::is_method;

/// Where a route is defined in the user's code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Source {
    pub file: String,
    pub line: u64,
}

/// One endpoint from `inventory.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Endpoint {
    pub method: String,
    pub path: String,
    pub source: Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub framework: Option<String>,
}

impl Endpoint {
    /// `GET /users/{id}`, for messages and reports.
    pub fn label(&self) -> String {
        format!("{} {}", self.method, self.path)
    }
}

/// A valid `inventory.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    pub version: String,
    pub endpoints: Vec<Endpoint>,
}

/// The file `init` writes, and `inventory add` starts from when there is
/// none.
pub fn empty_inventory() -> Value {
    json!({ "version": SPEC_VERSION, "endpoints": [] })
}

const INVENTORY: VersionedFile = VersionedFile {
    name: "inventory.json",
    code: codes::INVENTORY_VERSION_UNSUPPORTED,
};

const INVENTORY_KEYS: &[&str] = &["version", "endpoints"];
const ENDPOINT_KEYS: &[&str] = &["method", "path", "source", "framework"];
const SOURCE_KEYS: &[&str] = &["file", "line"];

const INVENTORY_EXAMPLE: &str = r#"{"version": "0.1", "endpoints": []}"#;
const ENDPOINT_EXAMPLE: &str = r#"{"method": "GET", "path": "/users/{id}", "source": {"file": "src/routes/users.ts", "line": 42}}"#;
const SOURCE_EXAMPLE: &str = r#""source": {"file": "src/routes/users.ts", "line": 42}"#;

// ---------------------------------------------------------------------------
// parsing
// ---------------------------------------------------------------------------

/// Whether an endpoint's `path` must already be in canonical form (the
/// file), or may use a framework's own syntax and be normalized later
/// (what an agent passes to `inventory add`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathForm {
    Canonical,
    Any,
}

/// Validates `inventory.json`. Returns the inventory only if there were no
/// errors.
pub fn parse_inventory(root: &Value) -> (Option<Inventory>, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let loc = Loc::default();
    let fields = match root.as_object() {
        Some(fields) => fields,
        None => {
            let hint = format!("inventory.json is an object such as {INVENTORY_EXAMPLE}");
            diags.push(wrong_type_error(&loc, "object", root, &hint));
            return (None, diags);
        }
    };
    let mut version = None;
    let mut endpoints = None;
    for (key, value) in fields {
        let key_loc = loc.key(key);
        match key.as_str() {
            "version" => version = parse_version(value, &key_loc, &mut diags),
            "endpoints" => {
                endpoints = Some(parse_endpoint_list(
                    value,
                    &key_loc,
                    PathForm::Canonical,
                    &mut diags,
                ));
            }
            _ => diags.push(unknown_field_warning(&key_loc, key, INVENTORY_KEYS)),
        }
    }
    for (key, hint) in [
        ("version", format!("add \"version\": \"{SPEC_VERSION}\"")),
        ("endpoints", "add \"endpoints\": []".to_string()),
    ] {
        if !fields.contains_key(key) {
            diags.push(field_missing_error(&loc.key(key), key, &hint));
        }
    }
    if has_errors(&diags) {
        return (None, diags);
    }
    let inventory = Inventory {
        version: version.expect("no errors means the version parsed"),
        endpoints: endpoints.expect("no errors means the endpoints parsed"),
    };
    (Some(inventory), diags)
}

/// The endpoints `inventory add --json` reads: an array of endpoints, or
/// an object with an `endpoints` array (a whole inventory). Paths may use
/// a framework's syntax; [`normalize_path`] fixes them afterwards.
pub fn parse_endpoint_batch(root: &Value) -> (Vec<Endpoint>, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let loc = Loc::default();
    let endpoints = match root.get("endpoints") {
        Some(list) => parse_endpoint_list(list, &loc.key("endpoints"), PathForm::Any, &mut diags),
        None => parse_endpoint_list(root, &loc, PathForm::Any, &mut diags),
    };
    (endpoints, diags)
}

/// Checks an endpoint built from command-line flags. Its path is
/// normalized later, so only the method and source are checked.
pub fn validate_endpoint(endpoint: &Endpoint) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    let loc = Loc::default();
    if !is_method(&endpoint.method) {
        diags.push(method_invalid_error(&loc.key("method"), &endpoint.method));
    }
    let source_loc = loc.key("source");
    if let Some(reason) = source_file_problem(&endpoint.source.file) {
        let found = Value::String(endpoint.source.file.clone());
        diags.push(source_invalid_error(
            &source_loc.key("file"),
            &found,
            reason,
        ));
    }
    if endpoint.source.line == 0 {
        let found = json!(0);
        diags.push(source_invalid_error(
            &source_loc.key("line"),
            &found,
            LINE_REASON,
        ));
    }
    diags
}

fn parse_version(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<String> {
    let version = match value.as_str() {
        Some(version) => version,
        None => {
            let hint = format!("use \"version\": \"{SPEC_VERSION}\"");
            diags.push(wrong_type_error(loc, "string", value, &hint));
            return None;
        }
    };
    let before = diags.len();
    check_version(version, loc, INVENTORY, diags);
    if diags.len() > before {
        return None;
    }
    Some(version.to_string())
}

/// Every valid endpoint in `list`, reporting each bad one and each
/// method + path that appears twice.
fn parse_endpoint_list(
    list: &Value,
    loc: &Loc,
    form: PathForm,
    diags: &mut Vec<Diagnostic>,
) -> Vec<Endpoint> {
    let entries = match list.as_array() {
        Some(entries) => entries,
        None => {
            let hint = format!("use an array of endpoints, for example [{ENDPOINT_EXAMPLE}]");
            diags.push(wrong_type_error(loc, "array", list, &hint));
            return Vec::new();
        }
    };
    let mut endpoints = Vec::new();
    let mut first_seen: BTreeMap<(String, String), usize> = BTreeMap::new();
    for (position, entry) in entries.iter().enumerate() {
        let entry_loc = loc.index(position);
        let endpoint = match parse_endpoint(entry, &entry_loc, form, diags) {
            Some(endpoint) => endpoint,
            None => continue,
        };
        let key = (endpoint.method.clone(), endpoint.path.clone());
        match first_seen.get(&key) {
            Some(first) => diags.push(duplicate_error(&entry_loc, &endpoint, *first)),
            None => {
                first_seen.insert(key, position);
            }
        }
        endpoints.push(endpoint);
    }
    endpoints
}

/// One endpoint, or `None` after reporting what's wrong with it.
fn parse_endpoint(
    entry: &Value,
    loc: &Loc,
    form: PathForm,
    diags: &mut Vec<Diagnostic>,
) -> Option<Endpoint> {
    let fields = match entry.as_object() {
        Some(fields) => fields,
        None => {
            let hint = format!("use an object such as {ENDPOINT_EXAMPLE}");
            diags.push(wrong_type_error(loc, "object", entry, &hint));
            return None;
        }
    };
    let before = diags.len();
    let mut method = None;
    let mut path = None;
    let mut source = None;
    let mut framework = None;
    for (key, value) in fields {
        let key_loc = loc.key(key);
        match key.as_str() {
            "method" => method = parse_method(value, &key_loc, diags),
            "path" => path = parse_path(value, &key_loc, form, diags),
            "source" => source = parse_source(value, &key_loc, diags),
            "framework" => framework = parse_framework(value, &key_loc, diags),
            _ => diags.push(unknown_field_warning(&key_loc, key, ENDPOINT_KEYS)),
        }
    }
    check_endpoint_fields(fields, loc, diags);
    if has_errors(&diags[before..]) {
        return None;
    }
    Some(Endpoint {
        method: method?,
        path: path?,
        source: source?,
        framework,
    })
}

/// Reports `method`, `path` or `source` when it's missing.
fn check_endpoint_fields(fields: &Map<String, Value>, loc: &Loc, diags: &mut Vec<Diagnostic>) {
    for (key, example) in [
        ("method", r#""method": "GET""#),
        ("path", r#""path": "/users/{id}""#),
        ("source", SOURCE_EXAMPLE),
    ] {
        if !fields.contains_key(key) {
            diags.push(field_missing_error(
                &loc.key(key),
                key,
                &format!("add {example}"),
            ));
        }
    }
}

fn parse_method(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<String> {
    match value.as_str() {
        Some(method) if is_method(method) => Some(method.to_string()),
        Some(method) => {
            diags.push(method_invalid_error(loc, method));
            None
        }
        None => {
            diags.push(wrong_type_error(
                loc,
                "string",
                value,
                r#"use "method": "GET""#,
            ));
            None
        }
    }
}

fn parse_path(
    value: &Value,
    loc: &Loc,
    form: PathForm,
    diags: &mut Vec<Diagnostic>,
) -> Option<String> {
    let path = match value.as_str() {
        Some(path) => path,
        None => {
            diags.push(wrong_type_error(
                loc,
                "string",
                value,
                r#"use "path": "/users/{id}""#,
            ));
            return None;
        }
    };
    if form == PathForm::Canonical && normalize_path(path) != path {
        diags.push(path_invalid_error(loc, path));
        return None;
    }
    Some(path.to_string())
}

fn parse_source(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<Source> {
    let fields = match value.as_object() {
        Some(fields) => fields,
        None => {
            diags.push(wrong_type_error(
                loc,
                "object",
                value,
                &format!("use {SOURCE_EXAMPLE}"),
            ));
            return None;
        }
    };
    let before = diags.len();
    let mut file = None;
    let mut line = None;
    for (key, value) in fields {
        let key_loc = loc.key(key);
        match key.as_str() {
            "file" => file = parse_source_file(value, &key_loc, diags),
            "line" => line = parse_source_line(value, &key_loc, diags),
            _ => diags.push(unknown_field_warning(&key_loc, key, SOURCE_KEYS)),
        }
    }
    for key in ["file", "line"] {
        if !fields.contains_key(key) {
            diags.push(field_missing_error(
                &loc.key(key),
                key,
                &format!("use {SOURCE_EXAMPLE}"),
            ));
        }
    }
    if has_errors(&diags[before..]) {
        return None;
    }
    Some(Source {
        file: file?,
        line: line?,
    })
}

fn parse_source_file(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<String> {
    let file = match value.as_str() {
        Some(file) => file,
        None => {
            let hint = r#"use "file": "src/routes/users.ts""#;
            diags.push(wrong_type_error(loc, "string", value, hint));
            return None;
        }
    };
    match source_file_problem(file) {
        Some(reason) => {
            diags.push(source_invalid_error(loc, value, reason));
            None
        }
        None => Some(file.to_string()),
    }
}

const LINE_REASON: &str = "`source.line` is 1-based, so it must be at least 1";

fn parse_source_line(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<u64> {
    match value.as_u64() {
        Some(0) => {
            diags.push(source_invalid_error(loc, value, LINE_REASON));
            None
        }
        Some(line) => Some(line),
        None => {
            diags.push(wrong_type_error(
                loc,
                "positive integer",
                value,
                r#"use "line": 42"#,
            ));
            None
        }
    }
}

fn parse_framework(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<String> {
    match value.as_str() {
        Some(framework) => Some(framework.to_string()),
        None => {
            diags.push(wrong_type_error(
                loc,
                "string",
                value,
                r#"use "framework": "express""#,
            ));
            None
        }
    }
}

/// Why `file` isn't a project-relative path with `/` separators, if it
/// isn't one.
fn source_file_problem(file: &str) -> Option<&'static str> {
    if file.is_empty() {
        return Some("`source.file` is empty");
    }
    if file.contains('\\') {
        return Some("`source.file` must use `/` separators, on every OS");
    }
    let has_drive = file.len() > 1 && file.as_bytes()[1] == b':';
    if file.starts_with('/') || has_drive {
        return Some("`source.file` must be relative to the project root, not absolute");
    }
    if file.split('/').any(|segment| segment == "..") {
        return Some("`source.file` must stay inside the project, without `..`");
    }
    None
}

fn has_errors(diags: &[Diagnostic]) -> bool {
    diags.iter().any(Diagnostic::is_error)
}

// ---------------------------------------------------------------------------
// paths
// ---------------------------------------------------------------------------

/// The canonical form of an endpoint path (SPEC §6): path only, parameters
/// written `{name}`, no empty segments or trailing `/`. Accepts the syntax
/// of common frameworks: `:id`, `*rest`, `<int:id>`, `{id:int}`, `{id?}`,
/// `[id]`, `[...slug]` and `{{id}}`, plus a full URL.
/// `/users/:id/` → `/users/{id}`.
pub fn normalize_path(input: &str) -> String {
    let path = path_only(input.trim());
    let mut normalized = String::new();
    for segment in segments(&path) {
        normalized.push('/');
        normalized.push_str(&normalize_segment(segment));
    }
    if normalized.is_empty() {
        return "/".to_string();
    }
    normalized
}

/// `input` without a scheme and host (or leading `{{base_url}}`), query or
/// fragment.
fn path_only(input: &str) -> String {
    if input.contains("://") || input.starts_with("{{") {
        return url_path(input);
    }
    format!("/{}", strip_query(input))
}

/// `text` up to its query or fragment. A `?` or `#` inside braces is part
/// of a parameter (Laravel's `{id?}`), not the start of a query.
fn strip_query(text: &str) -> &str {
    let mut depth = 0usize;
    for (position, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            '?' | '#' if depth == 0 => return &text[..position],
            _ => {}
        }
    }
    text
}

/// One path segment, with a framework's parameter syntax turned into
/// `{name}`. Literal segments are returned as they are.
fn normalize_segment(segment: &str) -> String {
    let body = match parameter_body(segment) {
        Some(body) => body,
        None => return segment.to_string(),
    };
    let name = leading_name(body);
    if name.is_empty() {
        return segment.to_string();
    }
    format!("{{{name}}}")
}

/// The text inside a parameter segment, or `None` for a literal:
/// `:id(\d+)` → `id(\d+)`, `<int:id>` → `id`, `{id:int}` → `id:int`.
fn parameter_body(segment: &str) -> Option<&str> {
    if segment.starts_with("{{") {
        return segment.strip_prefix("{{")?.strip_suffix("}}");
    }
    let rest = segment.get(1..)?;
    match segment.chars().next() {
        Some(':') | Some('*') => Some(rest),
        Some('{') => Some(rest.strip_suffix('}')?.trim_start_matches('*')),
        Some('<') => Some(after_last_colon(rest.strip_suffix('>')?)),
        Some('[') => Some(rest.strip_suffix(']')?.trim_start_matches("...")),
        _ => None,
    }
}

/// The text after the last `:`, or all of it: `int:id` → `id`.
fn after_last_colon(text: &str) -> &str {
    match text.rfind(':') {
        Some(position) => &text[position + 1..],
        None => text,
    }
}

/// The leading run of name characters: `id:int` → `id`, `id?` → `id`.
fn leading_name(text: &str) -> &str {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(text.len());
    &text[..end]
}

// ---------------------------------------------------------------------------
// writing
// ---------------------------------------------------------------------------

/// What [`upsert_endpoints`] did with one endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upsert {
    Added,
    Updated,
    Unchanged,
}

/// Adds each endpoint to a valid inventory tree, or updates the entry with
/// the same method and path, in place. Unknown fields on existing entries
/// are kept. Endpoints end up sorted by path, then method (SPEC §6).
pub fn upsert_endpoints(root: &mut Value, endpoints: &[Endpoint]) -> Vec<Upsert> {
    let entries = root
        .get_mut("endpoints")
        .and_then(Value::as_array_mut)
        .expect("a valid inventory has an endpoints array");
    let mut outcomes = Vec::new();
    for endpoint in endpoints {
        outcomes.push(upsert_endpoint(entries, endpoint));
    }
    entries.sort_by_key(sort_key);
    outcomes
}

/// Adds or updates one endpoint.
fn upsert_endpoint(entries: &mut Vec<Value>, endpoint: &Endpoint) -> Upsert {
    let existing = entries
        .iter_mut()
        .find(|entry| sort_key(entry) == (endpoint.path.clone(), endpoint.method.clone()));
    let entry = match existing {
        Some(entry) => entry,
        None => {
            entries.push(endpoint_value(endpoint));
            return Upsert::Added;
        }
    };
    let fields = entry
        .as_object_mut()
        .expect("a valid endpoint is an object");
    let mut changed = false;
    let source = json!({ "file": endpoint.source.file, "line": endpoint.source.line });
    if fields.get("source") != Some(&source) {
        fields.insert("source".to_string(), source);
        changed = true;
    }
    if let Some(framework) = &endpoint.framework {
        let framework = Value::String(framework.clone());
        if fields.get("framework") != Some(&framework) {
            fields.insert("framework".to_string(), framework);
            changed = true;
        }
    }
    if changed {
        Upsert::Updated
    } else {
        Upsert::Unchanged
    }
}

/// A new entry, with keys in SPEC order.
fn endpoint_value(endpoint: &Endpoint) -> Value {
    let mut entry = json!({
        "method": endpoint.method,
        "path": endpoint.path,
        "source": { "file": endpoint.source.file, "line": endpoint.source.line },
    });
    if let Some(framework) = &endpoint.framework {
        entry["framework"] = Value::String(framework.clone());
    }
    entry
}

/// `(path, method)` of a stored entry.
fn sort_key(entry: &Value) -> (String, String) {
    let text = |key: &str| {
        entry
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    (text("path"), text("method"))
}

/// The project root that `source.file` paths are relative to: the parent
/// of a `.apiproof` directory, or else the project directory itself.
pub fn project_root(project_dir: &Path) -> PathBuf {
    let is_dot_apiproof = project_dir
        .file_name()
        .is_some_and(|name| name == ".apiproof");
    let parent = match project_dir.parent() {
        Some(parent) if is_dot_apiproof => parent,
        _ => return project_dir.to_path_buf(),
    };
    if parent.as_os_str().is_empty() {
        return PathBuf::from(".");
    }
    parent.to_path_buf()
}

/// Warns about endpoints whose source file doesn't exist under `root`, or
/// is shorter than `source.line`: usually a mistyped or guessed location.
pub fn check_sources(root: &Path, endpoints: &[Endpoint]) -> Vec<Diagnostic> {
    let mut warnings = Vec::new();
    for endpoint in endpoints {
        let text = match std::fs::read_to_string(root.join(&endpoint.source.file)) {
            Ok(text) => text,
            Err(_) => {
                warnings.push(source_not_found_warning(endpoint, "doesn't exist"));
                continue;
            }
        };
        let line_count = text.lines().count() as u64;
        if endpoint.source.line > line_count {
            let reason = format!("has only {line_count} lines");
            warnings.push(source_not_found_warning(endpoint, &reason));
        }
    }
    warnings
}

// ---------------------------------------------------------------------------
// matching collection items to endpoints
// ---------------------------------------------------------------------------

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
pub(crate) fn url_path(raw_url: &str) -> String {
    let without_query = strip_query(raw_url);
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

// ---------------------------------------------------------------------------
// diagnostics
// ---------------------------------------------------------------------------

fn wrong_type_error(loc: &Loc, expected: &str, found: &Value, hint: &str) -> Diagnostic {
    let what = if loc.field.is_empty() {
        "inventory.json".to_string()
    } else {
        format!("`{}`", loc.field)
    };
    Diagnostic::error(
        codes::INVENTORY_WRONG_TYPE,
        format!(
            "{what} must be {}, not {}",
            with_article(expected),
            type_name(found)
        ),
    )
    .at(loc)
    .expected(expected)
    .found(found)
    .hint(hint)
    .spec(spec::INVENTORY)
}

/// `object` → `an object`, `string` → `a string`.
fn with_article(noun: &str) -> String {
    if noun.starts_with(['a', 'e', 'i', 'o', 'u']) {
        format!("an {noun}")
    } else {
        format!("a {noun}")
    }
}

fn field_missing_error(loc: &Loc, key: &str, hint: &str) -> Diagnostic {
    Diagnostic::error(
        codes::INVENTORY_FIELD_MISSING,
        format!("`{key}` is missing"),
    )
    .at(loc)
    .expected(format!("a `{key}` field"))
    .hint(hint)
    .spec(spec::INVENTORY)
}

fn unknown_field_warning(loc: &Loc, key: &str, known: &[&str]) -> Diagnostic {
    let warning = Diagnostic::warning(
        codes::INVENTORY_UNKNOWN_FIELD,
        format!("unknown field `{key}`; it is kept but not used"),
    )
    .at(loc)
    .expected(format!("one of: {}", known.join(", ")))
    .found_str(key)
    .spec(spec::INVENTORY);
    match did_you_mean(key, known) {
        Some(suggestion) => warning.hint(format!("did you mean `{suggestion}`?")),
        None => warning.hint("remove the field, or ignore this warning"),
    }
}

fn method_invalid_error(loc: &Loc, method: &str) -> Diagnostic {
    Diagnostic::error(
        codes::INVENTORY_METHOD_INVALID,
        format!("{method:?} isn't an upper-case HTTP method"),
    )
    .at(loc)
    .expected("an upper-case HTTP method such as GET, POST, PUT, PATCH or DELETE")
    .found_str(method)
    .hint(format!(
        "use \"method\": \"{}\"",
        method.trim().to_ascii_uppercase()
    ))
    .spec(spec::INVENTORY)
}

fn path_invalid_error(loc: &Loc, path: &str) -> Diagnostic {
    let normalized = normalize_path(path);
    Diagnostic::error(
        codes::INVENTORY_PATH_INVALID,
        format!("path {path:?} isn't in canonical form"),
    )
    .at(loc)
    .expected("a path starting with `/`, parameters written `{name}`, no query, no trailing `/`")
    .found_str(path)
    .hint(format!(
        "use \"path\": \"{normalized}\" (`apiproof inventory add` normalizes paths for you)"
    ))
    .spec(spec::INVENTORY)
}

fn source_invalid_error(loc: &Loc, found: &Value, reason: &str) -> Diagnostic {
    Diagnostic::error(codes::INVENTORY_SOURCE_INVALID, reason)
        .at(loc)
        .expected("a project-relative file path with `/` separators, and a 1-based line")
        .found(found)
        .hint(format!("use {SOURCE_EXAMPLE}"))
        .spec(spec::INVENTORY)
}

fn duplicate_error(loc: &Loc, endpoint: &Endpoint, first: usize) -> Diagnostic {
    let label = endpoint.label();
    Diagnostic::error(
        codes::INVENTORY_DUPLICATE,
        format!("{label} is listed twice; the first is endpoints[{first}]"),
    )
    .at(loc)
    .expected("each method and path once")
    .found_str(&label)
    .hint(format!(
        "remove this entry, or the one at endpoints[{first}], keeping the right source"
    ))
    .spec(spec::INVENTORY)
}

fn source_not_found_warning(endpoint: &Endpoint, reason: &str) -> Diagnostic {
    let source = format!("{}:{}", endpoint.source.file, endpoint.source.line);
    Diagnostic::warning(
        codes::INVENTORY_SOURCE_NOT_FOUND,
        format!("{}: source {source} {reason}", endpoint.label()),
    )
    .expected("a file under the project root, with the route on `source.line`")
    .found_str(&source)
    .hint("check the file path (relative to the project root) and the line of the route definition")
    .spec(spec::INVENTORY_COMMAND)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(method: &str, path: &str, line: u64) -> Endpoint {
        Endpoint {
            method: method.to_string(),
            path: path.to_string(),
            source: Source {
                file: "src/routes.ts".to_string(),
                line,
            },
            framework: None,
        }
    }

    fn codes_of(diags: &[Diagnostic]) -> Vec<&str> {
        diags.iter().map(|diagnostic| diagnostic.code).collect()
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
    fn normalizes_framework_paths() {
        for (input, expected) in [
            ("/users/{id}", "/users/{id}"),
            ("/users/:id", "/users/{id}"),
            ("/users/:id(\\d+)/", "/users/{id}"),
            ("/files/*filepath", "/files/{filepath}"),
            ("/users/<int:id>", "/users/{id}"),
            ("/users/<id>", "/users/{id}"),
            ("/users/{id:int}", "/users/{id}"),
            ("/users/{id?}", "/users/{id}"),
            ("/files/{*rest}", "/files/{rest}"),
            ("/posts/[slug]", "/posts/{slug}"),
            ("/docs/[...path]", "/docs/{path}"),
            ("{{base_url}}/users/{{user_id}}", "/users/{user_id}"),
            ("http://localhost:3000/users?page=2", "/users"),
            ("users//list", "/users/list"),
            ("", "/"),
            ("/", "/"),
            ("/a:b", "/a:b"),
        ] {
            assert_eq!(normalize_path(input), expected, "{input}");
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
    fn a_valid_inventory_parses() {
        let root = json!({ "version": "0.1", "endpoints": [
            { "method": "GET", "path": "/a", "source": { "file": "a.py", "line": 3 }, "framework": "flask" }
        ] });
        let (inventory, diags) = parse_inventory(&root);
        assert_eq!(diags, Vec::new());
        let inventory = inventory.unwrap();
        assert_eq!(inventory.endpoints[0].framework.as_deref(), Some("flask"));
    }

    #[test]
    fn every_problem_is_reported_in_document_order() {
        let root = json!({ "version": "9.0", "endpoints": [
            { "method": "get", "path": "/a/:id", "source": { "file": "/abs.py", "line": 0 } },
            { "method": "GET", "path": "/b" },
            { "method": "GET", "path": "/c", "source": { "file": "c.py", "line": 1 }, "frmework": "x" },
            { "method": "GET", "path": "/c", "source": { "file": "c.py", "line": 2 } }
        ], "extra": true });
        let (inventory, diags) = parse_inventory(&root);
        assert!(inventory.is_none());
        assert_eq!(
            codes_of(&diags),
            vec![
                "inventory.version_unsupported",
                "inventory.method_invalid",
                "inventory.path_invalid",
                "inventory.source_invalid",
                "inventory.source_invalid",
                "inventory.field_missing",
                "inventory.unknown_field",
                "inventory.duplicate",
                "inventory.unknown_field",
            ]
        );
        assert!(diags[2].hint.as_deref().unwrap().contains("\"/a/{id}\""));
        assert_eq!(diags[5].pointer, "/endpoints/1/source");
        assert_eq!(diags[6].hint.as_deref(), Some("did you mean `framework`?"));
        assert_eq!(diags[7].pointer, "/endpoints/3");
    }

    #[test]
    fn batches_accept_framework_paths_and_whole_inventories() {
        let entry = json!({ "method": "GET", "path": "/users/:id", "source": { "file": "a.js", "line": 1 } });
        let (endpoints, diags) = parse_endpoint_batch(&json!([entry]));
        assert_eq!(diags, Vec::new());
        assert_eq!(endpoints[0].path, "/users/:id");
        let (endpoints, diags) = parse_endpoint_batch(&json!({ "endpoints": [entry] }));
        assert_eq!((endpoints.len(), diags.len()), (1, 0));
        let (_, diags) = parse_endpoint_batch(&json!([{ "method": "GET" }]));
        assert_eq!(diags[0].pointer, "/0/path");
    }

    #[test]
    fn flag_endpoints_are_checked() {
        let mut bad = endpoint("get", "/a", 0);
        bad.source.file = "..\\x.py".to_string();
        let diags = validate_endpoint(&bad);
        assert_eq!(
            codes_of(&diags),
            vec![
                "inventory.method_invalid",
                "inventory.source_invalid",
                "inventory.source_invalid"
            ]
        );
        assert_eq!(diags[1].field, "source.file");
        assert!(validate_endpoint(&endpoint("GET", "/a", 1)).is_empty());
    }

    #[test]
    fn upserts_keep_unknown_fields_and_sort() {
        let mut root = json!({ "version": "0.1", "endpoints": [
            { "method": "POST", "path": "/users", "source": { "file": "a.js", "line": 1 }, "note": "keep" }
        ] });
        let mut moved = endpoint("POST", "/users", 9);
        moved.source.file = "a.js".to_string();
        let same = moved.clone();
        let outcomes = upsert_endpoints(
            &mut root,
            &[
                endpoint("GET", "/users/{id}", 4),
                endpoint("DELETE", "/users", 2),
                moved,
            ],
        );
        assert_eq!(
            outcomes,
            vec![Upsert::Added, Upsert::Added, Upsert::Updated]
        );
        let labels: Vec<String> = root["endpoints"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| format!("{} {}", entry["method"], entry["path"]))
            .collect();
        assert_eq!(
            labels,
            vec![
                "\"DELETE\" \"/users\"",
                "\"POST\" \"/users\"",
                "\"GET\" \"/users/{id}\""
            ]
        );
        assert_eq!(root["endpoints"][1]["note"], "keep");
        assert_eq!(root["endpoints"][1]["source"]["line"], 9);
        assert_eq!(
            upsert_endpoints(&mut root, &[same]),
            vec![Upsert::Unchanged]
        );
    }

    #[test]
    fn project_roots() {
        assert_eq!(project_root(Path::new(".apiproof")), PathBuf::from("."));
        assert_eq!(
            project_root(Path::new("app/.apiproof")),
            PathBuf::from("app")
        );
        assert_eq!(
            project_root(Path::new("tests/fixtures/basic")),
            PathBuf::from("tests/fixtures/basic")
        );
    }
}
