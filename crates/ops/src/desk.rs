//! One page view of a signed-in operator.

use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::response::{Html, IntoResponse, Response};
use blance_accounts::operators::{By, OperatorView};
use blance_accounts::{Operator, OpsVisit, Role};
use blance_common::{Ms, random_base62};
use blance_store::names::OperatorState;
use blance_store::{Conn, StoreError};
use blance_ui::{Buy, Flash, Page, Person, Section};
use http::StatusCode;
use http::request::Parts;
use serde::Serialize;

use crate::door::{self, Around};
use crate::fault::Fault;
use crate::fields::Fields;
use crate::{Ops, today};

/// What a handler returns.
pub(crate) type Answer = Result<Response, Fault>;

/// Who looks at a page, and everything to make it with.
pub(crate) struct Desk {
    pub ops: Arc<Ops>,
    pub visit: OpsVisit,
    pub around: Around,
}

impl FromRequestParts<Arc<Ops>> for Desk {
    type Rejection = Fault;

    async fn from_request_parts(parts: &mut Parts, ops: &Arc<Ops>) -> Result<Self, Fault> {
        // The door has put it there. A route outside the door shows nothing.
        let around = parts.extensions.get::<Around>().cloned().ok_or(Fault::NotFound)?;
        let visit = around.visit.clone().ok_or(Fault::Ops(blance_accounts::OpsError::SignedOut))?;
        Ok(Self { ops: Arc::clone(ops), visit, around })
    }
}

impl FromRequestParts<Arc<Ops>> for Around {
    type Rejection = Fault;

    async fn from_request_parts(parts: &mut Parts, _: &Arc<Ops>) -> Result<Self, Fault> {
        parts.extensions.get::<Self>().cloned().ok_or(Fault::NotFound)
    }
}

/// What the shell of any page needs.
pub(crate) fn frame(ops: &Ops, around: &Around, title: &str) -> Page {
    Page {
        title: format!("{} · Operator", title.trim_end_matches('.')),
        section: Section::None,
        theme: around.theme,
        csrf: around.visit.as_ref().map_or_else(|| "none".to_owned(), |visit| ops.accounts.ops_form_token(visit)),
        once: random_base62(22),
        now: ops.store().now(),
        zone: "Asia/Jakarta".to_owned(),
        person: around.visit.as_ref().map(|visit| Person { name: visit.operator.name.clone() }),
        money: None,
        keys_stopped: 0,
        buy: Buy::Contact,
        banner: None,
        flash: around.flash.clone(),
        live: None,
        shortcuts: true,
        ops_counts: blance_ui::OpsCounts::default(),
    }
}

impl Desk {
    pub fn now(&self) -> Ms {
        self.ops.store().now()
    }

    pub fn is_owner(&self) -> bool {
        self.visit.operator.is_owner()
    }

    /// Whom staff can ask: `ayu`, or `ayu or bima`.
    pub async fn owners(&self) -> Result<String, Fault> {
        let all = self.ops.accounts.operators().await?;
        let is_owner = |o: &&OperatorView| o.role == Role::Owner && o.state == OperatorState::Active;
        Ok(all.iter().filter(is_owner).map(|o| o.name.as_str()).collect::<Vec<_>>().join(" or "))
    }

    pub fn query(&self) -> &Fields {
        &self.around.query
    }

    /// A key that somebody pasted into a field for searching is not looked up and not shown again (PAR-151). `to` is the page
    /// without it.
    pub fn without_key(&self, to: &str) -> Option<Answer> {
        let says = "That looks like a key, so it was not searched. When it is a customer’s, tell them to delete it.";
        crate::find::is_key(self.query().get("q")).then(|| self.go_wrong(to, says))
    }

    /// Asks the database as this operator.
    pub async fn ask<T: Send + 'static>(
        &self,
        question: impl FnOnce(&Conn, &Operator) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, Fault> {
        let operator = self.visit.operator.clone();
        Ok(self.ops.store().read(move |c| question(c, &operator)).await?)
    }

    /// Who acts, with the code of the form when it had one.
    pub fn by(&self, form: &Fields) -> By {
        match form.some("code") {
            Some(code) => By::with_code(&self.visit, code),
            None => By::operator(&self.visit),
        }
    }

    /// A page.
    pub async fn page(&self, section: Section, title: &str, template: &str, data: impl Serialize) -> Answer {
        self.page_as(StatusCode::OK, section, title, template, data).await
    }

    /// A page with another status, for a form that has mistakes.
    pub async fn page_as(
        &self,
        status: StatusCode,
        section: Section,
        title: &str,
        template: &str,
        data: impl Serialize,
    ) -> Answer {
        let mut page = frame(&self.ops, &self.around, title);
        page.section = section;
        page.ops_counts = today::counts(self).await?;
        let html = self.ops.engine()?.page(template, &page, data)?;
        Ok((status, Html(html)).into_response())
    }

    /// To another page, with a message there.
    pub fn go(&self, to: &str, text: impl Into<String>) -> Answer {
        Ok(door::go(&self.ops, to, Some(&Flash { ok: true, text: text.into() })))
    }

    /// The same for something that did not work.
    pub fn go_wrong(&self, to: &str, text: impl Into<String>) -> Answer {
        Ok(door::go(&self.ops, to, Some(&Flash { ok: false, text: text.into() })))
    }
}
