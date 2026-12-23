//! `/app/email`: what an account that was imported or made by us still misses. Every other page of the console waits for
//! it; keys keep working.

use axum::extract::Query;
use blance_accounts::people::{EmailError, MailState, Questions, SignUpError, return_to};
use blance_common::Country;
use blance_money::text::plural;
use serde::{Deserialize, Serialize};

use super::letter::{Letter, MailCode};
use super::second::CodePage;
use super::side::Side;
use super::{About, Choice, Way, closed_models, countries, owner};
use crate::base::{F, Outcome, Proof, Sent, SignedIn, Who as _, ticked};

/// How young the confirmation has to be for a new address.
const MINUTES: u64 = 15;

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Address {
    email: String,
    return_to: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Code {
    code: String,
    return_to: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Answers {
    country: String,
    account_kind: String,
    restricted_owner: String,
    #[serde(deserialize_with = "ticked")]
    terms: bool,
    return_to: String,
}

#[derive(Serialize)]
struct AddressPage {
    door: &'static str,
    side: Side,
    says: Option<String>,
    email: F,
    proof: Option<Proof>,
    return_to: Option<String>,
}

#[derive(Serialize)]
struct QuestionsPage {
    door: &'static str,
    side: Side,
    fields: About,
    countries: Vec<Choice>,
    return_to: Option<String>,
}

pub(super) async fn page(who: SignedIn, Query(way): Query<Way>) -> Outcome {
    let accounts = &who.web().accounts;
    // The visit may be older than an address that was confirmed a moment ago in another tab, so nothing is remembered.
    let needs_email = !who.customer().has_email && accounts.mail_state().await? == MailState::Working;
    if needs_email {
        return match accounts.email_waiting(&who.visit).await? {
            Some(_) if !who.address().contains("another") => ask_code(who, F::default(), &way.return_to).await,
            _ => {
                // An address that was noted when the account was made is confirmed here, and can be changed first.
                let noted = accounts.account(who.customer()).await?.email.map(|email| email.expose().clone());
                ask_address(who, None, F::new(noted.unwrap_or_default()), &way.return_to, false).await
            }
        };
    }
    if !accounts.account(who.customer()).await?.is_complete {
        let fields = About::from(who.customer().country.or(who.network().country));
        return ask_questions(who, fields, &way.return_to, false).await;
    }
    Ok(who.go(return_to(&way.return_to).as_deref().unwrap_or("/app")))
}

/// The way back stays in the address through all steps.
fn here(back: &str) -> String {
    match return_to(back) {
        Some(back) => crate::base::with_return("/app/email", &back),
        None => "/app/email".to_owned(),
    }
}

/// `POST /app/email`: sends a code there, or sends it again.
pub(super) async fn address(form: Sent<SignedIn, Address>) -> Outcome {
    let (who, typed) = (form.who, form.fields);
    match who.web().accounts.change_email(&who.visit, &typed.email).await {
        Ok(()) => Ok(who.go(&here(&typed.return_to))),
        Err(EmailError::Store(error)) => Err(error.into()),
        Err(error @ (EmailError::TooSoon(_) | EmailError::TooMany)) => {
            Ok(who.sorry(&here(&typed.return_to), &error.to_string()))
        }
        Err(error @ EmailError::NoMail) => {
            ask_address(who, Some(error.to_string()), F::new(typed.email), &typed.return_to, true).await
        }
        Err(EmailError::ConfirmFirst) => ask_address(who, None, F::new(typed.email), &typed.return_to, true).await,
        Err(error) => ask_address(who, None, F::wrong(typed.email, error.to_string()), &typed.return_to, true).await,
    }
}

async fn ask_address(who: SignedIn, says: Option<String>, email: F, back: &str, was_sent: bool) -> Outcome {
    let proof = who.proof_if_older(MINUTES).await?;
    let shown = AddressPage { door: "out", side: Side::Own, says, email, proof, return_to: return_to(back) };
    let page = who.page("Add your e-mail address").step();
    let template = "web/auth/address.html";
    Ok(if was_sent { page.wrong(template, shown).await } else { page.show(template, shown).await })
}

/// `POST /app/email/code`
pub(super) async fn code(form: Sent<SignedIn, Code>) -> Outcome {
    let (who, typed) = (form.who, form.fields);
    match who.web().accounts.confirm_email(&who.visit, &typed.code).await {
        Ok(()) => Ok(who.done(&here(&typed.return_to), "Your address is confirmed.")),
        Err(EmailError::Store(error)) => Err(error.into()),
        Err(EmailError::ConfirmFirst) => ask_code(who, F::new(typed.code), &typed.return_to).await,
        Err(error) => ask_code(who, F::wrong(typed.code, error.to_string()), &typed.return_to).await,
    }
}

async fn ask_code(who: SignedIn, code: F, back: &str) -> Outcome {
    let Some(waiting) = who.web().accounts.email_waiting(&who.visit).await? else {
        return Ok(who.sorry(&here(back), &EmailError::CodeOver.to_string()));
    };
    let proof = who.proof_if_older(MINUTES).await?;
    let was_sent = !code.value.is_empty() || code.error.is_some();
    // How many tries are left is known only now.
    let code = match code.error {
        Some(error) if waiting.tries_left > 0 => {
            F::wrong(code.value, format!("{error} {} left.", plural(u64::from(waiting.tries_left), "try", "tries")))
        }
        error => F { error, ..code },
    };
    let mut hidden = vec![("email", waiting.email.expose().clone())];
    hidden.extend(return_to(back).map(|back| ("return_to", back)));
    let shown = CodePage {
        door: "out",
        side: Side::Own,
        head: "Enter the code".to_owned(),
        action: "/app/email/code",
        hidden,
        label: "Code",
        kind: "digits",
        code,
        proof,
        button: "Confirm address",
        ..CodePage::default()
    };
    let letter = Letter {
        to: &waiting.email,
        state: MailCode {
            letter: waiting.letter,
            tries_left: waiting.tries_left,
            until: waiting.code_until,
            again_at: Some(waiting.send_again_at),
        },
        resend: "/app/email",
        other: "/app/email?another",
    };
    let shown = letter.onto(&who, shown, !was_sent);
    let page = who.page("Enter the code").step();
    let template = "web/auth/code.html";
    Ok(if was_sent { page.wrong(template, shown).await } else { page.show(template, shown).await })
}

/// `POST /app/email/answers`
pub(super) async fn answers(form: Sent<SignedIn, Answers>) -> Outcome {
    let (who, typed) = (form.who, form.fields);
    let ask = Questions {
        country: typed.country.clone(),
        restricted_owner: owner(&typed.account_kind, &typed.restricted_owner),
        account_kind: typed.account_kind.clone(),
        accepts: typed.terms,
    };
    match who.web().accounts.answer_questions(who.customer(), &ask).await {
        Ok(()) => {
            let restricted = ask.restricted_owner == "yes";
            Ok(match closed_models(&who, Country::parse(&ask.country), restricted).await? {
                Some(says) => who.done(&here(&typed.return_to), &format!("{says} The page Prices lists them.")),
                None => who.go(&here(&typed.return_to)),
            })
        }
        Err(SignUpError::Fields(wrong)) => {
            let mut fields = About {
                country: F::new(typed.country),
                account_kind: F::new(typed.account_kind),
                restricted_owner: F::new(typed.restricted_owner),
                terms: F::new(typed.terms),
            };
            wrong.iter().for_each(|(field, says)| fields.mark(*field, says));
            ask_questions(who, fields, &typed.return_to, true).await
        }
        Err(SignUpError::Store(error)) => Err(error.into()),
        Err(error) => Ok(who.sorry(&here(&typed.return_to), &error.to_string())),
    }
}

async fn ask_questions(who: SignedIn, fields: About, back: &str, is_wrong: bool) -> Outcome {
    let shown =
        QuestionsPage { door: "out", side: Side::Own, fields, countries: countries(), return_to: return_to(back) };
    let page = who.page("Who this account is for").step();
    let template = "web/auth/questions.html";
    Ok(if is_wrong { page.wrong(template, shown).await } else { page.show(template, shown).await })
}
