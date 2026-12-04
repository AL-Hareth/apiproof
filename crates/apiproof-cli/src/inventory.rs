//! `apiproof inventory add` and `apiproof inventory list` (docs/SPEC.md
//! §16.1): parse the arguments and print the outcome. The work is in
//! `apiproof_core::endpoints`.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use apiproof_core::diagnostic::{Diagnostic, codes, did_you_mean, spec};
use apiproof_core::endpoints::{InventoryAddReport, add_endpoints, list_endpoints};
use apiproof_core::inventory::{Endpoint, Source, validate_endpoint};
use apiproof_core::lint::{display_path, read_endpoint_batch};
use lexopt::prelude::*;
use serde_json::json;

use crate::output::{
    Format, lexopt_error, missing_options_error, non_empty_value, parse_format, print_errors,
    print_json, print_warnings, unexpected_argument, unknown_option,
};

pub(crate) const INVENTORY_USAGE: &str = "\
apiproof inventory - record and list the endpoints in your code

USAGE:
    apiproof inventory add [PATH] --method M --path P --source FILE:LINE [--framework F]
    apiproof inventory add [PATH] --json FILE|-
    apiproof inventory list [PATH]

ARGS:
    PATH    A .apiproof directory, or a directory with apiproof.json.
            Default: .apiproof

OPTIONS (add):
    --method <M>             HTTP method, e.g. GET
    --path <P>               Route path in any framework's syntax: /users/:id,
                             /users/<int:id> and /users/{id} are all fine
    --source <FILE:LINE>     Where the route is defined, relative to the
                             project root, e.g. src/routes/users.ts:42
    --framework <F>          Optional hint, e.g. express
    --json <FILE|->          Add many endpoints from a JSON array (or an
                             inventory document); - reads stdin

OPTIONS (both):
    --format <human|json>    Output format (default: human)
    -h, --help               Print this help

`add` creates inventory.json if needed, updates an endpoint with the same
method and path, writes paths in canonical form and keeps the file sorted.
Nothing is written if any endpoint is invalid. Exit code 2 on any error.
";

const SUBCOMMANDS: &[&str] = &["add", "list"];
const ADD_OPTIONS: &[&str] = &[
    "--method",
    "--path",
    "--source",
    "--framework",
    "--json",
    "--format",
    "--help",
];
const LIST_OPTIONS: &[&str] = &["--format", "--help"];
const ADD_EXAMPLE: &str =
    "apiproof inventory add --method GET --path /users/:id --source src/routes/users.ts:42";

/// `inventory add`'s arguments.
#[derive(Default)]
struct AddArgs {
    path: Option<PathBuf>,
    method: Option<String>,
    endpoint_path: Option<String>,
    source: Option<Source>,
    framework: Option<String>,
    json: Option<OsString>,
    format: Option<Format>,
}

/// Runs `apiproof inventory <add|list>`.
pub(crate) fn cmd_inventory(mut parser: lexopt::Parser) -> Result<ExitCode, Diagnostic> {
    match parser.next().map_err(lexopt_error)? {
        None | Some(Short('h') | Long("help")) => {
            print!("{INVENTORY_USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        Some(Value(name)) => match name.to_string_lossy().as_ref() {
            "add" => cmd_add(parser),
            "list" => cmd_list(parser),
            other => Err(unknown_subcommand_error(other)),
        },
        Some(other) => Err(unknown_option(
            &other,
            &["add", "list", "--help"],
            "apiproof inventory --help",
        )),
    }
}

// ---------------------------------------------------------------------------
// add
// ---------------------------------------------------------------------------

fn cmd_add(parser: lexopt::Parser) -> Result<ExitCode, Diagnostic> {
    let args = match parse_add_args(parser)? {
        Some(args) => args,
        None => return Ok(ExitCode::SUCCESS),
    };
    let format = args.format.unwrap_or(Format::Human);
    let project = args
        .path
        .clone()
        .unwrap_or_else(|| PathBuf::from(".apiproof"));
    let (endpoints, diagnostics) = match &args.json {
        Some(source) => {
            check_not_mixed(&args)?;
            read_batch(source)
        }
        None => endpoint_from_flags(args)?,
    };
    match add_endpoints(&project, endpoints, diagnostics) {
        Ok(report) => {
            match format {
                Format::Json => print_json(serde_json::to_value(&report)),
                Format::Human => print_added(&report),
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(problems) => Ok(print_errors(problems, format, "nothing was written")),
    }
}

fn parse_add_args(mut parser: lexopt::Parser) -> Result<Option<AddArgs>, Diagnostic> {
    let mut args = AddArgs::default();
    let anchor = spec::INVENTORY_COMMAND;
    while let Some(arg) = parser.next().map_err(lexopt_error)? {
        match arg {
            Short('h') | Long("help") => {
                print!("{INVENTORY_USAGE}");
                return Ok(None);
            }
            Long("method") => {
                let method = non_empty_value(&mut parser, "--method", "GET", anchor)?;
                args.method = Some(method.to_ascii_uppercase());
            }
            Long("path") => {
                let path = non_empty_value(&mut parser, "--path", "/users/:id", anchor)?;
                args.endpoint_path = Some(path);
            }
            Long("source") => args.source = Some(parse_source(&mut parser)?),
            Long("framework") => {
                let framework = non_empty_value(&mut parser, "--framework", "express", anchor)?;
                args.framework = Some(framework);
            }
            Long("json") => args.json = Some(parser.value().map_err(lexopt_error)?),
            Long("format") => {
                args.format = Some(parse_format(&mut parser, "apiproof inventory add")?);
            }
            Value(value) if args.path.is_none() => args.path = Some(PathBuf::from(value)),
            Value(value) => {
                return Err(unexpected_argument(
                    &value,
                    "apiproof inventory add takes one PATH",
                ));
            }
            other => {
                return Err(unknown_option(
                    &other,
                    ADD_OPTIONS,
                    "apiproof inventory --help",
                ));
            }
        }
    }
    Ok(Some(args))
}

/// `--source FILE:LINE`, split at the last `:`.
fn parse_source(parser: &mut lexopt::Parser) -> Result<Source, Diagnostic> {
    let value = parser.value().map_err(lexopt_error)?;
    let text = value.to_string_lossy().into_owned();
    let (file, line) = match text.rsplit_once(':') {
        Some(parts) => parts,
        None => return Err(bad_source_error(&text)),
    };
    match line.trim().parse::<u64>() {
        Ok(line) => Ok(Source {
            file: file.trim().to_string(),
            line,
        }),
        Err(_) => Err(bad_source_error(&text)),
    }
}

/// The one endpoint given with `--method`, `--path` and `--source`, with
/// its problems. `--json` and these flags can't be mixed.
fn endpoint_from_flags(args: AddArgs) -> Result<(Vec<Endpoint>, Vec<Diagnostic>), Diagnostic> {
    let mut missing = Vec::new();
    if args.method.is_none() {
        missing.push("--method");
    }
    if args.endpoint_path.is_none() {
        missing.push("--path");
    }
    if args.source.is_none() {
        missing.push("--source");
    }
    if !missing.is_empty() {
        let example = format!("{ADD_EXAMPLE}`, or `apiproof inventory add --json endpoints.json");
        return Err(missing_options_error(
            &missing,
            &example,
            spec::INVENTORY_COMMAND,
        ));
    }
    let endpoint = Endpoint {
        method: args.method.expect("checked above"),
        path: args.endpoint_path.expect("checked above"),
        source: args.source.expect("checked above"),
        framework: args.framework,
    };
    let diagnostics = validate_endpoint(&endpoint);
    Ok((vec![endpoint], diagnostics))
}

/// `--json` replaces the single-endpoint flags; refuses a mix of both.
fn check_not_mixed(args: &AddArgs) -> Result<(), Diagnostic> {
    let mixed = args.method.is_some()
        || args.endpoint_path.is_some()
        || args.source.is_some()
        || args.framework.is_some();
    if mixed {
        return Err(mixed_flags_error());
    }
    Ok(())
}

/// Reads `--json FILE` (or stdin for `-`).
fn read_batch(source: &OsString) -> (Vec<Endpoint>, Vec<Diagnostic>) {
    let (text, name) = if source == "-" {
        (std::io::read_to_string(std::io::stdin()), "-".to_string())
    } else {
        let path = PathBuf::from(source);
        (std::fs::read_to_string(&path), display_path(&path))
    };
    match text {
        Ok(text) => read_endpoint_batch(&text, &name),
        Err(error) => (Vec::new(), vec![read_error(&name, &error)]),
    }
}

fn print_added(report: &InventoryAddReport) {
    print_warnings(&report.warnings);
    for change in &report.normalized {
        println!("normalized {} -> {}", change.from, change.to);
    }
    for (verb, endpoints) in [
        ("added", &report.added),
        ("updated", &report.updated),
        ("unchanged", &report.unchanged),
    ] {
        for endpoint in endpoints {
            println!("{verb} {endpoint}");
        }
    }
    println!(
        "wrote {}: {} added, {} updated, {} unchanged",
        report.file,
        report.added.len(),
        report.updated.len(),
        report.unchanged.len()
    );
    println!("next: run `apiproof coverage` to see which endpoints have no test yet");
}

// ---------------------------------------------------------------------------
// list
// ---------------------------------------------------------------------------

fn cmd_list(mut parser: lexopt::Parser) -> Result<ExitCode, Diagnostic> {
    let mut path: Option<PathBuf> = None;
    let mut format = Format::Human;
    while let Some(arg) = parser.next().map_err(lexopt_error)? {
        match arg {
            Short('h') | Long("help") => {
                print!("{INVENTORY_USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            Long("format") => format = parse_format(&mut parser, "apiproof inventory list")?,
            Value(value) if path.is_none() => path = Some(PathBuf::from(value)),
            Value(value) => {
                return Err(unexpected_argument(
                    &value,
                    "apiproof inventory list takes one PATH",
                ));
            }
            other => {
                return Err(unknown_option(
                    &other,
                    LIST_OPTIONS,
                    "apiproof inventory --help",
                ));
            }
        }
    }
    let path = path.unwrap_or_else(|| PathBuf::from(".apiproof"));
    let loaded = match list_endpoints(&path) {
        Ok(loaded) => loaded,
        Err(problems) => return Ok(print_errors(problems, format, "nothing to list")),
    };
    let endpoints = &loaded.inventory.endpoints;
    match format {
        Format::Json => print_json(Ok(json!({
            "endpoints": endpoints,
            "warnings": loaded.warnings,
        }))),
        Format::Human => print_list(endpoints, &loaded.warnings),
    }
    Ok(ExitCode::SUCCESS)
}

/// One line per endpoint: method, path, source and framework.
fn print_list(endpoints: &[Endpoint], warnings: &[Diagnostic]) {
    print_warnings(warnings);
    for endpoint in endpoints {
        let framework = match &endpoint.framework {
            Some(framework) => format!(" ({framework})"),
            None => String::new(),
        };
        println!(
            "{:<7} {}  {}:{}{framework}",
            endpoint.method, endpoint.path, endpoint.source.file, endpoint.source.line
        );
    }
    println!("{} endpoints", endpoints.len());
}

// ---------------------------------------------------------------------------
// diagnostics
// ---------------------------------------------------------------------------

fn unknown_subcommand_error(name: &str) -> Diagnostic {
    let diagnostic = Diagnostic::error(
        codes::CLI_UNKNOWN_COMMAND,
        format!("unknown inventory command {name:?}"),
    )
    .expected("add or list")
    .found_str(name)
    .spec(spec::INVENTORY_COMMAND);
    match did_you_mean(name, SUBCOMMANDS) {
        Some(suggestion) => {
            diagnostic.hint(format!("did you mean `apiproof inventory {suggestion}`?"))
        }
        None => diagnostic.hint("run `apiproof inventory --help` to see the commands"),
    }
}

fn mixed_flags_error() -> Diagnostic {
    Diagnostic::error(
        codes::CLI_BAD_VALUE,
        "--json can't be combined with --method, --path, --source or --framework",
    )
    .expected("either --json, or --method, --path and --source")
    .hint("put every endpoint in the --json input, or drop --json and add one endpoint with flags")
    .spec(spec::INVENTORY_COMMAND)
}

fn bad_source_error(text: &str) -> Diagnostic {
    Diagnostic::error(
        codes::CLI_BAD_VALUE,
        format!("--source {text:?} isn't FILE:LINE"),
    )
    .expected("a project-relative file and a 1-based line, joined by `:`")
    .found_str(text)
    .hint("for example --source src/routes/users.ts:42")
    .spec(spec::INVENTORY_COMMAND)
}

fn read_error(name: &str, error: &std::io::Error) -> Diagnostic {
    Diagnostic::error(codes::FILE_READ, format!("can't read {name}: {error}"))
        .file(name)
        .hint("check that the file exists and is UTF-8 JSON, or pass --json - to read stdin")
        .spec(spec::INVENTORY_COMMAND)
}
