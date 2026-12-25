//! Cuts an answer into parts that are drawn one by one. Only the last part grows while an answer is written, and only the
//! parts that can be seen are laid out, so a book costs as much as a page.
//!
//! Every part is Markdown that can be read alone: a block of code or a table that is cut gets its first line again. The
//! cuts depend only on the text and never on the pieces it arrived in.
//!
//! Here is also the limit for what no honest text needs and no parser survives: hundreds of lists in lists.

use std::fmt::Write as _;
use std::ops::Range;

/// A part of this length ends at the next place where a new block begins.
const SOFT: usize = 2_400;
/// A part of this length ends with its line. Below the length up to which the toolkit reads a text at once, so that a part
/// never appears empty for a moment.
const HARD: usize = 3_400;
/// A single line is broken after this many bytes, only for the eye: copies have it whole.
const LINE: usize = 2_000;
/// Blocks in blocks, and marks in marks. The toolkit draws them one inside the other on the stack of the main thread, which
/// is only 1 MB on Windows.
const DEEP: usize = 12;
/// Addresses at the end of a text that links refer to by name.
const NAMED: usize = 200;

/// What stands again at the front of a part, because it was cut.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Again {
    Nothing,
    /// The line that opened the block of code.
    Fence(Range<usize>),
    /// The head of the table and the line below it.
    Table(Range<usize>),
    /// A line goes on.
    Line,
}

/// What a part holds. Lines of words must be shorter than code or a table, so these stand alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Words,
    Code,
    Table,
}

/// One part of the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// Its place in the whole text.
    pub at: Range<usize>,
    pub kind: Kind,
    again: Again,
    /// It begins inside this block of code; the place is that of the opening line.
    pub inside: Option<usize>,
    /// It goes on where the part before was cut, so there is no space between them.
    pub joined: bool,
    /// It ends inside a block of code that goes on in the next part.
    pub goes_on: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Fence {
    mark: u8,
    length: usize,
    line: Range<usize>,
}

/// The parts of one text, which may still grow.
#[derive(Clone, Debug, Default)]
pub struct Pages {
    done: Vec<Page>,
    /// The part that is still open, if anything was read.
    open: Option<Page>,
    /// Everything before has been looked at.
    seen: usize,
    /// The open line was broken: its rest is not the beginning of a line.
    broken: bool,
    fence: Option<Fence>,
    /// The line before was empty, or closed a block of code.
    gap: bool,
    list: bool,
    table: Option<Range<usize>>,
    before: Range<usize>,
    /// The line before began at the left edge, outside of a list.
    before_edge: bool,
    /// `[name]: address`, wherever it stands.
    named: Vec<(String, Range<usize>)>,
    length: usize,
}

impl Page {
    /// What a block of code is written in, by the word after its fence.
    pub fn language<'a>(&self, text: &'a str) -> &'a str {
        let line = text.get(self.at.start..self.at.end).unwrap_or_default().lines().next().unwrap_or_default();
        let fits = self.kind == Kind::Code && self.inside.is_none();
        let word = line.trim_start().trim_start_matches(['`', '~']).split_whitespace().next();
        word.filter(|w| fits && w.len() <= 24 && w.is_ascii()).unwrap_or_default()
    }
}

impl Pages {
    /// The parts of a text that is complete or not.
    pub fn of(text: &str) -> Self {
        let mut pages = Self::default();
        pages.follow(text);
        pages
    }

    /// Takes the same text again, longer than before.
    pub fn follow(&mut self, text: &str) {
        if text.len() < self.length {
            *self = Self::default();
        }
        self.length = text.len();
        while let Some(rest) = text.get(self.seen..).filter(|r| !r.is_empty()) {
            self.open.get_or_insert_with(|| page(self.seen, Again::Nothing, None));
            let end = rest.bytes().take(LINE).position(|b| b == b'\n');
            if let Some(end) = end {
                self.line(text, self.seen..self.seen + end + 1);
                continue;
            }
            // The line has no end yet, and may never get one, or is a very long one. After code or a table it stands on
            // its own at once.
            let block = self.open.as_ref().is_some_and(|p| p.kind != Kind::Words && p.at.start < self.seen);
            let stands = self.fence.is_none() && self.gap && !self.list && !self.broken;
            if block && stands && !rest.starts_with(char::is_whitespace) {
                self.cut(self.seen, Again::Nothing, None);
            }
            if rest.len() < LINE {
                break;
            }
            self.break_line(text);
        }
        if let Some(open) = &mut self.open {
            open.at.end = text.len();
        }
    }

    /// How many parts there are now.
    pub fn len(&self) -> usize {
        self.done.len() + usize::from(self.open.as_ref().is_some_and(|p| !p.at.is_empty()))
    }

    /// There is no text.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// One part.
    pub fn get(&self, n: usize) -> Option<&Page> {
        self.done.get(n).or(self.open.as_ref().filter(|p| n == self.done.len() && !p.at.is_empty()))
    }

    /// The part that holds this place of the text.
    pub fn holding(&self, at: usize) -> usize {
        self.done.partition_point(|p| p.at.end <= at).min(self.len().saturating_sub(1))
    }

    fn cut(&mut self, at: usize, again: Again, inside: Option<usize>) {
        let mut next = page(at, again, inside);
        next.joined = inside.is_some() || self.table.is_some();
        if let Some(mut old) = self.open.replace(next) {
            old.at.end = at;
            old.goes_on = inside.is_some();
            // The beginning of a table is known only with its second line, so the part before may be empty.
            if !old.at.is_empty() {
                self.done.push(old);
            }
        }
        self.gap = false;
    }

    /// A line without an end: it is broken at a space, if there is one.
    fn break_line(&mut self, text: &str) {
        let from = self.seen;
        let most = (from + LINE..).find(|at| text.is_char_boundary(*at)).unwrap_or(text.len());
        let space = text[from..most].rfind(' ').filter(|at| *at > LINE / 2).map(|at| from + at + 1);
        let at = space.unwrap_or(most);
        match self.fence.clone() {
            Some(fence) => self.cut(at, Again::Fence(fence.line.clone()), Some(fence.line.start)),
            None => self.cut(at, Again::Line, None),
        }
        self.broken = true;
        self.seen = at;
    }

    fn line(&mut self, text: &str, at: Range<usize>) {
        let line = &text[at.clone()];
        self.seen = at.end;
        let begins = !std::mem::take(&mut self.broken);
        let from = self.open.as_ref().map_or(at.start, |p| p.at.start);
        let length = at.start - from;
        if let Some(fence) = &self.fence {
            if begins && closes(line, fence) {
                self.fence = None;
                self.gap = true;
            } else if length >= HARD && begins {
                let head = fence.line.clone();
                self.cut(at.start, Again::Fence(head.clone()), Some(head.start));
            }
            return;
        }
        if line.trim().is_empty() {
            (self.gap, self.table) = (true, None);
            return;
        }
        let rest = line.trim_start_matches([' ', '\t']);
        let edge = line.len() == rest.len() && begins;
        let item = marker(rest).is_some_and(|_| !rest.starts_with('>'));
        let fence = opens(rest, &at).filter(|_| begins);
        let kind = self.open.as_ref().map_or(Kind::Words, |p| p.kind);
        // A cut forgets it, and the end of a list depends on it.
        let gap = self.gap;
        let new = edge && (fence.is_some() || rest.starts_with('#') || self.gap && !(self.list && item));
        if new && (length >= SOFT || length > 0 && (fence.is_some() || kind != Kind::Words)) {
            self.table = None;
            self.cut(at.start, Again::Nothing, None);
        } else if length >= HARD && begins {
            let again = self.table.clone().map_or(Again::Nothing, Again::Table);
            self.cut(at.start, again, None);
        }
        self.list = item || self.list && !(gap && edge);
        if edge && self.before_edge && self.table.is_none() && is_rule_of_table(rest) && self.before.end == at.start {
            let head = self.before.start;
            if self.open.as_ref().is_some_and(|p| head > p.at.start) {
                self.cut(head, Again::Nothing, None);
            }
            self.table = Some(head..at.end);
            self.set(Kind::Table);
        }
        if edge && fence.is_some() {
            self.set(Kind::Code);
        }
        if edge
            && self.named.len() < NAMED
            && let Some(name) = name_of(rest)
        {
            self.named.push((name, at.clone()));
        }
        self.gap = false;
        self.fence = fence;
        self.before_edge = edge && !self.list && text[at.clone()].contains('|');
        self.before = at;
    }

    fn set(&mut self, kind: Kind) {
        if let Some(open) = &mut self.open {
            open.kind = kind;
        }
    }

    /// The part as Markdown that can be read alone and that no parser stumbles over.
    pub fn source(&self, text: &str, n: usize) -> String {
        let Some(page) = self.get(n) else { return String::new() };
        let mut out = String::with_capacity(page.at.len() + 64);
        let mut own = &text[page.at.clone()];
        match &page.again {
            Again::Nothing => {}
            Again::Line => own = own.trim_start_matches(' '),
            Again::Fence(line) | Again::Table(line) => {
                out.push_str(text[line.clone()].trim_end_matches('\n'));
                out.push('\n');
            }
        }
        let inside = match &page.again {
            Again::Fence(line) => opens(text[line.clone()].trim_start_matches([' ', '\t']), line),
            _ => None,
        };
        calm(own, inside, &mut out);
        // Links find their address by name, also when it stands in another part.
        for (name, line) in &self.named {
            if !page.at.contains(&line.start) && has_name(own, name) {
                write!(out, "\n\n{}", text[line.clone()].trim_end()).ok();
            }
        }
        out
    }
}

fn page(at: usize, again: Again, inside: Option<usize>) -> Page {
    let kind = match again {
        Again::Nothing | Again::Line => Kind::Words,
        Again::Fence(_) => Kind::Code,
        Again::Table(_) => Kind::Table,
    };
    Page { at: at..at, kind, again, inside, joined: false, goes_on: false }
}

/// The whole block of code whose first line stands at this place.
pub(super) fn code_at(text: &str, at: usize) -> Option<String> {
    let rest = text.get(at..)?;
    let end = rest.find('\n')? + 1;
    let fence = opens(rest[..end].trim_start_matches([' ', '\t']), &(0..end))?;
    let code = rest[end..].split_inclusive('\n').take_while(|line| !closes(line, &fence));
    Some(code.collect())
}

fn has_name(text: &str, name: &str) -> bool {
    text.contains(&format!("[{name}]"))
}

/// The name in `[name]: address`.
fn name_of(line: &str) -> Option<String> {
    let (name, address) = line.strip_prefix('[')?.split_once("]:")?;
    let fits = !name.is_empty() && !name.contains(['[', ']']) && !name.starts_with('^') && !address.trim().is_empty();
    fits.then(|| name.to_owned())
}

/// `|:--|--:|`
fn is_rule_of_table(line: &str) -> bool {
    let line = line.trim_end();
    line.contains('-') && line.contains('|') && line.bytes().all(|b| matches!(b, b'|' | b'-' | b':' | b' '))
}

fn opens(rest: &str, line: &Range<usize>) -> Option<Fence> {
    let mark = *rest.as_bytes().first().filter(|b| matches!(b, b'`' | b'~'))?;
    let length = rest.bytes().take_while(|b| *b == mark).count();
    // Backticks followed by more backticks are code inside a sentence.
    let real = length >= 3 && (mark == b'~' || !rest[length..].contains('`'));
    real.then(|| Fence { mark, length, line: line.clone() })
}

fn closes(line: &str, fence: &Fence) -> bool {
    let rest = line.trim_start_matches([' ', '\t']);
    let length = rest.bytes().take_while(|b| *b == fence.mark).count();
    length >= fence.length && rest[length..].trim().is_empty()
}

/// The length of the sign for a quote or a list item that a line begins with.
fn marker(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let length = match bytes.first()? {
        b'>' => return Some(1),
        b'-' | b'+' | b'*' => 1,
        _ => match bytes.iter().take_while(|b| b.is_ascii_digit()).count() {
            n @ 1..=9 if matches!(bytes.get(n), Some(b'.' | b')')) => n + 1,
            _ => return None,
        },
    };
    matches!(bytes.get(length), None | Some(b' ' | b'\t' | b'\n')).then_some(length)
}

/// Copies Markdown and takes the meaning from every sign that would open one more thing than [`DEEP`].
fn calm(text: &str, mut fence: Option<Fence>, out: &mut String) {
    let mut marks = Marks::default();
    for line in text.split_inclusive('\n') {
        if let Some(open) = &fence {
            if closes(line, open) {
                fence = None;
            }
            out.push_str(line);
            continue;
        }
        let rest = line.trim_start_matches([' ', '\t']);
        if rest.trim().is_empty() {
            marks = Marks::default();
        }
        fence = opens(rest, &(0..0));
        if fence.is_some() {
            marks = Marks::default();
            out.push_str(line);
            continue;
        }
        // Lists in lists also grow with the space in front of them.
        let blank = line.len() - rest.len();
        out.push_str(&line[..blank.min(DEEP * 4)]);
        let (signs, more) = signs(rest);
        out.push_str(&rest[..signs]);
        let words = &rest[signs..];
        if more {
            let digits = words.bytes().take_while(u8::is_ascii_digit).count();
            out.push_str(&words[..digits]);
            out.push('\\');
            marks.copy(&words[digits..], out);
        } else {
            marks.copy(words, out);
        }
    }
}

/// The length of the signs for quotes and lists at the front of a line, and whether there are more than allowed.
fn signs(line: &str) -> (usize, bool) {
    let mut end = 0;
    for _ in 0..DEEP {
        let rest = line[end..].trim_start_matches([' ', '\t']);
        let Some(length) = marker(rest) else { return (end, false) };
        end = line.len() - rest.len() + length;
    }
    let rest = line[end..].trim_start_matches([' ', '\t']);
    let start = line.len() - rest.len();
    (start, marker(rest).is_some())
}

/// Marks for bold, italic and links that are open in a paragraph.
#[derive(Default)]
struct Marks {
    open: usize,
    links: usize,
}

impl Marks {
    fn copy(&mut self, words: &str, out: &mut String) {
        let bytes = words.as_bytes();
        // Nearly every line is copied as it is.
        if self.open + self.links == 0
            && bytes.iter().filter(|b| matches!(b, b'*' | b'_' | b'~' | b'[')).count() <= DEEP
        {
            self.count(words);
            out.push_str(words);
            return;
        }
        let line = words.trim();
        if line.len() > 2 && line.bytes().all(|b| b == line.as_bytes()[0]) {
            // A line across the page.
            out.push_str("---\n");
            return;
        }
        let mut at = 0;
        while at < bytes.len() {
            let b = bytes[at];
            let run = bytes[at..].iter().take_while(|c| **c == b).count();
            match b {
                b'*' | b'_' | b'~' => {
                    let closes = at > 0 && !bytes[at - 1].is_ascii_whitespace();
                    let opens = bytes.get(at + run).is_some_and(|c| !c.is_ascii_whitespace());
                    if opens && !closes && self.open >= DEEP || run > 3 {
                        (0..run).for_each(|_| out.extend(['\\', char::from(b)]));
                    } else {
                        self.step(opens, closes);
                        out.push_str(&words[at..at + run]);
                    }
                    at += run;
                }
                b'[' => {
                    if self.links >= DEEP {
                        out.push('\\');
                    } else {
                        self.links += 1;
                    }
                    out.push('[');
                    at += 1;
                }
                b']' => {
                    self.links = self.links.saturating_sub(1);
                    out.push(']');
                    at += 1;
                }
                _ => {
                    let plain =
                        bytes[at..].iter().take_while(|c| !matches!(c, b'*' | b'_' | b'~' | b'[' | b']')).count();
                    out.push_str(&words[at..at + plain]);
                    at += plain;
                }
            }
        }
    }

    fn step(&mut self, opens: bool, closes: bool) {
        match (opens, closes) {
            (true, false) => self.open += 1,
            (false, true) => self.open = self.open.saturating_sub(1),
            _ => {}
        }
    }

    /// Follows a short line without changing it.
    fn count(&mut self, words: &str) {
        let count = |c: char| words.matches(c).count();
        self.links = (self.links + count('[')).saturating_sub(count(']'));
        let runs = words.split_whitespace().map(|w| {
            let mark = |c: char| matches!(c, '*' | '_' | '~');
            (w.starts_with(mark), w.trim_end_matches(['.', ',', ':', ';', '!', '?', ')']).ends_with(mark))
        });
        for (opens, closes) in runs {
            self.step(opens, false);
            self.step(false, closes);
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn sources(text: &str) -> Vec<String> {
        let pages = Pages::of(text);
        (0..pages.len()).map(|n| pages.source(text, n)).collect()
    }

    fn whole(pages: &Pages) -> Vec<Range<usize>> {
        (0..pages.len()).filter_map(|n| pages.get(n)).map(|p| p.at.clone()).collect()
    }

    #[test]
    fn words_code_and_tables_are_parts_of_their_own() {
        let text = "Words.\n\n```rust\nfn a() {}\n```\n\nMore.\n| a | b |\n|---|---|\n| 1 | 2 |\n\n- item\n\n  ```\n  x\n  ```\n- item\n";
        let pages = Pages::of(text);
        let kinds: Vec<Kind> = (0..pages.len()).map(|n| pages.get(n).unwrap().kind).collect();
        assert_eq!(
            kinds,
            [Kind::Words, Kind::Code, Kind::Words, Kind::Table, Kind::Words],
            "code inside a list stays there"
        );
        assert_eq!(sources(text)[2], "More.\n");
    }

    #[test]
    fn words_after_code_or_a_table_are_not_drawn_inside_it_while_their_line_is_open() {
        for block in ["```sql\nSELECT 1;\n```\n", "```sql\nSELECT 1;\n```\n\n", "| a | b |\n|---|---|\n| 1 | 2 |\n\n"] {
            for text in ["Every", "| Query |", "Every index\nmore\n", "- one\n"] {
                let whole = format!("- a list\n\n{block}{text}");
                let mut grown = Pages::default();
                (1..=whole.len()).for_each(|end| grown.follow(&whole[..end]));
                for pages in [Pages::of(&whole), grown] {
                    assert_eq!(pages.len(), 3, "{whole}");
                    assert_eq!(pages.get(2).map(|p| (p.kind, &whole[p.at.clone()])), Some((Kind::Words, text)));
                }
            }
        }
    }

    #[test]
    fn a_short_answer_is_one_part_and_stays_as_it_is() {
        let text = "# Title\n\nSome **bold** words, `code_with_marks` and [a link](https://a.example/x_y).\n\n- one\n- two\n\n> said\n";
        assert_eq!(sources(text), [text]);
        assert!(sources("").is_empty());
    }

    #[test]
    fn code_that_is_cut_is_code_again_and_is_copied_whole() {
        let body = "let line = \"of code\";\n".repeat(600);
        let text = format!("Before.\n\n```rust\n{body}```\nAfter.\n");
        let all = sources(&text);
        assert!(all.len() > 3);
        assert!(all[1..all.len() - 1].iter().all(|s| s.starts_with("```rust\nlet line")), "{:?}", &all[1][..40]);
        let pages = Pages::of(&text);
        let second = pages.get(2).unwrap();
        assert_eq!(code_at(&text, second.inside.unwrap()).as_deref(), Some(body.as_str()));
        assert!(pages.get(1).unwrap().goes_on && !pages.get(all.len() - 1).unwrap().goes_on);
    }

    #[test]
    fn a_table_that_is_cut_has_its_head_again() {
        let text = format!("| a | b |\n|---|--:|\n{}", "| some words in a cell | 12 |\n".repeat(400));
        assert!(sources(&text).iter().all(|s| s.starts_with("| a | b |\n|---|--:|\n| some")));
    }

    #[test]
    fn a_link_finds_its_address_in_another_part() {
        let text = format!("See [the page][1].\n\n{}\n\n[1]: https://a.example\n", "Words and words.\n\n".repeat(400));
        assert!(sources(&text)[0].ends_with("\n\n[1]: https://a.example"));
    }

    #[test]
    fn nothing_stands_deeper_than_allowed() {
        let all = sources(&("> ".repeat(500) + "x"));
        assert!(all[0].starts_with(&("> ".repeat(DEEP) + "\\> >")), "{}", all[0]);
        assert!(sources(&("1. ".repeat(100) + "x"))[0].contains(" 1\\. 1. "));
        let marks = sources(&"**a _b ".repeat(100));
        assert_eq!(marks[0].matches("**a").count(), DEEP / 2);
    }

    fn block() -> impl Strategy<Value = String> {
        prop_oneof![
            "[a-z ]{0,40}\n",
            Just("\n".to_owned()),
            "(- |1\\. |> |# )[a-z*_]{1,30}\n",
            Just("```\n".to_owned()),
            "[a-z\u{e9}\u{1f642} ]{1500,2600}\n",
            Just("| a | b |\n|---|---|\n".to_owned()),
            Just("| 1 | 2 |\n".repeat(200)),
            Just("some code;\n".repeat(200)),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        /// However the text arrives: the same parts, nothing lost, nothing twice, and none longer than allowed.
        #[test]
        fn the_parts_are_the_text(blocks in prop::collection::vec(block(), 0..24), cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..12)) {
            let text = blocks.concat();
            let at_once = Pages::of(&text);
            let mut places: Vec<usize> = cuts.iter().map(|c| c.index(text.len() + 1)).filter(|at| text.is_char_boundary(*at)).collect();
            places.sort_unstable();
            let mut slowly = Pages::default();
            for place in places {
                slowly.follow(&text[..place]);
            }
            slowly.follow(&text);
            prop_assert_eq!(whole(&at_once), whole(&slowly));
            let joined: String = whole(&at_once).into_iter().map(|r| &text[r]).collect();
            prop_assert_eq!(&joined, &text);
            for n in 0..at_once.len() {
                prop_assert!(at_once.get(n).unwrap().at.len() <= HARD + LINE + 4);
                prop_assert_eq!(at_once.source(&text, n), slowly.source(&text, n));
            }
        }
    }
}
