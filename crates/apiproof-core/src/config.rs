//! `apiproof.json` (docs/SPEC.md §5) and environment files (§7).
//!
//! Both are validated by walking the JSON first, so every problem becomes a
//! diagnostic; the typed value is then read with serde.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::assert::{error_count, parse_path_at};
use crate::diagnostic::{Diagnostic, Loc, codes, did_you_mean, spec};
use crate::json::type_name;

/// The spec version apiproof writes, and the major version it reads.
pub const SPEC_VERSION: &str = "0.1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectConfig {
    pub version: String,
    pub name: String,
    #[serde(default = "default_env")]
    pub default_env: String,
    #[serde(default = "default_allowed_hosts")]
    pub allowed_hosts: Vec<String>,
    #[serde(default)]
    pub redaction: Redaction,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Redaction {
    #[serde(default)]
    pub headers: Vec<String>,
    #[serde(default)]
    pub body_paths: Vec<String>,
    #[serde(default)]
    pub patterns: Vec<String>,
}

fn default_env() -> String {
    "local".into()
}

pub fn default_allowed_hosts() -> Vec<String> {
    vec!["localhost".into(), "127.0.0.1".into(), "[::1]".into()]
}

impl ProjectConfig {
    /// The config `apiproof init` writes.
    pub fn new(name: &str) -> Self {
        ProjectConfig {
            version: SPEC_VERSION.into(),
            name: name.into(),
            default_env: default_env(),
            allowed_hosts: default_allowed_hosts(),
            redaction: Redaction::default(),
        }
    }
}

const CONFIG_KEYS: &[&str] = &[
    "version",
    "name",
    "default_env",
    "allowed_hosts",
    "redaction",
];
const REDACTION_KEYS: &[&str] = &["headers", "body_paths", "patterns"];

/// Validates `apiproof.json`. Returns the config only if there were no errors.
pub fn parse_config(v: &Value) -> (Option<ProjectConfig>, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let loc = Loc::default();
    let Some(obj) = v.as_object() else {
        diags.push(config_type(
            &loc,
            "object",
            v,
            r#"apiproof.json is an object such as {"version": "0.1", "name": "My API"}"#,
        ));
        return (None, diags);
    };
    for key in ["version", "name"] {
        match obj.get(key) {
            None => diags.push(
                Diagnostic::error(
                    codes::CONFIG_FIELD_MISSING,
                    format!("apiproof.json has no `{key}`"),
                )
                .at(&loc.key(key))
                .expected("a string")
                .hint(if key == "version" {
                    format!("add \"version\": \"{SPEC_VERSION}\"")
                } else {
                    r#"add "name": "My API""#.to_string()
                })
                .spec(spec::CONFIG),
            ),
            Some(Value::String(_)) => {}
            Some(other) => diags.push(config_type(
                &loc.key(key),
                "string",
                other,
                &format!("use \"{key}\": \"...\""),
            )),
        }
    }
    if let Some(Value::String(version)) = obj.get("version") {
        check_version(
            version,
            &loc.key("version"),
            VersionedFile::CONFIG,
            &mut diags,
        );
    }
    if let Some(v) = obj.get("default_env")
        && !v.is_string()
    {
        diags.push(config_type(
            &loc.key("default_env"),
            "string",
            v,
            r#"use "default_env": "local""#,
        ));
    }
    if let Some(v) = obj.get("allowed_hosts") {
        string_list(
            v,
            &loc.key("allowed_hosts"),
            r#"["localhost", "127.0.0.1", "[::1]"]"#,
            &mut diags,
        );
    }
    if let Some(v) = obj.get("redaction") {
        let at = loc.key("redaction");
        match v.as_object() {
            None => diags.push(config_type(
                &at,
                "object",
                v,
                r#"use "redaction": {"headers": [], "body_paths": [], "patterns": []}"#,
            )),
            Some(r) => {
                for (k, val) in r {
                    let kat = at.key(k);
                    match k.as_str() {
                        "headers" => {
                            string_list(val, &kat, r#"["X-Api-Key"]"#, &mut diags);
                        }
                        "patterns" => {
                            if string_list(val, &kat, r#"["sk_live_[A-Za-z0-9]{24}"]"#, &mut diags)
                            {
                                check_patterns(val, &kat, &mut diags);
                            }
                        }
                        "body_paths" => {
                            if string_list(val, &kat, r#"["$.password"]"#, &mut diags) {
                                for (i, p) in val.as_array().into_iter().flatten().enumerate() {
                                    parse_path_at(
                                        p.as_str().unwrap_or_default(),
                                        &kat.index(i),
                                        &mut diags,
                                    );
                                }
                            }
                        }
                        other => diags.push(unknown_field(&kat, other, REDACTION_KEYS)),
                    }
                }
            }
        }
    }
    for key in obj.keys() {
        if !CONFIG_KEYS.contains(&key.as_str()) {
            diags.push(unknown_field(&loc.key(key), key, CONFIG_KEYS));
        }
    }
    if error_count(&diags) > 0 {
        return (None, diags);
    }
    let config = serde_json::from_value(v.clone()).ok();
    (config, diags)
}

/// Every `redaction.patterns` entry must compile, because a pattern that
/// can't run would let secrets through.
fn check_patterns(patterns: &Value, loc: &Loc, diags: &mut Vec<Diagnostic>) {
    for (index, pattern) in patterns.as_array().into_iter().flatten().enumerate() {
        let text = pattern.as_str().unwrap_or_default();
        if let Err(error) = regex_lite::Regex::new(text) {
            diags.push(pattern_invalid_error(
                pattern,
                &error.to_string(),
                &loc.index(index),
            ));
        }
    }
}

fn pattern_invalid_error(pattern: &Value, reason: &str, loc: &Loc) -> Diagnostic {
    let first_line = reason.lines().find(|line| !line.trim().is_empty());
    Diagnostic::error(
        codes::CONFIG_PATTERN_INVALID,
        "a `redaction.patterns` entry doesn't compile",
    )
    .at(loc)
    .expected("a valid regex-lite pattern")
    .found(pattern)
    .hint(format!(
        "{}; in JSON, a literal backslash is written `\\\\` (e.g. \"sk_[0-9a-f]{{32}}\")",
        first_line.unwrap_or(reason).trim()
    ))
    .spec(spec::CONFIG)
}

/// A file that carries a spec `version`: its name, for messages, and the
/// code its version problems are reported under.
#[derive(Debug, Clone, Copy)]
pub(crate) struct VersionedFile {
    pub name: &'static str,
    pub code: &'static str,
}

impl VersionedFile {
    pub(crate) const CONFIG: VersionedFile = VersionedFile {
        name: "apiproof.json",
        code: codes::CONFIG_VERSION_UNSUPPORTED,
    };
}

/// Refuses a newer major version (SPEC §12).
pub(crate) fn check_version(
    version: &str,
    loc: &Loc,
    file: VersionedFile,
    diags: &mut Vec<Diagnostic>,
) {
    let major = |s: &str| s.split('.').next().and_then(|m| m.parse::<u64>().ok());
    let ours = major(SPEC_VERSION).expect("valid");
    match major(version) {
        Some(m) if m <= ours && version.split('.').count() == 2 => {}
        Some(m) if m > ours => diags.push(newer_version_error(version, loc, file, ours)),
        _ => diags.push(version_format_error(version, loc, file)),
    }
}

fn newer_version_error(version: &str, loc: &Loc, file: VersionedFile, ours: u64) -> Diagnostic {
    let name = file.name;
    Diagnostic::error(
        file.code,
        format!("{name} was written for spec {version}, newer than this apiproof understands ({SPEC_VERSION})"),
    )
    .at(loc)
    .expected(format!("a {ours}.x version"))
    .found_str(version)
    .hint("upgrade apiproof")
    .spec(spec::VERSIONING)
}

fn version_format_error(version: &str, loc: &Loc, file: VersionedFile) -> Diagnostic {
    Diagnostic::error(
        file.code,
        format!("`version` {version:?} is not MAJOR.MINOR"),
    )
    .at(loc)
    .expected("a version such as \"0.1\"")
    .found_str(version)
    .hint(format!("use \"version\": \"{SPEC_VERSION}\""))
    .spec(spec::VERSIONING)
}

fn config_type(loc: &Loc, expected: &str, found: &Value, hint: &str) -> Diagnostic {
    let what = if loc.field.is_empty() {
        "apiproof.json".to_string()
    } else {
        format!("`{}`", loc.field)
    };
    Diagnostic::error(
        codes::CONFIG_WRONG_TYPE,
        format!("{what} must be {expected}, not {}", type_name(found)),
    )
    .at(loc)
    .expected(expected.to_string())
    .found(found)
    .hint(hint.to_string())
    .spec(spec::CONFIG)
}

fn unknown_field(loc: &Loc, key: &str, known: &[&str]) -> Diagnostic {
    let d = Diagnostic::warning(
        codes::CONFIG_UNKNOWN_FIELD,
        format!("unknown field {key:?} is ignored"),
    )
    .at(loc)
    .expected(format!("one of: {}", known.join(", ")))
    .found_str(key)
    .spec(spec::CONFIG);
    match did_you_mean(key, known) {
        Some(s) => d.hint(format!("did you mean {s:?}?")),
        None => d.hint("remove it, or check the spelling against SPEC.md §5"),
    }
}

/// Checks for an array of strings; returns whether it was one.
fn string_list(v: &Value, loc: &Loc, example: &str, diags: &mut Vec<Diagnostic>) -> bool {
    let ok = v.as_array().is_some_and(|a| a.iter().all(Value::is_string));
    if !ok {
        diags.push(config_type(
            loc,
            "array of strings",
            v,
            &format!("for example {example}"),
        ));
    }
    ok
}

/// A Postman environment file, or its `.secrets.json` companion.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Environment {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub values: Vec<EnvValue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EnvValue {
    pub key: String,
    #[serde(default, deserialize_with = "value_as_text")]
    pub value: String,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
}

fn enabled_default() -> bool {
    true
}

fn value_as_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Null => String::new(),
        Value::String(s) => s,
        other => other.to_string(),
    })
}

/// Validates an environment file. `is_secrets_file` is true for
/// `*.secrets.json`. Returns the environment only if there were no errors.
pub fn parse_environment(
    file: &Value,
    is_secrets_file: bool,
) -> (Option<Environment>, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let root = Loc::default();

    let env = match file.as_object() {
        Some(env) => env,
        None => {
            diags.push(env_wrong_type(
                &root,
                "object",
                file,
                r#"use {"name": "local", "values": [{"key": "base_url", "value": "http://localhost:8080", "enabled": true}]}"#,
            ));
            return (None, diags);
        }
    };

    check_env_name(env, &root, &mut diags);
    check_env_values(env, &root, is_secrets_file, &mut diags);

    if error_count(&diags) > 0 {
        return (None, diags);
    }
    let environment = serde_json::from_value(file.clone()).ok();
    (environment, diags)
}

/// `name` is optional, but must be a string when present.
fn check_env_name(env: &Map<String, Value>, root: &Loc, diags: &mut Vec<Diagnostic>) {
    match env.get("name") {
        None | Some(Value::String(_)) => {}
        Some(other) => diags.push(env_wrong_type(
            &root.key("name"),
            "string",
            other,
            r#"use "name": "local""#,
        )),
    }
}

/// `values` is optional, but must be an array of entries when present.
fn check_env_values(
    env: &Map<String, Value>,
    root: &Loc,
    is_secrets_file: bool,
    diags: &mut Vec<Diagnostic>,
) {
    let values_loc = root.key("values");
    let entries = match env.get("values") {
        None => return,
        Some(Value::Array(entries)) => entries,
        Some(other) => {
            diags.push(env_wrong_type(
                &values_loc,
                "array",
                other,
                r#"use "values": [{"key": "base_url", "value": "..."}]"#,
            ));
            return;
        }
    };

    for (index, entry) in entries.iter().enumerate() {
        check_env_entry(entry, &values_loc.index(index), is_secrets_file, diags);
    }
}

/// One entry of `values`: `{"key": "...", "value": ..., "enabled": true}`.
fn check_env_entry(entry: &Value, loc: &Loc, is_secrets_file: bool, diags: &mut Vec<Diagnostic>) {
    let fields = match entry.as_object() {
        Some(fields) => fields,
        None => {
            diags.push(env_wrong_type(
                loc,
                "object",
                entry,
                r#"use {"key": "name", "value": "...", "enabled": true}"#,
            ));
            return;
        }
    };

    match fields.get("key") {
        Some(Value::String(_)) => {}
        Some(other) => diags.push(env_wrong_type(
            &loc.key("key"),
            "string",
            other,
            r#"use "key": "name""#,
        )),
        None => diags.push(
            Diagnostic::error(codes::ENV_WRONG_TYPE, "environment value has no `key`")
                .at(loc)
                .expected(r#"{"key": "name", "value": "..."}"#)
                .found(entry)
                .hint(r#"add "key": "<name>""#)
                .spec(spec::ENVIRONMENTS),
        ),
    }

    match fields.get("enabled") {
        None | Some(Value::Bool(_)) => {}
        Some(other) => diags.push(env_wrong_type(
            &loc.key("enabled"),
            "boolean",
            other,
            r#"use "enabled": true"#,
        )),
    }

    if !is_secrets_file {
        warn_if_secret_is_committed(fields, loc, diags);
    }
}

/// Secret values belong in the gitignored `.secrets.json` file. A secret
/// with a non-empty value in the committed file gets a warning.
fn warn_if_secret_is_committed(
    fields: &Map<String, Value>,
    loc: &Loc,
    diags: &mut Vec<Diagnostic>,
) {
    let is_secret = fields.get("type").and_then(Value::as_str) == Some("secret");
    let has_value = match fields.get("value") {
        None | Some(Value::Null) => false,
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    };
    if !is_secret || !has_value {
        return;
    }

    let key = fields.get("key").and_then(Value::as_str).unwrap_or("?");
    diags.push(
        Diagnostic::warning(
            codes::ENV_SECRET_IN_COMMITTED_FILE,
            format!("secret {key:?} has a value in a committed environment file"),
        )
        .at(&loc.key("value"))
        .hint(format!(
            "move {key:?} to the matching .secrets.json file (gitignored) and remove its value here"
        ))
        .spec(spec::ENVIRONMENTS),
    );
}

/// An `env.wrong_type` error: `found` has the wrong JSON type at `loc`.
fn env_wrong_type(loc: &Loc, expected: &str, found: &Value, hint: &str) -> Diagnostic {
    let what = if loc.field.is_empty() {
        "the environment".to_string()
    } else {
        format!("`{}`", loc.field)
    };
    Diagnostic::error(
        codes::ENV_WRONG_TYPE,
        format!("{what} must be {expected}, not {}", type_name(found)),
    )
    .at(loc)
    .expected(expected.to_string())
    .found(found)
    .hint(hint.to_string())
    .spec(spec::ENVIRONMENTS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn codes_of(d: &[Diagnostic]) -> Vec<&'static str> {
        d.iter().map(|d| d.code).collect()
    }

    #[test]
    fn config_defaults_and_errors() {
        let (c, d) = parse_config(&json!({ "version": "0.1", "name": "x" }));
        assert!(d.is_empty());
        assert_eq!(c.unwrap().allowed_hosts, default_allowed_hosts());

        let (c, d) = parse_config(
            &json!({ "version": "1.0", "allowed_host": [], "redaction": { "body_paths": ["password"] } }),
        );
        assert!(c.is_none());
        assert_eq!(
            codes_of(&d),
            vec![
                codes::CONFIG_FIELD_MISSING,
                codes::CONFIG_VERSION_UNSUPPORTED,
                codes::JSONPATH_MISSING_ROOT,
                codes::CONFIG_UNKNOWN_FIELD
            ]
        );
        assert_eq!(
            d[3].hint.as_deref(),
            Some("did you mean \"allowed_hosts\"?")
        );
    }

    #[test]
    fn redaction_patterns_must_compile() {
        let (config, diags) = parse_config(&json!({
            "version": "0.1",
            "name": "x",
            "redaction": { "patterns": ["sk_[a-z]+", "([unclosed"] }
        }));
        assert!(config.is_none());
        assert_eq!(codes_of(&diags), vec![codes::CONFIG_PATTERN_INVALID]);
        assert_eq!(diags[0].field, "redaction.patterns[1]");
    }

    #[test]
    fn init_config_serializes_in_spec_order() {
        let v = serde_json::to_value(ProjectConfig::new("x")).unwrap();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, CONFIG_KEYS);
    }

    #[test]
    fn environments() {
        let (e, d) = parse_environment(
            &json!({ "name": "local", "values": [{ "key": "n", "value": 3, "enabled": false }] }),
            false,
        );
        assert!(d.is_empty());
        let e = e.unwrap();
        assert_eq!(e.values[0].value, "3");
        assert!(!e.values[0].enabled);

        let (_, d) = parse_environment(
            &json!({ "values": [{ "key": "pw", "value": "x", "type": "secret" }] }),
            false,
        );
        assert_eq!(codes_of(&d), vec![codes::ENV_SECRET_IN_COMMITTED_FILE]);
        let (_, d) = parse_environment(&json!({ "values": [{ "value": "x" }] }), true);
        assert_eq!(codes_of(&d), vec![codes::ENV_WRONG_TYPE]);
    }
}
