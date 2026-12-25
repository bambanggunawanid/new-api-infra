//! `/money/codes`: top-up codes (PAR-141, PAR-142, 40-payments.md 14).

use axum::extract::Path;
use axum::response::IntoResponse;
use blance_accounts::Field;
use blance_common::Secret;
use blance_money::{Micros, text};
use blance_pay::{CodeBatch, CodeFilter, NewCodes, TopupCode};
use blance_store::names::CodeState;
use blance_ui::Section;
use blance_views::Cursor;
use blance_views::ops::{self, CodeStatus};
use http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use serde_json::json;

use super::{step_up, tabs};
use crate::act::{Done, Input, Review, Sheet, Show, amount, checked, number, run};
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::{Fields, address, moment};
use crate::words;

const BACK: (&str, &str) = ("/money/codes", "Top-up codes");
const PER_PAGE: usize = 50;

fn status(text: &str) -> Option<CodeStatus> {
    Some(match text {
        "unused" => CodeStatus::Unused,
        "used" => CodeStatus::Used,
        "off" => CodeStatus::Off,
        "expired" => CodeStatus::Expired,
        _ => return None,
    })
}

pub(super) async fn page(desk: Desk) -> Answer {
    let query = desk.query().clone();
    let (state, batch) = (query.get("state"), query.some("batch"));
    let (after, wanted, of) = (Cursor::parse(query.get("cursor")), status(state), batch.clone());
    let is_first = after.is_none();
    let codes = desk.ask(move |c, op| ops::codes(c, op, wanted, of.as_deref(), after.as_ref(), PER_PAGE)).await?;
    let batch = batch.unwrap_or_default();
    let with =
        |state: &str, cursor: &str| address("/money/codes", &[("state", state), ("batch", &batch), ("cursor", cursor)]);
    let segment =
        |value: &str, name: &str| json!({"href": with(value, ""), "name": name, "note": "", "on": state == value});
    let rows: Vec<_> = codes
        .rows
        .iter()
        .map(|c| {
            json!({
                "id": c.id, "name": c.name, "last4": c.last4, "amount_idr_micro": c.amount_idr_micro,
                "status": words::code(c.status), "is_open": c.status == CodeStatus::Unused,
                "is_off": c.status == CodeStatus::Off, "is_used": c.status == CodeStatus::Used,
                "batch": address("/money/codes", &[("batch", &c.batch)]), "expires_at": c.expires_at,
                "created_at": c.created_at, "created_by": words::actor(&c.created_by), "used_at": c.used_at,
                "used_by": c.used_by,
            })
        })
        .collect();
    let is_new = codes.rows.is_empty() && is_first && state.is_empty() && batch.is_empty();
    let data = json!({
        "is_new": is_new, "tabs": tabs(), "sums": codes.sums, "rows": rows, "may": desk.is_owner(), "is_batch": !batch.is_empty(),
        "views": [
            segment("", "All"), segment("unused", "Not used"), segment("used", "Redeemed"), segment("off", "Off"),
            segment("expired", "Expired"),
        ],
        "newer": (!is_first).then(|| with(state, "")), "older": codes.next.map(|c| with(state, &c.to_string())),
    });
    desk.page(Section::Money, "Top-up codes", "ops/money/codes.html", data).await
}

/// The end of the last day, in Jakarta.
fn last_day(form: &Fields, wrong: &mut Vec<Field>) -> Option<blance_common::Ms> {
    let day = moment(form.get("last_day")).unwrap_or_else(|()| {
        wrong.push(Field::new("last_day", "Write the day as 31 December 2026, or leave it empty."));
        None
    });
    day.map(blance_common::wib::next_day)
}

pub(super) async fn new(desk: Desk) -> Answer {
    let sheet = Sheet::new(Section::Money, BACK, "Make top-up codes", "Whoever types one gets its credit.")
        .next("Review the codes")
        .for_owners()
        .ask(Input::text("name", "What are they for?").hint("For operators only, for example Meetup December."))
        .ask(Input::number("count", "How many?").value("10").hint("1 to 100."))
        .ask(Input::amount("amount", "Credit of each"))
        .ask(Input::date("last_day", "Last day").optional().hint("Empty: they never end."))
        .says("The codes are shown once, to copy or to download. Nobody can read them again, not even here.")
        .says("A code that got lost can be switched off by its last 4 characters.");
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let (count, each) = (number(form, "count", &mut wrong).unwrap_or(0u32), amount(form, "amount", &mut wrong));
        let until = last_day(form, &mut wrong);
        if form.get("name").is_empty() || form.get("name").chars().count() > 40 {
            wrong.push(Field::new("name", "Give them a name of 1 to 40 characters."));
        }
        if !(1..=100).contains(&count) && !wrong.iter().any(|f| f.name == "count") {
            wrong.push(Field::new("count", "Make 1 to 100 codes at once."));
        }
        if until.is_some_and(|until| until <= desk.now()) {
            wrong.push(Field::new("last_day", "Choose a day from today on."));
        }
        let codes = text::plural(count.into(), "code", "codes");
        let total = Micros::new(each.get().saturating_mul(count.into()));
        let review = Review::new(format!("Make {codes} for {}?", form.get("name")), format!("Make {codes}"))
            .sum("Credit in all", total)
            .fact("Codes", text::count(count.into()))
            .fact("Credit of each", each)
            .fact(
                "Last day",
                until.map_or_else(|| "none".into(), |at| Show::At(at.minus(std::time::Duration::from_secs(1)))),
            )
            .code("Codes are credit without a payment.");
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, _| {
        let mut none = Vec::new();
        let new = NewCodes {
            name: form.get("name").to_owned(),
            count: number(&form, "count", &mut none).unwrap_or(0),
            rupiah: amount(&form, "amount", &mut none).whole_rupiah(),
            expires_at: last_day(&form, &mut none),
        };
        let proof = step_up(&desk, &form).await?;
        let batch = desk.ops.pay.create_codes(new, &desk.visit, proof, form.get("_once")).await?;
        let codes: Vec<&str> = batch.codes.iter().map(|code| code.expose().as_str()).collect();
        let data = json!({
            "name": batch.name, "batch": batch.batch, "each_idr": batch.rupiah, "until": batch.expires_at,
            "codes": codes,
        });
        Ok(Done::Page(desk.page(Section::Money, "New codes", "ops/money/codes_made.html", data).await?))
    })
    .await
}

/// The new codes as a table for a spreadsheet. The page has just shown them and sends them back: the server does not keep
/// them, so nothing but this page can ask for the file.
pub(super) async fn file(desk: Desk) -> Answer {
    let form = desk.around.form.unwrap_or_default();
    let batch = CodeBatch {
        batch: form.get("batch").chars().filter(char::is_ascii_alphanumeric).take(40).collect(),
        name: form.get("name").to_owned(),
        rupiah: form.get("each").parse().unwrap_or(0),
        expires_at: blance_common::Ms::parse(form.get("until")),
        codes: form.all("codes").into_iter().take(100).map(|code| Secret::new(code.to_owned())).collect(),
    };
    let headers = [
        (CONTENT_TYPE, "text/csv; charset=utf-8".to_owned()),
        (CONTENT_DISPOSITION, "attachment; filename=\"top-up-codes.csv\"".to_owned()),
    ];
    Ok((headers, batch.csv()).into_response())
}

async fn find(desk: &Desk, id: i64) -> Result<TopupCode, Fault> {
    let filter = CodeFilter { state: None, batch: None, before: Some(id.saturating_add(1)) };
    let codes = desk.ops.pay.list_codes(filter, &desk.visit).await?;
    codes.into_iter().next().filter(|code| code.id == id).ok_or(Fault::NotFound)
}

/// Off, on, delete.
pub(super) async fn change(desk: Desk, Path((id, change)): Path<(i64, String)>) -> Answer {
    let code = find(&desk, id).await?;
    let name = format!("The code that ends in {}", code.last4);
    let (head, button, says, done) = match (change.as_str(), code.state) {
        ("off", CodeState::Unused) => (
            "Switch this code off?",
            "Switch the code off",
            "Nobody can redeem it until it is switched on again.",
            "is off",
        ),
        ("on", CodeState::Off) => {
            ("Switch this code on again?", "Switch the code on", "It can be redeemed again.", "works again")
        }
        ("delete", CodeState::Unused | CodeState::Off) => (
            "Delete this code?",
            "Delete the code",
            "It is gone for good. The log keeps its last 4 characters.",
            "is deleted",
        ),
        _ => return Err(Fault::NotFound),
    };
    let sheet = Sheet::new(Section::Money, BACK, head, "").for_owners().at_once();
    let review = |_: &_| {
        let review = Review::new("", button)
            .sum("Credit", code.amount)
            .fact("For", code.name.as_str())
            .fact("Ends in", Show::Code(code.last4.clone()))
            .says(says);
        Ok(if change == "on" { review } else { review.danger() })
    };
    run(&desk, sheet, review, async |_, _| {
        match change.as_str() {
            "delete" => desk.ops.pay.delete_code(id, &desk.visit).await?,
            word => desk.ops.pay.switch_code(id, word == "on", &desk.visit).await?,
        }
        Ok(Done::to(BACK.0, format!("{name} {done}.")))
    })
    .await
}
