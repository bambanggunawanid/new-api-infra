use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context as _, Result};

use crate::Outcome;
use crate::files::{self, File};

/// What the product did before it was rebuilt.
const ROWS: &str = include_str!("../parity.txt");

struct Row {
    number: u32,
    verdict: &'static str,
    what: &'static str,
}

/// Lists every row that must have a test and has none. A test names its row: `PAR-123` in a comment, or `par_123` in its
/// name.
pub fn run(root: &Path) -> Result<Outcome> {
    let rows = rows()?;
    let named: BTreeSet<u32> =
        files::all(root)?.iter().filter(|f| !f.path.starts_with("xtask/")).flat_map(|f| numbers(tests_of(f))).collect();
    let needed = rows.iter().filter(|row| row.verdict != "DROP");
    let (tested, missing): (Vec<&Row>, Vec<&Row>) = needed.partition(|row| named.contains(&row.number));
    for row in &missing {
        println!("PAR-{:03} {:7} {}", row.number, row.verdict, row.what);
    }
    for number in named.iter().filter(|number| rows.iter().all(|row| row.number != **number)) {
        println!("PAR-{number:03} stands in a test, but there is no such row");
    }
    let all = tested.len() + missing.len();
    println!("{} of {all} rows have a test, {} have none.", tested.len(), missing.len());
    Ok(if missing.is_empty() { Outcome::Fine } else { Outcome::Found })
}

fn rows() -> Result<Vec<Row>> {
    let lines = ROWS.lines().filter(|line| !line.is_empty() && !line.starts_with('#'));
    lines
        .map(|line| {
            let mut words = line.splitn(2, ' ');
            let number = words.next().and_then(|n| n.parse().ok());
            let rest = words.next().unwrap_or_default();
            let (verdict, what) = rest.split_once(' ').unwrap_or((rest, ""));
            let number = number.with_context(|| format!("parity.txt has a line without a number: {line}"))?;
            Ok(Row { number, verdict, what: what.trim_start() })
        })
        .collect()
}

/// The part of a file that is a test: all of it in folders and files for tests, and in a source file what comes after the first
/// `#[cfg(test)] mod … {`. Where the tests have a file of their own, `mod tests;` stands at the top, and a remark in the
/// program below it proves nothing.
fn tests_of(file: &File) -> &str {
    let is_test = |part: &str| matches!(part, "tests" | "test" | "e2e" | "tests.rs") || part.ends_with("_tests.rs");
    if file.path.split('/').any(is_test) {
        return &file.text;
    }
    if file.extension() != "rs" {
        return "";
    }
    let begins = |after: &str| {
        let line = after.trim_start().lines().next().unwrap_or_default();
        let line = line.split("//").next().unwrap_or_default().trim_end();
        line.split_whitespace().any(|word| word == "mod") && line.ends_with('{')
    };
    let mark = "#[cfg(test)]";
    let at = file.text.match_indices(mark).map(|(at, _)| at).find(|at| begins(&file.text[at + mark.len()..]));
    at.map_or("", |at| &file.text[at..])
}

/// Every `PAR-123` and `par_123` in a text. A remark about a whole file (`//!`) proves nothing: the number has to stand at
/// the test.
fn numbers(text: &str) -> Vec<u32> {
    let at_tests = text.lines().filter(|line| !line.trim_start().starts_with("//!"));
    let of_line = |line: &str| {
        let starts = line.match_indices("PAR-").chain(line.match_indices("par_"));
        let number = |(at, _)| {
            let digits: String = line[at + 4..].chars().take_while(char::is_ascii_digit).collect();
            (digits.len() == 3).then(|| digits.parse().ok()).flatten()
        };
        starts.filter_map(number).collect::<Vec<u32>>()
    };
    at_tests.flat_map(of_line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::folder;

    #[test]
    fn the_list_has_360_rows_in_order() {
        let rows = rows().unwrap();
        assert!(rows.iter().map(|row| row.number).eq(1..=360));
        assert!(rows.iter().all(|row| !row.what.is_empty()));
        let count = |verdict| rows.iter().filter(|row| row.verdict == verdict).count();
        let counts = ["KEEP", "BETTER", "SIMPLER", "REPLACE", "ADD", "DROP"].map(count);
        assert_eq!(counts, [277, 30, 13, 18, 9, 13]);
    }

    #[test]
    fn numbers_are_found_in_names_and_comments() {
        assert_eq!(numbers("// PAR-006, PAR-007\nfn par_118_step_up() {} // PAR-1 par_ PAR-1234"), [6, 7, 118]);
        assert_eq!(numbers("//! PAR-140 to PAR-150: what stands in this file\n    /// PAR-141"), [141]);
    }

    #[test]
    fn only_tests_count() {
        let part = |path: &str, text: &str| {
            let file = File { path: path.to_owned(), text: text.to_owned() };
            numbers(tests_of(&file))
        };
        let source = "// PAR-001 is here\nfn f() {}\n#[cfg(test)]\nmod tests { // PAR-002\n}";
        assert_eq!(part("crates/a/src/lib.rs", source), [2]);
        assert_eq!(part("crates/a/tests/all.rs", "// PAR-003"), [3]);
        assert_eq!(part("crates/e2e/src/pay.rs", "// PAR-004"), [4]);
        assert_eq!(part("deploy/test/run.sh", "# PAR-005"), [5]);
        assert_eq!(part("crates/a/src/keys/tests.rs", "// PAR-006"), [6]);
        assert_eq!(part("crates/a/src/deploy/perform_tests.rs", "// PAR-008"), [8]);
        assert!(part("docs/a.md", "#[cfg(test)] mod tests { // PAR-007").is_empty());
        let elsewhere = "#[cfg(test)]\nmod tests;\n// PAR-009 is here\nfn f() {}\n";
        assert!(part("crates/a/src/lib.rs", elsewhere).is_empty(), "the tests are in another file");
        let both = format!("{elsewhere}#[cfg(test)]\npub(crate) mod tests {{ // PAR-010\n}}");
        assert_eq!(part("crates/a/src/lib.rs", &both), [10]);
    }

    #[test]
    fn it_fails_until_every_row_that_stays_has_a_test() {
        let stays: String = rows()
            .unwrap()
            .iter()
            .filter(|r| r.verdict != "DROP")
            .map(|r| format!("// PAR-{:03}\n", r.number))
            .collect();
        let done = folder(&[("crates/a/tests/all.rs", &stays)]);
        assert!(matches!(run(done.path()).unwrap(), Outcome::Fine));
        let almost = folder(&[("crates/a/tests/all.rs", &stays.replace("PAR-118", "PAR-999"))]);
        assert!(matches!(run(almost.path()).unwrap(), Outcome::Found));
    }
}
