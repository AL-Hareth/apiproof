//! `apiproof serve` and `apiproof build` (docs/SPEC.md §15): parse the
//! arguments and print the outcome. The site data comes from
//! `apiproof_core::site`; serving and writing are in `apiproof_viewer`.

use std::path::PathBuf;
use std::process::ExitCode;

use apiproof_core::diagnostic::{Diagnostic, codes, spec};
use apiproof_core::json::to_canonical_string;
use apiproof_core::lint::{LintReport, display_path};
use apiproof_core::site::{Site, build_site};
use apiproof_viewer::{BuildReport, build_static};
use lexopt::prelude::*;
use serde_json::{Value, json};

use crate::output::{
    EXIT_ERROR, Format, format_diagnostic, lexopt_error, parse_format, print_report_errors,
    report_json, unexpected_argument, unknown_option,
};

pub(crate) const SERVE_USAGE: &str = "\
apiproof serve - browse the docs in a local web viewer

USAGE:
    apiproof serve [PATH] [--port N] [--format human|json]

ARGS:
    PATH    A .apiproof directory, or a directory with apiproof.json and
            collection.json. Default: .apiproof

OPTIONS:
    --port <N>               Port on 127.0.0.1 (default: 8780; 0 picks a free one)
    --format <human|json>    Output format (default: human)
    -h, --help               Print this help

The page reloads when the project's files change. Secrets files are never
read. Stop with Ctrl-C. Exit code 2 if the project doesn't lint or the port
is taken.
";

pub(crate) const BUILD_USAGE: &str = "\
apiproof build - export the docs as a static site

USAGE:
    apiproof build [PATH] [--out DIR] [--format human|json]

ARGS:
    PATH    A .apiproof directory, or a directory with apiproof.json and
            collection.json. Default: .apiproof

OPTIONS:
    --out <DIR>              Output directory (default: site/ in the project)
    --format <human|json>    Output format (default: human)
    -h, --help               Print this help

Writes index.html (with the docs inlined), app.js, app.css and .nojekyll.
The site works from file:// and on GitHub Pages. Secrets files are never
read. Exit code 2 if the project doesn't lint or a file can't be written.
";

const SERVE_OPTIONS: &[&str] = &["--port", "--format", "--help"];
const BUILD_OPTIONS: &[&str] = &["--out", "--format", "--help"];

/// The port `serve` uses when `--port` isn't given.
const DEFAULT_PORT: u16 = 8780;

/// `apiproof serve`'s arguments.
struct ServeArgs {
    path: PathBuf,
    port: u16,
    format: Format,
}

/// `apiproof build`'s arguments.
struct BuildArgs {
    path: PathBuf,
    out: Option<PathBuf>,
    format: Format,
}

// ---------------------------------------------------------------------------
// serve
// ---------------------------------------------------------------------------

/// Runs `apiproof serve` until it is stopped.
pub(crate) fn cmd_serve(parser: lexopt::Parser) -> Result<ExitCode, Diagnostic> {
    let args = match parse_serve_args(parser)? {
        Some(args) => args,
        None => return Ok(ExitCode::SUCCESS),
    };
    let site = match build_site(&args.path) {
        Ok(site) => site,
        Err(problems) => return Ok(print_errors(problems, args.format, "nothing was served")),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a single-threaded tokio runtime starts");
    let bound = runtime.block_on(apiproof_viewer::bind(&site.project_dir, args.port));
    let server = match bound {
        Ok(server) => server,
        Err(problem) => {
            return Ok(print_errors(
                vec![*problem],
                args.format,
                "nothing was served",
            ));
        }
    };
    let url = format!("http://{}/", server.local_addr());
    print_serving(&site, &url, args.format);
    runtime.block_on(server.run());
    Ok(ExitCode::SUCCESS)
}

fn parse_serve_args(mut parser: lexopt::Parser) -> Result<Option<ServeArgs>, Diagnostic> {
    let mut path: Option<PathBuf> = None;
    let mut port = DEFAULT_PORT;
    let mut format = Format::Human;
    while let Some(arg) = parser.next().map_err(lexopt_error)? {
        match arg {
            Short('h') | Long("help") => {
                print!("{SERVE_USAGE}");
                return Ok(None);
            }
            Long("port") => port = parse_port(&mut parser)?,
            Long("format") => format = parse_format(&mut parser, "apiproof serve")?,
            Value(value) if path.is_none() => path = Some(PathBuf::from(value)),
            Value(value) => {
                return Err(unexpected_argument(&value, "apiproof serve takes one PATH"));
            }
            other => {
                return Err(unknown_option(
                    &other,
                    SERVE_OPTIONS,
                    "apiproof serve --help",
                ));
            }
        }
    }
    Ok(Some(ServeArgs {
        path: path.unwrap_or_else(|| PathBuf::from(".apiproof")),
        port,
        format,
    }))
}

/// `--port N`: a number from 0 to 65535.
fn parse_port(parser: &mut lexopt::Parser) -> Result<u16, Diagnostic> {
    let value = parser.value().map_err(lexopt_error)?;
    let text = value.to_string_lossy();
    match text.parse::<u16>() {
        Ok(port) => Ok(port),
        Err(_) => Err(bad_port_error(&text)),
    }
}

fn bad_port_error(text: &str) -> Diagnostic {
    Diagnostic::error(
        codes::CLI_BAD_VALUE,
        format!("--port {text:?} isn't a port number"),
    )
    .expected("a number from 0 to 65535")
    .found_str(text)
    .hint("for example `--port 8780`, or `--port 0` for any free port")
    .spec(spec::VIEWER)
}

/// Warnings, then the URL. JSON is one document on one line, so a script
/// can read it while the server keeps running.
fn print_serving(site: &Site, url: &str, format: Format) {
    match format {
        Format::Json => {
            let document = json!({
                "url": url,
                "project": display_path(&site.project_dir),
                "warnings": site.warnings,
            });
            println!("{document}");
        }
        Format::Human => {
            print_warnings(&site.warnings);
            println!(
                "serving {} at {url} (Ctrl-C to stop)",
                display_path(&site.project_dir)
            );
        }
    }
}

// ---------------------------------------------------------------------------
// build
// ---------------------------------------------------------------------------

/// Runs `apiproof build`.
pub(crate) fn cmd_build(parser: lexopt::Parser) -> Result<ExitCode, Diagnostic> {
    let args = match parse_build_args(parser)? {
        Some(args) => args,
        None => return Ok(ExitCode::SUCCESS),
    };
    let site = match build_site(&args.path) {
        Ok(site) => site,
        Err(problems) => return Ok(print_errors(problems, args.format, "nothing was built")),
    };
    let out = match &args.out {
        Some(out) => out.clone(),
        None => site.project_dir.join("site"),
    };
    let report = match build_static(&site.data, &out) {
        Ok(report) => report,
        Err(problems) => return Ok(print_errors(problems, args.format, "the site wasn't built")),
    };
    match args.format {
        Format::Json => print!("{}", build_report_json(&report, &site)),
        Format::Human => print_built(&report, &site),
    }
    Ok(ExitCode::SUCCESS)
}

fn parse_build_args(mut parser: lexopt::Parser) -> Result<Option<BuildArgs>, Diagnostic> {
    let mut path: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut format = Format::Human;
    while let Some(arg) = parser.next().map_err(lexopt_error)? {
        match arg {
            Short('h') | Long("help") => {
                print!("{BUILD_USAGE}");
                return Ok(None);
            }
            Long("out") => out = Some(PathBuf::from(parser.value().map_err(lexopt_error)?)),
            Long("format") => format = parse_format(&mut parser, "apiproof build")?,
            Value(value) if path.is_none() => path = Some(PathBuf::from(value)),
            Value(value) => {
                return Err(unexpected_argument(&value, "apiproof build takes one PATH"));
            }
            other => {
                return Err(unknown_option(
                    &other,
                    BUILD_OPTIONS,
                    "apiproof build --help",
                ));
            }
        }
    }
    Ok(Some(BuildArgs {
        path: path.unwrap_or_else(|| PathBuf::from(".apiproof")),
        out,
        format,
    }))
}

/// `{"out", "files", "warnings"}`.
fn build_report_json(report: &BuildReport, site: &Site) -> String {
    let mut document = serde_json::to_value(report).expect("build report serializes");
    if let Value::Object(fields) = &mut document {
        let warnings = serde_json::to_value(&site.warnings).expect("diagnostics serialize");
        fields.insert("warnings".into(), warnings);
    }
    to_canonical_string(&document)
}

fn print_built(report: &BuildReport, site: &Site) {
    print_warnings(&site.warnings);
    for file in &report.files {
        println!("wrote {}/{file}", report.out);
    }
    println!(
        "next: open {}/index.html in a browser, or publish {}/ (e.g. GitHub Pages)",
        report.out, report.out
    );
}

// ---------------------------------------------------------------------------
// shared
// ---------------------------------------------------------------------------

fn print_warnings(warnings: &[Diagnostic]) {
    for warning in warnings {
        println!("{}", format_diagnostic(warning));
    }
}

/// Problems that stopped the command: printed like lint output, exit 2.
fn print_errors(problems: Vec<Diagnostic>, format: Format, outcome: &str) -> ExitCode {
    let report = LintReport::new(problems);
    match format {
        Format::Json => print!("{}", report_json(&report)),
        Format::Human => print_report_errors(&report, outcome),
    }
    ExitCode::from(EXIT_ERROR)
}
