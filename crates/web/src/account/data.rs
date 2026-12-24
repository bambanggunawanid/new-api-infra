//! What the law and good manners ask for: everything we store as one file, questions about it, and closing the account
//! (30-accounts.md 11 and 18, PAR-105).

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use blance_accounts::people::{CloseError, ExportError, PrivacyRequest};
use blance_common::Ms;
use blance_money::Micros;
use blance_money::text::{plural, rupiah};
use blance_store::names::{Listed as _, PrivacyKind, PrivacyState};
use serde::{Deserialize, Serialize};

use super::courses::{self, Course, Pattern, of_keys};
use super::{Choice, MINUTES, shell};
use crate::auth::say::{Act, Say};
use crate::auth::side::Side;
use crate::base::{Console, F, Outcome, Proof, Sent, Who as _};
use crate::spend::day_words;

const HERE: &str = "/app/account/export";

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Wish {
    kind: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Answer {
    /// `give` or `keep`; nothing while there is no credit.
    credit: String,
}

#[derive(Serialize)]
struct Shows {
    is_confirmed: bool,
    kinds: Vec<Choice>,
    requests: Vec<Asked>,
}

#[derive(Serialize)]
struct Asked {
    what: &'static str,
    received_at: Ms,
    due_at: Ms,
    closed_at: Option<Ms>,
    is_open: bool,
    is_refused: bool,
    answer: Option<String>,
}

#[derive(Serialize)]
struct ClosePage {
    username: String,
    balance_idr_micro: Micros,
    credit: F,
    /// Everything that stops: the keys, and the credit.
    courses: Vec<Course>,
    problem: Option<String>,
    proof: Option<Proof>,
}

const fn words(kind: PrivacyKind) -> &'static str {
    match kind {
        PrivacyKind::Export => "Send me a copy of my data",
        PrivacyKind::Erase => "Erase my data",
        PrivacyKind::Correct => "Correct something that is wrong",
        PrivacyKind::Restrict => "Do not use my data for now",
        PrivacyKind::Object => "I object to a use of my data",
    }
}

pub(super) async fn page(who: Console) -> Outcome {
    let requests = who.web().accounts.privacy_requests(&who.visit).await?;
    // For a copy there is the button, for erasing there is closing the account.
    let kinds = [PrivacyKind::Correct, PrivacyKind::Restrict, PrivacyKind::Object];
    let shows = Shows {
        is_confirmed: who.visit.confirmed(who.web().store.now(), MINUTES),
        kinds: kinds.into_iter().map(|kind| Choice { value: kind.text().into(), name: words(kind).into() }).collect(),
        requests: requests.into_iter().map(Asked::from).collect(),
    };
    Ok(shell(&who, "Your data").show("web/account/data.html", shows).await)
}

/// `GET /app/account/export.zip`: made while it is sent, kept nowhere.
pub(super) async fn file(who: Console) -> Outcome {
    let stream = match who.web().accounts.export(&who.visit).await {
        Ok(stream) => stream,
        Err(ExportError::ConfirmFirst) => return Ok(who.go("/confirm?next=/app/account/export")),
        Err(ExportError::Store(error)) => return Err(error.into()),
        Err(error) => return Ok(who.sorry(HERE, &error.to_string())),
    };
    let today = who.customer().zone.civil(who.web().store.now());
    let name = format!("account-{}-{:02}-{:02}.zip", today.year, today.month, today.day);
    let mut response = Response::new(Body::from_stream(stream));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/zip"));
    if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(response.into())
}

/// `POST /app/account/export`: something that a person of ours has to answer within three days.
pub(super) async fn ask(form: Sent<Console, Wish>) -> Outcome {
    let who = form.who;
    let Some(kind) = PrivacyKind::read(&form.fields.kind) else { return Ok(who.go(HERE)) };
    let due = who.web().accounts.ask_privacy(&who.visit, kind).await?;
    let until = day_words(&who.customer().zone, due);
    Ok(who.done(HERE, &format!("We have your request and answer it by {until}.")))
}

pub(super) async fn close_page(who: Console) -> Outcome {
    show_close(&who, F::default(), None, false).await
}

/// `POST /app/account/close`: everything stops at once; the account is erased a week later.
pub(super) async fn close(form: Sent<Console, Answer>) -> Outcome {
    let (who, credit) = (form.who, form.fields.credit);
    if balance(&who).await?.is_positive() && !matches!(credit.as_str(), "give" | "keep") {
        return show_close(&who, F::wrong(credit, "Say what happens to your credit."), None, true).await;
    }
    let (keys, left) = (courses::working_keys(&who).await?.len(), balance(&who).await?);
    let closed = match who.web().accounts.close_account(&who.visit, credit == "give").await {
        Ok(closed) => closed,
        Err(CloseError::ConfirmFirst) => return show_close(&who, F::new(credit), None, true).await,
        Err(CloseError::Store(error)) => return Err(error.into()),
    };
    let day = day_words(&who.customer().zone, closed.on);
    let mut stopped = match keys {
        0 => "Every browser and program is signed out.".to_owned(),
        n => {
            format!("{} stopped, and every browser and program is signed out.", plural(n as u64, "key is", "keys are"))
        }
    };
    if credit == "give" && left.is_positive() {
        stopped.push_str(&format!(" {} of credit is given up.", rupiah(left)));
    }
    let mut says = vec![stopped];
    if credit == "keep" {
        says.push(format!(
            "{} of credit waits until we have talked about it. Write to us from the address of the account; nothing is \
             erased before.",
            rupiah(left)
        ));
        says.push("If you change your mind, sign in. The account opens again.".to_owned());
    } else {
        says.push(format!("On {day} your data is erased. Until then you can sign in, and the account opens again."));
    }
    let say = Say {
        head: "Your account is closed",
        side: Side::Stopped,
        says,
        act: Some(Act::new("/login", "Open the account again")),
        other: (credit == "keep").then(|| Act::support(&who, "Write to support")).flatten(),
        ..Say::default()
    };
    let answer = say.show(who.page("Account closed").step()).await;
    who.set_cookies(&closed.set_cookies);
    Ok(answer)
}

async fn balance(who: &Console) -> Result<Micros, blance_store::StoreError> {
    let customer = who.customer().clone();
    who.web().store.read(move |c| Ok(blance_views::frame(c, &customer)?.balance.balance_idr_micro)).await
}

async fn show_close(who: &Console, credit: F, problem: Option<String>, was_sent: bool) -> Outcome {
    let left = balance(who).await?;
    let mut courses = of_keys(&courses::working_keys(who).await?, "laid", ("stops", "stop"));
    if left.is_positive() {
        courses.push(Course::new(Pattern::Named("gold"), "laid", rupiah(left), "of credit"));
    }
    if courses.is_empty() {
        courses.push(Course::new(Pattern::Named("empty"), "bare", "No key and no credit", "nothing is lost"));
    }
    let shows = ClosePage {
        username: who.customer().username.clone(),
        balance_idr_micro: left,
        courses,
        credit,
        problem,
        proof: who.proof_if_older(MINUTES).await?,
    };
    let status = if was_sent { StatusCode::UNPROCESSABLE_ENTITY } else { StatusCode::OK };
    Ok(shell(who, "Close the account").status(status).show("web/account/close.html", shows).await)
}

impl From<PrivacyRequest> for Asked {
    fn from(request: PrivacyRequest) -> Self {
        Self {
            what: words(request.kind),
            received_at: request.received_at,
            due_at: request.due_at,
            closed_at: request.closed_at,
            is_open: request.state == PrivacyState::Open,
            is_refused: request.state == PrivacyState::Refused,
            answer: request.answer,
        }
    }
}
