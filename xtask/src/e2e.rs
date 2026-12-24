//! `cargo xtask live`: builds the programs as customers get them and as test builds, and runs the tests that have a whole machine
//! with Docker of their own.
//!
//! `cargo xtask e2e`: builds the programs as test builds, says where they are, and runs the end-to-end tests against them.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, bail};

use crate::Outcome;

/// The programs. Server, command line and bot are test builds (80-server.md 5): the feature is named without its package,
/// because the bot is a dependency of its own tests, and cargo then takes `blance-bot/testing` for that one and says nothing.
const BUILD: &[&str] = &[
    "build",
    "--package=blance-server",
    "--package=blance-cli",
    "--package=blance-bot",
    "--package=blance-ctl",
    "--bins",
    "--features=testing",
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
    tests
        .args(["nextest", "run", "--package", "blance-e2e", "--package", "blance-bench", "--profile", "e2e"])
        .args(filter);
    let is_good = tests.status().context("cargo nextest did not start")?.success();
    Ok(if is_good { Outcome::Fine } else { Outcome::Found })
}

/// Names in the target folder, and in the file of `--pack`.
const PROGRAMS: &str = "live-programs";
const TESTS: &str = "tests.tar.zst";

/// What the test machines need: the programs of a release, test builds of two of them, and the one that plays all others. Built one
/// after the other, or cargo would join their features and the first would be test builds, too.
const LIVE: [(&str, &[&str], &[&str]); 3] = [
    (
        "",
        &["--package=blance-server", "--package=blance-bot", "--package=blance-ctl", "--bins"],
        &["blance-server", "blance-bot", "blancectl"],
    ),
    (
        "testing",
        // Not `blance-bot/testing`: that means the crate as a dependency of its own tests, and the program stays as it is.
        &["--package=blance-server", "--package=blance-bot", "--bins", "--features=testing"],
        &["blance-server", "blance-bot"],
    ),
    ("", &["--package=blance-ctl", "--example=live_program"], &["examples/live_program"]),
];

/// `filter` as in [`run`]. `BLANCE_LIVE_PROGRAMS` names a folder with programs that are finished already, such as those of
/// a release. `--pack <file>` runs nothing: it puts programs and tests into one file for `.github/live.sh` on other machines.
pub fn live(root: &Path, filter: &[&str]) -> anyhow::Result<Outcome> {
    let cargo = cargo();
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    let folder = match std::env::var_os("BLANCE_LIVE_PROGRAMS") {
        Some(folder) => PathBuf::from(folder),
        None => {
            let folder = target.join(PROGRAMS);
            for (place, args, programs) in LIVE {
                let built = Command::new(&cargo).current_dir(root).arg("build").args(args).status();
                if !built.context("cargo did not start")?.success() {
                    bail!("The programs were not built.");
                }
                let place = folder.join(place);
                std::fs::create_dir_all(&place).context("the folder of the programs cannot be made")?;
                for program in programs {
                    let from = target.join("debug").join(program);
                    let to = place.join(program.rsplit('/').next().unwrap_or(program));
                    // Without the names of its functions a program is half as large, and it travels into every machine.
                    let stripped = Command::new("strip").arg("-o").args([&to, &from]).status();
                    if !stripped.context("strip did not start: install binutils")?.success() {
                        bail!("{} cannot be copied.", from.display());
                    }
                }
            }
            folder
        }
    };
    let mut tests = Command::new(cargo);
    tests.current_dir(root).env("BLANCE_LIVE_PROGRAMS", &folder).arg("nextest");
    let packages = ["--package=blance-ctl", "--package=blance-e2e", "--profile=live"];
    if let ["--pack", file] = filter {
        tests.arg("archive").args(packages).arg("--archive-file").arg(target.join(TESTS));
        if !tests.status().context("cargo nextest did not start")?.success() {
            bail!("The tests were not packed.");
        }
        let mut pack = Command::new("tar");
        pack.current_dir(root).arg("-cf").arg(file).arg("-C").arg(&target).args([TESTS, PROGRAMS]);
        let is_good = pack.status().context("tar did not start")?.success();
        return Ok(if is_good { Outcome::Fine } else { Outcome::Found });
    }
    tests.arg("run").args(packages).args(filter);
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
