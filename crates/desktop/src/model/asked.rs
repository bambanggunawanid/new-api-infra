//! How a question is set. People paste functions and logs into a field that was made for one sentence.

use std::ops::Range;

/// A run of lines of one kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Passage {
    /// Set in the face for code, with its spaces.
    pub code: bool,
    pub at: Range<usize>,
}

/// One short sentence, which may be large.
pub fn is_short(question: &str) -> bool {
    question.chars().nth(140).is_none() && !question.contains('\n')
}

/// Divides a question into words and code: what stands between fences, and lines that look like code.
pub fn passages(question: &str) -> Vec<Passage> {
    let lines: Vec<Range<usize>> = question
        .split_inclusive('\n')
        .scan(0, |at, line| {
            let from = *at;
            *at += line.len();
            Some(from..from + line.trim_end_matches(['\n', '\r']).len())
        })
        .collect();
    let text = |n: usize| lines.get(n).map_or("", |r| &question[r.clone()]);
    let mut out: Vec<Passage> = Vec::new();
    let mut push = |code: bool, from: usize, to: usize| {
        let (Some(first), Some(last)) = (lines.get(from), lines.get(to.saturating_sub(1))) else { return };
        if from < to && !question[first.start..last.end].trim().is_empty() {
            out.push(Passage { code, at: first.start..last.end });
        }
    };
    let (mut from, mut n) = (0, 0);
    while n < lines.len() {
        if text(n).trim_start().starts_with("```") {
            push(false, from, n);
            let end = (n + 1..lines.len()).find(|m| text(*m).trim_start().starts_with("```")).unwrap_or(lines.len());
            push(true, n + 1, end);
            n = end + 1;
            from = n;
            continue;
        }
        let end = code_until(n, lines.len(), &text);
        if end > n {
            push(false, from, n);
            push(true, n, end);
            n = end;
            from = n;
        } else {
            n += 1;
        }
    }
    push(false, from.min(lines.len()), lines.len());
    out
}

/// The end of a run of code that begins with line `n`; `n` when there is none. One such line alone is a sentence.
fn code_until<'a>(n: usize, count: usize, text: &impl Fn(usize) -> &'a str) -> usize {
    let indented = |line: &str| line.starts_with("  ") || line.starts_with('\t');
    let like = |line: &str| {
        indented(line) || line.ends_with(['{', '}', ';']) || line.ends_with("});") || line.starts_with(['}', '{'])
    };
    // A line that only opens something, as in Python, is code when the next one is indented below it.
    let opens = |m: usize| text(m).ends_with([':', '(', '[', ',']) && m + 1 < count && indented(text(m + 1));
    let (mut end, mut hits, mut m) = (n, 0, n);
    while m < count {
        let line = text(m).trim_end();
        if line.trim().is_empty() {
            if hits == 0 {
                break;
            }
        } else if like(line) || opens(m) {
            hits += 1;
            end = m + 1;
        } else {
            break;
        }
        m += 1;
    }
    if hits >= 2 { end } else { n }
}

/// About how many lines a text takes with `wide` letters in one.
pub fn lines(text: &str, wide: usize) -> usize {
    text.lines().map(|l| l.chars().count().div_ceil(wide).max(1)).sum()
}

/// The front of a text with at most this many lines of `wide` letters.
pub fn front(text: &str, most: usize, wide: usize) -> &str {
    let (mut left, mut end) = (most, 0);
    for line in text.split_inclusive('\n') {
        let need = line.trim_end().chars().count().div_ceil(wide).max(1);
        if need > left {
            let cut = line.char_indices().nth(left * wide).map_or(line.len(), |(at, _)| at);
            let word = line[..cut].rfind(' ').unwrap_or(cut);
            return text[..end + word].trim_end();
        }
        left -= need;
        end += line.len();
    }
    text[..end].trim_end()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(question: &str) -> Vec<(bool, &str)> {
        passages(question).into_iter().map(|p| (p.code, &question[p.at])).collect()
    }

    #[test]
    fn pasted_code_is_found_with_and_without_fences() {
        let question = "Please look:\n\nfn total() -> i64 {\n    let a = 1;\n\n    a\n}\n\nWhy is it wrong?";
        assert_eq!(
            read(question),
            [
                (false, "Please look:\n"),
                (true, "fn total() -> i64 {\n    let a = 1;\n\n    a\n}"),
                (false, "\nWhy is it wrong?")
            ]
        );
        assert_eq!(read("Run\n```sh\nls\n```\nnow"), [(false, "Run"), (true, "ls"), (false, "now")]);
        assert_eq!(read("def f(x):\n    return x"), [(true, "def f(x):\n    return x")]);
        assert_eq!(read("One; two.\nThree; four."), [(false, "One; two.\nThree; four.")]);
        assert_eq!(read("```\nopen"), [(true, "open")]);
        assert!(read("").is_empty());
    }

    #[test]
    fn a_long_question_is_cut_at_a_word() {
        assert_eq!(lines("a\n\nbbbbb", 3), 4);
        assert_eq!(front("one\ntwo\nthree", 2, 10), "one\ntwo");
        assert_eq!(front("some words in a line", 1, 12), "some words");
        assert_eq!(front("short", 5, 10), "short");
        assert!(is_short("Why?") && !is_short("a\nb") && !is_short(&"x".repeat(141)));
    }
}
