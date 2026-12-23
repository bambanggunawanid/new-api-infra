//! One request in words: what happened, what it cost, what helps.

use blance_common::{Ms, Zone};
use blance_money::text::{count, plural, rupiah};
use blance_shapes::{KeyState, RequestState};
use blance_views::{RefusedDetail, RefusedGroup, RequestDetail, RequestPage};
use serde::Serialize;

use crate::keys::{KeyView, RaiseChoice, StoryView, raises, story};

/// What `requests/detail.html` shows.
#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Detail {
    Refused(Box<Refused>),
    Ran(Box<Ran>),
}

#[derive(Serialize)]
pub(super) struct Refused {
    refusal: RefusedGroup,
    key: Option<KeyView>,
    says: String,
    advice: String,
    story: Option<StoryView>,
    raise: Option<Vec<RaiseChoice>>,
    assist: String,
}

#[derive(Serialize)]
pub(super) struct Ran {
    /// Always nothing: the template asks for it.
    refusal: Option<()>,
    #[serde(flatten)]
    detail: RequestDetail,
    advice: String,
    /// For whoever wants to ask about a failure. Empty when it went well.
    assist: String,
}

impl Detail {
    pub fn new(page: RequestPage, zone: &Zone) -> Self {
        match page {
            RequestPage::Request(detail) => Self::Ran(Box::new(ran(*detail))),
            RequestPage::Refused(detail) => Self::Refused(Box::new(refused(*detail, zone))),
        }
    }
}

fn ran(detail: RequestDetail) -> Ran {
    let request = &detail.receipt.request;
    let is_well = matches!(request.state, RequestState::Ok | RequestState::Running | RequestState::Left);
    let says = detail.says.unwrap_or_default();
    let assist = if is_well {
        String::new()
    } else {
        let status = request.http_status.map(|status| format!(", status {status}")).unwrap_or_default();
        let code = request.error_code.as_deref().unwrap_or(request.state.as_str());
        let id = request.id.to_string();
        assist(&id, request.at, detail.path, &request.model, &format!("{code}{status}. {says}"), detail.fix)
    };
    Ran { refusal: None, advice: says.to_owned(), assist, detail }
}

fn refused(detail: RefusedDetail, zone: &Zone) -> Refused {
    let RefusedDetail { group, key, fits, story: stopped, raise } = detail;
    let says =
        says(&group, key.as_ref().map(|row| row.key.state), stopped.as_ref().map(|s| (s.refused_count, s.stopped_at)));
    let advice = advice(&group, fits, stopped.is_some());
    let what = format!("{}, status {}. {says} {advice}", group.code, group.http_status);
    let assist = assist(&group.id.to_string(), group.at, "", &group.model, what.trim(), Some(group.fix));
    let period = key.as_ref().map(|row| row.key.cap_period).unwrap_or_default();
    Refused {
        raise: (key.is_some() && !raise.is_empty()).then(|| raises(&raise, period)),
        key: key.map(|row| KeyView::new(row, zone)),
        story: stopped.map(story),
        says,
        advice,
        assist,
        refusal: group,
    }
}

/// The sentence below "Refused": the numbers of this case where there are any, otherwise the sentence of the code.
fn says(group: &RefusedGroup, state: Option<KeyState>, stopped: Option<(u64, Ms)>) -> String {
    let name = &group.key_name;
    match group.code.as_str() {
        "api_key_spend_limit_exceeded" if stopped.is_some() && state == Some(KeyState::AtCap) => {
            let times = stopped.map_or(0, |(times, _)| times);
            format!(
                "The key {name} has spent its cap. Since then the same cause stopped {}.",
                plural(times.max(group.times), "request", "requests")
            )
        }
        "api_key_spend_limit_exceeded" | "credit_balance_exhausted" | "credit_reserved" => {
            let whose =
                if group.code == "api_key_spend_limit_exceeded" { "of the key’s cap" } else { "of your credit" };
            match (group.needed_idr_micro, group.left_idr_micro) {
                (Some(needed), Some(left)) if needed.is_positive() => {
                    let free = if group.code == "credit_reserved" {
                        "was free, the rest is held by running requests"
                    } else {
                        "was left"
                    };
                    format!("This request could cost up to {}. {} {whose} {free}.", rupiah(needed), rupiah(left))
                }
                _ => group.says.to_owned(),
            }
        }
        "model_not_allowed" if !name.is_empty() && !group.model.is_empty() => {
            format!("The key {name} may only use the models on its list, and {} is not one of them.", group.model)
        }
        _ => group.says.to_owned(),
    }
}

/// What helps besides the button.
fn advice(group: &RefusedGroup, fits: Option<u64>, is_at_cap: bool) -> String {
    let is_money = matches!(
        group.code.as_str(),
        "api_key_spend_limit_exceeded" | "credit_balance_exhausted" | "credit_reserved" | "input_larger_than_reserved"
    );
    match fits {
        Some(fits) if is_money => format!("Lower max_tokens to {}, or make more room.", count(fits)),
        None if is_money || is_at_cap => String::new(),
        _ => group.fix.to_owned(),
    }
}

/// Everything about a failure that somebody else needs to help: no prompt, no key.
fn assist(id: &str, at: Ms, path: &str, model: &str, what: &str, fix: Option<&str>) -> String {
    let mut lines = vec![format!("A request to a model API failed. Request {id}, {}.", at.rfc3339())];
    let sent = [path, model].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(", model ");
    if !sent.is_empty() {
        lines.push(if path.is_empty() { format!("Model {sent}.") } else { format!("Sent to {sent}.") });
    }
    lines.push(format!("The answer was {what}"));
    if let Some(fix) = fix.filter(|fix| !fix.is_empty() && !what.contains(fix)) {
        lines.push(format!("The documentation says: {fix}"));
    }
    lines.push("What should I change in my code?".to_owned());
    lines.join("\n")
}
