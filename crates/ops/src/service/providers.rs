//! `/service/providers`: who answers for the models (PAR-144 to PAR-153).

use axum::extract::Path;
use blance_common::ProviderId;
use blance_money::Micros;
use blance_relay::{Closed, presets};
use blance_store::catalogue::{Countries, Provider};
use blance_store::names::{ModelState, ProviderKeyState, ProviderState, Scope};
use blance_ui::Section;
use blance_views::ops::{self, Month, Task};
use serde_json::{Value, json};

use super::stops::{self, Stops};
use super::{countries, href_model, href_provider, options, provider, silent_word, tabs};
use crate::act::rp;
use crate::desk::{Answer, Desk};
use crate::fields::address;
use crate::words;

fn closed(closed: Option<Closed>) -> Option<&'static str> {
    closed.map(|closed| match closed {
        Closed::Unreachable(_) => "It cannot be reached now. It is tried again by itself.",
        Closed::Account(_) => "Our account there cannot pay or is on hold. It is tried again by itself.",
    })
}

pub(super) async fn list(desk: Desk) -> Answer {
    let catalogue = desk.ops.store().catalogue();
    let live = desk.ops.relay.health();
    let months = desk.ask(|c, op| ops::provider_month(c, op, Month::of(c.now()))).await?;
    let (stops, now) = (Stops::now(&desk).await?, desk.now());
    let rows: Vec<Value> = catalogue
        .providers
        .iter()
        .filter(|p| p.state != ProviderState::Deleted)
        .map(|p| {
            let models = catalogue.models.iter().filter(|m| m.routes.iter().any(|r| r.provider == p.id && r.enabled));
            let month = months.iter().find(|m| m.provider == p.id.0);
            let health = live.providers.iter().find(|h| h.id == p.id);
            let state = stopped_or(stops.of(Scope::Provider, p.id.0).is_some(), p, p.approval_ref.is_some());
            json!({
                "href": href_provider(p.id), "name": p.name, "state": state,
                "reason": p.state_reason, "closed": closed(health.and_then(|h| h.closed)),
                "models": models.count(), "keys": p.keys.iter().filter(|k| k.state == ProviderKeyState::On).count(),
                "countries": countries(&p.countries), "is_approved": p.approval_ref.is_some(),
                "cost_idr_micro": month.map_or(Micros::ZERO, |m| m.total.cost_idr_micro),
                "spent_idr_micro": month.map_or(Micros::ZERO, |m| m.total.spent_idr_micro),
            })
        })
        .collect();
    let answers =
        |p: &&Provider| stops.of(Scope::Provider, p.id.0).is_none() && ops::obstacle(&catalogue, p, now).is_none();
    let answering = catalogue.providers.iter().filter(answers).count();
    let data = json!({"tabs": tabs(), "rows": rows, "answering": answering, "may": desk.is_owner()});
    desk.page(Section::Service, "Providers", "ops/service/providers.html", data).await
}

/// "On" would be wrong about a provider that an emergency stop keeps from answering.
pub(super) fn stopped_or(is_stopped: bool, p: &Provider, is_approved: bool) -> words::State {
    if is_stopped && p.state == ProviderState::On {
        return ("stopped", "Stopped by us", "is-stop");
    }
    words::provider(p.state, is_approved)
}

fn is_on_step(step: &Value) -> bool {
    step["href"].as_str().is_some_and(|href| href.ends_with("/on"))
}

pub(super) async fn one(desk: Desk, Path(id): Path<String>) -> Answer {
    let p = provider(&desk, &id)?;
    let detail = desk.ops.accounts.provider_detail(p.id).await?;
    let catalogue = desk.ops.store().catalogue();
    let live = desk.ops.relay.health();
    let health = live.providers.iter().find(|h| h.id == p.id);
    let ProviderId(row) = p.id;
    let month = desk
        .ask(move |c, op| Ok(ops::provider_month(c, op, Month::of(c.now()))?.into_iter().find(|m| m.provider == row)))
        .await?;
    let preset = presets::provider(&p.preset);
    let is_approved = p.approval_ref.is_some();
    let has_key = p.keys.iter().any(|k| k.state == ProviderKeyState::On && k.secret.is_some());
    // What is missing before customers can be served, in the order in which it is done.
    let has_countries = !matches!(&p.countries, Countries::Only(list) if list.is_empty());
    let has_date = detail.policy_date.is_some() || matches!(p.countries, Countries::Everywhere);
    let (stops, now, me) = (Stops::now(&desk).await?, desk.now(), p.id.0);
    let stop = stops.of(Scope::Provider, me);
    let state = stopped_or(stop.is_some(), &p, is_approved);
    let tasks = desk.ask(ops::waiting).await?;
    let failing = tasks.into_iter().find_map(|task| match task {
        Task::ProviderFailing { provider, failed, requests, code, .. } if provider == me => {
            Some((failed, requests, code))
        }
        _ => None,
    });
    let routes: Vec<Value> = catalogue
        .models
        .iter()
        .flat_map(|m| m.routes.iter().filter(|r| r.provider == p.id).map(move |r| (m, r)))
        .map(|(m, r)| {
            let silence = ops::silence(&catalogue, m, now).filter(|_| m.state != ModelState::Off);
            let state = silence.as_ref().map_or_else(|| words::model(m.state), silent_word);
            json!({
                "slug": m.slug, "href": href_model(&m.slug), "state": state, "there": r.upstream_model,
                "priority": r.priority, "weight": r.weight, "is_on": r.enabled,
                "edit": format!("{}/routes/{}", href_model(&m.slug), r.id),
            })
        })
        .collect();
    let (is_on, is_tripped) = (p.state == ProviderState::On, p.state == ProviderState::Tripped);
    let to_do: Vec<Value> = [
        (!has_key, format!("Give {} a key", p.name), "keys/new"),
        (
            !has_countries || !has_date,
            "Say which countries it serves, and of which date its rule is".to_owned(),
            "edit",
        ),
        (routes.is_empty(), "Choose the models it serves".to_owned(), "offers"),
        (!is_on, format!("Switch {} on", p.name), "on"),
        (
            !is_approved,
            "Record where it allows resale. Until then only internal accounts are served".to_owned(),
            "approval",
        ),
    ]
    .into_iter()
    .filter(|(is_open, ..)| *is_open)
    .map(|(_, words, path)| json!({"words": words, "href": format!("{}/{path}", href_provider(p.id))}))
    .collect();
    // One button at a time: the list of steps is for a provider that has never been complete. Something that broke, or was
    // only switched off, has one repair.
    let is_new = !is_tripped && to_do.iter().any(|step| !is_on_step(step));
    let main = match (is_on, has_key) {
        _ if is_new => None,
        (false, false) => Some(("keys/new", format!("Give {} a new key", p.name))),
        (false, true) => Some(("on", format!("Switch {} on", p.name))),
        (true, _) => None,
    };
    // Staff have one button here: back to on, when it was they who switched it off.
    let main = if desk.is_owner() {
        main
    } else {
        let may_start = has_key && !is_on && super::may_start(&desk, &p).await?;
        may_start.then(|| ("on", format!("Switch {} on", p.name)))
    };
    let title = match (stop, &failing) {
        (Some(stop), _) => stops::headline(&desk, &p.name, stop),
        (_, Some((failed, requests, _))) => {
            format!("{} is failing: {failed} of {requests} requests in 15 minutes.", p.name)
        }
        _ if is_tripped => format!("{} is off after errors.", p.name),
        _ if is_on => format!("{} is on.", p.name),
        _ => format!("{} is off.", p.name),
    };
    let data = json!({
        "href": href_provider(p.id), "id": me, "name": p.name, "title": title, "state": state,
        "reason": p.state_reason.as_deref().map(words::reason), "is_on": is_on, "is_tripped": is_tripped,
        "has_key": has_key, "main": main, "stop": stop.map(|stop| stops::notice(&desk, stop)),
        "failing": failing.map(|(_, _, code)| json!({"code": code, "requests": address(
            "/log", &[("provider", &me.to_string()), ("state", "failed")],
        )})),
        "owners": if desk.is_owner() { String::new() } else { desk.owners().await? },
        "rest": month.as_ref().map_or_else(
            || "It has not answered this month.".to_owned(),
            |m| format!("It costs you {} this month.", rp(m.total.cost_idr_micro)),
        ),
        "closed": closed(health.and_then(|h| h.closed)), "to_do": if is_new { to_do } else { Vec::new() }, "may": desk.is_owner(),
        "wire": words::wire(p.wire), "preset": preset.map(|preset| &preset.name), "base_url": p.base_url,
        "approval": detail.approval_ref, "approval_at": detail.approval_at,
        "approval_by": detail.approval_by.as_deref().map(words::actor),
        "countries": countries(&p.countries),
        "country_list": match &p.countries {
            Countries::Only(list) => list.iter().map(|c| blance_accounts::countries::name(*c)).collect::<Vec<_>>().join(", "),
            Countries::Everywhere => String::new(),
        },
        "policy_date": detail.policy_date, "remark": detail.remark, "options": options::shown(&p.options),
        "added_at": detail.created_at, "has_balance": preset.is_some_and(|preset| preset.balance.is_some()),
        "live": health.map(|h| json!({
            "connections": h.connections, "is_http1": h.is_http1, "last_ok": h.last_ok, "profiles": h.profiles,
            "last_error": h.last_error.as_ref().map(|(at, says)| json!({"at": at, "says": says})),
        })),
        "keys": p.keys.iter().map(|k| {
            let facts = detail.keys.iter().find(|(id, ..)| *id == k.id);
            json!({
                "id": k.id, "label": k.label, "last4": k.last4, "state": words::provider_key(k.state),
                "is_on": k.state == ProviderKeyState::On, "is_readable": k.secret.is_some(),
                "last_ok_at": facts.and_then(|f| f.1), "last_error": facts.and_then(|f| f.2.clone()),
            })
        }).collect::<Vec<_>>(),
        "routes": routes,
    });
    desk.page(Section::Service, &p.name, "ops/service/provider.html", data).await
}
