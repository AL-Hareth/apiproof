//! Redaction (docs/SPEC.md §5): what has to be removed before anything is
//! written to disk or printed.
//!
//! A [`Redactor`] does two things, in this order:
//!
//! 1. **Structural redaction.** Values of sensitive headers (`Authorization`,
//!    `Cookie`, … plus `redaction.headers`) and of `redaction.body_paths`
//!    become `"<redacted>"`.
//! 2. **Masking.** Every known secret string, and every match of
//!    `redaction.patterns`, is replaced with `<redacted>` wherever it appears.
//!
//! Known secrets are the values from the environment's secrets file, the
//! values of variables used inside sensitive request headers
//! (`Authorization: Bearer {{token}}` makes `token` secret), and the values
//! of sensitive headers actually sent or received. Masking with them catches
//! the same token in a login response body, an echoed header or a URL.

use regex_lite::Regex;
use serde_json::Value;

use crate::config::Redaction;
use crate::jsonpath::JsonPath;
use crate::model::Collection;
use crate::vars::{Scope, references};

/// The replacement for every redacted value.
pub const REDACTED: &str = "<redacted>";

/// Headers that are always redacted (SPEC §5), lower-case.
const ALWAYS_REDACTED_HEADERS: &[&str] = &[
    "authorization",
    "cookie",
    "set-cookie",
    "proxy-authorization",
];

/// Shortest learned or header-derived secret that is masked everywhere.
/// Shorter values (`1`, `abc`) would garble unrelated text; they are still
/// redacted where they appear as a sensitive header.
const MIN_LEARNED_SECRET_LEN: usize = 8;

/// Authorization schemes whose credential is also learned on its own.
const CREDENTIAL_SCHEMES: &[&str] = &["bearer", "basic", "token"];

/// Everything needed to redact one run's output.
#[derive(Debug, Clone, Default)]
pub struct Redactor {
    /// Lower-case header names whose values are redacted.
    header_names: Vec<String>,
    body_paths: Vec<JsonPath>,
    patterns: Vec<Regex>,
    /// Secret strings, longest first, so a longer secret is masked before a
    /// shorter one inside it.
    secrets: Vec<String>,
}

impl Redactor {
    /// A redactor for the project's `redaction` rules. Lint has already
    /// checked that every path parses and every pattern compiles; anything
    /// that doesn't is skipped.
    pub fn new(config: &Redaction) -> Redactor {
        let mut header_names: Vec<String> = ALWAYS_REDACTED_HEADERS
            .iter()
            .map(|name| name.to_string())
            .collect();
        for name in &config.headers {
            header_names.push(name.to_ascii_lowercase());
        }
        Redactor {
            header_names,
            body_paths: config
                .body_paths
                .iter()
                .filter_map(|path| JsonPath::parse(path).ok())
                .collect(),
            patterns: config
                .patterns
                .iter()
                .filter_map(|pattern| Regex::new(pattern).ok())
                .collect(),
            secrets: Vec::new(),
        }
    }

    /// Adds a secret string to mask everywhere. Empty strings are ignored.
    pub fn add_secret(&mut self, value: &str) {
        if value.is_empty() || self.secrets.iter().any(|known| known == value) {
            return;
        }
        self.secrets.push(value.to_string());
        self.secrets
            .sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    }

    /// Adds the secrets file values and the values of variables used in
    /// sensitive request headers anywhere in the collection.
    /// `final_scope` is the scope at the end of the run, so captured values
    /// (such as a login token) are included.
    pub fn add_run_secrets(&mut self, collection: &Collection, scope: &Scope, final_scope: &Scope) {
        for value in scope.secret_values() {
            self.add_secret(&value);
        }
        for name in self.header_variable_names(collection) {
            if let Some(value) = final_scope.get(&name) {
                self.add_learned_secret(value);
            }
        }
    }

    /// Learns the values of sensitive headers that were sent or received,
    /// plus the credential part of `Bearer`/`Basic`/`Token` values.
    pub fn learn_from_headers(&mut self, headers: &[(String, String)]) {
        for (name, value) in headers {
            if !self.is_redacted_header(name) {
                continue;
            }
            self.add_learned_secret(value.trim());
            if let Some(credential) = credential_part(value) {
                self.add_learned_secret(credential);
            }
        }
    }

    /// Adds a secret found during the run, if it is long enough to mask
    /// safely (see [`MIN_LEARNED_SECRET_LEN`]).
    fn add_learned_secret(&mut self, value: &str) {
        if value.chars().count() >= MIN_LEARNED_SECRET_LEN {
            self.add_secret(value);
        }
    }

    /// Whether a header's value is redacted (case-insensitive).
    pub fn is_redacted_header(&self, name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        self.header_names.contains(&lower)
    }

    /// Sets the value of every sensitive header to `"<redacted>"`.
    pub fn redact_headers(&self, headers: &mut [(String, String)]) {
        for (name, value) in headers.iter_mut() {
            if self.is_redacted_header(name) {
                *value = REDACTED.to_string();
            }
        }
    }

    /// Sets every value matched by `redaction.body_paths` to `"<redacted>"`.
    pub fn redact_body(&self, body: &mut Value) {
        let replacement = Value::from(REDACTED);
        for path in &self.body_paths {
            path.replace_all(body, &replacement);
        }
    }

    /// `text` with every secret, then every pattern match, replaced by
    /// `<redacted>`.
    pub fn mask_text(&self, text: &str) -> String {
        let mut masked = text.to_string();
        for secret in &self.secrets {
            if masked.contains(secret.as_str()) {
                masked = masked.replace(secret.as_str(), REDACTED);
            }
        }
        for pattern in &self.patterns {
            masked = pattern.replace_all(&masked, REDACTED).into_owned();
        }
        masked
    }

    /// Masks every string value in a JSON value. Object keys are left
    /// alone: they name fields, and masking them would garble the shape.
    pub fn mask_value(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.mask_text(text),
            Value::Array(elements) => {
                for element in elements {
                    self.mask_value(element);
                }
            }
            Value::Object(fields) => {
                for child in fields.values_mut() {
                    self.mask_value(child);
                }
            }
            _ => {}
        }
    }

    /// Names of the variables used in the values of sensitive request
    /// headers, in document order.
    fn header_variable_names(&self, collection: &Collection) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for item in collection.requests() {
            for header in &item.request.headers {
                if !self.is_redacted_header(&header.key) {
                    continue;
                }
                for reference in references(&header.value) {
                    if !names.contains(&reference.name) {
                        names.push(reference.name);
                    }
                }
            }
        }
        names
    }
}

/// `abc` in `Bearer abc` (scheme matched case-insensitively).
fn credential_part(value: &str) -> Option<&str> {
    let (scheme, credential) = value.trim().split_once(' ')?;
    let credential = credential.trim();
    let known = CREDENTIAL_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str());
    if known && !credential.is_empty() {
        Some(credential)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse_collection;
    use serde_json::json;

    fn redaction(headers: &[&str], body_paths: &[&str], patterns: &[&str]) -> Redaction {
        let strings = |list: &[&str]| list.iter().map(|text| text.to_string()).collect();
        Redaction {
            headers: strings(headers),
            body_paths: strings(body_paths),
            patterns: strings(patterns),
        }
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn redacts_built_in_and_configured_headers() {
        let redactor = Redactor::new(&redaction(&["X-Api-Key"], &[], &[]));
        let mut headers = pairs(&[
            ("authorization", "Bearer t"),
            ("Set-Cookie", "s=1"),
            ("x-api-key", "k"),
            ("Content-Type", "application/json"),
        ]);
        redactor.redact_headers(&mut headers);
        let values: Vec<&str> = headers.iter().map(|(_, value)| value.as_str()).collect();
        assert_eq!(values, [REDACTED, REDACTED, REDACTED, "application/json"]);
    }

    #[test]
    fn redacts_body_paths() {
        let redactor = Redactor::new(&redaction(&[], &["$.password", "$..access_token"], &[]));
        let mut body = json!({ "password": "p", "user": { "access_token": "a" }, "name": "ada" });
        redactor.redact_body(&mut body);
        assert_eq!(
            body,
            json!({ "password": REDACTED, "user": { "access_token": REDACTED }, "name": "ada" })
        );
    }

    #[test]
    fn masks_patterns_and_secrets_longest_first() {
        let mut redactor = Redactor::new(&redaction(&[], &[], &["sk_live_[a-z]+"]));
        redactor.add_secret("abc");
        redactor.add_secret("abcdef");
        assert_eq!(
            redactor.mask_text("x abcdef y abc z sk_live_key"),
            "x <redacted> y <redacted> z <redacted>"
        );
    }

    #[test]
    fn learns_bearer_credentials_from_sent_headers() {
        let mut redactor = Redactor::new(&Redaction::default());
        redactor.learn_from_headers(&pairs(&[
            ("Authorization", "Bearer tok-12345"),
            ("Accept", "application/json"),
            ("Cookie", "short"),
        ]));
        let mut body = json!({ "token": "tok-12345", "accept": "application/json", "c": "short" });
        redactor.mask_value(&mut body);
        // `short` is too short to mask everywhere; it is only redacted as a header.
        assert_eq!(
            body,
            json!({ "token": REDACTED, "accept": "application/json", "c": "short" })
        );
    }

    #[test]
    fn variables_in_sensitive_headers_are_secrets() {
        let (collection, _) = parse_collection(&json!({
            "info": { "name": "t" },
            "item": [{
                "name": "me",
                "request": {
                    "url": "{{base_url}}/me",
                    "header": [
                        { "key": "Authorization", "value": "Bearer {{token}}" },
                        { "key": "Accept", "value": "{{accept}}" }
                    ]
                }
            }]
        }));
        let mut final_scope = Scope::default();
        final_scope.set_captured("token", "tok-99999");
        final_scope.set_environment("accept", "application/json");
        let mut redactor = Redactor::new(&Redaction::default());
        redactor.add_run_secrets(&collection.unwrap(), &Scope::default(), &final_scope);
        assert_eq!(
            redactor.mask_text("{\"token\":\"tok-99999\",\"a\":\"application/json\"}"),
            "{\"token\":\"<redacted>\",\"a\":\"application/json\"}"
        );
    }

    #[test]
    fn masks_values_but_not_keys() {
        let mut redactor = Redactor::new(&Redaction::default());
        redactor.add_secret("s3cret");
        let mut value = json!({ "b": 1, "s3cret": "s3cret", "a": ["s3cret"] });
        redactor.mask_value(&mut value);
        assert_eq!(
            value,
            json!({ "b": 1, "s3cret": REDACTED, "a": [REDACTED] })
        );
    }
}
