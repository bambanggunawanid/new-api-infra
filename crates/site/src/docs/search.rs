//! The search: over pages, their sections and the rows of the error table (PAR-186). It lies in the program, so it works
//! without a script and asks nobody else.

use blance_markdown::{Block, Document, runs_text};
use serde::Serialize;

use super::book::DocPage;
use super::tables::{endpoint_path, errors, price_words};
use crate::offer::Listed;
use crate::texts::plain;

/// Longer questions are cut.
const MOST_LETTERS: usize = 100;
const MOST_WORDS: usize = 8;
const MOST_FOUND: usize = 24;
/// Letters of the text around a word that was found.
const AROUND: usize = 150;

#[derive(Default)]
pub(super) struct Index {
    entries: Vec<Section>,
}

/// A place somebody can land on.
struct Section {
    href: String,
    page: String,
    /// Empty: the page itself.
    title: String,
    text: String,
    /// What is searched: small letters without hyphens, so that `email` finds `e-mail`. `also_low` has words that people
    /// type and that do not stand there.
    page_low: String,
    title_low: String,
    text_low: String,
    also_low: String,
    /// The status of an error that a program can get.
    status: Option<u16>,
}

const FILLERS: &[&str] = &[
    "a", "an", "and", "are", "can", "do", "does", "for", "get", "how", "i", "in", "is", "it", "me", "my", "of", "on",
    "or", "should", "the", "to", "what", "when", "where", "which", "why", "will", "with", "you", "your",
];

/// Other words for a place.
const ALSO: &[(&str, &str)] = &[
    ("/docs/billing#refunds", "money back return repay cancel"),
    ("/docs/billing#add-credit", "topup buy pay deposit"),
    ("/docs/billing#top-up-codes", "voucher coupon promo"),
    ("/docs/authentication#cap", "limit budget spending"),
    ("/docs/support#if-a-key-leaks", "stolen lost leaked"),
];

/// One line of the answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct Found {
    pub href: String,
    pub page: String,
    pub title: String,
    /// The text around the first word: pieces, and whether a piece is one of the words.
    pub text: Vec<(String, bool)>,
    pub is_error: bool,
}

impl Section {
    fn new(href: String, page: &str, title: &str, text: String) -> Self {
        let also = ALSO.iter().find(|(place, _)| *place == href).map_or("", |(_, words)| words);
        Self {
            page_low: low(page),
            title_low: low(title),
            text_low: low(&text),
            also_low: also.to_owned(),
            page: page.to_owned(),
            title: title.to_owned(),
            href,
            text,
            status: None,
        }
    }

    /// How well this place fits. `None`: a word is missing.
    fn points(&self, words: &[Word]) -> Option<u32> {
        let is_page = self.title.is_empty();
        let mut points = 0;
        for word in words {
            let (title, page) = (word.is_in(&self.title_low), word.is_in(&self.page_low));
            let text = word.places(&self.text_low).take(5).count();
            let also = word.is_in(&self.also_low);
            let status = self.status.is_some_and(|status| word.0 == status.to_string());
            if !(title || text > 0 || also || (page && (is_page || self.status.is_some()))) {
                return None;
            }
            points += u32::from(title) * 20
                + u32::from(page) * (if is_page { 25 } else { 4 })
                + u32::try_from(text).unwrap_or(0)
                + u32::from(word.begins_in(&self.text_low)) * 2
                + u32::from(also) * 25
                + u32::from(status) * 60;
        }
        Some(points).filter(|points| *points > 0)
    }
}

fn low(text: &str) -> String {
    text.to_lowercase().replace('-', "")
}

/// One word that was typed: small letters, no hyphens, no marks at its ends.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Word(String);

impl Word {
    /// One or two letters stand in nearly every word, so they only count alone.
    fn must_stand_alone(&self) -> bool {
        self.0.chars().count() < 3
    }

    fn places<'t>(&'t self, text: &'t str) -> impl Iterator<Item = usize> + 't {
        let is_edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        text.match_indices(&self.0).map(|(at, _)| at).filter(move |at| {
            !self.must_stand_alone()
                || (is_edge(text[..*at].chars().next_back()) && is_edge(text[at + self.0.len()..].chars().next()))
        })
    }

    fn is_in(&self, text: &str) -> bool {
        self.places(text).next().is_some()
    }

    fn begins_in(&self, text: &str) -> bool {
        self.places(text).any(|at| !text[..at].ends_with(char::is_alphanumeric))
    }

    /// The first place in a shown text from `from` on, and its length. Hyphens inside the word do not count.
    fn shown_in(&self, text: &[char], from: usize) -> Option<(usize, usize)> {
        let is_edge = |c: Option<&char>| c.is_none_or(|c| !c.is_alphanumeric());
        (from..text.len()).find_map(|start| {
            let mut at = start;
            for (n, letter) in self.0.chars().enumerate() {
                while n > 0 && text.get(at) == Some(&'-') {
                    at += 1;
                }
                if text.get(at) != Some(&letter) {
                    return None;
                }
                at += 1;
            }
            let alone = is_edge(start.checked_sub(1).and_then(|n| text.get(n))) && is_edge(text.get(at));
            (alone || !self.must_stand_alone()).then_some((start, at - start))
        })
    }
}

impl Index {
    /// Adds a page with its sections, and what this server fills into it.
    pub fn add(&mut self, page: &DocPage, document: &Document, listed: &[Listed]) {
        let mut start = 0;
        let mut head: Option<(String, String)> = None;
        let blocks = &document.blocks;
        for at in 0..=blocks.len() {
            let next = match blocks.get(at) {
                Some(Block::Heading(h)) if h.level <= 3 => Some((h.anchor.clone(), runs_text(&h.text))),
                Some(_) => continue,
                None => None,
            };
            let text = plain(&blocks[start..at]);
            match &head {
                None => {
                    let text = format!("{} {text}", page.summary);
                    self.entries.push(Section::new(page.path.clone(), &page.title, "", text));
                }
                Some((anchor, title)) => {
                    let href = format!("{}#{anchor}", page.path);
                    self.entries.push(Section::new(href, &page.title, title, text));
                }
            }
            head = next;
            start = at + 1;
        }
        if page.name == "errors" {
            for row in errors() {
                let href = format!("{}#{}", page.path, row.code);
                let text = format!("{} {} {}", row.http, row.says, row.fix);
                let section = Section::new(href, &page.title, row.code, text);
                self.entries.push(Section {
                    status: Some(row.http),
                    also_low: "error status code".to_owned(),
                    ..section
                });
            }
        }
        if page.name == "models" {
            for model in listed {
                let href = format!("{}#price-{}", page.path, model.card.id.to_lowercase());
                self.entries.push(Section::new(href, &page.title, &model.card.id, words_of(model)));
            }
        }
    }

    /// The address of an error, when exactly its code was typed.
    pub fn error(&self, typed: &str) -> Option<&str> {
        let typed = typed.trim().to_lowercase();
        self.entries.iter().find(|e| e.status.is_some() && e.title == typed).map(|e| e.href.as_str())
    }

    /// The places that have every word, the best first. `sign-in` is one word, and when nobody writes it so, two.
    pub fn find(&self, typed: &str) -> Vec<Found> {
        let found = self.find_all(&words(typed));
        if found.is_empty() && typed.contains('-') { self.find_all(&words(&typed.replace('-', " "))) } else { found }
    }

    fn find_all(&self, words: &[Word]) -> Vec<Found> {
        if words.is_empty() {
            return Vec::new();
        }
        let whole = |with: &str| words.iter().map(|word| word.0.as_str()).collect::<Vec<_>>().join(with);
        let (spaced, joined) = (whole(" "), whole("_"));
        // The small words of a question say nothing about where its answer stands.
        let telling: Vec<Word> = words.iter().filter(|word| !FILLERS.contains(&word.0.as_str())).cloned().collect();
        let words = if telling.is_empty() { words } else { &telling };
        let mut hits: Vec<(u32, usize)> = Vec::new();
        for (at, entry) in self.entries.iter().enumerate() {
            if let Some(points) = entry.points(words) {
                let exact = entry.title_low == spaced || entry.title_low == joined;
                hits.push((points + u32::from(exact) * 100, at));
            }
        }
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        hits.truncate(MOST_FOUND);
        hits.into_iter().filter_map(|(_, at)| self.entries.get(at)).map(|entry| found(entry, words)).collect()
    }
}

/// What was typed. Marks around a word are not part of it: `"cap"?` asks for `cap`.
fn words(typed: &str) -> Vec<Word> {
    let typed: String = typed.chars().take(MOST_LETTERS).collect();
    let words = typed.split_whitespace().map(|word| low(word.trim_matches(|c: char| !c.is_alphanumeric())));
    words.filter(|word| !word.is_empty()).take(MOST_WORDS).map(Word).collect()
}

/// What the search knows of a model that is sold.
fn words_of(model: &Listed) -> String {
    let card = &model.card;
    let paths: Vec<&str> = card.endpoints.iter().map(|e| endpoint_path(*e)).collect();
    let mut out = format!("{} {}. {}", card.maker, price_words(&model.price), paths.join(", "));
    if card.name != card.id {
        out = format!("{}, {out}", card.name);
    }
    out
}

fn found(entry: &Section, words: &[Word]) -> Found {
    let text: Vec<char> = entry.text.chars().collect();
    // Small letters can be longer than large ones, so places are counted in letters of the shown text.
    let low: Vec<char> = text.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let first = words.iter().filter_map(|w| w.shown_in(&low, 0)).min().map_or(0, |place| place.0);
    let mut start = first.saturating_sub(40);
    while start > 0 && !text[start - 1].is_whitespace() {
        start -= 1;
    }
    let mut end = (start + AROUND).min(text.len());
    while end < text.len() && !text[end].is_whitespace() {
        end += 1;
    }
    let mut pieces: Vec<(String, bool)> = Vec::new();
    if start > 0 {
        pieces.push(("… ".to_owned(), false));
    }
    let mut here = start;
    while here < end {
        // Of two words that begin at one place the longer one is marked.
        let next = words.iter().filter_map(|w| w.shown_in(&low, here)).filter(|(n, _)| *n < end);
        let Some((n, length)) = next.min_by_key(|(n, length)| (*n, std::cmp::Reverse(*length))) else { break };
        if n > here {
            pieces.push((text[here..n].iter().collect(), false));
        }
        let stop = (n + length).min(end);
        pieces.push((text[n..stop].iter().collect(), true));
        here = stop.max(here + 1);
    }
    if here < end {
        pieces.push((text[here..end].iter().collect(), false));
    }
    if end < text.len() {
        pieces.push((" …".to_owned(), false));
    }
    Found {
        href: entry.href.clone(),
        page: entry.page.clone(),
        title: if entry.title.is_empty() { entry.page.clone() } else { entry.title.clone() },
        text: pieces,
        is_error: entry.status.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn index() -> Index {
        let section = |href: &str, page: &str, title: &str, text: &str, status| {
            let section = Section::new(href.to_owned(), page, title, text.to_owned());
            Section { status, ..section }
        };
        Index {
            entries: vec![
                section("/docs/limits", "Limits", "", "How many requests you can send.", None),
                section(
                    "/docs/limits#per-minute",
                    "Limits",
                    "Requests per minute",
                    "300 requests a minute. rate_limited",
                    None,
                ),
                section(
                    "/docs/errors#rate_limited",
                    "Errors",
                    "rate_limited",
                    "429 Too many requests. Wait.",
                    Some(429),
                ),
            ],
        }
    }

    #[test]
    fn par_186_a_code_leads_to_its_row() {
        let index = index();
        assert_eq!(index.find("rate_limited")[0].href, "/docs/errors#rate_limited");
        assert_eq!(index.find("rate limited")[0].href, "/docs/errors#rate_limited");
        assert_eq!(index.error(" Rate_Limited "), Some("/docs/errors#rate_limited"));
        assert_eq!(index.error("rate"), None);
        assert_eq!(index.find("limits")[0].href, "/docs/limits", "the page itself comes first");
    }

    #[test]
    fn every_word_must_be_there_and_is_marked() {
        let index = index();
        let found = index.find("Many send");
        assert_eq!(found.len(), 1);
        let marked: Vec<&str> = found[0].text.iter().filter(|p| p.1).map(|p| p.0.as_str()).collect();
        assert_eq!(marked, ["many", "send"]);
        assert!(index.find("many nonsense").is_empty() && index.find("  ").is_empty());
    }

    #[test]
    fn marks_and_hyphens_do_not_hide_a_word() {
        let entry = Section::new("/a".into(), "Page", "", "I sign in with my e-mail address. Pay in credit.".into());
        let index = Index { entries: vec![entry] };
        for typed in ["address?", "\"email\"", "E-Mail", "(sign-in)", "pay !"] {
            assert_eq!(index.find(typed).len(), 1, "{typed}");
        }
        assert!(index.find("?!").is_empty());
        let marked =
            |typed: &str| index.find(typed)[0].text.iter().filter(|p| p.1).map(|p| p.0.clone()).collect::<Vec<_>>();
        assert_eq!(marked("email"), ["e-mail"]);
        assert_eq!(marked("how do I pay"), ["Pay"], "small words are not marked");
        assert!(index.find("re").is_empty());
    }

    #[test]
    fn a_status_leads_to_its_codes() {
        let index = index();
        assert_eq!(index.find("429")[0].href, "/docs/errors#rate_limited");
        assert_eq!(index.find("error 429")[0].href, "/docs/errors#rate_limited");
    }

    proptest! {
        #[test]
        fn nothing_that_is_typed_stops_the_search(typed in "\\PC{0,200}") {
            index().find(&typed);
        }

        #[test]
        fn the_shown_text_is_that_of_the_page(text in "[a-zA-ZİßÉé _]{1,300}", word in "[a-zé]{1,4}") {
            let entry = Section::new("/x".into(), "Page", "", text.clone());
            let shown: String = found(&entry, &[Word(word)]).text.into_iter().map(|p| p.0).collect();
            let inner = shown.trim_start_matches("… ").trim_end_matches(" …");
            prop_assert!(text.contains(inner));
        }
    }
}
