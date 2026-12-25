use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use jiff::civil::Date;
use jiff::tz::Offset;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;

use crate::Outcome;
use crate::files;

/// A package must have been public for this long: by then most stolen or broken releases have been noticed.
pub const DAYS: i64 = 7;
const INDEX: &str = "https://index.crates.io/";
/// Packages that may pass until they are old enough.
const EXCEPTIONS: &str = include_str!("../young.txt");

/// A package from the public registry, as a lock file names it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Package {
    name: String,
    version: String,
}

/// One line of the registry's index.
#[derive(Debug, Deserialize)]
struct Release {
    vers: String,
    #[serde(default)]
    yanked: bool,
    /// `2026-11-07T09:21:33Z`
    pubtime: Option<String>,
}

impl Release {
    fn published(&self) -> Option<Timestamp> {
        self.pubtime.as_ref()?.parse().ok()
    }
}

/// A line of `young.txt`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Exception<'a> {
    /// A name, or the beginning of names and `*`.
    name: &'a str,
    /// From this day on it is old enough.
    until: Date,
}

impl Exception<'_> {
    fn is_for(&self, name: &str) -> bool {
        self.name.strip_suffix('*').map_or(self.name == name, |start| name.starts_with(start))
    }

    /// Also on its last day: a package from the afternoon is seven days old only in the afternoon.
    fn is_valid(&self, today: Date) -> bool {
        self.until >= today
    }
}

/// Every line has a name, a day and a reason.
fn exceptions(list: &str) -> Result<Vec<Exception<'_>>> {
    let lines = list.lines().filter(|line| !line.is_empty() && !line.starts_with('#'));
    lines
        .map(|line| match line.splitn(3, ' ').collect::<Vec<_>>()[..] {
            [name, until, why] if !why.is_empty() => {
                let until = until.parse().with_context(|| format!("young.txt has no day in: {line}"))?;
                Ok(Exception { name, until })
            }
            _ => bail!("young.txt needs a name, a day and a reason: {line}"),
        })
        .collect()
}

/// Lists the packages of every `Cargo.lock` in the repository that were published less than `days` days ago, each with the
/// newest version that is old enough. It asks the public index for the dates, with `curl`. A release has no exceptions.
pub fn run(root: &Path, days: i64, is_release: bool) -> Result<Outcome> {
    let today = Offset::UTC.to_datetime(Timestamp::now()).date();
    let all = exceptions(if is_release { "" } else { EXCEPTIONS })?;
    let (exceptions, over): (Vec<_>, Vec<_>) = all.into_iter().partition(|exception| exception.is_valid(today));
    let locks: Vec<_> =
        files::all(root)?.into_iter().filter(|f| f.path.split('/').next_back() == Some("Cargo.lock")).collect();
    let packages: BTreeSet<Package> = locks.iter().flat_map(|lock| packages(&lock.text)).collect();
    if packages.is_empty() {
        bail!("No Cargo.lock with packages was found below {}", root.display());
    }
    let limit = Timestamp::now() - SignedDuration::from_hours(days * 24);
    let answers = ask(&packages.iter().map(|p| p.name.as_str()).collect())?;
    let (mut young, mut unknown) = (0, 0);
    for (package, answer) in packages.iter().map(|p| (p, answers.iter().find(|(name, _)| *name == p.name))) {
        let releases = answer.map(|(_, text)| releases(text)).unwrap_or_default();
        match releases.iter().find(|r| r.vers == package.version).and_then(Release::published) {
            None => unknown += 1,
            Some(published) if published > limit => {
                let day = published.strftime("%Y-%m-%d");
                if let Some(exception) = exceptions.iter().find(|e| e.is_for(&package.name)) {
                    println!("{:28} {:14} may pass until {}", package.name, package.version, exception.until);
                    continue;
                }
                young += 1;
                let older = older_choice(&releases, limit).unwrap_or("-");
                println!("{:28} {:14} published {day}, older choice {older}", package.name, package.version);
            }
            Some(_) => {}
        }
    }
    println!(
        "{} packages in {} lock files, {young} younger than {days} days, {unknown} without a date.",
        packages.len(),
        locks.len()
    );
    for exception in &over {
        println!("{} is old enough since {}: delete its line in xtask/young.txt.", exception.name, exception.until);
    }
    Ok(if young == 0 { Outcome::Fine } else { Outcome::Found })
}

/// The packages of a lock file that come from the registry. Our own have no source.
fn packages(lock: &str) -> Vec<Package> {
    let value = |block: &str, key: &str| {
        let line = block.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix(" = "))?;
        Some(line.trim_matches('"').to_owned())
    };
    lock.split("[[package]]")
        .skip(1)
        .filter(|block| value(block, "source").is_some_and(|source| source.starts_with("registry+")))
        .filter_map(|block| Some(Package { name: value(block, "name")?, version: value(block, "version")? }))
        .collect()
}

/// Where the index keeps a package: `se/rd/serde`.
fn place(name: &str) -> String {
    let name = name.to_ascii_lowercase();
    match (name.len(), name.get(..1), name.get(..2), name.get(2..4)) {
        (1, ..) => format!("1/{name}"),
        (2, ..) => format!("2/{name}"),
        (3, Some(first), ..) => format!("3/{first}/{name}"),
        (_, _, Some(first), Some(second)) => format!("{first}/{second}/{name}"),
        _ => name,
    }
}

/// Fetches the index files of all these packages at once, over few connections.
fn ask<'a>(names: &BTreeSet<&'a str>) -> Result<Vec<(&'a str, String)>> {
    let folder = std::env::temp_dir().join(format!("xtask-young-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let mut list = String::new();
    for name in names {
        writeln!(list, "url = \"{INDEX}{}\"\noutput = \"{}\"", place(name), folder.join(name).display())?;
    }
    let config = folder.join(".list");
    std::fs::write(&config, list)?;
    // It fails when a single file could not be had; that package then counts as one without a date.
    let status = Command::new("curl")
        .args(["--silent", "--show-error", "--fail", "--compressed", "--parallel", "--parallel-max", "32"])
        .args(["--retry", "2", "--max-time", "120", "--config"])
        .arg(&config)
        .status()
        .context("curl could not be started");
    let answers: Vec<(&str, String)> =
        names.iter().filter_map(|name| Some((*name, std::fs::read_to_string(folder.join(name)).ok()?))).collect();
    std::fs::remove_dir_all(&folder)?;
    status?;
    if answers.is_empty() {
        bail!("{INDEX} did not answer");
    }
    Ok(answers)
}

fn releases(index: &str) -> Vec<Release> {
    index.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
}

/// The highest finished version that was published before the limit and is not withdrawn.
fn older_choice(releases: &[Release], limit: Timestamp) -> Option<&str> {
    let old = releases.iter().filter(|r| !r.yanked && r.published().is_some_and(|at| at <= limit));
    old.filter_map(|r| Some((numbers(&r.vers)?, r.vers.as_str()))).max().map(|(_, version)| version)
}

/// `1.2.3+4` as numbers. `None` for a version that is not finished, such as `2.0.0-rc.1`.
fn numbers(version: &str) -> Option<Vec<u64>> {
    let version = version.split('+').next()?;
    version.split('.').map(|part| part.parse().ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_packages_of_the_registry_are_asked_about() {
        let lock = r#"version = 4

[[package]]
name = "blance-store"
version = "0.1.0"
dependencies = [
 "serde",
]

[[package]]
name = "serde"
version = "1.0.228"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "9a8e94ea7f378bd32cbbd37198a4a91436180c5bb472411e48b5ec2e2124ae9e"

[[package]]
name = "fork"
version = "0.1.0"
source = "git+https://example.com/fork"
"#;
        assert_eq!(packages(lock), [Package { name: "serde".to_owned(), version: "1.0.228".to_owned() }]);
    }

    #[test]
    fn an_exception_has_a_name_a_day_and_a_reason() {
        let day = |text: &str| text.parse().unwrap();
        let found = exceptions("# words\n\nwin-* 2026-12-28 The window.\ntray 2026-12-30 The tray.").unwrap();
        assert_eq!(found[0], Exception { name: "win-*", until: day("2026-12-28") });
        assert!(found[0].is_for("win-kit") && !found[0].is_for("window") && !found[0].is_for("tray"));
        assert!(found[1].is_for("tray") && !found[1].is_for("tray-icon"));
        let days = ["2026-12-27", "2026-12-28", "2026-12-29"].map(|text| found[0].is_valid(day(text)));
        assert_eq!(days, [true, true, false]);
        for wrong in ["win-*", "win-* 2026-12-28", "win-* soon The window.", "win-* 2026-12-28 "] {
            assert!(exceptions(wrong).is_err(), "{wrong}");
        }
        exceptions(EXCEPTIONS).unwrap();
    }

    #[test]
    fn the_index_keeps_short_names_apart() {
        let places = ["a", "cc", "Url", "serde", "jiff"].map(place);
        assert_eq!(places, ["1/a", "2/cc", "3/u/url", "se/rd/serde", "ji/ff/jiff"]);
    }

    #[test]
    fn the_older_choice_is_the_highest_finished_version_that_is_old_enough() {
        let index = r#"{"name":"x","vers":"1.9.0","yanked":false,"pubtime":"2026-01-01T00:00:00Z"}
{"name":"x","vers":"1.10.0","yanked":false,"pubtime":"2026-02-01T00:00:00Z"}
{"name":"x","vers":"1.11.0","yanked":true,"pubtime":"2026-02-02T00:00:00Z"}
{"name":"x","vers":"2.0.0-rc.1","yanked":false,"pubtime":"2026-02-03T00:00:00Z"}
{"name":"x","vers":"1.12.0","yanked":false,"pubtime":"2026-03-01T00:00:00Z"}
{"name":"x","vers":"1.8.0","yanked":false}
not json"#;
        let releases = releases(index);
        assert_eq!(releases.len(), 6);
        let limit = |day: &str| day.parse::<Timestamp>().unwrap();
        assert_eq!(older_choice(&releases, limit("2026-02-20T00:00:00Z")), Some("1.10.0"));
        assert_eq!(older_choice(&releases, limit("2026-03-20T00:00:00Z")), Some("1.12.0"));
        assert_eq!(older_choice(&releases, limit("2025-03-20T00:00:00Z")), None);
    }
}
