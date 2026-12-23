use std::path::Path;

use anyhow::Result;

use crate::Outcome;
use crate::files::{self, File};
use crate::losers::{LOSERS, Loser, Stands};

/// A line that has this, followed by a reason, may say the name.
const ALLOWED: &str = "names-ok:";
/// This program has to say them.
const SELF: &str = "xtask/";

/// Finds every loser below `root` and says what the thing is called.
pub fn run(root: &Path) -> Result<Outcome> {
    let files = files::all(root)?;
    let found: Vec<String> = files.iter().filter(|f| !f.path.starts_with(SELF)).flat_map(search).collect();
    for line in &found {
        println!("{line}");
    }
    if found.is_empty() {
        println!("{} files, {} old names, none of them used.", files.len(), LOSERS.len());
        return Ok(Outcome::Fine);
    }
    println!(
        "\n{} times an old name. If one is right where it stands, write `{ALLOWED} <why>` into a comment on the same line.",
        found.len()
    );
    Ok(Outcome::Found)
}

/// One line for every loser in a file: place, name, winner.
fn search(file: &File) -> Vec<String> {
    let losers: Vec<&Loser> = LOSERS.iter().filter(|loser| is_meant_for(loser, &file.path)).collect();
    let mut found = Vec::new();
    for (number, line) in file.text.lines().enumerate().filter(|(_, line)| !line.contains(ALLOWED)) {
        // For sentences. Small letters have the same length here: the names are plain ASCII.
        let small = line.to_ascii_lowercase();
        for loser in &losers {
            if stands_in(loser, line, &small) {
                found.push(format!("{}:{}: {} is {}", file.path, number + 1, loser.name, loser.winner));
            }
        }
    }
    found
}

fn is_meant_for(loser: &Loser, path: &str) -> bool {
    loser.only.is_empty() || loser.only.iter().any(|part| path.starts_with(part) || path.ends_with(part))
}

fn stands_in(loser: &Loser, line: &str, small: &str) -> bool {
    if loser.stands == Stands::InText {
        return small.contains(loser.name);
    }
    line.match_indices(loser.name).any(|(at, name)| {
        let (before, after) = (line[..at].chars().next_back(), line[at + name.len()..].chars().next());
        match loser.stands {
            Stands::Quoted => matches!(before, Some('"' | '\'' | '`')),
            _ => !continues(name.chars().next(), before, true) && !continues(name.chars().next_back(), after, false),
        }
    })
}

/// Whether the neighbour makes a longer word out of the name. In front of it a hyphen does too: `x-blance-receipt`.
fn continues(edge: Option<char>, neighbour: Option<char>, in_front: bool) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    edge.is_some_and(is_word) && neighbour.is_some_and(|c| is_word(c) || (in_front && c == '-'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::folder;

    fn found(path: &str, text: &str) -> Vec<String> {
        search(&File { path: path.to_owned(), text: text.to_owned() })
    }

    #[test]
    fn a_loser_is_found_with_its_line_and_the_right_name() {
        let text = "SELECT 1;\nALTER TABLE t ADD cap_window TEXT;\n";
        assert_eq!(found("a/b.sql", text), ["a/b.sql:2: cap_window is cap_period"]);
        assert_eq!(found("docs/a.md", "Your Signup Credit is here").len(), 1);
        assert_eq!(found("a.rs", "header(\"blance-receipt\")").len(), 1);
        assert_eq!(found("a.rs", "let key = \"sk-bl-abc\";").len(), 1);
        assert_eq!(found("a.rs", "let id = \"acc_7Kq2\"; code(\"AMOUNT_TOO_LOW\")").len(), 2);
    }

    #[test]
    fn longer_words_and_winners_are_not_losers() {
        for fine in [
            "recap_window",
            "cap_window_ms",
            "\"x-blance-receipt\"",
            "sk-blc-7Kq2",
            "let acc_size = 1;",
            "const AMOUNT_TOO_LOW: u32 = 1;",
            "\"max_output_tokens\"",
            "cache_read_input_tokens",
        ] {
            assert!(found("a.rs", fine).is_empty(), "{fine}");
        }
    }

    #[test]
    fn some_names_are_wrong_only_in_some_places() {
        assert_eq!(found("crates/web/templates/nav.html", "<a>Billing</a>").len(), 1);
        assert!(found("crates/desktop/src/nav.rs", "<a>Billing</a>").is_empty());
        assert_eq!(found("crates/pay/src/a.rs", "fn f(tx: &Transaction<'_>)").len(), 1);
        assert!(found("docs/a.md", "&Transaction").is_empty());
    }

    #[test]
    fn a_line_with_a_reason_may_say_it() {
        assert!(found("a.rs", "\"insufficient_credit\" // names-ok: what the provider answers").is_empty());
    }

    #[test]
    fn no_winner_is_itself_a_loser() {
        for loser in LOSERS {
            let file = File { path: "crates/web/a.rs".to_owned(), text: loser.winner.to_owned() };
            assert!(search(&file).is_empty(), "{}", loser.winner);
        }
    }

    #[test]
    fn the_whole_folder_is_searched_except_this_program() {
        let clean = folder(&[("xtask/src/losers.rs", "AccountId"), ("crates/a/src/lib.rs", "UserId")]);
        assert!(matches!(run(clean.path()).unwrap(), Outcome::Fine));
        let dirty = folder(&[("crates/a/src/lib.rs", "struct AccountId;")]);
        assert!(matches!(run(dirty.path()).unwrap(), Outcome::Found));
    }
}
