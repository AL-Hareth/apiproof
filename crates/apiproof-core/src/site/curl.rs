//! "Copy as curl" commands for the viewer (docs/SPEC.md §15.4).
//!
//! Variables are filled in from one environment's committed values and the
//! collection variables only. Secrets and captured values are never known
//! here, so they stay as `{{token}}`.

use crate::execute::with_content_type;
use crate::model::{Body, RequestItem};
use crate::vars::Scope;

/// A curl command for `item`, one option per line, with variables from
/// `scope` filled in and the rest left as `{{name}}`.
pub fn curl_command(item: &RequestItem, scope: &Scope) -> String {
    let request = &item.request;
    let mut lines = Vec::new();
    let url = shell_quote(&scope.resolve_partial(&request.url.raw));
    if request.method == "GET" && request.body.is_none() {
        lines.push(format!("curl {url}"));
    } else {
        lines.push(format!("curl -X {} {url}", request.method));
    }
    for (name, value) in request_headers(item, scope) {
        lines.push(format!("  -H {}", shell_quote(&format!("{name}: {value}"))));
    }
    lines.extend(body_options(request.body.as_ref(), scope));
    lines.join(" \\\n")
}

/// Enabled headers, resolved, plus the `Content-Type` that `run` adds for
/// JSON and urlencoded bodies.
fn request_headers(item: &RequestItem, scope: &Scope) -> Vec<(String, String)> {
    let mut headers = Vec::new();
    for header in &item.request.headers {
        if header.disabled {
            continue;
        }
        headers.push((
            scope.resolve_partial(&header.key),
            scope.resolve_partial(&header.value),
        ));
    }
    with_content_type(headers, item.request.body.as_ref())
}

/// `--data-raw` for a raw body, one `--data-urlencode` per enabled field.
/// Bodies `run` can't send (form-data, files) are left out.
fn body_options(body: Option<&Body>, scope: &Scope) -> Vec<String> {
    let mut options = Vec::new();
    match body {
        Some(Body::Raw { raw, .. }) => {
            let data = shell_quote(&scope.resolve_partial(raw));
            options.push(format!("  --data-raw {data}"));
        }
        Some(Body::UrlEncoded(fields)) => {
            for field in fields {
                if field.disabled {
                    continue;
                }
                let pair = format!(
                    "{}={}",
                    scope.resolve_partial(&field.key),
                    scope.resolve_partial(&field.value)
                );
                options.push(format!("  --data-urlencode {}", shell_quote(&pair)));
            }
        }
        Some(Body::Unsupported { .. }) | None => {}
    }
    options
}

/// Quotes text for a POSIX shell: `it's` → `'it'\''s'`.
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse_collection;
    use serde_json::{Value, json};

    fn first_item(item: Value) -> RequestItem {
        let collection = json!({ "info": { "name": "c" }, "item": [item] });
        let model = parse_collection(&collection).0.expect("valid collection");
        model.requests()[0].clone()
    }

    fn local_scope() -> Scope {
        let mut scope = Scope::default();
        scope.set_environment("base_url", "http://localhost:8787");
        scope.set_environment("username", "ada");
        scope
    }

    #[test]
    fn get_without_body_is_one_line() {
        let item = first_item(json!({
            "name": "Health",
            "request": { "method": "GET", "url": "{{base_url}}/health" }
        }));
        assert_eq!(
            curl_command(&item, &local_scope()),
            "curl 'http://localhost:8787/health'"
        );
        assert_eq!(
            curl_command(&item, &Scope::default()),
            "curl '{{base_url}}/health'"
        );
    }

    #[test]
    fn secrets_stay_templated_and_quotes_are_escaped() {
        let item = first_item(json!({
            "name": "Login",
            "request": {
                "method": "POST",
                "url": "{{base_url}}/auth/login",
                "header": [
                    { "key": "Authorization", "value": "Bearer {{token}}" },
                    { "key": "X-Off", "value": "1", "disabled": true }
                ],
                "body": {
                    "mode": "raw",
                    "raw": "{\"username\": \"{{username}}\", \"password\": \"{{password}}\", \"note\": \"it's\"}",
                    "options": { "raw": { "language": "json" } }
                }
            }
        }));
        assert_eq!(
            curl_command(&item, &local_scope()),
            "curl -X POST 'http://localhost:8787/auth/login' \\\n  \
             -H 'Authorization: Bearer {{token}}' \\\n  \
             -H 'Content-Type: application/json' \\\n  \
             --data-raw '{\"username\": \"ada\", \"password\": \"{{password}}\", \"note\": \"it'\\''s\"}'"
        );
    }

    #[test]
    fn urlencoded_fields() {
        let item = first_item(json!({
            "name": "Form",
            "request": {
                "method": "POST",
                "url": "{{base_url}}/form",
                "body": { "mode": "urlencoded", "urlencoded": [
                    { "key": "name", "value": "{{username}}" },
                    { "key": "skip", "value": "x", "disabled": true },
                    { "key": "q", "value": "a b&c" }
                ] }
            }
        }));
        assert_eq!(
            curl_command(&item, &local_scope()),
            "curl -X POST 'http://localhost:8787/form' \\\n  \
             -H 'Content-Type: application/x-www-form-urlencoded' \\\n  \
             --data-urlencode 'name=ada' \\\n  \
             --data-urlencode 'q=a b&c'"
        );
    }
}
