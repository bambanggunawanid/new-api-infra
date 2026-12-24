//! `/customers/{id}`: everything about one customer (PAR-134, PAR-138). Opening it is written into the log.

use axum::extract::Path;
use blance_accounts::AccountState;
use blance_accounts::operators::By;
use blance_accounts::people::{Waits, event_words};
use blance_accounts::staff_room;
use blance_common::{Country, Id, Key as KeyRef, Ms};
use blance_money::{Micros, text};
use blance_shapes::{Key, KeyKind, KeyState, OrderState};
use blance_store::StoreError;
use blance_store::names::Scope;
use blance_ui::Section;
use blance_views::KeyRow;
use blance_views::ops::{self, CustomerPage};
use serde_json::{Value, json};

use super::id;
use crate::act::rp;
use crate::desk::{Answer, Desk};
use crate::service::stops::{lift, setter};
use crate::words;

pub(super) async fn page(desk: Desk, Path(address): Path<String>) -> Answer {
    let id = id(&address)?;
    let row = desk.visit.operator.row;
    let (page, room, stops) = desk
        .ask(move |c, op| {
            let page = ops::customer(c, op, id)?;
            // Staff end only what they have stopped themselves, so the page has to know who it was.
            let me = |by: Option<String>| by.is_some_and(|by| by == op.name);
            let own = |action, kind, id: &str| Ok::<_, StoreError>(me(ops::stopped_by(c, op, action, (kind, id))?));
            let mut stops = Stops {
                may_end_hold: op.is_owner() || own("customer.frozen", "customer", &id.to_string())?,
                ..Stops::default()
            };
            for key in page.keys.iter().filter(|key| key.key.state == KeyState::Blocked) {
                if op.is_owner() || own("key.blocked", "key", &key.key.id.to_string())? {
                    stops.may_allow.push(key.key.id);
                }
            }
            Ok((page, staff_room(c, row)?, stops))
        })
        .await?;
    desk.ops.accounts.customer_was_viewed(By::operator(&desk.visit), id).await?;
    let waits = if page.state == AccountState::Closing {
        let waits = desk.ops.accounts.erasure_waits_for(&desk.visit, id).await?;
        Some(erasure(waits.as_ref(), page.closes_at))
    } else {
        None
    };
    let title = page.who.name.clone();
    let data = json!({
        "c": facts(&page), "ways": ways(&page, desk.is_owner(), stops.may_end_hold), "limits": limits(&desk, &page),
        "owners": if desk.is_owner() { String::new() } else { desk.owners().await? }, "waits": waits, "room_idr_micro": room,
        "models": page.models, "month": page.month, "causes": crate::log::causes(&page.causes).into_iter().map(|(code, times, _)| json!({"code": code, "times": times}))
            .collect::<Vec<_>>(),
        "keys": page.keys.iter().map(|row| key(row, &stops)).collect::<Vec<_>>(),
        "latest": page.latest.iter().map(crate::log::request_row).collect::<Vec<_>>(),
        "ledger": page.ledger.iter().map(crate::log::ledger_row).collect::<Vec<_>>(),
        "payments": page.payments.iter().map(|p| json!({
            "id": p.id, "state": p.state, "partly": p.partly, "amount_idr": p.amount_idr, "at": p.started_at,
            "method": words::method(p.method, p.channel.as_deref()), "is_late": p.state == OrderState::NeedsReview,
        })).collect::<Vec<_>>(),
        "events": page.events.iter().map(|e| json!({
            "at": e.at, "what": event_words(&e.kind), "ip": e.ip, "country": e.country, "program": e.user_agent,
        })).collect::<Vec<_>>(),
        "switches": page.switches.iter().map(|s| json!({
            "what": if s.scope == Scope::CustomerProvider { s.name.clone() } else { page.who.name.clone() },
            "reason": words::text(&s.reason), "by": setter(&desk, &s.set_by), "at": s.set_at, "is_in_force": s.in_force,
            "lift": lift(&desk, s),
        })).collect::<Vec<_>>(),
    });
    desk.page(Section::Customers, &title, "ops/customers/customer.html", data).await
}

/// What this operator may end here.
#[derive(Default)]
struct Stops {
    may_end_hold: bool,
    may_allow: Vec<Id<KeyRef>>,
}

/// `300 requests a minute, 32 at once, as for everybody`
fn limits(desk: &Desk, page: &CustomerPage) -> String {
    let all = desk.ops.store().settings().limits.clone();
    let (minute, running, who) = if page.paid {
        (all.per_minute, all.running, "as for everybody")
    } else {
        (all.new_per_minute, all.new_running, "as for every new account")
    };
    let count = |n: u32| text::count(n.into());
    let of = |own: Option<u32>, all: u32| count(own.unwrap_or(all));
    let head =
        format!("{} requests a minute, {} at once", of(page.max_per_minute, minute), of(page.max_running, running));
    match (page.max_per_minute, page.max_running) {
        (None, None) => format!("{head}, {who}"),
        _ => format!("{head}, set for this account"),
    }
}

fn country(code: Option<&str>) -> Option<String> {
    code.and_then(Country::parse).map(|country| blance_accounts::countries::name(country).to_owned())
}

fn facts(page: &CustomerPage) -> Value {
    json!({
        "id": page.who.id, "name": page.who.name, "display_name": page.display_name, "email": page.email,
        "email_confirmed": page.email_confirmed, "state": page.state, "word": words::account(page.state),
        "state_reason": page.state_reason, "state_at": page.state_at, "closes_at": page.closes_at,
        "internal": page.internal, "country": country(page.country.as_deref()),
        "kind": page.kind, "restricted_owner": page.restricted_owner, "zone": page.time_zone,
        "language": if page.language == "id" { "Indonesian" } else { "English" }, "terms": page.terms_version,
        "strict": page.strict, "remark": page.remark,
        "joined_at": page.joined_at, "last_sign_in_at": page.last_sign_in_at, "two_steps": page.two_steps,
        "two_steps_end_at": page.two_steps_end_at, "sessions": page.sessions, "balance": page.balance, "paid": page.paid,
        "risk": risk(&page.risk_flags),
    })
}

/// The marks that jobs and sign-up leave, as words.
fn risk(flags: &Value) -> Vec<String> {
    let names: Vec<String> = match flags {
        Value::Array(list) => list.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        Value::Object(map) => {
            map.iter().filter(|(_, v)| !v.is_null() && **v != false).map(|(k, _)| k.clone()).collect()
        }
        _ => Vec::new(),
    };
    names.into_iter().map(|name| name.replace('_', " ")).collect()
}

/// What can be done now: address, words, and whether it takes something away.
fn ways(page: &CustomerPage, is_owner: bool, may_end_hold: bool) -> Vec<Value> {
    let (state, can_change) = (page.state, page.state != AccountState::Erased);
    let is_open = matches!(state, AccountState::Active | AccountState::Frozen);
    let has_credit = page.balance.balance_idr_micro.is_positive();
    let all: [(&str, &str, bool, &str); 14] = [
        ("add", "Add credit", is_open, "main"),
        ("take", "Take credit", is_owner && can_change && has_credit, "main"),
        ("freeze", "Put on hold", state == AccountState::Active, "main"),
        ("unfreeze", "End the hold", may_end_hold && state == AccountState::Frozen, "main"),
        ("reopen", "Open the account again", is_owner && state == AccountState::Closing, "main"),
        ("edit", "Change facts and remark", can_change, "more"),
        ("limits", "Change limits", is_owner && can_change, "more"),
        (
            "internal",
            if page.internal { "End as internal account" } else { "Make an internal account" },
            is_owner && is_open,
            "more",
        ),
        ("password-link", "Make a link for the first password", page.needs_first_password && can_change, "more"),
        (
            "second-factor",
            if page.two_steps_end_at.is_some() { "Keep the second factor" } else { "Remove a lost second factor" },
            page.two_steps && can_change,
            "more",
        ),
        ("privacy", "Write down a privacy request", can_change, "more"),
        ("export", "Download their data", is_owner && can_change, "more"),
        ("close", "Close the account", is_owner && is_open, "end"),
        ("erase", "Erase the person", is_owner && can_change, "end"),
    ];
    let mut ways: Vec<Value> = all
        .into_iter()
        .filter(|(_, _, is_there, _)| *is_there)
        .map(|(path, words, _, place)| json!({"href": format!("/customers/{}/{path}", page.who.id), "words": words, "place": place}))
        .collect();
    if is_owner && can_change && page.email.is_some() {
        let href = format!("/customers/{}/bar", page.who.id);
        ways.push(json!({"href": href, "words": "Keep the address from coming back", "place": "end"}));
    }
    ways
}

/// Why a closed account is still here.
fn erasure(waits: Option<&Waits>, on: Option<Ms>) -> Value {
    let says = match waits {
        None => "It is erased within the hour.".to_owned(),
        Some(Waits::NotDue) => String::new(),
        Some(Waits::Running) => "It waits for a request that still runs.".to_owned(),
        Some(Waits::OpenPayment) => "It waits because a payment may still arrive.".to_owned(),
        Some(Waits::Balance(left)) => {
            format!("It waits for you: {} is left, and the customer has not given it up.", rp(*left))
        }
    };
    json!({"says": says, "on": on, "needs_you": matches!(waits, Some(Waits::Balance(_)))})
}

fn key(row: &KeyRow, stops: &Stops) -> Value {
    let Key { id, name, tile, prefix, last4, state, .. } = &row.key;
    let kind = match row.key.kind {
        KeyKind::Normal => "",
        KeyKind::Device => "made by a program",
        KeyKind::Telegram => "of the Telegram bot",
        KeyKind::Playground => "of the page Try",
    };
    json!({
        "id": id, "name": name, "tile": tile, "shown": format!("{prefix}…{last4}"), "state": words::key(*state), "kind": kind,
        "cap_idr_micro": row.key.cap_idr_micro, "period": period(row.key.cap_period), "spent_idr_micro": row.key.spent_idr_micro,
        "left_idr_micro": row.key.left_idr_micro, "last_used_at": row.key.last_used_at, "running": row.running,
        "is_blocked": *state == KeyState::Blocked, "may_allow": stops.may_allow.contains(id),
        "share": share(row.key.spent_idr_micro, row.key.cap_idr_micro),
    })
}

const fn period(period: blance_shapes::CapPeriod) -> &'static str {
    match period {
        blance_shapes::CapPeriod::Total => "in all",
        blance_shapes::CapPeriod::Day => "a day",
        blance_shapes::CapPeriod::Week => "a week",
        blance_shapes::CapPeriod::Month => "a month",
    }
}

/// Spent and left as two amounts of one strip.
fn share(spent: Micros, cap: Micros) -> [Micros; 2] {
    [if spent < cap { spent } else { cap }, cap.minus_or_zero(spent)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_shown_as_words_in_both_forms() {
        assert_eq!(risk(&json!(["disposable_email"])), ["disposable email"]);
        assert_eq!(
            risk(&json!({"disposable_email": true, "refused": 3, "old": false})),
            ["disposable email", "refused"]
        );
        assert!(risk(&Value::Null).is_empty());
    }

    #[test]
    fn a_key_never_spent_more_than_its_strip_shows() {
        let rp = Micros::rupiah;
        assert_eq!(share(rp(3), rp(10)), [rp(3), rp(7)]);
        assert_eq!(share(rp(12), rp(10)), [rp(10), rp(0)]);
    }
}
