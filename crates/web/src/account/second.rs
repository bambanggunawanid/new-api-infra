//! `/app/account/2fa`: a second factor with an authenticator app, and the codes for the day it is lost (accounts.md 4.10).

use axum::http::StatusCode;
use blance_accounts::people::{CodeSetup, FactorError, RecoveryCodes};
use blance_common::Ms;
use serde::{Deserialize, Serialize};

use super::{MINUTES, shell};
use crate::base::{Answer, Console, F, Outcome, Proof, Sent};

const HERE: &str = "/app/account/2fa";

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Typed {
    code: String,
}

/// The data of `account/second.html`.
#[derive(Serialize)]
struct Shows {
    /// `off`, `setup` or `on`
    is: &'static str,
    setup: Option<Setup>,
    code: F,
    left: u32,
    ends_at: Option<Ms>,
    proof: Option<Proof>,
}

#[derive(Serialize)]
struct Setup {
    /// What the QR code says.
    address: String,
    /// The same to type, in groups of four.
    secret: String,
}

#[derive(Serialize)]
struct Codes {
    codes: Vec<String>,
    /// They were made together with the second factor.
    is_first: bool,
}

pub(super) async fn page(who: Console) -> Outcome {
    show(&who, F::default(), false).await
}

/// `POST …/start`: makes the secret that the app gets.
pub(super) async fn start(form: Sent<Console, ()>) -> Outcome {
    match form.who.web().accounts.start_codes(&form.who.visit).await {
        Ok(_) | Err(FactorError::AlreadyOn) => Ok(form.who.go(HERE)),
        Err(FactorError::ConfirmFirst) => show(&form.who, F::default(), true).await,
        Err(error) => Err(broken(error)),
    }
}

/// `POST …/finish`: the first right code turns it on. The answer shows the recovery codes, once.
pub(super) async fn finish(form: Sent<Console, Typed>) -> Outcome {
    let (who, code) = (form.who, form.fields.code);
    match who.web().accounts.finish_codes(&who.visit, &code).await {
        Ok(done) => {
            who.set_cookies(&done.set_cookies);
            Ok(show_codes(&who, &done.value, true).await)
        }
        Err(FactorError::ConfirmFirst) => show(&who, F::new(code), true).await,
        Err(error @ FactorError::WrongCode) => show(&who, F::wrong(code, error.to_string()), true).await,
        Err(FactorError::AlreadyOn | FactorError::NotOn) => Ok(who.go(HERE)),
        Err(error) => Err(broken(error)),
    }
}

/// `POST …/codes`: ten new recovery codes; the old ones stop working.
pub(super) async fn new_codes(form: Sent<Console, ()>) -> Outcome {
    match form.who.web().accounts.new_recovery_codes(&form.who.visit).await {
        Ok(codes) => Ok(show_codes(&form.who, &codes, false).await),
        Err(FactorError::ConfirmFirst) => show(&form.who, F::default(), true).await,
        Err(FactorError::NotOn) => Ok(form.who.go(HERE)),
        Err(error) => Err(broken(error)),
    }
}

/// `POST …/stop`
pub(super) async fn stop(form: Sent<Console, ()>) -> Outcome {
    let who = form.who;
    match who.web().accounts.stop_codes(&who.visit).await {
        Ok(done) => {
            who.set_cookies(&done.set_cookies);
            Ok(who.done(HERE, "Two-factor sign-in is off. Your password alone opens the account now."))
        }
        Err(FactorError::ConfirmFirst) => show(&who, F::default(), true).await,
        Err(FactorError::NotOn) => Ok(who.go(HERE)),
        Err(error) => Err(broken(error)),
    }
}

fn broken(error: FactorError) -> Answer {
    match error {
        FactorError::Store(error) => error.into(),
        error => Answer::broken(&error),
    }
}

async fn show(who: &Console, code: F, was_sent: bool) -> Outcome {
    let accounts = &who.web().accounts;
    let account = accounts.account(who.customer()).await?;
    // The secret of a set-up that has begun is shown only after a fresh confirmation, like a new one.
    let setup = match accounts.unfinished_codes(&who.visit).await {
        Ok(setup) if !account.has_codes => setup.as_ref().map(Setup::from),
        Ok(_) | Err(FactorError::ConfirmFirst | FactorError::AlreadyOn | FactorError::NotOn) => None,
        Err(error) => return Err(broken(error)),
    };
    let is = match (&setup, account.has_codes) {
        (_, true) => "on",
        (Some(_), _) => "setup",
        (None, _) => "off",
    };
    let shows = Shows {
        is,
        setup,
        code,
        left: account.recovery_codes_left,
        ends_at: account.codes_end_at,
        proof: who.proof_if_older(MINUTES).await?,
    };
    let status = if was_sent { StatusCode::UNPROCESSABLE_ENTITY } else { StatusCode::OK };
    Ok(shell(who, "Two-factor sign-in").status(status).show("web/account/second.html", shows).await)
}

async fn show_codes(who: &Console, codes: &RecoveryCodes, is_first: bool) -> Answer {
    let codes = codes.0.iter().map(|code| code.expose().clone()).collect();
    shell(who, "Recovery codes").show("web/account/codes.html", Codes { codes, is_first }).await
}

impl From<&CodeSetup> for Setup {
    fn from(setup: &CodeSetup) -> Self {
        Self { address: setup.address.expose().clone(), secret: setup.secret.expose().clone() }
    }
}
