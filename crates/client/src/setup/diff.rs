use std::sync::LazyLock;

use blance_markdown::clean;
use regex::{Captures, Regex};

use super::edit::NEW_KEY;

/// Lines around a change that are shown with it.
const CONTEXT: usize = 2;
/// Above this many pairs of lines the change is shown as one block.
const MOST_PAIRS: usize = 4_000_000;

/// Whether a line stays, goes or comes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Same,
    Removed,
    Added,
    /// Lines between two changes are left out here.
    Gap,
}

/// One line of a change, free of anything that could steer a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub side: Side,
    pub text: String,
}

/// The difference between two texts, with a little of what stands around it. Every key is shown as `sk-blc-7Kq2…`, also
/// keys of others that stand in the file.
pub(super) fn diff(old: &str, new: &str) -> Vec<DiffLine> {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (old_middle, new_middle) = (&old[start..old.len() - end], &new[start..new.len() - end]);

    let mut all: Vec<(Side, &str)> = old[..start].iter().map(|line| (Side::Same, *line)).collect();
    all.extend(middle(old_middle, new_middle));
    all.extend(old[old.len() - end..].iter().map(|line| (Side::Same, *line)));

    let changed: Vec<usize> = all.iter().enumerate().filter(|(_, l)| l.0 != Side::Same).map(|(at, _)| at).collect();
    let near = |at: usize| {
        let next = changed.partition_point(|c| *c < at);
        let after = changed.get(next).is_some_and(|c| c - at <= CONTEXT);
        after || next.checked_sub(1).is_some_and(|i| at - changed[i] <= CONTEXT)
    };
    let mut out: Vec<DiffLine> = Vec::new();
    for (at, (side, text)) in all.iter().enumerate() {
        if near(at) {
            out.push(DiffLine { side: *side, text: masked(&clean(text)) });
        } else if out.last().is_some_and(|last| last.side != Side::Gap) {
            out.push(DiffLine { side: Side::Gap, text: String::new() });
        }
    }
    if out.last().is_some_and(|last| last.side == Side::Gap) {
        out.pop();
    }
    out
}

/// The value of an entry whose name says that it is secret: `apiKey: x`, `"SOME_TOKEN": "x"`, `password = 'x'`.
static SECRET_ENTRY: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let name = r#"(?:api[_-]?key|token|secret|password|authorization)["']?[ \t]*[:=][ \t]*"#;
    Regex::new(&format!(r#"(?i)({name})("[^"]*"|'[^']*'|[^ \t"'#,](?:[^,#]*[^ \t,#])?)"#)).ok()
});
/// A key wherever it stands.
static KEY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?:sk-|blc_)[A-Za-z0-9_-]{8,}").ok());

/// A line without the secrets in it.
fn masked(line: &str) -> String {
    let (Some(entry), Some(key)) = (&*SECRET_ENTRY, &*KEY) else { return "…".to_owned() };
    let line = entry.replace_all(line, |found: &Captures<'_>| {
        let value = match &found[2] {
            NEW_KEY => "(the new key)",
            // A key of a known form is masked below and keeps its beginning.
            known if key.is_match(known) => known,
            _ => "…",
        };
        format!("{}{value}", &found[1])
    });
    key.replace_all(&line, |found: &Captures<'_>| format!("{}…", &found[0][..11])).into_owned()
}

/// The longest common lines, for the small part that differs.
fn middle<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<(Side, &'a str)> {
    let removed = old.iter().map(|line| (Side::Removed, *line));
    let added = new.iter().map(|line| (Side::Added, *line));
    if old.is_empty() || new.is_empty() || old.len().saturating_mul(new.len()) > MOST_PAIRS {
        return removed.chain(added).collect();
    }
    let width = new.len() + 1;
    let mut common = vec![0u32; (old.len() + 1) * width];
    for a in (0..old.len()).rev() {
        for b in (0..new.len()).rev() {
            common[a * width + b] = if old[a] == new[b] {
                common[(a + 1) * width + b + 1] + 1
            } else {
                common[(a + 1) * width + b].max(common[a * width + b + 1])
            };
        }
    }
    let (mut a, mut b, mut out) = (0, 0, Vec::new());
    while a < old.len() && b < new.len() {
        if old[a] == new[b] {
            out.push((Side::Same, old[a]));
            (a, b) = (a + 1, b + 1);
        } else if common[(a + 1) * width + b] >= common[a * width + b + 1] {
            out.push((Side::Removed, old[a]));
            a += 1;
        } else {
            out.push((Side::Added, new[b]));
            b += 1;
        }
    }
    out.extend(old[a..].iter().map(|line| (Side::Removed, *line)));
    out.extend(new[b..].iter().map(|line| (Side::Added, *line)));
    out
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn text(lines: &[DiffLine]) -> String {
        let mark = |side| match side {
            Side::Same => ' ',
            Side::Removed => '-',
            Side::Added => '+',
            Side::Gap => '~',
        };
        lines.iter().map(|l| format!("{}{}\n", mark(l.side), l.text)).collect()
    }

    #[test]
    fn a_change_is_shown_with_two_lines_around_it() {
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
        let new = "1\n2\n3\nx\n5\n6\n7\n8\n9\nend\n";
        assert_eq!(text(&diff(old, new)), " 2\n 3\n-4\n+x\n 5\n 6\n~\n 8\n 9\n+end\n");
        assert!(diff(old, old).is_empty());
        assert_eq!(text(&diff("", "a\n")), "+a\n");
    }

    #[test]
    fn a_key_is_never_shown_whole() {
        for (line, wanted) in [
            ("apiKey: sk-blc-7Kq2abcdefghijklmnop\u{1b}[2J", "apiKey: sk-blc-7Kq2…"),
            ("x sk-ant-api03-abcdef y", "x sk-ant-api0… y"),
            ("  \"OPENAI_API_KEY\": \"abc\", \"b\": 1", "  \"OPENAI_API_KEY\": …, \"b\": 1"),
            ("password = 'a b' # mine", "password = … # mine"),
            ("Authorization: Bearer abc def", "Authorization: …"),
            ("api_key: abc # mine", "api_key: … # mine"),
        ] {
            assert_eq!(masked(&clean(line)), wanted);
        }
        for harmless in
            ["\"max_tokens\": 16000", "\"apiKeyHelper\": \"blance token codex\"", "args = [\"token\", \"x\"]"]
        {
            assert_eq!(masked(harmless), harmless);
        }
    }

    proptest! {
        #[test]
        fn both_texts_can_be_read_out_of_the_difference(old in proptest::collection::vec("[ab]", 0..12), new in proptest::collection::vec("[ab]", 0..12)) {
            let (old, new): (Vec<&str>, Vec<&str>) = (old.iter().map(String::as_str).collect(), new.iter().map(String::as_str).collect());
            let lines = middle(&old, &new);
            let side = |not: Side| lines.iter().filter(|l| l.0 != not).map(|l| l.1).collect::<Vec<_>>();
            prop_assert_eq!(side(Side::Added), old);
            prop_assert_eq!(side(Side::Removed), new);
        }
    }
}
