//! The one error type apiproof reports everywhere.
//!
//! Diagnostics are written for agents: each one carries a stable `code`, an
//! exact location, what was expected, what was found, and a concrete fix, so
//! the problem can be fixed from the diagnostic alone. See docs/SPEC.md §13.

use serde::Serialize;
use serde_json::Value;

use crate::json;
use crate::positions::escape_segment;

/// Error or warning. Only errors make `lint` fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// A single problem, with everything needed to fix it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub severity: Severity,
    /// Stable dotted identifier, e.g. `assert.unknown_operator`. Never renamed.
    pub code: &'static str,
    /// One sentence: what is wrong.
    pub message: String,
    /// File path with `/` separators; empty when not about a file.
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    /// Folder and item names joined by `/`; empty for the collection root.
    pub item_path: String,
    /// Index path through the nested `item` arrays.
    pub item_index: Vec<usize>,
    /// Location inside the item (or file) in SPEC notation, e.g. `x-assert.body["$.id"]`.
    pub field: String,
    /// RFC 6901 JSON pointer from the file root.
    pub pointer: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub found: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Anchor of the SPEC.md rule, e.g. `SPEC.md#32-matchers`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec: Option<&'static str>,
}

impl Diagnostic {
    pub fn new(severity: Severity, code: &'static str, message: impl Into<String>) -> Self {
        Diagnostic {
            severity,
            code,
            message: message.into(),
            file: String::new(),
            line: None,
            column: None,
            item_path: String::new(),
            item_index: Vec::new(),
            field: String::new(),
            pointer: String::new(),
            expected: None,
            found: None,
            hint: None,
            spec: None,
        }
    }

    pub fn error(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(Severity::Error, code, message)
    }

    pub fn warning(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(Severity::Warning, code, message)
    }

    pub fn at(mut self, loc: &Loc) -> Self {
        self.item_path = loc.item_path.clone();
        self.item_index = loc.item_index.clone();
        self.field = loc.field.clone();
        self.pointer = loc.pointer.clone();
        self
    }

    pub fn file(mut self, file: impl Into<String>) -> Self {
        self.file = file.into();
        self
    }

    pub fn position(mut self, line: usize, column: usize) -> Self {
        self.line = Some(line);
        self.column = Some(column);
        self
    }

    pub fn expected(mut self, expected: impl Into<String>) -> Self {
        self.expected = Some(expected.into());
        self
    }

    /// Records the offending value as compact JSON.
    pub fn found(mut self, value: &Value) -> Self {
        self.found = Some(json::compact(value, 200));
        self
    }

    /// Records the offending key or raw text, JSON-quoted.
    pub fn found_str(mut self, text: &str) -> Self {
        self.found = Some(Value::String(text.to_string()).to_string());
        self
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn spec(mut self, anchor: &'static str) -> Self {
        self.spec = Some(anchor);
        self
    }

    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

/// Where a diagnostic points: the item and the field inside it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loc {
    pub item_path: String,
    pub item_index: Vec<usize>,
    pub field: String,
    pub pointer: String,
}

impl Loc {
    /// A member of the current object, e.g. `request` → `request.url`.
    pub fn key(&self, key: &str) -> Loc {
        let field = if self.field.is_empty() && is_plain_key(key) {
            key.to_string()
        } else if is_plain_key(key) {
            format!("{}.{key}", self.field)
        } else {
            format!("{}[{}]", self.field, Value::String(key.to_string()))
        };
        Loc {
            item_path: self.item_path.clone(),
            item_index: self.item_index.clone(),
            field,
            pointer: format!("{}/{}", self.pointer, escape_segment(key)),
        }
    }

    /// An element of the current array, e.g. `header` → `header[0]`.
    pub fn index(&self, i: usize) -> Loc {
        Loc {
            item_path: self.item_path.clone(),
            item_index: self.item_index.clone(),
            field: format!("{}[{i}]", self.field),
            pointer: format!("{}/{i}", self.pointer),
        }
    }

    /// Enters a child item: the field is reset and the item path extended.
    pub fn item(&self, i: usize, name: &str) -> Loc {
        let mut item_index = self.item_index.clone();
        item_index.push(i);
        let item_path = if self.item_path.is_empty() {
            name.to_string()
        } else {
            format!("{}/{name}", self.item_path)
        };
        Loc {
            item_path,
            item_index,
            field: String::new(),
            pointer: format!("{}/item/{i}", self.pointer),
        }
    }
}

fn is_plain_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Suggests the closest candidate to `input` (edit distance ≤ 2), if any.
pub fn did_you_mean<'a>(input: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let lower = input.to_ascii_lowercase();
    candidates
        .iter()
        .map(|c| (edit_distance(&lower, &c.to_ascii_lowercase()), *c))
        .filter(|(d, _)| *d <= 2)
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur.push((prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Every diagnostic code apiproof can emit. Each one is documented in
/// docs/SPEC.md §13; a test keeps the two in sync.
pub mod codes {
    // Files and JSON
    pub const FILE_READ: &str = "file.read";
    pub const FILE_WRITE: &str = "file.write";
    pub const FILE_MISSING: &str = "file.missing";
    pub const PROJECT_NOT_FOUND: &str = "project.not_found";
    pub const JSON_SYNTAX: &str = "json.syntax";

    // Collection structure
    pub const COLLECTION_WRONG_TYPE: &str = "collection.wrong_type";
    pub const COLLECTION_NAME_MISSING: &str = "collection.name_missing";
    pub const ITEM_NAME_MISSING: &str = "item.name_missing";
    pub const ITEM_AMBIGUOUS: &str = "item.ambiguous";
    pub const ITEM_EMPTY: &str = "item.empty";
    pub const ITEM_DUPLICATE_NAME: &str = "item.duplicate_name";
    pub const REQUEST_METHOD_INVALID: &str = "request.method_invalid";
    pub const REQUEST_URL_MISSING: &str = "request.url_missing";
    pub const REQUEST_BODY_MODE_INVALID: &str = "request.body_mode_invalid";
    pub const VARIABLE_KEY_MISSING: &str = "variable.key_missing";

    // Preserved but not applied (warnings)
    pub const SCRIPT_IGNORED: &str = "script.ignored";
    pub const AUTH_IGNORED: &str = "auth.ignored";
    pub const BODY_UNSUPPORTED_MODE: &str = "body.unsupported_mode";
    pub const REQUEST_OPTION_IGNORED: &str = "request.option_ignored";
    pub const VARIABLE_DYNAMIC: &str = "variable.dynamic";

    // x-assert
    pub const ASSERT_WRONG_TYPE: &str = "assert.wrong_type";
    pub const ASSERT_UNKNOWN_KEY: &str = "assert.unknown_key";
    pub const ASSERT_STATUS_INVALID: &str = "assert.status_invalid";
    pub const ASSERT_UNKNOWN_OPERATOR: &str = "assert.unknown_operator";
    pub const ASSERT_WRONG_ARGUMENT: &str = "assert.wrong_argument";
    pub const ASSERT_EMPTY_MATCHER: &str = "assert.empty_matcher";
    pub const ASSERT_HEADER_NAME_INVALID: &str = "assert.header_name_invalid";
    pub const ASSERT_CAPTURE_NAME_INVALID: &str = "assert.capture_name_invalid";
    pub const ASSERT_CAPTURE_SOURCE_INVALID: &str = "assert.capture_source_invalid";
    pub const ASSERT_COMPARISON_INVALID: &str = "assert.comparison_invalid";
    pub const ASSERT_SCHEMA_LITE_INVALID: &str = "assert.schema_lite_invalid";
    pub const ASSERT_REGEX_INVALID: &str = "assert.regex_invalid";
    pub const VOLATILE_WRONG_TYPE: &str = "volatile.wrong_type";
    pub const VOLATILE_HEADER_INVALID: &str = "volatile.header_invalid";

    // JSONPath
    pub const JSONPATH_MISSING_ROOT: &str = "jsonpath.missing_root";
    pub const JSONPATH_FILTER_UNSUPPORTED: &str = "jsonpath.filter_unsupported";
    pub const JSONPATH_SLICE_UNSUPPORTED: &str = "jsonpath.slice_unsupported";
    pub const JSONPATH_UNION_UNSUPPORTED: &str = "jsonpath.union_unsupported";
    pub const JSONPATH_FUNCTION_UNSUPPORTED: &str = "jsonpath.function_unsupported";
    pub const JSONPATH_SYNTAX: &str = "jsonpath.syntax";

    // apiproof.json and environments
    pub const CONFIG_WRONG_TYPE: &str = "config.wrong_type";
    pub const CONFIG_FIELD_MISSING: &str = "config.field_missing";
    pub const CONFIG_UNKNOWN_FIELD: &str = "config.unknown_field";
    pub const CONFIG_VERSION_UNSUPPORTED: &str = "config.version_unsupported";
    pub const CONFIG_PATTERN_INVALID: &str = "config.pattern_invalid";
    pub const ENV_WRONG_TYPE: &str = "env.wrong_type";
    pub const ENV_SECRET_IN_COMMITTED_FILE: &str = "env.secret_in_committed_file";
    pub const ENV_NOT_FOUND: &str = "env.not_found";

    // init
    pub const INIT_ROOT_NOT_FOUND: &str = "init.root_not_found";

    // inventory.json
    pub const INVENTORY_WRONG_TYPE: &str = "inventory.wrong_type";
    pub const INVENTORY_FIELD_MISSING: &str = "inventory.field_missing";
    pub const INVENTORY_UNKNOWN_FIELD: &str = "inventory.unknown_field";
    pub const INVENTORY_VERSION_UNSUPPORTED: &str = "inventory.version_unsupported";
    pub const INVENTORY_METHOD_INVALID: &str = "inventory.method_invalid";
    pub const INVENTORY_PATH_INVALID: &str = "inventory.path_invalid";
    pub const INVENTORY_SOURCE_INVALID: &str = "inventory.source_invalid";
    pub const INVENTORY_DUPLICATE: &str = "inventory.duplicate";
    pub const INVENTORY_SOURCE_NOT_FOUND: &str = "inventory.source_not_found";

    // add
    pub const ADD_ITEM_EXISTS: &str = "add.item_exists";
    pub const ADD_FOLDER_IS_REQUEST: &str = "add.folder_is_request";

    // viewer
    pub const SERVE_BIND_FAILED: &str = "serve.bind_failed";
    pub const BUILD_WOULD_OVERWRITE: &str = "build.would_overwrite";

    // export-postman
    pub const EXPORT_WOULD_OVERWRITE: &str = "export.would_overwrite";
    pub const DIFF_NO_RUN_LOG: &str = "diff.no_run_log";
    pub const DRIFT_STATUS: &str = "drift.status";
    pub const DRIFT_FIELD_ADDED: &str = "drift.field_added";
    pub const DRIFT_FIELD_REMOVED: &str = "drift.field_removed";
    pub const DRIFT_TYPE_CHANGED: &str = "drift.type_changed";
    pub const COVERAGE_BELOW_MINIMUM: &str = "coverage.below_minimum";
    pub const COVERAGE_UNTESTED: &str = "coverage.untested";

    // run: before sending
    pub const VARIABLE_UNRESOLVED: &str = "variable.unresolved";
    pub const RUN_FILTER_NO_MATCH: &str = "run.filter_no_match";
    pub const RUN_HOST_NOT_ALLOWED: &str = "run.host_not_allowed";
    pub const RUN_CONFIRMATION_REQUIRED: &str = "run.confirmation_required";
    pub const RUN_BODY_UNSUPPORTED: &str = "run.body_unsupported";
    pub const RUN_URL_INVALID: &str = "run.url_invalid";
    pub const RUN_HEADER_INVALID: &str = "run.header_invalid";

    // run: checking the response
    pub const CHECK_STATUS: &str = "check.status";
    pub const CHECK_HEADER: &str = "check.header";
    pub const CHECK_BODY: &str = "check.body";
    pub const CHECK_NOT_JSON: &str = "check.not_json";
    pub const CHECK_DURATION: &str = "check.duration";
    pub const CHECK_SCHEMA_LITE: &str = "check.schema_lite";
    pub const CHECK_CAPTURE: &str = "check.capture";

    // run: network
    pub const HTTP_CONNECT: &str = "http.connect";
    pub const HTTP_TIMEOUT: &str = "http.timeout";
    pub const HTTP_TLS: &str = "http.tls";
    pub const HTTP_OTHER: &str = "http.other";

    // Command line
    pub const CLI_UNKNOWN_COMMAND: &str = "cli.unknown_command";
    pub const CLI_UNKNOWN_OPTION: &str = "cli.unknown_option";
    pub const CLI_BAD_VALUE: &str = "cli.bad_value";
    pub const CLI_UNEXPECTED_ARGUMENT: &str = "cli.unexpected_argument";

    /// All codes, in the order SPEC.md §13 lists them.
    pub const ALL: &[&str] = &[
        FILE_READ,
        FILE_WRITE,
        FILE_MISSING,
        PROJECT_NOT_FOUND,
        JSON_SYNTAX,
        COLLECTION_WRONG_TYPE,
        COLLECTION_NAME_MISSING,
        ITEM_NAME_MISSING,
        ITEM_AMBIGUOUS,
        ITEM_EMPTY,
        ITEM_DUPLICATE_NAME,
        REQUEST_METHOD_INVALID,
        REQUEST_URL_MISSING,
        REQUEST_BODY_MODE_INVALID,
        VARIABLE_KEY_MISSING,
        SCRIPT_IGNORED,
        AUTH_IGNORED,
        BODY_UNSUPPORTED_MODE,
        REQUEST_OPTION_IGNORED,
        VARIABLE_DYNAMIC,
        ASSERT_WRONG_TYPE,
        ASSERT_UNKNOWN_KEY,
        ASSERT_STATUS_INVALID,
        ASSERT_UNKNOWN_OPERATOR,
        ASSERT_WRONG_ARGUMENT,
        ASSERT_EMPTY_MATCHER,
        ASSERT_HEADER_NAME_INVALID,
        ASSERT_CAPTURE_NAME_INVALID,
        ASSERT_CAPTURE_SOURCE_INVALID,
        ASSERT_COMPARISON_INVALID,
        ASSERT_SCHEMA_LITE_INVALID,
        ASSERT_REGEX_INVALID,
        VOLATILE_WRONG_TYPE,
        VOLATILE_HEADER_INVALID,
        JSONPATH_MISSING_ROOT,
        JSONPATH_FILTER_UNSUPPORTED,
        JSONPATH_SLICE_UNSUPPORTED,
        JSONPATH_UNION_UNSUPPORTED,
        JSONPATH_FUNCTION_UNSUPPORTED,
        JSONPATH_SYNTAX,
        CONFIG_WRONG_TYPE,
        CONFIG_FIELD_MISSING,
        CONFIG_UNKNOWN_FIELD,
        CONFIG_VERSION_UNSUPPORTED,
        CONFIG_PATTERN_INVALID,
        ENV_WRONG_TYPE,
        ENV_SECRET_IN_COMMITTED_FILE,
        ENV_NOT_FOUND,
        INIT_ROOT_NOT_FOUND,
        INVENTORY_WRONG_TYPE,
        INVENTORY_FIELD_MISSING,
        INVENTORY_UNKNOWN_FIELD,
        INVENTORY_VERSION_UNSUPPORTED,
        INVENTORY_METHOD_INVALID,
        INVENTORY_PATH_INVALID,
        INVENTORY_SOURCE_INVALID,
        INVENTORY_DUPLICATE,
        INVENTORY_SOURCE_NOT_FOUND,
        ADD_ITEM_EXISTS,
        ADD_FOLDER_IS_REQUEST,
        SERVE_BIND_FAILED,
        BUILD_WOULD_OVERWRITE,
        EXPORT_WOULD_OVERWRITE,
        DIFF_NO_RUN_LOG,
        DRIFT_STATUS,
        DRIFT_FIELD_ADDED,
        DRIFT_FIELD_REMOVED,
        DRIFT_TYPE_CHANGED,
        COVERAGE_BELOW_MINIMUM,
        COVERAGE_UNTESTED,
        VARIABLE_UNRESOLVED,
        RUN_FILTER_NO_MATCH,
        RUN_HOST_NOT_ALLOWED,
        RUN_CONFIRMATION_REQUIRED,
        RUN_BODY_UNSUPPORTED,
        RUN_URL_INVALID,
        RUN_HEADER_INVALID,
        CHECK_STATUS,
        CHECK_HEADER,
        CHECK_BODY,
        CHECK_NOT_JSON,
        CHECK_DURATION,
        CHECK_SCHEMA_LITE,
        CHECK_CAPTURE,
        HTTP_CONNECT,
        HTTP_TIMEOUT,
        HTTP_TLS,
        HTTP_OTHER,
        CLI_UNKNOWN_COMMAND,
        CLI_UNKNOWN_OPTION,
        CLI_BAD_VALUE,
        CLI_UNEXPECTED_ARGUMENT,
    ];
}

/// Spec anchors used by diagnostics.
pub mod spec {
    pub const LAYOUT: &str = "SPEC.md#1-project-layout";
    pub const SUPPORTED: &str = "SPEC.md#21-supported-fields";
    pub const PRESERVED: &str = "SPEC.md#22-preserved-but-not-applied";
    pub const X_ASSERT: &str = "SPEC.md#3-x-assert";
    pub const MATCHERS: &str = "SPEC.md#32-matchers";
    pub const CAPTURE: &str = "SPEC.md#34-capture";
    pub const SCHEMA_LITE: &str = "SPEC.md#35-schema_lite";
    pub const VOLATILE: &str = "SPEC.md#41-x-volatile";
    pub const CONFIG: &str = "SPEC.md#5-apiproofjson";
    pub const INVENTORY: &str = "SPEC.md#6-inventoryjson";
    pub const ENVIRONMENTS: &str = "SPEC.md#7-environment-files";
    pub const VARIABLES: &str = "SPEC.md#8-variables-and-precedence";
    pub const JSONPATH: &str = "SPEC.md#9-jsonpath-subset";
    pub const VERSIONING: &str = "SPEC.md#12-versioning-and-changelog";
    pub const LINT: &str = "SPEC.md#13-lint-and-diagnostics";
    pub const RUNNING: &str = "SPEC.md#14-running";
    pub const RECORDING: &str = "SPEC.md#145-recording";
    pub const RUN_LOG: &str = "SPEC.md#146-run-log";
    pub const EXIT_CODES: &str = "SPEC.md#10-exit-codes";
    pub const VIEWER: &str = "SPEC.md#15-viewer";
    pub const INVENTORY_COMMAND: &str = "SPEC.md#161-inventory";
    pub const COVERAGE: &str = "SPEC.md#162-coverage";
    pub const ADD: &str = "SPEC.md#163-add";
    pub const EXPORT_POSTMAN: &str = "SPEC.md#17-postman-export";
    pub const DRIFT: &str = "SPEC.md#181-diff";
    pub const CHECK: &str = "SPEC.md#182-check";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_notation() {
        let item = Loc::default().item(0, "Users").item(2, "Create");
        assert_eq!(item.item_path, "Users/Create");
        assert_eq!(item.item_index, vec![0, 2]);
        let f = item.key("x-assert").key("body").key("$.id").key("lt");
        assert_eq!(f.field, "x-assert.body[\"$.id\"].lt");
        assert_eq!(f.pointer, "/item/0/item/2/x-assert/body/$.id/lt");
        assert_eq!(
            item.key("request").key("header").index(1).field,
            "request.header[1]"
        );
    }

    #[test]
    fn suggestions() {
        assert_eq!(
            did_you_mean("header", &["headers", "body"]),
            Some("headers")
        );
        assert_eq!(did_you_mean("lessthan", &["lt", "lte"]), None);
    }
}
