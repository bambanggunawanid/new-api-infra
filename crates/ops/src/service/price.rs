//! `/service/models/{slug}/price`: a new price, in rupiah by hand or from the maker's price list in dollars
//! (PAR-156 to PAR-161). Prices are never changed: a new one takes over at its time. One that has not begun can be
//! replaced or taken back.

use axum::extract::Path;
use blance_accounts::catalogue::{
    DollarPrice, NewPrice, PriceDoubt, compare_prices, from_dollars, is_below_cost, price_doubts,
};
use blance_common::PriceId;
use blance_money::{Micros, Price, text};
use blance_relay::presets;
use blance_store::catalogue::{Model, PriceRow, REPLACED_WITHIN_MS};

use super::model_edit::sheet;
use super::models::example;
use super::price_form::{Way, dollar_fields, read, rupiah_fields};
use super::{href_model, model};
use crate::act::{Done, Input, No, Review, Show, checked, rp, run};
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::Fields;

/// The names of the parts, as `compare_prices` gives them.
fn part(name: &str) -> &'static str {
    match name {
        "input" => "Tokens in",
        "output" => "Tokens out",
        "write_5m" => "Written to cache",
        "write_1h" => "Written to cache, 1\u{a0}h",
        "read" => "Read from cache",
        "per_request" => "A request",
        "long_over" => "Long prompts begin above",
        "long_input" => "Long: tokens in",
        "long_output" => "Long: tokens out",
        "long_write_5m" => "Long: written to cache",
        "long_write_1h" => "Long: written to cache, 1\u{a0}h",
        "long_read" => "Long: read from cache",
        _ => "Another part",
    }
}

/// A price in one line: what most people pay.
fn line(price: &Price) -> String {
    let rate = |value: i64| format!("Rp\u{a0}{}", text::count(value.unsigned_abs()));
    match price {
        Price::Tokens { base, .. } => format!("{} in, {} out, for 1M tokens", rate(base.input), rate(base.output)),
        Price::Request { each } => format!("{} for each request", rp(*each)),
    }
}

/// What is left of 1.000 tokens in and 500 out, or of a request.
fn kept(price: &Price, cost: &Price) -> String {
    let (price, cost) = (example(price).get(), example(cost).get());
    match price {
        0 => "nothing is paid".to_owned(),
        _ if cost > price => "nothing, it costs more than it brings".to_owned(),
        _ => format!("{}%", i128::from(price - cost) * 100 / i128::from(price)),
    }
}

/// What the maker's own list says, in rupiah, where a preset knows it.
fn list_price(m: &Model, rate: Option<i64>) -> Option<Price> {
    let usd = &presets::models().iter().find(|preset| preset.slug == m.slug)?.usd;
    let list = DollarPrice { input: usd.input.to_string(), output: usd.output.to_string(), ..DollarPrice::default() };
    from_dollars(&list, rate?, 0).ok().map(|helped| helped.price)
}

/// Why a price is probably a typing error, as a sentence.
fn doubt(doubt: PriceDoubt) -> String {
    match doubt {
        PriceDoubt::TenTimes(name) => format!("{} changes by ten times or more. Look for a typing error.", part(name)),
        PriceDoubt::TenTimesEarlier(name) => {
            format!("{} is ten times more or less than in the last price of this kind.", part(name))
        }
        PriceDoubt::OtherUnit => {
            "The price changes between tokens and requests. The two cannot be compared, so read the amounts twice."
                .to_owned()
        }
        PriceDoubt::FarBelowCost(name) => {
            format!("{} is a tenth or less of what the provider charges you.", part(name))
        }
        PriceDoubt::FarBelowList(name) => format!("{} is a tenth or less of the maker’s own list price.", part(name)),
    }
}

pub(super) async fn set(desk: Desk, Path(slug): Path<String>) -> Answer {
    let m = model(&desk, &slug)?;
    let accounts = &desk.ops.accounts;
    let (newest, (last_rate, last_markup)) = (accounts.newest_price(m.id).await?, accounts.last_dollars(m.id).await?);
    let now = desk.now();
    let current = m.price_at(now);
    let fields = desk.around.form.as_ref().unwrap_or(desk.query());
    // Whoever changes a price begins with the one there is. A first price begins with the list of the maker.
    let way = match (fields.get("by"), current.map(|p| &p.price)) {
        ("", Some(Price::Request { .. })) => Way::Request,
        ("", Some(Price::Tokens { .. })) => Way::Rupiah,
        (word, _) => Way::read(word),
    };
    let href = format!("{}/price", href_model(&m.slug));
    let tab = |way: Way| format!("{href}?by={}", way.as_str());
    let helper = desk.ops.store().settings().helper.clone();
    let rate = last_rate.or(Some(helper.usd_rate)).filter(|rate| *rate > 0);
    let mut sheet = sheet(&m, format!("A new price for {}", m.slug), "")
        .tab(tab(Way::Rupiah), "In rupiah", way == Way::Rupiah)
        .tab(tab(Way::Dollars), "From dollars", way == Way::Dollars)
        .tab(tab(Way::Request), "For each request", way == Way::Request)
        .keep("by", way.as_str())
        .keep("newest", newest.map(|id| id.0.to_string()).unwrap_or_default())
        .next("Review the price")
        .for_owners()
        .wide();
    if let Some(row) = current {
        sheet = sheet.fact("Now", line(&row.price));
        if let Some(cost) = &row.cost {
            sheet = sheet.fact("Costs you", line(cost)).fact("Kept", kept(&row.price, cost));
        }
    }
    sheet = match way {
        Way::Dollars => dollar_fields(sheet, &m, rate, last_markup.unwrap_or(helper.markup)),
        Way::Rupiah => rupiah_fields(sheet, current.map(|p| &p.price), current.and_then(|p| p.cost.as_ref())),
        Way::Request => {
            let each = |price: Option<&Price>| match price {
                Some(Price::Request { each }) => text::count(each.whole_rupiah().unsigned_abs()),
                _ => String::new(),
            };
            sheet
                .ask(Input::amount("per_request", "One request").value(each(current.map(|p| &p.price))))
                .ask(
                    Input::amount("cost_request", "Costs you")
                        .value(each(current.and_then(|p| p.cost.as_ref())))
                        .optional(),
                )
                .says("Every request costs the same, however long it is.")
        }
    };
    let sheet = sheet
        .ask(Input::when("starts_at", "It begins").hint("Time in Jakarta. Empty: at once."))
        .ask(Input::text("note", "Note").optional().hint("Why it changes. Only operators see it."));
    let list = list_price(&m, rate);
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let typed = read(form, way, now, &mut wrong);
        let Some(typed) = typed.filter(|_| wrong.is_empty()) else { return Err(wrong) };
        let at = typed.starts_at.unwrap_or(now);
        // A price that was planned for the same time is replaced, so the comparison is with the one before it.
        let is_before = |p: &&PriceRow| if at > now { p.starts_at < at } else { p.starts_at <= at };
        let before = m.prices.iter().rev().find(is_before).map(|p| &p.price);
        let planned = |p: &PriceRow| p.starts_at >= at && p.starts_at.get() < at.get() + REPLACED_WITHIN_MS;
        let doubts = price_doubts(&m, at, &typed.price, typed.cost.as_ref(), list.as_ref());
        let mut review = Review::new(format!("Set this price for {}?", m.slug), "Set the price");
        for step in &compare_prices(before, &typed.price) {
            let show = |value: Option<i64>| match (step.name, value) {
                (_, None) => Show::from("none"),
                ("per_request", Some(micros)) => Show::Rupiah(Micros::new(micros)),
                ("long_over", Some(tokens)) => Show::Text(format!("{} tokens", text::count(tokens.unsigned_abs()))),
                (_, Some(rate)) => Show::Rate(rate),
            };
            review = review.change(part(step.name), show(step.before), show(step.after));
        }
        if way == Way::Dollars {
            let rupiah = |name| typed.source[name].as_i64().unwrap_or(0).unsigned_abs();
            review = review
                .fact("One dollar", Show::Text(format!("Rp\u{a0}{}", text::count(rupiah("rate")))))
                .fact("Markup", format!("{}%", text::count(rupiah("markup"))));
        }
        let of_example = example(&typed.price);
        let sentence = match (&typed.price, &typed.cost) {
            (Price::Request { .. }, _) => String::new(),
            (_, Some(cost)) => {
                format!("1.000 tokens in and 500 out cost {}, and cost you {}.", rp(of_example), rp(example(cost)))
            }
            (_, None) => format!("1.000 tokens in and 500 out cost {}.", rp(of_example)),
        };
        let is_below = typed.cost.as_ref().is_some_and(|cost| is_below_cost(&typed.price, cost));
        for text in doubts.iter().map(|d| doubt(*d)) {
            review = review.warn(text);
        }
        let review = review
            .fact("It begins", typed.starts_at.map_or_else(|| "at once".into(), Show::At))
            .warn_if(is_below, "A part of it is below what the provider charges you.")
            .warn_if(typed.cost.is_none(), "No cost is given, so the margin of this model cannot be shown.")
            .warn_if(
                typed.cost.is_none() && list.is_none() && of_example < Micros::rupiah(1),
                "1.000 tokens in and 500 out would cost less than Rp\u{a0}1. Most models cost far more.",
            )
            .warn_if(at > now && m.prices.iter().any(planned), "It replaces the price that was planned for this time.")
            .says(sentence)
            .says("Customers pay the new price from their next request. Requests that run keep the price they started with.")
            .code_if(!doubts.is_empty(), "Asked because this may be a typing error.");
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let mut wrong = Vec::new();
        let Some(typed) = read(&form, way, now, &mut wrong) else { return Err(No::Fields(wrong)) };
        let new = NewPrice {
            price: typed.price,
            cost: typed.cost,
            source: typed.source,
            starts_at: typed.starts_at,
            note: form.get("note").to_owned(),
            list,
            seen: form.get("newest").parse().ok().map(PriceId),
        };
        desk.ops.accounts.set_price(by, m.id, new).await?;
        let said = match typed.starts_at {
            Some(_) => format!("The new price of {} is set. It begins at its time.", m.slug),
            None => format!("{} has a new price. Customers pay it from their next request.", m.slug),
        };
        Ok(Done::to(href_model(&m.slug), said))
    })
    .await
}

/// Takes back a price that has not begun. The one before it goes on.
pub(super) async fn withdraw(desk: Desk, Path((slug, id)): Path<(String, i64)>) -> Answer {
    let m = model(&desk, &slug)?;
    let now = desk.now();
    let row = m.prices.iter().find(|p| p.id == PriceId(id) && p.starts_at > now).ok_or(Fault::NotFound)?;
    let before = m.prices.iter().rev().find(|p| p.starts_at < row.starts_at);
    let mut sheet = sheet(&m, format!("Take the planned price of {} back?", m.slug), "")
        .fact("Planned", line(&row.price))
        .fact("It would begin", row.starts_at);
    if let Some(before) = before {
        sheet = sheet.fact("This one goes on", line(&before.price));
    }
    let sheet = sheet.note("Why it does not begin.").for_owners().at_once();
    let review = |_: &_| Ok(Review::new("", "Take the price back").danger());
    run(&desk, sheet, review, async |form, by| {
        desk.ops.accounts.withdraw_price(by, m.id, row.id, form.get("note").to_owned()).await?;
        Ok(Done::to(href_model(&m.slug), "The planned price is taken back. The price before it goes on."))
    })
    .await
}
