//! `/app/account/email`: another address, with a code from it (accounts.md 4.9).

use axum::extract::Query;
use axum::http::StatusCode;
use blance_accounts::people::{EmailError, MailState};
use blance_money::text::plural;
use serde::{Deserialize, Serialize};

use super::{HOME, MINUTES, Step, shell};
use crate::auth::letter::{Letter, MailCode};
use crate::auth::second::CodePage;
use crate::base::{Console, F, Outcome, Proof, Sent};

const HERE: &str = "/app/account/email";

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Address {
    email: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Code {
    code: String,
}

/// The data of `account/email.html`: the address, or the code that was sent to it.
#[derive(Serialize)]
struct Shows {
    now: Option<String>,
    /// Without outgoing mail no address can be confirmed.
    mail_on: bool,
    problem: Option<String>,
    email: F,
    waits: Option<Waits>,
    proof: Option<Proof>,
}

#[derive(Serialize)]
struct Waits {
    email: String,
    /// What the pages before the console say about such a code.
    #[serde(flatten)]
    letter: CodePage,
}

pub(super) async fn page(who: Console, Query(step): Query<Step>) -> Outcome {
    if step.another.is_none() && who.web().accounts.email_waiting(&who.visit).await?.is_some() {
        return ask_code(&who, F::default()).await;
    }
    ask_address(&who, F::default(), None, false).await
}

/// `POST /app/account/email`: sends a code to the new address, or sends it again.
pub(super) async fn address(form: Sent<Console, Address>) -> Outcome {
    let (who, email) = (form.who, form.fields.email);
    match who.web().accounts.change_email(&who.visit, &email).await {
        Ok(()) => Ok(who.go(HERE)),
        Err(EmailError::Store(error)) => Err(error.into()),
        Err(error @ (EmailError::TooSoon(_) | EmailError::TooMany)) => Ok(who.sorry(HERE, &error.to_string())),
        Err(EmailError::ConfirmFirst) => ask_address(&who, F::new(email), None, true).await,
        Err(error @ EmailError::NoMail) => ask_address(&who, F::new(email), Some(error.to_string()), true).await,
        Err(error) => ask_address(&who, F::wrong(email, error.to_string()), None, true).await,
    }
}

/// `POST /app/account/email/code`: from now on the new address counts.
pub(super) async fn code(form: Sent<Console, Code>) -> Outcome {
    let (who, code) = (form.who, form.fields.code);
    match who.web().accounts.confirm_email(&who.visit, &code).await {
        Ok(()) => Ok(who.done(HOME, "Your e-mail address is changed. The old one got a mail with a way back.")),
        Err(EmailError::Store(error)) => Err(error.into()),
        Err(EmailError::ConfirmFirst) => ask_code(&who, F::new(code)).await,
        Err(error) => ask_code(&who, F::wrong(code, error.to_string())).await,
    }
}

async fn own(who: &Console) -> Result<Option<String>, crate::base::Answer> {
    Ok(who.web().accounts.account(who.customer()).await?.email.map(|email| email.expose().clone()))
}

async fn ask_address(who: &Console, email: F, problem: Option<String>, was_sent: bool) -> Outcome {
    let shows = Shows {
        now: own(who).await?,
        mail_on: who.web().accounts.mail_state().await? != MailState::Off,
        problem,
        email,
        waits: None,
        proof: who.proof_if_older(MINUTES).await?,
    };
    show(who, shows, was_sent).await
}

async fn ask_code(who: &Console, code: F) -> Outcome {
    let Some(waiting) = who.web().accounts.email_waiting(&who.visit).await? else {
        return Ok(who.sorry(HERE, &EmailError::CodeOver.to_string()));
    };
    let was_sent = !code.value.is_empty() || code.error.is_some();
    // How many tries are left is known only now.
    let code = match code.error {
        Some(error) if waiting.tries_left > 0 => {
            F::wrong(code.value, format!("{error} {} left.", plural(u64::from(waiting.tries_left), "try", "tries")))
        }
        error => F { error, ..code },
    };
    let state = MailCode {
        letter: waiting.letter,
        tries_left: waiting.tries_left,
        until: waiting.code_until,
        again_at: Some(waiting.send_again_at),
    };
    let letter = Letter { to: &waiting.email, state, resend: HERE, other: "/app/account/email?another" };
    let page = CodePage { head: "Enter the code".to_owned(), code, ..CodePage::default() };
    let shows = Shows {
        now: own(who).await?,
        mail_on: true,
        problem: None,
        email: F::default(),
        proof: who.proof_if_older(MINUTES).await?,
        waits: Some(Waits { letter: letter.onto(who, page, !was_sent), email: waiting.email.expose().clone() }),
    };
    show(who, shows, was_sent).await
}

async fn show(who: &Console, shows: Shows, was_sent: bool) -> Outcome {
    let status = if was_sent { StatusCode::UNPROCESSABLE_ENTITY } else { StatusCode::OK };
    Ok(shell(who, "E-mail address").status(status).show("web/account/email.html", shows).await)
}
