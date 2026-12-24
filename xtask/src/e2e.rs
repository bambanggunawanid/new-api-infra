//! `cargo xtask e2e`: builds the programs as test builds, says where they are, and runs the end-to-end tests against them.

use std::path::{Path, PathBuf};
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

/// `cargo xtask desktop`: the desktop app in front of the real server. `filter` goes to its tests.
pub fn desktop(root: &Path, filter: &[&str]) -> anyhow::Result<Outcome> {
    let folder = build(root, &["build", "--package=blance-server", "--bins", "--features=blance-server/testing"])?;
    // The app has a toolchain of its own, which its folder names.
    let mut tests = Command::new("cargo");
    tests.current_dir(root.join("crates/desktop")).env("BLANCE_BIN_DIR", &folder);
    for name in ["RUSTUP_TOOLCHAIN", "CARGO", "RUSTC", "RUSTDOC"] {
        tests.env_remove(name);
    }
    tests.args(["test", "--locked", "--test", "server", "--"]).args(filter);
    let is_good = tests.status().context("cargo did not start for the desktop app")?.success();
    Ok(if is_good { Outcome::Fine } else { Outcome::Found })
}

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

fn cargo() -> std::ffi::OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into())
}

/// Builds the programs. The command that comes back knows where they are.
fn with_programs(root: &Path) -> anyhow::Result<Command> {
    let folder = build(root, BUILD)?;
    let mut next = Command::new(cargo());
    next.current_dir(root).env("BLANCE_BIN_DIR", &folder);
    Ok(next)
}

/// Builds programs and gives the folder where they are.
fn build(root: &Path, arguments: &[&str]) -> anyhow::Result<PathBuf> {
    let built = Command::new(cargo()).current_dir(root).args(arguments).status().context("cargo did not start")?;
    if !built.success() {
        bail!("The programs were not built.");
    }
    let folder = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), Into::into).join("debug");
    // The tests compare their sources with this moment: cargo leaves a program alone when nothing in it has changed.
    std::fs::write(folder.join("blance-e2e.built"), "").context("the folder of the programs cannot be written")?;
    Ok(folder)
}
