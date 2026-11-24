//! Thin binary: parse arguments, call the library, render, map errors to exit codes.

mod cli;

use std::process::ExitCode;

use clap::Parser;
use clap::error::ErrorKind as ClapErrorKind;
use serde::Serialize;
use shogen::output::{ErrorEnvelope, Render, to_json};
use shogen::store::home;
use shogen::{Error, ErrorKind};

use cli::Cli;
use cli::usage::Usage;

fn main() -> ExitCode {
    // If parsing fails, clap hasn't told us whether --json was passed, so look
    // for it directly. Only used to choose the error format.
    let json_requested = std::env::args_os().skip(1).any(|arg| arg == "--json");

    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(err) => return clap_failure(err, json_requested),
    };

    match run(&cli) {
        Ok(output) => {
            print!("{output}");
            if !output.ends_with('\n') {
                println!();
            }
            ExitCode::SUCCESS
        }
        Err(err) => report(&err, cli.json),
    }
}

/// Run the command and return what to print on stdout.
fn run(cli: &Cli) -> Result<String, Error> {
    // The debug-build guard: refuses to run when SHOGEN_HOME is unset. Checked
    // on every invocation, even ones that don't open the store.
    let _home = home::home_from_env()?;

    // No subcommands exist yet; no arguments means usage.
    emit(&Usage::new(), cli.json)
}

/// Text and JSON come from the same value.
fn emit<T: Serialize + Render>(value: &T, json: bool) -> Result<String, Error> {
    if json {
        to_json(value)
    } else {
        Ok(value.render_text())
    }
}

/// Print an error and pick the exit code. JSON errors go to stdout so agents
/// read one stream; text errors go to stderr.
fn report(err: &Error, json: bool) -> ExitCode {
    if json {
        match to_json(&ErrorEnvelope::from_error(err)) {
            Ok(text) => println!("{text}"),
            Err(_) => eprintln!("error: {err}"),
        }
    } else {
        eprintln!("error: {err}");
    }
    exit_code(err.kind())
}

fn clap_failure(err: clap::Error, json: bool) -> ExitCode {
    match err.kind() {
        // --help and --version arrive as "errors" from try_parse; print them as clap would.
        ClapErrorKind::DisplayHelp | ClapErrorKind::DisplayVersion => {
            let _ = err.print();
            ExitCode::SUCCESS
        }
        _ if json => {
            let usage = Error::Usage {
                message: clap_message(&err),
            };
            report(&usage, true)
        }
        _ => {
            let _ = err.print();
            exit_code(ErrorKind::Usage)
        }
    }
}

/// clap's rendered error is several lines ("error: ...", usage, a hint).
/// For JSON, keep only the first line without its "error: " prefix.
fn clap_message(err: &clap::Error) -> String {
    let rendered = err.to_string();
    let first = rendered.lines().next().unwrap_or_default();
    first.strip_prefix("error: ").unwrap_or(first).to_string()
}

/// The stable exit-code table from the plan's "Conventions" section.
fn exit_code(kind: ErrorKind) -> ExitCode {
    let code: u8 = match kind {
        ErrorKind::Internal => 1,
        ErrorKind::Usage => 2,
        ErrorKind::NotFound => 3,
        ErrorKind::Refused => 4,
        ErrorKind::Validation => 5,
    };
    ExitCode::from(code)
}
