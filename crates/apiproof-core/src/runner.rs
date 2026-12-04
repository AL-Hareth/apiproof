//! Preparing a run (docs/SPEC.md §14): load and lint the project, pick the
//! environment, apply `--folder`/`--item`, build the variable scope, and
//! check everything that can be checked before sending anything.
//!
//! [`load_run`] returns a [`RunPlan`] or every problem it found. The CLI
//! then asks for any [`Confirmation`]s and calls [`crate::execute::execute`].

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::assert::{Matcher, Op};
use crate::config::{Environment, ProjectConfig, Redaction, parse_config, parse_environment};
use crate::diagnostic::{Diagnostic, Loc, codes, did_you_mean, spec};
use crate::http::HttpOptions;
use crate::lint::{
    LoadedCollection, display_path, lint_path, load_collection, resolve_project_dir,
};
use crate::model::{Body, Collection, Folder, Node, RequestItem};
use crate::positions::PositionIndex;
use crate::safety::{host_allowed, needs_confirmation};
use crate::vars::{Scope, references};

/// Default per-request timeout, in seconds.
pub const DEFAULT_TIMEOUT_SECS: u64 = 30;

/// Everything `apiproof run` was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOptions {
    /// `--env`; `None` uses `default_env` from `apiproof.json`.
    pub env: Option<String>,
    /// `--var name=value`, in command-line order (a later one wins).
    pub vars: Vec<(String, String)>,
    pub folders: Vec<String>,
    pub items: Vec<String>,
    pub bail: bool,
    pub allow_hosts: Vec<String>,
    /// `--yes`: confirm DELETE, PUT and PATCH to non-local hosts.
    pub yes: bool,
    pub insecure: bool,
    pub follow_redirects: bool,
    pub timeout_secs: u64,
    /// `--record`: save examples and `x-meta` into `collection.json`.
    pub record: bool,
}

impl Default for RunOptions {
    fn default() -> Self {
        RunOptions {
            env: None,
            vars: Vec::new(),
            folders: Vec::new(),
            items: Vec::new(),
            bail: false,
            allow_hosts: Vec::new(),
            yes: false,
            insecure: false,
            follow_redirects: false,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            record: false,
        }
    }
}

/// A DELETE, PUT or PATCH to a non-local host that needs a yes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirmation {
    pub item_path: String,
    pub method: String,
    pub url: String,
    /// Where the item is, for a diagnostic if the run isn't confirmed.
    pub loc: Loc,
}

/// A validated run, ready to execute.
#[derive(Debug, Clone)]
pub struct RunPlan {
    pub collection_name: String,
    pub env_name: String,
    /// `collection.json` as shown in diagnostics.
    pub collection_file: String,
    pub positions: PositionIndex,
    /// The selected request items, in document order.
    pub items: Vec<RequestItem>,
    pub scope: Scope,
    pub allowed_hosts: Vec<String>,
    pub options: RunOptions,
    /// Lint warnings, reported but never fatal.
    pub warnings: Vec<Diagnostic>,
    /// The project directory; the run log goes in its `runs/`.
    pub project_dir: PathBuf,
    pub collection_path: PathBuf,
    /// `collection.json` as loaded: the stored form that `--record` updates
    /// and saves back.
    pub tree: Value,
    /// The typed view of the whole collection, not just selected items.
    pub model: Collection,
    /// `redaction` from `apiproof.json`.
    pub redaction: Redaction,
}

impl RunPlan {
    /// Unsafe requests whose host is known before the run. Empty when
    /// `--yes` was given.
    pub fn confirmations(&self) -> Vec<Confirmation> {
        if self.options.yes {
            return Vec::new();
        }
        let mut found = Vec::new();
        for item in &self.items {
            let url = match static_url(item, &self.scope) {
                Some(url) => url,
                None => continue,
            };
            let host = url.host_str().unwrap_or_default();
            if needs_confirmation(&item.request.method, host) {
                found.push(Confirmation {
                    item_path: item.path.clone(),
                    method: item.request.method.clone(),
                    url: url.to_string(),
                    loc: item_loc(item).key("request").key("url"),
                });
            }
        }
        found
    }

    /// One `run.confirmation_required` diagnostic per unconfirmed request.
    pub fn confirmation_errors(&self, confirmations: &[Confirmation]) -> Vec<Diagnostic> {
        confirmations
            .iter()
            .map(|confirmation| self.locate(confirmation_error(confirmation)))
            .collect()
    }

    /// HTTP client settings from the options.
    pub fn http_options(&self) -> HttpOptions {
        HttpOptions {
            timeout: Duration::from_secs(self.options.timeout_secs),
            follow_redirects: self.options.follow_redirects,
            insecure: self.options.insecure,
        }
    }

    /// Sets the file, line and column of a diagnostic about the collection.
    pub fn locate(&self, diagnostic: Diagnostic) -> Diagnostic {
        locate_in(diagnostic, &self.collection_file, &self.positions)
    }
}

/// Points a diagnostic at `file`, with a position when the pointer is found.
fn locate_in(mut diagnostic: Diagnostic, file: &str, positions: &PositionIndex) -> Diagnostic {
    diagnostic.file = file.to_string();
    match positions.lookup(&diagnostic.pointer) {
        Some((line, column)) => diagnostic.position(line, column),
        None => diagnostic,
    }
}

fn confirmation_error(confirmation: &Confirmation) -> Diagnostic {
    Diagnostic::error(
        codes::RUN_CONFIRMATION_REQUIRED,
        format!(
            "{} {} changes data on a non-local host and wasn't confirmed",
            confirmation.method, confirmation.url
        ),
    )
    .at(&confirmation.loc)
    .expected("confirmation for DELETE, PUT and PATCH to non-local hosts")
    .found_str(&format!("{} {}", confirmation.method, confirmation.url))
    .hint("re-run with --yes if changing data on this host is intended")
    .spec(spec::RUNNING)
}

/// The location of a request item, with an empty field.
pub fn item_loc(item: &RequestItem) -> Loc {
    let pointer: String = item
        .index
        .iter()
        .map(|index| format!("/item/{index}"))
        .collect();
    Loc {
        item_path: item.path.clone(),
        item_index: item.index.clone(),
        field: String::new(),
        pointer,
    }
}

// ---------------------------------------------------------------------------
// loading
// ---------------------------------------------------------------------------

/// Loads, lints and preflights a project for running. On failure, returns
/// every problem found, in file then document order.
pub fn load_run(path: &Path, options: &RunOptions) -> Result<RunPlan, Vec<Diagnostic>> {
    if path.is_file() {
        return Err(vec![needs_project_error(path)]);
    }
    let dir = match resolve_project_dir(path) {
        Ok(dir) => dir,
        Err(diagnostic) => return Err(vec![*diagnostic]),
    };
    let lint = lint_path(&dir);
    if lint.has_errors() {
        return Err(lint.diagnostics);
    }
    let project = load_project(&dir, options)?;
    let selected = select_items(&project.collection, options, &project.collection_file)?;
    let plan = RunPlan {
        collection_name: project.collection.model.info.name.clone(),
        env_name: project.env_name,
        collection_file: project.collection_file,
        positions: project.positions,
        items: selected,
        scope: project.scope,
        allowed_hosts: allowed_hosts(&project.config, options),
        options: options.clone(),
        warnings: lint.diagnostics,
        collection_path: dir.join("collection.json"),
        project_dir: dir,
        tree: project.collection.value.clone(),
        model: project.collection.model.clone(),
        redaction: project.config.redaction.clone(),
    };
    let problems = preflight(&plan, &project.collection);
    if !problems.is_empty() {
        return Err(problems);
    }
    Ok(plan)
}

fn needs_project_error(path: &Path) -> Diagnostic {
    Diagnostic::error(
        codes::PROJECT_NOT_FOUND,
        format!(
            "{} is a file; `run` needs a project directory",
            display_path(path)
        ),
    )
    .file(display_path(path))
    .expected("a .apiproof directory, or a directory with apiproof.json and collection.json")
    .hint("pass the directory that holds collection.json, e.g. `apiproof run .apiproof`")
    .spec(spec::LAYOUT)
}

/// The loaded parts of a project that passed lint.
struct Project {
    config: ProjectConfig,
    collection: LoadedCollection,
    collection_file: String,
    positions: PositionIndex,
    env_name: String,
    scope: Scope,
}

fn load_project(dir: &Path, options: &RunOptions) -> Result<Project, Vec<Diagnostic>> {
    let config = read_config(&dir.join("apiproof.json"))?;
    let collection_path = dir.join("collection.json");
    let collection = match load_collection(&collection_path) {
        Ok(collection) => collection,
        Err(report) => return Err(report.diagnostics),
    };
    let text = read_text(&collection_path)?;
    let env_name = options
        .env
        .clone()
        .unwrap_or_else(|| config.default_env.clone());
    let (environment, secrets) = read_environment(dir, &env_name)?;
    let scope = build_scope(&collection, &environment, secrets.as_ref(), options);
    Ok(Project {
        config,
        collection,
        collection_file: display_path(&collection_path),
        positions: PositionIndex::build(&text),
        env_name,
        scope,
    })
}

fn read_text(path: &Path) -> Result<String, Vec<Diagnostic>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) => Err(vec![read_error(path, &error)]),
    }
}

fn read_error(path: &Path, error: &std::io::Error) -> Diagnostic {
    let file = display_path(path);
    Diagnostic::error(codes::FILE_READ, format!("can't read {file}: {error}"))
        .file(file)
        .hint("check that the file exists, is readable, and is UTF-8 text")
}

/// Parses a JSON file that lint already accepted.
fn read_json(path: &Path) -> Result<Value, Vec<Diagnostic>> {
    let text = read_text(path)?;
    match crate::json::parse(&text) {
        Ok(value) => Ok(value),
        Err(error) => Err(vec![
            Diagnostic::error(
                codes::JSON_SYNTAX,
                format!("invalid JSON: {}", error.message),
            )
            .file(display_path(path))
            .position(error.line, error.column)
            .spec(spec::LINT),
        ]),
    }
}

pub(crate) fn read_config(path: &Path) -> Result<ProjectConfig, Vec<Diagnostic>> {
    let (config, diagnostics) = parse_config(&read_json(path)?);
    match config {
        Some(config) => Ok(config),
        None => Err(diagnostics),
    }
}

/// Reads `environments/<name>.json` and, if present, its secrets file.
fn read_environment(
    dir: &Path,
    name: &str,
) -> Result<(Environment, Option<Environment>), Vec<Diagnostic>> {
    let env_dir = dir.join("environments");
    let env_path = env_dir.join(format!("{name}.json"));
    if !env_path.is_file() {
        return Err(vec![env_not_found_error(name, &env_dir)]);
    }
    let environment = parse_env_file(&env_path, false)?;
    let secrets_path = env_dir.join(format!("{name}.secrets.json"));
    let secrets = if secrets_path.is_file() {
        Some(parse_env_file(&secrets_path, true)?)
    } else {
        None
    };
    Ok((environment, secrets))
}

pub(crate) fn parse_env_file(
    path: &Path,
    is_secrets_file: bool,
) -> Result<Environment, Vec<Diagnostic>> {
    let (environment, diagnostics) = parse_environment(&read_json(path)?, is_secrets_file);
    match environment {
        Some(environment) => Ok(environment),
        None => Err(diagnostics),
    }
}

fn env_not_found_error(name: &str, env_dir: &Path) -> Diagnostic {
    let available = environment_names(env_dir);
    let candidates: Vec<&str> = available.iter().map(String::as_str).collect();
    let hint = match did_you_mean(name, &candidates) {
        Some(suggestion) => format!("did you mean `--env {suggestion}`?"),
        None if available.is_empty() => {
            format!(
                "create {}/{name}.json, or run `apiproof init`",
                display_path(env_dir)
            )
        }
        None => format!("available environments: {}", available.join(", ")),
    };
    Diagnostic::error(
        codes::ENV_NOT_FOUND,
        format!("there is no environment named {name:?}"),
    )
    .file(display_path(&env_dir.join(format!("{name}.json"))))
    .expected(format!("{}/{name}.json", display_path(env_dir)))
    .found_str(name)
    .hint(hint)
    .spec(spec::ENVIRONMENTS)
}

/// Environment names in `env_dir` (files ending in `.json` but not
/// `.secrets.json`), sorted.
pub(crate) fn environment_names(env_dir: &Path) -> Vec<String> {
    let entries = match std::fs::read_dir(env_dir) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if file_name.ends_with(".secrets.json") {
            continue;
        }
        if let Some(name) = file_name.strip_suffix(".json") {
            names.push(name.to_string());
        }
    }
    names.sort();
    names
}

/// The five precedence layers of SPEC §8 (captures start empty).
fn build_scope(
    collection: &LoadedCollection,
    environment: &Environment,
    secrets: Option<&Environment>,
    options: &RunOptions,
) -> Scope {
    let mut scope = Scope::default();
    for variable in &collection.model.variables {
        if !variable.disabled {
            scope.set_collection(&variable.key, &variable.value);
        }
    }
    for value in environment.values.iter().filter(|value| value.enabled) {
        scope.set_environment(&value.key, &value.value);
    }
    if let Some(secrets) = secrets {
        for value in secrets.values.iter().filter(|value| value.enabled) {
            scope.set_secret(&value.key, &value.value);
        }
    }
    for (name, value) in &options.vars {
        scope.set_cli(name, value);
    }
    scope
}

fn allowed_hosts(config: &ProjectConfig, options: &RunOptions) -> Vec<String> {
    let mut hosts = config.allowed_hosts.clone();
    hosts.extend(options.allow_hosts.iter().cloned());
    hosts
}

// ---------------------------------------------------------------------------
// --folder and --item
// ---------------------------------------------------------------------------

/// The request items to run, in document order. With no filters, all of
/// them; otherwise the union of every `--folder` and `--item` match.
fn select_items(
    collection: &LoadedCollection,
    options: &RunOptions,
    file: &str,
) -> Result<Vec<RequestItem>, Vec<Diagnostic>> {
    let all = collection.model.requests();
    if options.folders.is_empty() && options.items.is_empty() {
        return Ok(all.into_iter().cloned().collect());
    }
    let folders = collect_folders(&collection.model.items);
    let mut problems = Vec::new();
    let mut selected_paths: Vec<Vec<usize>> = Vec::new();
    for wanted in &options.folders {
        let matched = matching_folder_items(&folders, wanted);
        if matched.is_empty() && !matching_items(&all, wanted).is_empty() {
            problems.push(folder_is_an_item_error(wanted, file));
        } else if matched.is_empty() {
            problems.push(filter_error(
                "--folder",
                wanted,
                &folder_names(&folders),
                file,
            ));
        }
        selected_paths.extend(matched);
    }
    for wanted in &options.items {
        let matched = matching_items(&all, wanted);
        if matched.is_empty() {
            problems.push(filter_error("--item", wanted, &item_names(&all), file));
        }
        selected_paths.extend(matched);
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    let mut selected = Vec::new();
    for item in all {
        if selected_paths.contains(&item.index) {
            selected.push(item.clone());
        }
    }
    Ok(selected)
}

/// Every folder in the tree, parents before children.
fn collect_folders(nodes: &[Node]) -> Vec<&Folder> {
    let mut folders = Vec::new();
    for node in nodes {
        if let Node::Folder(folder) = node {
            folders.push(folder);
            folders.extend(collect_folders(&folder.items));
        }
    }
    folders
}

/// Index paths of the requests inside every folder whose path or name is
/// `wanted`.
fn matching_folder_items(folders: &[&Folder], wanted: &str) -> Vec<Vec<usize>> {
    let mut paths = Vec::new();
    for folder in folders {
        if folder.path == wanted || folder.name == wanted {
            paths.extend(request_indexes(&folder.items));
        }
    }
    paths
}

fn request_indexes(nodes: &[Node]) -> Vec<Vec<usize>> {
    let mut paths = Vec::new();
    for node in nodes {
        match node {
            Node::Folder(folder) => paths.extend(request_indexes(&folder.items)),
            Node::Request(item) => paths.push(item.index.clone()),
        }
    }
    paths
}

fn matching_items(items: &[&RequestItem], wanted: &str) -> Vec<Vec<usize>> {
    let mut indexes = Vec::new();
    for item in items {
        if item.path == wanted || item.name == wanted {
            indexes.push(item.index.clone());
        }
    }
    indexes
}

fn folder_names(folders: &[&Folder]) -> Vec<String> {
    folders.iter().map(|folder| folder.path.clone()).collect()
}

fn item_names(items: &[&RequestItem]) -> Vec<String> {
    items.iter().map(|item| item.path.clone()).collect()
}

fn folder_is_an_item_error(wanted: &str, file: &str) -> Diagnostic {
    filter_error("--folder", wanted, &[], file).hint(format!(
        "{wanted:?} is a request item, not a folder; use --item {wanted:?}"
    ))
}

fn filter_error(option: &str, wanted: &str, candidates: &[String], file: &str) -> Diagnostic {
    let names: Vec<&str> = candidates.iter().map(String::as_str).collect();
    let hint = match did_you_mean(wanted, &names) {
        Some(suggestion) => format!("did you mean `{option} {suggestion:?}`?"),
        None if names.is_empty() => format!("the collection has nothing to match {option}"),
        None => format!("choose one of: {}", names.join(", ")),
    };
    Diagnostic::error(
        codes::RUN_FILTER_NO_MATCH,
        format!("{option} {wanted:?} matches nothing in the collection"),
    )
    .file(file)
    .expected("a full path such as `Users/Admin`, or a name")
    .found_str(wanted)
    .hint(hint)
    .spec(spec::RUNNING)
}

// ---------------------------------------------------------------------------
// preflight
// ---------------------------------------------------------------------------

/// Everything that can be checked before sending: variables that resolve
/// nowhere, and hosts that aren't allowed or URLs that are invalid when
/// they don't depend on a capture.
fn preflight(plan: &RunPlan, collection: &LoadedCollection) -> Vec<Diagnostic> {
    let all = collection.model.requests();
    let mut problems = check_variables(plan, &all);
    problems.extend(check_static_urls(plan));
    problems.sort_by(|a, b| a.item_index.cmp(&b.item_index));
    problems
        .into_iter()
        .map(|problem| plan.locate(problem))
        .collect()
}

/// Every templated string of an item, with where it is: the URL, enabled
/// header keys and values, the raw body, enabled urlencoded keys and
/// values, and the matcher strings of `x-assert` (§3.3).
pub fn templated_fields(item: &RequestItem) -> Vec<(Loc, String)> {
    let mut fields = request_fields(item);
    fields.extend(assert_fields(item));
    fields
}

/// The templated strings that make up the request itself.
pub fn request_fields(item: &RequestItem) -> Vec<(Loc, String)> {
    let request_loc = item_loc(item).key("request");
    let mut fields = vec![(request_loc.key("url"), item.request.url.raw.clone())];
    for (index, header) in item.request.headers.iter().enumerate() {
        if header.disabled {
            continue;
        }
        let header_loc = request_loc.key("header").index(index);
        fields.push((header_loc.key("key"), header.key.clone()));
        fields.push((header_loc.key("value"), header.value.clone()));
    }
    let body_loc = request_loc.key("body");
    match &item.request.body {
        Some(Body::Raw { raw, .. }) => fields.push((body_loc.key("raw"), raw.clone())),
        Some(Body::UrlEncoded(entries)) => {
            for (index, entry) in entries.iter().enumerate() {
                if entry.disabled {
                    continue;
                }
                let entry_loc = body_loc.key("urlencoded").index(index);
                fields.push((entry_loc.key("key"), entry.key.clone()));
                fields.push((entry_loc.key("value"), entry.value.clone()));
            }
        }
        Some(Body::Unsupported { .. }) | None => {}
    }
    fields
}

fn assert_fields(item: &RequestItem) -> Vec<(Loc, String)> {
    let assert = match &item.x_assert {
        Some(assert) => assert,
        None => return Vec::new(),
    };
    let assert_loc = item_loc(item).key("x-assert");
    let mut fields = Vec::new();
    for (name, matcher) in &assert.headers {
        let loc = assert_loc.key("headers").key(name);
        for text in matcher_strings(matcher) {
            fields.push((loc.clone(), text));
        }
    }
    for (path, matcher) in &assert.body {
        let loc = assert_loc.key("body").key(&path.source);
        for text in matcher_strings(matcher) {
            fields.push((loc.clone(), text));
        }
    }
    fields
}

/// The strings that go through templating in a matcher (§3.3).
fn matcher_strings(matcher: &Matcher) -> Vec<String> {
    let mut strings = Vec::new();
    match matcher {
        Matcher::Literal(value) => collect_strings(value, &mut strings),
        Matcher::Ops(ops) => {
            for op in ops {
                match op {
                    Op::Equals(value) | Op::Contains(value) => collect_strings(value, &mut strings),
                    Op::OneOf(choices) => choices
                        .iter()
                        .for_each(|choice| collect_strings(choice, &mut strings)),
                    _ => {}
                }
            }
        }
    }
    strings
}

fn collect_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(elements) => elements
            .iter()
            .for_each(|element| collect_strings(element, out)),
        Value::Object(fields) => fields
            .values()
            .for_each(|field| collect_strings(field, out)),
        _ => {}
    }
}

/// A `{{name}}` must be defined before the run, or captured by an earlier
/// selected item.
fn check_variables(plan: &RunPlan, all: &[&RequestItem]) -> Vec<Diagnostic> {
    let mut problems = Vec::new();
    let mut captured_so_far: Vec<String> = Vec::new();
    for item in &plan.items {
        let mut reported: Vec<(String, String)> = Vec::new();
        for (loc, text) in templated_fields(item) {
            for reference in references(&text) {
                let name = reference.name;
                let known = !name.starts_with('$')
                    && (plan.scope.is_defined_before_run(&name) || captured_so_far.contains(&name));
                let key = (loc.field.clone(), name.clone());
                if known || reported.contains(&key) {
                    continue;
                }
                let hint = unresolved_hint(&name, item, plan, all);
                problems.push(unresolved_error(&name, &loc, &hint));
                reported.push(key);
            }
        }
        captured_so_far.extend(capture_names(item));
    }
    problems
}

fn capture_names(item: &RequestItem) -> Vec<String> {
    match &item.x_assert {
        Some(assert) => assert
            .capture
            .iter()
            .map(|capture| capture.name.clone())
            .collect(),
        None => Vec::new(),
    }
}

/// Says which item captures the variable, if one does, and how to fix it.
fn unresolved_hint(name: &str, item: &RequestItem, plan: &RunPlan, all: &[&RequestItem]) -> String {
    if name.starts_with('$') {
        return "Postman dynamic variables aren't supported; define the value with --var or in the environment"
            .to_string();
    }
    let capturer = all.iter().find(|candidate| {
        capture_names(candidate)
            .iter()
            .any(|captured| captured == name)
    });
    let capturer = match capturer {
        Some(capturer) => capturer,
        None => {
            return format!(
                "define it in environments/{}.json, add it to the collection's `variable` list, or pass --var {name}=VALUE",
                plan.env_name
            );
        }
    };
    let selected = plan
        .items
        .iter()
        .any(|selected| selected.index == capturer.index);
    if !selected {
        return format!(
            "\"{}\" captures it but isn't selected; add --item {:?}",
            capturer.path, capturer.path
        );
    }
    if capturer.index == item.index {
        return "this item captures it itself, so it isn't set until after the request".to_string();
    }
    if capturer.index > item.index {
        return format!(
            "\"{}\" captures it, but runs after this item; move it earlier",
            capturer.path
        );
    }
    format!("\"{}\" captures it", capturer.path)
}

fn unresolved_error(name: &str, loc: &Loc, hint: &str) -> Diagnostic {
    Diagnostic::error(
        codes::VARIABLE_UNRESOLVED,
        format!("unresolved variable {{{{{name}}}}} in {}", loc.field),
    )
    .at(loc)
    .expected("a variable from --var, an earlier capture, the environment or the collection")
    .found_str(&format!("{{{{{name}}}}}"))
    .hint(hint)
    .spec(spec::VARIABLES)
}

/// URLs that resolve without captures must be valid and on an allowed host.
fn check_static_urls(plan: &RunPlan) -> Vec<Diagnostic> {
    let mut problems = Vec::new();
    for item in &plan.items {
        let raw = match plan.scope.resolve(&item.request.url.raw) {
            Ok(raw) => raw,
            Err(_) => continue,
        };
        let loc = item_loc(item).key("request").key("url");
        match parse_url(&raw) {
            Ok(url) => {
                let host = url.host_str().unwrap_or_default().to_string();
                if !host_allowed(&host, &plan.allowed_hosts) {
                    problems.push(host_not_allowed_error(&host, &loc));
                }
            }
            Err(reason) => problems.push(url_invalid_error(&raw, &reason, &loc)),
        }
    }
    problems
}

/// The item's URL if it resolves before the run, and is valid.
fn static_url(item: &RequestItem, scope: &Scope) -> Option<reqwest::Url> {
    let raw = scope.resolve(&item.request.url.raw).ok()?;
    parse_url(&raw).ok()
}

/// An absolute `http` or `https` URL with a host.
pub fn parse_url(raw: &str) -> Result<reqwest::Url, String> {
    let url = match reqwest::Url::parse(raw.trim()) {
        Ok(url) => url,
        Err(error) => return Err(error.to_string()),
    };
    match url.scheme() {
        "http" | "https" => {}
        other => return Err(format!("unsupported scheme `{other}`")),
    }
    if url.host_str().is_none() {
        return Err("no host".to_string());
    }
    Ok(url)
}

pub(crate) fn host_not_allowed_error(host: &str, loc: &Loc) -> Diagnostic {
    Diagnostic::error(
        codes::RUN_HOST_NOT_ALLOWED,
        format!("host {host:?} isn't in allowed_hosts, so nothing is sent to it"),
    )
    .at(loc)
    .expected("a host listed in apiproof.json `allowed_hosts` or passed with --allow-host")
    .found_str(host)
    .hint(format!(
        "if this host is safe to test, add \"{host}\" to allowed_hosts in apiproof.json, or pass --allow-host {host}"
    ))
    .spec(spec::CONFIG)
}

pub(crate) fn url_invalid_error(raw: &str, reason: &str, loc: &Loc) -> Diagnostic {
    Diagnostic::error(
        codes::RUN_URL_INVALID,
        format!("the URL isn't valid: {reason}"),
    )
    .at(loc)
    .expected("an absolute http:// or https:// URL")
    .found_str(raw)
    .hint("start the URL with a variable such as {{base_url}} that holds http://host:port")
    .spec(spec::RUNNING)
}
