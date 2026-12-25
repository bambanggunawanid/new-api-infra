//! What the page calculates for its words: costs of the examples, what Rp 100.000 buys, prices, and where buttons lead.

use std::collections::HashMap;

use blance_markdown::to_html;
use blance_money::{Micros, text};
use blance_shapes::ModelCard;
use serde::Serialize;
use serde_json::Value;

use super::content::{Content, Standing};
use crate::facts::{Facts, idr};
use crate::offer::{Listed, examples, search, times};
use crate::site::Asked;
use crate::texts::{self, TextError, engine, fill};

/// More models than this appear only while somebody searches, and on the full list.
const MOST_MODELS: usize = 12;
/// The amount of "What Rp 100.000 buys".
const AMOUNT: i64 = 100_000;

/// Everything the template sees. `t` are the words of `landing.toml`.
#[derive(Serialize)]
pub(super) struct View {
    t: Value,
    to: Links,
    questions: Vec<Question>,
    receipt: Option<Receipt>,
    models: Vec<Sold>,
    /// How many are sold in all.
    models_all: usize,
    q: String,
    /// Three of them, for the first screen.
    prices: Vec<ModelCard>,
    buys: Vec<Buy>,
    amount: String,
    packs: Vec<i64>,
    apps: Vec<Value>,
    changes: Vec<Change>,
    first: Vec<First>,
    /// What the first request costs, when a model is sold.
    first_cost: Option<Micros>,
    canonical: String,
}

/// A row of the price list.
#[derive(Serialize)]
struct Sold {
    #[serde(flatten)]
    card: ModelCard,
    /// It waits until somebody searches.
    waits: bool,
}

/// Where the buttons lead.
#[derive(Serialize)]
struct Links {
    key: &'static str,
    account: &'static str,
    enter: &'static str,
    credit: String,
}

#[derive(Serialize)]
struct Question {
    id: String,
    question: String,
    html: String,
}

/// The list of example requests, with one of them open.
#[derive(Serialize)]
struct Receipt {
    rows: Vec<Row>,
    /// The tile of the open one.
    tile: u64,
    lines: [Line; 2],
    held: Micros,
    cost: Micros,
}

#[derive(Serialize)]
struct Row {
    time: String,
    model: String,
    key: String,
    /// The number of the example key's tile.
    tile: u64,
    tokens_in: u64,
    tokens_out: u64,
    duration: String,
    cost: Micros,
    refused: Option<String>,
    open: bool,
}

#[derive(Serialize)]
struct Line {
    words: String,
    cost: Micros,
}

#[derive(Serialize)]
struct Buy {
    model: String,
    each: String,
    times: String,
}

/// A tab of "Change two lines".
#[derive(Serialize)]
struct Change {
    id: String,
    label: String,
    html: String,
    copy: String,
}

/// A tab of the first request.
#[derive(Serialize)]
struct First {
    id: String,
    label: String,
    lines: Vec<CodeLine>,
}

#[derive(Serialize)]
struct CodeLine {
    text: String,
    new: bool,
}

impl View {
    pub fn new(
        content: Content,
        facts: &Facts,
        standing: &Standing,
        packs: Vec<i64>,
        asked: &Asked,
    ) -> Result<Self, TextError> {
        let q: String = asked.word("q").trim().chars().take(60).collect();
        let found = search(&facts.listed, &q);
        let most = if q.is_empty() { MOST_MODELS } else { usize::MAX };
        let row = |(n, m): (usize, &Listed)| Sold { card: m.card.clone(), waits: n >= most };
        let models = found.into_iter().enumerate().map(row).collect();
        let needs = |item: &&Value| match item["needs"].as_str() {
            Some("cli") => standing.released.cli,
            Some("desktop") => standing.released.desktop,
            Some("telegram") => standing.released.telegram,
            Some("claude") => examples(&facts.listed).claude.is_some(),
            _ => true,
        };
        Ok(Self {
            to: Links::new(standing),
            questions: questions(&content, facts),
            receipt: receipt(&content, facts)?,
            models,
            models_all: facts.listed.len(),
            q,
            prices: prices(facts),
            buys: buys(&content, facts)?,
            amount: texts::amounts(&idr(AMOUNT)),
            packs: if standing.can_pay() { packs } else { Vec::new() },
            first_cost: first_cost(&content, facts),
            apps: content.list("/apps/items").iter().filter(needs).cloned().collect(),
            changes: changes(content.list("/change/tabs").iter().filter(needs)),
            first: first(&content),
            canonical: format!("{}/", facts.site),
            t: content.into_value(),
        })
    }
}

impl Links {
    fn new(standing: &Standing) -> Self {
        let (signed_in, closed) = (standing.signed_in, standing.closed);
        let door = if closed { "/login" } else { "/signup" };
        let credit = match (standing.can_pay(), signed_in) {
            (false, _) => standing.contact.clone(),
            (true, true) => "/app/money".to_owned(),
            (true, false) => door.to_owned(),
        };
        Self {
            key: if signed_in { "/app/keys/new" } else { door },
            account: if signed_in { "/app/keys/new" } else { "/signup" },
            enter: if signed_in { "/app" } else { "/login" },
            credit,
        }
    }
}

fn word(value: &Value, name: &str) -> String {
    value[name].as_str().unwrap_or_default().to_owned()
}

fn questions(content: &Content, facts: &Facts) -> Vec<Question> {
    let made = content.list("/questions").iter().map(|q| Question {
        id: word(q, "id"),
        question: word(q, "question"),
        html: to_html(&texts::read(&texts::unlink(&word(q, "answer"), &facts.withheld))),
    });
    made.collect()
}

fn changes<'v>(tabs: impl Iterator<Item = &'v Value>) -> Vec<Change> {
    let made = tabs.map(|tab| {
        let (html, copy) = crate::docs::diff(word(tab, "diff").trim_matches('\n'));
        Change { id: word(tab, "id"), label: word(tab, "label"), html, copy }
    });
    made.collect()
}

fn first(content: &Content) -> Vec<First> {
    let lines = |code: String| code.trim().lines().map(|l| CodeLine { text: l.to_owned(), new: false }).collect();
    let tabs = content.list("/steps/code").iter();
    tabs.map(|tab| First { id: word(tab, "id"), label: word(tab, "label"), lines: lines(word(tab, "code")) }).collect()
}

/// Three models that people compare: a large one, a small one of the same kind, and one of another maker. The dearest first.
fn prices(facts: &Facts) -> Vec<ModelCard> {
    let found = examples(&facts.listed);
    let mut out: Vec<&Listed> = Vec::new();
    for model in [found.large, found.claude, found.openai, found.small].into_iter().flatten() {
        if out.len() < 3 && !out.iter().any(|m| m.card.id == model.card.id) {
            out.push(model);
        }
    }
    out.sort_by_key(|m| std::cmp::Reverse(m.cost(1_000, 500)));
    out.into_iter().map(|m| m.card.clone()).collect()
}

fn first_cost(content: &Content, facts: &Facts) -> Option<Micros> {
    let number = |name: &str| content.number(&format!("/steps/answer/{name}"));
    Some(listed(facts, &facts.sample.model)?.cost(number("tokens_in"), number("tokens_out")))
}

fn listed<'a>(facts: &'a Facts, id: &str) -> Option<&'a Listed> {
    facts.listed.iter().find(|m| m.card.id == id)
}

/// The example requests at today's prices. `None` while nothing is sold: then there is nothing to calculate with.
fn receipt(content: &Content, facts: &Facts) -> Result<Option<Receipt>, TextError> {
    let found = examples(&facts.listed);
    if found.small.is_none() {
        return Ok(None);
    }
    let tiles: HashMap<String, u64> =
        content.list("/cap/keys").iter().map(|key| (word(key, "name"), key["tile"].as_u64().unwrap_or(0))).collect();
    let number = |row: &Value, name: &str| row[name].as_u64().unwrap_or(0);
    let (mut rows, mut open) = (Vec::new(), None);
    for row in content.list("/receipt/rows") {
        let (model, key) = (word(row, "model"), word(row, "key"));
        let (tokens_in, tokens_out) = (number(row, "tokens_in"), number(row, "tokens_out"));
        let cost = listed(facts, &model).map_or(Micros::ZERO, |m| m.cost(tokens_in, tokens_out));
        let is_open = row["open"] == true;
        let tile = tiles.get(&key).copied().unwrap_or(0);
        if let Some(model) = listed(facts, &model).filter(|_| is_open) {
            let held = model.cost(number(row, "input_bound"), number(row, "answer_limit"));
            open = Some((model, tokens_in, tokens_out, held, cost, tile));
        }
        rows.push(Row {
            time: word(row, "time"),
            model,
            key,
            tile,
            tokens_in,
            tokens_out,
            duration: word(row, "duration"),
            cost,
            refused: row["refused"].as_str().map(str::to_owned),
            open: is_open,
        });
    }
    let Some((model, tokens_in, tokens_out, held, cost, tile)) = open else { return Ok(None) };
    let line = |place: &str, tokens: u64, rate: i64, cost: Micros| {
        let names = serde_json::json!({"tokens": text::count(tokens), "price": texts::amounts(&text::rate(rate))});
        Ok(Line { words: fill(&engine(), place, content.text(place)?, names)?, cost })
    };
    let price = model.card.price;
    let lines = [
        line("/receipt/input_line", tokens_in, price.input_idr_per_mtok, model.cost(tokens_in, 0))?,
        line("/receipt/output_line", tokens_out, price.output_idr_per_mtok, model.cost(0, tokens_out))?,
    ];
    Ok(Some(Receipt { rows, tile, lines, held, cost }))
}

/// PAR-172: from today's prices, and only with models that are sold. The same question to each of them, the dearest first,
/// so that the amounts can be compared.
fn buys(content: &Content, facts: &Facts) -> Result<Vec<Buy>, TextError> {
    let (tokens_in, tokens_out) = (content.number("/buys/tokens_in"), content.number("/buys/tokens_out"));
    let env = engine();
    let made = prices(facts).into_iter().filter_map(|card| listed(facts, &card.id)).map(|sold| {
        let each = sold.cost(tokens_in, tokens_out);
        let count = times(Micros::rupiah(AMOUNT), each);
        let names = serde_json::json!({"each": texts::amounts(&text::price(each)), "times": text::count(count)});
        Ok(Buy {
            model: sold.card.id.clone(),
            each: fill(&env, "each", content.text("/buys/each")?, &names)?,
            times: fill(&env, "times", content.text("/buys/times")?, &names)?,
        })
    });
    made.collect()
}
