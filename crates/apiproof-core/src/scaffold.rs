//! `apiproof add` (docs/SPEC.md §16.3): writes a valid request item for one
//! endpoint into `collection.json`, so an agent edits a correct template
//! instead of writing an item from scratch.

use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};

use crate::diagnostic::{Diagnostic, Loc, codes, spec};
use crate::inventory::normalize_path;
use crate::json::write_canonical;
use crate::lint::{display_path, load_project_without_secrets, resolve_project_dir};
use crate::model::is_method;

/// What to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewItem {
    /// Upper-case HTTP method.
    pub method: String,
    /// The endpoint path, in any framework's syntax (see
    /// [`normalize_path`]).
    pub path: String,
    /// Defaults to `METHOD /path`.
    pub name: Option<String>,
    /// Defaults to [`default_status`].
    pub status: Option<u16>,
    /// Folder names from the collection root; missing folders are created.
    pub folder: Vec<String>,
}

/// What `add` did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AddReport {
    pub file: String,
    pub item_path: String,
    pub item_index: Vec<usize>,
    pub url: String,
    pub warnings: Vec<Diagnostic>,
}

/// Adds a scaffolded item to the project at `path` and saves
/// `collection.json`. The project must lint without errors first.
pub fn add_item(path: &Path, new: &NewItem) -> Result<AddReport, Vec<Diagnostic>> {
    if !is_method(&new.method) {
        return Err(vec![method_error(&new.method)]);
    }
    let project_dir = match resolve_project_dir(path) {
        Ok(dir) => dir,
        Err(diagnostic) => return Err(vec![*diagnostic]),
    };
    let collection = match load_project_without_secrets(&project_dir) {
        Ok(collection) => collection,
        Err(report) => return Err(report.diagnostics),
    };
    let file = project_dir.join("collection.json");
    let file_name = display_path(&file);
    let item = scaffold_item(new);
    let url = item["request"]["url"].as_str().unwrap_or("").to_string();
    let item_name = item["name"].as_str().unwrap_or("").to_string();
    let mut tree = collection.value;
    let item_index = match insert_item(&mut tree, &new.folder, item) {
        Ok(index) => index,
        Err(diagnostic) => return Err(vec![(*diagnostic).file(file_name)]),
    };
    if let Err(error) = write_canonical(&file, &tree) {
        return Err(vec![write_error(&file, &error)]);
    }
    let mut item_path = new.folder.clone();
    item_path.push(item_name);
    Ok(AddReport {
        file: file_name,
        item_path: item_path.join("/"),
        item_index,
        url,
        warnings: collection.warnings,
    })
}

/// The new item: name, request (method, an empty JSON body for POST, PUT
/// and PATCH, and the URL) and an `x-assert` that checks the status.
pub fn scaffold_item(new: &NewItem) -> Value {
    let path = normalize_path(&new.path);
    let name = match &new.name {
        Some(name) => name.clone(),
        None => format!("{} {path}", new.method),
    };
    let status = match new.status {
        Some(status) => status,
        None => default_status(&new.method),
    };
    let mut request = json!({ "method": new.method, "header": [] });
    if takes_body(&new.method) {
        request["body"] = json!({
            "mode": "raw",
            "raw": "{}",
            "options": { "raw": { "language": "json" } }
        });
    }
    request["url"] = Value::String(item_url(&path));
    json!({
        "name": name,
        "request": request,
        "x-assert": { "status": status }
    })
}

/// The status a new item expects: 201 for POST, 204 for DELETE, else 200.
pub fn default_status(method: &str) -> u16 {
    match method {
        "POST" => 201,
        "DELETE" => 204,
        _ => 200,
    }
}

fn takes_body(method: &str) -> bool {
    matches!(method, "POST" | "PUT" | "PATCH")
}

/// `{{base_url}}` plus the canonical path, with each `{name}` parameter
/// written as the variable `{{name}}`: `/users/{id}` →
/// `{{base_url}}/users/{{id}}`.
pub fn item_url(canonical_path: &str) -> String {
    let mut url = "{{base_url}}".to_string();
    if canonical_path == "/" {
        return url;
    }
    for segment in canonical_path.split('/').skip(1) {
        url.push('/');
        match segment.strip_prefix('{') {
            Some(rest) => url.push_str(&format!("{{{{{rest}}}")),
            None => url.push_str(segment),
        }
    }
    url
}

/// Appends `item` to the folder at `folder` (creating missing folders) and
/// returns its index path. The tree is a collection that linted clean.
fn insert_item(
    tree: &mut Value,
    folder: &[String],
    item: Value,
) -> Result<Vec<usize>, Box<Diagnostic>> {
    let name = item["name"].as_str().unwrap_or("").to_string();
    let mut loc = Loc::default();
    let mut items = item_array(tree);
    for folder_name in folder {
        let position = match find_child(items, folder_name) {
            Some(position) => position,
            None => {
                items.push(json!({ "name": folder_name, "item": [] }));
                items.len() - 1
            }
        };
        loc = loc.item(position, folder_name);
        if items[position].get("item").is_none() {
            return Err(Box::new(folder_is_request_error(&loc)));
        }
        items = item_array(&mut items[position]);
    }
    if let Some(position) = find_child(items, &name) {
        return Err(Box::new(item_exists_error(&loc.item(position, &name))));
    }
    items.push(item);
    Ok(loc.item(items.len() - 1, &name).item_index)
}

/// The `item` array of a collection or folder.
fn item_array(node: &mut Value) -> &mut Vec<Value> {
    node.get_mut("item")
        .and_then(Value::as_array_mut)
        .expect("a collection that lints clean has `item` arrays")
}

/// The position of the child named `name`.
fn find_child(items: &[Value], name: &str) -> Option<usize> {
    items
        .iter()
        .position(|child| child.get("name").and_then(Value::as_str) == Some(name))
}

fn method_error(method: &str) -> Diagnostic {
    Diagnostic::error(
        codes::REQUEST_METHOD_INVALID,
        format!("{method:?} isn't an HTTP method"),
    )
    .expected("an HTTP method such as GET, POST, PUT, PATCH or DELETE")
    .found_str(method)
    .hint("for example --method POST")
    .spec(spec::ADD)
}

fn folder_is_request_error(loc: &Loc) -> Diagnostic {
    Diagnostic::error(
        codes::ADD_FOLDER_IS_REQUEST,
        format!("`{}` is a request, not a folder", loc.item_path),
    )
    .at(loc)
    .expected("a --folder path made of folder names")
    .found_str(&loc.item_path)
    .hint("pass a --folder path that names folders only, or leave --folder out")
    .spec(spec::ADD)
}

fn item_exists_error(loc: &Loc) -> Diagnostic {
    Diagnostic::error(
        codes::ADD_ITEM_EXISTS,
        "an item with this name already exists in the folder",
    )
    .at(loc)
    .expected("a name no sibling uses")
    .found_str(&loc.item_path)
    .hint(
        "edit the existing item, or pass --name with a new name, such as \"Get user (not found)\"",
    )
    .spec(spec::ADD)
}

fn write_error(path: &Path, error: &std::io::Error) -> Diagnostic {
    Diagnostic::error(
        codes::FILE_WRITE,
        format!("can't write {}: {error}", display_path(path)),
    )
    .file(display_path(path))
    .hint("check that the project directory is writable")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_item(method: &str, path: &str, folder: &[&str]) -> NewItem {
        NewItem {
            method: method.to_string(),
            path: path.to_string(),
            name: None,
            status: None,
            folder: folder.iter().map(|name| name.to_string()).collect(),
        }
    }

    #[test]
    fn urls_turn_parameters_into_variables() {
        assert_eq!(
            item_url("/users/{id}/posts"),
            "{{base_url}}/users/{{id}}/posts"
        );
        assert_eq!(item_url("/"), "{{base_url}}");
    }

    #[test]
    fn items_get_a_body_and_a_status_by_method() {
        let post = scaffold_item(&new_item("POST", "/users", &[]));
        assert_eq!(
            post,
            json!({
                "name": "POST /users",
                "request": {
                    "method": "POST",
                    "header": [],
                    "body": { "mode": "raw", "raw": "{}", "options": { "raw": { "language": "json" } } },
                    "url": "{{base_url}}/users"
                },
                "x-assert": { "status": 201 }
            })
        );
        let get = scaffold_item(&new_item("GET", "/users/:id", &[]));
        assert_eq!(get["name"], "GET /users/{id}");
        assert_eq!(get["request"]["url"], "{{base_url}}/users/{{id}}");
        assert!(get["request"].get("body").is_none());
        assert_eq!(
            scaffold_item(&new_item("DELETE", "/a", &[]))["x-assert"]["status"],
            204
        );
    }

    #[test]
    fn inserts_create_folders_and_refuse_duplicates() {
        let mut tree = json!({ "info": { "name": "x" }, "item": [
            { "name": "Health", "request": { "url": "{{base_url}}/health" } }
        ] });
        let item = scaffold_item(&new_item("GET", "/users", &[]));
        let index =
            insert_item(&mut tree, &["Users".into(), "Admin".into()], item.clone()).unwrap();
        assert_eq!(index, vec![1, 0, 0]);
        assert_eq!(tree["item"][1]["item"][0]["item"][0]["name"], "GET /users");

        let error =
            insert_item(&mut tree, &["Users".into(), "Admin".into()], item.clone()).unwrap_err();
        assert_eq!(error.code, codes::ADD_ITEM_EXISTS);
        assert_eq!(error.pointer, "/item/1/item/0/item/0");
        assert_eq!(error.item_path, "Users/Admin/GET /users");

        let error = insert_item(&mut tree, &["Health".into()], item).unwrap_err();
        assert_eq!(error.code, codes::ADD_FOLDER_IS_REQUEST);
        assert_eq!(error.item_index, vec![0]);
    }
}
