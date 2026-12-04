//! `apiproof add` (docs/SPEC.md §16.3): parse the arguments and print the
//! outcome. The item is built and saved by `apiproof_core::scaffold`.

use std::path::PathBuf;
use std::process::ExitCode;

use apiproof_core::diagnostic::{Diagnostic, codes, spec};
use apiproof_core::scaffold::{AddReport, NewItem, add_item};
use lexopt::prelude::*;

use crate::output::{
    Format, lexopt_error, missing_options_error, non_empty_value, parse_format, print_errors,
    print_json, print_warnings, unexpected_argument, unknown_option,
};

pub(crate) const ADD_USAGE: &str = "\
apiproof add - add a request item for one endpoint to collection.json

USAGE:
    apiproof add [PATH] --method M --path P [--name NAME] [--folder A/B] [--status CODE]

ARGS:
    PATH    A .apiproof directory, or a directory with apiproof.json and
            collection.json. Default: .apiproof

OPTIONS:
    --method <M>             HTTP method, e.g. POST
    --path <P>               Endpoint path in any framework's syntax, e.g.
                             /users/:id; parameters become {{id}} variables
    --name <NAME>            Item name (default: \"METHOD /path\")
    --folder <A/B>           Folder path; missing folders are created
    --status <CODE>          Expected status (default: 201 for POST, 204 for
                             DELETE, 200 otherwise)
    --format <human|json>    Output format (default: human)
    -h, --help               Print this help

The item gets the URL {{base_url}}/path, an empty JSON body for POST, PUT
and PATCH, and an x-assert that checks the status. Edit it, then run
`apiproof lint` and `apiproof run`. Exit code 2 if the project doesn't lint,
the name is taken, or a file can't be written.
";

const OPTIONS: &[&str] = &[
    "--method", "--path", "--name", "--folder", "--status", "--format", "--help",
];
const EXAMPLE: &str = "apiproof add --method POST --path /users --folder Users";

/// `add`'s arguments, before the required ones are checked.
#[derive(Default)]
struct AddArgs {
    path: Option<PathBuf>,
    method: Option<String>,
    endpoint_path: Option<String>,
    name: Option<String>,
    folder: Vec<String>,
    status: Option<u16>,
    format: Option<Format>,
}

/// Runs `apiproof add`.
pub(crate) fn cmd_add(parser: lexopt::Parser) -> Result<ExitCode, Diagnostic> {
    let args = match parse_args(parser)? {
        Some(args) => args,
        None => return Ok(ExitCode::SUCCESS),
    };
    let format = args.format.unwrap_or(Format::Human);
    let project = args
        .path
        .clone()
        .unwrap_or_else(|| PathBuf::from(".apiproof"));
    let new = new_item(args)?;
    match add_item(&project, &new) {
        Ok(report) => {
            match format {
                Format::Json => print_json(serde_json::to_value(&report)),
                Format::Human => print_added(&report),
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(problems) => Ok(print_errors(problems, format, "nothing was added")),
    }
}

fn parse_args(mut parser: lexopt::Parser) -> Result<Option<AddArgs>, Diagnostic> {
    let mut args = AddArgs::default();
    let anchor = spec::ADD;
    while let Some(arg) = parser.next().map_err(lexopt_error)? {
        match arg {
            Short('h') | Long("help") => {
                print!("{ADD_USAGE}");
                return Ok(None);
            }
            Long("method") => {
                let method = non_empty_value(&mut parser, "--method", "POST", anchor)?;
                args.method = Some(method.to_ascii_uppercase());
            }
            Long("path") => {
                let path = non_empty_value(&mut parser, "--path", "/users/:id", anchor)?;
                args.endpoint_path = Some(path);
            }
            Long("name") => {
                let name = non_empty_value(&mut parser, "--name", "\"Create user\"", anchor)?;
                args.name = Some(name);
            }
            Long("folder") => {
                let folder = non_empty_value(&mut parser, "--folder", "Users/Admin", anchor)?;
                args.folder = parse_folder(&folder)?;
            }
            Long("status") => args.status = Some(parse_status(&mut parser)?),
            Long("format") => args.format = Some(parse_format(&mut parser, "apiproof add")?),
            Value(value) if args.path.is_none() => args.path = Some(PathBuf::from(value)),
            Value(value) => return Err(unexpected_argument(&value, "apiproof add takes one PATH")),
            other => return Err(unknown_option(&other, OPTIONS, "apiproof add --help")),
        }
    }
    Ok(Some(args))
}

/// `--folder Users/Admin` → `["Users", "Admin"]`.
fn parse_folder(text: &str) -> Result<Vec<String>, Diagnostic> {
    let names: Vec<String> = text
        .split('/')
        .map(|name| name.trim().to_string())
        .collect();
    if names.iter().any(String::is_empty) {
        return Err(bad_folder_error(text));
    }
    Ok(names)
}

/// `--status CODE`: a number from 100 to 599.
fn parse_status(parser: &mut lexopt::Parser) -> Result<u16, Diagnostic> {
    let value = parser.value().map_err(lexopt_error)?;
    let text = value.to_string_lossy();
    match text.trim().parse::<u16>() {
        Ok(code) if (100..=599).contains(&code) => Ok(code),
        _ => Err(bad_status_error(&text)),
    }
}

/// The item to add, once `--method` and `--path` are known to be there.
fn new_item(args: AddArgs) -> Result<NewItem, Diagnostic> {
    let mut missing = Vec::new();
    if args.method.is_none() {
        missing.push("--method");
    }
    if args.endpoint_path.is_none() {
        missing.push("--path");
    }
    if !missing.is_empty() {
        return Err(missing_options_error(&missing, EXAMPLE, spec::ADD));
    }
    Ok(NewItem {
        method: args.method.expect("checked above"),
        path: args.endpoint_path.expect("checked above"),
        name: args.name,
        status: args.status,
        folder: args.folder,
    })
}

fn print_added(report: &AddReport) {
    print_warnings(&report.warnings);
    println!(
        "added {} (item {:?}) to {}",
        report.item_path, report.item_index, report.file
    );
    println!("  url: {}", report.url);
    println!(
        "next: fill in the body and x-assert in {}, then run `apiproof lint` and `apiproof run`",
        report.file
    );
}

fn bad_folder_error(text: &str) -> Diagnostic {
    Diagnostic::error(
        codes::CLI_BAD_VALUE,
        format!("--folder {text:?} has an empty folder name"),
    )
    .expected("folder names joined by `/`")
    .found_str(text)
    .hint("for example --folder Users/Admin")
    .spec(spec::ADD)
}

fn bad_status_error(text: &str) -> Diagnostic {
    Diagnostic::error(
        codes::CLI_BAD_VALUE,
        format!("--status {text:?} isn't an HTTP status code"),
    )
    .expected("a number from 100 to 599")
    .found_str(text)
    .hint("for example --status 201")
    .spec(spec::ADD)
}
