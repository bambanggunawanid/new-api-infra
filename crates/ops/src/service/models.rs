//! `/service/models`: what is sold, at which price, at which cost, by whom (PAR-155, PAR-161).

use axum::extract::Path;
use blance_accounts::catalogue::is_below_cost;
use blance_common::Ms;
use blance_money::{Price, Rates, Usage};
use blance_relay::presets;
use blance_store::catalogue::Model;
use blance_store::names::{ModelState, Scope};
use blance_ui::Section;
use blance_views::ops::{self, Obstacle, Silence};
use serde_json::{Value, json};

use super::providers::stopped_or;
use super::stops::{self, Stops};
use super::{href_model, href_provider, model, silent_word, tabs};
use crate::desk::{Answer, Desk};
use crate::fields::address;
use crate::words;

const PER_PAGE: usize = 50;
/// A number typed into the address is not multiplied with everything it can be.
const MOST_PAGES: usize = 1_000;

/// The two numbers that a list has room for, or the price of a request.
pub(super) fn short(price: Option<&Price>) -> Value {
    match price {
        Some(Price::Tokens { base, long }) => {
            json!({"is": "tokens", "input": base.input, "output": base.output, "read": base.read, "has_long": long.is_some()})
        }
        Some(Price::Request { each }) => json!({"is": "request", "each_idr_micro": each}),
        None => Value::Null,
    }
}

pub(super) async fn list(desk: Desk) -> Answer {
    if let Some(back) = desk.without_key("/service/models") {
        return back;
    }
    let query = desk.query().clone();
    let (view, q) = (query.get("view"), query.get("q").to_lowercase());
    let page: usize = query.get("page").parse().unwrap_or(1).clamp(1, MOST_PAGES);
    let (catalogue, now) = (desk.ops.store().catalogue(), desk.now());
    let is_served = |m: &Model| m.state != ModelState::Off;
    let has_price = |m: &Model| m.price_at(now).is_some();
    let stops = Stops::now(&desk).await?;
    let state = |m: &Model| {
        if !is_served(m) {
            return words::model(m.state);
        }
        if stops.of(Scope::Model, m.id.0).is_some() {
            return silent_word(&Silence::Stopped);
        }
        ops::silence(&catalogue, m, now).as_ref().map_or_else(|| words::model(m.state), silent_word)
    };
    let found: Vec<&Model> = catalogue
        .models
        .iter()
        .filter(|m| match view {
            "" => is_served(m),
            "no-price" => !has_price(m),
            _ => true,
        })
        .filter(|m| q.is_empty() || m.slug.to_lowercase().contains(&q) || m.name.to_lowercase().contains(&q))
        .collect();
    let rows: Vec<Value> = found
        .iter()
        .skip((page - 1) * PER_PAGE)
        .take(PER_PAGE)
        .map(|m| {
            let price = m.price_at(now);
            let next = m.prices.iter().find(|p| p.starts_at > now);
            json!({
                "slug": m.slug, "name": m.name, "maker": m.maker, "href": href_model(&m.slug), "state": state(m),
                "price": short(price.map(|p| &p.price)), "cost": short(price.and_then(|p| p.cost.as_ref())),
                "is_below": price.is_some_and(|p| p.cost.as_ref().is_some_and(|cost| is_below_cost(&p.price, cost))),
                "next_at": next.map(|p| p.starts_at), "retires_at": m.retires_at,
                "providers": m.routes.iter().filter(|r| r.enabled).filter_map(|r| catalogue.provider(r.provider))
                    .map(|p| p.name.as_str()).collect::<Vec<_>>(),
            })
        })
        .collect();
    let all = catalogue.models.len();
    let count = |is: &dyn Fn(&Model) -> bool| catalogue.models.iter().filter(|m| is(m)).count();
    let served = count(&is_served);
    let with = |view: &str, page: usize| {
        let page = if page > 1 { page.to_string() } else { String::new() };
        address("/service/models", &[("view", view), ("q", &q), ("page", &page)])
    };
    let segment = |value: &str, name: &str, count: usize| json!({"href": with(value, 1), "name": name, "note": count.to_string(), "on": view == value});
    let from = (page - 1) * PER_PAGE;
    let data = json!({
        "tabs": tabs(), "served": served, "all": all, "rows": rows,
        "usable": count(&|m| is_served(m) && state(m).2 != "is-stop"), "found": found.len(), "q": q, "view": view, "may": desk.is_owner(),
        "views": [
            segment("", "Served", served), segment("no-price", "No price", count(&|m| !has_price(m))), segment("all", "All", all),
        ],
        "from": from + 1, "to": (from + PER_PAGE).min(found.len()),
        "newer": (page > 1).then(|| with(view, page - 1)),
        "older": (page * PER_PAGE < found.len()).then(|| with(view, page + 1)),
    });
    desk.page(Section::Service, "Models and prices", "ops/service/models.html", data).await
}

/// What 1.000 tokens in and 500 out cost, for a sentence that makes a price easy to picture.
pub(super) fn example(price: &Price) -> blance_money::Micros {
    price.cost(&Usage { input: 1_000, output: 500, ..Usage::default() })
}

/// The parts of a price with their names, as rows of a table.
fn parts(price: &Price, cost: Option<&Price>) -> Vec<Value> {
    let rates = |rates: &Rates, cost: Option<&Rates>, long: bool| -> Vec<Value> {
        let names = ["Tokens in", "Tokens out", "Written to cache", "Written to cache, 1\u{a0}h", "Read from cache"];
        let of = |r: &Rates| [r.input, r.output, r.write_5m, r.write_1h, r.read];
        let (price, cost) = (of(rates), cost.map(of));
        let row =
            |(at, name)| json!({"name": name, "long": long, "price": price[at], "cost": cost.map(|cost| cost[at])});
        names.into_iter().enumerate().map(row).collect()
    };
    match (price, cost) {
        (Price::Tokens { base, long }, cost) => {
            let (cost_base, cost_long) = match cost {
                Some(Price::Tokens { base, long }) => (Some(base), long.as_ref().map(|l| &l.rates).or(Some(base))),
                _ => (None, None),
            };
            let mut out = rates(base, cost_base, false);
            if let Some(long) = long {
                out.extend(rates(&long.rates, cost_long, true));
            }
            out
        }
        (Price::Request { .. }, _) => Vec::new(),
    }
}

/// Why nobody answers for a model on sale, and where that is repaired.
fn why(silence: &Silence) -> Value {
    let Silence::Provider { id, name, why } = silence else {
        return json!({"says": "No provider is there for it.", "href": null, "action": ""});
    };
    let says = match why {
        Obstacle::Tripped => format!("{name} is off after errors, and nobody else has it."),
        Obstacle::NoKey => format!("{name} has no key that works, and nobody else has it."),
        Obstacle::Off => format!("{name} is off, and nobody else has it."),
        Obstacle::NotApproved => format!("{name} may not be sold on yet, so only internal accounts are served."),
        Obstacle::Stopped => format!("{name} is stopped, and nobody else has it."),
    };
    json!({"says": says, "href": format!("/service/providers/{id}"), "action": format!("Open {name}")})
}

pub(super) async fn one(desk: Desk, Path(slug): Path<String>) -> Answer {
    let m = model(&desk, &slug)?;
    let (catalogue, now) = (desk.ops.store().catalogue(), desk.now());
    let href = href_model(&m.slug);
    let current = m.price_at(now);
    let is_served = m.state != ModelState::Off;
    let stops = Stops::now(&desk).await?;
    let stop = stops.of(Scope::Model, m.id.0);
    let silence = ops::silence(&catalogue, &m, now).filter(|_| is_served && stop.is_none());
    let state = silence.as_ref().map_or_else(|| words::model(m.state), silent_word);
    let title = match (stop, m.state) {
        (Some(stop), _) => stops::headline(&desk, &m.slug, stop),
        _ if silence.is_some() => format!("Nobody can answer for {}.", m.slug),
        (_, ModelState::On) => format!("{} is served.", m.slug),
        (_, ModelState::Hidden) => format!("{} is served, but not listed.", m.slug),
        (_, ModelState::Off) => format!("{} is off.", m.slug),
    };
    let to_do: Vec<Value> = [
        (current.is_none(), "Set its price", format!("{href}/price")),
        (m.routes.iter().all(|r| !r.enabled), "Say which provider answers for it", format!("{href}/routes/new")),
        (!is_served, "Let customers use it", format!("{href}/state")),
    ]
    .into_iter()
    .filter(|(is_open, ..)| *is_open)
    .map(|(_, words, href)| json!({"words": words, "href": href}))
    .collect();
    let words_of = |name: &String| {
        presets::features().get(name).map_or_else(|| name.replace('_', " "), |feature| feature.says.replace('`', ""))
    };
    let routes: Vec<Value> = m
        .routes
        .iter()
        .map(|r| {
            let p = catalogue.provider(r.provider);
            json!({
                "href": format!("{href}/routes/{}", r.id), "there": r.upstream_model, "priority": r.priority,
                "weight": r.weight, "is_on": r.enabled, "has_cost": r.cost.is_some(),
                "provider": p.map(|p| json!({
                    "name": p.name, "href": href_provider(p.id), "state": stopped_or(stops.of(Scope::Provider, p.id.0).is_some(), p, p.approval_ref.is_some()),
                })),
            })
        })
        .collect();
    let prices: Vec<Value> = m
        .prices
        .iter()
        .rev()
        .map(|p| {
            let when = |at: Ms| if at > now { "next" } else { "past" };
            json!({
                "id": p.id.0, "starts_at": p.starts_at, "price": short(Some(&p.price)), "cost": short(p.cost.as_ref()),
                "is": if current.is_some_and(|c| c.id == p.id) { "now" } else { when(p.starts_at) },
            })
        })
        .collect();
    let example =
        current.map(|p| json!({"price_idr_micro": example(&p.price), "cost_idr_micro": p.cost.as_ref().map(example)}));
    let long_over = current.and_then(|p| match &p.price {
        Price::Tokens { long, .. } => long.as_ref().map(|l| l.over),
        Price::Request { .. } => None,
    });
    let data = json!({
        "href": href, "slug": m.slug, "name": m.name, "maker": m.maker, "description": m.description,
        "title": title, "state": state, "is_served": is_served, "silence": silence.as_ref().map(why), "to_do": to_do,
        "id": m.id.0, "stop": stop.map(|stop| stops::notice(&desk, stop)),
        "owners": if desk.is_owner() { String::new() } else { desk.owners().await? },
        "may": desk.is_owner(), "may_start": super::own_stop(&desk, &m).await?.is_some(), "context_tokens": m.context_tokens, "max_output": m.max_output,
        "default_output": m.default_output, "tool_overhead": m.tool_overhead, "image_tokens": m.image_tokens,
        "features": m.features.iter().map(words_of).collect::<Vec<_>>(), "retires_at": m.retires_at,
        "price": short(current.map(|p| &p.price)), "parts": current.map(|p| parts(&p.price, p.cost.as_ref())),
        "long_over": long_over, "example": example, "prices": prices, "routes": routes,
        "is_below": current.is_some_and(|p| p.cost.as_ref().is_some_and(|cost| is_below_cost(&p.price, cost))),
    });
    desk.page(Section::Service, &m.slug, "ops/service/model.html", data).await
}
