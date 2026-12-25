//! Checks and helpers for developers.
//!
//! `cargo xtask names`: one name for one thing, everywhere.
//! `cargo xtask parity`: everything the old product could do has a test.
//! `cargo xtask young`: no dependency is younger than a week.
//! `cargo xtask e2e`: the end-to-end tests.
//! `cargo xtask live`: those with a whole machine of their own.
//! `cargo xtask desktop`: the desktop app in front of the real server.
//! `cargo xtask sealed`: a program for customers is not a test build.

mod e2e;
mod files;
mod losers;
mod names;
mod parity;
mod sealed;
mod young;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
Usage: cargo xtask <command>

  names [folder]   finds names that lost against another name for the same thing
  parity           lists what the old product could do and no test names yet
  young [days]     lists dependencies published less than 7 days ago; those in xtask/young.txt may pass until their day
  young release    the same without exceptions
  e2e [filter]     builds the programs and runs the end-to-end tests
  live [filter]    the same for the tests with a whole machine and real Docker; takes about an hour
  desktop [filter] builds the server and runs the desktop app's tests against it
  try              builds the programs and starts the whole service here, with stand-ins for everything outside
  sealed <program> finds programs that were built for tests and must not be released";

/// How a command ended.
enum Outcome {
    /// Nothing to complain about.
    Fine,
    /// It has said what is wrong.
    Found,
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let result = match words[..] {
        ["names"] => names::run(&root()),
        ["names", folder] => names::run(Path::new(folder)),
        ["parity"] => parity::run(&root()),
        ["young"] => young::run(&root(), young::DAYS, false),
        ["young", "release"] => young::run(&root(), young::DAYS, true),
        ["young", days] => match days.parse() {
            Ok(days) => young::run(&root(), days, false),
            Err(_) => Err(anyhow::anyhow!("The number of days is not a number: {days}")),
        },
        ["try"] => e2e::keep_open(&root()),
        ["e2e", ref filter @ ..] => e2e::run(&root(), filter),
        ["live", ref filter @ ..] => e2e::live(&root(), filter),
        ["desktop", ref filter @ ..] => e2e::desktop(&root(), filter),
        ["sealed", ref programs @ ..] if !programs.is_empty() => sealed::run(programs),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(Outcome::Fine) => ExitCode::SUCCESS,
        Ok(Outcome::Found) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::from(2)
        }
    }
}

/// The folder of the repository.
fn root() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    here.parent().unwrap_or(here).to_owned()
}
