use blance_markdown::clean;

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

/// The difference between two texts, with a little of what stands around it. `secret` is shown as `sk-blc-7Kq2…`.
pub(super) fn diff(old: &str, new: &str, secret: &str) -> Vec<DiffLine> {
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
            out.push(DiffLine { side: *side, text: shown(text, secret) });
        } else if out.last().is_some_and(|last| last.side != Side::Gap) {
            out.push(DiffLine { side: Side::Gap, text: String::new() });
        }
    }
    if out.last().is_some_and(|last| last.side == Side::Gap) {
        out.pop();
    }
    out
}

fn shown(line: &str, secret: &str) -> String {
    let line = if secret.len() > 11 {
        line.replace(secret, &format!("{}…", secret.chars().take(11).collect::<String>()))
    } else {
        line.to_owned()
    };
    clean(&line)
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
        assert_eq!(text(&diff(old, new, "")), " 2\n 3\n-4\n+x\n 5\n 6\n~\n 8\n 9\n+end\n");
        assert!(diff(old, old, "").is_empty());
        assert_eq!(text(&diff("", "a\n", "")), "+a\n");
    }

    #[test]
    fn a_key_is_never_shown_whole() {
        let key = "sk-blc-7Kq2abcdefghijklmnop";
        let shown = text(&diff("", &format!("apiKey: {key}\u{1b}[2J\n"), key));
        assert_eq!(shown, "+apiKey: sk-blc-7Kq2…\n");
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
