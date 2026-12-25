//! `/money/margin`: what customers paid for each model, what it cost, what is kept (50-web.md 4).

use blance_ui::Section;
use blance_views::ops::{self, MarginRow, Month};
use serde_json::{Value, json};

use super::tabs;
use crate::desk::{Answer, Desk};
use crate::fields::address;

pub(super) async fn page(desk: Desk) -> Answer {
    let now = desk.now();
    let month = Month::parse(desk.query().get("month")).filter(|m| m.from <= now).unwrap_or_else(|| Month::of(now));
    let (margin, providers) =
        desk.ask(move |c, op| Ok((ops::margin(c, op, month)?, ops::provider_month(c, op, month)?))).await?;
    let link = |month: Month| address("/money/margin", &[("month", &month.text())]);
    let next = Month::of(month.to);
    let data = json!({
        "tabs": tabs(), "month": name(month), "is_running": month.to > now,
        "spent_idr_micro": margin.total.spent_idr_micro, "cost_idr_micro": margin.total.cost_idr_micro,
        "fees_idr_micro": margin.fees_idr_micro, "refunds_idr_micro": margin.refunds_idr_micro,
        "kept_idr_micro": margin.kept_idr_micro, "paid_in_idr_micro": margin.paid_in_idr_micro,
        "absorbed_idr_micro": margin.total.absorbed_idr_micro, "cost_is_missing": margin.cost_is_missing,
        "models": margin.models.iter().map(|m| row(m, true)).collect::<Vec<_>>(),
        "providers": providers.iter().map(|p| {
            let mut value = row(&p.total, false);
            value["name"] = json!(p.name);
            value["href"] = json!(format!("/service/providers/{}", p.provider));
            value
        }).collect::<Vec<_>>(),
        "before": link(month.before()), "before_name": name(month.before()),
        "after": (month.to <= now).then(|| link(next)), "after_name": name(next),
    });
    desk.page(Section::Money, "Margin", "ops/money/margin.html", data).await
}

/// `December 2026`
fn name(month: Month) -> String {
    let (year, number, _) = blance_common::wib::date(month.from);
    format!("{} {year}", blance_common::month_name(i8::try_from(number).unwrap_or(1)))
}

fn row(row: &MarginRow, is_model: bool) -> Value {
    json!({
        "name": row.name, "href": is_model.then(|| format!("/service/models/{}", crate::fields::piece(&row.name))),
        "requests": row.requests, "failed": row.failed, "input_tokens": row.input_tokens,
        "output_tokens": row.output_tokens, "spent_idr_micro": row.spent_idr_micro, "cost_idr_micro": row.cost_idr_micro,
        "absorbed_idr_micro": row.absorbed_idr_micro, "kept_idr_micro": row.kept(),
        "cost_is_missing": row.cost_is_missing(),
    })
}
