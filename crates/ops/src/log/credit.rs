//! `/log/credit`: every change of a balance that is not usage, of all customers.

use blance_store::jobs;
use blance_ui::Section;
use blance_views::Cursor;
use blance_views::ops::{self, LedgerRow};
use serde_json::{Value, json};

use super::tabs;
use crate::desk::{Answer, Desk};
use crate::fields::address;
use crate::words;

const PER_PAGE: usize = 50;

pub(crate) fn row(row: &LedgerRow) -> Value {
    json!({
        "at": row.at, "customer": row.customer, "what": words::ledger(row.kind), "amount_idr_micro": row.amount_idr_micro,
        "balance_idr_micro": row.balance_after_idr_micro, "by": words::actor(&row.actor), "order_id": row.order_id,
        "note": row.note.as_deref().map(words::text),
    })
}

pub(super) async fn page(desk: Desk) -> Answer {
    let after = Cursor::parse(desk.query().get("cursor"));
    let is_first = after.is_none();
    let (part, check) = desk
        .ask(move |c, op| Ok((ops::ledger(c, op, after.as_ref(), PER_PAGE)?, jobs::last(c, "ledger_check")?)))
        .await?;
    let data = json!({
        "tabs": tabs(), "rows": part.rows.iter().map(row).collect::<Vec<_>>(),
        "check": check.map(|run| json!({"at": run.finished_at, "error": run.error})),
        "newer": (!is_first).then_some("/log/credit"),
        "older": part.next.map(|cursor| address("/log/credit", &[("cursor", &cursor.to_string())])),
    });
    desk.page(Section::Log, "Credit", "ops/log/credit.html", data).await
}
