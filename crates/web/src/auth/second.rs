//! The code after the password, and the link that keeps the second factor.

use axum::extract::Query;
use blance_accounts::people::{Begun, CodeError, FactorError};
use serde::{Deserialize, Serialize};

use super::say::{Act, Post, Say, dead_link};
use super::{Link, has_mail};
use crate::base::{Anybody, F, Outcome, Proof, Sent, SignedOut, Who as _};

/// The data of `code.html`: one code to type, for every page that asks for one.
#[derive(Default, Serialize)]
pub(super) struct CodePage {
    pub door: &'static str,
    pub head: &'static str,
    pub says: Says,
    pub action: &'static str,
    pub hidden: Vec<(&'static str, String)>,
    pub label: &'static str,
    /// `digits`, `recovery` or `letters`
    pub kind: &'static str,
    pub code: F,
    /// The name was taken in the meantime: ask for another one.
    pub username: Option<F>,
    pub proof: Option<Proof>,
    pub button: &'static str,
    pub resend: Option<Resend>,
    pub other: Option<Act>,
    /// The mail is on its way: the page looks again by itself.
    pub refresh: bool,
}

#[derive(Default, Serialize)]
pub(super) struct Says {
    /// With `to` and `rest` behind it, when an address belongs into the sentence.
    pub words: String,
    pub to: Option<String>,
    pub rest: String,
    pub wrong: bool,
}

#[derive(Serialize)]
pub(super) struct Resend {
    pub action: &'static str,
    pub words: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct With {
    /// `recovery`
    with: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Typed {
    code: String,
    with: String,
}

pub(super) async fn page(who: SignedOut, Query(asked): Query<With>) -> Outcome {
    if who.stranger.begun() != Some(Begun::SignIn) {
        return Ok(who.sorry("/login", &CodeError::Over.to_string()));
    }
    Ok(who.page("Enter your code").show("web/auth/code.html", asks(asked.with == "recovery", F::default())).await)
}

pub(super) async fn send(form: Sent<SignedOut, Typed>) -> Outcome {
    let (who, typed) = (form.who, form.fields);
    let accounts = &who.web().accounts;
    let error = match accounts.sign_in_code(&typed.code, &who.stranger, who.headers(), who.network()).await {
        Ok(signed_in) => {
            who.set_cookies(&signed_in.set_cookies);
            let says = "Your account is open again. It will not be erased.";
            return Ok(if signed_in.is_reopened { who.done(&signed_in.to, says) } else { who.go(&signed_in.to) });
        }
        Err(CodeError::Store(error)) => return Err(error.into()),
        Err(CodeError::Over) => return Ok(who.sorry("/login", &CodeError::Over.to_string())),
        Err(error) => error,
    };
    let with_recovery = typed.with == "recovery" || matches!(error, CodeError::OnlyRecovery);
    let shown = asks(with_recovery, F::wrong(typed.code, error.to_string()));
    Ok(who.page("Enter your code").wrong("web/auth/code.html", shown).await)
}

fn asks(with_recovery: bool, code: F) -> CodePage {
    let common = CodePage { door: "signup", head: "One more step", action: "/login/code", code, ..CodePage::default() };
    let says = |words: &str| Says { words: words.to_owned(), ..Says::default() };
    if with_recovery {
        return CodePage {
            says: says("Enter one of the recovery codes you saved. Each works once."),
            hidden: vec![("with", "recovery".to_owned())],
            label: "Recovery code",
            kind: "recovery",
            button: "Sign in",
            other: Some(Act::new("/login/code", "Use the authenticator app")),
            ..common
        };
    }
    CodePage {
        says: says("Enter the code from your authenticator app."),
        label: "Code",
        kind: "digits",
        button: "Sign in",
        other: Some(Act::new("/login/code?with=recovery", "Use a recovery code")),
        ..common
    }
}

/// The link in the mails that announce the removal of the second factor.
pub(super) async fn keep_page(who: Anybody, Query(link): Query<Link>) -> Outcome {
    if !link.t.is_empty() {
        let cookie = who.web().accounts.open_link(Begun::KeepCode, &who.stranger, &link.t);
        who.set_cookies(cookie.as_slice());
        return Ok(who.go(if cookie.is_some() { "/login/keep-codes" } else { "/login/keep-codes?dead" }));
    }
    let is_open = who.stranger.begun() == Some(Begun::KeepCode) && !who.address().ends_with("?dead");
    let page = who.page("Keep two-factor sign-in").secret_address();
    if !is_open {
        return Ok(dead_link(&who, has_mail(&who).await?).show(page).await);
    }
    let say = Say {
        door: "login",
        head: "Keep two-factor sign-in",
        says: vec![
            "Somebody asked our support team to remove two-factor sign-in from your account.".to_owned(),
            "If that was not you, stop it here. Then choose a new password, because somebody may know yours."
                .to_owned(),
        ],
        post: Some(Post { action: "/login/keep-codes", words: "Stop the removal" }),
        ..Say::default()
    };
    Ok(say.show(page).await)
}

pub(super) async fn keep(form: Sent<Anybody, ()>) -> Outcome {
    let who = form.who;
    match who.web().accounts.keep_codes(&who.stranger).await {
        Ok(()) => Ok(who.done("/forgot", "Two-factor sign-in stays on. Choose a new password now.")),
        Err(FactorError::Store(error)) => Err(error.into()),
        Err(_) => Ok(who.go("/login/keep-codes?dead")),
    }
}
