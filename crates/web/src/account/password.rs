//! `/app/account/password`: a new password. Whoever is signed in elsewhere is signed out; keys go on (accounts.md 4.5).

use axum::http::StatusCode;
use blance_accounts::people::{PASSWORD_LEAST, PasswordError};
use blance_common::Secret;
use serde::{Deserialize, Serialize};

use super::courses::{self, Course, Pattern, of_keys};
use super::{HOME, MINUTES, shell};
use crate::base::{Console, F, Outcome, Proof, Sent, ticked};
use blance_money::text::plural;

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Typed {
    password: String,
    #[serde(deserialize_with = "ticked")]
    programs: bool,
}

#[derive(Serialize)]
struct Shows {
    username: String,
    least: usize,
    problem: Option<String>,
    password: F,
    programs: F<bool>,
    /// What stops with the old password, and what goes on.
    courses: Vec<Course>,
    proof: Option<Proof>,
}

pub(super) async fn page(who: Console) -> Outcome {
    show(&who, F::default(), true, None, false).await
}

pub(super) async fn change(form: Sent<Console, Typed>) -> Outcome {
    let (who, typed) = (form.who, form.fields);
    let secret = Secret::new(typed.password);
    match who.web().accounts.change_password(&who.visit, &secret, typed.programs).await {
        Ok(cookies) => {
            who.set_cookies(&cookies);
            let says = if typed.programs {
                "Your password is changed. Other browsers and programs are signed out."
            } else {
                "Your password is changed. Other browsers are signed out."
            };
            Ok(who.done(HOME, says))
        }
        Err(PasswordError::Store(error)) => Err(error.into()),
        Err(PasswordError::ConfirmFirst) => show(&who, F::default(), typed.programs, None, true).await,
        Err(PasswordError::Rule(rule)) => show(&who, F::wrong("", rule.to_string()), typed.programs, None, true).await,
        Err(error) => show(&who, F::default(), typed.programs, Some(error.to_string()), true).await,
    }
}

/// What was typed never comes back.
async fn show(who: &Console, password: F, programs: bool, problem: Option<String>, was_sent: bool) -> Outcome {
    let others = who.web().accounts.sessions(&who.visit).await?.len().saturating_sub(1);
    let mut courses = vec![Course::new(Pattern::Key(1), "laid", "This browser", "stays signed in")];
    if others > 0 {
        let words = plural(others as u64, "other browser", "other browsers");
        courses.push(Course::new(Pattern::Named("empty"), "bare", words, "signed out"));
    }
    courses.extend(of_keys(&courses::working_keys(who).await?, "laid", ("goes on", "go on")));
    let shows = Shows {
        courses,
        username: who.customer().username.clone(),
        least: PASSWORD_LEAST,
        problem,
        password,
        programs: F::new(programs),
        proof: who.proof_if_older(MINUTES).await?,
    };
    let status = if was_sent { StatusCode::UNPROCESSABLE_ENTITY } else { StatusCode::OK };
    Ok(shell(who, "Password").status(status).show("web/account/password.html", shows).await)
}
