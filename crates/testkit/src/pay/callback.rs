use std::sync::Arc;

use bytes::Bytes;
use futures_util::future::join_all;
use http::HeaderMap;
use serde_json::Value;

use super::deal::{Change, Deal, PayState};
use super::till::{Books, Provider};
use super::{duitku, oxapay, tripay};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signing {
    Right,
    WrongKey,
    Missing,
    /// Duitku's old form.
    Md5,
}

/// A callback before it is sent. Without changes it is exactly what the real provider sends.
#[derive(Clone)]
pub struct Callback {
    books: Arc<Books>,
    pub(crate) deal: Deal,
    pub(crate) signing: Signing,
    pub(crate) version: Option<u8>,
    pub(crate) event: Option<String>,
    changes: Vec<Change>,
    spoiled: bool,
    to: Option<String>,
}

/// What our side answered to a callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    /// The HTTP status.
    pub status: u16,
    /// The content type.
    pub content_type: String,
    /// The body as text.
    pub body: String,
}

impl std::fmt::Debug for Callback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Callback({:?}, {:?})", self.deal, self.signing)
    }
}

impl Callback {
    pub(crate) fn new(books: Arc<Books>, deal: Deal) -> Self {
        Self {
            books,
            deal,
            signing: Signing::Right,
            version: None,
            event: None,
            changes: Vec::new(),
            spoiled: false,
            to: None,
        }
    }

    /// Reports another amount.
    #[must_use]
    pub fn amount(mut self, amount: i64) -> Self {
        self.deal.amount = amount;
        self
    }

    /// Reports another order number.
    #[must_use]
    pub fn order(mut self, order: &str) -> Self {
        order.clone_into(&mut self.deal.order);
        self
    }

    /// Reports another number of the provider.
    #[must_use]
    pub fn reference(mut self, reference: &str) -> Self {
        reference.clone_into(&mut self.deal.reference);
        self
    }

    /// Reports another state than the provider has.
    #[must_use]
    pub fn state(mut self, state: PayState) -> Self {
        self.deal.state = state;
        self
    }

    /// Reports another currency. Only OxaPay names one; the others ignore this.
    #[must_use]
    pub fn currency(self, currency: &str) -> Self {
        let (currency, has_one) = (currency.to_owned(), self.books.provider == Provider::Oxapay);
        self.change(move |body| {
            if has_one {
                body["currency"] = currency.clone().into();
            }
        })
    }

    /// Changes any field before the message is signed.
    #[must_use]
    pub fn change(mut self, change: impl Fn(&mut Value) + Send + Sync + 'static) -> Self {
        self.changes.push(Arc::new(change));
        self
    }

    /// Tripay: another value in `X-Callback-Event`.
    #[must_use]
    pub fn event(mut self, event: &str) -> Self {
        self.event = Some(event.to_owned());
        self
    }

    /// Duitku: signs with this version instead of the one the payment was created with.
    #[must_use]
    pub fn signature_version(mut self, version: u8) -> Self {
        self.version = Some(version);
        self
    }

    /// Signs with a key that is not ours.
    #[must_use]
    pub fn forged(mut self) -> Self {
        self.signing = Signing::WrongKey;
        self
    }

    /// Sends no signature.
    #[must_use]
    pub fn unsigned(mut self) -> Self {
        self.signing = Signing::Missing;
        self
    }

    /// Duitku: signs with the old MD5 form. The others sign as usual.
    #[must_use]
    pub fn signed_with_md5(mut self) -> Self {
        self.signing = Signing::Md5;
        self
    }

    /// Changes one byte after the message was signed.
    #[must_use]
    pub fn altered_after_signing(mut self) -> Self {
        self.spoiled = true;
        self
    }

    /// Sends it to this address instead of the one from the create request.
    #[must_use]
    pub fn to(mut self, url: &str) -> Self {
        self.to = Some(url.to_owned());
        self
    }

    /// The headers and the exact body, for tests that hand them to a function.
    pub fn message(&self) -> (HeaderMap, Bytes) {
        let change = |body: &mut Value| self.changes.iter().for_each(|change| change(body));
        let merchant = &self.books.merchant;
        let (headers, mut body) = match self.books.provider {
            Provider::Tripay => tripay::callback(merchant, self, change),
            Provider::Duitku => duitku::callback(merchant, self, change),
            Provider::Oxapay => oxapay::callback(merchant, self, change),
        };
        if self.spoiled {
            // The first digit of the message becomes another one: the form stays valid.
            if let Some(digit) = body.iter_mut().find(|byte| byte.is_ascii_digit()) {
                *digit = if *digit == b'9' { b'8' } else { *digit + 1 };
            }
        }
        (headers, body.into())
    }

    /// Sends it once.
    ///
    /// # Errors
    /// Our side did not answer.
    pub async fn try_send(&self) -> Result<Reply, reqwest::Error> {
        let (headers, body) = self.message();
        let to = self.to.as_ref().unwrap_or(&self.deal.callback_url);
        let answer = self.books.client.post(to).headers(headers).body(body).send().await?;
        let status = answer.status().as_u16();
        let content_type =
            answer.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
        Ok(Reply { status, content_type, body: answer.text().await? })
    }

    /// Sends it once. Ends the test when our side does not answer.
    pub async fn send(&self) -> Reply {
        self.try_send().await.expect("our side answers the callback")
    }

    /// Sends the same message this many times at once, each on its own connection.
    pub async fn send_at_once(&self, times: usize) -> Vec<Reply> {
        join_all((0..times).map(|_| self.send())).await
    }
}
