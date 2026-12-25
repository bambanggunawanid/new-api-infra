//! Who looks at a page, as an argument of its handler.

use std::ops::Deref;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use blance_accounts::people::{ConfirmError, ConfirmWith, FormError, MailState, Stranger, return_to};
use blance_accounts::{Customer, Visit};
use blance_common::Secret;
use blance_store::StoreError;
use serde::Serialize;

use super::answer::Answer;
use super::front::{Front, Standing};
use super::shell::Shell;

/// Somebody a page is made for. A page and its forms name the same one.
pub trait Who: Sized + Send + Sync {
    /// Lets them in, or sends them where they have to go first.
    fn enter(front: Front) -> impl Future<Output = Result<Self, Answer>> + Send;

    /// The same for a form, which carries its way back in `return_to` and not in its address.
    fn enter_to(front: Front, _return_to: &str) -> impl Future<Output = Result<Self, Answer>> + Send {
        Self::enter(front)
    }

    /// The token of their forms.
    fn token(&self) -> String;

    /// Whether a form comes from a page of ours that was made for them.
    fn check(&self, token: &str) -> Result<(), FormError>;

    /// Takes the password or code that a form carried.
    fn prove(&mut self, _typed: Secret<String>) -> impl Future<Output = Result<(), Answer>> + Send {
        std::future::ready(Ok(()))
    }

    /// A page with this title.
    fn page(&self, title: &str) -> Shell;
}

/// A signed-in customer of whom the address and the answers may still be missing. Only the pages that ask for them, and
/// those that belong to the session itself, take this one.
#[derive(Clone)]
pub struct SignedIn {
    pub visit: Visit,
    /// Why the password or code of this form was not taken.
    wrong_proof: Option<String>,
    front: Front,
}

/// A signed-in customer with everything the console needs.
#[derive(Clone)]
pub struct Console(SignedIn);

/// A visitor without a session. Whoever is signed in goes on to the console.
#[derive(Clone)]
pub struct SignedOut {
    pub stranger: Stranger,
    front: Front,
}

/// Whoever holds this browser, signed in or not: pages behind a link from a mail.
#[derive(Clone)]
pub struct Anybody {
    pub stranger: Stranger,
    front: Front,
}

/// What a form shows when an action first wants to know that it is really the customer: `form.proof(proof)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Proof {
    /// `password` or `code`
    pub with: &'static str,
    pub error: Option<String>,
}

macro_rules! derefs {
    ($($name:ident)*) => {$(
        impl Deref for $name {
            type Target = Front;

            fn deref(&self) -> &Front {
                &self.front
            }
        }
    )*};
}
derefs!(SignedIn SignedOut Anybody);

impl Deref for Console {
    type Target = SignedIn;

    fn deref(&self) -> &SignedIn {
        &self.0
    }
}

impl SignedIn {
    pub fn customer(&self) -> &Customer {
        &self.visit.customer
    }

    /// For [`KeyError::ConfirmFirst`](blance_accounts::KeyError::ConfirmFirst) and its like: show the form again with
    /// this. When a password came with the form and was wrong, it says so.
    pub async fn ask_proof(&self) -> Result<Proof, Answer> {
        let with = match self.front.web().accounts.confirm_with(&self.visit).await? {
            ConfirmWith::Password => "password",
            ConfirmWith::Code => "code",
        };
        Ok(Proof { with, error: self.wrong_proof.clone() })
    }

    /// The same as `None` or `Some`, for a page that shows its form for the first time: does an action that wants a
    /// confirmation younger than `minutes` need one now?
    pub async fn proof_if_older(&self, minutes: u64) -> Result<Option<Proof>, Answer> {
        let is_fresh = self.visit.confirmed(self.front.web().store.now(), minutes);
        if is_fresh && self.wrong_proof.is_none() { Ok(None) } else { self.ask_proof().await.map(Some) }
    }

    /// Whether the password or code that came with this form was right, or none came.
    pub fn wrong_proof(&self) -> Option<&str> {
        self.wrong_proof.as_deref()
    }
}

impl Anybody {
    /// Ends the session of this browser, whoever it belongs to. A link from a mail can be opened by somebody who is signed
    /// in to another account: when the browser forgets that session, nobody else may go on with it.
    pub async fn end_session(&self) -> Result<(), StoreError> {
        if let Standing::In(visit) = &self.front.standing {
            self.front.web().accounts.sign_out(visit).await?;
        }
        Ok(())
    }
}

impl Who for SignedIn {
    async fn enter(front: Front) -> Result<Self, Answer> {
        match &front.standing {
            Standing::In(visit) => Ok(Self { visit: (**visit).clone(), wrong_proof: None, front: front.clone() }),
            Standing::Out => Err(front.go_and_return("/login")),
            Standing::Over { used_twice: false } => Err(front.go_and_return("/login?ended=1")),
            Standing::Over { used_twice: true } => Err(front.go_and_return("/login?ended=twice")),
            Standing::Failed(error) => Err(error.clone().into()),
        }
    }

    fn token(&self) -> String {
        self.front.web().accounts.form_token(&self.visit)
    }

    fn check(&self, token: &str) -> Result<(), FormError> {
        self.front.web().accounts.check_form(&self.visit, self.front.headers(), token)
    }

    async fn prove(&mut self, typed: Secret<String>) -> Result<(), Answer> {
        match self.front.web().accounts.confirm(&self.visit, &typed).await {
            Ok(mut visit) => {
                self.front.set_cookies(&std::mem::take(&mut visit.set_cookies));
                (self.visit, self.wrong_proof) = (visit, None);
            }
            Err(ConfirmError::Store(error)) => return Err(error.into()),
            Err(error) => self.wrong_proof = Some(error.to_string()),
        }
        Ok(())
    }

    fn page(&self, title: &str) -> Shell {
        Shell::of_customer(self.clone(), title)
    }
}

impl Who for Console {
    async fn enter(front: Front) -> Result<Self, Answer> {
        let who = SignedIn::enter(front).await?;
        let (web, customer) = (who.web(), who.customer());
        if web.is_known_complete(customer.user) {
            return Ok(Self(who));
        }
        // While mail does not go out nobody can confirm an address, and keys and credit must stay in reach.
        let needs_email = !customer.has_email && web.accounts.mail_state().await? == MailState::Working;
        let has_answers = web.accounts.account(customer).await?.is_complete;
        if needs_email || !has_answers {
            return Err(who.go_and_return("/app/email"));
        }
        if customer.has_email {
            web.is_complete(customer.user);
        }
        Ok(Self(who))
    }

    fn token(&self) -> String {
        self.0.token()
    }

    fn check(&self, token: &str) -> Result<(), FormError> {
        self.0.check(token)
    }

    async fn prove(&mut self, typed: Secret<String>) -> Result<(), Answer> {
        self.0.prove(typed).await
    }

    fn page(&self, title: &str) -> Shell {
        self.0.page(title)
    }
}

impl Who for Anybody {
    async fn enter(front: Front) -> Result<Self, Answer> {
        Ok(Self { stranger: front.stranger.clone(), front })
    }

    fn token(&self) -> String {
        self.front.web().accounts.stranger_token(&self.stranger)
    }

    fn check(&self, token: &str) -> Result<(), FormError> {
        self.front.web().accounts.check_stranger_form(self.front.headers(), token).map(|_| ())
    }

    fn page(&self, title: &str) -> Shell {
        Shell::of_visitor(self.front.clone(), self.token(), title)
    }
}

impl Who for SignedOut {
    async fn enter(front: Front) -> Result<Self, Answer> {
        let query = front.address().split_once('?').map_or("", |(_, query)| query);
        let wish = url::form_urlencoded::parse(query.as_bytes()).find(|(name, _)| name == "return_to");
        let wish = wish.map(|(_, to)| to.into_owned()).unwrap_or_default();
        Self::enter_to(front, &wish).await
    }

    /// Whoever has signed in in another tab meanwhile goes where this one was going.
    async fn enter_to(front: Front, wish: &str) -> Result<Self, Answer> {
        if let Standing::In(_) = &front.standing {
            return Err(front.go(return_to(wish).as_deref().unwrap_or("/app")));
        }
        Ok(Self { stranger: front.stranger.clone(), front })
    }

    fn token(&self) -> String {
        self.front.web().accounts.stranger_token(&self.stranger)
    }

    fn check(&self, token: &str) -> Result<(), FormError> {
        self.front.web().accounts.check_stranger_form(self.front.headers(), token).map(|_| ())
    }

    fn page(&self, title: &str) -> Shell {
        Shell::of_visitor(self.front.clone(), self.token(), title)
    }
}

/// The request as it stands, for handlers that need nobody.
impl<S: Send + Sync> FromRequestParts<S> for Front {
    type Rejection = Answer;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Answer> {
        parts.extensions.get::<Self>().cloned().ok_or_else(|| Answer::broken(&"a page outside of `Pages`"))
    }
}

macro_rules! extracts {
    ($($name:ident)*) => {$(
        impl<S: Send + Sync> FromRequestParts<S> for $name {
            type Rejection = Answer;

            async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Answer> {
                Self::enter(Front::from_request_parts(parts, state).await?).await
            }
        }
    )*};
}
extracts!(SignedIn Console SignedOut Anybody);
