//! Words, commands and settings of the texts are those of the finished programs.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use blance_shapes::Code;

/// `docs/RUNBOOK.md`
pub(crate) fn runbook() -> String {
    read("docs/RUNBOOK.md")
}

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap()
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_owned()
}

/// Whether `blancectl` and the kit are here. They come together; before that nothing is known about them.
fn has_host_tools() -> bool {
    let is_here = root().join("crates/ctl/src/cli.rs").exists();
    if !is_here {
        eprintln!("SKIPPED: blancectl and its settings file are not in this branch yet");
    }
    is_here
}

/// What a page is made of: every template and source below `folder`, as one text, without remarks and tests.
fn read_all(folder: &Path, out: &mut String) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let end = path.extension().unwrap_or_default();
        if path.is_dir() {
            read_all(&path, out);
        } else if end == "html" {
            // `{# a remark #}`
            for (n, part) in std::fs::read_to_string(&path).unwrap().split("{#").enumerate() {
                out.push_str(if n == 0 { part } else { part.split_once("#}").unwrap().1 });
            }
            out.push('\n');
        } else if end == "rs" && path.file_name().unwrap() != "tests.rs" {
            let text = std::fs::read_to_string(&path).unwrap();
            let code = text.split("#[cfg(test)]\nmod tests {").next().unwrap();
            for line in code.lines().filter(|line| !line.trim_start().starts_with("//")) {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
}

/// Words with one space between them, without tags, and without the joints of long texts in the sources.
fn plain(text: &str) -> String {
    let text = text.replace("\\\n", " ").replace("\\u{a0}", " ");
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    let mut after = text.chars().peekable();
    while let Some(c) = after.next() {
        match c {
            '<' if after.peek().is_some_and(|next| next.is_ascii_alphabetic() || *next == '/') => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `Switch … off` stands for a sentence with a name inside.
fn is_there(pages: &str, words: &str) -> bool {
    let parts: Vec<&str> = words.split('…').map(str::trim).filter(|part| !part.is_empty()).collect();
    let (first, rest) = parts.split_first().expect("a word between the stars");
    pages.match_indices(first).any(|(at, _)| {
        let mut from = at + first.len();
        rest.iter().all(|part| {
            let near: String = pages[from..].chars().take(40 + part.len()).collect();
            near.find(part).map(|found| from += found + part.len()).is_some()
        })
    })
}

/// What is printed in bold in the runbook is a word of the console or of the customers' pages. When a page changes its
/// words, somebody who reads the runbook at night must not look for the old ones.
#[test]
fn e29_every_word_in_bold_of_the_runbook_stands_on_a_page() {
    let mut pages = String::new();
    for folder in ["ops/src", "ops/templates", "web/src", "web/templates", "ui/templates"] {
        read_all(&root().join("crates").join(folder), &mut pages);
    }
    let pages = plain(&pages);
    let text = runbook();
    let bold: BTreeSet<&str> = text.split("**").skip(1).step_by(2).filter(|w| !w.contains('\n')).collect();
    assert!(bold.len() > 60, "only {} words were found", bold.len());
    let lost: Vec<&str> = bold.into_iter().filter(|words| !is_there(&pages, words.trim_end_matches('.'))).collect();
    assert_eq!(lost, Vec::<&str>::new(), "these words are on no page");
}

/// Words in bold beside the address of a page of the console are what somebody has to press there.
#[test]
fn e35_every_button_that_the_docs_name_is_on_a_page() {
    let mut pages = String::new();
    for folder in ["web/src", "web/templates", "ui/templates"] {
        read_all(&root().join("crates").join(folder), &mut pages);
    }
    let pages = plain(&pages);
    let (mut count, mut lost) = (0, Vec::new());
    for name in ["authentication", "billing", "quickstart", "support", "telegram"] {
        let text = std::fs::read_to_string(root().join(format!("crates/site/content/docs/{name}.md"))).unwrap();
        for line in text.lines().filter(|line| line.contains(" select **")) {
            for words in line.split("select **").skip(1).filter_map(|rest| rest.split("**").next()) {
                count += 1;
                if !is_there(&pages, words) {
                    lost.push(format!("{name}: {words}"));
                }
            }
        }
    }
    assert!(count > 5, "only {count} buttons were found");
    assert_eq!(lost, Vec::<String>::new());
}

/// Every command in the text, without `sudo` and with something in the place of `<…>`.
fn commands(text: &str, program: &str) -> BTreeSet<Vec<String>> {
    let mut found = BTreeSet::new();
    let begin = format!("{program} ");
    for line in text.lines() {
        for (at, _) in line.match_indices(&begin) {
            let end = line[at..].find(['`', '#', ';', '…', '"']).map_or(line.len(), |end| at + end);
            let words = line[at + begin.len()..end].split_whitespace();
            // `<two words>` are one value.
            let mut args: Vec<String> = Vec::new();
            let mut is_open = false;
            for word in words {
                if !is_open {
                    args.push(if word.contains('<') { word.replace(['<', '>'], "") } else { word.to_owned() });
                }
                is_open = (is_open || word.contains('<')) && !word.contains('>');
            }
            found.insert(args);
        }
    }
    found
}

/// Every setting that the runbook names is one that the machine knows.
#[test]
fn e29_every_setting_of_the_runbook_is_in_the_settings_file() {
    if !has_host_tools() {
        return;
    }
    let known = read(".env.example");
    let known: BTreeSet<&str> = known.lines().filter_map(|line| Some(line.split_once('=')?.0)).collect();
    // What else is written like this: secrets and variables at GitHub, and the two values in front of bootstrap.sh.
    let others = ["RELEASE", "RELEASE_KEY", "CLIENT_KEY", "DEPLOY_ON_VM", "AGE", "SECRET", "NEVER", "OWNER"];
    let text = runbook();
    let words = text.split(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'));
    let names: BTreeSet<&str> = words.filter(|w| w.contains('_') && w.len() > 5 && !w.starts_with('_')).collect();
    let lost: Vec<&&str> = names.iter().filter(|name| !known.contains(**name) && !others.contains(*name)).collect();
    assert!(names.len() > 30, "only {} names were found", names.len());
    assert!(lost.is_empty(), "the settings file does not have {lost:?}");
}

/// Lets a program read a command without doing it: with `--help` at the end it reads everything that stands before and
/// answers with its help.
fn help_of(program: &str, args: &[String]) -> Result<String, String> {
    let folder = PathBuf::from(std::env::var_os("BLANCE_BIN_DIR").expect("cargo xtask e2e"));
    let output = Command::new(folder.join(program)).args(args).arg("--help").output().unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    if output.status.success() { Ok(text(&output.stdout)) } else { Err(text(&output.stderr)) }
}

/// Whether a program would do this command as it stands. What it needs and does not have is only told by the line "Usage" of
/// its help, so that is compared.
fn is_known(program: &str, args: &[String]) -> Result<(), String> {
    let help = help_of(program, args)?;
    let Some(usage) = help.lines().find_map(|line| line.trim().strip_prefix("Usage: ")) else {
        // `--version` answers before `--help` is read.
        return if args.iter().any(|arg| arg == "--version") { Ok(()) } else { Err("it has no help".to_owned()) };
    };
    // `<…>` is needed, `[…]` is not. One that belongs to an option stands right behind it.
    let mut depth = 0;
    let usage: String = usage
        .chars()
        .filter(|c| {
            depth += i32::from(*c == '[');
            let is_needed = depth == 0;
            depth -= i32::from(*c == ']');
            is_needed
        })
        .collect();
    let mut needed = 0;
    let mut before = "";
    for word in usage.split_whitespace() {
        if before.starts_with("--") && !args.iter().any(|arg| arg == before) && word.starts_with('<') {
            return Err(format!("{before} is missing"));
        }
        needed += usize::from(word.starts_with('<') && !before.starts_with("--"));
        before = word;
    }
    // The words of the command itself stand in front of its values.
    let names = usage.split_whitespace().skip(1).take_while(|word| !word.starts_with(['[', '<', '-'])).count();
    let mut values = 0;
    let mut is_value_of_option = false;
    for arg in args {
        let is_option = arg.starts_with("--");
        values += usize::from(!is_option && !is_value_of_option);
        is_value_of_option =
            is_option && usage.contains(&format!("{arg} <")) || is_option && help.contains(&format!("{arg} <"));
    }
    if values < names + needed { Err(format!("something is missing: {usage}")) } else { Ok(()) }
}

/// A command that the program does not know is worse than none.
#[test]
fn e29_every_command_of_the_runbook_is_one_that_the_programs_know() {
    let words = |line: &str| line.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    for wrong in ["nonsense", "operator", "operator invite", "payments reconcile", "keys rotate", "keys rewrap 2"] {
        assert!(is_known("blance-server", &words(wrong)).is_err(), "{wrong} should be refused");
    }
    let has_tools = has_host_tools();
    if has_tools {
        for wrong in ["nonsense", "env", "restart", "deploy --sam"] {
            assert!(is_known("blancectl", &words(wrong)).is_err(), "{wrong} should be refused");
        }
    }
    let (mut wrong, mut count) = (Vec::new(), 0);
    for args in commands(&runbook(), "blancectl") {
        let (program, args) = match args.split_first() {
            Some((first, rest)) if first == "server" => ("blance-server", rest.to_vec()),
            _ => ("blancectl", args),
        };
        count += 1;
        if (program == "blance-server" || has_tools)
            && let Err(says) = is_known(program, &args)
        {
            wrong.push(format!("{program} {}: {says}", args.join(" ")));
        }
    }
    assert!(count > 25, "only {count} commands were found");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `Next: ... runbook, disk full`: the table at the front of the runbook says where that is.
#[test]
fn e29_every_part_of_the_runbook_that_a_tool_names_is_in_the_table_at_its_front() {
    if !has_host_tools() {
        return;
    }
    let mut tools = read("Makefile").to_lowercase() + &read(".env.example").to_lowercase();
    for folder in ["crates/ctl/src", "deploy", ".github"] {
        every_text(&root().join(folder), &mut tools);
    }
    let text = runbook();
    let mut lost = BTreeSet::new();
    let mut count = 0;
    for begin in ["runbook, ", "runbook.md, "] {
        for rest in tools.split(begin).skip(1) {
            count += 1;
            // A number is good when that very step is there; "section 1" alone helps nobody.
            if let Some(number) = rest.strip_prefix("section ").and_then(|rest| rest.split([',', ')', ':', ' ']).next())
                && number.contains('.')
                && text.contains(&format!("\n### {number} "))
            {
                continue;
            }
            let part = rest.split(|c: char| !(c.is_ascii_lowercase() || c == ' ')).next().unwrap().trim();
            if !text.contains(&format!("| \"runbook, {part}\" |")) {
                lost.insert(part.to_owned());
            }
        }
    }
    assert!(count > 4, "only {count} hints were found");
    assert_eq!(lost, BTreeSet::new());
}

/// Every text below `folder` in small letters.
fn every_text(folder: &Path, out: &mut String) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            every_text(&path, out);
        } else if let Ok(text) = std::fs::read_to_string(&path) {
            out.push_str(&text.to_lowercase());
        }
    }
}

/// The table of the last chapter has the numbers of `blancectl verify`, no more and no fewer.
#[test]
fn e29_the_runbook_explains_every_check_of_verify() {
    if !has_host_tools() {
        return;
    }
    let table = read("crates/ctl/src/verify/table.rs");
    let ids = |begin: &str| -> Vec<String> {
        table.split(begin).skip(1).filter_map(|rest| Some(rest.split_once('"')?.0.to_owned())).collect()
    };
    let known: BTreeSet<String> = ids("    check(\"").into_iter().chain(ids("    owner(\"")).collect();
    let text = runbook();
    let rows = text.split("## 16. ").nth(1).unwrap().lines().filter(|line| line.starts_with("| "));
    let told: BTreeSet<String> = rows
        .filter_map(|line| line.split('|').nth(1))
        .flat_map(|cell| cell.split(',').map(|id| id.trim().to_owned()))
        .filter(|id| !id.is_empty())
        .collect();
    assert!(known.len() > 20, "only {} checks were found", known.len());
    assert_eq!(told, known);
}

/// An error that the runbook explains exists, with the status that stands beside it.
#[test]
fn e29_the_error_codes_of_the_runbook_are_real() {
    let text = runbook();
    let mut count = 0;
    for (status, code) in text.match_indices(" `").filter_map(|(at, _)| {
        let status: u16 = text.get(at.checked_sub(3)?..at)?.parse().ok()?;
        Some((status, text[at + 2..].split('`').next()?))
    }) {
        count += 1;
        let known = Code::parse(code).unwrap_or_else(|| panic!("there is no code {code}"));
        assert_eq!((known.http(true), known.http(false)), (status, status), "{code}");
    }
    assert!(count >= 5, "only {count} codes were found");
}

/// The address that a heading gets on a page of Markdown.
fn anchor(heading: &str) -> String {
    let kept = heading.trim().to_lowercase();
    kept.chars().filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-').collect::<String>().replace(' ', "-")
}

/// Links, files, chapters and commands for the programmer that the three texts name.
#[test]
fn e29_whatever_the_texts_point_to_is_there() {
    let anchors = |text: &str| -> BTreeSet<String> {
        text.lines().filter(|l| l.starts_with('#')).map(|l| anchor(l.trim_start_matches('#'))).collect()
    };
    let has_tools = has_host_tools();
    let (mut lost, mut count) = (Vec::new(), 0);
    for name in ["README.md", "docs/RUNBOOK.md", "docs/ARCHITECTURE.md"] {
        let text = read(name);
        let folder = root().join(name).parent().unwrap().to_owned();
        for link in text.split("](").skip(1).filter_map(|rest| rest.split(')').next()).filter(|l| !l.contains("://")) {
            count += 1;
            let (file, part) = link.split_once('#').unwrap_or((link, ""));
            let there =
                if file.is_empty() { Some(text.clone()) } else { std::fs::read_to_string(folder.join(file)).ok() };
            let is_good = there.is_some_and(|there| part.is_empty() || anchors(&there).contains(part));
            if !is_good {
                lost.push(format!("{name}: {link}"));
            }
        }
        for part in text.split('`').skip(1).step_by(2) {
            let is_ours =
                ["crates/", "xtask/", "docs/", "deploy/", ".github/"].iter().any(|begin| part.starts_with(begin));
            if is_ours && !part.contains(['<', '*']) {
                count += 1;
                let is_later =
                    part.starts_with("deploy/") || part.starts_with("crates/ctl/") || part.starts_with(".github/");
                if !root().join(part).exists() && (has_tools || !is_later) {
                    lost.push(format!("{name}: {part}"));
                }
            }
        }
    }
    // `(12.8)`, `section 8.3`: chapters of the runbook.
    let text = runbook();
    let chapters: BTreeSet<&str> = text
        .lines()
        .filter(|line| line.starts_with("##"))
        .filter_map(|line| Some(line.trim_start_matches('#').split_whitespace().next()?.trim_end_matches('.')))
        .collect();
    let named = |begin: &'static str| {
        let of = text.split(begin).skip(1);
        of.map(|rest| rest.split(|c: char| !(c.is_ascii_digit() || c == '.')).next().unwrap().trim_end_matches('.'))
    };
    for chapter in named("section ").chain(named("(")).chain(named(" to ")).filter(|c| c.contains('.')) {
        count += 1;
        if !chapters.contains(chapter) {
            lost.push(format!("docs/RUNBOOK.md: chapter {chapter}"));
        }
    }
    let tools = read("xtask/src/main.rs");
    for tool in read("README.md").split("cargo xtask ").skip(1).filter_map(|rest| rest.split([' ', '`', '\n']).next()) {
        if tool != "…" && !tools.contains(&format!("[\"{tool}\"")) {
            lost.push(format!("README.md: cargo xtask {tool}"));
        }
    }
    assert!(count > 60, "only {count} places were found");
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}

/// `blance ask "two words" < file` as arguments: a text in quotation marks is one, and what the shell does is left out.
fn arguments(line: &str) -> Vec<String> {
    let line = line.split(['<', '|', '`', '#']).next().unwrap_or_default();
    let mut args = Vec::new();
    for (n, part) in line.split('"').enumerate() {
        if n % 2 == 1 {
            args.push(part.to_owned());
        } else {
            let plain = part.split_whitespace().take_while(|word| word.chars().any(char::is_alphanumeric));
            args.extend(plain.map(|word| if word == "SHELL" { "bash".to_owned() } else { word.to_owned() }));
        }
    }
    args
}

/// The same for the documentation of the customers and the program `blance`.
#[test]
fn e35_every_command_in_the_docs_is_one_that_the_program_knows() {
    let (mut found, mut whole, mut wrong) = (BTreeSet::new(), BTreeSet::new(), Vec::new());
    for entry in std::fs::read_dir(root().join("crates/site/content/docs")).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        for line in text.lines() {
            // In a sentence a command stands between two marks, in a sample it has its own line.
            let in_words = line.split('`').skip(1).step_by(2).filter_map(|part| part.strip_prefix("blance "));
            found.extend(in_words.chain(line.strip_prefix("blance ")).map(arguments));
            whole.extend(line.strip_prefix("blance ").map(arguments));
        }
    }
    for args in &found {
        // A sentence may name a command without its values, a sample may not.
        let known = if whole.contains(args) { is_known("blance", args) } else { help_of("blance", args).map(|_| ()) };
        if let Err(says) = known {
            wrong.push(format!("blance {}: {says}", args.join(" ")));
        }
    }
    assert!(found.len() > 30, "only {} commands were found", found.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
