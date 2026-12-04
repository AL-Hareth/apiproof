//! Running a [`RunPlan`] (docs/SPEC.md §14): each selected item in document
//! order, with captures passed forward.
//!
//! For each item: resolve its variables, check the URL and host, send the
//! request, check the response against `x-assert`, and store captures.
//! Nothing that fails before sending is ever sent. `--bail` stops after the
//! first item that fails; the rest are reported as not run. Secret values
//! are masked in the report before it is returned.
//!
//! Besides the report, a run returns every request/response pair it saw
//! ([`Exchange`]) and the final variable scope, for recording and the run
//! log (see [`crate::save`]). Those still hold secrets, and must go through
//! a [`crate::redact::Redactor`] before anything is written.

use std::time::Instant;

use crate::assert::Assert;
use crate::check::{CheckResult, Response, check_response};
use crate::diagnostic::{Diagnostic, Loc, codes, spec};
use crate::http::{BuildError, Client, NetworkError, Prepared, form_encode};
use crate::model::{Body, RequestItem};
use crate::report::{ItemFailure, ItemResult, Outcome, RunReport};
use crate::runner::{RunPlan, host_not_allowed_error, item_loc, parse_url, url_invalid_error};
use crate::safety::{host_allowed, needs_confirmation};
use crate::vars::Scope;

/// One request that got a response. Holds unredacted data; never write it
/// as is.
#[derive(Debug, Clone)]
pub struct Exchange {
    pub item_index: Vec<usize>,
    pub request: Prepared,
    pub response: Response,
}

/// Everything a run produced.
#[derive(Debug, Clone)]
pub struct RunOutput {
    /// The report, with secrets-file values already masked.
    pub report: RunReport,
    /// Every request that got a response, in run order.
    pub exchanges: Vec<Exchange>,
    /// The variable scope at the end of the run, captures included.
    pub final_scope: Scope,
}

/// What changes as the run goes: variables (captures) and the exchanges
/// seen so far.
struct RunState {
    scope: Scope,
    exchanges: Vec<Exchange>,
}

/// Runs every selected item. `confirmed` is true when the user agreed to
/// the plan's [`RunPlan::confirmations`] (or passed `--yes`).
pub async fn execute(plan: &RunPlan, confirmed: bool) -> RunOutput {
    let started = Instant::now();
    let secrets = plan.scope.secret_values();
    let mut state = RunState {
        scope: plan.scope.clone(),
        exchanges: Vec::new(),
    };
    let mut results = Vec::new();
    let client = Client::new(&plan.http_options());
    let mut stopped = false;
    for item in &plan.items {
        let result = if stopped {
            not_run(item)
        } else {
            let context = ItemContext {
                plan,
                confirmed: confirmed || plan.options.yes,
            };
            run_item(&context, &client, item, &mut state).await
        };
        stopped = stopped || (plan.options.bail && is_failure(result.outcome));
        results.push(locate_failures(plan, result));
    }
    let duration_ms = started.elapsed().as_millis() as u64;
    let mut report = RunReport::new(
        plan.collection_name.clone(),
        plan.env_name.clone(),
        results,
        duration_ms,
    );
    report.warnings = plan.warnings.clone();
    report.mask_secrets(&secrets);
    RunOutput {
        report,
        exchanges: state.exchanges,
        final_scope: state.scope,
    }
}

/// What every item needs to know about the run.
struct ItemContext<'a> {
    plan: &'a RunPlan,
    confirmed: bool,
}

fn is_failure(outcome: Outcome) -> bool {
    matches!(outcome, Outcome::Failed | Outcome::NetworkError)
}

fn not_run(item: &RequestItem) -> ItemResult {
    let mut result = empty_result(item);
    result.outcome = Outcome::NotRun;
    result
}

/// A result with nothing filled in yet; the outcome defaults to failed.
fn empty_result(item: &RequestItem) -> ItemResult {
    ItemResult {
        item_path: item.path.clone(),
        item_index: item.index.clone(),
        outcome: Outcome::Failed,
        method: item.request.method.clone(),
        url: None,
        status: None,
        duration_ms: None,
        captured: Vec::new(),
        failures: Vec::new(),
        example: None,
    }
}

/// Gives every failure its file, line and column in `collection.json`.
fn locate_failures(plan: &RunPlan, mut result: ItemResult) -> ItemResult {
    for failure in &mut result.failures {
        failure.diagnostic = plan.locate(failure.diagnostic.clone());
    }
    result
}

/// Runs one item: prepare, check safety, send, check the response.
async fn run_item(
    context: &ItemContext<'_>,
    client: &Result<Client, NetworkError>,
    item: &RequestItem,
    state: &mut RunState,
) -> ItemResult {
    let mut result = empty_result(item);
    let loc = item_loc(item);
    let prepared = match prepare(item, &state.scope, &loc) {
        Ok(prepared) => prepared,
        Err(problems) => return failed(result, problems),
    };
    result.url = Some(prepared.url.to_string());
    if let Err(problem) = check_safety(context, &prepared, &loc) {
        return failed(result, vec![*problem]);
    }
    let client = match client {
        Ok(client) => client,
        Err(error) => return network_failed(result, network_error(error, &prepared, &loc)),
    };
    if let Err(error) = client.validate(&prepared) {
        return failed(result, vec![build_error(&error, &loc)]);
    }
    let response = match client.send(&prepared).await {
        Ok(response) => response,
        Err(error) => return network_failed(result, network_error(&error, &prepared, &loc)),
    };
    result.status = Some(response.status);
    result.duration_ms = Some(response.duration_ms);
    let default_assert = Assert::default();
    let assert = item.x_assert.as_ref().unwrap_or(&default_assert);
    let checked = check_response(assert, &response, &state.scope, &loc);
    let result = apply_check(result, checked, &mut state.scope);
    state.exchanges.push(Exchange {
        item_index: item.index.clone(),
        request: prepared,
        response,
    });
    result
}

/// Stores captures and records failures from checking the response.
fn apply_check(mut result: ItemResult, checked: CheckResult, scope: &mut Scope) -> ItemResult {
    for (name, value) in &checked.captured {
        scope.set_captured(name, value);
        result.captured.push(name.clone());
    }
    result.failures = checked
        .failures
        .into_iter()
        .map(|failure| ItemFailure {
            diagnostic: failure.diagnostic,
            diff: failure.diff,
        })
        .collect();
    result.outcome = if result.failures.is_empty() {
        Outcome::Passed
    } else {
        Outcome::Failed
    };
    result
}

fn failed(mut result: ItemResult, problems: Vec<Diagnostic>) -> ItemResult {
    result.outcome = Outcome::Failed;
    result.failures = problems.into_iter().map(without_diff).collect();
    result
}

fn network_failed(mut result: ItemResult, problem: Diagnostic) -> ItemResult {
    result.outcome = Outcome::NetworkError;
    result.failures = vec![without_diff(problem)];
    result
}

fn without_diff(diagnostic: Diagnostic) -> ItemFailure {
    ItemFailure {
        diagnostic,
        diff: Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// preparing the request
// ---------------------------------------------------------------------------

/// Resolves the request's variables into something ready to send. Reports
/// every unresolved variable, an unsupported body mode or an invalid URL.
fn prepare(item: &RequestItem, scope: &Scope, loc: &Loc) -> Result<Prepared, Vec<Diagnostic>> {
    let request_loc = loc.key("request");
    if let Some(Body::Unsupported { mode }) = &item.request.body {
        return Err(vec![body_unsupported_error(mode, &request_loc)]);
    }
    let mut problems = Vec::new();
    let mut resolve = |text: &str, field_loc: Loc| match scope.resolve(text) {
        Ok(resolved) => resolved,
        Err(names) => {
            problems.push(runtime_unresolved_error(&names, &field_loc));
            String::new()
        }
    };
    let raw_url = resolve(&item.request.url.raw, request_loc.key("url"));
    let headers = resolve_headers(item, &request_loc, &mut resolve);
    let body = resolve_body(item, &request_loc, &mut resolve);
    if !problems.is_empty() {
        return Err(problems);
    }
    let url = match parse_url(&raw_url) {
        Ok(url) => url,
        Err(reason) => {
            return Err(vec![url_invalid_error(
                &raw_url,
                &reason,
                &request_loc.key("url"),
            )]);
        }
    };
    Ok(Prepared {
        method: item.request.method.clone(),
        url,
        headers: with_content_type(headers, item.request.body.as_ref()),
        body,
    })
}

/// Enabled headers with their keys and values resolved.
fn resolve_headers(
    item: &RequestItem,
    request_loc: &Loc,
    resolve: &mut impl FnMut(&str, Loc) -> String,
) -> Vec<(String, String)> {
    let mut headers = Vec::new();
    for (index, header) in item.request.headers.iter().enumerate() {
        if header.disabled {
            continue;
        }
        let header_loc = request_loc.key("header").index(index);
        let key = resolve(&header.key, header_loc.key("key"));
        let value = resolve(&header.value, header_loc.key("value"));
        headers.push((key, value));
    }
    headers
}

/// The body bytes: the raw text, or enabled urlencoded pairs.
fn resolve_body(
    item: &RequestItem,
    request_loc: &Loc,
    resolve: &mut impl FnMut(&str, Loc) -> String,
) -> Option<Vec<u8>> {
    let body_loc = request_loc.key("body");
    match &item.request.body {
        Some(Body::Raw { raw, .. }) => Some(resolve(raw, body_loc.key("raw")).into_bytes()),
        Some(Body::UrlEncoded(entries)) => {
            let mut pairs = Vec::new();
            for (index, entry) in entries.iter().enumerate() {
                if entry.disabled {
                    continue;
                }
                let entry_loc = body_loc.key("urlencoded").index(index);
                let key = resolve(&entry.key, entry_loc.key("key"));
                let value = resolve(&entry.value, entry_loc.key("value"));
                pairs.push(format!("{}={}", form_encode(&key), form_encode(&value)));
            }
            Some(pairs.join("&").into_bytes())
        }
        Some(Body::Unsupported { .. }) | None => None,
    }
}

/// Adds a `Content-Type` for JSON raw bodies and urlencoded bodies when the
/// request doesn't set one (SPEC §2.1).
pub(crate) fn with_content_type(
    mut headers: Vec<(String, String)>,
    body: Option<&Body>,
) -> Vec<(String, String)> {
    let has_content_type = headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("content-type"));
    if has_content_type {
        return headers;
    }
    let content_type = match body {
        Some(Body::Raw {
            language: Some(language),
            ..
        }) if language == "json" => "application/json",
        Some(Body::UrlEncoded(_)) => "application/x-www-form-urlencoded",
        _ => return headers,
    };
    headers.push(("Content-Type".to_string(), content_type.to_string()));
    headers
}

fn body_unsupported_error(mode: &str, request_loc: &Loc) -> Diagnostic {
    Diagnostic::error(
        codes::RUN_BODY_UNSUPPORTED,
        format!("body mode {mode:?} can't be sent yet, so the item wasn't run"),
    )
    .at(&request_loc.key("body").key("mode"))
    .expected("body mode \"raw\" or \"urlencoded\"")
    .found_str(mode)
    .hint("send the data as a raw JSON body, or skip this item with --folder/--item")
    .spec(spec::PRESERVED)
}

fn runtime_unresolved_error(names: &[String], loc: &Loc) -> Diagnostic {
    let list: Vec<String> = names.iter().map(|name| format!("{{{{{name}}}}}")).collect();
    Diagnostic::error(
        codes::VARIABLE_UNRESOLVED,
        format!(
            "unresolved variable {} in {}, so the request wasn't sent",
            list.join(", "),
            loc.field
        ),
    )
    .at(loc)
    .expected("a value from an earlier capture")
    .found_str(&list.join(", "))
    .hint("the item that captures it failed or didn't capture it; fix that item first")
    .spec(spec::VARIABLES)
}

// ---------------------------------------------------------------------------
// safety and sending
// ---------------------------------------------------------------------------

/// The resolved host must be allowed, and unsafe methods to non-local hosts
/// must be confirmed. These repeat the preflight for URLs that depended on
/// a capture.
fn check_safety(
    context: &ItemContext<'_>,
    prepared: &Prepared,
    loc: &Loc,
) -> Result<(), Box<Diagnostic>> {
    let url_loc = loc.key("request").key("url");
    let host = prepared.url.host_str().unwrap_or_default();
    if !host_allowed(host, &context.plan.allowed_hosts) {
        return Err(Box::new(host_not_allowed_error(host, &url_loc)));
    }
    if needs_confirmation(&prepared.method, host) && !context.confirmed {
        return Err(Box::new(unconfirmed_error(prepared, &url_loc)));
    }
    Ok(())
}

fn unconfirmed_error(prepared: &Prepared, loc: &Loc) -> Diagnostic {
    Diagnostic::error(
        codes::RUN_CONFIRMATION_REQUIRED,
        format!(
            "{} {} changes data on a non-local host and wasn't confirmed",
            prepared.method, prepared.url
        ),
    )
    .at(loc)
    .expected("confirmation for DELETE, PUT and PATCH to non-local hosts")
    .found_str(&format!("{} {}", prepared.method, prepared.url))
    .hint("re-run with --yes if changing data on this host is intended")
    .spec(spec::RUNNING)
}

fn build_error(error: &BuildError, loc: &Loc) -> Diagnostic {
    let header_loc = |index: &usize| loc.key("request").key("header").index(*index);
    let (message, field_loc, found) = match error {
        BuildError::Method(method) => (
            format!("method {method:?} can't be sent"),
            loc.key("request").key("method"),
            method.clone(),
        ),
        BuildError::HeaderName { index, name } => (
            format!("header name {name:?} isn't a valid HTTP header name"),
            header_loc(index).key("key"),
            name.clone(),
        ),
        BuildError::HeaderValue { index, name } => (
            format!("the value of header {name:?} can't be sent"),
            header_loc(index).key("value"),
            name.clone(),
        ),
    };
    Diagnostic::error(codes::RUN_HEADER_INVALID, message)
        .at(&field_loc)
        .expected(
            "header names of letters, digits and !#$%&'*+-.^_`|~, and values without newlines",
        )
        .found_str(&found)
        .hint("check the variables used in this header; resolved values can't contain newlines")
        .spec(spec::SUPPORTED)
}

fn network_error(error: &NetworkError, prepared: &Prepared, loc: &Loc) -> Diagnostic {
    Diagnostic::error(
        error.code,
        format!(
            "{} {} failed: {}",
            prepared.method,
            prepared.url,
            root_cause(&error.message)
        ),
    )
    .at(&loc.key("request").key("url"))
    .expected("a complete HTTP response")
    .found_str(&error.message)
    .hint(network_hint(error.code, prepared))
    .spec(spec::EXIT_CODES)
}

/// The last part of an error chain (`a: b: connection refused`), which
/// names the actual cause.
fn root_cause(chain: &str) -> &str {
    match chain.rsplit_once(": ") {
        Some((_, cause)) => cause,
        None => chain,
    }
}

fn network_hint(code: &str, prepared: &Prepared) -> String {
    let origin = prepared.url.origin().ascii_serialization();
    match code {
        codes::HTTP_CONNECT => format!(
            "is the API running at {origin}? Start it, or point base_url at it with --var base_url=http://host:port"
        ),
        codes::HTTP_TIMEOUT => "raise --timeout, or check why the endpoint is slow".to_string(),
        codes::HTTP_TLS => {
            "check the server's certificate; for a self-signed development certificate, pass --insecure".to_string()
        }
        _ => "check that the server speaks HTTP/1.1 or HTTP/2; for redirect loops, drop --follow-redirects".to_string(),
    }
}
