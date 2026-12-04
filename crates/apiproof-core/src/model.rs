//! The typed view of a collection (docs/SPEC.md §2).
//!
//! The stored form of a collection is the loaded `serde_json::Value` tree;
//! saving writes that tree back, so nothing is ever reordered or lost. This
//! module parses a read-only typed model from the tree for lint and the
//! runner. Every node remembers its index path into the tree, so later phases
//! can write results back in place.

use serde_json::{Map, Value};

use crate::assert::{Assert, error_count, is_header_name, parse_assert, parse_path_at};
use crate::diagnostic::{Diagnostic, Loc, codes, did_you_mean, spec};
use crate::json::type_name;
use crate::jsonpath::JsonPath;

#[derive(Debug, Clone, PartialEq)]
pub struct Collection {
    pub info: Info,
    pub items: Vec<Node>,
    pub variables: Vec<Variable>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    pub name: String,
    pub description: Option<String>,
    pub schema: Option<String>,
    pub postman_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Folder(Folder),
    Request(Box<RequestItem>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Folder {
    pub name: String,
    pub description: Option<String>,
    pub items: Vec<Node>,
    /// Folder and item names joined by `/`.
    pub path: String,
    /// Index path through the nested `item` arrays.
    pub index: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RequestItem {
    pub name: String,
    pub description: Option<String>,
    pub request: Request,
    pub responses: Vec<SavedResponse>,
    pub x_assert: Option<Assert>,
    pub x_volatile: Vec<Volatile>,
    pub path: String,
    pub index: Vec<usize>,
}

/// One `x-volatile` entry (SPEC §4.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Volatile {
    /// A JSONPath into the response body.
    Body(JsonPath),
    /// `header:<Name>`: a response header, matched case-insensitively.
    Header(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// Upper-case; `GET` when absent.
    pub method: String,
    pub url: Url,
    pub headers: Vec<KeyValue>,
    pub body: Option<Body>,
    pub description: Option<String>,
}

/// `raw` is what gets sent; the parts are kept for path variables and docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub raw: String,
    pub query: Vec<KeyValue>,
    pub variables: Vec<KeyValue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyValue {
    pub key: String,
    pub value: String,
    pub disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    Raw {
        raw: String,
        language: Option<String>,
    },
    UrlEncoded(Vec<KeyValue>),
    /// `formdata`, `file`, `graphql`: kept, but the item can't be run.
    Unsupported {
        mode: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    pub key: String,
    /// Strings as-is; other JSON values as compact JSON text.
    pub value: String,
    pub disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedResponse {
    pub name: Option<String>,
    pub code: Option<u16>,
    pub status: Option<String>,
    pub headers: Vec<KeyValue>,
    pub body: Option<String>,
    /// `_postman_previewlanguage`, such as `json` or `html`.
    pub language: Option<String>,
}

impl Collection {
    /// Every request item, in document order.
    pub fn requests(&self) -> Vec<&RequestItem> {
        fn collect<'a>(nodes: &'a [Node], requests: &mut Vec<&'a RequestItem>) {
            for node in nodes {
                match node {
                    Node::Folder(folder) => collect(&folder.items, requests),
                    Node::Request(request) => requests.push(request),
                }
            }
        }
        let mut requests = Vec::new();
        collect(&self.items, &mut requests);
        requests
    }
}

const BODY_MODES: &[&str] = &["raw", "urlencoded", "formdata", "file", "graphql"];

const INFO_EXAMPLE: &str = r#""info": {"name": "My API", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"}"#;

// ---------------------------------------------------------------------------
// collection and info
// ---------------------------------------------------------------------------

/// Parses the typed model. Returns `None` if any diagnostic is an error.
pub fn parse_collection(root: &Value) -> (Option<Collection>, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let root_loc = Loc::default();

    let fields = match root.as_object() {
        Some(fields) => fields,
        None => {
            diags.push(
                wrong_type(
                    &root_loc,
                    "object",
                    root,
                    "a collection is a JSON object with `info` and `item`",
                )
                .spec(spec::SUPPORTED),
            );
            return (None, diags);
        }
    };

    let info = parse_info(fields, &root_loc, &mut diags);
    check_ignored(fields, &root_loc, &mut diags);
    let variables = match fields.get("variable") {
        Some(value) => parse_variables(value, &root_loc.key("variable"), &mut diags),
        None => Vec::new(),
    };
    let items = match fields.get("item") {
        Some(value) => parse_items(value, &root_loc, &mut diags),
        None => {
            diags.push(
                Diagnostic::error(
                    codes::COLLECTION_WRONG_TYPE,
                    "the collection has no `item` array",
                )
                .at(&root_loc.key("item"))
                .expected("array")
                .hint(r#"add "item": [] to the collection root"#)
                .spec(spec::SUPPORTED),
            );
            Vec::new()
        }
    };

    if error_count(&diags) > 0 {
        return (None, diags);
    }
    let info = info.expect("no errors means info parsed");
    let collection = Collection {
        info,
        items,
        variables,
    };
    (Some(collection), diags)
}

fn parse_info(
    collection: &Map<String, Value>,
    root_loc: &Loc,
    diags: &mut Vec<Diagnostic>,
) -> Option<Info> {
    let info_loc = root_loc.key("info");
    let info = match collection.get("info") {
        Some(Value::Object(info)) => info,
        Some(other) => {
            diags.push(
                wrong_type(&info_loc, "object", other, &format!("use {INFO_EXAMPLE}"))
                    .spec(spec::SUPPORTED),
            );
            return None;
        }
        None => {
            diags.push(
                Diagnostic::error(
                    codes::COLLECTION_NAME_MISSING,
                    "the collection has no `info.name`",
                )
                .at(&info_loc)
                .expected("an `info` object with a `name` string")
                .hint(format!("add {INFO_EXAMPLE}"))
                .spec(spec::SUPPORTED),
            );
            return None;
        }
    };

    let name_loc = info_loc.key("name");
    let name = match info.get("name") {
        Some(Value::String(name)) => name.clone(),
        Some(other) => {
            diags.push(
                wrong_type(&name_loc, "string", other, r#"use "name": "My API""#)
                    .spec(spec::SUPPORTED),
            );
            return None;
        }
        None => {
            diags.push(
                Diagnostic::error(
                    codes::COLLECTION_NAME_MISSING,
                    "the collection has no `info.name`",
                )
                .at(&name_loc)
                .expected("a string")
                .hint(r#"add "name": "My API" to `info`"#)
                .spec(spec::SUPPORTED),
            );
            return None;
        }
    };

    Some(Info {
        name,
        description: description(info.get("description")),
        schema: string_field(info, "schema"),
        postman_id: string_field(info, "_postman_id"),
    })
}

fn parse_variables(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Vec<Variable> {
    let mut variables = Vec::new();
    let entries = match value.as_array() {
        Some(entries) => entries,
        None => {
            diags.push(
                wrong_type(
                    loc,
                    "array",
                    value,
                    r#"use "variable": [{"key": "base_url", "value": "http://localhost:8080"}]"#,
                )
                .spec(spec::SUPPORTED),
            );
            return variables;
        }
    };

    for (index, entry) in entries.iter().enumerate() {
        let entry_loc = loc.index(index);
        let fields = match entry.as_object() {
            Some(fields) => fields,
            None => {
                diags.push(
                    wrong_type(
                        &entry_loc,
                        "object",
                        entry,
                        r#"use {"key": "name", "value": "..."}"#,
                    )
                    .spec(spec::SUPPORTED),
                );
                continue;
            }
        };
        let key = match string_field(fields, "key") {
            Some(key) => key,
            None => {
                diags.push(
                    Diagnostic::error(
                        codes::VARIABLE_KEY_MISSING,
                        "collection variable has no `key` string",
                    )
                    .at(&entry_loc)
                    .expected(r#"{"key": "name", "value": "..."}"#)
                    .found(entry)
                    .hint(r#"add "key": "<name>" to the entry"#)
                    .spec(spec::SUPPORTED),
                );
                continue;
            }
        };
        variables.push(Variable {
            key,
            value: value_text(fields.get("value")),
            disabled: is_disabled(fields),
        });
    }
    variables
}

// ---------------------------------------------------------------------------
// items and folders
// ---------------------------------------------------------------------------

/// Parses the `item` array of the collection or of a folder.
fn parse_items(value: &Value, parent: &Loc, diags: &mut Vec<Diagnostic>) -> Vec<Node> {
    let items_loc = parent.key("item");
    let mut nodes = Vec::new();
    let entries = match value.as_array() {
        Some(entries) => entries,
        None => {
            diags.push(
                wrong_type(
                    &items_loc,
                    "array",
                    value,
                    "`item` holds a list of requests and folders",
                )
                .spec(spec::SUPPORTED),
            );
            return nodes;
        }
    };

    let mut sibling_names: Vec<&str> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let fields = match entry.as_object() {
            Some(fields) => fields,
            None => {
                diags.push(
                    wrong_type(
                        &items_loc.index(index),
                        "object",
                        entry,
                        r#"each entry is a request ({"name", "request"}) or a folder ({"name", "item"})"#,
                    )
                    .spec(spec::SUPPORTED),
                );
                continue;
            }
        };

        // A nameless item shows up in item paths as its index, e.g. `[2]`.
        let name = match fields.get("name") {
            Some(Value::String(name)) => Some(name.as_str()),
            _ => None,
        };
        let label = match name {
            Some(name) => name.to_string(),
            None => format!("[{index}]"),
        };
        let item_loc = parent.item(index, &label);

        check_item_name(fields, &item_loc, diags);
        if let Some(name) = name {
            if sibling_names.contains(&name) {
                diags.push(duplicate_name_warning(name, &item_loc));
            } else {
                sibling_names.push(name);
            }
        }
        check_ignored(fields, &item_loc, diags);

        let name = name.unwrap_or_default();
        if let Some(node) = parse_node(fields, name, &item_loc, diags) {
            nodes.push(node);
        }
    }
    nodes
}

/// `name` must be a string.
fn check_item_name(item: &Map<String, Value>, loc: &Loc, diags: &mut Vec<Diagnostic>) {
    match item.get("name") {
        Some(Value::String(_)) => {}
        Some(other) => diags.push(
            wrong_type(
                &loc.key("name"),
                "string",
                other,
                r#"use "name": "Create user""#,
            )
            .spec(spec::SUPPORTED),
        ),
        None => diags.push(
            Diagnostic::error(codes::ITEM_NAME_MISSING, "the item has no `name`")
                .at(loc)
                .expected("a `name` string")
                .hint(r#"add "name": "<what this request does>"; names make up item paths such as Users/Create user"#)
                .spec(spec::SUPPORTED),
        ),
    }
}

fn duplicate_name_warning(name: &str, loc: &Loc) -> Diagnostic {
    Diagnostic::warning(
        codes::ITEM_DUPLICATE_NAME,
        format!("another item in this folder is also named {name:?}"),
    )
    .at(&loc.key("name"))
    .found_str(name)
    .hint("give each sibling a unique name so item paths and --item filters are unambiguous")
    .spec(spec::LINT)
}

/// An item is a request (`request`) or a folder (`item`), never both.
fn parse_node(
    item: &Map<String, Value>,
    name: &str,
    loc: &Loc,
    diags: &mut Vec<Diagnostic>,
) -> Option<Node> {
    match (item.get("request"), item.get("item")) {
        (Some(request), None) => {
            let request_item = parse_request_item(item, request, name, loc, diags)?;
            Some(Node::Request(Box::new(request_item)))
        }
        (None, Some(children)) => {
            let items = parse_items(children, loc, diags);
            Some(Node::Folder(Folder {
                name: name.to_string(),
                description: description(item.get("description")),
                items,
                path: loc.item_path.clone(),
                index: loc.item_index.clone(),
            }))
        }
        (Some(_), Some(_)) => {
            diags.push(
                Diagnostic::error(
                    codes::ITEM_AMBIGUOUS,
                    "the item has both `request` and `item`",
                )
                .at(loc)
                .expected("`request` (a request item) or `item` (a folder), not both")
                .hint("move the request into its own item inside the folder, or remove `item`")
                .spec(spec::SUPPORTED),
            );
            None
        }
        (None, None) => {
            diags.push(
                Diagnostic::error(
                    codes::ITEM_EMPTY,
                    "the item has neither `request` nor `item`",
                )
                .at(loc)
                .expected("`request` (a request item) or `item` (a folder)")
                .hint(r#"add "request": {"method": "GET", "url": "{{base_url}}/..."}, or "item": [] to make it a folder"#)
                .spec(spec::SUPPORTED),
            );
            None
        }
    }
}

fn parse_request_item(
    item: &Map<String, Value>,
    request_value: &Value,
    name: &str,
    loc: &Loc,
    diags: &mut Vec<Diagnostic>,
) -> Option<RequestItem> {
    let errors_before = error_count(diags);
    let request = parse_request(request_value, &loc.key("request"), diags);
    let responses = parse_saved_responses(item.get("response"), &loc.key("response"), diags);
    let x_assert = match item.get("x-assert") {
        Some(value) => parse_assert(value, &loc.key("x-assert"), diags),
        None => None,
    };
    let x_volatile = match item.get("x-volatile") {
        Some(value) => parse_volatile(value, &loc.key("x-volatile"), diags),
        None => Vec::new(),
    };

    if error_count(diags) > errors_before {
        return None;
    }
    // With no new errors, the request parsed.
    let request = request?;
    Some(RequestItem {
        name: name.to_string(),
        description: description(item.get("description")),
        request,
        responses,
        x_assert,
        x_volatile,
        path: loc.item_path.clone(),
        index: loc.item_index.clone(),
    })
}

/// `x-volatile`: an array of body JSONPaths and `header:<Name>` entries
/// whose recorded values are replaced with `"<volatile>"` (SPEC §4.1).
fn parse_volatile(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Vec<Volatile> {
    let entries = match value.as_array() {
        Some(entries) => entries,
        None => {
            diags.push(volatile_not_array_error(value, loc));
            return Vec::new();
        }
    };
    let mut parsed = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let entry_loc = loc.index(index);
        let text = match entry {
            Value::String(text) => text,
            other => {
                diags.push(volatile_entry_type_error(other, &entry_loc));
                continue;
            }
        };
        if let Some(volatile) = parse_volatile_entry(text, &entry_loc, diags) {
            parsed.push(volatile);
        }
    }
    parsed
}

/// One `x-volatile` string: `header:<Name>` or a JSONPath.
fn parse_volatile_entry(text: &str, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<Volatile> {
    match text.strip_prefix("header:") {
        Some(name) if is_header_name(name) => Some(Volatile::Header(name.to_string())),
        Some(name) => {
            diags.push(volatile_header_error(name, loc));
            None
        }
        None => parse_path_at(text, loc, diags).map(Volatile::Body),
    }
}

const VOLATILE_EXAMPLE: &str =
    r#"for example "x-volatile": ["$.id", "$.created_at", "header:Location"]"#;

fn volatile_not_array_error(value: &Value, loc: &Loc) -> Diagnostic {
    let hint = match value {
        Value::String(text) => format!(
            "wrap it in an array: \"x-volatile\": [{}]",
            Value::from(text.as_str())
        ),
        _ => VOLATILE_EXAMPLE.to_string(),
    };
    Diagnostic::error(
        codes::VOLATILE_WRONG_TYPE,
        "x-volatile must be an array of JSONPaths",
    )
    .at(loc)
    .expected("an array of JSONPath strings or \"header:<Name>\" strings")
    .found(value)
    .hint(hint)
    .spec(spec::VOLATILE)
}

fn volatile_entry_type_error(entry: &Value, loc: &Loc) -> Diagnostic {
    Diagnostic::error(
        codes::VOLATILE_WRONG_TYPE,
        "x-volatile entries must be JSONPath strings",
    )
    .at(loc)
    .expected("a JSONPath string such as \"$.id\", or \"header:<Name>\"")
    .found(entry)
    .hint(VOLATILE_EXAMPLE)
    .spec(spec::VOLATILE)
}

fn volatile_header_error(name: &str, loc: &Loc) -> Diagnostic {
    Diagnostic::error(
        codes::VOLATILE_HEADER_INVALID,
        format!("{name:?} isn't a valid HTTP header name"),
    )
    .at(loc)
    .expected("\"header:<Name>\" with a header name such as Location or ETag")
    .found_str(&format!("header:{name}"))
    .hint("name the header after the colon, e.g. \"header:Location\"")
    .spec(spec::VOLATILE)
}

// ---------------------------------------------------------------------------
// requests
// ---------------------------------------------------------------------------

fn parse_request(value: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<Request> {
    // Postman allows `"request": "<url>"` as shorthand for a GET.
    if let Value::String(url) = value {
        warn_if_dynamic_variables(url, loc, diags);
        if url.trim().is_empty() {
            diags.push(url_missing_error(loc, "`request` is an empty URL"));
            return None;
        }
        return Some(Request {
            method: "GET".to_string(),
            url: url_from_raw(url),
            headers: Vec::new(),
            body: None,
            description: None,
        });
    }

    let fields = match value.as_object() {
        Some(fields) => fields,
        None => {
            diags.push(
                wrong_type(
                    loc,
                    "object",
                    value,
                    r#"use "request": {"method": "GET", "url": "{{base_url}}/..."}"#,
                )
                .spec(spec::SUPPORTED),
            );
            return None;
        }
    };

    check_ignored(fields, loc, diags);
    let method = parse_method(fields.get("method"), &loc.key("method"), diags);
    let url = parse_url(fields.get("url"), &loc.key("url"), diags);
    let header_loc = loc.key("header");
    let headers = parse_optional_key_values(fields.get("header"), &header_loc, "header", diags);
    warn_if_dynamic_variables_in(&headers, &header_loc, diags);
    let body = parse_body(fields.get("body"), &loc.key("body"), diags);

    match (method, url) {
        (Some(method), Some(url)) => Some(Request {
            method,
            url,
            headers,
            body,
            description: description(fields.get("description")),
        }),
        _ => None, // the errors are already reported
    }
}

/// `method`: an upper-case HTTP method; `GET` when absent.
fn parse_method(value: Option<&Value>, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<String> {
    let found = match value {
        None => return Some("GET".to_string()),
        Some(Value::String(method)) if is_method(method) => return Some(method.clone()),
        Some(found) => found,
    };

    let hint = match found {
        Value::String(method) if is_method(&method.trim().to_ascii_uppercase()) => {
            format!(
                "use upper case: \"method\": \"{}\"",
                method.trim().to_ascii_uppercase()
            )
        }
        _ => r#"use an upper-case HTTP method such as "GET", "POST", "PUT", "PATCH" or "DELETE""#
            .to_string(),
    };
    diags.push(
        Diagnostic::error(
            codes::REQUEST_METHOD_INVALID,
            "`request.method` must be an upper-case HTTP method",
        )
        .at(loc)
        .expected("an upper-case HTTP method, e.g. \"GET\"")
        .found(found)
        .hint(hint)
        .spec(spec::SUPPORTED),
    );
    None
}

/// An HTTP method token: an upper-case letter, then upper-case letters,
/// digits, `_` or `-`.
pub(crate) fn is_method(text: &str) -> bool {
    let mut chars = text.chars();
    let starts_with_upper = match chars.next() {
        Some(first) => first.is_ascii_uppercase(),
        None => false,
    };
    let is_method_char =
        |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' || c == '-';
    starts_with_upper && chars.all(is_method_char)
}

// ---------------------------------------------------------------------------
// urls
// ---------------------------------------------------------------------------

/// `url`: a string, or an object with a `raw` string plus optional parts.
fn parse_url(value: Option<&Value>, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<Url> {
    match value {
        None | Some(Value::Null) => {
            diags.push(url_missing_error(loc, "`request.url` is required"));
            None
        }
        Some(Value::String(raw)) => {
            if raw.trim().is_empty() {
                diags.push(url_missing_error(loc, "`request.url` is empty").found_str(raw));
                return None;
            }
            warn_if_dynamic_variables(raw, loc, diags);
            Some(url_from_raw(raw))
        }
        Some(Value::Object(fields)) => parse_url_object(fields, loc, diags),
        Some(other) => {
            diags.push(
                wrong_type(loc, "string", other, r#"use "url": "{{base_url}}/path""#)
                    .spec(spec::SUPPORTED),
            );
            None
        }
    }
}

fn parse_url_object(
    url: &Map<String, Value>,
    loc: &Loc,
    diags: &mut Vec<Diagnostic>,
) -> Option<Url> {
    let raw_loc = loc.key("raw");
    let raw = match url.get("raw") {
        Some(Value::String(raw)) if !raw.trim().is_empty() => {
            warn_if_dynamic_variables(raw, &raw_loc, diags);
            Some(raw.clone())
        }
        found => {
            let mut diagnostic = url_missing_error(&raw_loc, "`request.url.raw` is required");
            if let Some(found) = found {
                diagnostic = diagnostic.found(found);
            }
            if let Some(rebuilt) = raw_from_parts(url) {
                diagnostic = diagnostic.hint(format!("add \"raw\": {}", Value::from(rebuilt)));
            }
            diags.push(diagnostic);
            None
        }
    };
    let query = parse_optional_key_values(url.get("query"), &loc.key("query"), "query", diags);
    let variables =
        parse_optional_key_values(url.get("variable"), &loc.key("variable"), "variable", diags);

    let raw = raw?;
    Some(Url {
        raw,
        query,
        variables,
    })
}

fn url_from_raw(raw: &str) -> Url {
    Url {
        raw: raw.to_string(),
        query: Vec::new(),
        variables: Vec::new(),
    }
}

fn url_missing_error(loc: &Loc, message: &str) -> Diagnostic {
    Diagnostic::error(codes::REQUEST_URL_MISSING, message.to_string())
        .at(loc)
        .expected("a URL string, or an object with a `raw` string")
        .hint(r#"add "url": "{{base_url}}/path""#)
        .spec(spec::SUPPORTED)
}

/// Rebuilds a `raw` URL from `host` and `path` parts, for a fix hint.
fn raw_from_parts(url: &Map<String, Value>) -> Option<String> {
    let host = join_url_part(url.get("host"), ".")?;
    let protocol = match url.get("protocol") {
        Some(Value::String(protocol)) => format!("{protocol}://"),
        _ => String::new(),
    };
    let port = match url.get("port") {
        Some(Value::String(port)) => format!(":{port}"),
        _ => String::new(),
    };
    let path = match join_url_part(url.get("path"), "/") {
        Some(path) => format!("/{path}"),
        None => String::new(),
    };
    Some(format!("{protocol}{host}{port}{path}"))
}

/// A URL part stored as a string or as an array of strings.
fn join_url_part(part: Option<&Value>, separator: &str) -> Option<String> {
    match part {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Array(pieces)) => {
            let mut texts = Vec::new();
            for piece in pieces {
                if let Value::String(text) = piece {
                    texts.push(text.as_str());
                }
            }
            Some(texts.join(separator))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// key-value lists (headers, query, url variables, urlencoded bodies)
// ---------------------------------------------------------------------------

/// Like [`parse_key_values`], but a missing or `null` list is empty.
fn parse_optional_key_values(
    value: Option<&Value>,
    loc: &Loc,
    what: &str,
    diags: &mut Vec<Diagnostic>,
) -> Vec<KeyValue> {
    match value {
        None | Some(Value::Null) => Vec::new(),
        Some(list) => parse_key_values(list, loc, what, diags),
    }
}

/// Parses `[{key, value, disabled}]`. `what` names the list for messages.
fn parse_key_values(
    value: &Value,
    loc: &Loc,
    what: &str,
    diags: &mut Vec<Diagnostic>,
) -> Vec<KeyValue> {
    let mut entries = Vec::new();
    let list = match value.as_array() {
        Some(list) => list,
        None => {
            let hint = format!(r#"use [{{"key": "Name", "value": "..."}}] ({what})"#);
            diags.push(wrong_type(loc, "array", value, &hint).spec(spec::SUPPORTED));
            return entries;
        }
    };

    for (index, entry) in list.iter().enumerate() {
        if let Some(key_value) = parse_key_value(entry, &loc.index(index), what, diags) {
            entries.push(key_value);
        }
    }
    entries
}

fn parse_key_value(
    entry: &Value,
    loc: &Loc,
    what: &str,
    diags: &mut Vec<Diagnostic>,
) -> Option<KeyValue> {
    const EXAMPLE: &str = r#"use {"key": "Name", "value": "..."}"#;
    let fields = match entry.as_object() {
        Some(fields) => fields,
        None => {
            diags.push(wrong_type(loc, "object", entry, EXAMPLE).spec(spec::SUPPORTED));
            return None;
        }
    };

    let key = match fields.get("key") {
        Some(Value::String(key)) => key.clone(),
        found => {
            let mut diagnostic = Diagnostic::error(
                codes::COLLECTION_WRONG_TYPE,
                format!("`{}` needs a `key` string", loc.field),
            )
            .at(&loc.key("key"))
            .expected("a string")
            .hint(EXAMPLE)
            .spec(spec::SUPPORTED);
            if let Some(found) = found {
                diagnostic = diagnostic.found(found);
            }
            diags.push(diagnostic);
            return None;
        }
    };

    let value = match fields.get("value") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        // Path variables may hold any JSON value; elsewhere a string is required.
        Some(other) if what == "variable" => other.to_string(),
        Some(other) => {
            let hint = format!(
                "quote the value: \"value\": {}",
                Value::from(other.to_string())
            );
            diags.push(wrong_type(&loc.key("value"), "string", other, &hint).spec(spec::SUPPORTED));
            return None;
        }
    };

    Some(KeyValue {
        key,
        value,
        disabled: is_disabled(fields),
    })
}

// ---------------------------------------------------------------------------
// bodies
// ---------------------------------------------------------------------------

fn parse_body(value: Option<&Value>, loc: &Loc, diags: &mut Vec<Diagnostic>) -> Option<Body> {
    let body = match value {
        None | Some(Value::Null) => return None,
        Some(Value::Object(body)) => body,
        Some(other) => {
            diags.push(
                wrong_type(
                    loc,
                    "object",
                    other,
                    r#"use "body": {"mode": "raw", "raw": "...", "options": {"raw": {"language": "json"}}}"#,
                )
                .spec(spec::SUPPORTED),
            );
            return None;
        }
    };

    let mode_loc = loc.key("mode");
    let mode = match body.get("mode") {
        // Postman exports `"body": {}` for requests without a body.
        None => return None,
        Some(Value::String(mode)) => mode.as_str(),
        Some(other) => {
            diags.push(
                Diagnostic::error(
                    codes::REQUEST_BODY_MODE_INVALID,
                    "`body.mode` must be a string",
                )
                .at(&mode_loc)
                .expected(format!("one of: {}", BODY_MODES.join(", ")))
                .found(other)
                .hint(r#"use "mode": "raw" or "mode": "urlencoded""#)
                .spec(spec::SUPPORTED),
            );
            return None;
        }
    };

    match mode {
        "raw" => parse_raw_body(body, loc, diags),
        "urlencoded" => {
            let fields_loc = loc.key("urlencoded");
            let fields =
                parse_optional_key_values(body.get("urlencoded"), &fields_loc, "urlencoded", diags);
            warn_if_dynamic_variables_in(&fields, &fields_loc, diags);
            Some(Body::UrlEncoded(fields))
        }
        "formdata" | "file" | "graphql" => {
            diags.push(unsupported_body_mode_warning(mode, &mode_loc));
            Some(Body::Unsupported {
                mode: mode.to_string(),
            })
        }
        unknown => {
            diags.push(unknown_body_mode_error(unknown, &mode_loc));
            None
        }
    }
}

/// `"mode": "raw"`: the body text plus an optional language.
fn parse_raw_body(
    body: &Map<String, Value>,
    loc: &Loc,
    diags: &mut Vec<Diagnostic>,
) -> Option<Body> {
    let raw_loc = loc.key("raw");
    let raw = match body.get("raw") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => {
            let hint = format!(
                "the body must be a string; write \"raw\": {}",
                Value::from(other.to_string())
            );
            diags.push(wrong_type(&raw_loc, "string", other, &hint).spec(spec::SUPPORTED));
            return None;
        }
    };
    warn_if_dynamic_variables(&raw, &raw_loc, diags);
    Some(Body::Raw {
        raw,
        language: raw_body_language(body),
    })
}

/// `options.raw.language`, e.g. `"json"`.
fn raw_body_language(body: &Map<String, Value>) -> Option<String> {
    let options = body.get("options")?;
    let raw_options = options.get("raw")?;
    match raw_options.get("language") {
        Some(Value::String(language)) => Some(language.clone()),
        _ => None,
    }
}

fn unsupported_body_mode_warning(mode: &str, loc: &Loc) -> Diagnostic {
    let hint = if mode == "graphql" {
        r#"send the query as "mode": "raw" with a JSON body {"query": "..."}"#
    } else {
        r#"use "mode": "urlencoded" for simple fields; file uploads come in a later version"#
    };
    Diagnostic::warning(
        codes::BODY_UNSUPPORTED_MODE,
        format!("body mode {mode:?} is kept but not supported yet; this item can't be run"),
    )
    .at(loc)
    .found_str(mode)
    .hint(hint)
    .spec(spec::PRESERVED)
}

fn unknown_body_mode_error(mode: &str, loc: &Loc) -> Diagnostic {
    let hint = match did_you_mean(mode, BODY_MODES) {
        Some(suggestion) => format!("did you mean {suggestion:?}?"),
        None => r#"use "mode": "raw" or "mode": "urlencoded""#.to_string(),
    };
    Diagnostic::error(
        codes::REQUEST_BODY_MODE_INVALID,
        format!("unknown body mode {mode:?}"),
    )
    .at(loc)
    .expected(format!("one of: {}", BODY_MODES.join(", ")))
    .found_str(mode)
    .hint(hint)
    .spec(spec::SUPPORTED)
}

// ---------------------------------------------------------------------------
// saved responses (read leniently: they only feed docs)
// ---------------------------------------------------------------------------

fn parse_saved_responses(
    value: Option<&Value>,
    loc: &Loc,
    diags: &mut Vec<Diagnostic>,
) -> Vec<SavedResponse> {
    let mut responses = Vec::new();
    match value {
        None => {}
        Some(Value::Array(entries)) => {
            for entry in entries {
                if let Some(response) = parse_saved_response(entry) {
                    responses.push(response);
                }
            }
        }
        Some(other) => diags.push(
            wrong_type(
                loc,
                "array",
                other,
                r#"saved examples are a list; use "response": []"#,
            )
            .spec(spec::SUPPORTED),
        ),
    }
    responses
}

/// One saved example. Entries that aren't objects are skipped.
fn parse_saved_response(value: &Value) -> Option<SavedResponse> {
    let fields = value.as_object()?;
    let mut headers = Vec::new();
    if let Some(Value::Array(entries)) = fields.get("header") {
        for entry in entries {
            if let Some(header) = parse_saved_header(entry) {
                headers.push(header);
            }
        }
    }
    Some(SavedResponse {
        name: string_field(fields, "name"),
        code: saved_status_code(fields),
        status: string_field(fields, "status"),
        headers,
        body: string_field(fields, "body"),
        language: string_field(fields, "_postman_previewlanguage"),
    })
}

/// A saved response header. Headers without a `key` string are skipped.
fn parse_saved_header(entry: &Value) -> Option<KeyValue> {
    let fields = entry.as_object()?;
    let key = string_field(fields, "key")?;
    Some(KeyValue {
        key,
        value: value_text(fields.get("value")),
        disabled: is_disabled(fields),
    })
}

fn saved_status_code(response: &Map<String, Value>) -> Option<u16> {
    let number = response.get("code")?.as_u64()?;
    u16::try_from(number).ok()
}

// ---------------------------------------------------------------------------
// warnings for fields that are kept but not applied (SPEC §2.2)
// ---------------------------------------------------------------------------

/// Warns about scripts, auth and request options at any level.
fn check_ignored(fields: &Map<String, Value>, loc: &Loc, diags: &mut Vec<Diagnostic>) {
    warn_if_scripts(fields, loc, diags);
    warn_if_auth(fields, loc, diags);
    for key in ["protocolProfileBehavior", "proxy", "certificate"] {
        if let Some(value) = fields.get(key) {
            diags.push(
                Diagnostic::warning(
                    codes::REQUEST_OPTION_IGNORED,
                    format!("`{key}` is kept but not applied"),
                )
                .at(&loc.key(key))
                .found(value)
                .hint(format!(
                    "apiproof ignores `{key}`; remove it if you don't need it in Postman"
                ))
                .spec(spec::PRESERVED),
            );
        }
    }
}

/// `event`: one warning listing every script that has code in it.
fn warn_if_scripts(fields: &Map<String, Value>, loc: &Loc, diags: &mut Vec<Diagnostic>) {
    let events = match fields.get("event") {
        Some(Value::Array(events)) => events,
        _ => return,
    };
    let mut listens = Vec::new();
    for event in events {
        if !script_has_code(event) {
            continue;
        }
        let listen = match event.get("listen") {
            Some(Value::String(listen)) => listen.as_str(),
            _ => "script",
        };
        listens.push(listen.to_string());
    }
    if listens.is_empty() {
        return;
    }

    diags.push(
        Diagnostic::warning(
            codes::SCRIPT_IGNORED,
            format!(
                "{} script(s) are kept but never run; apiproof doesn't execute JavaScript",
                listens.join(", ")
            ),
        )
        .at(&loc.key("event"))
        .found(&Value::from(listens))
        .hint("express test scripts as x-assert entries, and pre-request values as variables or captures")
        .spec(spec::PRESERVED),
    );
}

/// True unless `script.exec` is missing or blank.
fn script_has_code(event: &Value) -> bool {
    let script = match event.get("script") {
        Some(script) => script,
        None => return false,
    };
    match script.get("exec") {
        Some(Value::String(code)) => !code.trim().is_empty(),
        Some(Value::Array(lines)) => lines.iter().any(is_non_blank_string),
        _ => false,
    }
}

fn is_non_blank_string(value: &Value) -> bool {
    match value {
        Value::String(text) => !text.trim().is_empty(),
        _ => false,
    }
}

/// `auth`, unless it is `noauth` or `inherit`.
fn warn_if_auth(fields: &Map<String, Value>, loc: &Loc, diags: &mut Vec<Diagnostic>) {
    let auth = match fields.get("auth") {
        Some(auth) => auth,
        None => return,
    };
    let auth_type = match auth.get("type") {
        Some(Value::String(auth_type)) => auth_type.as_str(),
        _ => "",
    };
    if auth_type == "noauth" || auth_type == "inherit" {
        return;
    }

    let hint = match auth_type {
        "bearer" => {
            r#"remove "auth" and add a header {"key": "Authorization", "value": "Bearer {{token}}"}"#
        }
        "basic" => {
            r#"remove "auth" and add a header {"key": "Authorization", "value": "Basic {{basic_credentials}}"}"#
        }
        "apikey" => {
            r#"remove "auth" and add the API key as a header, e.g. {"key": "X-Api-Key", "value": "{{api_key}}"}"#
        }
        _ => r#"remove "auth" and send the credential as a header with a {{variable}}"#,
    };
    let shown_type = if auth_type.is_empty() {
        "no type"
    } else {
        auth_type
    };
    diags.push(
        Diagnostic::warning(
            codes::AUTH_IGNORED,
            format!("`auth` ({shown_type}) is kept but not applied"),
        )
        .at(&loc.key("auth"))
        .found(auth)
        .hint(hint)
        .spec(spec::PRESERVED),
    );
}

/// Runs [`warn_if_dynamic_variables`] on every key and value of a list.
fn warn_if_dynamic_variables_in(entries: &[KeyValue], loc: &Loc, diags: &mut Vec<Diagnostic>) {
    for (index, entry) in entries.iter().enumerate() {
        let entry_loc = loc.index(index);
        warn_if_dynamic_variables(&entry.key, &entry_loc, diags);
        warn_if_dynamic_variables(&entry.value, &entry_loc, diags);
    }
}

/// Warns about Postman dynamic variables such as `{{$guid}}`.
fn warn_if_dynamic_variables(text: &str, loc: &Loc, diags: &mut Vec<Diagnostic>) {
    let mut dynamic_names = Vec::new();
    let mut rest = text;
    // Look at each `{{...}}` in turn.
    while let Some(open) = rest.find("{{") {
        let after_open = &rest[open + 2..];
        let close = match after_open.find("}}") {
            Some(close) => close,
            None => break,
        };
        let name = after_open[..close].trim();
        if name.starts_with('$') {
            dynamic_names.push(format!("{{{{{name}}}}}"));
        }
        rest = &after_open[close + 2..];
    }
    if dynamic_names.is_empty() {
        return;
    }

    diags.push(
        Diagnostic::warning(
            codes::VARIABLE_DYNAMIC,
            format!(
                "Postman dynamic variables aren't supported: {}",
                dynamic_names.join(", ")
            ),
        )
        .at(loc)
        .found(&Value::from(dynamic_names))
        .hint("use a regular {{variable}} set with --var, an environment, or a capture")
        .spec(spec::VARIABLES),
    );
}

// ---------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------

/// A `collection.wrong_type` error. Callers add the `spec` anchor.
fn wrong_type(loc: &Loc, expected: &str, found: &Value, hint: &str) -> Diagnostic {
    let what = if !loc.field.is_empty() {
        format!("`{}`", loc.field)
    } else if loc.item_path.is_empty() {
        "the collection".to_string()
    } else {
        "the item".to_string()
    };
    Diagnostic::error(
        codes::COLLECTION_WRONG_TYPE,
        format!(
            "{what} must be {} {expected}, not {}",
            article(expected),
            type_name(found)
        ),
    )
    .at(loc)
    .expected(expected.to_string())
    .found(found)
    .hint(hint.to_string())
}

fn article(word: &str) -> &'static str {
    if word.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    }
}

/// The string at `key`, if it is a string.
fn string_field(fields: &Map<String, Value>, key: &str) -> Option<String> {
    match fields.get(key) {
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    }
}

/// `disabled` counts only when it is `true`.
fn is_disabled(fields: &Map<String, Value>) -> bool {
    matches!(fields.get("disabled"), Some(Value::Bool(true)))
}

/// A description is a string, or an object with a `content` string.
fn description(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Object(fields)) => string_field(fields, "content"),
        _ => None,
    }
}

/// A variable value as text: strings as-is, other JSON as compact JSON.
fn value_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn codes_of(v: Value) -> Vec<&'static str> {
        parse_collection(&v).1.into_iter().map(|d| d.code).collect()
    }

    fn with_item(item: Value) -> Value {
        json!({ "info": { "name": "t" }, "item": [item] })
    }

    #[test]
    fn minimal_collection() {
        let (c, d) = parse_collection(&json!({
            "info": { "name": "t" },
            "item": [{ "name": "F", "item": [{ "name": "R", "request": "http://x/a" }] }],
            "variable": [{ "key": "n", "value": 5 }]
        }));
        assert!(d.is_empty(), "{d:#?}");
        let c = c.unwrap();
        let reqs = c.requests();
        assert_eq!(reqs[0].path, "F/R");
        assert_eq!(reqs[0].index, vec![0, 0]);
        assert_eq!(reqs[0].request.method, "GET");
        assert_eq!(c.variables[0].value, "5");
    }

    #[test]
    fn structural_errors() {
        assert_eq!(codes_of(json!([])), vec![codes::COLLECTION_WRONG_TYPE]);
        assert_eq!(
            codes_of(json!({ "item": [] })),
            vec![codes::COLLECTION_NAME_MISSING]
        );
        assert_eq!(
            codes_of(with_item(
                json!({ "name": "x", "request": "u", "item": [] })
            )),
            vec![codes::ITEM_AMBIGUOUS]
        );
        assert_eq!(
            codes_of(with_item(json!({ "name": "x" }))),
            vec![codes::ITEM_EMPTY]
        );
        assert_eq!(
            codes_of(with_item(json!({ "request": "u" }))),
            vec![codes::ITEM_NAME_MISSING]
        );
        assert_eq!(
            codes_of(json!({ "info": { "name": "t" }, "item": [
                { "name": "a", "request": "u" }, { "name": "a", "request": "u" }
            ] })),
            vec![codes::ITEM_DUPLICATE_NAME]
        );
    }

    #[test]
    fn request_errors() {
        assert_eq!(
            codes_of(with_item(
                json!({ "name": "x", "request": { "method": "get", "url": "u" } })
            )),
            vec![codes::REQUEST_METHOD_INVALID]
        );
        assert_eq!(
            codes_of(with_item(
                json!({ "name": "x", "request": { "url": { "host": ["{{base_url}}"], "path": ["users"] } } })
            )),
            vec![codes::REQUEST_URL_MISSING]
        );
        let d = parse_collection(&with_item(
            json!({ "name": "x", "request": { "url": { "host": ["{{base_url}}"], "path": ["users"] } } }),
        ))
        .1;
        assert_eq!(
            d[0].hint.as_deref(),
            Some("add \"raw\": \"{{base_url}}/users\"")
        );
        assert_eq!(
            codes_of(with_item(
                json!({ "name": "x", "request": { "url": "u", "body": { "mode": "rwa" } } })
            )),
            vec![codes::REQUEST_BODY_MODE_INVALID]
        );
        assert_eq!(
            codes_of(with_item(
                json!({ "name": "x", "request": { "url": "u", "header": [{ "key": "A", "value": 1 }] } })
            )),
            vec![codes::COLLECTION_WRONG_TYPE]
        );
    }

    #[test]
    fn warnings_for_preserved_fields() {
        assert_eq!(
            codes_of(with_item(json!({
                "name": "x",
                "event": [{ "listen": "test", "script": { "exec": ["pm.test()"] } }],
                "protocolProfileBehavior": {},
                "request": {
                    "auth": { "type": "bearer" },
                    "url": "{{base_url}}/{{$guid}}",
                    "body": { "mode": "formdata", "formdata": [] }
                }
            }))),
            vec![
                codes::SCRIPT_IGNORED,
                codes::REQUEST_OPTION_IGNORED,
                codes::AUTH_IGNORED,
                codes::VARIABLE_DYNAMIC,
                codes::BODY_UNSUPPORTED_MODE
            ]
        );
        // Blank scripts and noauth are not worth a warning.
        assert!(
            codes_of(with_item(json!({
                "name": "x",
                "event": [{ "listen": "test", "script": { "exec": [""] } }],
                "request": { "auth": { "type": "noauth" }, "url": "u" }
            })))
            .is_empty()
        );
    }

    #[test]
    fn volatile_errors() {
        assert_eq!(
            codes_of(with_item(
                json!({ "name": "x", "request": "u", "x-volatile": ["id", 3] })
            )),
            vec![codes::JSONPATH_MISSING_ROOT, codes::VOLATILE_WRONG_TYPE]
        );
        assert_eq!(
            codes_of(with_item(
                json!({ "name": "x", "request": "u", "x-volatile": "$.id" })
            )),
            vec![codes::VOLATILE_WRONG_TYPE]
        );
    }

    #[test]
    fn volatile_header_entries() {
        let (collection, diags) = parse_collection(&with_item(json!({
            "name": "x",
            "request": "u",
            "x-volatile": ["$.id", "header:Location"]
        })));
        assert!(diags.is_empty(), "{diags:?}");
        let item = collection.unwrap().requests()[0].clone();
        assert_eq!(item.x_volatile[1], Volatile::Header("Location".to_string()));
        assert!(matches!(item.x_volatile[0], Volatile::Body(_)));
        assert_eq!(
            codes_of(with_item(
                json!({ "name": "x", "request": "u", "x-volatile": ["header:", "header:a b"] })
            )),
            vec![
                codes::VOLATILE_HEADER_INVALID,
                codes::VOLATILE_HEADER_INVALID
            ]
        );
    }
}
