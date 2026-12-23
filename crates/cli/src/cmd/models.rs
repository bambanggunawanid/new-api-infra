use blance_shapes::{Endpoint, ModelCard, Page, Price};

use super::account::{facts, quiet};
use crate::app::App;
use crate::args::Models;
use crate::fail::Done;
use crate::screen::paint::Ink;
use crate::screen::table::{Cell, Column, Table};
use crate::screen::text::{count, rate, rp_exact};
use crate::talk;

pub async fn list(app: &mut App, args: &Models) -> Done {
    let cards = app.offered().await?;
    let words = args.search.as_deref().unwrap_or_default().to_lowercase();
    let fits = |card: &ModelCard| {
        let text = format!("{} {} {}", card.id, card.name, card.maker).to_lowercase();
        let input = args.input.as_deref().is_none_or(|kind| card.input.iter().any(|i| i.eq_ignore_ascii_case(kind)));
        words.split_whitespace().all(|word| text.contains(word)) && input
    };
    let found: Vec<ModelCard> = cards.list.into_iter().filter(fits).collect();
    if app.out.json {
        return app.out.as_json(&Page::whole(found));
    }
    if found.is_empty() {
        return app.out.say("No model fits. See them all: blance models");
    }
    let mut table = Table::new(vec![
        Column::new("MODEL"),
        Column::new("INPUT").right(),
        Column::new("OUTPUT").right(),
        Column::new("CACHE READ").right().leave_out(3),
        Column::new("CONTEXT").right().leave_out(2),
        Column::new("NAME").flexible().leave_out(4),
        Column::new(""),
    ]);
    for card in &found {
        let price = |text: String| Cell::new(if cards.priced { text } else { String::new() });
        let each = card.price.per_request_idr_micro;
        let output =
            if card.endpoints == [Endpoint::Embeddings] { String::new() } else { rate(card.price.output_idr_per_mtok) };
        table.row(vec![
            Cell::new(&card.id),
            price(each.map_or_else(|| rate(card.price.input_idr_per_mtok), |each| format!("{} each", rp_exact(each)))),
            price(if each.is_some() { String::new() } else { output }),
            price(some_rate(card.price.cache_read_idr_per_mtok)),
            Cell::new(some(card.context_tokens)).ink(Ink::Quiet),
            Cell::new(if card.name == card.id { "" } else { &card.name }).ink(Ink::Quiet),
            Cell::new(if card.available { "" } else { "paused" }).ink(Ink::Near),
        ]);
    }
    app.out.table(&table)?;
    if cards.priced {
        return app.out.say_in(Ink::Quiet, "Prices are for 1.000.000 tokens. All of one model: blance prices MODEL");
    }
    app.out.say_in(Ink::Quiet, NO_PRICES)
}

const NO_PRICES: &str = "Prices need a sign-in: blance login";

fn some(number: u64) -> String {
    if number > 0 { count(number) } else { String::new() }
}

fn some_rate(rupiah: i64) -> String {
    if rupiah > 0 { rate(rupiah) } else { String::new() }
}

pub async fn prices(app: &mut App, model: Option<&str>) -> Done {
    let Some(model) = model else {
        return list(app, &Models { search: None, input: None }).await;
    };
    let cards = app.offered().await?;
    let choice = talk::pick(&cards, Some(model))?;
    let card = choice.card;
    if app.out.json {
        return app.out.as_json(&card);
    }
    let paint = app.out.paint;
    let id = if card.name == card.id { String::new() } else { format!("  {}", card.id) };
    app.out.line(&format!("{}{}", paint.ink(Ink::Strong, &card.name), paint.ink(Ink::Quiet, &id)))?;
    if !card.description.is_empty() {
        app.out.sentence(Ink::Usual, &card.description)?;
    }
    app.out.line("")?;
    if cards.priced {
        let table = price_table(&card.price);
        app.out.table(&table)?;
        app.out.line("")?;
    }
    let mut table = facts();
    let mut fact = |name: &str, text: String| {
        if !text.is_empty() {
            table.row(vec![quiet(name), Cell::new(text)]);
        }
    };
    let tokens = |number: u64| if number == 0 { String::new() } else { format!("{} tokens", count(number)) };
    fact("Context", tokens(card.context_tokens));
    fact("Longest answer", tokens(card.max_output_tokens));
    fact("Input", card.input.join(", "));
    fact("Endpoints", card.endpoints.iter().map(|e| e.path()).collect::<Vec<_>>().join(", "));
    if let Some(at) = card.retires_at {
        fact("Offered until", app.local_when().date(at));
    }
    app.out.table(&table)?;
    if cards.priced { Ok(()) } else { app.out.say_in(Ink::Quiet, NO_PRICES) }
}

fn price_table(price: &Price) -> Table {
    let mut table = Table::new(vec![Column::new("FOR 1.000.000 TOKENS"), Column::new("PRICE").right()]);
    if let Some(each) = price.per_request_idr_micro {
        table.row(vec![Cell::new("Every request, whatever its size"), Cell::new(rp_exact(each))]);
        return table;
    }
    let long = |rupiah: Option<i64>| rupiah.unwrap_or(0);
    let over =
        price.long_over_tokens.map(|tokens| format!("over {} tokens of input", count(tokens))).unwrap_or_default();
    let rows = [
        ("Input".to_owned(), price.input_idr_per_mtok),
        ("Output".to_owned(), price.output_idr_per_mtok),
        ("Read from the cache".to_owned(), price.cache_read_idr_per_mtok),
        ("Written to the cache, 5 minutes".to_owned(), price.cache_write_5m_idr_per_mtok),
        ("Written to the cache, 1 hour".to_owned(), price.cache_write_1h_idr_per_mtok),
        (format!("Input, {over}"), long(price.long_input_idr_per_mtok)),
        (format!("Output, {over}"), long(price.long_output_idr_per_mtok)),
    ];
    for (name, rupiah) in rows.into_iter().filter(|(_, rupiah)| *rupiah > 0) {
        table.row(vec![Cell::new(name), Cell::new(rate(rupiah))]);
    }
    table
}
