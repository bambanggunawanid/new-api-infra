//! A new account: the form, the code from the mail.

use axum::http::StatusCode;
use blance_accounts::people::{
    NameProblem, SignUp, SignUpCodeError, SignUpDoor, SignUpError, SignUpField, SignUpWaiting,
};
use blance_common::{Country, Secret};
use blance_store::names::AccountKind;
use blance_ui::headers::Kind;
use serde::{Deserialize, Serialize};

use super::letter::{Letter, MailCode};
use super::say::{Act, Say};
use super::second::{CodePage, Says};
use super::side::Side;
use super::{About, Choice, bot_check, closed_models, countries, owner};
use crate::base::{F, Outcome, Sent, SignedOut, Who as _, ticked};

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
    side: Side,
    /// Back from the page for the code, to correct something.
    again: bool,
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
    // Whoever comes back to correct a letter finds everything but the password, and accepts the terms again.
    let waiting = who.web().accounts.sign_up_waiting(&who.stranger).await?;
    let again = waiting.is_some();
    let fields = match waiting {
        Some(SignUpWaiting { username, email, country, account_kind, restricted_owner, .. }) => {
            let owner = if restricted_owner { "yes" } else { "no" };
            let is_company = account_kind == AccountKind::Company;
            let about = About {
                country: F::new(country),
                account_kind: F::new(account_kind.as_str()),
                restricted_owner: F::new(if is_company { owner } else { "" }),
                ..About::default()
            };
            Fields { username: F::new(username), email: F::new(email.expose().as_str()), about, ..Fields::default() }
        }
        None => Fields { about: About::from(who.network().country), ..Fields::default() },
    };
    show(who, StatusCode::OK, None, fields, again).await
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
    show(who, status, says, fields, false).await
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

async fn show(who: SignedOut, status: StatusCode, says: Option<String>, fields: Fields, again: bool) -> Outcome {
    let bot_check = bot_check(&who);
    let kind = if bot_check.is_some() { Kind::BotCheck } else { Kind::Page };
    let shown = Shown { door: "login", side: Side::Example, again, says, fields, countries: countries(), bot_check };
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
        side: Side::Stopped,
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
    let Some(waiting) = accounts.sign_up_waiting(&who.stranger).await? else { return over(&who) };
    let wish = if typed.username.is_empty() { waiting.username } else { typed.username.clone() };
    if !typed.username.is_empty()
        && let Err(error) = accounts.sign_up_name(&who.stranger, &typed.username).await
    {
        return match error {
            SignUpCodeError::Store(error) => Err(error.into()),
            SignUpCodeError::Over => over(&who),
            SignUpCodeError::Name(NameProblem::Taken) => {
                code_with(who, F::new(typed.code), Some(Name::taken(wish))).await
            }
            error => code_with(who, F::new(typed.code), Some(Name::wrong(wish, &error.to_string()))).await,
        };
    }
    match accounts.finish_sign_up(&typed.code, &who.stranger, who.headers(), who.network()).await {
        Ok(signed_in) => {
            who.set_cookies(&signed_in.set_cookies);
            Ok(match closed_models(&who, Country::parse(&waiting.country), waiting.restricted_owner).await? {
                Some(says) => {
                    who.done(&signed_in.to, &format!("Your account is ready. {says} The page Prices lists them."))
                }
                None => who.go(&signed_in.to),
            })
        }
        Err(SignUpCodeError::Store(error)) => Err(error.into()),
        Err(SignUpCodeError::Over) => over(&who),
        Err(SignUpCodeError::NameTaken) => code_with(who, F::new(typed.code), Some(Name::taken(wish))).await,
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

/// Another name is needed, because somebody took the first one while the code was on its way.
struct Name {
    head: String,
    field: F,
}

impl Name {
    /// The headline says it, so the field does not say it again.
    fn taken(name: String) -> Self {
        Self { head: format!("{name} is taken"), field: F::new(name) }
    }

    fn wrong(name: String, says: &str) -> Self {
        Self { head: "Choose another username".to_owned(), field: F::wrong(name, says) }
    }
}

async fn code_with(who: SignedOut, code: F, name: Option<Name>) -> Outcome {
    let Some(waiting) = who.web().accounts.sign_up_waiting(&who.stranger).await? else { return over(&who) };
    let was_sent = code.error.is_some() || name.is_some();
    let note = closed_models(&who, Country::parse(&waiting.country), waiting.restricted_owner).await?;
    let letter = Letter {
        to: &waiting.email,
        state: MailCode {
            letter: waiting.letter,
            tries_left: waiting.tries_left,
            until: waiting.code_until,
            again_at: waiting.send_again_at,
        },
        resend: "/signup/resend",
        other: "/signup",
    };
    let shown = CodePage {
        door: "login",
        side: Side::sign_up(letter.works(&who)),
        head: "Enter the code".to_owned(),
        action: "/signup/verify",
        label: "Code",
        kind: "digits",
        button: "Create account",
        note,
        code,
        ..CodePage::default()
    };
    let shown = match name {
        // The code was right, so nothing about it is left to say.
        Some(name) if letter.works(&who) => CodePage {
            head: name.head,
            says: Says { words: "Your code is right. Choose another username to finish.".to_owned(), to: Vec::new() },
            username: Some(name.field),
            ..shown
        },
        _ => letter.onto(&who, shown, !was_sent),
    };
    let page = who.page("Enter the code");
    let template = "web/auth/code.html";
    Ok(if was_sent { page.wrong(template, shown).await } else { page.show(template, shown).await })
}
