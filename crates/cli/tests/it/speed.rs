//! How long a call takes when the server answers at once.

use std::process::Command;
use std::time::{Duration, Instant};

use crate::house::House;

/// `BLANCE_PROGRAM` names an optimised program; the one of the tests is several times slower.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "measures"]
async fn balance_takes_less_than_30_ms_beside_the_network() {
    let house = House::new().await;
    let person = crate::terminal::person(&house);
    let program = std::env::var("BLANCE_PROGRAM").unwrap_or_else(|_| env!("CARGO_BIN_EXE_blance").to_owned());
    for words in [&["token", "codex"][..], &["balance"], &["balance", "--json"], &["ask", "hi"], &["--version"]] {
        let mut times: Vec<Duration> = (0..30)
            .map(|_| {
                let mut command = Command::new(&program);
                command.args(words).env_clear().envs(person.vars.iter().map(|(k, v)| (k, v))).env("NO_PROXY", "*");
                command.stdin(std::process::Stdio::null());
                let begun = Instant::now();
                let out = command.output().unwrap();
                assert!(out.status.success(), "{out:?}");
                begun.elapsed()
            })
            .collect();
        times.sort();
        println!("{words:?}: median {:?}, slowest of 30 {:?}", times[15], times[29]);
        if std::env::var("BLANCE_PROGRAM").is_ok() {
            assert!(times[15] < Duration::from_millis(30), "{words:?}");
        }
    }
}
