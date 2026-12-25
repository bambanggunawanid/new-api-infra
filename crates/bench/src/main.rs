//! `blance-bench compare [rounds]` and `blance-bench soak [requests [minutes]]`. The two scripts of this crate call it.
#![allow(clippy::print_stderr, reason = "a program for the terminal")]

use std::process::ExitCode;

const USAGE: &str = "Usage: blance-bench compare [rounds] | soak [requests [minutes]]
Do not call it by hand: crates/bench/compare.sh and crates/bench/soak.sh build the programs and say where they are.";

#[tokio::main]
async fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let numbers: Result<Vec<usize>, _> = words.iter().skip(1).map(|word| word.parse()).collect();
    let numbers = numbers.as_deref();
    let done = match (words.first().map(String::as_str), numbers) {
        (Some("compare"), Ok([])) => blance_bench::compare::run(3).await,
        (Some("compare"), Ok([rounds])) => blance_bench::compare::run(*rounds).await,
        (Some("soak"), Ok([])) => blance_bench::soak::command(300_000, 0).await,
        (Some("soak"), Ok([requests])) => blance_bench::soak::command(*requests, 0).await,
        (Some("soak"), Ok([requests, minutes])) => blance_bench::soak::command(*requests, *minutes).await,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}
