//! The run log (docs/SPEC.md §14.6): `runs/<timestamp>.json`, written after
//! every run for debugging. It holds the report plus each item's resolved
//! request and full response, all redacted.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::check::Response;
use crate::diagnostic::{Diagnostic, codes, spec};
use crate::execute::Exchange;
use crate::http::Prepared;
use crate::json::to_canonical_string;
use crate::lint::display_path;
use crate::redact::Redactor;
use crate::report::RunReport;

/// Most numbered variants tried when a log name is taken.
const MAX_NAME_ATTEMPTS: usize = 1000;

/// The log document: `started`, the report's fields, and per item the
/// redacted `request` and `response`. `report` must already be masked.
pub fn build_log(
    report: &RunReport,
    exchanges: &[Exchange],
    redactor: &Redactor,
    started: &str,
) -> Value {
    let mut log = Map::new();
    log.insert("started".into(), Value::from(started));
    let report_value = serde_json::to_value(report).expect("a report always serializes");
    if let Value::Object(fields) = report_value {
        log.extend(fields);
    }
    let items = log.get_mut("items").and_then(Value::as_array_mut);
    for item in items.into_iter().flatten() {
        add_exchange(item, exchanges, redactor);
    }
    Value::Object(log)
}

/// Adds `request` and `response` to a report item that got a response.
fn add_exchange(item: &mut Value, exchanges: &[Exchange], redactor: &Redactor) {
    let index = item.get("item_index").cloned().unwrap_or(Value::Null);
    let exchange = exchanges
        .iter()
        .find(|exchange| Value::from(exchange.item_index.clone()) == index);
    let (exchange, fields) = match (exchange, item.as_object_mut()) {
        (Some(exchange), Some(fields)) => (exchange, fields),
        _ => return,
    };
    fields.insert(
        "request".into(),
        logged_request(&exchange.request, redactor),
    );
    fields.insert(
        "response".into(),
        logged_response(&exchange.response, redactor),
    );
}

/// The request as sent: method, URL, headers and body, redacted.
fn logged_request(request: &Prepared, redactor: &Redactor) -> Value {
    let mut logged = Map::new();
    logged.insert("method".into(), Value::from(request.method.as_str()));
    logged.insert(
        "url".into(),
        Value::from(redactor.mask_text(request.url.as_str())),
    );
    logged.insert("headers".into(), logged_headers(&request.headers, redactor));
    if let Some(body) = &request.body {
        logged.insert("body".into(), logged_body(body, redactor));
    }
    Value::Object(logged)
}

/// The response: status, headers, body and duration, redacted.
fn logged_response(response: &Response, redactor: &Redactor) -> Value {
    let mut logged = Map::new();
    logged.insert("status".into(), Value::from(response.status));
    logged.insert(
        "headers".into(),
        logged_headers(&response.headers, redactor),
    );
    logged.insert("body".into(), logged_body(&response.body, redactor));
    logged.insert("duration_ms".into(), Value::from(response.duration_ms));
    Value::Object(logged)
}

/// Headers as `[{key, value}]`, sensitive values redacted and the rest
/// masked.
fn logged_headers(headers: &[(String, String)], redactor: &Redactor) -> Value {
    let mut redacted = headers.to_vec();
    redactor.redact_headers(&mut redacted);
    let mut logged = Vec::new();
    for (name, value) in redacted {
        let mut entry = Map::new();
        entry.insert("key".into(), Value::from(name));
        entry.insert("value".into(), Value::from(redactor.mask_text(&value)));
        logged.push(Value::Object(entry));
    }
    Value::Array(logged)
}

/// A body as JSON when it parses, else as text; bytes that aren't UTF-8
/// are logged as a placeholder. Body paths are redacted, then everything is
/// masked.
fn logged_body(body: &[u8], redactor: &Redactor) -> Value {
    let text = match std::str::from_utf8(body) {
        Ok(text) => text,
        Err(_) => return Value::from(format!("<{} bytes, not UTF-8>", body.len())),
    };
    let mut value = match crate::json::parse(text) {
        Ok(json) => json,
        Err(_) => Value::from(text),
    };
    redactor.redact_body(&mut value);
    redactor.mask_value(&mut value);
    value
}

/// Writes the log to `<project_dir>/runs/<stamp>.json`, or `<stamp>-2.json`
/// and so on if the name is taken. Returns the path written.
pub fn write_log(project_dir: &Path, stamp: &str, log: &Value) -> Result<PathBuf, Box<Diagnostic>> {
    let runs_dir = project_dir.join("runs");
    if let Err(error) = std::fs::create_dir_all(&runs_dir) {
        return Err(Box::new(log_write_error(&runs_dir, &error)));
    }
    let text = to_canonical_string(log);
    for attempt in 1..=MAX_NAME_ATTEMPTS {
        let path = runs_dir.join(log_file_name(stamp, attempt));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path);
        let mut file = match file {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(Box::new(log_write_error(&path, &error))),
        };
        return match file.write_all(text.as_bytes()) {
            Ok(()) => Ok(path),
            Err(error) => Err(Box::new(log_write_error(&path, &error))),
        };
    }
    let path = runs_dir.join(log_file_name(stamp, MAX_NAME_ATTEMPTS));
    let error = std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "too many logs with this timestamp",
    );
    Err(Box::new(log_write_error(&path, &error)))
}

/// `<stamp>.json` for the first attempt, then `<stamp>-2.json`, ….
fn log_file_name(stamp: &str, attempt: usize) -> String {
    if attempt == 1 {
        format!("{stamp}.json")
    } else {
        format!("{stamp}-{attempt}.json")
    }
}

fn log_write_error(path: &Path, error: &std::io::Error) -> Diagnostic {
    let file = display_path(path);
    Diagnostic::error(
        codes::FILE_WRITE,
        format!("can't write the run log {file}: {error}"),
    )
    .file(file)
    .expected("a writable runs/ directory in the project")
    .hint("check that the project directory is writable; the run itself finished")
    .spec(spec::RUN_LOG)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Redaction;
    use crate::report::{ItemResult, Outcome};
    use serde_json::json;

    fn exchange() -> Exchange {
        Exchange {
            item_index: vec![0],
            request: Prepared {
                method: "POST".into(),
                url: reqwest::Url::parse("http://localhost/login?key=s3cret").unwrap(),
                headers: vec![("Authorization".into(), "Bearer tok-12345".into())],
                body: Some(br#"{"password":"s3cret"}"#.to_vec()),
            },
            response: Response {
                status: 200,
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: br#"{"token":"tok-12345"}"#.to_vec(),
                duration_ms: 7,
            },
        }
    }

    fn report() -> RunReport {
        let item = ItemResult {
            item_path: "Login".into(),
            item_index: vec![0],
            outcome: Outcome::Passed,
            method: "POST".into(),
            url: None,
            status: Some(200),
            duration_ms: Some(7),
            captured: Vec::new(),
            failures: Vec::new(),
            example: None,
        };
        RunReport::new("c".into(), "local".into(), vec![item], 9)
    }

    #[test]
    fn logs_requests_and_responses_redacted() {
        let mut redactor = Redactor::new(&Redaction::default());
        redactor.add_secret("s3cret");
        let exchanges = vec![exchange()];
        redactor.learn_from_headers(&exchanges[0].request.headers);
        let log = build_log(&report(), &exchanges, &redactor, "2026-12-04T10:00:00Z");
        assert_eq!(log["started"], "2026-12-04T10:00:00Z");
        let item = &log["items"][0];
        assert_eq!(
            item["request"]["url"],
            "http://localhost/login?key=<redacted>"
        );
        assert_eq!(item["request"]["headers"][0]["value"], "<redacted>");
        assert_eq!(item["request"]["body"], json!({ "password": "<redacted>" }));
        assert_eq!(item["response"]["body"], json!({ "token": "<redacted>" }));
        assert_eq!(item["response"]["duration_ms"], 7);
    }

    #[test]
    fn log_names_never_collide() {
        let dir = std::env::temp_dir().join(format!("apiproof-runlog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = write_log(&dir, "2026-12-04T10-00-00Z", &json!({})).unwrap();
        let second = write_log(&dir, "2026-12-04T10-00-00Z", &json!({})).unwrap();
        assert!(first.ends_with("2026-12-04T10-00-00Z.json"));
        assert!(second.ends_with("2026-12-04T10-00-00Z-2.json"));
        assert_eq!(std::fs::read_to_string(first).unwrap(), "{}\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
