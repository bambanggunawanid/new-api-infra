//! `/customers`: 200 on a page, sorted by what is asked (PAR-133).

use blance_money::{Micros, text};
use blance_ui::Section;
use blance_views::ops::{self, CustomerFilter, CustomerOrder, CustomerView};
use serde_json::json;

use crate::desk::{Answer, Desk};
use crate::fields::address;
use crate::words;

const PER_PAGE: usize = 200;

/// The money that one square stands for, so that the largest spender of the page gets ten.
fn unit(most: Micros) -> Micros {
    let least = most.whole_rupiah() / 10;
    let steps = (0..9).flat_map(|power| [1, 2, 5].map(|n| n * 10_i64.pow(power)));
    Micros::rupiah(steps.into_iter().find(|step| *step >= least).unwrap_or(1_000_000_000))
}

pub(super) async fn page(desk: Desk) -> Answer {
    if let Some(back) = desk.without_key("/customers") {
        return back;
    }
    let query = desk.query().clone();
    let (view, sort, q) = (query.get("view"), query.get("sort"), query.get("q"));
    let filter = CustomerFilter {
        text: q.to_owned(),
        view: match view {
            "active" => CustomerView::Active,
            "empty" => CustomerView::Empty,
            "hold" => CustomerView::OnHold,
            _ => CustomerView::All,
        },
        order: match sort {
            "newest" => CustomerOrder::Newest,
            "balance" => CustomerOrder::Balance,
            "sign-in" => CustomerOrder::LastSignIn,
            _ => CustomerOrder::Spent,
        },
        page: query.get("page").parse().unwrap_or(1),
        per_page: PER_PAGE,
    };
    let list = desk.ask(move |c, op| ops::customers(c, op, &filter)).await?;
    let with = |view: &str, sort: &str, page: usize| {
        let page = if page > 1 { page.to_string() } else { String::new() };
        address("/customers", &[("view", view), ("sort", sort), ("q", q), ("page", &page)])
    };
    let segment = |value: &str, name: &str, count: usize| json!({"href": with(value, sort, 1), "name": name, "note": text::count(count as u64), "on": view == value});
    let by = if sort.is_empty() { "spent" } else { sort };
    let column = |id: &str, name: &str, is_num: bool, is_extra: bool, sorts: Option<&str>| {
        json!({
            "id": id, "name": name, "num": is_num, "extra": is_extra,
            "sort": sorts.map(|sort| with(view, sort, 1)), "unseen": id == "drawn",
        })
    };
    let most = list.rows.iter().map(|row| row.spent_idr_micro).fold(Micros::ZERO, |a, b| if a > b { a } else { b });
    let from = (list.page.max(1) - 1) * PER_PAGE;
    let rows: Vec<_> = list
        .rows
        .iter()
        .map(|row| {
            json!({
                "id": row.who.id, "name": row.who.name, "state": row.state, "word": words::account(row.state),
                "internal": row.internal, "keys": row.keys, "keys_stopped": row.keys_stopped,
                "balance_idr_micro": row.balance_idr_micro, "spent_idr_micro": row.spent_idr_micro,
                "requests": row.requests, "last_request_at": row.last_request_at, "joined_at": row.joined_at,
                "last_sign_in_at": row.last_sign_in_at,
            })
        })
        .collect();
    let data = json!({
        "is_new": list.all == 0, "total": list.found, "q": q, "view": view, "sort": sort,
        "finding": if q.is_empty() { format!("{} active this week.", text::count(list.active as u64)) } else { String::new() },
        "views": [
            segment("", "All", list.all), segment("active", "Active", list.active),
            segment("empty", "No credit", list.empty), segment("hold", "On hold", list.on_hold),
        ],
        "columns": [
            column("name", "Customer", false, false, None), column("keys", "Keys", false, false, None),
            column("balance", "Balance", true, false, Some("balance")),
            column("spent", "Spent, 30 days", true, false, Some("spent")), column("drawn", "Spent, drawn", false, true, None),
            column("requests", "Requests", true, false, None),
            column("sign-in", "Last sign-in", true, true, Some("sign-in")),
            column("newest", "Joined", true, true, Some("newest")),
        ],
        "by": by, "down": true, "rows": rows, "unit_idr_micro": unit(most),
        "from": from + 1, "to": from + list.rows.len(),
        "newer": (list.page > 1).then(|| with(view, sort, list.page - 1)),
        "older": (list.page < list.pages).then(|| with(view, sort, list.page + 1)),
    });
    desk.page(Section::Customers, "Customers", "ops/customers/list.html", data).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_largest_spender_gets_at_most_ten_squares() {
        for most in [0, 7, 120_000, 2_517_967, 999_999_999] {
            let unit = unit(Micros::rupiah(most)).whole_rupiah();
            assert!(unit > 0 && most / unit <= 10, "{most} {unit}");
        }
        assert_eq!(unit(Micros::rupiah(2_517_967)), Micros::rupiah(500_000));
    }
}
