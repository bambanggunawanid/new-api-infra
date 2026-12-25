//! `/log`: requests of all customers with their provider and what they cost us (PAR-162), and one request.

use axum::extract::Path;
use blance_common::{Id, Key, Ms, Req, Zone};
use blance_money::text;
use blance_shapes::{LineKind, RequestState};
use blance_ui::Section;
use blance_views::ops::{self, LogFilter, LogRow};
use blance_views::{Cause, Cursor, Period, StateFilter};
use serde_json::{Value, json};

use super::tabs;
use crate::act::{Choice, rp};
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::{address, piece};

const PER_PAGE: usize = 50;

/// How a request ended, for operators: they read what customers never do, so the words name the provider.
fn state(state: RequestState) -> (&'static str, &'static str, &'static str) {
    match state {
        RequestState::Running => ("running", "Running", ""),
        RequestState::Ok => ("done", "Finished", ""),
        RequestState::Cut => ("near", "Cut off by the provider", "is-near"),
        RequestState::Left => ("paused", "The customer disconnected", ""),
        RequestState::Stopped => ("paused", "Stopped", ""),
        RequestState::Failed => ("stopped", "Failed", "is-stop"),
        RequestState::Lost => ("expired", "Lost by us, not charged", "is-stop"),
    }
}

pub(crate) fn row(row: &LogRow) -> Value {
    let r = &row.request;
    json!({
        "id": r.id, "at": r.at, "customer": row.customer, "key_id": r.key_id, "key_name": r.key_name, "tile": row.tile,
        "model": r.model, "provider": row.provider, "state": r.state, "word": state(r.state), "code": r.error_code,
        "input_tokens": r.input_tokens, "output_tokens": r.output_tokens, "cost_idr_micro": r.cost_idr_micro,
        "provider_cost_idr_micro": row.provider_cost_idr_micro, "absorbed_idr_micro": row.absorbed_idr_micro,
        "total_ms": r.total_ms,
    })
}

/// Causes by their code alone. The database counts them for each key, which matters to the customer and not here.
pub(crate) fn causes(causes: &[Cause]) -> Vec<(&str, u64, Ms)> {
    let mut out: Vec<(&str, u64, Ms)> = Vec::new();
    for cause in causes {
        match out.iter_mut().find(|(code, ..)| *code == cause.code) {
            Some(same) => (same.1, same.2) = (same.1 + cause.times, same.2.max(cause.at)),
            None => out.push((&cause.code, cause.times, cause.at)),
        }
    }
    out.sort_by_key(|cause| std::cmp::Reverse(cause.1));
    out
}

const fn state_name(state: StateFilter) -> &'static str {
    match state {
        StateFilter::Running => "Running",
        StateFilter::Ok => "Finished",
        StateFilter::Cut => "Cut off by the provider",
        StateFilter::Left => "The customer disconnected",
        StateFilter::Stopped => "Stopped",
        StateFilter::Failed => "Failed or refused",
        StateFilter::Lost => "Lost by us",
        StateFilter::Refused => "Refused before it began",
    }
}

pub(super) async fn page(desk: Desk) -> Answer {
    if let Some(back) = desk.without_key("/log") {
        return back;
    }
    let query = desk.query().clone();
    let get = |name: &str| query.get(name).to_owned();
    let (days, day, customer) = (get("days"), get("day"), get("q"));
    let (key, model, provider, state, cause) = (get("key"), get("model"), get("provider"), get("state"), get("cause"));
    let some = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty());
    let days = if days.is_empty() && day.is_empty() { "1".to_owned() } else { days };
    let zone = Zone::jakarta();
    let period =
        Period::read(&zone, some(&days).as_deref(), some(&day).as_deref(), None, None).unwrap_or(Period::Last(1));
    let filter = LogFilter {
        period,
        customer: customer.clone(),
        key: key.parse::<Id<Key>>().ok(),
        model: some(&model),
        provider: provider.parse().ok(),
        state: StateFilter::parse(&state),
        cause: some(&cause),
    };
    let after = Cursor::parse(query.get("cursor"));
    let is_first = after.is_none();
    let page = desk.ask(move |c, op| ops::log(c, op, &filter, after.as_ref(), PER_PAGE)).await?;
    let catalogue = desk.ops.store().catalogue();
    // An address with one part changed. Every link of the page is made with it, so no filter is lost on the way.
    let with = |changed: &[(&str, &str)]| {
        let now = [
            ("days", days.as_str()),
            ("day", &day),
            ("q", &customer),
            ("key", &key),
            ("model", &model),
            ("provider", &provider),
            ("state", &state),
            ("cause", &cause),
        ];
        let mut parts: Vec<(&str, &str)> =
            now.into_iter().filter(|(n, _)| !changed.iter().any(|(c, _)| c == n)).collect();
        parts.extend(changed);
        address("/log", &parts)
    };
    let period_link = |value: &str, name: &str| json!({"href": with(&[("days", value), ("day", "")]), "name": name, "note": "", "on": day.is_empty() && days == value});
    let mut chips = Vec::new();
    let mut chip = |words: String, name: &str| chips.push(json!({"words": words, "href": with(&[(name, "")])}));
    if !day.is_empty() {
        chip(day.clone(), "day");
    }
    if !key.is_empty() {
        let name = page.rows.first().map_or("one key", |row| row.request.key_name.as_str());
        chip(format!("Key {name}"), "key");
    }
    if !cause.is_empty() {
        chip(cause.replace('_', " "), "cause");
    }
    let totals = &page.totals;
    // A refused request never began. Today counts it apart too, so both pages name the same number of requests.
    let (failed, refused) = (totals.usage.failed, totals.refused);
    let is_filtered = [&customer, &key, &model, &provider, &state, &cause, &day].iter().any(|text| !text.is_empty());
    let why = match (failed, refused) {
        (0, 0) => String::new(),
        (0, n) => format!("{} refused", more(n, totals.usage.requests)),
        (n, 0) => format!("{} failed at the provider", text::count(n)),
        (a, b) => format!("{} failed at the provider, {} refused", text::count(a), more(b, totals.usage.requests)),
    };
    let data = json!({
        "tabs": tabs(), "finding": format!("{}.", text::plural(totals.usage.requests, "request", "requests")),
        "rest": format!("{} spent by customers.", rp(totals.usage.cost_idr_micro)),
        "why": why, "is_filtered": is_filtered || days != "1", "totals": totals, "rows": page.rows.iter().map(row).collect::<Vec<_>>(),
        "causes": causes(&page.causes).into_iter().map(|(code, times, at)| json!({
            "code": code, "times": times, "at": at, "href": with(&[("cause", code), ("cursor", "")]),
        })).collect::<Vec<_>>(),
        "periods": [period_link("1", "Today"), period_link("7", "7 days"), period_link("30", "30 days")],
        "chips": chips, "days": days, "day": day, "key": key, "q": customer, "state": state, "model": model, "provider": provider, "cause": cause,
        "states": std::iter::once(Choice::new("", "Every end"))
            .chain(StateFilter::ALL.iter().map(|s| Choice::new(s.as_str(), state_name(*s)))).collect::<Vec<_>>(),
        "models": std::iter::once(Choice::new("", "Every model"))
            .chain(catalogue.models.iter().map(|m| Choice::new(&m.slug, &m.slug))).collect::<Vec<_>>(),
        "providers": std::iter::once(Choice::new("", "Every provider"))
            .chain(catalogue.providers.iter().map(|p| Choice::new(p.id.0.to_string(), &p.name))).collect::<Vec<_>>(),
        "newer": (!is_first).then(|| with(&[("cursor", "")])),
        "older": page.next.map(|cursor| with(&[("cursor", &cursor.to_string())])),
    });
    desk.page(Section::Log, "Requests", "ops/log/requests.html", data).await
}

/// `2.448 more were`, or `2.448 were` when no request is there that they could be more than.
fn more(refused: u64, others: u64) -> String {
    let word = if others > 0 { " more" } else { "" };
    format!("{}{word} {}", text::count(refused), if refused == 1 { "was" } else { "were" })
}

const fn line_name(kind: LineKind) -> &'static str {
    match kind {
        LineKind::Input => "tokens in",
        LineKind::CacheWrite5m => "written to cache",
        LineKind::CacheWrite1h => "written to cache, 1\u{a0}h",
        LineKind::CacheRead => "read from cache",
        LineKind::Output => "tokens out",
        LineKind::Request => "request",
        LineKind::Parts => "parts with a price of their own",
        LineKind::NotCharged => "used, but not charged",
    }
}

pub(super) async fn one(desk: Desk, Path(id): Path<String>) -> Answer {
    let id: Id<Req> = id.parse().map_err(|_| Fault::NotFound)?;
    let r = desk.ask(move |c, op| ops::request(c, op, id)).await?;
    let (d, receipt) = (&r.detail, &r.detail.receipt);
    let q = &receipt.request;
    let data = json!({
        "id": q.id, "at": q.at, "word": state(q.state), "state": q.state, "code": q.error_code, "status": q.http_status,
        "says": d.says, "fix": d.fix, "customer": r.customer, "key_id": q.key_id, "key_name": q.key_name, "tile_slot": d.tile,
        "model": q.model, "model_href": format!("/service/models/{}", piece(&q.model)), "provider": r.provider,
        "path": d.path, "streamed": q.streamed, "address": d.address, "client": d.client, "country": r.country,
        "upstream_id": r.upstream_id, "stop_reason": receipt.stop_reason,
        "cost_idr_micro": q.cost_idr_micro, "provider_cost_idr_micro": r.provider_cost_idr_micro,
        "kept_idr_micro": q.cost_idr_micro.get() - r.provider_cost_idr_micro.get(),
        "absorbed_idr_micro": r.absorbed_idr_micro, "held_idr_micro": receipt.held_first_idr_micro,
        "returned_idr_micro": receipt.returned_idr_micro, "estimated": q.estimated, "long_price": receipt.long_price,
        "lines": receipt.lines.iter().map(|l| json!({
            "name": line_name(l.kind), "tokens": l.tokens, "rate": l.rate_idr_per_mtok, "cost_idr_micro": l.cost_idr_micro,
            "has_tokens": !matches!(l.kind, LineKind::Parts | LineKind::NotCharged),
        })).collect::<Vec<_>>(),
        "thinking_tokens": receipt.thinking_tokens, "limit_asked": receipt.limit_asked, "limit_sent": receipt.limit_sent,
        "first_token_ms": q.first_token_ms, "total_ms": q.total_ms, "core_ms": r.core_us.map(crate::words::ms),
        "per_second": d.per_second, "ended_at": d.ended_at,
    });
    desk.page(Section::Log, &id.to_string(), "ops/log/request.html", data).await
}
