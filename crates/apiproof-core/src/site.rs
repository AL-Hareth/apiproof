//! The data behind the docs viewer (docs/SPEC.md §15): one JSON document,
//! `site.json`, built from a project and ready to render. `apiproof serve`
//! rebuilds it on every request; `apiproof build` inlines it into a static
//! page.
//!
//! All the logic lives here so it is tested in Rust; the browser only
//! renders. Secrets files are never read: environments contribute only
//! their committed values, so a secret shows as `{{password}}`.

pub mod curl;
pub mod describe;
pub mod markdown;

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::config::Environment;
use crate::diagnostic::{Diagnostic, codes, spec};
use crate::inventory::{Endpoint, Source, match_endpoint};
use crate::lint::{
    LoadedCollection, display_path, load_inventory, load_project_without_secrets,
    resolve_project_dir,
};
use crate::model::{Body, Node, RequestItem, SavedResponse};
use crate::runlog::{LoggedDurations, newest_durations, newest_log};
use crate::runner::{environment_names, parse_env_file, read_config};
use crate::vars::Scope;

use describe::{Sentence, describe_captures, describe_checks};

/// A built site: the data to render, plus warnings for the CLI to print.
#[derive(Debug, Clone)]
pub struct Site {
    pub data: SiteData,
    pub warnings: Vec<Diagnostic>,
    pub project_dir: PathBuf,
}

/// `site.json` (SPEC §15.3). Field order is output order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SiteData {
    /// `apiproof <version>`.
    pub generator: String,
    /// The project name from `apiproof.json`.
    pub project: String,
    pub collection: CollectionInfo,
    /// Environment names, sorted.
    pub environments: Vec<String>,
    pub default_env: String,
    /// The root `x-meta` of the latest recording.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<Summary>,
    /// The run log that item durations come from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub durations_from: Option<String>,
    pub tree: Vec<TreeNode>,
    pub items: Vec<SiteItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CollectionInfo {
    pub name: String,
    pub description_html: String,
}

/// The root `x-meta` (SPEC §4.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub env: Option<String>,
    pub passed: Option<u64>,
    pub failed: Option<u64>,
}

/// A folder or request in the sidebar tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TreeNode {
    /// `folder` or `request`.
    pub kind: &'static str,
    pub name: String,
    /// The index path joined by dots, e.g. `1.0`.
    pub index: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<TreeNode>,
}

/// Everything the endpoint page shows for one request item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SiteItem {
    pub index: String,
    pub path: String,
    pub name: String,
    pub method: String,
    /// The stored URL, still templated.
    pub url: String,
    pub description_html: String,
    pub request: SiteRequest,
    pub examples: Vec<SiteExample>,
    /// What the item checks, as HTML sentences.
    pub checks_html: Vec<String>,
    /// What the item saves for later requests, as HTML sentences.
    pub captures_html: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<ItemMeta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    /// curl commands by environment name; `""` is the command as written.
    pub curl: BTreeMap<String, String>,
    /// Lower-case text the search box matches against.
    pub search: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SiteRequest {
    pub headers: Vec<Pair>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<SiteBody>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pair {
    pub key: String,
    pub value: String,
}

/// A request body as written. `language` is the raw body's language, or
/// `urlencoded`, `formdata`, `file` or `graphql`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SiteBody {
    pub language: String,
    pub text: String,
}

/// A saved response example.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SiteExample {
    pub name: String,
    pub code: Option<u16>,
    pub status: Option<String>,
    pub headers: Vec<Pair>,
    pub body: Option<String>,
    pub language: Option<String>,
}

/// An item's `x-meta` (SPEC §4.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ItemMeta {
    pub result: Option<String>,
    pub last_verified: Option<String>,
}

/// What every item needs while the site is built.
struct Context {
    /// `(environment name, scope)`, with `""` (no substitution) first.
    scopes: Vec<(String, Scope)>,
    endpoints: Vec<Endpoint>,
    durations: Option<LoggedDurations>,
}

// ---------------------------------------------------------------------------
// building
// ---------------------------------------------------------------------------

/// Builds the site for a project. Lint errors (and an unreadable
/// `apiproof.json` or environment) come back as diagnostics; nothing is
/// built then. The project is linted without its secrets files, and
/// `collection.json` is parsed once.
pub fn build_site(path: &Path) -> Result<Site, Vec<Diagnostic>> {
    if path.is_file() {
        return Err(vec![needs_project_error(path)]);
    }
    let project_dir = match resolve_project_dir(path) {
        Ok(dir) => dir,
        Err(diagnostic) => return Err(vec![*diagnostic]),
    };
    let collection = match load_project_without_secrets(&project_dir) {
        Ok(collection) => collection,
        Err(report) => return Err(report.diagnostics),
    };
    let config = read_config(&project_dir.join("apiproof.json"))?;
    let environments = read_environments(&project_dir)?;
    let endpoints = read_endpoints(&project_dir)?;
    let context = Context {
        scopes: scopes(&collection, &environments),
        endpoints,
        durations: newest_durations(&project_dir),
    };
    let data = site_data(
        &config.name,
        &config.default_env,
        &collection,
        &environments,
        &context,
    );
    Ok(Site {
        data,
        warnings: collection.warnings,
        project_dir,
    })
}

/// The endpoints in `inventory.json`, or none without one. The project has
/// already linted clean, so its warnings were reported with the lint.
fn read_endpoints(project_dir: &Path) -> Result<Vec<Endpoint>, Vec<Diagnostic>> {
    match load_inventory(project_dir) {
        Ok(Some(loaded)) => Ok(loaded.inventory.endpoints),
        Ok(None) => Ok(Vec::new()),
        Err(report) => Err(report.diagnostics),
    }
}

/// Puts the parts together.
fn site_data(
    project: &str,
    default_env: &str,
    collection: &LoadedCollection,
    environments: &[(String, Environment)],
    context: &Context,
) -> SiteData {
    let model = &collection.model;
    let mut items = Vec::new();
    let tree = tree_nodes(&model.items, &collection.value, context, &mut items);
    SiteData {
        generator: format!("apiproof {}", crate::VERSION),
        project: project.to_string(),
        collection: CollectionInfo {
            name: model.info.name.clone(),
            description_html: description_html(model.info.description.as_deref()),
        },
        environments: environments.iter().map(|(name, _)| name.clone()).collect(),
        default_env: default_env.to_string(),
        summary: summary(&collection.value),
        durations_from: context
            .durations
            .as_ref()
            .map(|durations| durations.log.clone()),
        tree,
        items,
    }
}

/// Every committed environment file, by name. Secrets files are skipped.
fn read_environments(project_dir: &Path) -> Result<Vec<(String, Environment)>, Vec<Diagnostic>> {
    let env_dir = project_dir.join("environments");
    let mut environments = Vec::new();
    for name in environment_names(&env_dir) {
        let environment = parse_env_file(&env_dir.join(format!("{name}.json")), false)?;
        environments.push((name, environment));
    }
    Ok(environments)
}

/// One scope per environment, holding the collection variables and the
/// environment's committed values. `"type": "secret"` values are left out
/// even if a committed file has one.
fn scopes(
    collection: &LoadedCollection,
    environments: &[(String, Environment)],
) -> Vec<(String, Scope)> {
    let mut scopes = vec![(String::new(), Scope::default())];
    for (name, environment) in environments {
        let mut scope = Scope::default();
        for variable in &collection.model.variables {
            if !variable.disabled {
                scope.set_collection(&variable.key, &variable.value);
            }
        }
        for value in &environment.values {
            let is_secret = value.kind.as_deref() == Some("secret");
            if value.enabled && !is_secret {
                scope.set_environment(&value.key, &value.value);
            }
        }
        scopes.push((name.clone(), scope));
    }
    scopes
}

/// The sidebar tree for `nodes`, adding a [`SiteItem`] to `items` for each
/// request, in document order.
fn tree_nodes(
    nodes: &[Node],
    tree: &Value,
    context: &Context,
    items: &mut Vec<SiteItem>,
) -> Vec<TreeNode> {
    let mut built = Vec::new();
    for node in nodes {
        match node {
            Node::Folder(folder) => built.push(TreeNode {
                kind: "folder",
                name: folder.name.clone(),
                index: index_text(&folder.index),
                method: None,
                children: tree_nodes(&folder.items, tree, context, items),
            }),
            Node::Request(item) => {
                built.push(TreeNode {
                    kind: "request",
                    name: item.name.clone(),
                    index: index_text(&item.index),
                    method: Some(item.request.method.clone()),
                    children: Vec::new(),
                });
                items.push(site_item(item, item_value(tree, &item.index), context));
            }
        }
    }
    built
}

/// The endpoint page data for one request item. `stored` is the item's
/// JSON object, for `x-meta`.
fn site_item(item: &RequestItem, stored: Option<&Value>, context: &Context) -> SiteItem {
    let description = item
        .description
        .as_deref()
        .or(item.request.description.as_deref());
    let (checks, captures) = match &item.x_assert {
        Some(assert) => (describe_checks(assert), describe_captures(assert)),
        None => (Vec::new(), Vec::new()),
    };
    let source = match_endpoint(
        &context.endpoints,
        &item.request.method,
        &item.request.url.raw,
    );
    let duration = match &context.durations {
        Some(durations) => durations.get(&item.index),
        None => None,
    };
    SiteItem {
        index: index_text(&item.index),
        path: item.path.clone(),
        name: item.name.clone(),
        method: item.request.method.clone(),
        url: item.request.url.raw.clone(),
        description_html: description_html(description),
        request: site_request(item),
        examples: site_examples(&item.responses),
        checks_html: sentences_html(&checks),
        captures_html: sentences_html(&captures),
        meta: item_meta(stored),
        duration_ms: duration,
        source: source.map(|endpoint| endpoint.source.clone()),
        curl: curl_commands(item, &context.scopes),
        search: search_text(item, description),
    }
}

/// Enabled headers and the body, as written.
fn site_request(item: &RequestItem) -> SiteRequest {
    let mut headers = Vec::new();
    for header in &item.request.headers {
        if !header.disabled {
            headers.push(pair(&header.key, &header.value));
        }
    }
    SiteRequest {
        headers,
        body: item.request.body.as_ref().map(site_body),
    }
}

/// A body as text: raw as written, urlencoded fields one `key=value` per
/// line, and only the mode for bodies apiproof can't send.
fn site_body(body: &Body) -> SiteBody {
    match body {
        Body::Raw { raw, language } => SiteBody {
            language: language.clone().unwrap_or_else(|| "text".to_string()),
            text: raw.clone(),
        },
        Body::UrlEncoded(fields) => {
            let mut lines = Vec::new();
            for field in fields {
                if !field.disabled {
                    lines.push(format!("{}={}", field.key, field.value));
                }
            }
            SiteBody {
                language: "urlencoded".to_string(),
                text: lines.join("\n"),
            }
        }
        Body::Unsupported { mode } => SiteBody {
            language: mode.clone(),
            text: String::new(),
        },
    }
}

/// Saved examples sorted by status code (stable; examples without a code
/// last). JSON bodies are pretty-printed.
fn site_examples(responses: &[SavedResponse]) -> Vec<SiteExample> {
    let mut examples: Vec<SiteExample> = responses.iter().map(site_example).collect();
    examples.sort_by_key(|example| example.code.unwrap_or(u16::MAX));
    examples
}

fn site_example(response: &SavedResponse) -> SiteExample {
    let mut headers = Vec::new();
    for header in &response.headers {
        if !header.disabled {
            headers.push(pair(&header.key, &header.value));
        }
    }
    let is_json = response.language.as_deref() == Some("json");
    let body = match &response.body {
        Some(body) if is_json => Some(pretty_json(body)),
        other => other.clone(),
    };
    SiteExample {
        name: example_name(response),
        code: response.code,
        status: response.status.clone(),
        headers,
        body,
        language: response.language.clone(),
    }
}

/// The example's name, or `"<code> <status>"` when it has none.
fn example_name(response: &SavedResponse) -> String {
    if let Some(name) = &response.name {
        return name.clone();
    }
    let code = response
        .code
        .map(|code| code.to_string())
        .unwrap_or_default();
    let status = response.status.clone().unwrap_or_default();
    format!("{code} {status}").trim().to_string()
}

/// JSON text re-indented in canonical form, or the text as-is if it
/// doesn't parse.
fn pretty_json(text: &str) -> String {
    match crate::json::parse(text) {
        Ok(value) => crate::json::to_canonical_string(&value)
            .trim_end()
            .to_string(),
        Err(_) => text.to_string(),
    }
}

/// The item's `x-meta`, if it has one.
fn item_meta(stored: Option<&Value>) -> Option<ItemMeta> {
    let meta = stored?.get("x-meta")?;
    Some(ItemMeta {
        result: string_at(meta, "result"),
        last_verified: string_at(meta, "last_verified"),
    })
}

/// The collection root's `x-meta`, if it has one.
fn summary(tree: &Value) -> Option<Summary> {
    let meta = tree.get("x-meta")?;
    Some(Summary {
        env: string_at(meta, "env"),
        passed: meta.get("passed").and_then(Value::as_u64),
        failed: meta.get("failed").and_then(Value::as_u64),
    })
}

/// One curl command per environment, plus `""` with nothing filled in.
fn curl_commands(item: &RequestItem, scopes: &[(String, Scope)]) -> BTreeMap<String, String> {
    let mut commands = BTreeMap::new();
    for (name, scope) in scopes {
        commands.insert(name.clone(), curl::curl_command(item, scope));
    }
    commands
}

/// Name, path, method, URL and description, lower-cased, for search.
fn search_text(item: &RequestItem, description: Option<&str>) -> String {
    let text = format!(
        "{} {} {} {}",
        item.request.method,
        item.path,
        item.request.url.raw,
        description.unwrap_or("")
    );
    text.to_lowercase()
}

fn description_html(description: Option<&str>) -> String {
    match description {
        Some(text) => markdown::render(text),
        None => String::new(),
    }
}

fn sentences_html(sentences: &[Sentence]) -> Vec<String> {
    sentences.iter().map(Sentence::to_html).collect()
}

fn pair(key: &str, value: &str) -> Pair {
    Pair {
        key: key.to_string(),
        value: value.to_string(),
    }
}

/// `[1, 0]` → `"1.0"`.
fn index_text(index: &[usize]) -> String {
    let parts: Vec<String> = index.iter().map(usize::to_string).collect();
    parts.join(".")
}

/// The item object at an index path through the nested `item` arrays.
fn item_value<'a>(tree: &'a Value, index: &[usize]) -> Option<&'a Value> {
    let mut current = tree;
    for position in index {
        current = current.get("item")?.get(*position)?;
    }
    Some(current)
}

fn string_at(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(String::from)
}

fn needs_project_error(path: &Path) -> Diagnostic {
    Diagnostic::error(
        codes::PROJECT_NOT_FOUND,
        format!(
            "{} is a file; the viewer needs a project directory",
            display_path(path)
        ),
    )
    .file(display_path(path))
    .expected("a .apiproof directory, or a directory with apiproof.json and collection.json")
    .hint("pass the directory that holds collection.json, e.g. `apiproof serve .apiproof`")
    .spec(spec::VIEWER)
}

// ---------------------------------------------------------------------------
// live reload
// ---------------------------------------------------------------------------

/// A short text that changes whenever a file the site is built from
/// changes: `apiproof.json`, `collection.json`, `inventory.json`, the
/// committed environments and the newest run log. `serve` hands it to the
/// browser, which polls it.
pub fn site_revision(project_dir: &Path) -> String {
    let mut files = vec![
        project_dir.join("apiproof.json"),
        project_dir.join("collection.json"),
        project_dir.join("inventory.json"),
    ];
    let env_dir = project_dir.join("environments");
    for name in environment_names(&env_dir) {
        files.push(env_dir.join(format!("{name}.json")));
    }
    if let Some(log) = newest_log(project_dir) {
        files.push(log);
    }
    let mut hasher = DefaultHasher::new();
    for file in &files {
        file.hash(&mut hasher);
        file_stamp(file).hash(&mut hasher);
    }
    format!("{:016x}", hasher.finish())
}

/// Size and modification time of a file, or `None` if it doesn't exist.
fn file_stamp(path: &Path) -> Option<(u64, std::time::SystemTime)> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_paths_join_with_dots() {
        assert_eq!(index_text(&[1, 0, 3]), "1.0.3");
        assert_eq!(index_text(&[]), "");
    }

    #[test]
    fn example_names_fall_back_to_code_and_status() {
        let response = SavedResponse {
            name: None,
            code: Some(404),
            status: Some("Not Found".into()),
            headers: Vec::new(),
            body: None,
            language: None,
        };
        assert_eq!(example_name(&response), "404 Not Found");
    }

    #[test]
    fn json_bodies_are_pretty_printed_text_is_not() {
        assert_eq!(
            pretty_json(r#"{"a":[1,2]}"#),
            "{\n  \"a\": [\n    1,\n    2\n  ]\n}"
        );
        assert_eq!(pretty_json("not json"), "not json");
    }
}
