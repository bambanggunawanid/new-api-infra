//! "Find or do": keys, models, pages, and the ids of requests and payments (ux.md 4.2).

use blance_accounts::Customer;
use blance_common::{Id, Key, OrderId, Req};
use blance_store::{Conn, StoreError};
use serde::Serialize;

use crate::keys::{KeyFilter, KeyRow, keys};
use crate::payments::{Payment, payment};
use crate::receipt::{RequestPage, request};

/// What was found. Everything is empty when the text is.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Found {
    /// In the order of the list of keys.
    pub keys: Vec<KeyRow>,
    /// Ids of models on sale.
    pub models: Vec<String>,
    pub pages: Vec<FoundPage>,
    pub request: Option<RequestPage>,
    pub payment: Option<Payment>,
}

impl Found {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
            && self.models.is_empty()
            && self.pages.is_empty()
            && self.request.is_none()
            && self.payment.is_none()
    }
}

/// A page of the console.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct FoundPage {
    pub name: &'static str,
    pub href: &'static str,
    /// Other words people look for.
    #[serde(skip)]
    words: &'static str,
}

const fn page(name: &'static str, href: &'static str, words: &'static str) -> FoundPage {
    FoundPage { name, href, words }
}

/// The addresses of 50-web.md 3.
const PAGES: &[FoundPage] = &[
    page("Home", "/app", "overview start balance"),
    page("Keys", "/app/keys", "api key cap"),
    page("New key", "/app/keys/new", "create api key add"),
    page("Requests", "/app/requests", "usage log history cost failed errors"),
    page("Money", "/app/money", "billing credit balance statement payments invoice receipt"),
    page("Add credit", "/app/money", "pay top up buy qris bank transfer crypto"),
    page("Redeem a top-up code", "/app/money#code", "voucher coupon"),
    page("Connect", "/app/build", "quickstart setup base url sdk code install"),
    page("Try", "/app/build/try", "playground chat"),
    page("Prices", "/app/build/prices", "models pricing cost estimate estimator"),
    page("Account", "/app/account", "settings profile name language time zone theme"),
    page("E-mail address", "/app/account/email", "mail change"),
    page("Password", "/app/account/password", "change"),
    page("Two-step sign-in", "/app/account/2fa", "2fa authenticator code recovery security"),
    page("Sessions", "/app/account/sessions", "sign out devices browser security"),
    page("Command line and desktop app", "/app/account/devices", "cli devices blance"),
    page("Personal tokens", "/app/account/tokens", "api account token"),
    page("Telegram", "/app/account/telegram", "bot link"),
    page("Notices", "/app/account/notices", "mail notification low balance alert"),
    page("Export my data", "/app/account/export", "download privacy"),
    page("Close the account", "/app/account/close", "delete erase privacy"),
    page("Docs", "/docs/", "documentation help"),
    page("Support", "/docs/support", "help contact"),
];

const MOST: usize = 8;

/// Finds what a text means. A whole API key is found by its first and last characters; the rest is not looked at, but the
/// page should not keep it either.
pub fn find(c: &Conn, who: &Customer, text: &str) -> Result<Found, StoreError> {
    let text: String = text.trim().chars().take(200).collect();
    if text.is_empty() {
        return Ok(Found::default());
    }
    if let Ok(id) = text.parse::<Id<Req>>() {
        return Ok(Found { request: known(request(c, who, id))?, ..Found::default() });
    }
    if let Ok(id) = text.to_uppercase().parse::<OrderId>() {
        return Ok(Found { payment: known(payment(c, who, id))?, ..Found::default() });
    }
    let filter = KeyFilter { per_page: 1_000, ..KeyFilter::default() };
    if let Ok(id) = text.parse::<Id<Key>>() {
        let mut rows = keys(c, who, &filter)?.rows;
        rows.retain(|row| row.key.id == id);
        return Ok(Found { keys: rows, ..Found::default() });
    }
    let mut rows = keys(c, who, &KeyFilter { text: text.clone(), per_page: MOST, ..filter })?.rows;
    rows.truncate(MOST);
    let low = text.to_lowercase();
    let models = crate::models(c, who, who.country)?
        .into_iter()
        .filter(|card| card.id.to_lowercase().contains(&low) || card.name.to_lowercase().contains(&low))
        .take(MOST)
        .map(|card| card.id)
        .collect();
    let every_word = |page: &&FoundPage| {
        let name = page.name.to_lowercase();
        low.split_whitespace().all(|word| {
            name.split(' ').chain(page.words.split(' ')).any(|has| has.starts_with(word)) || name.contains(word)
        })
    };
    let pages = PAGES.iter().filter(every_word).take(MOST).copied().collect();
    Ok(Found { keys: rows, models, pages, request: None, payment: None })
}

fn known<T>(found: Result<T, StoreError>) -> Result<Option<T>, StoreError> {
    match found {
        Ok(found) => Ok(Some(found)),
        Err(StoreError::NotFound(_)) => Ok(None),
        Err(error) => Err(error),
    }
}
