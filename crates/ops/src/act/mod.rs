//! Every change an operator makes, in the same steps (PAR-119, PAR-120).
//!
//! ```text
//! GET             the form: a [`Sheet`]
//! POST go=review  the [`Review`]: target, amount, before and after, the note, and a field for a fresh code where one is needed
//! POST go=back    the form again, with everything that was typed
//! POST go=do      the change, then 303 with one message
//! ```
//!
//! Every form carries `shown`: a hash of its question and of the values it was made with. An action never works out its
//! direction or its amount anew at the click: when the hash is another one by now, nothing happens, and the answer is 409
//! with the form as it is now (30-accounts.md 12).
//!
//! Something wrong: 422 and the same page, filled, with the sentence at its field. What is asked for in the review, such as
//! the key of a provider, is never written back into a page. An action that needs nothing but a note has only one page
//! ([`Sheet::at_once`]). Whether somebody may do it, and whether the code is right, is decided by `accounts` and `pay`
//! inside the transaction of the change; the pages here only ask for what is needed.

mod input;
mod sheet;
mod show;

use std::future::Future;

use axum::response::Response;
use blance_accounts::operators::By;
use blance_accounts::{Field, OpsError};
use blance_pay::PayError;
use blance_shapes::Code as Reason;
use blance_store::StoreError;
use http::StatusCode;
use serde::Serialize;

pub(crate) use input::{Choice, Input, amount, number, whole};
pub(crate) use sheet::{Review, Sheet};
pub(crate) use show::{Fact, Show, rp};

use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::Fields;

/// Above a form that is out of date.
const CHANGED: &str = "This has changed since you opened it, by somebody else or by a second click. Nothing was done now. \
                       This is how it is.";

/// What an action left behind.
pub(crate) enum Done {
    /// To this page, with this message.
    To(String, String),
    /// To this page, with the message that not everything worked.
    Wrong(String, String),
    /// Its own page, for something that is shown once.
    Page(Response),
}

impl Done {
    pub fn to(page: impl Into<String>, text: impl Into<String>) -> Self {
        Self::To(page.into(), text.into())
    }
}

/// Why an action was not done, in the words of the crate that refused it.
pub(crate) enum No {
    Fields(Vec<Field>),
    /// Above the form.
    Says(StatusCode, String),
    /// The field for the code is wrong or missing.
    Code(String),
    Fault(Fault),
}

impl From<OpsError> for No {
    fn from(error: OpsError) -> Self {
        let says = error.to_string();
        match error {
            OpsError::Wrong(fields) => Self::Fields(fields),
            OpsError::NoteNeeded => Self::Fields(vec![Field::new("note", says)]),
            OpsError::CodeNeeded | OpsError::WrongCode | OpsError::OnlyRecovery | OpsError::Wait(_) => Self::Code(says),
            OpsError::Changed => Self::Says(StatusCode::CONFLICT, says),
            OpsError::Refused(_) => Self::Says(StatusCode::UNPROCESSABLE_ENTITY, says),
            other => Self::Fault(other.into()),
        }
    }
}

impl From<PayError> for No {
    fn from(error: PayError) -> Self {
        let says = error.to_string();
        match (&error, error.field()) {
            (PayError::NotFound | PayError::Busy | PayError::Internal, _) => Self::Fault(error.into()),
            (_, Some("step_up")) => Self::Code(says),
            (_, Some(field)) => Self::Fields(vec![Field::new(field, says)]),
            // Somebody else was faster, after this page had looked and before the change was written.
            _ if error.code() == Reason::OrderChanged => Self::Says(StatusCode::CONFLICT, says),
            _ => Self::Says(StatusCode::UNPROCESSABLE_ENTITY, says),
        }
    }
}

impl From<StoreError> for No {
    fn from(error: StoreError) -> Self {
        Self::Fault(error.into())
    }
}

impl From<Fault> for No {
    fn from(error: Fault) -> Self {
        Self::Fault(error)
    }
}

/// The page as the template reads it.
#[derive(Serialize)]
struct View<'a> {
    step: &'static str,
    back: (&'a str, &'a str),
    action: String,
    head: String,
    rest: &'a str,
    sum: Option<&'a Fact>,
    facts: Vec<&'a Fact>,
    warn: &'a [String],
    says: Vec<&'a String>,
    inputs: Vec<Group<'a>>,
    kept: Vec<(&'a str, &'a str)>,
    code: Option<Code<'a>>,
    error: Option<&'a str>,
    button: &'a str,
    is_danger: bool,
    is_wide: bool,
    /// The review of a form leads back to it.
    has_form: bool,
    /// After a failure the same form goes out again. A double click may have done it already: then the second try, with the
    /// same value, says so and does nothing. `None`: a new form.
    once: Option<&'a str>,
    tabs: &'a [(String, &'static str, bool)],
}

/// Fields that stand together: all in the open, or behind one word.
#[derive(Serialize)]
struct Group<'a> {
    fold: &'static str,
    is_open: bool,
    list: Vec<&'a Input>,
}

fn groups(inputs: Vec<&Input>) -> Vec<Group<'_>> {
    let mut groups: Vec<Group<'_>> = Vec::new();
    for input in inputs {
        match groups.last_mut().filter(|group| group.fold == input.fold) {
            Some(group) => {
                group.is_open |= input.is_open();
                group.list.push(input);
            }
            None => groups.push(Group { fold: input.fold, is_open: input.is_open(), list: vec![input] }),
        }
    }
    groups
}

#[derive(Serialize)]
struct Code<'a> {
    why: &'a str,
    error: Option<&'a str>,
}

/// Runs an action. `review` reads the form and says what it would do, or what is wrong with it; it must change nothing. `act`
/// does it.
pub(crate) async fn run<F>(
    desk: &Desk,
    mut sheet: Sheet,
    review: impl Fn(&Fields) -> Result<Review, Vec<Field>>,
    act: impl FnOnce(Fields, By) -> F,
) -> Answer
where
    F: Future<Output = Result<Done, No>>,
{
    if sheet.is_for_owners && !desk.is_owner() {
        return Err(OpsError::OwnerOnly.into());
    }
    let empty = Fields::default();
    let stamp = sheet.stamp();
    let Some(form) = desk.around.form.as_ref() else {
        sheet.fill(desk.query());
        // Nothing can be wrong yet: what is missing is only said after the form was sent.
        let shown = if sheet.at_once { review(&empty).ok() } else { None };
        return draw(desk, &sheet, &stamp, shown.as_ref(), StatusCode::OK, None, &empty).await;
    };
    let go = if sheet.at_once { "do" } else { form.get("go") };
    let is_same = form.get("shown") == stamp || (go != "do" && !form.has("shown"));
    if !is_same {
        // What others may have changed is shown as it is now. A note or a reason that was typed need not be typed again.
        sheet.inputs.iter_mut().filter(|input| input.is_blank()).for_each(|input| input.fill(form));
        let shown = if sheet.at_once { review(&empty).ok() } else { None };
        let no = No::Says(StatusCode::CONFLICT, CHANGED.to_owned());
        return draw(desk, &sheet, &stamp, shown.as_ref(), StatusCode::CONFLICT, Some(no), &empty).await;
    }
    sheet.fill(form);
    if go == "back" {
        return draw(desk, &sheet, &stamp, None, StatusCode::OK, None, form).await;
    }
    let mut shown = match review(form) {
        Ok(shown) => shown,
        Err(wrong) => return refuse(desk, sheet, &stamp, None, No::Fields(wrong), form).await,
    };
    if go != "do" {
        return draw(desk, &sheet, &stamp, Some(&shown), StatusCode::OK, None, form).await;
    }
    let by = desk.by(form);
    let by = if let Some((customer, line)) = sheet.untouched { by.while_untouched(customer, line) } else { by };
    match act(form.clone(), by).await {
        Ok(Done::To(page, text)) => desk.go(&page, text),
        Ok(Done::Wrong(page, text)) => desk.go_wrong(&page, text),
        Ok(Done::Page(page)) => Ok(page),
        Err(no) => {
            for input in &mut shown.asks {
                input.fill(form);
            }
            refuse(desk, sheet, &stamp, Some(shown), no, form).await
        }
    }
}

/// Shows the step again to which the mistake belongs.
async fn refuse(desk: &Desk, mut sheet: Sheet, stamp: &str, shown: Option<Review>, no: No, form: &Fields) -> Answer {
    let wrong = StatusCode::UNPROCESSABLE_ENTITY;
    match no {
        No::Fault(fault) => Err(fault),
        No::Code(says) => {
            let mut shown = shown.unwrap_or_default();
            shown.code = shown.code.or(Some("This action needs a fresh code."));
            draw(desk, &sheet, stamp, Some(&shown), wrong, Some(No::Code(says)), form).await
        }
        No::Says(status, says) => {
            draw(desk, &sheet, stamp, shown.as_ref(), status, Some(No::Says(status, says)), form).await
        }
        No::Fields(fields) => {
            let (mut in_form, mut in_review, mut above) = (false, false, None);
            let mut shown = shown;
            for field in fields {
                if sheet.has(field.name) {
                    in_form = true;
                    sheet.inputs.iter_mut().filter(|i| i.name == field.name).for_each(|i| i.wrong(&field.says));
                } else if let Some(input) =
                    shown.as_mut().and_then(|shown| shown.asks.iter_mut().find(|i| i.name == field.name))
                {
                    in_review = true;
                    input.wrong(&field.says);
                } else {
                    above = Some(No::Says(wrong, field.says));
                }
            }
            let shown = shown.filter(|_| sheet.at_once || in_review || !in_form);
            // On a page with both steps the review is made again from what is there.
            draw(desk, &sheet, stamp, shown.as_ref(), wrong, above, form).await
        }
    }
}

async fn draw(
    desk: &Desk,
    sheet: &Sheet,
    stamp: &str,
    shown: Option<&Review>,
    status: StatusCode,
    no: Option<No>,
    form: &Fields,
) -> Answer {
    let (error, code_error) = match &no {
        Some(No::Says(_, says)) => (Some(says.as_str()), None),
        Some(No::Code(says)) => (None, Some(says.as_str())),
        _ => (None, None),
    };
    let is_review = shown.is_some() && !sheet.at_once;
    let mut kept: Vec<(&str, &str)> = sheet.kept.iter().map(|(name, value)| (*name, value.as_str())).collect();
    kept.push(("shown", stamp));
    if is_review {
        kept.extend(sheet.inputs.iter().flat_map(|input| form.all(input.name).into_iter().map(|v| (input.name, v))));
    }
    let blank = Review::default();
    let review = shown.unwrap_or(&blank);
    kept.extend(review.kept.iter().map(|(name, value)| (*name, value.as_str())));
    let mut inputs: Vec<&Input> = if is_review { Vec::new() } else { sheet.inputs.iter().collect() };
    inputs.extend(&review.asks);
    let own = if is_review { &[][..] } else { &sheet.facts[..] };
    let view = View {
        step: if shown.is_some() { "do" } else { "review" },
        back: (&sheet.back.0, &sheet.back.1),
        action: desk.around.path.clone(),
        head: if is_review { review.head.clone() } else { sentence(&sheet.head, &sheet.rest) },
        rest: if is_review { "" } else { &sheet.rest },
        sum: review.sum.as_ref(),
        facts: own.iter().chain(&review.facts).collect(),
        warn: &review.warn,
        says: if is_review { &[][..] } else { &sheet.says[..] }.iter().chain(&review.says).collect(),
        inputs: groups(inputs),
        kept,
        code: review.code.map(|why| Code { why, error: code_error }),
        error,
        button: if shown.is_some() { &review.button } else { &sheet.next },
        is_danger: review.is_danger,
        is_wide: sheet.is_wide,
        has_form: is_review,
        once: Some(form.get("_once")).filter(|once| !once.is_empty() && status != StatusCode::OK),
        tabs: if is_review { &[] } else { &sheet.tabs },
    };
    desk.page_as(status, sheet.section, &sheet.head, "ops/act.html", view).await
}

/// The first part of a headline ends like a sentence when another one follows it.
fn sentence(head: &str, rest: &str) -> String {
    let is_open = !rest.is_empty() && !head.ends_with(['.', '?', '!']);
    if is_open { format!("{head}.") } else { head.to_owned() }
}

/// Reads a note as `accounts` wants it, so that the mistake shows in the form and not after the review.
pub(crate) fn note(form: &Fields, wrong: &mut Vec<Field>) -> String {
    let note = form.get("note");
    if note.chars().count() < 3 {
        wrong.push(Field::new("note", "Write a note of at least 3 characters."));
    }
    note.to_owned()
}

/// `Ok` when nothing is wrong.
pub(crate) fn checked<T>(value: T, wrong: Vec<Field>) -> Result<T, Vec<Field>> {
    if wrong.is_empty() { Ok(value) } else { Err(wrong) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payments_5_whoever_was_too_late_hears_409_on_every_way() {
        let late = || PayError::from(Reason::OrderChanged);
        assert!(matches!(No::from(late()), No::Says(StatusCode::CONFLICT, says) if says == late().to_string()));
        assert_eq!(axum::response::IntoResponse::into_response(Fault::from(late())).status(), StatusCode::CONFLICT);
        // Any other refusal is about what was typed or about the payment as it was on the page.
        let other = No::from(PayError::from(Reason::NotReversible));
        assert!(matches!(other, No::Says(StatusCode::UNPROCESSABLE_ENTITY, _)));
    }
}
