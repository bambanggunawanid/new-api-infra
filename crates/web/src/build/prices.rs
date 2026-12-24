//! `/app/build/prices`: what credit buys, the price of every model, and what a month would cost (PAR-095 to PAR-097).

use blance_money::text::{count, plural};
use blance_money::{MAX_AMOUNT, Micros};
use blance_shapes::{Endpoint, ModelCard};
use blance_ui::Section;
use serde::{Deserialize, Serialize};

use super::{Choice, Sold, menu, number, sold};
use crate::base::{Asks, Console, F, Outcome, Who as _};
use crate::find::is_whole_key;
use crate::money::ANSWER;

/// The amount that every model is compared by, in whole rupiah.
const COMPARED: i64 = 100_000;
/// About so many tiles stand for the most answers.
const TILES: u64 = 52;

/// A question and its answer, in tokens.
pub(super) const QUESTION: (u64, u64) = (150, 350);

/// A size of one answer: its word in the address, its name, tokens in and out.
const SIZES: [(&str, &str, (u64, u64)); 3] = [
    ("short", "A question", QUESTION),
    ("code", "A page of code", ANSWER),
    ("long", "A long document", (40_000, 1_500)),
];
const USUAL: &str = "code";

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Asked {
    q: String,
    size: String,
    model: String,
    requests: Option<String>,
    tokens_in: Option<String>,
    tokens_out: Option<String>,
}

/// The data of `build/prices.html`.
#[derive(Serialize)]
struct Shows {
    tab: &'static str,
    /// "about 220 answers of claude-sonnet-5-6."
    finding: String,
    sizes: Vec<Size>,
    size: String,
    size_words: String,
    q: String,
    /// All that this account may use, whatever is searched for.
    all: usize,
    /// Models that answer, then those that turn text into numbers: each group has its own scale.
    groups: Vec<Group>,
    found: usize,
    has_cache_writes: bool,
    model_options: Vec<Choice>,
    estimate: Option<Estimate>,
}

#[derive(Serialize)]
struct Size {
    href: String,
    name: &'static str,
    note: &'static str,
    on: bool,
}

#[derive(Serialize)]
struct Group {
    /// The heading. Empty for the models that answer.
    name: &'static str,
    /// One tile: "100 answers"
    unit: u64,
    unit_words: String,
    most: u64,
    models: Vec<Row>,
}

#[derive(Serialize)]
struct Row {
    #[serde(flatten)]
    card: ModelCard,
    answers: u64,
    /// `answers`, or `requests` for a model that answers nothing.
    word: &'static str,
    can_talk: bool,
}

#[derive(Serialize)]
struct Estimate {
    model: String,
    requests: F,
    tokens_in: F,
    tokens_out: F,
    /// `None` while a number is missing.
    is: Option<blance_views::Estimate>,
    /// It costs more than anybody can put into a cap.
    is_beyond: bool,
}

pub(super) async fn page(who: Console, Asks(asked): Asks<Asked>) -> Outcome {
    let models = sold(&who).await?;
    let (size, _, tokens) = SIZES.into_iter().find(|size| size.0 == asked.size).unwrap_or(SIZES[1]);
    let q: String = asked.q.trim().chars().take(100).collect();
    let q = if is_whole_key(&q) { String::new() } else { q };
    let rows: Vec<Row> = models.iter().filter(|model| matches(&model.card, &q)).map(|m| row(m, tokens)).collect();
    // The headline speaks of a model that answers now, of the one that was looked for when there is one.
    let first = rows.iter().find(|row| row.card.available && row.can_talk).or(rows.first());
    let finding = first.map(|row| format!("about\u{a0}{}\u{a0}{} of {}.", count(row.answers), row.word, row.card.id));
    let has_cache_writes = rows.iter().any(|row| row.card.price.cache_write_5m_idr_per_mtok > 0);
    let found = rows.len();
    let (talking, others): (Vec<Row>, Vec<Row>) = rows.into_iter().partition(|row| row.can_talk);
    let groups = [Group::new("", talking), Group::new("Models that turn text into numbers", others)];
    let shows = Shows {
        tab: "prices",
        finding: finding.unwrap_or_default(),
        sizes: SIZES
            .iter()
            .map(|one| Size { href: address(one.0, &q), name: one.1, note: "", on: one.0 == size })
            .collect(),
        size: if size == USUAL { String::new() } else { size.to_owned() },
        size_words: format!("{} tokens in, {} out", count(tokens.0), count(tokens.1)),
        all: models.len(),
        has_cache_writes,
        found,
        model_options: menu(&models),
        estimate: estimate(&models, &asked, tokens),
        groups: groups.into_iter().filter(|group| !group.models.is_empty()).collect(),
        q,
    };
    Ok(who.page("Prices").section(Section::Build).show("web/build/prices.html", shows).await)
}

impl Group {
    fn new(name: &'static str, models: Vec<Row>) -> Self {
        let most = models.iter().map(|row| row.answers).max().unwrap_or(0);
        let unit = unit(most);
        let (one, many) = if name.is_empty() { ("answer", "answers") } else { ("request", "requests") };
        Self { name, unit, unit_words: plural(unit, one, many), most: most.max(1), models }
    }
}

fn matches(card: &ModelCard, q: &str) -> bool {
    let q = q.to_lowercase();
    [&card.id, &card.name, &card.maker].into_iter().any(|text| text.to_lowercase().contains(&q))
}

fn row(model: &Sold, (tokens_in, tokens_out): (u64, u64)) -> Row {
    let can_talk = model.card.endpoints != [Endpoint::Embeddings];
    let tokens_out = if can_talk { tokens_out } else { 0 };
    Row {
        card: model.card.clone(),
        answers: blance_views::answers_with(&model.price, Micros::rupiah(COMPARED), tokens_in, tokens_out),
        word: if can_talk { "answers" } else { "requests" },
        can_talk,
    }
}

fn address(size: &str, q: &str) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    if size != USUAL {
        query.append_pair("size", size);
    }
    if !q.is_empty() {
        query.append_pair("q", q);
    }
    let query = query.finish();
    if query.is_empty() { "/app/build/prices".to_owned() } else { format!("/app/build/prices?{query}") }
}

/// How many answers one tile stands for: a round number of which about fifty make the longest bar.
fn unit(most: u64) -> u64 {
    let mut unit = 1_u64;
    while most / unit > TILES {
        // 1, 2, 5, 10, 20, 50 …
        let is_two = unit.to_string().starts_with('2');
        unit = if is_two { unit / 2 * 5 } else { unit * 2 };
    }
    unit
}

/// The question at the foot of the page. It begins with the tokens of the size that is chosen above.
fn estimate(models: &[Sold], asked: &Asked, size: (u64, u64)) -> Option<Estimate> {
    let model = models.iter().find(|model| model.card.id == asked.model).or(models.first())?;
    let read = |typed: &Option<String>, usual: u64| {
        let Some(typed) = typed else { return (F::new(count(usual)), Some(usual)) };
        let typed: String = typed.chars().take(40).collect();
        match number(&typed) {
            Ok(number) => (F::new(count(number)), Some(number)),
            Err(says) => (F::wrong(typed, says), None),
        }
    };
    let ((requests, a), (tokens_in, b), (tokens_out, c)) =
        (read(&asked.requests, 100), read(&asked.tokens_in, size.0), read(&asked.tokens_out, size.1));
    let is = match (a, b, c) {
        (Some(a), Some(b), Some(c)) => Some(blance_views::estimate_with(&model.price, a, b, c)),
        _ => None,
    };
    let is_beyond = is.is_some_and(|is| is.month_idr_micro >= MAX_AMOUNT);
    Some(Estimate { model: model.card.id.clone(), requests, tokens_in, tokens_out, is, is_beyond })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_stands_for_a_round_number_of_answers() {
        for (most, is) in [(0, 1), (52, 1), (100, 2), (200, 5), (520, 10), (5_140, 100), (90_000, 2_000)] {
            assert_eq!(unit(most), is, "{most}");
        }
    }

    #[test]
    fn a_size_keeps_what_was_searched_for() {
        assert_eq!(address("code", ""), "/app/build/prices");
        assert_eq!(address("long", "a&b"), "/app/build/prices?size=long&q=a%26b");
    }
}
