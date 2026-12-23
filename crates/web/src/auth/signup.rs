//! A new account: the form, the code from the mail.

use axum::http::StatusCode;
use blance_accounts::people::{
    LetterState, SignUp, SignUpCodeError, SignUpDoor, SignUpError, SignUpField, SignUpWaiting,
};
use blance_common::{Ms, Secret, Zone};
use blance_ui::headers::Kind;
use serde::{Deserialize, Serialize};

use super::say::{Act, Say};
use super::second::{CodePage, Resend, Says};
use super::{About, Choice, bot_check, countries, owner};
use crate::base::{F, Front, Outcome, Sent, SignedOut, Who as _, ticked};

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Typed {
    username: String,
    email: String,
    password: String,
    country: String,
    account_kind: String,
    restricted_owner: String,
    #[serde(deserialize_with = "ticked")]
    terms: bool,
    #[serde(rename = "cf-turnstile-response")]
    check: String,
}

#[derive(Serialize)]
struct Shown {
    door: &'static str,
    says: Option<String>,
    fields: Fields,
    countries: Vec<Choice>,
    bot_check: Option<String>,
}

#[derive(Default, Serialize)]
struct Fields {
    username: F,
    email: F,
    password: F,
    check: F,
    #[serde(flatten)]
    about: About,
}

pub(super) async fn page(who: SignedOut) -> Outcome {
    let door = who.web().accounts.sign_up_door().await?;
    if door != SignUpDoor::Open {
        return closed(who, door).await;
    }
    let fields = Fields { about: About::from(who.network().country), ..Fields::default() };
    show(who, StatusCode::OK, None, fields).await
}

pub(super) async fn send(form: Sent<SignedOut, Typed>) -> Outcome {
    let (who, typed) = (form.who, form.fields);
    let ask = SignUp {
        username: typed.username.clone(),
        email: typed.email.clone(),
        password: Secret::new(typed.password),
        country: typed.country.clone(),
        restricted_owner: owner(&typed.account_kind, &typed.restricted_owner),
        account_kind: typed.account_kind.clone(),
        accepts: typed.terms,
        check: typed.check,
    };
    let error = match who.web().accounts.sign_up(ask, &who.stranger, who.network()).await {
        Ok(cookie) => {
            who.set_cookies(&[cookie]);
            return Ok(who.go("/signup/verify"));
        }
        Err(SignUpError::Store(error)) => return Err(error.into()),
        Err(SignUpError::Closed(door)) => return closed(who, door).await,
        Err(error) => error,
    };
    let about = About {
        country: F::new(typed.country),
        account_kind: F::new(typed.account_kind),
        restricted_owner: F::new(typed.restricted_owner),
        terms: F::new(typed.terms),
    };
    let mut fields =
        Fields { username: F::new(typed.username), email: F::new(typed.email), about, ..Fields::default() };
    let (status, says) = match &error {
        SignUpError::Fields(wrong) => {
            mark(&mut fields, wrong);
            (StatusCode::UNPROCESSABLE_ENTITY, None)
        }
        SignUpError::TooManyFromHere | SignUpError::TooManyMails => {
            (StatusCode::TOO_MANY_REQUESTS, Some(error.to_string()))
        }
        _ => (StatusCode::SERVICE_UNAVAILABLE, Some(error.to_string())),
    };
    show(who, status, says, fields).await
}

fn mark(fields: &mut Fields, wrong: &[(SignUpField, String)]) {
    for (field, says) in wrong {
        *match field {
            SignUpField::Username => &mut fields.username.error,
            SignUpField::Email => &mut fields.email.error,
            SignUpField::Password => &mut fields.password.error,
            SignUpField::Check => &mut fields.check.error,
            SignUpField::Country | SignUpField::AccountKind | SignUpField::RestrictedOwner | SignUpField::Accepts => {
                fields.about.mark(*field, says);
                continue;
            }
        } = Some(says.clone());
    }
}

impl About {
    /// Puts a sentence to its question.
    pub(super) fn mark(&mut self, field: SignUpField, says: &str) {
        let error = match field {
            SignUpField::Country => &mut self.country.error,
            SignUpField::AccountKind => &mut self.account_kind.error,
            SignUpField::RestrictedOwner => &mut self.restricted_owner.error,
            SignUpField::Accepts => &mut self.terms.error,
            _ => return,
        };
        // Who owns it is asked after "a company" was chosen, so its sentence would stand at nothing before that.
        if field != SignUpField::RestrictedOwner || self.account_kind.value == "company" {
            *error = Some(says.to_owned());
        }
    }
}

async fn show(who: SignedOut, status: StatusCode, says: Option<String>, fields: Fields) -> Outcome {
    let bot_check = bot_check(&who);
    let kind = if bot_check.is_some() { Kind::BotCheck } else { Kind::Page };
    let shown = Shown { door: "login", says, fields, countries: countries(), bot_check };
    Ok(who.page("Create an account").status(status).kind(kind).show("web/auth/signup.html", shown).await)
}

/// PAR-026, and the two states of mail.
async fn closed(who: SignedOut, door: SignUpDoor) -> Outcome {
    let (head, says, words) = match door {
        SignUpDoor::MailFailing => {
            ("Sign-up is paused", "We cannot send mail at the moment. Try again later.", "Write to support")
        }
        SignUpDoor::MailOff => (
            "Sign-up is closed",
            "We cannot send confirmation mail yet. Write to us for an account.",
            "Request an account",
        ),
        SignUpDoor::Closed | SignUpDoor::Open => {
            ("Sign-up is closed", "New accounts are created by our team at the moment.", "Request an account")
        }
    };
    let act = Act::support(&who, words);
    let say = Say {
        door: "login",
        head,
        says: vec![says.to_owned()],
        act,
        other: Some(Act::new("/login", "I have an account")),
        ..Say::default()
    };
    Ok(say.show(who.page(head)).await)
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Code {
    code: String,
    /// Another name, when the first one was taken in the meantime.
    username: String,
}

pub(super) async fn code_page(who: SignedOut) -> Outcome {
    code_with(who, F::default(), None).await
}

pub(super) async fn finish(form: Sent<SignedOut, Code>) -> Outcome {
    let (who, typed) = (form.who, form.fields);
    let accounts = &who.web().accounts;
    if !typed.username.is_empty()
        && let Err(error) = accounts.sign_up_name(&who.stranger, &typed.username).await
    {
        return match error {
            SignUpCodeError::Store(error) => Err(error.into()),
            SignUpCodeError::Over => over(&who),
            error => {
                let name = F::wrong(typed.username, error.to_string());
                code_with(who, F::new(typed.code), Some(name)).await
            }
        };
    }
    match accounts.finish_sign_up(&typed.code, &who.stranger, who.headers(), who.network()).await {
        Ok(signed_in) => {
            who.set_cookies(&signed_in.set_cookies);
            Ok(who.go(&signed_in.to))
        }
        Err(SignUpCodeError::Store(error)) => Err(error.into()),
        Err(SignUpCodeError::Over) => over(&who),
        Err(error @ SignUpCodeError::NameTaken) => {
            code_with(who, F::new(typed.code), Some(F::wrong(typed.username, error.to_string()))).await
        }
        Err(error) => code_with(who, F::wrong(typed.code, error.to_string()), None).await,
    }
}

/// `POST /signup/resend`
pub(super) async fn again(form: Sent<SignedOut, ()>) -> Outcome {
    let who = form.who;
    match who.web().accounts.sign_up_again(&who.stranger).await {
        Ok(()) => Ok(who.go("/signup/verify")),
        Err(SignUpCodeError::Store(error)) => Err(error.into()),
        Err(SignUpCodeError::Over) => over(&who),
        Err(error) => Ok(who.sorry("/signup/verify", &error.to_string())),
    }
}

fn over(who: &SignedOut) -> Outcome {
    Ok(who.sorry("/signup", &SignUpCodeError::Over.to_string()))
}

async fn code_with(who: SignedOut, code: F, username: Option<F>) -> Outcome {
    let Some(waiting) = who.web().accounts.sign_up_waiting(&who.stranger).await? else { return over(&who) };
    let is_wrong = code.error.is_some() || username.is_some();
    let SignUpWaiting { masked_email, letter, code_until, send_again_at, .. } = waiting;
    let head = if username.is_some() { "That username is taken" } else { "Enter the code" };
    let shown = CodePage {
        door: "login",
        head,
        says: letter_says(&who, letter, &masked_email, code_until),
        action: "/signup/verify",
        label: "Code",
        kind: "digits",
        refresh: letter == LetterState::Sending && !is_wrong,
        code,
        username,
        button: "Create account",
        resend: send_again_at.map(|_| Resend {
            action: "/signup/resend",
            words: "Look into your spam folder first. The newest code counts.".to_owned(),
        }),
        other: Some(Act::new("/signup", "Use another address")),
        ..CodePage::default()
    };
    let page = who.page("Enter the code");
    Ok(if is_wrong {
        page.wrong("web/auth/code.html", shown).await
    } else {
        page.show("web/auth/code.html", shown).await
    })
}

/// How far the mail has come. "Sent" is only said when the mail server has accepted it.
pub(super) fn letter_says(front: &Front, letter: LetterState, to: &str, until: Ms) -> Says {
    if until <= front.web().store.now() {
        return Says { words: "This code is too old. Send a new one.".to_owned(), wrong: true, ..Says::default() };
    }
    let (words, rest) = match letter {
        LetterState::Sending => ("Sending a 6-digit code to", ".".to_owned()),
        LetterState::Sent => {
            let zone = Zone::jakarta();
            let (clock, label) = (zone.civil(until), zone.label(until));
            let time = format!("{:02}:{:02}\u{a0}{label}", clock.hour, clock.minute);
            ("We sent a 6-digit code to", format!(". It works until {time}."))
        }
        LetterState::Waiting => ("The mail to", " has not gone out yet. We are still trying.".to_owned()),
        LetterState::Refused => ("The mail server does not take mail for", ". Use another address.".to_owned()),
    };
    Says { words: words.to_owned(), to: Some(to.to_owned()), rest, wrong: letter == LetterState::Refused }
}
