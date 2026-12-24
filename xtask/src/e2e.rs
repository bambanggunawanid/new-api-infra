//! `cargo xtask e2e`: builds the programs as test builds, says where they are, and runs the end-to-end tests against them.

use std::path::Path;
use std::process::Command;

use anyhow::{Context as _, bail};

use crate::Outcome;

/// The programs. Server and command line are test builds (80-server.md 5).
const BUILD: &[&str] = &[
    "build",
    "--package=blance-server",
    "--package=blance-cli",
    "--package=blance-bot",
    "--package=blance-ctl",
    "--bins",
    "--features=blance-server/testing,blance-cli/testing",
];

/// `cargo xtask try`: the same programs, kept running to look at (`crates/e2e/examples/try.rs`).
pub fn keep_open(root: &Path) -> anyhow::Result<Outcome> {
    let mut service = with_programs(root)?;
    let is_good = service.args(["run", "--quiet", "--package=blance-e2e", "--example=try"]).status()?.success();
    Ok(if is_good { Outcome::Fine } else { Outcome::Found })
}

/// `filter` goes to the test runner: names of tests, or `-E <expression>`.
pub fn run(root: &Path, filter: &[&str]) -> anyhow::Result<Outcome> {
    let mut tests = with_programs(root)?;
    tests.args(["nextest", "run", "--package", "blance-e2e", "--profile", "e2e"]).args(filter);
    let is_good = tests.status().context("cargo nextest did not start")?.success();
    Ok(if is_good { Outcome::Fine } else { Outcome::Found })
}

/// Builds the programs. The command that comes back knows where they are.
fn with_programs(root: &Path) -> anyhow::Result<Command> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let built = Command::new(&cargo).current_dir(root).args(BUILD).status().context("cargo did not start")?;
    if !built.success() {
        bail!("The programs were not built.");
    }
    let folder = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), Into::into).join("debug");
    // The tests compare their sources with this moment: cargo leaves a program alone when nothing in it has changed.
    std::fs::write(folder.join("blance-e2e.built"), "").context("the folder of the programs cannot be written")?;
    let mut next = Command::new(cargo);
    next.current_dir(root).env("BLANCE_BIN_DIR", &folder);
    Ok(next)
}
