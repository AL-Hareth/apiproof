//! The `apiproof` binary. Parses arguments and formats output only; all logic
//! lives in `apiproof-core`.

use std::process::ExitCode;

const USAGE: &str = "\
apiproof - API testing and docs for AI agents

USAGE:
    apiproof <COMMAND> [OPTIONS]

OPTIONS:
    -h, --help       Print this help
    -V, --version    Print the version

No commands are implemented yet. See docs/PLAN.md.
";

fn main() -> ExitCode {
    let arg = std::env::args().nth(1);
    match arg.as_deref() {
        Some("-V" | "--version") => {
            println!("apiproof {}", apiproof_core::VERSION);
            ExitCode::SUCCESS
        }
        None | Some("-h" | "--help") => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("error: unknown command or option '{other}'\n\n{USAGE}");
            // Exit code 2: config or usage error (see docs/SPEC.md).
            ExitCode::from(2)
        }
    }
}
