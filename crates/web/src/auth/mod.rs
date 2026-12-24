//! The pages before the console: signing in and up, passwords, the first questions, and programs that want to sign in.
//!
//! None of them tells whether somebody has an account: what is said comes from the functions of the accounts, which answer
//! alike for known and unknown names. Whoever opened a link from a mail has its secret in a cookie, never in the address of
//! the page that is shown.

mod confirm;
mod first;
pub(crate) mod letter;
mod login;
mod password;
pub(crate) mod programs;
pub(crate) mod say;
pub(crate) mod second;
pub(crate) mod side;
mod signup;

use std::time::Duration;

use blance_accounts::countries::COUNTRIES;
use blance_accounts::people::{Begun, MailState};
use blance_common::{Country, Ms, Zone};
use blance_store::StoreError;
use serde::{Deserialize, Serialize};

use crate::base::{Answer, Anybody, F, Front, Pages};

/// Every address before the console (50-web.md 2).
pub(crate) fn pages() -> Pages {
    Pages::new()
        .get("/login", login::page)
        .post("/login", login::send)
        .post("/logout", login::sign_out)
        .get("/login/code", second::page)
        .post("/login/code", second::send)
        .get("/login/keep-codes", second::keep_page)
        .post("/login/keep-codes", second::keep)
        .get("/signup", signup::page)
        .post("/signup", signup::send)
        .get("/signup/verify", signup::code_page)
        .post("/signup/verify", signup::finish)
        .post("/signup/resend", signup::again)
        .get("/forgot", password::forgot_page)
        .post("/forgot", password::forgot)
        .get("/reset", password::reset_page)
        .post("/reset", password::reset)
        .get("/email/undo", password::undo_page)
        .post("/email/undo", password::undo)
        .get("/app/email", first::page)
        .post("/app/email", first::address)
        .post("/app/email/code", first::code)
        .post("/app/email/answers", first::answers)
        .get("/confirm", confirm::page)
        .post("/confirm", confirm::send)
        .get("/authorize", programs::ask)
        .post("/authorize", programs::answer)
        .get("/device", programs::device)
        .get("/device/check", programs::back_to_device)
        .post("/device/check", programs::check)
        .get("/device/done", programs::done_page)
        .post("/device/done", programs::done)
}

/// `?t=…` of a link from a mail.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Link {
    t: String,
}

/// A form behind a link from a mail: which link it was opened with.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Marked {
    link: String,
}

/// What is said when another link was opened after the form: its cookie belongs to that one now.
const OTHER_LINK: &str = "Another link was opened in this browser in the meantime, so nothing was changed. Look at what \
                          this page says now, or open your own link again.";

/// The way back for a form that belongs to another link than the one in the cookie. `None`: it is the same.
fn other_link(who: &Anybody, kind: Begun, form: &Marked) -> Option<Answer> {
    let page = match kind {
        Begun::Undo => "/email/undo",
        Begun::KeepCode => "/login/keep-codes",
        _ => "/reset",
    };
    if !who.stranger.has_begun(kind) {
        return Some(who.go(&format!("{page}?dead")));
    }
    let is_same = who.web().accounts.is_same_link(kind, &who.stranger, &form.link);
    (!is_same).then(|| who.sorry(page, OTHER_LINK))
}

/// `?return_to=…`
#[derive(Default, Deserialize)]
#[serde(default)]
struct Way {
    return_to: String,
}

/// `14:15 WIB`: for visitors, whose zone is not known. A time that is not reached yet is never said too early.
fn clock(at: Ms) -> String {
    let zone = Zone::jakarta();
    let (clock, label) = (zone.civil(at.plus(Duration::from_millis(59_999))), zone.label(at));
    format!("{:02}:{:02}\u{a0}{label}", clock.hour, clock.minute)
}

/// Says to somebody whose answers close some models to them that it is so, before anything is paid. `None`: nothing is
/// closed.
async fn closed_models(
    front: &Front,
    country: Option<Country>,
    restricted: bool,
) -> Result<Option<String>, StoreError> {
    let choice =
        front.web().store.read(move |c| Ok::<_, StoreError>(blance_views::choice(c, country, restricted))).await?;
    Ok(match (choice.open, choice.all) {
        (open, all) if open >= all => None,
        (0, all) => Some(format!("Because of your answers you can use none of our {all} models at the moment.")),
        (open, all) => Some(format!("Because of your answers you can use {open} of our {all} models.")),
    })
}

/// The key for the bot check of a page, when there is one.
fn bot_check(front: &Front) -> Option<String> {
    front.web().accounts.bot_check_key().map(str::to_owned)
}

/// Whether mail goes out, so that a link for a new password can be offered.
async fn has_mail(front: &Front) -> Result<bool, StoreError> {
    Ok(front.web().accounts.mail_state().await? != MailState::Off)
}

/// The address for questions, when the operators have set one.
fn support(front: &Front) -> Option<String> {
    let address = front.web().store.settings().brand.support_email.clone();
    (!address.is_empty()).then_some(address)
}

/// One row of a menu.
#[derive(Serialize)]
struct Choice {
    value: &'static str,
    name: &'static str,
}

/// Every country, and a first row that is none.
fn countries() -> Vec<Choice> {
    let none = Choice { value: "", name: "Choose your country" };
    std::iter::once(none).chain(COUNTRIES.iter().map(|(value, name)| Choice { value, name })).collect()
}

/// The questions of `about.html`.
#[derive(Default, Serialize)]
struct About {
    country: F,
    account_kind: F,
    restricted_owner: F,
    terms: F<bool>,
}

impl About {
    /// Before anything was typed: the country this browser is in.
    fn from(country: Option<Country>) -> Self {
        Self { country: F::new(country.map(|c| c.to_string()).unwrap_or_default()), ..Self::default() }
    }
}

/// Only a company has owners to ask about.
fn owner(account_kind: &str, answer: &str) -> String {
    if account_kind == "person" { "no".to_owned() } else { answer.to_owned() }
}
