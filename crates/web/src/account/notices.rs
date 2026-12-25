//! `/app/account/notices`: what we tell, where, and below which balance.

use axum::http::StatusCode;
use blance_accounts::people::{Notices, ProfileError, Ways};
use blance_money::Micros;
use blance_money::text::{count, parse_rupiah};
use blance_shapes::NoticeKind;
use serde::{Deserialize, Serialize};

use super::{HOME, shell};
use crate::base::{Console, F, Outcome, Sent, many};

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Typed {
    #[serde(deserialize_with = "many")]
    mail: Vec<String>,
    #[serde(deserialize_with = "many")]
    telegram: Vec<String>,
    level: String,
}

#[derive(Serialize)]
struct Shows {
    rows: Vec<Row>,
    level: F,
    has_telegram: bool,
    has_email: bool,
    /// A sample of the first notice, with an amount just below the level.
    sample_idr: i64,
}

#[derive(Serialize)]
struct Row {
    kind: &'static str,
    name: &'static str,
    note: &'static str,
    mail: bool,
    telegram: bool,
}

const fn words(kind: NoticeKind) -> (&'static str, &'static str) {
    match kind {
        NoticeKind::LowBalance => ("The balance is low", "Once, when it falls below your level."),
        NoticeKind::KeyNearCap => ("A key is near its cap", "When four fifths of the cap are spent."),
        NoticeKind::KeyAtCap => ("A key has reached its cap", "Its requests are refused from then on."),
        NoticeKind::PaymentCredited => ("A payment became credit", "With the amount and the new balance."),
        _ => ("Something else", ""),
    }
}

pub(super) async fn page(who: Console) -> Outcome {
    let account = who.web().accounts.account(who.customer()).await?;
    let level = F::new(digits(account.low_below));
    show(&who, &account.notices, level).await
}

pub(super) async fn save(form: Sent<Console, Typed>) -> Outcome {
    let (who, typed) = (form.who, form.fields);
    let has = |list: &[String], kind: NoticeKind| list.iter().any(|name| name == kind.as_str());
    let ways = |kind| Ways { mail: has(&typed.mail, kind), telegram: has(&typed.telegram, kind) };
    let notices = Notices(Notices::choices().map(|kind| (kind, ways(kind))).collect());
    // An empty field means: never.
    let level = if typed.level.trim().is_empty() { Ok(Micros::ZERO) } else { parse_rupiah(&typed.level) };
    let error = match level {
        Err(error) => error.to_string(),
        Ok(level) => match who.web().accounts.save_notices(who.customer(), &notices, level).await {
            Ok(()) => return Ok(who.done(HOME, "Your choice of notices is saved.")),
            Err(ProfileError::Store(error)) => return Err(error.into()),
            Err(error) => error.to_string(),
        },
    };
    show(&who, &notices, F::wrong(typed.level, error)).await
}

fn digits(amount: Micros) -> String {
    count(u64::try_from(amount.whole_rupiah()).unwrap_or(0))
}

async fn show(who: &Console, notices: &Notices, level: F) -> Outcome {
    let links = who.web().accounts.telegram_links(who.customer()).await?;
    let row = |(kind, ways): &(NoticeKind, Ways)| {
        let (name, note) = words(*kind);
        Row { kind: kind.as_str(), name, note, mail: ways.mail, telegram: ways.telegram }
    };
    let status = if level.error.is_some() { StatusCode::UNPROCESSABLE_ENTITY } else { StatusCode::OK };
    let level_idr = parse_rupiah(&level.value).map_or(0, Micros::whole_rupiah);
    let shows = Shows {
        sample_idr: if level_idr > 0 { level_idr * 92 / 100 } else { 18_400 },
        rows: notices.0.iter().map(row).collect(),
        level,
        has_telegram: links.iter().any(|link| link.linked_at.is_some()),
        has_email: who.customer().has_email,
    };
    Ok(shell(who, "Notices").status(status).show("web/account/notices.html", shows).await)
}
