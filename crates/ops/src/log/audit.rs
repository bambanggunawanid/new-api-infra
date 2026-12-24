//! `/log/audit`: what operators and the host did. Lines cannot be changed; the check reads all of them (accounts.md 7.3).

use blance_accounts::{AuditProblem, verify_audit};
use blance_common::{Ms, Zone, month_name};
use blance_money::{Micros, text};
use blance_store::catalogue::Catalogue;
use blance_ui::Section;
use blance_views::Cursor;
use blance_views::ops::{self, AuditFilter, AuditRow};
use serde_json::{Map, Value, json};

use super::{sentences, tabs};
use crate::act::rp;
use crate::desk::{Answer, Desk};
use crate::fields::address;
use crate::service::setting_name;
use crate::words;

const PER_PAGE: usize = 50;

pub(super) async fn page(desk: Desk) -> Answer {
    let query = desk.query().clone();
    let target = query.get("target").split_once(':').map(|(kind, id)| (kind.to_owned(), id.to_owned()));
    let after = Cursor::parse(query.get("cursor"));
    let (is_first, wants_check) = (after.is_none(), query.is("check"));
    let filter = AuditFilter { target: target.clone() };
    let (part, found) = desk
        .ask(move |c, op| {
            let found = if wants_check { Some(verify_audit(c, None)?) } else { None };
            Ok((ops::audit(c, op, &filter, after.as_ref(), PER_PAGE)?, found))
        })
        .await?;
    let check = found.map(|(problem, head)| match problem {
        None => json!({"ok": true, "says": "Every line is what was written, and none is missing between them.", "head": head.map(|h| h.to_string())}),
        Some(AuditProblem::Wrong(line)) => json!({"ok": false, "head": null, "says": format!(
            "Line {line} is not what was written, or something before it is gone. Somebody changed the database by hand."
        )}),
        Some(AuditProblem::Cut) => json!({"ok": false, "head": null, "says": "Lines at the end are missing."}),
        Some(AuditProblem::Unlogged(row)) => json!({"ok": false, "head": null, "says": format!(
            "Entry {row} of the ledger was made by an operator, and no line here says so."
        )}),
    });
    let of = query.get("target");
    let catalogue = desk.ops.store().catalogue();
    let data = json!({
        "tabs": tabs(), "rows": part.rows.iter().map(|line| row(line, &catalogue)).collect::<Vec<_>>(), "check": check,
        "only": target.map(|(kind, id)| format!("{} {id}", kind.replace('_', " "))),
        "newer": (!is_first).then(|| address("/log/audit", &[("target", of)])),
        "older": part.next.map(|cursor| address("/log/audit", &[("target", of), ("cursor", &cursor.to_string())])),
    });
    desk.page(Section::Log, "What operators did", "ops/log/audit.html", data).await
}

fn row(row: &AuditRow, catalogue: &Catalogue) -> Value {
    let href = match row.target_kind.as_str() {
        "key" => row.target_customer.map(|id| format!("/customers/{id}#keys")),
        "customer" => Some(format!("/customers/{}", row.target_id)),
        "order" => Some(format!("/money/{}", row.target_id)),
        "provider" => Some(format!("/service/providers/{}", row.target_id)),
        "model" => Some(format!("/service/models/{}", crate::fields::piece(&row.target_id))),
        _ => None,
    };
    let who = match row.actor_kind.as_str() {
        "host" => format!("{} at the machine", row.actor_name),
        "system" => format!("the server ({})", row.actor_name),
        _ => row.actor_name.clone(),
    };
    let told = sentences::told(row);
    let name = sentences::name(row, catalogue);
    let name = if row.target_kind == "setting" { setting_name(&name) } else { name };
    let (says, used) = told.as_ref().map_or_else(
        || (format!("{} {{}}", words::action(&row.action)), &[][..]),
        |told| (told.says.clone(), told.used),
    );
    // An amount that the sentence names is not shown a second time.
    let is_told =
        row.amount_idr_micro.is_some_and(|sum| says.contains(&rp(if sum.is_negative() { -sum } else { sum })));
    let (before, after) = says.split_once("{}").unwrap_or((&says, ""));
    json!({
        "id": row.id, "at": row.at, "who": who, "from": row.tailnet_ip, "login": row.tailnet_login,
        "before": before, "after": after, "name": says.contains("{}").then_some(name), "href": href,
        "amount_idr_micro": row.amount_idr_micro.filter(|_| !is_told), "note": row.note.as_deref().map(words::text),
        "changes": changes(row.before.as_ref(), row.after.as_ref(), used),
    })
}

/// Before and after side by side: `balance: Rp 5 to Rp 10`.
fn changes(before: Option<&Value>, after: Option<&Value>, told: &[&str]) -> Vec<Value> {
    let empty = Map::new();
    let of = |value: Option<&Value>| value.and_then(Value::as_object).cloned();
    let (Some(old), Some(new)) = (of(before).or(Some(empty.clone())), of(after).or(Some(empty))) else {
        return Vec::new();
    };
    let loose = [before, after].into_iter().flatten().filter(|value| !value.is_object() && !value.is_null());
    let mut out: Vec<Value> =
        loose.map(|value| json!({"name": "value", "before": null, "after": shown("", value)})).collect();
    let mut names: Vec<&String> = old.keys().collect();
    names.extend(new.keys().filter(|name| !old.contains_key(*name)));
    for name in names {
        let (a, b) = (old.get(name).filter(|v| !v.is_null()), new.get(name).filter(|v| !v.is_null()));
        // "Recovery code: no" says nothing, and what the sentence has told is not told twice.
        let is_nothing = a.is_none() && b.is_none_or(|b| *b == false);
        if is_nothing || told.contains(&name.as_str()) {
            continue;
        }
        out.push(json!({
            "name": name.replace("_idr_micro", "").replace('_', " "),
            "before": a.filter(|a| Some(*a) != b).map(|v| shown(name, v)), "after": b.map(|v| shown(name, v)),
        }));
    }
    out
}

/// A stored value as words. Amounts are recognised by the name of their field.
fn shown(name: &str, value: &Value) -> String {
    match value {
        // `each` is what a top-up code is worth.
        Value::Number(n) if name.ends_with("_idr_micro") || name == "each" => rp(Micros::new(n.as_i64().unwrap_or(0))),
        Value::Number(n) => n.as_u64().map_or_else(|| n.to_string(), text::count),
        Value::Bool(on) => if *on { "yes" } else { "no" }.to_owned(),
        Value::String(text) => Ms::parse(text).map_or_else(|| words::text(text), time),
        Value::Null => "none".to_owned(),
        Value::Array(list) => list.iter().map(|v| shown("", v)).collect::<Vec<_>>().join(", "),
        Value::Object(map) => map
            .iter()
            .filter(|(_, v)| !v.is_null())
            .map(|(name, v)| format!("{} {}", name.replace('_', " "), shown(name, v)))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// A stored moment as the page writes times.
fn time(at: Ms) -> String {
    let t = Zone::jakarta().civil(at);
    let month = month_name(t.month).get(..3).unwrap_or_default();
    format!("{} {month} {}, {:02}:{:02}", t.day, t.year, t.hour, t.minute)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_shows_what_was_there_and_what_is_there_now() {
        let before = json!({"state": "on", "balance_idr_micro": 5_000_000, "same": 1, "gone": null});
        let after = json!({"state": "off", "balance_idr_micro": 10_000_000, "same": 1, "models": ["a", "b"], "told": 1, "recovery_code": false});
        let out = changes(Some(&before), Some(&after), &["told"]);
        assert_eq!(out[0], json!({"name": "state", "before": "on", "after": "off"}));
        assert_eq!(out[1], json!({"name": "balance", "before": "Rp\u{a0}5", "after": "Rp\u{a0}10"}));
        assert_eq!(out[2], json!({"name": "same", "before": null, "after": "1"}));
        assert_eq!(out[3], json!({"name": "models", "before": null, "after": "a, b"}));
        assert_eq!(out.len(), 4);
        assert_eq!(changes(Some(&json!(3)), Some(&json!("default")), &[]).len(), 2);
        assert_eq!(shown("due", &json!("2026-12-26T09:55:30.000Z")), "26 Dec 2026, 16:55");
        assert!(changes(None, None, &[]).is_empty());
    }
}
