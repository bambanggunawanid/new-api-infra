//! The host tool `blancectl`: deploy, back up, restore, verify, watch.

use std::process::ExitCode;

use blance_ctl::cli::{Cli, MISUSE};
use clap::Parser as _;

fn main() -> ExitCode {
    let code = match Cli::try_parse() {
        Ok(cli) => cli.run().unwrap_or_else(|error| {
            eprintln!("{error}");
            1
        }),
        Err(error) => {
            let _ = error.print();
            if error.use_stderr() { MISUSE } else { 0 }
        }
    };
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
