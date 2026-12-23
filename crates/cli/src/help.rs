//! The first page of help: the commands in groups, because a list of twenty says nothing.

use crate::args::{EXIT_CODES, VARIABLES};
use crate::screen::paint::{Ink, Paint};
use crate::screen::text::{fill, wrap};

/// The groups. A test compares them with the tree.
const GROUPS: [(&str, &[&str]); 5] = [
    ("Ask", &["ask", "chat", "history", "models", "prices"]),
    ("Account", &["login", "logout", "whoami", "balance", "usage", "requests", "request"]),
    ("Keys", &["keys"]),
    ("Coding tools", &["setup", "run", "token"]),
    ("This program", &["config", "update", "doctor", "completions", "man"]),
];

/// Where the words about a command begin.
const BESIDE: usize = 15;

const EXAMPLES: [&str; 4] = [
    "blance ask \"What does this error mean?\" < build.log",
    "blance chat -m claude-sonnet-5-6",
    "blance keys create my-app --cap 50.000",
    "blance setup claude-code",
];

/// The commands. `whole`: also what holds for all of them. Without it the end says where that stands.
pub fn overview(paint: Paint, width: usize, whole: bool) -> String {
    let tree = crate::command();
    let about = tree.get_about().map(ToString::to_string).unwrap_or_default();
    let head = |text: &str| paint.ink(Ink::Strong, text);
    let about = wrap(&about, width).join("\n");
    let mut out = format!("{about}\n\n{} blance <command> [options]\n", head("Usage:"));
    for (group, names) in GROUPS {
        let says = |name: &str| tree.find_subcommand(name).and_then(|c| c.get_about()).map(ToString::to_string);
        let rows: Vec<_> = names.iter().map(|name| ((*name).to_owned(), says(name).unwrap_or_default())).collect();
        out.push_str(&format!("\n{}\n{}", head(group), list(&rows, BESIDE, paint, width)));
    }
    if whole {
        out.push_str(&for_all(&tree, paint, width));
    }
    out.push_str(&format!("\n{}\n", head("Examples")));
    for example in EXAMPLES {
        out.push_str(&format!("  {example}\n"));
    }
    let mut end = "Every command explains itself: blance <command> --help".to_owned();
    if !whole {
        end.push_str("\nOptions, variables and exit codes: blance --help");
    }
    out.push_str(&format!("\n{}\n", wrap(&end, width).join("\n")));
    out
}

/// Options that every command takes, variables, and exit codes.
fn for_all(tree: &clap::Command, paint: Paint, width: usize) -> String {
    let options: Vec<_> = tree
        .get_arguments()
        .filter(|option| option.is_global_set())
        .map(|option| {
            let short = option.get_short().map_or_else(|| "    ".to_owned(), |letter| format!("-{letter}, "));
            let value = option.get_action().takes_values().then(|| option.get_value_names().unwrap_or_default());
            let value: String = value.into_iter().flatten().map(|name| format!(" <{name}>")).collect();
            let name = format!("{short}--{}{value}", option.get_long().unwrap_or_default());
            (name, option.get_help().map(ToString::to_string).unwrap_or_default())
        })
        .collect();
    let owned =
        |rows: &[(&str, &str)]| rows.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect::<Vec<_>>();
    let mut out = String::new();
    for (head, rows, beside) in [
        ("Options for every command", options, 26),
        ("Variables", owned(&VARIABLES), 26),
        ("Exit codes", owned(&EXIT_CODES), 7),
    ] {
        out.push_str(&format!("\n{}\n{}", paint.ink(Ink::Strong, head), list(&rows, beside, paint, width)));
    }
    out
}

/// Names, and beside them what they are. When there is too little room, below them.
fn list(rows: &[(String, String)], beside: usize, paint: Paint, width: usize) -> String {
    const LEAST: usize = 28;
    let below = beside + LEAST > width;
    let mut out = String::new();
    for (name, says) in rows {
        let (indent, first) =
            if below { (6, format!("{name}\n      ")) } else { (beside, fill(name, beside - 2, false)) };
        let lines = wrap(says, width.saturating_sub(indent).max(20));
        let first = first.replacen(name.as_str(), &paint.ink(Ink::Copy, name), 1);
        out.push_str(&format!("  {first}{}\n", lines.join(&format!("\n{}", " ".repeat(indent)))));
    }
    out
}

/// Every command with its options, laid out for a terminal.
pub fn manual(paint: Paint, width: usize) -> String {
    let mut tree = crate::command().term_width(width);
    tree.build();
    let mut out = overview(paint, width, true);
    for command in tree.get_subcommands_mut().filter(|command| command.get_name() != "help") {
        chapter(command, paint, &mut out);
    }
    out
}

fn chapter(command: &mut clap::Command, paint: Paint, out: &mut String) {
    let name = command.get_bin_name().unwrap_or(command.get_name()).to_owned();
    let help = command.render_help().to_string();
    // What holds for every command stands above once.
    let own = help.split("\nOptions for every command:").next().unwrap_or(&help);
    out.push_str(&format!("\n{}\n", paint.ink(Ink::Strong, &name)));
    let mut empty = false;
    let of_the_parser = |line: &str| ["-h, --help", "help  "].iter().any(|start| line.trim_start().starts_with(start));
    for line in own.lines().filter(|line| !of_the_parser(line)) {
        // A list whose only option was the help is gone, and so is its head.
        if line.trim().is_empty() {
            empty = true;
            continue;
        }
        if std::mem::take(&mut empty) {
            out.push('\n');
        }
        out.push_str(line);
        out.push('\n');
    }
    if out.ends_with("Options:\n") {
        out.truncate(out.len() - "\nOptions:\n".len());
    }
    for below in command.get_subcommands_mut().filter(|command| command.get_name() != "help") {
        chapter(below, paint, out);
    }
}

/// Whether the parser wanted to print the help of the whole program, not that of one command.
pub fn is_overview(error: &clap::Error) -> bool {
    error.to_string().contains("Usage: blance [OPTIONS] [COMMAND]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manual_has_a_chapter_for_every_command_and_fits_the_terminal() {
        let paint = Paint { depth: blance_tiles::cells::Depth::Plain, theme: blance_tiles::colour::Theme::Dark };
        for width in [60, 100] {
            let text = manual(paint, width);
            for wanted in ["\nblance ask\n", "\nblance keys create\n", "\nblance history export\n", "--max-cost <Rp>"] {
                assert!(text.contains(wanted), "{wanted:?}");
            }
            assert!(!text.contains("--help  ") && !text.contains("Options:\n\n"), "{text}");
            assert_eq!(text.matches("--base-url").count(), 1);
            let wide = text.lines().find(|line| line.chars().count() > width && !line.contains("blance "));
            assert_eq!(wide, None);
        }
    }

    #[test]
    fn every_command_stands_in_one_group() {
        let mut listed: Vec<&str> = GROUPS.iter().flat_map(|(_, names)| names.iter().copied()).collect();
        let tree = crate::command();
        let mut real: Vec<&str> =
            tree.get_subcommands().map(clap::Command::get_name).filter(|n| *n != "help").collect();
        listed.sort_unstable();
        real.sort_unstable();
        assert_eq!(listed, real);
    }
}
